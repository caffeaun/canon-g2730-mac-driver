# canon-util — TODO

Goal: a native macOS tool, written in Rust, that does everything the Windows Canon
utility does for the Canon G2730 (2 printers). Printing itself already works
driverless over IPP-over-USB; this project covers maintenance, settings and status.

Rule: never send guessed bytes to the printer. Every maintenance/settings command
comes from a USB capture of the Windows utility, stored in `commands/g2730.toml`.

## Phase 0 — Project setup
- [x] TODO.md
- [x] Cargo project `canon-util` (binary), clap CLI
- [x] README.md / CLAUDE.md

## Phase 1 — Transport & discovery (no printer commands yet)
- [x] Discover Canon USB printers (vendor 0x04a9, printer interface class 7) with `nusb`
- [x] Read IEEE 1284 Device ID (standard printer-class request, read-only)
- [x] Select printer by `--serial` when more than one is attached
- [x] Send raw bytes to bulk OUT endpoint, read bulk IN reply
- [x] Verify on a real G2730: USB 04a9:1106, interface 1 alt 0, protocol 2 (bidi), EP OUT 0x01 / IN 0x82
- [x] macOS ippusb does NOT block us: claiming interface 1 works while the ippusb queue exists
- [x] G2730 reports `MDL:G2030 series`, `CMD:IVEC`, `VER:1.010`, `CID:CA_IVEC1TYPE4_IJP`. Table models updated. The existing `Canon G2030 series` ippusb queue IS this printer (serial ABC123)
- [x] Command language is IVEC (Canon's XML command set), confirmed on the printer

## Phase 1b — Canon Linux driver findings (no VM needed)
- [x] Canon cnijfilter2-source-6.81-1 supports the G2030 (`ppd/canong2030.ppd`)
- [x] Decoded the PPD's maintenance capability (nibble a–p, XOR 0x39): Cleaning type regular(all,group1,group2) / deep(all,group1) / choke(all,group1,group2); RollerCleaning roller / platen; TestPrint nozzle_check / manual_registration / half_auto_registration / regi_check
- [x] IVEC XML templates found as text in Canon's library (Cleaning, TestPrint, StartJob/EndJob, GetStatus, GetCapability, PowerOff, SetConfiguration)
- [x] `canon-util query <capability|status|configuration> [service]` — read-only IVEC query (template matches Canon byte-for-byte, tested)
- [x] Sent `query capability maintenance` to the printer: reply matches the PPD exactly → IVEC XML goes over USB unframed, replies come back as XML on bulk IN
- [x] Reply timing: every bulk IN read returns a document; while the printer prepares a reply it answers reads with GetStatusResponse. `query` reads (200 ms apart, 15 s deadline) until the matching `<op>Response` arrives. Draining doesn't work (the printer always has a status to send)
- [x] Live GetStatus works too (seen in the stale reply): status idle, waste ink MC-G04 30%, A4 stationery loaded, pvinfo_print 2237
- [ ] Find which of group1/group2 is black vs color before any per-group cleaning
- [x] Wire format: plain XML, no framing. Use the FULL job sequence (StartJob w/ host_environment + SetJobConfiguration) — minimal StartJob is accepted but test prints come out blank
- Running Canon's closed Linux library in Docker was blocked — don't retry; not needed

## Phase 2 — Capture the Windows utility (optional now) (needs user, Windows emulator + USBPcap)
- [x] `canon-util decode <file.pcapng>` — print bulk OUT payloads (hex + ASCII) from USBPcap captures
- [ ] Capture each function once (one `.pcapng` per function):
  - [ ] Nozzle Check
  - [ ] Cleaning — All / Black / Color
  - [ ] Deep Cleaning — All / Black / Color
  - [ ] System Cleaning (ink flush) — All / Black / Color
  - [ ] Print Head Alignment — auto
  - [ ] Print Head Alignment — manual (pattern print + sending chosen values)
  - [ ] Bottom Plate Cleaning
  - [ ] Roller Cleaning
  - [ ] Auto Power On / Auto Power Off settings
  - [ ] Quiet Mode
  - [ ] Custom Settings (paper abrasion, ink drying wait time, …)
  - [ ] Status Monitor (ink levels / errors) — capture IN traffic too
- [ ] Decode captures and fill `commands/g2730.toml`

## Phase 3 — Maintenance commands
- [x] IVEC maintenance job runner: StartJob → op → EndJob, each step must answer `<ivec:response>OK`, EndJob always sent
- [x] nozzle-check prints the real pattern with Canon's full job sequence (minimal StartJob gave blank pages). First run: blank page + printer dropped off USB; second run after cleaning: stayed connected
- [x] clean (all, regular) works and is logged
- [ ] EndJob after TestPrint: read fails with IOKit 0xe00002ed (printer busy printing). Consider sending EndJob without waiting, or retry the read after idle
- [x] Handle the printer going busy/silent during a job (EndJob failure is a warning; wait_until_idle polls)
- [x] Command table loaded from `commands/g2730.toml`; refuse to run missing entries
- [x] CLI: `nozzle-check`, `clean`, `deep-clean`, `ink-flush` (`--group all|black|color`)
- [x] Confirmation prompt for deep-clean / ink-flush
- [x] Local flush log per printer serial (`~/Library/Application Support/canon-util/`)
- [x] `canon-util history` to show the flush log
- [x] CLI: `align [--manual]`, `bottom-plate-clean`, `roller-clean`, `table`
- [ ] Manual alignment: send the chosen pattern values (needs capture)
- [ ] Test each command on a real printer: nozzle-check ✅ (full seq), clean ✅ + ink-flush ✅ (both with the OLD minimal seq; re-test clean with full seq next time it's needed)

## Phase 4 — Settings
- [x] Read settings: `query configuration device` (sample in docs/ivec-samples/). Current: autopoweron OFF, autopoweroff ON 240 min, silentmode OFF (21:00–07:00), papergap auto, drylevel 3, manual registration A–T
- [x] Allowed values from `query capability device`: autopoweron ON/OFF; autopoweroff ON/OFF + 15/30/60/120/240; silentmode ON/OFF/time + start/end; papergap auto/wide; drylevel 1–5; registration ranges
- [x] `settings` command: pretty view of configuration (tested on real reply)
- [ ] `set …` via SetConfiguration servicetype=device — need the exact XML shape (only the PLI-agreement template is in Canon's lib); confirm before writing anything

## Phase 5 — Status
- [x] `watch` mode: poll status, print changes incl. support codes + hints
- [x] `canon-util status`: state, ink, waste ink absorber via `ipptool` against the CUPS queue (found by serial in the ippusb uri)
- [x] Waste ink level shown in the deep-clean / ink-flush confirmation
- [x] `status` is live over IVEC; when the printer refuses commands it reads the status the printer pushes anyway; CUPS values only as last fallback
- [ ] Ink levels are -2 (no sensor on MegaTank) — nothing more to get here

## Phase 6 — Optional
- [ ] Menu-bar app on top of the same core
- [x] Universal (arm64 + x86_64) release binary, ad-hoc signed, built by scripts/build-release.sh with path remapping (no local paths in the binary)
- [ ] Developer ID signing + notarization (needs an Apple Developer account)
- [ ] Test the x86_64 slice on an Intel Mac or with Rosetta (not installed here)

## Out of scope
- Ink absorber reset (error 5B00) — needs Canon Service Tool / service mode
- Per-single-colour flush (C/M/Y share one head — hardware limit)

## Log
- 2026-12-15: Release v0.1.0: universal binary attached to GitHub release. First build leaked /Users/<name>/ build paths (152 strings) — fixed with --remap-path-prefix before upload.
- 2026-12-15: Published: https://github.com/caffeaun/canon-g2730-mac-driver (public, MIT). Real serials replaced with fakes (ABC123 / XXXX00000) before publishing.
- 2026-12-15: NOZZLE CHECK FIXED. Full Canon sequence (StartJob w/ job_description + host_environment=mac, SetJobConfiguration maintenance w/ datetime, TestPrint, EndJob; jobID 00000002) → all OK, pattern printed perfectly (user: "perfect"). The minimal StartJob made the printer feed a blank page. All maintenance ops (clean, ink-flush, nozzle-check) now use the full sequence via one runner. Earlier the printer did report a real MediaJam (1300) between successful commands — cleared by user.
- 2026-12-15: The "jam" shown by the fallback was a queued OLD status: right after, `settings` worked and `status` said idle. Fallback now reads up to 10 docs, keeps the newest, and labels it "may be out of date". Printer idle, settings read live OK.
- 2026-12-15: Built `status` (live IVEC, falls back to unsolicited status read, then CUPS), `settings`, `watch`. Found the printer refusing all writes (bulk OUT timeout) while answering reads: status notready / MediaJam / support code 1300 (paper jam at output). That is probably also what paused job 784. Exchange now retries a write after reading pending replies.
- 2026-12-15: After the flush: test page (job 783) — CYAN PROPER, printer fixed. User then printed a real 4-page job (784): 2 pages fine, then the printer paused with an alarm icon, no code; CUPS said `other-error`; pressing Start/Resume finished the job (4/4). Afterwards IVEC status is clean (no support code). Cause unknown (maybe a one-off post-flush warning). If it recurs: read `query status print` WHILE paused, before Resume.
- 2026-12-15: User: C/M/Y ink TUBES only partly filled (black full) → air in color lines. User chose ink flush via IVEC Cleaning type=choke inkgroup=all (type mapping unconfirmed). Result: StartJob OK, Cleaning OK, busy ~6–7 min (vs 75 s for regular) → choke ≈ System Cleaning / ink flush (likely). Waste ink 30% → 60% (high mark 80%) from ONE flush. Tool refuses ink flush when waste + 30 ≥ 80 unless --force (unit-tested; not tested against the printer on purpose).
- 2026-12-15: Comparison test page via macOS lp (driverless, job 782): black text, M, Y, K blocks perfect; cyan block came out light pink → CYAN not firing (only the M share of sRGB cyan printed). Conclusions: (1) printer is fine except cyan; (2) our nozzle-check is WRONG — real pattern would show K/M/Y, ours printed fully blank twice. Suspect minimal StartJob + missing SetJobConfiguration. Next: Canon's full sequence (StartJob w/ job_description + host_environment, SetJobConfiguration maintenance w/ datetime, TestPrint, EndJob).
- 2026-12-15: Printer came back after power cycle + direct port (took ~5 min to reappear). `clean` (Cleaning regular/all) → OK, ~75 s busy, back to idle, stayed on USB. 2nd nozzle-check → TestPrint OK; EndJob read again failed with 0xe00002ed but printer stayed connected and idle. Waiting for user to report the 2nd pattern.
- 2026-12-15: Bug fixed: wait_until_idle queried device status, which has no <ivec:status>; now queries print status.
- 2026-12-15: FIRST PHYSICAL COMMAND. nozzle-check via IVEC (StartJob bidi=1 → TestPrint nozzle_check → EndJob, maintenance, jobID 00000001). StartJob OK, TestPrint OK; EndJob sent but read failed with IOKit 0xe00002ed (not responding), then the printer vanished from USB entirely. User: a page fed and printed completely BLANK (white). Command works; no ink reached paper from either head → suspect ink supply (tanks, valve, air) before clogging. Printer still off USB afterwards.
- 2026-12-15: Read-only queries all work: capability/status/configuration for device + maintenance. Samples saved in docs/ivec-samples/.
- 2026-12-15: First commands sent to the printer (read-only GetCapability maintenance, twice). Wire format confirmed.
- 2026-12-15: Disk filled up (ENOSPC) mid-session; user freed space. `gcc:14` Docker image was pulled for the blocked plan and is no longer needed.
- 2026-12-15: `status` built and tested on ABC123: waste ink (MC) 30%, high mark 80%. CUPS queue `Canon_G2030_series` found paused ("Unable to add document to print job") — user resumed it with cupsenable; now idle, no jobs pending.
- 2026-12-15: User has only ONE printer available (serial ABC123). Skip second-printer checks; `--serial` stays for the future but is not tested.
- 2026-12-15: First real-printer test. `list` and `info` work on printer serial ABC123 (read-only, nothing sent). Second printer not tested yet.
- 2026-12-15: Phases 0, 1 (code) and 3 (CLI) built. 13 unit tests pass; clippy clean. Smoke-tested `decode` → `--toml` → `--dry-run` with a synthetic USBPcap file. Not yet run against a real printer. Next: user captures from Windows + plugs in a G2730.
- 2026-12-15: Project started. Found existing `Canon G2030 series` queue on `ippusb://` (driverless printing works for this family). No G2730 connected yet.
