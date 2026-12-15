//! Printer status (state, ink, waste ink absorber) as macOS's print system
//! (CUPS) last saw it, read with `ipptool`. Read-only.

use std::collections::BTreeMap;
use std::process::Command;

use anyhow::{Context, Result, bail};

const IPPTOOL: &str = "/usr/bin/ipptool";

/// Find the CUPS queue whose device URI points at the printer with `serial`.
/// ippusb URIs carry the serial at the end of the uuid, e.g. `uuid=...001106abc123`.
pub fn find_queue(serial: &str) -> Result<Option<String>> {
    let out = Command::new("lpstat").arg("-v").output().context("running lpstat")?;
    Ok(queue_for_serial(&String::from_utf8_lossy(&out.stdout), serial))
}

fn queue_for_serial(lpstat_v: &str, serial: &str) -> Option<String> {
    if serial.is_empty() {
        return None;
    }
    let serial = serial.to_ascii_lowercase();
    lpstat_v.lines().find_map(|line| {
        let rest = line.strip_prefix("device for ")?;
        let (name, uri) = rest.split_once(": ")?;
        let uri = uri.to_ascii_lowercase();
        let matches = uri.contains(&format!("serial={serial}"))
            || uri.split("uuid=").nth(1).is_some_and(|u| u.trim_end_matches('/').ends_with(&serial));
        matches.then(|| name.to_string())
    })
}

/// Attributes from a Get-Printer-Attributes request to the CUPS queue.
pub fn query(queue: &str) -> Result<BTreeMap<String, String>> {
    let uri = format!("ipp://localhost/printers/{queue}");
    let out = Command::new(IPPTOOL)
        .args(["-tv", &uri, "get-printer-attributes.test"])
        .output()
        .context("running ipptool")?;
    let attrs = parse_ipptool(&String::from_utf8_lossy(&out.stdout));
    if attrs.is_empty() {
        bail!("ipptool returned no attributes for {uri}");
    }
    Ok(attrs)
}

/// Parse `name (type) = value` lines from `ipptool -v` output.
fn parse_ipptool(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (lhs, value) = line.trim().split_once(" = ")?;
            let (name, ty) = lhs.split_once(" (")?;
            ty.ends_with(')').then(|| (name.to_string(), value.to_string()))
        })
        .collect()
}

#[derive(Debug, PartialEq)]
pub struct Marker {
    pub name: String,
    pub kind: String,
    pub level: i32,
    pub low: Option<i32>,
    pub high: Option<i32>,
}

pub fn markers(attrs: &BTreeMap<String, String>) -> Vec<Marker> {
    let list = |k: &str| -> Vec<String> {
        attrs.get(k).map(|v| v.split(',').map(str::to_string).collect()).unwrap_or_default()
    };
    let ints = |k: &str| -> Vec<Option<i32>> { list(k).iter().map(|v| v.trim().parse().ok()).collect() };
    let names = list("marker-names");
    let kinds = list("marker-types");
    let levels = ints("marker-levels");
    let lows = ints("marker-low-levels");
    let highs = ints("marker-high-levels");
    names
        .into_iter()
        .enumerate()
        .map(|(i, name)| Marker {
            name,
            kind: kinds.get(i).cloned().unwrap_or_default(),
            level: levels.get(i).copied().flatten().unwrap_or(-1),
            low: lows.get(i).copied().flatten(),
            high: highs.get(i).copied().flatten(),
        })
        .collect()
}

pub fn describe_level(m: &Marker) -> String {
    match m.level {
        -2 => "unknown (no ink sensor; check the tanks by eye)".to_string(),
        -3 => "some ink remaining (exact level not reported)".to_string(),
        l if l < 0 => "unknown".to_string(),
        l => match m.high {
            Some(h) if m.kind == "waste-ink" => format!("{l}% (printer's high mark: {h}%)"),
            _ => format!("{l}%"),
        },
    }
}

/// The waste ink absorber marker, if the printer reports one.
pub fn waste_ink(attrs: &BTreeMap<String, String>) -> Option<Marker> {
    markers(attrs).into_iter().find(|m| m.kind == "waste-ink")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LPSTAT: &str = "device for Brother_DCP_1510_series: usb://Brother/DCP-1510%20series?serial=BRN0000000000\n\
        device for Canon_G2030_series: ippusb://Canon%20G2030%20series._ipp._tcp.local./?uuid=00000000-0000-1000-8000-001106abc123\n";

    const IPPTOOL_OUT: &str = "    Get printer attributes using get-printer-attributes                  [PASS]\n\
        printer-state (enum) = stopped\n\
        printer-state-reasons (keyword) = paused\n\
        marker-levels (1setOf integer) = -2,-2,-2,-2,30\n\
        marker-low-levels (1setOf integer) = 15,15,15,15,0\n\
        marker-high-levels (1setOf integer) = 100,100,100,100,80\n\
        marker-names (1setOf nameWithoutLanguage) = Black(PGBK),Cyan,Magenta,Yellow,MC\n\
        marker-types (1setOf keyword) = ink-cartridge,ink-cartridge,ink-cartridge,ink-cartridge,waste-ink\n";

    #[test]
    fn finds_ippusb_queue_by_serial_in_uuid() {
        assert_eq!(queue_for_serial(LPSTAT, "ABC123").as_deref(), Some("Canon_G2030_series"));
        assert_eq!(queue_for_serial(LPSTAT, "BRN0000000000").as_deref(), Some("Brother_DCP_1510_series"));
        assert_eq!(queue_for_serial(LPSTAT, "FFFFFF"), None);
        assert_eq!(queue_for_serial(LPSTAT, ""), None);
    }

    #[test]
    fn parses_markers_and_waste_ink() {
        let attrs = parse_ipptool(IPPTOOL_OUT);
        assert_eq!(attrs["printer-state"], "stopped");
        let m = markers(&attrs);
        assert_eq!(m.len(), 5);
        assert_eq!(m[0].name, "Black(PGBK)");
        assert_eq!(m[0].level, -2);
        let waste = waste_ink(&attrs).unwrap();
        assert_eq!((waste.name.as_str(), waste.level, waste.high), ("MC", 30, Some(80)));
        assert_eq!(describe_level(&waste), "30% (printer's high mark: 80%)");
    }
}
