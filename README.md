# canon-g2730-mac-driver

`canon-util` is a macOS command-line tool, written in Rust, for maintaining
a Canon PIXMA G2730 (MegaTank) printer. It does the jobs that Canon's
maintenance utility only does on Windows: nozzle check, head cleaning, ink
flush, live status and reading the printer's settings.

Printing itself does not need this tool. macOS prints to the G2730 without a
driver, over IPP-over-USB.

> [!WARNING]
> This is an unofficial tool, and Canon does not support it. Maintenance
> commands use real ink and fill the printer's waste ink absorber. Read
> [Ink and the waste ink absorber](#ink-and-the-waste-ink-absorber) before
> you use the cleaning commands.

## What works

All of these were tested on a real G2730 (firmware 1.010) connected by USB.

| Command | What it does | Status |
|---|---|---|
| `status` | Live state, errors with Canon support code, paper and waste ink level | Works |
| `settings` | Auto power on/off, quiet mode, paper gap and ink drying wait | Works (read only) |
| `watch` | Prints every status change while you print | Works |
| `nozzle-check` | Prints the nozzle check pattern | Works |
| `clean` | Print head cleaning, all colors | Works |
| `ink-flush` | Ink flush ("System Cleaning"), all colors | Works |
| `history` | Local log of cleaning runs per printer | Works |
| `query` | Sends a read-only IVEC query and prints the raw XML reply | Works |
| `clean --group black/color` | Cleaning of one print head | Not yet |
| `deep-clean` | Deep cleaning | Not yet |
| `align` | Print head alignment | Not yet |
| `roller-clean`, `bottom-plate-clean` | Roller and bottom plate cleaning | Not yet |
| Changing settings | Writing quiet mode, auto power and so on | Not yet |

Commands marked "Not yet" refuse to run. The tool never sends a command that
has not been confirmed. See [How it works](#how-it-works) and `TODO.md`.

## Requirements

- macOS on Apple silicon or Intel
- A Canon G2730 connected by USB. Over USB the printer identifies itself as
  **"G2030 series"** (USB ID `04a9:1106`), so macOS lists it under that name.
- [Rust](https://rustup.rs) 1.88 or later, to build

Other Canon printers that use the IVEC command set (`CMD:IVEC` in their USB
device ID) may work. Only the G2730 has been tested. The tool refuses other
models unless you pass `--force`.

## Install

### Download the executable

The [latest release](https://github.com/caffeaun/canon-g2730-mac-driver/releases/latest)
has a universal binary for Apple silicon and Intel Macs.

```sh
curl -LO https://github.com/caffeaun/canon-g2730-mac-driver/releases/latest/download/canon-util-0.1.0-macos-universal.tar.gz
tar -xzf canon-util-0.1.0-macos-universal.tar.gz
xattr -d com.apple.quarantine canon-util 2>/dev/null || true
sudo mv canon-util /usr/local/bin/
canon-util --version
```

The binary has an ad-hoc signature and is not notarized. If you download it
with a browser, macOS blocks it the first time. The `xattr` command above
removes the block. You can also right-click the file in Finder and choose
**Open**.

To check the download, compare its SHA-256 with the `.sha256` file in the
release:

```sh
shasum -a 256 canon-util-0.1.0-macos-universal.tar.gz
```

### Build from source

```sh
git clone https://github.com/caffeaun/canon-g2730-mac-driver.git
cd canon-g2730-mac-driver
cargo build --release
sudo cp target/release/canon-util /usr/local/bin/   # optional
```

`scripts/build-release.sh` builds the universal binary and the release archive
in `dist/`. It needs both macOS targets:
`rustup target add aarch64-apple-darwin x86_64-apple-darwin`.

## Usage

Check that the Mac sees the printer:

```sh
$ canon-util list
G2030 series [04a9:1106] serial=ABC123
```

Read its status and settings:

```sh
$ canon-util status
printer (live):
  state:        idle
  paper:        iso_a4_210x297mm / stationery
  waste ink:    60% (MC-G04)
  ink levels:   not measured (MegaTank has no ink sensors; check the tanks)

$ canon-util settings
auto power on:   OFF
auto power off:  ON, after 240 min
quiet mode:      OFF (schedule 21:00–07:00)
paper gap:       auto
ink drying wait: level 3 (1–5)
```

Print a nozzle check, and clean the heads if lines are missing:

```sh
canon-util nozzle-check
canon-util clean
canon-util nozzle-check
```

Each maintenance command waits until the printer is idle again before it
returns.

### All commands

```text
canon-util list                     connected Canon printers
canon-util info                     USB device ID and interface
canon-util status                   live state, errors, paper, waste ink
canon-util settings                 printer settings
canon-util watch [--interval 3]     print every status change (Ctrl-C to stop)
canon-util nozzle-check             print the nozzle check pattern
canon-util clean                    print head cleaning (all colors)
canon-util ink-flush                ink flush / System Cleaning (all colors)
canon-util history                  cleaning runs logged per printer
canon-util query <capability|status|configuration> [device|maintenance|print]
                                    read-only IVEC query, prints the XML reply
canon-util decode <file.pcapng>     decode a USBPcap capture (for development)
```

Global options:

| Option | Meaning |
|---|---|
| `--serial X` | Pick a printer when more than one is connected |
| `--dry-run` | Print the commands that would be sent; don't touch the printer |
| `-y`, `--yes` | Skip the confirmation before an ink flush |
| `--force` | Skip the model check and the waste ink safety check |

## Ink and the waste ink absorber

Cleaning pushes ink through the print heads into the waste ink absorber, a
pad inside the printer. When the absorber is full, the printer stops with a
"waste ink absorber full" error (support code 5B00) that needs a service
center.

- One regular `clean` adds a little to the absorber.
- One `ink-flush` added **30 percentage points** on the test printer (from 30%
  to 60%).
- The printer's own high mark is **80%**.

So `ink-flush` reads the live absorber level first, and refuses when one more
flush would reach 80%. Use `canon-util status` to see the level. `history`
shows how many cleanings and flushes each printer has had.

Canon's recommended order:

1. Print a nozzle check.
2. If lines are missing, clean, then print another nozzle check. Do this up to
   two times.
3. If lines are still missing, use deep cleaning, then wait 24 hours.
4. Use an ink flush only when ink is not reaching the heads at all, for
   example when air has got into the ink tubes.

## How it works

The G2730 uses Canon's **IVEC** command set. IVEC commands are plain XML
documents sent to the printer's USB printer interface (interface 1, bulk
OUT `0x01`). The printer answers with XML on bulk IN `0x82`. There is no
binary framing.

```xml
<?xml version="1.0" encoding="utf-8" ?>
<cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/">
  <ivec:contents>
    <ivec:operation>GetStatus</ivec:operation>
    <ivec:param_set servicetype="print"></ivec:param_set>
  </ivec:contents>
</cmd>
```

A maintenance operation is a job of four commands. Each one must answer
`<ivec:response>OK</ivec:response>` before the next is sent:

1. `StartJob`, with a job description and host environment
2. `SetJobConfiguration`, with the date and time
3. the operation: `TestPrint` (nozzle check) or `Cleaning` (clean, ink flush)
4. `EndJob`

With a shorter `StartJob` the printer accepts the job but feeds a blank page.

Every read from the printer returns a document. While the printer prepares a
reply it answers with its current status, so the tool keeps reading until
the reply it asked for arrives.

### Where the commands come from

The tool only sends commands from two kinds of source:

- **Canon's own Linux driver.** Canon publishes `cnijfilter2` (6.81), which
  supports the G2030 series. The IVEC XML templates are taken from that
  package. Its `canong2030.ppd` file holds the printer's maintenance
  capability list in an encoded form. The decoded list names the operations
  the printer supports: `Cleaning` types `regular`, `deep` and `choke`;
  `RollerCleaning`; and the `TestPrint` types.
- **The printer itself.** Every template was checked against the printer's
  replies. Sample replies are in [`docs/ivec-samples/`](docs/ivec-samples),
  with serial numbers replaced.

`ink-flush` sends `Cleaning` with type `choke`. Canon does not label `choke`
as the ink flush. It took six to seven minutes on the printer and added 30
points to the waste ink absorber, so it is most likely the ink flush. A
regular clean takes about 75 seconds.

The [SANE `pixma` backend](https://gitlab.com/sane-project/backends) sends the
same plain-XML IVEC commands over USB to Canon scanners, which confirmed the
wire format.

## Troubleshooting

**`no Canon USB printer found`**: macOS does not see the printer. Check that
it is on. Then unplug the USB cable from the Mac or hub and plug it in again,
preferably into a port on the Mac itself.

**`printer is not accepting commands`**: the printer has an error, often a
paper jam (support code 1300) or no paper (1000). `status` shows the last
status the printer reported. Fix the problem on the printer and press
Stop/Resume.

**A print stops with the alarm icon**: run `canon-util watch` while you print.
It shows the support code at the moment the printer stops.

**`claiming USB interface … another program may be using the printer`**: a
print job may be running. Wait for it to finish.

**The macOS print queue is paused**: run `cupsenable <queue name>`.
`lpstat -p` lists the queue names.

## Development

```sh
cargo test     # unit tests, including parsing of real printer replies
cargo clippy --all-targets
```

| Path | Contents |
|---|---|
| `src/usb.rs` | USB discovery, interface claim, IEEE 1284 device ID, bulk transfers |
| `src/ivec.rs` | IVEC XML templates and reply parsing |
| `src/report.rs` | Readable status and settings |
| `src/main.rs` | Command line, maintenance job runner, safety checks |
| `src/status.rs` | Fallback status from the macOS print system (CUPS) |
| `src/flushlog.rs` | Per-printer cleaning log |
| `src/capture.rs` | USBPcap capture decoder |
| `commands/g2730.toml` | Model list, and command bytes for captured operations |
| `docs/ivec-samples/` | Real IVEC replies from a G2730 |
| `scripts/build-release.sh` | Builds the universal release binary and archive |
| `TODO.md` | Progress, findings and open items |

### Adding the missing operations

The missing operations need command bytes from Canon's Windows utility:

1. In a Windows VM with the printer passed through, install
   [Wireshark](https://www.wireshark.org/) with USBPcap.
2. Capture one operation at a time, for example System Cleaning → Color.
3. Decode the capture on the Mac:

   ```sh
   canon-util decode system-cleaning-color.pcapng --device 5
   ```

Because the commands are XML, a capture shows the operation and its
parameters directly. One capture of a black-only or color-only cleaning
would show which of the printer's `group1` and `group2` is black.

## Disclaimer

This project is not affiliated with or endorsed by Canon Inc. Canon, PIXMA
and MegaTank are trademarks of Canon Inc. Use this tool at your own risk.
Maintenance commands use ink and can fill the waste ink absorber.

## License

[MIT](LICENSE)
