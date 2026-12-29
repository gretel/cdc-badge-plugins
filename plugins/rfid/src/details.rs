//! \file
//! \brief Technical details of a tag as text: what its answers and its
//!        configuration pages say. Pure, host-testable.
//!
//! Sources: ISO/IEC 14443-3 and -4, NXP AN10833, the NXP data sheets of
//! NTAG21x, MF0UL and MF1S50.

use crate::classic::{self, Block};
use crate::image::Page;
use crate::tag::{manufacturer, Family, Kind, PAGE_SIZE};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// What a tag answered, as far as it was asked and did answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// In the order of transmission.
    pub atqa: Option<[u8; 2]>,
    pub sak: Option<u8>,
    pub version: Vec<u8>,
    pub ats: Vec<u8>,
    /// Originality signature of NXP.
    pub signature: Vec<u8>,
    /// Number and value of each counter.
    pub counters: Vec<(u8, u32)>,
}

const SAK_ISO_DEP: u8 = 0x20;
const RANDOM_UID: u8 = 0x08;

/// Frame sizes of ISO 14443-4 by their code.
const FRAME_SIZES: [u16; 13] = [16, 24, 32, 40, 48, 64, 96, 128, 256, 512, 1024, 2048, 4096];

pub fn hex(bytes: &[u8]) -> String {
    let parts: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
    parts.join(" ")
}

fn yes_no(flag: bool) -> &'static str {
    if flag {
        "yes"
    } else {
        "no"
    }
}

/// `lines` cut into rows of a list.
pub fn rows(lines: &[String]) -> Vec<String> {
    const COLUMNS: usize = 42;
    lines
        .iter()
        .flat_map(|line| {
            let chars: Vec<char> = line.chars().collect();
            chars
                .chunks(COLUMNS)
                .map(|part| part.iter().collect())
                .collect::<Vec<String>>()
        })
        .collect()
}

/// UID, protocol and chip.
pub fn identity(kind: Kind, uid: &[u8], facts: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    out.push(format!("Kind: {}", kind.name()));
    out.push(format!("UID: {} ({} bytes)", hex(uid), uid.len()));
    match (uid, manufacturer(uid)) {
        (_, Some(name)) => out.push(format!("Chip maker: {name}")),
        ([RANDOM_UID, _, _, _], _) => out.push(String::from("UID is random")),
        ([_, _, _, _], _) => out.push(String::from("UID names no maker")),
        ([code, ..], _) => out.push(format!("Chip maker: code {code:02X}")),
        _ => {}
    }
    if let Some([low, high]) = facts.atqa {
        out.push(format!("ATQA: {high:02X} {low:02X}"));
    }
    if let Some(sak) = facts.sak {
        let part4 = yes_no(sak & SAK_ISO_DEP != 0);
        out.push(format!("SAK: {sak:02X}, ISO 14443-4: {part4}"));
    }
    out.extend(version(&facts.version));
    out.extend(ats(&facts.ats));
    for (number, value) in &facts.counters {
        out.push(format!("Counter {number}: {value}"));
    }
    if !facts.signature.is_empty() {
        out.push(format!("Signature: {}", hex(&facts.signature)));
    }
    out
}

/// GET_VERSION of NTAG21x and Ultralight EV1.
fn version(data: &[u8]) -> Vec<String> {
    let &[_, vendor, product, subtype, major, minor, size, protocol] = data else {
        return Vec::new();
    };
    let bytes = 1u32 << (size >> 1).min(31);
    let storage = match size & 1 {
        0 => format!("{bytes} bytes"),
        _ => format!("{} to {} bytes", bytes, u64::from(bytes) * 2),
    };
    alloc::vec![
        format!("Version: {}", hex(data)),
        format!(
            "Vendor {vendor:02X}, product {product:02X}.{subtype:02X}, version {major}.{minor}"
        ),
        format!("Storage: {storage}, protocol {protocol:02X}"),
    ]
}

/// ATS of ISO 14443-4.
fn ats(data: &[u8]) -> Vec<String> {
    let [_, format_byte, rest @ ..] = data else {
        return Vec::new();
    };
    let mut out = alloc::vec![format!("ATS: {}", hex(data))];
    if let Some(size) = FRAME_SIZES.get(usize::from(format_byte & 0x0F)) {
        out.push(format!("Largest frame: {size} bytes"));
    }
    let mut rest = rest;
    let mut take = |present: bool| {
        let (first, tail) = rest.split_first().filter(|_| present)?;
        rest = tail;
        Some(*first)
    };
    let ta = take(format_byte & 0x10 != 0);
    let tb = take(format_byte & 0x20 != 0);
    let tc = take(format_byte & 0x40 != 0);
    if let Some(ta) = ta {
        let fastest = |bits: u8| match bits & 0x07 {
            b if b & 4 != 0 => 848,
            b if b & 2 != 0 => 424,
            b if b & 1 != 0 => 212,
            _ => 106,
        };
        let (down, up) = (fastest(ta), fastest(ta >> 4));
        out.push(format!("Speed: {down} kbit/s to the card, {up} back"));
    }
    if let Some(tb) = tb {
        // Frame waiting time: 256 * 16 / 13.56 MHz * 2^FWI.
        let us = 302u32 << (tb >> 4);
        out.push(format!("Waiting time: {} ms", us.div_ceil(1000)));
    }
    if let Some(tc) = tc {
        let (cid, nad) = (yes_no(tc & 2 != 0), yes_no(tc & 1 != 0));
        out.push(format!("CID: {cid}, NAD: {nad}"));
    }
    if !rest.is_empty() {
        out.push(format!("Historical bytes: {}", hex(rest)));
    }
    out
}

/// First of the configuration pages of a tag with a password.
fn config_page(kind: Kind) -> Option<usize> {
    matches!(kind.family(), Some(Family::Ntag21x | Family::UltralightEv1)).then_some(())?;
    usize::from(kind.memory()?.units).checked_sub(4)
}

/// Locks, capability container and protection of a Type 2 tag.
pub fn type2(kind: Kind, pages: &[Page]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(memory) = kind.memory() {
        let user = memory.user();
        out.push(format!(
            "Pages: {} of {} bytes, user pages {} to {}",
            memory.units,
            PAGE_SIZE,
            user.start(),
            user.end()
        ));
    }
    if let Some([_, _, low, high]) = pages.get(2) {
        out.push(format!("Lock bytes: {low:02X} {high:02X}"));
        // Bits 0 to 2 freeze the lock bits, bit 3 on lock pages 3 to 15.
        let bits = u16::from_le_bytes([*low, *high]);
        let locked: Vec<String> = (3..16)
            .filter(|page| bits >> page & 1 != 0)
            .map(|page| format!("{page}"))
            .collect();
        out.push(match locked.is_empty() {
            true => String::from("Locked pages 3 to 15: none"),
            false => format!("Locked pages: {}", locked.join(", ")),
        });
    }
    if let Some(page) = pages.get(3) {
        out.push(match page {
            [0xE1, version, size, access] => format!(
                "NDEF container: version {}.{}, {} bytes, {}",
                version >> 4,
                version & 0x0F,
                usize::from(*size) * 8,
                if access & 0x0F == 0 {
                    "writable"
                } else {
                    "read only"
                }
            ),
            _ => format!("Page 3 (OTP): {}", hex(page)),
        });
    }
    let config = config_page(kind).and_then(|first| pages.get(first..first + 2));
    if let Some([[_, _, _, auth0], [access, ..]]) = config {
        let last = kind.memory().map_or(0, |m| m.units);
        out.push(if u16::from(*auth0) >= last {
            String::from("Password: off")
        } else {
            let what = match access & 0x80 {
                0 => "to write",
                _ => "to read and write",
            };
            format!("Password: needed {what} from page {auth0} on")
        });
        let tries = access & 0x07;
        if tries != 0 {
            out.push(format!("Wrong passwords allowed: {tries}"));
        }
        out.push(format!(
            "Configuration locked: {}",
            yes_no(access & 0x40 != 0)
        ));
    }
    out
}

/// Access of the data blocks by the condition bits C1 C2 C3 of MF1S50.
fn data_access(bits: u8) -> &'static str {
    match bits {
        0b000 => "all A/B",
        0b010 => "read A/B",
        0b100 => "read A/B, write B",
        0b110 => "read A/B, write B, count",
        0b001 => "read A/B, count down",
        0b011 => "read B, write B",
        0b101 => "read B",
        _ => "none",
    }
}

/// Condition bits of the four block groups from bytes 6 to 8 of a sector
/// trailer. `None` when the inverted copy does not match.
fn conditions(trailer: &Block) -> Option<[u8; 4]> {
    let [b6, b7, b8] = [trailer[6], trailer[7], trailer[8]];
    let (c1, c2, c3) = (b7 >> 4, b8 & 0x0F, b8 >> 4);
    let inverted = (b6 & 0x0F, b6 >> 4, b7 & 0x0F);
    if (c1 ^ 0x0F, c2 ^ 0x0F, c3 ^ 0x0F) != inverted {
        return None;
    }
    Some([0, 1, 2, 3].map(|n| (c1 >> n & 1) << 2 | (c2 >> n & 1) << 1 | (c3 >> n & 1)))
}

/// One line for each sector of a MIFARE Classic.
pub fn sectors(kind: Kind, blocks: &[Option<Block>]) -> Vec<String> {
    (0u16..)
        .map_while(|sector| Some((sector, classic::blocks(kind, sector)?)))
        .map(|(sector, range)| {
            let read = range
                .clone()
                .filter(|n| matches!(blocks.get(usize::from(*n)), Some(Some(_))))
                .count();
            let trailer = blocks.get(usize::from(*range.end())).copied().flatten();
            let access = match trailer.map(|t| conditions(&t)) {
                None => String::from("locked"),
                Some(None) => String::from("damaged access bits"),
                Some(Some([a, b, c, _])) if a == b && b == c => String::from(data_access(a)),
                Some(Some([a, b, c, _])) => {
                    let all = [a, b, c].map(data_access);
                    all.join(" | ")
                }
            };
            format!("Sector {sector}: {read}/{} blocks, {access}", range.count())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ultralight_ev1_is_explained() {
        let facts = Facts {
            atqa: Some([0x44, 0x00]),
            sak: Some(0),
            version: alloc::vec![0x00, 0x04, 0x03, 0x01, 0x01, 0x00, 0x0B, 0x03],
            counters: alloc::vec![(0, 7)],
            ..Facts::default()
        };
        let uid = [0x04, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        let text = identity(Kind::UltralightEv1Small, &uid, &facts).join("\n");
        for part in [
            "UID: 04 01 02 03 04 05 06 (7 bytes)",
            "Chip maker: NXP",
            "ATQA: 00 44",
            "SAK: 00, ISO 14443-4: no",
            "Vendor 04, product 03.01, version 1.0",
            "Storage: 32 to 64 bytes",
            "Counter 0: 7",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
    }

    #[test]
    fn ats_is_explained() {
        // Example of a DESFire EV1.
        let text = ats(&[0x06, 0x75, 0x77, 0x81, 0x02, 0x80]).join("\n");
        for part in [
            "Largest frame: 64 bytes",
            "Speed: 848 kbit/s to the card, 848 back",
            "Waiting time: 78 ms",
            "CID: yes, NAD: no",
            "Historical bytes: 80",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        for len in 0..6 {
            ats(&[0x06, 0x75, 0x77, 0x81, 0x02, 0x80][..len]);
        }
    }

    #[test]
    fn ntag_protection_is_explained() {
        let mut pages = alloc::vec![Page::default(); 45];
        pages[2] = [0, 0, 0x18, 0x80];
        pages[3] = [0xE1, 0x10, 0x12, 0x00];
        pages[41] = [0, 0, 0, 0x04];
        pages[42] = [0x85, 0, 0, 0];
        let text = type2(Kind::Ntag213, &pages).join("\n");
        for part in [
            "user pages 4 to 39",
            "Locked pages: 3, 4, 15",
            "NDEF container: version 1.0, 144 bytes, writable",
            "Password: needed to read and write from page 4 on",
            "Wrong passwords allowed: 5",
            "Configuration locked: no",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        pages[41][3] = 0xFF;
        assert!(type2(Kind::Ntag213, &pages).contains(&String::from("Password: off")));
        for len in 0..pages.len() {
            type2(Kind::Ntag213, &pages[..len]);
        }
    }

    #[test]
    fn factory_sector_is_open() {
        let mut trailer = [0xFF; classic::BLOCK_SIZE];
        trailer[6..10].copy_from_slice(&[0xFF, 0x07, 0x80, 0x69]);
        assert_eq!(conditions(&trailer), Some([0, 0, 0, 1]));
        let mut blocks = alloc::vec![None; 64];
        blocks[..4].fill(Some([0; classic::BLOCK_SIZE]));
        blocks[3] = Some(trailer);
        let lines = sectors(Kind::Classic1k, &blocks);
        assert_eq!(lines.len(), 16);
        assert_eq!(lines[0], "Sector 0: 4/4 blocks, all A/B");
        assert_eq!(lines[1], "Sector 1: 0/4 blocks, locked");
        trailer[6] = 0;
        assert_eq!(conditions(&trailer), None);
    }
}
