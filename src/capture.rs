//! Decode USBPcap captures (`.pcap` from USBPcapCMD or `.pcapng` from Wireshark)
//! taken on Windows while the Canon utility runs.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{Context, Result, bail};
use pcap_file::DataLink;
use pcap_file::pcap::PcapReader;
use pcap_file::pcapng::{Block, PcapNgReader};

const PCAPNG_MAGIC: [u8; 4] = [0x0a, 0x0d, 0x0d, 0x0a];
const USBPCAP_MIN_HEADER: usize = 27;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Isochronous,
    Interrupt,
    Control,
    Bulk,
    Other(u8),
}

impl Transfer {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Isochronous,
            1 => Self::Interrupt,
            2 => Self::Control,
            3 => Self::Bulk,
            v => Self::Other(v),
        }
    }
}

/// One USB transfer that carried data, from the host's point of view.
#[derive(Debug, Clone)]
pub struct UsbRecord {
    /// Seconds since the first packet of the capture.
    pub time: f64,
    pub bus: u16,
    pub device: u16,
    pub endpoint: u8,
    pub transfer: Transfer,
    /// True for host → device data (bulk/interrupt OUT, control SETUP/OUT data).
    pub host_to_device: bool,
    /// Control transfers: 0 = setup, 1 = data, 2 = status, 3 = complete.
    pub control_stage: Option<u8>,
    pub data: Vec<u8>,
}

/// Parse one USBPcap packet (link type 249). Returns `None` for packets
/// that carry no payload in the direction that matters.
pub fn parse_usbpcap(packet: &[u8], time: f64) -> Option<UsbRecord> {
    if packet.len() < USBPCAP_MIN_HEADER {
        return None;
    }
    let header_len = usize::from(u16::from_le_bytes([packet[0], packet[1]]));
    if header_len < USBPCAP_MIN_HEADER || header_len > packet.len() {
        return None;
    }
    let info = packet[16];
    let bus = u16::from_le_bytes([packet[17], packet[18]]);
    let device = u16::from_le_bytes([packet[19], packet[20]]);
    let endpoint = packet[21];
    let transfer = Transfer::from_u8(packet[22]);
    let data = packet[header_len..].to_vec();
    if data.is_empty() {
        return None;
    }
    let is_completion = info & 0x01 != 0; // PDO → FDO: the device's answer
    let ep_in = endpoint & 0x80 != 0;

    let (host_to_device, control_stage) = match transfer {
        Transfer::Control => {
            let stage = (header_len > USBPCAP_MIN_HEADER).then(|| packet[27]);
            // SETUP packets and OUT data are sent by the host; IN data comes back on completion.
            (!is_completion, stage)
        }
        _ => {
            // Bulk/interrupt OUT data rides on the request; IN data on the completion.
            if ep_in == is_completion {
                (!ep_in, None)
            } else {
                return None;
            }
        }
    };
    Some(UsbRecord { time, bus, device, endpoint, transfer, host_to_device, control_stage, data })
}

pub fn read_capture(path: &Path) -> Result<Vec<UsbRecord>> {
    let mut file = BufReader::new(File::open(path).with_context(|| format!("opening {}", path.display()))?);
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).context("reading capture header")?;
    let file = BufReader::new(File::open(path)?);
    if magic == PCAPNG_MAGIC { read_pcapng(file) } else { read_pcap(file) }
}

fn read_pcap(file: impl Read) -> Result<Vec<UsbRecord>> {
    let mut reader = PcapReader::new(file).context("not a pcap or pcapng file")?;
    let datalink = reader.header().datalink;
    if datalink != DataLink::USBPCAP {
        bail!("capture link type is {datalink:?}, expected USBPCAP (capture with USBPcap on Windows)");
    }
    let mut out = Vec::new();
    let mut start = None;
    while let Some(pkt) = reader.next_packet() {
        let pkt = pkt.context("reading pcap packet")?;
        let t = pkt.timestamp().as_secs_f64();
        let t0 = *start.get_or_insert(t);
        out.extend(parse_usbpcap(pkt.data(), t - t0));
    }
    Ok(out)
}

fn read_pcapng(file: impl Read) -> Result<Vec<UsbRecord>> {
    let mut reader = PcapNgReader::new(file).context("reading pcapng")?;
    let mut out = Vec::new();
    let mut start = None;
    while let Some(block) = reader.next_block() {
        let (block, state) = block.context("reading pcapng block")?;
        let Block::EnhancedPacket(pkt) = block else { continue };
        let Some(iface) = state.interfaces().get(pkt.interface_id as usize) else { continue };
        if iface.linktype != DataLink::USBPCAP {
            continue;
        }
        let t = pkt.timestamp.as_secs_f64();
        let t0 = *start.get_or_insert(t);
        out.extend(parse_usbpcap(&pkt.data, t - t0));
    }
    if out.is_empty() {
        bail!("no USBPcap packets with data found (was the capture taken with USBPcap?)");
    }
    Ok(out)
}

/// Classic 16-bytes-per-line hex dump with an ASCII column.
pub fn hexdump(data: &[u8]) -> String {
    let mut s = String::new();
    for (i, chunk) in data.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let ascii: String =
            chunk.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }).collect();
        s.push_str(&format!("    {:04x}  {:<48} {}\n", i * 16, hex.join(" "), ascii));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(info: u8, endpoint: u8, transfer: u8, data: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; USBPCAP_MIN_HEADER];
        p[0..2].copy_from_slice(&(USBPCAP_MIN_HEADER as u16).to_le_bytes());
        p[16] = info;
        p[17..19].copy_from_slice(&1u16.to_le_bytes());
        p[19..21].copy_from_slice(&5u16.to_le_bytes());
        p[21] = endpoint;
        p[22] = transfer;
        p[23..27].copy_from_slice(&(data.len() as u32).to_le_bytes());
        p.extend_from_slice(data);
        p
    }

    #[test]
    fn bulk_out_request_is_kept() {
        let r = parse_usbpcap(&header(0, 0x01, 3, b"BJLSTART"), 0.0).unwrap();
        assert!(r.host_to_device);
        assert_eq!(r.transfer, Transfer::Bulk);
        assert_eq!(r.device, 5);
        assert_eq!(r.data, b"BJLSTART");
    }

    #[test]
    fn bulk_in_completion_is_kept() {
        let r = parse_usbpcap(&header(1, 0x82, 3, b"status"), 0.0).unwrap();
        assert!(!r.host_to_device);
    }

    #[test]
    fn echoed_out_completion_is_dropped() {
        assert!(parse_usbpcap(&header(1, 0x01, 3, b"x"), 0.0).is_none());
    }

    #[test]
    fn empty_and_short_packets_are_dropped() {
        assert!(parse_usbpcap(&header(0, 0x01, 3, b""), 0.0).is_none());
        assert!(parse_usbpcap(&[0u8; 10], 0.0).is_none());
    }

    #[test]
    fn hexdump_shows_ascii() {
        assert!(hexdump(b"BJL\x1b").contains("42 4a 4c 1b"));
        assert!(hexdump(b"BJL\x1b").contains("BJL."));
    }
}
