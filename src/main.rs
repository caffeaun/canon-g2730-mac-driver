mod capture;
mod commands;
mod flushlog;
mod ivec;
mod report;
mod status;
mod usb;

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use capture::{Transfer, UsbRecord};
use commands::{CommandTable, Group, Op, encode_hex};

const DEFAULT_REPLY_WAIT_MS: u64 = 500;

/// Maintenance utility for Canon G2730 printers on macOS.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Printer USB serial number (needed when more than one printer is connected).
    #[arg(long, global = true)]
    serial: Option<String>,
    /// Use this command table instead of the built-in one.
    #[arg(long, global = true, value_name = "FILE")]
    commands: Option<PathBuf>,
    /// Show the bytes that would be sent; don't touch the printer.
    #[arg(long, global = true)]
    dry_run: bool,
    /// Don't ask for confirmation before deep cleaning or ink flush.
    #[arg(long, short = 'y', global = true)]
    yes: bool,
    /// Run even if the printer's model is not in the command table.
    #[arg(long, global = true)]
    force: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List connected Canon USB printers.
    List,
    /// Show a printer's IEEE 1284 device ID and USB interface details.
    Info,
    /// Show printer state, paper and waste ink absorber level (live; falls back to macOS's last-seen values).
    Status,
    /// Show the printer's custom settings (auto power, quiet mode, paper gap, ink drying wait).
    Settings,
    /// Keep polling the printer and print every status change (Ctrl-C to stop).
    Watch {
        /// Seconds between polls.
        #[arg(long, default_value_t = 3)]
        interval: u64,
    },
    /// Print the nozzle check pattern.
    NozzleCheck,
    /// Print head cleaning.
    Clean {
        #[arg(long, value_enum, default_value_t)]
        group: Group,
    },
    /// Print head deep cleaning (uses more ink).
    DeepClean {
        #[arg(long, value_enum, default_value_t)]
        group: Group,
    },
    /// Ink flush, called "System Cleaning" by Canon (uses a lot of ink).
    InkFlush {
        #[arg(long, value_enum, default_value_t)]
        group: Group,
    },
    /// Print head alignment.
    Align {
        /// Print the manual alignment pattern instead of running automatic alignment.
        #[arg(long)]
        manual: bool,
    },
    /// Bottom plate cleaning.
    BottomPlateClean,
    /// Paper feed roller cleaning.
    RollerClean,
    /// Send a read-only IVEC query to the printer and print its XML reply.
    Query {
        #[arg(value_enum)]
        query: ivec::Query,
        #[arg(value_enum, default_value_t = ivec::Service::Maintenance)]
        service: ivec::Service,
    },
    /// Show the local cleaning/flush log.
    History,
    /// Show which operations have captured commands in the table.
    Table,
    /// Decode a USBPcap capture (.pcap/.pcapng) taken on Windows.
    Decode {
        file: PathBuf,
        /// Only show this USB device address (see the summary).
        #[arg(long)]
        device: Option<u16>,
        /// Print the bulk OUT data as a command-table entry with this key, e.g. clean.black.
        #[arg(long, value_name = "OP_KEY")]
        toml: Option<String>,
    },
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let op = match cli.cmd {
        Cmd::List => return list(),
        Cmd::Info => return info(cli.serial.as_deref()),
        Cmd::Status => return live_status(&cli),
        Cmd::Settings => return show_settings(&cli),
        Cmd::Watch { interval } => return watch(&cli, interval),
        Cmd::Query { query, service } => return ivec_query(&cli, query, service),
        Cmd::History => return history(cli.serial.as_deref()),
        Cmd::Table => return show_table(cli.commands.as_deref()),
        Cmd::Decode { ref file, device, ref toml } => return decode(file, device, toml.as_deref()),
        Cmd::Clean { group } => {
            if group != Group::All {
                bail!("cleaning by group is not available yet: which of the printer's group1/group2 is black is not confirmed");
            }
            let printer_serial = usb::select_printer(cli.serial.as_deref()).map(|p| p.serial().to_string());
            run_maintenance_job(
                &cli,
                &ivec::cleaning("regular", "all", ivec::MAINTENANCE_JOB_ID),
                "CleaningResponse",
            )?;
            if !cli.dry_run
                && let Ok(serial) = printer_serial
            {
                flushlog::record(&flushlog::default_path(), &serial, Op::Clean(group))?;
            }
            return Ok(());
        }
        Cmd::InkFlush { group } => {
            if group != Group::All {
                bail!("ink flush by group is not available yet: which of the printer's group1/group2 is color is not confirmed");
            }
            let printer = usb::select_printer(cli.serial.as_deref())?;
            let serial = printer.serial().to_string();
            if !cli.dry_run {
                let conn = usb::Connection::open(&printer)?;
                let reply = exchange(&conn, &ivec::query(ivec::Query::Status, ivec::Service::Print), "GetStatusResponse")?;
                drop(conn);
                let waste = ivec::waste_ink_level(&reply);
                eprintln!("waste ink absorber: {}", waste.map_or("unknown".to_string(), |w| format!("{w}%")));
                if let Err(why) = flush_allowed(waste)
                    && !cli.force
                {
                    bail!("refusing ink flush: {why}. Use --force only if you accept that.");
                }
            }
            if !cli.yes && !cli.dry_run {
                let past = flushlog::load(&flushlog::default_path())?;
                let heavy = flushlog::for_serial(&past, &serial)
                    .filter(|e| e.op.starts_with("deep-clean") || e.op.starts_with("ink-flush"))
                    .count();
                eprintln!(
                    "Ink flush (IVEC Cleaning type=choke, inkgroup=all) uses a lot of ink, most of it into the waste ink absorber.\n\
                     This printer has {heavy} deep clean/ink flush run(s) in the local log.\n{}",
                    waste_ink_line(&serial)
                );
                if !confirm("Continue?")? {
                    bail!("cancelled");
                }
            }
            run_maintenance_job(&cli, &ivec::cleaning("choke", "all", ivec::MAINTENANCE_JOB_ID), "CleaningResponse")?;
            if !cli.dry_run {
                flushlog::record(&flushlog::default_path(), &serial, Op::InkFlush(group))?;
            }
            return Ok(());
        }
        Cmd::NozzleCheck => {
            return run_maintenance_job(
                &cli,
                &ivec::test_print("nozzle_check", ivec::MAINTENANCE_JOB_ID),
                "TestPrintResponse",
            );
        }
        Cmd::DeepClean { group } => Op::DeepClean(group),
        Cmd::Align { manual: false } => Op::AlignAuto,
        Cmd::Align { manual: true } => Op::AlignManualPattern,
        Cmd::BottomPlateClean => Op::BottomPlateClean,
        Cmd::RollerClean => Op::RollerClean,
    };
    run_op(&cli, op)
}

fn list() -> Result<()> {
    let printers = usb::list_printers()?;
    if printers.is_empty() {
        println!("No Canon USB printers found.");
    }
    for p in printers {
        println!("{}", p.label());
    }
    Ok(())
}

fn info(serial: Option<&str>) -> Result<()> {
    let printer = usb::select_printer(serial)?;
    println!("{}", printer.label());
    let conn = usb::Connection::open(&printer)?;
    println!("port: {:?}", conn.port);
    let id = conn.device_id()?;
    println!("device id: {id}");
    for (k, v) in usb::parse_device_id(&id) {
        println!("  {k:>8}: {v}");
    }
    Ok(())
}

fn ivec_query(cli: &Cli, query: ivec::Query, service: ivec::Service) -> Result<()> {
    let xml = ivec::query(query, service);
    if cli.dry_run {
        println!("{xml}");
        return Ok(());
    }
    let printer = usb::select_printer(cli.serial.as_deref())?;
    let conn = usb::Connection::open(&printer)?;
    let reply = exchange(&conn, &xml, &query.response_operation())?;
    println!("{}", ivec::pretty(&reply));
    Ok(())
}

/// Send one IVEC command and wait for its `<op>Response`.
///
/// Every read returns a document: while the printer prepares the reply it
/// answers with its status, so keep reading (200 ms apart, 15 s deadline).
fn exchange(conn: &usb::Connection, xml: &str, wanted: &str) -> Result<String> {
    let debug = std::env::var_os("CANON_UTIL_DEBUG").is_some();
    if let Err(first) = conn.send(xml.as_bytes()) {
        // The printer stops taking commands while earlier replies sit unread
        // in its output. Read a few, then try once more.
        if debug {
            eprintln!("(write failed: {first:#}; reading pending replies)");
        }
        for _ in 0..5 {
            let pending = conn.read_reply(Duration::from_millis(500))?;
            if debug {
                eprintln!("(pending read {} bytes)", pending.len());
                for doc in ivec::split_documents(&pending) {
                    let st = report::parse_print_status(&doc);
                    eprintln!(
                        "  {} status={:?} detail={:?} code={:?}",
                        ivec::operation_of(&doc).unwrap_or("?"),
                        st.status,
                        st.status_detail,
                        st.support_code
                    );
                }
            }
            if pending.is_empty() {
                break;
            }
        }
        conn.send(xml.as_bytes()).context("printer still not accepting commands")?;
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut buf = Vec::new();
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        let chunk = conn.read_reply(Duration::from_millis(500))?;
        if debug {
            eprintln!("(read {} bytes)", chunk.len());
        }
        buf.extend(chunk);
        let docs = ivec::split_documents(&buf);
        if let Some(doc) = docs.into_iter().find(|d| ivec::operation_of(d) == Some(wanted) && d.ends_with("</cmd>")) {
            return Ok(doc);
        }
    }
    bail!("no {wanted} from the printer within 15 s")
}

/// Send one step of a job and require `<ivec:response>OK`.
fn job_step(conn: &usb::Connection, xml: &str, wanted: &str) -> Result<String> {
    let reply = exchange(conn, xml, wanted)?;
    match ivec::tag_text(&reply, "ivec:response") {
        Some("OK") => Ok(reply),
        other => bail!(
            "{wanted}: printer answered {:?} (detail: {:?})",
            other.unwrap_or("nothing"),
            ivec::tag_text(&reply, "ivec:response_detail").unwrap_or("")
        ),
    }
}

/// One flush on this printer took the absorber from 30% to 60%.
const FLUSH_COST: u32 = 30;
/// The printer's own high mark for the waste ink absorber.
const WASTE_HIGH_MARK: u32 = 80;

/// Whether one more ink flush stays under the absorber's high mark.
fn flush_allowed(waste: Option<u32>) -> std::result::Result<(), String> {
    match waste {
        None => Err("could not read the waste ink level".into()),
        Some(w) if w + FLUSH_COST >= WASTE_HIGH_MARK => Err(format!(
            "absorber at {w}%, one flush adds about {FLUSH_COST}% and the printer's high mark is \
             {WASTE_HIGH_MARK}%; past it the printer stops with an \"ink absorber full\" error that needs service"
        )),
        Some(_) => Ok(()),
    }
}

/// Run one maintenance operation with Canon's full job sequence (as
/// cmdtocanonij3): StartJob (job description + host environment),
/// SetJobConfiguration (datetime), the operation, EndJob. EndJob is always
/// sent; afterwards wait until the printer is idle again.
fn run_maintenance_job(cli: &Cli, op_xml: &str, op_response: &str) -> Result<()> {
    use ivec::{MAINTENANCE_JOB_ID as JOB, Service};
    let uuid = pseudo_uuid();
    let datetime = run_date("+%Y%m%d%H%M%S");
    let steps = [
        (ivec::start_job_full(Service::Maintenance, JOB, &uuid, "mac"), "StartJobResponse"),
        (ivec::set_job_configuration_maintenance(JOB, &datetime), "SetJobConfigurationResponse"),
        (op_xml.to_string(), op_response),
    ];
    let end = ivec::end_job(Service::Maintenance, JOB);
    if cli.dry_run {
        for (xml, _) in &steps {
            println!("{xml}");
        }
        println!("{end}");
        return Ok(());
    }
    let printer = usb::select_printer(cli.serial.as_deref())?;
    let conn = usb::Connection::open(&printer)?;
    let id = usb::parse_device_id(&conn.device_id()?);
    let model = usb::model_of(&id).unwrap_or("unknown");
    let table = CommandTable::load(cli.commands.as_deref())?;
    if !table.supports_model(model) && !cli.force {
        bail!("printer reports model {model:?}, not one this tool is tested on. Use --force if you are sure.");
    }
    let mut failed = None;
    for (xml, wanted) in &steps {
        match job_step(&conn, xml, wanted) {
            Ok(_) => eprintln!("{wanted}: OK"),
            Err(e) => {
                eprintln!("{e:#}");
                failed = Some(e);
                break;
            }
        }
    }
    match job_step(&conn, &end, "EndJobResponse") {
        Ok(_) => eprintln!("EndJob: OK"),
        // The printer often stops answering USB while it works; the operation
        // itself was already accepted.
        Err(e) => eprintln!("EndJob: no answer ({e:#}); the printer is probably busy"),
    }
    drop(conn);
    if let Some(e) = failed {
        return Err(e);
    }
    wait_until_idle(printer.serial())
}

fn run_date(format: &str) -> String {
    std::process::Command::new("date")
        .arg(format)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// A random-looking UUID string for the job description (only needs to be unique).
fn pseudo_uuid() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let x = nanos ^ (u128::from(std::process::id()) << 64);
    let h = format!("{x:032x}");
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Poll until the printer is back on USB and reports `idle` (up to 10 min).
fn wait_until_idle(serial: &str) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(600);
    eprint!("waiting for the printer to finish");
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(3));
        eprint!(".");
        let Ok(printer) = usb::select_printer(Some(serial)) else { continue };
        let Ok(conn) = usb::Connection::open(&printer) else { continue };
        let query = ivec::query(ivec::Query::Status, ivec::Service::Print); // only print status has <ivec:status>
        if let Ok(reply) = exchange(&conn, &query, "GetStatusResponse")
            && ivec::tag_text(&reply, "ivec:status") == Some("idle")
        {
            eprintln!(" idle");
            return Ok(());
        }
    }
    eprintln!();
    bail!("printer did not report idle within 10 minutes; check it before sending more commands")
}

/// Ask the printer for one IVEC reply, opening and releasing the USB interface.
fn ask(cli: &Cli, query: ivec::Query, service: ivec::Service) -> Result<String> {
    let printer = usb::select_printer(cli.serial.as_deref())?;
    let conn = usb::Connection::open(&printer)?;
    exchange(&conn, &ivec::query(query, service), &query.response_operation())
}

fn live_status(cli: &Cli) -> Result<()> {
    match ask(cli, ivec::Query::Status, ivec::Service::Print) {
        Ok(xml) => {
            println!("printer (live):");
            for line in report::parse_print_status(&xml).lines() {
                println!("  {line}");
            }
            Ok(())
        }
        Err(e) => {
            // When the printer refuses commands (e.g. a paper jam) it still
            // answers reads with its status.
            if let Some(st) = read_unsolicited_status(cli) {
                println!("printer is not accepting commands; last status it reported (may be out of date):");
                for line in st.lines() {
                    println!("  {line}");
                }
                return Ok(());
            }
            eprintln!("live status unavailable ({e:#}); showing what macOS last saw\n");
            show_status(cli.serial.as_deref())
        }
    }
}

/// Read a status document without sending a command.
fn read_unsolicited_status(cli: &Cli) -> Option<report::PrintStatus> {
    let printer = usb::select_printer(cli.serial.as_deref()).ok()?;
    let conn = usb::Connection::open(&printer).ok()?;
    // The printer may hold a backlog of old status documents; read several
    // and keep the newest.
    let mut buf = Vec::new();
    for _ in 0..10 {
        match conn.read_reply(Duration::from_millis(300)) {
            Ok(chunk) if !chunk.is_empty() => buf.extend(chunk),
            _ => break,
        }
    }
    ivec::split_documents(&buf)
        .iter()
        .rev()
        .find(|d| ivec::operation_of(d) == Some("GetStatusResponse") && d.contains("servicetype=\"print\""))
        .map(|d| report::parse_print_status(d))
}

fn show_settings(cli: &Cli) -> Result<()> {
    let xml = ask(cli, ivec::Query::Configuration, ivec::Service::Device)?;
    for line in report::parse_settings(&xml).lines() {
        println!("{line}");
    }
    Ok(())
}

fn watch(cli: &Cli, interval: u64) -> Result<()> {
    eprintln!("watching the printer every {interval}s (Ctrl-C to stop)");
    let mut last: Option<Vec<String>> = None;
    loop {
        let lines = match ask(cli, ivec::Query::Status, ivec::Service::Print) {
            Ok(xml) => report::parse_print_status(&xml).lines(),
            Err(e) => match read_unsolicited_status(cli) {
                Some(st) => st.lines(),
                None => vec![format!("no answer: {e:#}")],
            },
        };
        if last.as_ref() != Some(&lines) {
            println!("[{}]", clock());
            for line in &lines {
                println!("  {line}");
            }
            last = Some(lines);
        }
        std::thread::sleep(Duration::from_secs(interval));
    }
}

/// Local wall-clock time as HH:MM:SS (via `date`, to avoid a time crate).
fn clock() -> String {
    std::process::Command::new("date")
        .arg("+%H:%M:%S")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn show_status(serial: Option<&str>) -> Result<()> {
    let serial = match serial {
        Some(s) => s.to_string(),
        None => usb::select_printer(None)?.serial().to_string(),
    };
    let Some(queue) = status::find_queue(&serial)? else {
        bail!("no macOS print queue found for printer {serial}; add it in System Settings > Printers & Scanners");
    };
    let attrs = status::query(&queue)?;
    let get = |k: &str| attrs.get(k).map(String::as_str).unwrap_or("?");
    println!("printer {serial} (queue {queue}), as last reported to macOS");
    println!("  state:   {} ({})", get("printer-state"), get("printer-state-reasons"));
    if let Some(msg) = attrs.get("printer-state-message").filter(|m| !m.is_empty()) {
        println!("  message: {msg}");
    }
    for m in status::markers(&attrs) {
        println!("  {:<14} {}", m.name, status::describe_level(&m));
    }
    if get("printer-state-reasons").contains("paused") {
        println!("\nThe print queue is paused. Resume it with: cupsenable {queue}");
    }
    Ok(())
}

/// Waste ink absorber line for warnings; empty if unavailable.
fn waste_ink_line(serial: &str) -> String {
    let marker = status::find_queue(serial)
        .ok()
        .flatten()
        .and_then(|q| status::query(&q).ok())
        .and_then(|attrs| status::waste_ink(&attrs));
    match marker {
        Some(m) => format!("Waste ink absorber ({}): {}\n", m.name, status::describe_level(&m)),
        None => String::new(),
    }
}

fn run_op(cli: &Cli, op: Op) -> Result<()> {
    let table = CommandTable::load(cli.commands.as_deref())?;
    let packets = table.packets(op)?;
    let reply_wait =
        Duration::from_millis(table.entry(op)?.reply_wait_ms.unwrap_or(DEFAULT_REPLY_WAIT_MS));

    if cli.dry_run {
        println!("{op}: would send {} packet(s)", packets.len());
        for p in &packets {
            print!("{}", capture::hexdump(p));
        }
        return Ok(());
    }

    let printer = usb::select_printer(cli.serial.as_deref())?;
    let conn = usb::Connection::open(&printer)?;
    let id = usb::parse_device_id(&conn.device_id()?);
    let model = usb::model_of(&id).unwrap_or("unknown");
    if !table.supports_model(model) && !cli.force {
        bail!(
            "printer reports model {model:?}, which the command table is not marked for \
             ({:?}). Use --force if you are sure.",
            table.printer.models
        );
    }

    let log_path = flushlog::default_path();
    if op.is_heavy() && !cli.yes {
        let past = flushlog::load(&log_path)?;
        let heavy_runs = flushlog::for_serial(&past, printer.serial())
            .filter(|e| e.op.starts_with("deep-clean") || e.op.starts_with("ink-flush"))
            .count();
        eprintln!(
            "{op} uses a lot of ink, and most of it goes into the waste ink absorber.\n\
             This printer ({}) has {heavy_runs} deep clean/ink flush run(s) in the local log.\n\
             {}Canon's order: nozzle check -> clean (up to 2x) -> deep clean -> wait 24h -> ink flush.",
            printer.label(),
            waste_ink_line(printer.serial())
        );
        if !confirm("Continue?")? {
            bail!("cancelled");
        }
    }

    for p in &packets {
        conn.send(p)?;
    }
    let reply = conn.read_reply(reply_wait)?;
    println!("{op}: sent to {}", printer.label());
    if !reply.is_empty() {
        println!("printer replied ({} bytes):", reply.len());
        print!("{}", capture::hexdump(&reply));
    }
    if op.uses_ink() {
        flushlog::record(&log_path, printer.serial(), op)?;
    }
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

fn history(serial: Option<&str>) -> Result<()> {
    let path = flushlog::default_path();
    let entries = flushlog::load(&path)?;
    let shown: Vec<_> = entries.iter().filter(|e| serial.is_none_or(|s| e.serial == s)).collect();
    if shown.is_empty() {
        println!("No cleaning runs logged ({}).", path.display());
        return Ok(());
    }
    let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for e in &shown {
        *counts.entry((e.serial.as_str(), e.op.as_str())).or_default() += 1;
    }
    for ((serial, op), n) in counts {
        println!("{serial:<16} {op:<20} {n}");
    }
    Ok(())
}

fn show_table(path: Option<&Path>) -> Result<()> {
    let table = CommandTable::load(path)?;
    println!("models: {:?}", table.printer.models);
    for op in Op::ALL {
        let entry = table.entry(op)?;
        let state = if entry.packets.is_empty() {
            "not captured".to_string()
        } else {
            format!("{} packet(s) from {}", entry.packets.len(), entry.source.as_deref().unwrap_or("?"))
        };
        println!("  {:<22} {state}", op.key());
    }
    Ok(())
}

fn decode(file: &Path, device: Option<u16>, toml_key: Option<&str>) -> Result<()> {
    let records = capture::read_capture(file)?;

    let mut summary: BTreeMap<(u16, u16), [usize; 2]> = BTreeMap::new();
    for r in records.iter().filter(|r| r.transfer == Transfer::Bulk) {
        summary.entry((r.bus, r.device)).or_default()[usize::from(!r.host_to_device)] += 1;
    }

    let selected: Vec<&UsbRecord> = records
        .iter()
        .filter(|r| device.is_none_or(|d| r.device == d))
        .filter(|r| r.transfer != Transfer::Isochronous)
        .collect();

    if let Some(key) = toml_key {
        let devices: Vec<u16> = summary.iter().filter(|(_, c)| c[0] > 0).map(|((_, d), _)| *d).collect();
        if device.is_none() && devices.len() > 1 {
            bail!("bulk OUT data from several devices {devices:?}; pick the printer with --device");
        }
        let out: Vec<_> = selected
            .iter()
            .filter(|r| r.transfer == Transfer::Bulk && r.host_to_device)
            .collect();
        if out.is_empty() {
            bail!("no bulk OUT data in this capture");
        }
        let name = file.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        println!("[ops.\"{key}\"]\nsource = \"{name}\"\npackets = [");
        for r in out {
            println!("  \"{}\",", encode_hex(&r.data));
        }
        println!("]");
        return Ok(());
    }

    println!("Bulk transfers per device (bus.device: out / in):");
    for ((bus, dev), [out, inn]) in &summary {
        println!("  {bus}.{dev}: {out} out / {inn} in");
    }
    println!();
    for r in selected {
        let dir = if r.host_to_device { "OUT" } else { "IN " };
        let kind = match (r.transfer, r.control_stage) {
            (Transfer::Control, Some(0)) => "CTRL SETUP".to_string(),
            (Transfer::Control, _) => "CTRL DATA".to_string(),
            (t, _) => format!("{t:?}").to_uppercase(),
        };
        println!(
            "{:>9.3}s  {}.{} ep={:#04x} {kind} {dir} {} bytes",
            r.time,
            r.bus,
            r.device,
            r.endpoint,
            r.data.len()
        );
        print!("{}", capture::hexdump(&r.data));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_guard_blocks_near_the_high_mark() {
        assert!(flush_allowed(Some(30)).is_ok());
        assert!(flush_allowed(Some(49)).is_ok());
        assert!(flush_allowed(Some(50)).is_err());
        assert!(flush_allowed(Some(60)).is_err());
        assert!(flush_allowed(None).is_err());
    }
}
