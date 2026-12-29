//! \file
//! \brief MIFARE Classic: sectors, the publicly documented keys, a static dump
//!        and the block writes that restore it. Pure, host-testable.
//!
//! Stored form: magic, version, kind, UID length, UID, then for every block one
//! byte that tells whether it was read, and its 16 bytes if it was.

use crate::tag::{Kind, UID_LENGTHS};
use alloc::vec::Vec;

const MAGIC: [u8; 2] = *b"NC";
const VERSION: u8 = 1;

pub const BLOCK_SIZE: usize = 16;
pub type Block = [u8; BLOCK_SIZE];
pub type Key = [u8; 6];

/// Keys of blank cards (NXP MF1S50YYX), of NDEF sectors and of the
/// application directory (NXP AN1304).
pub const KEYS: [Key; 4] = [
    [0xFF; 6],
    [0xD3, 0xF7, 0xD3, 0xF7, 0xD3, 0xF7],
    [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5],
    [0x00; 6],
];

/// The first 32 sectors have 4 blocks, the others 16.
const SMALL_SECTORS: u16 = 32;
const SMALL_BLOCKS: u16 = 4;
const LARGE_BLOCKS: u16 = 16;

const KINDS: [Kind; 3] = [Kind::ClassicMini, Kind::Classic1k, Kind::Classic4k];

/// First block and number of blocks of a sector.
fn extent(sector: u16) -> (u16, u16) {
    match sector.checked_sub(SMALL_SECTORS) {
        None => (sector * SMALL_BLOCKS, SMALL_BLOCKS),
        Some(large) => (
            SMALL_SECTORS * SMALL_BLOCKS + large * LARGE_BLOCKS,
            LARGE_BLOCKS,
        ),
    }
}

/// Blocks of a card, `None` for another kind of tag.
pub fn block_count(kind: Kind) -> Option<u16> {
    KINDS.contains(&kind).then_some(())?;
    kind.memory().map(|m| m.units)
}

/// Blocks of `sector`, `None` behind the last one.
pub fn blocks(kind: Kind, sector: u16) -> Option<core::ops::RangeInclusive<u8>> {
    let (first, count) = extent(sector);
    let last = first + count - 1;
    (last < block_count(kind)?).then_some(first as u8..=last as u8)
}

/// Sector of a block.
pub fn sector_of(block: u8) -> u16 {
    let block = u16::from(block);
    let small = SMALL_SECTORS * SMALL_BLOCKS;
    match block.checked_sub(small) {
        None => block / SMALL_BLOCKS,
        Some(rest) => SMALL_SECTORS + rest / LARGE_BLOCKS,
    }
}

/// The manufacturer block and the sector trailers with the keys are never
/// written.
fn writable(block: u8) -> bool {
    let (first, count) = extent(sector_of(block));
    block != 0 && u16::from(block) != first + count - 1
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dump {
    pub kind: Kind,
    pub uid: Vec<u8>,
    /// `None` for a block that no known key opens.
    pub blocks: Vec<Option<Block>>,
}

impl Dump {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::from(MAGIC);
        out.extend([VERSION, self.kind.id(), self.uid.len() as u8]);
        out.extend(&self.uid);
        for block in &self.blocks {
            out.push(u8::from(block.is_some()));
            out.extend(block.iter().flatten());
        }
        out
    }

    /// `None` when the bytes are no dump of this version.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let [m0, m1, VERSION, kind, uid_len, rest @ ..] = bytes else {
            return None;
        };
        let kind = KINDS.into_iter().find(|k| k.id() == *kind)?;
        let uid_len = usize::from(*uid_len);
        if [*m0, *m1] != MAGIC || !UID_LENGTHS.contains(&uid_len) {
            return None;
        }
        let (uid, mut rest) = rest.split_at_checked(uid_len)?;
        let mut blocks = Vec::new();
        for _ in 0..block_count(kind)? {
            let (read, tail) = rest.split_first()?;
            rest = tail;
            blocks.push(match read {
                0 => None,
                _ => {
                    let (block, tail) = rest.split_first_chunk::<BLOCK_SIZE>()?;
                    rest = tail;
                    Some(*block)
                }
            });
        }
        rest.is_empty().then(|| Self {
            kind,
            uid: uid.to_vec(),
            blocks,
        })
    }

    /// Writes that put the data blocks on a card of the same kind.
    pub fn restore(&self, target: Kind) -> Option<Vec<(u8, Block)>> {
        (self.kind == target).then(|| {
            (0u8..=u8::MAX)
                .zip(&self.blocks)
                .filter_map(|(n, block)| Some((n, (*block)?)))
                .filter(|(n, _)| writable(*n))
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(kind: Kind) -> Dump {
        let count = block_count(kind).unwrap();
        Dump {
            kind,
            uid: alloc::vec![1, 2, 3, 4],
            blocks: (0..count)
                .map(|n| (n % 5 != 2).then_some([n as u8; BLOCK_SIZE]))
                .collect(),
        }
    }

    #[test]
    fn sectors_cover_every_block_once() {
        for (kind, sectors) in [
            (Kind::ClassicMini, 5),
            (Kind::Classic1k, 16),
            (Kind::Classic4k, 40),
        ] {
            let mut next = 0u16;
            for sector in 0..sectors {
                for block in blocks(kind, sector).unwrap() {
                    assert_eq!(u16::from(block), next);
                    assert_eq!(sector_of(block), sector);
                    next += 1;
                }
            }
            assert_eq!(Some(next), block_count(kind));
            assert_eq!(blocks(kind, sectors), None);
        }
        assert_eq!(blocks(Kind::Ntag213, 0), None);
    }

    #[test]
    fn stored_dump_reads_back() {
        for kind in KINDS {
            let dump = dump(kind);
            let bytes = dump.to_bytes();
            assert_eq!(Dump::from_bytes(&bytes), Some(dump));
            for len in 0..bytes.len() {
                assert_eq!(Dump::from_bytes(&bytes[..len]), None);
            }
            let mut long = bytes.clone();
            long.push(0);
            assert_eq!(Dump::from_bytes(&long), None);
        }
    }

    #[test]
    fn restore_spares_keys_and_manufacturer_block() {
        for kind in KINDS {
            let mut dump = dump(kind);
            dump.blocks
                .iter_mut()
                .for_each(|b| *b = Some([7; BLOCK_SIZE]));
            let writes: Vec<u8> = dump
                .restore(kind)
                .unwrap()
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            assert!(!writes.contains(&0) && !writes.contains(&3));
            assert!(writes.contains(&1) && writes.contains(&4));
            if kind == Kind::Classic4k {
                assert!(!writes.contains(&143) && !writes.contains(&255));
                assert!(writes.contains(&131));
            }
        }
        assert_eq!(dump(Kind::Classic1k).restore(Kind::Classic4k), None);
    }
}
