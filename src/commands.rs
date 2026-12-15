//! Maintenance operations and the per-model table of captured command bytes.
//!
//! The bytes are never guessed: each entry is filled from a USB capture of
//! the Windows utility (see `canon-util decode --toml`). An empty entry means
//! "not captured yet", and the tool refuses to run it.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use serde::Deserialize;

pub const BUILTIN_TABLE: &str = include_str!("../commands/g2730.toml");

/// Which print head a cleaning operation targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum Group {
    #[default]
    All,
    Black,
    Color,
}

impl fmt::Display for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Group::All => "all",
            Group::Black => "black",
            Group::Color => "color",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    NozzleCheck,
    Clean(Group),
    DeepClean(Group),
    /// Canon calls this "System Cleaning".
    InkFlush(Group),
    AlignAuto,
    AlignManualPattern,
    BottomPlateClean,
    RollerClean,
}

impl Op {
    pub const ALL: [Op; 14] = [
        Op::NozzleCheck,
        Op::Clean(Group::All),
        Op::Clean(Group::Black),
        Op::Clean(Group::Color),
        Op::DeepClean(Group::All),
        Op::DeepClean(Group::Black),
        Op::DeepClean(Group::Color),
        Op::InkFlush(Group::All),
        Op::InkFlush(Group::Black),
        Op::InkFlush(Group::Color),
        Op::AlignAuto,
        Op::AlignManualPattern,
        Op::BottomPlateClean,
        Op::RollerClean,
    ];

    /// Key of this operation in the command table.
    pub fn key(self) -> String {
        match self {
            Op::NozzleCheck => "nozzle-check".into(),
            Op::Clean(g) => format!("clean.{g}"),
            Op::DeepClean(g) => format!("deep-clean.{g}"),
            Op::InkFlush(g) => format!("ink-flush.{g}"),
            Op::AlignAuto => "align.auto".into(),
            Op::AlignManualPattern => "align.manual-pattern".into(),
            Op::BottomPlateClean => "bottom-plate-clean".into(),
            Op::RollerClean => "roller-clean".into(),
        }
    }

    /// Operations that use a lot of ink and fill the waste ink absorber.
    pub fn is_heavy(self) -> bool {
        matches!(self, Op::DeepClean(_) | Op::InkFlush(_))
    }

    /// Operations that pump ink into the waste ink absorber (logged per printer).
    pub fn uses_ink(self) -> bool {
        matches!(self, Op::Clean(_) | Op::DeepClean(_) | Op::InkFlush(_))
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.key())
    }
}

#[derive(Debug, Deserialize)]
pub struct CommandTable {
    pub printer: PrinterSection,
    #[serde(default)]
    pub ops: BTreeMap<String, OpEntry>,
}

#[derive(Debug, Deserialize)]
pub struct PrinterSection {
    /// Accepted values of the device ID's MDL field (substring, case-insensitive).
    pub models: Vec<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct OpEntry {
    /// Capture file the bytes were taken from.
    #[serde(default)]
    pub source: Option<String>,
    /// Bulk OUT payloads, in order, as hex (whitespace ignored).
    #[serde(default)]
    pub packets: Vec<String>,
    /// How long to wait for a reply after the last packet.
    #[serde(default)]
    pub reply_wait_ms: Option<u64>,
}

impl CommandTable {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let text = match path {
            Some(p) => std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?,
            None => BUILTIN_TABLE.to_string(),
        };
        toml::from_str(&text).context("parsing command table")
    }

    pub fn supports_model(&self, model: &str) -> bool {
        let model = model.to_ascii_lowercase();
        self.printer.models.iter().any(|m| model.contains(&m.to_ascii_lowercase()))
    }

    pub fn entry(&self, op: Op) -> Result<&OpEntry> {
        self.ops.get(&op.key()).ok_or_else(|| anyhow!("command table has no entry for {op}"))
    }

    /// The bytes to send for `op`, or an error if it has not been captured yet.
    pub fn packets(&self, op: Op) -> Result<Vec<Vec<u8>>> {
        let entry = self.entry(op)?;
        if entry.packets.is_empty() {
            bail!(
                "{op} has not been captured yet. Capture it from the Windows utility and add it \
                 to commands/g2730.toml (see README: Capturing commands)"
            );
        }
        entry
            .packets
            .iter()
            .enumerate()
            .map(|(i, h)| decode_hex(h).with_context(|| format!("{op}: packet {i} is not valid hex")))
            .collect()
    }
}

pub fn decode_hex(s: &str) -> Result<Vec<u8>> {
    let digits: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !digits.len().is_multiple_of(2) {
        bail!("odd number of hex digits");
    }
    digits
        .chunks(2)
        .map(|pair| {
            let s = std::str::from_utf8(pair)?;
            u8::from_str_radix(s, 16).map_err(|_| anyhow!("bad hex byte {s:?}"))
        })
        .collect()
}

pub fn encode_hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_table_has_every_op() {
        let table = CommandTable::load(None).unwrap();
        for op in Op::ALL {
            assert!(table.ops.contains_key(&op.key()), "missing {op}");
        }
    }

    #[test]
    fn uncaptured_op_is_refused() {
        let table: CommandTable =
            toml::from_str("[printer]\nmodels=[\"G2730\"]\n[ops.\"nozzle-check\"]\npackets=[]\n").unwrap();
        assert!(table.packets(Op::NozzleCheck).unwrap_err().to_string().contains("not been captured"));
    }

    #[test]
    fn captured_op_decodes() {
        let table: CommandTable = toml::from_str(
            "[printer]\nmodels=[\"G2730\"]\n[ops.\"clean.black\"]\npackets=[\"1b 5b4b\", \"00\"]\n",
        )
        .unwrap();
        assert_eq!(table.packets(Op::Clean(Group::Black)).unwrap(), vec![vec![0x1b, 0x5b, 0x4b], vec![0]]);
    }

    #[test]
    fn model_match_is_substring_and_case_insensitive() {
        let table = CommandTable::load(None).unwrap();
        assert!(table.supports_model("G2030 series"));
        assert!(table.supports_model("Canon G2730 series"));
        assert!(!table.supports_model("MG3600 series"));
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(decode_hex(&encode_hex(&[0, 0xab, 0xff])).unwrap(), vec![0, 0xab, 0xff]);
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
    }
}
