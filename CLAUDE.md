# canon-util — notes for Claude

Rust CLI that replaces the Windows Canon utility for the Canon G2730 on macOS.

- Read `TODO.md` before each task and update it after.
- **Never put guessed command bytes in `commands/g2730.toml`.** Every entry must
  come from a USBPcap capture of the Windows utility (`canon-util decode --toml`).
  Wrong bytes go to real printers.
- Test with `cargo test` and `--dry-run`. The user owns two G2730s; don't
  send commands to a real printer unless the user asks.

## Layout

| File | Purpose |
|---|---|
| `src/main.rs` | clap CLI, op runner, `decode` / `table` / `history` |
| `src/usb.rs` | Discovery (Canon VID 0x04a9, printer class 7), interface claim, IEEE 1284 device ID, bulk send/read |
| `src/capture.rs` | USBPcap `.pcap` / `.pcapng` parser (link type 249) |
| `src/commands.rs` | `Op` / `Group`, command table loader (table is embedded with `include_str!`) |
| `src/status.rs` | `status` via `lpstat` + `ipptool` against the CUPS queue (read-only) |
| `src/ivec.rs` | IVEC XML templates (verbatim from Canon's lib), reply splitting |
| `src/flushlog.rs` | Per-serial log of cleaning runs (JSON in Application Support) |
| `commands/g2730.toml` | Captured command bytes per operation |

## Notes

- Interface choice: printer-class alt settings with protocol 2 (bidirectional)
  are preferred over protocol 1. Protocol 4 (IPP-over-USB) is skipped because
  macOS ippusb uses it.
- The user has ONE printer: G2730, serial ABC123, reports `MDL:G2030 series`, `CMD:IVEC`.
- IVEC: plain XML over USB, no framing. Reads always return a doc (status while busy) — read until `<op>Response`. Don't "drain" the IN pipe: it never empties.
- Maintenance jobs MUST use the full sequence (`run_maintenance_job`): StartJob with job_description + host_environment, SetJobConfiguration (datetime), op, EndJob, jobID 00000002. The minimal StartJob makes test prints come out blank.
- Don't chain a printer command after `status` with `&&`: `status` exits 0 even when it falls back to an old status.
- Command sources allowed: USB captures, or Canon's own published driver (cnijfilter2) verified against the printer. Never invent XML.
- Op keys in the table must match `Op::key()`. A test checks that every `Op` is present.
