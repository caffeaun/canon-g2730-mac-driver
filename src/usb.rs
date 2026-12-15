//! USB discovery and raw transport to Canon printers (USB printer class 7).

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use nusb::descriptors::TransferType;
use nusb::transfer::{Bulk, ControlIn, ControlType, Direction, In, Out, Recipient};
use nusb::{DeviceInfo, MaybeFuture};

pub const CANON_VID: u16 = 0x04a9;
const PRINTER_CLASS: u8 = 7;
/// Printer-class protocols: 1 = unidirectional, 2 = bidirectional, 4 = IPP-over-USB.
const PROTO_BIDI: u8 = 2;
const PROTO_UNI: u8 = 1;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

/// A Canon printer seen on the USB bus.
pub struct Printer {
    pub info: DeviceInfo,
}

impl Printer {
    pub fn serial(&self) -> &str {
        self.info.serial_number().unwrap_or("")
    }

    pub fn label(&self) -> String {
        format!(
            "{} [{:04x}:{:04x}] serial={}",
            self.info.product_string().unwrap_or("Canon printer"),
            self.info.vendor_id(),
            self.info.product_id(),
            if self.serial().is_empty() { "?" } else { self.serial() },
        )
    }
}

pub fn list_printers() -> Result<Vec<Printer>> {
    let devices = nusb::list_devices().wait().context("listing USB devices")?;
    Ok(devices
        .filter(|d| d.vendor_id() == CANON_VID)
        .filter(|d| d.interfaces().any(|i| i.class() == PRINTER_CLASS))
        .map(|info| Printer { info })
        .collect())
}

/// Pick one printer: by serial if given, otherwise the only one attached.
pub fn select_printer(serial: Option<&str>) -> Result<Printer> {
    let mut printers = list_printers()?;
    if let Some(serial) = serial {
        return printers
            .into_iter()
            .find(|p| p.serial().eq_ignore_ascii_case(serial))
            .ok_or_else(|| anyhow!("no Canon printer with serial {serial} is connected"));
    }
    match printers.len() {
        0 => bail!("no Canon USB printer found (is it plugged in and powered on?)"),
        1 => Ok(printers.remove(0)),
        _ => {
            let list: Vec<String> = printers.iter().map(|p| format!("  {}", p.label())).collect();
            bail!("more than one Canon printer connected; pick one with --serial:\n{}", list.join("\n"))
        }
    }
}

/// The printer-class interface/alt setting we talk to, and its bulk endpoints.
#[derive(Debug, Clone, Copy)]
pub struct PrinterPort {
    pub interface: u8,
    pub alt_setting: u8,
    pub protocol: u8,
    pub ep_out: u8,
    pub ep_in: Option<u8>,
}

fn find_port(device: &nusb::Device) -> Result<PrinterPort> {
    let config = device.active_configuration().context("reading USB configuration")?;
    let mut best: Option<PrinterPort> = None;
    for iface in config.interfaces() {
        for alt in iface.alt_settings() {
            if alt.class() != PRINTER_CLASS || !matches!(alt.protocol(), PROTO_BIDI | PROTO_UNI) {
                continue; // skip IPP-over-USB (protocol 4): macOS's ippusb uses it
            }
            let bulk = |dir: Direction| {
                alt.endpoints()
                    .find(|e| e.transfer_type() == TransferType::Bulk && e.direction() == dir)
                    .map(|e| e.address())
            };
            let Some(ep_out) = bulk(Direction::Out) else { continue };
            let port = PrinterPort {
                interface: alt.interface_number(),
                alt_setting: alt.alternate_setting(),
                protocol: alt.protocol(),
                ep_out,
                ep_in: bulk(Direction::In),
            };
            let better = match best {
                None => true,
                Some(b) => b.protocol != PROTO_BIDI && port.protocol == PROTO_BIDI,
            };
            if better {
                best = Some(port);
            }
        }
    }
    best.ok_or_else(|| anyhow!("printer has no bidirectional/unidirectional printer-class interface"))
}

/// An open connection to the printer's printer-class interface.
pub struct Connection {
    pub port: PrinterPort,
    interface: nusb::Interface,
}

impl Connection {
    pub fn open(printer: &Printer) -> Result<Self> {
        let device = printer.info.open().wait().context("opening USB device")?;
        let port = find_port(&device)?;
        let interface = device.claim_interface(port.interface).wait().with_context(|| {
            format!(
                "claiming USB interface {} — another program (e.g. a CUPS print job) may be using the printer",
                port.interface
            )
        })?;
        if port.alt_setting != 0 {
            interface.set_alt_setting(port.alt_setting).wait().context("selecting alt setting")?;
        }
        Ok(Self { port, interface })
    }

    /// IEEE 1284 Device ID (printer-class GET_DEVICE_ID request).
    pub fn device_id(&self) -> Result<String> {
        let raw = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: 0, // GET_DEVICE_ID
                    value: 0,   // configuration index
                    index: (u16::from(self.port.interface) << 8) | u16::from(self.port.alt_setting),
                    length: 1023,
                },
                IO_TIMEOUT,
            )
            .wait()
            .context("reading IEEE 1284 device ID")?;
        Ok(parse_device_id_payload(&raw))
    }

    pub fn send(&self, data: &[u8]) -> Result<()> {
        let mut writer = self
            .interface
            .endpoint::<Bulk, Out>(self.port.ep_out)
            .context("opening bulk OUT endpoint")?
            .writer(4096)
            .with_write_timeout(IO_TIMEOUT);
        writer.write_all(data).context("writing to printer")?;
        writer.flush_end().context("flushing to printer")?;
        Ok(())
    }

    /// Read whatever the printer sends back within `timeout`. Empty if nothing.
    pub fn read_reply(&self, timeout: Duration) -> Result<Vec<u8>> {
        let Some(ep_in) = self.port.ep_in else { return Ok(Vec::new()) };
        let mut reader = self
            .interface
            .endpoint::<Bulk, In>(ep_in)
            .context("opening bulk IN endpoint")?
            .reader(4096)
            .with_read_timeout(timeout);
        let mut out = Vec::new();
        match reader.until_short_packet().read_to_end(&mut out) {
            Ok(_) => Ok(out),
            Err(e) if e.kind() == ErrorKind::TimedOut => Ok(out),
            Err(e) => Err(e).context("reading from printer"),
        }
    }
}

/// Strip the 2-byte big-endian length prefix of a GET_DEVICE_ID reply.
pub fn parse_device_id_payload(raw: &[u8]) -> String {
    if raw.len() < 2 {
        return String::new();
    }
    let declared = usize::from(u16::from_be_bytes([raw[0], raw[1]]));
    let end = declared.clamp(2, raw.len());
    String::from_utf8_lossy(&raw[2..end]).trim().to_string()
}

/// Parse `MFG:Canon;MDL:G2030 series;...` into a key → value map.
pub fn parse_device_id(id: &str) -> BTreeMap<String, String> {
    id.split(';')
        .filter_map(|kv| kv.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

/// The model from a device ID (`MDL` or `MODEL`).
pub fn model_of(id: &BTreeMap<String, String>) -> Option<&str> {
    id.get("MDL").or_else(|| id.get("MODEL")).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_payload_uses_length_prefix() {
        let body = b"MFG:Canon;MDL:G2730 series;";
        let mut raw = ((body.len() + 2) as u16).to_be_bytes().to_vec();
        raw.extend_from_slice(body);
        raw.extend_from_slice(b"garbage");
        assert_eq!(parse_device_id_payload(&raw), "MFG:Canon;MDL:G2730 series;");
    }

    #[test]
    fn device_id_fields() {
        let id = parse_device_id("MFG:Canon;CMD:BJL,BJRaster3;MDL:G2730 series;CLS:PRINTER;");
        assert_eq!(model_of(&id), Some("G2730 series"));
        assert_eq!(id.get("CMD").map(String::as_str), Some("BJL,BJRaster3"));
    }
}
