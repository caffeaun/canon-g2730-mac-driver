//! Readable summaries of IVEC replies: live status and device settings.

use crate::ivec::{tag_text, waste_ink_level};

/// Printer state from a `GetStatus` (servicetype=print) reply.
#[derive(Debug, PartialEq, Default)]
pub struct PrintStatus {
    pub status: Option<String>,
    pub status_detail: Option<String>,
    pub support_code: Option<String>,
    pub paper_size: Option<String>,
    pub paper_type: Option<String>,
    pub waste_ink: Option<u32>,
    pub waste_model: Option<String>,
}

fn text(xml: &str, tag: &str) -> Option<String> {
    tag_text(xml, tag).map(|t| t.trim_start_matches("<![CDATA[").trim_end_matches("]]>").trim().to_string())
}

/// Text of a tag that carries attributes, e.g. `<ivec:currentpapersize physicalinputbin="...">`.
fn text_with_attrs(xml: &str, tag: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag} "))?;
    let body = &xml[start..];
    let open_end = body.find('>')? + 1;
    let close = body.find(&format!("</{tag}>"))?;
    Some(body[open_end..close].trim().to_string())
}

pub fn parse_print_status(xml: &str) -> PrintStatus {
    let waste_block = xml.find("<ivec:wasteink>").map(|i| &xml[i..]).unwrap_or("");
    PrintStatus {
        status: text(xml, "ivec:status"),
        status_detail: text(xml, "ivec:status_detail"),
        support_code: text(xml, "ivec:current_support_code"),
        paper_size: text_with_attrs(xml, "ivec:currentpapersize"),
        paper_type: text_with_attrs(xml, "ivec:currentpapertype"),
        waste_ink: waste_ink_level(xml),
        waste_model: text(waste_block, "ivec:model"),
    }
}

impl PrintStatus {
    /// One line per field, for `status` and `watch`.
    pub fn lines(&self) -> Vec<String> {
        let or = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
        let mut out = vec![format!("state:        {}", or(&self.status))];
        if self.status_detail.is_some() || self.support_code.is_some() {
            out.push(format!("detail:       {}", or(&self.status_detail)));
            out.push(format!("support code: {}", or(&self.support_code)));
            if let Some(hint) = self.support_code.as_deref().and_then(support_code_hint) {
                out.push(format!("meaning:      {hint}"));
            }
        }
        out.push(format!("paper:        {} / {}", or(&self.paper_size), or(&self.paper_type)));
        out.push(format!(
            "waste ink:    {} ({})",
            self.waste_ink.map_or("unknown".into(), |w| format!("{w}%")),
            or(&self.waste_model)
        ));
        out.push("ink levels:   not measured (MegaTank has no ink sensors; check the tanks)".into());
        out
    }
}

/// Short meaning of common Canon support codes (see the printer's manual for steps).
pub fn support_code_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "1000" => "out of paper: load paper and press the Stop/Resume button",
        "1300" => "paper jam at the output side: pull the sheet out slowly, then press Stop/Resume",
        "1303" | "1304" | "1313" => "paper jam inside the printer: see the manual for removing it",
        "1700" | "1701" => "waste ink absorber almost full",
        "5B00" | "5B01" => "waste ink absorber full: needs service",
        _ => return None,
    })
}

/// Device settings from a `GetConfiguration` (servicetype=device) reply.
#[derive(Debug, PartialEq, Default)]
pub struct Settings {
    pub auto_power_on: Option<String>,
    pub auto_power_off: Option<String>,
    pub auto_power_off_minutes: Option<String>,
    pub quiet_mode: Option<String>,
    pub quiet_start: Option<String>,
    pub quiet_end: Option<String>,
    pub paper_gap: Option<String>,
    pub dry_level: Option<String>,
}

pub fn parse_settings(xml: &str) -> Settings {
    let block = |tag: &str| -> &str {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        match (xml.find(&open), xml.find(&close)) {
            (Some(a), Some(b)) if a < b => &xml[a..b],
            _ => "",
        }
    };
    let power_off = block("ivec:autopoweroff");
    let quiet = block("ivec:silentmode");
    Settings {
        auto_power_on: text(xml, "ivec:autopoweron"),
        auto_power_off: text(power_off, "ivec:mode"),
        auto_power_off_minutes: text(power_off, "ivec:time"),
        quiet_mode: text(quiet, "ivec:mode"),
        quiet_start: text(quiet, "ivec:starttime"),
        quiet_end: text(quiet, "ivec:endtime"),
        paper_gap: text(xml, "ivec:papergap"),
        dry_level: text(xml, "ivec:drylevel"),
    }
}

/// `2100` → `21:00`.
fn hhmm(v: &Option<String>) -> String {
    match v.as_deref() {
        Some(t) if t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()) => format!("{}:{}", &t[..2], &t[2..]),
        Some(t) => t.to_string(),
        None => "-".into(),
    }
}

impl Settings {
    pub fn lines(&self) -> Vec<String> {
        let or = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
        let power_off = match (self.auto_power_off.as_deref(), &self.auto_power_off_minutes) {
            (Some("ON"), Some(m)) => format!("ON, after {m} min"),
            (mode, _) => mode.unwrap_or("-").to_string(),
        };
        vec![
            format!("auto power on:   {}", or(&self.auto_power_on)),
            format!("auto power off:  {power_off}"),
            format!(
                "quiet mode:      {} (schedule {}–{})",
                or(&self.quiet_mode),
                hhmm(&self.quiet_start),
                hhmm(&self.quiet_end)
            ),
            format!("paper gap:       {}", or(&self.paper_gap)),
            format!("ink drying wait: level {} (1–5)", or(&self.dry_level)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS_PRINT: &str = include_str!("../docs/ivec-samples/status_print.xml");
    const CONFIG_DEVICE: &str = include_str!("../docs/ivec-samples/configuration_device.xml");

    #[test]
    fn parses_real_print_status() {
        let s = parse_print_status(STATUS_PRINT);
        assert_eq!(s.status.as_deref(), Some("idle"));
        assert_eq!(s.status_detail, None);
        assert_eq!(s.support_code, None);
        assert_eq!(s.paper_size.as_deref(), Some("iso_a4_210x297mm"));
        assert_eq!(s.paper_type.as_deref(), Some("stationery"));
        assert_eq!(s.waste_ink, Some(60));
        assert_eq!(s.waste_model.as_deref(), Some("MC-G04"));
    }

    #[test]
    fn shows_detail_only_when_present() {
        let idle = parse_print_status(STATUS_PRINT);
        assert!(!idle.lines().iter().any(|l| l.starts_with("support code")));
        let paused = parse_print_status(
            "<ivec:status>stopped</ivec:status><ivec:status_detail>MediaEmpty</ivec:status_detail>\
             <ivec:current_support_code>1000</ivec:current_support_code>",
        );
        assert!(paused.lines().contains(&"support code: 1000".to_string()));
    }

    #[test]
    fn explains_paper_jam() {
        let jam = parse_print_status(
            "<ivec:status>notready</ivec:status><ivec:status_detail>MediaJam</ivec:status_detail>\
             <ivec:current_support_code>1300</ivec:current_support_code>",
        );
        assert!(jam.lines().iter().any(|l| l.starts_with("meaning:") && l.contains("paper jam")));
    }

    #[test]
    fn parses_real_settings() {
        let s = parse_settings(CONFIG_DEVICE);
        assert_eq!(s.auto_power_on.as_deref(), Some("OFF"));
        assert_eq!(s.auto_power_off.as_deref(), Some("ON"));
        assert_eq!(s.auto_power_off_minutes.as_deref(), Some("240"));
        assert_eq!(s.quiet_mode.as_deref(), Some("OFF"));
        assert_eq!(s.paper_gap.as_deref(), Some("auto"));
        assert_eq!(s.dry_level.as_deref(), Some("3"));
        let lines = s.lines();
        assert!(lines.contains(&"auto power off:  ON, after 240 min".to_string()));
        assert!(lines.contains(&"quiet mode:      OFF (schedule 21:00–07:00)".to_string()));
    }
}
