//! Local log of cleaning/flush runs per printer serial, so you can see how
//! much ink has gone into each printer's waste ink absorber.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::commands::Op;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub serial: String,
    pub op: String,
    /// Seconds since the Unix epoch.
    pub at: u64,
}

pub fn default_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("canon-util")
        .join("flush-log.json")
}

pub fn load(path: &PathBuf) -> Result<Vec<Entry>> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn record(path: &PathBuf, serial: &str, op: Op) -> Result<()> {
    let mut entries = load(path)?;
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    entries.push(Entry { serial: serial.to_string(), op: op.key(), at });
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&entries)?)?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Entries for one serial, oldest first.
pub fn for_serial<'a>(entries: &'a [Entry], serial: &'a str) -> impl Iterator<Item = &'a Entry> {
    entries.iter().filter(move |e| e.serial == serial)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Group;

    #[test]
    fn record_appends_and_filters_by_serial() {
        let dir = std::env::temp_dir().join(format!("canon-util-test-{}", std::process::id()));
        let path = dir.join("log.json");
        let _ = std::fs::remove_dir_all(&dir);

        assert!(load(&path).unwrap().is_empty());
        record(&path, "AAA", Op::InkFlush(Group::Black)).unwrap();
        record(&path, "BBB", Op::Clean(Group::All)).unwrap();
        record(&path, "AAA", Op::DeepClean(Group::Color)).unwrap();

        let entries = load(&path).unwrap();
        let ops: Vec<&str> = for_serial(&entries, "AAA").map(|e| e.op.as_str()).collect();
        assert_eq!(ops, ["ink-flush.black", "deep-clean.color"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
