//! \file
//! \brief Files of the journal: each one packs several records. Pure,
//!        host-testable.
//!
//! A write of the firmware truncates the file first, so a pack is never
//! overwritten: the new version goes to the other one of its two names, and
//! only then the old one is deleted. After a power loss the complete version
//! with the higher generation counts.
//!
//! Layout: magic, format, number of records, generation (u32), checksum of the
//! bytes before; then slots of [`SLOT_LEN`] bytes with length (u16), checksum
//! and record. Numbers are little-endian. The fixed slots keep a damaged record
//! from hiding the ones behind it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Two clusters. A change rewrites one pack.
const PACK_LEN: usize = 2 * 4096;
/// Packs that get new creatures. Of the 512 KiB of a plugin they leave one pack for
/// the second version during a write, the files of [`crate::stock`] and 4 KiB.
pub const PACKS: usize = 59;
/// Packs that are read. Version 0.1.0 filled this many.
const PACKS_READ: usize = 62;
pub const SLOTS: usize = 7;
const HEADER_LEN: usize = 12;
const SLOT_LEN: usize = (PACK_LEN - HEADER_LEN) / SLOTS;
const SLOT_HEAD: usize = 6;
pub const RECORD_MAX: usize = SLOT_LEN - SLOT_HEAD;
const MAGIC: [u8; 2] = *b"CP";
const FORMAT: u8 = 1;
const SIDES: [char; 2] = ['a', 'b'];

/// The folder of the plugin.
pub trait Files {
    fn list(&self) -> Vec<String>;
    /// `Ok(None)` for a missing file.
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, Failed>;
    fn write(&self, name: &str, data: &[u8]) -> Result<(), Failed>;
    fn remove(&self, name: &str) -> Result<(), Failed>;
}

/// A file could not be read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

/// Longest file, for [`Files::read`].
pub const FILE_MAX: usize = PACK_LEN;

/// FNV-1a.
pub fn checksum(bytes: &[u8]) -> [u8; 4] {
    let sum = bytes.iter().fold(0x811C_9DC5u32, |sum, byte| {
        (sum ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    });
    sum.to_le_bytes()
}

fn encode(generation: u32, records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PACK_LEN);
    out.extend(MAGIC);
    out.extend([FORMAT, records.len() as u8]);
    out.extend(generation.to_le_bytes());
    out.extend(checksum(&out));
    for (slot, record) in records.iter().enumerate() {
        out.resize(HEADER_LEN + slot * SLOT_LEN, 0);
        out.extend((record.len() as u16).to_le_bytes());
        out.extend(checksum(record));
        out.extend(record);
    }
    out
}

#[derive(Default)]
struct Version {
    generation: u32,
    records: Vec<Vec<u8>>,
    /// Records that are there but damaged.
    lost: usize,
    complete: bool,
}

fn decode(bytes: &[u8]) -> Version {
    let (head, slots) = bytes.split_at(bytes.len().min(HEADER_LEN));
    let slots: Vec<&[u8]> = slots.chunks(SLOT_LEN).collect();
    let records: Vec<Vec<u8>> = slots.iter().filter_map(|slot| record(slot)).collect();
    let lost = slots.len() - records.len();
    let (generation, complete) = match head {
        [m0, m1, FORMAT, count, a, b, c, d, sum @ ..]
            if [*m0, *m1] == MAGIC && *sum == checksum(&head[..8]) =>
        {
            let generation = u32::from_le_bytes([*a, *b, *c, *d]);
            (generation, usize::from(*count) == records.len())
        }
        _ => (0, false),
    };
    Version {
        generation,
        records,
        lost,
        complete,
    }
}

fn record(slot: &[u8]) -> Option<Vec<u8>> {
    let (head, data) = slot.split_first_chunk::<SLOT_HEAD>()?;
    let len = usize::from(u16::from_le_bytes([head[0], head[1]]));
    let record = data.get(..len)?;
    (checksum(record) == head[2..]).then(|| record.to_vec())
}

fn file_name(pack: usize, side: usize) -> String {
    format!("p{:02}{}.bin", pack, SIDES[side])
}

/// The version of a pack that counts.
#[derive(Debug, Clone, Copy, Default)]
struct Current {
    side: usize,
    generation: u32,
}

#[derive(Debug)]
pub struct Packs([Current; PACKS_READ]);

impl Default for Packs {
    fn default() -> Self {
        Self::new()
    }
}

impl Packs {
    pub const fn new() -> Self {
        Self(
            [Current {
                side: 0,
                generation: 0,
            }; PACKS_READ],
        )
    }

    /// Numbers of the packs that exist.
    pub fn stored(files: &impl Files) -> Vec<usize> {
        let names = files.list();
        let exists = |pack: &usize| (0..2).any(|side| names.contains(&file_name(*pack, side)));
        (0..PACKS_READ).filter(exists).collect()
    }

    /// Records of a pack and the number of damaged ones. Settles which version
    /// of it counts.
    pub fn open(&mut self, files: &impl Files, pack: usize) -> (Vec<Vec<u8>>, usize) {
        let mut versions = [0, 1].map(|side| {
            let bytes = files.read(&file_name(pack, side)).ok().flatten();
            bytes.map(|bytes| decode(&bytes))
        });
        let rank = |v: &Option<Version>| {
            v.as_ref().map(|v| {
                (
                    v.complete,
                    v.records.len() * usize::from(!v.complete),
                    v.generation,
                )
            })
        };
        let side = usize::from(rank(&versions[1]) > rank(&versions[0]));
        let other = versions[1 - side].is_some();
        let version = versions[side].take().unwrap_or_default();
        if version.complete && other {
            // A failure leaves it to the next write of this pack.
            let _ = files.remove(&file_name(pack, 1 - side));
        }
        self.0[pack] = Current {
            side,
            generation: version.generation,
        };
        (version.records, version.lost)
    }

    pub fn read(&self, files: &impl Files, pack: usize) -> Result<Vec<Vec<u8>>, Failed> {
        let bytes = files.read(&file_name(pack, self.0[pack].side))?;
        Ok(decode(&bytes.ok_or(Failed)?).records)
    }

    /// Replaces the records of a pack. After a failure the old ones count.
    pub fn write(
        &mut self,
        files: &impl Files,
        pack: usize,
        records: &[Vec<u8>],
    ) -> Result<(), Failed> {
        let old = self.0[pack];
        let old_name = file_name(pack, old.side);
        if records.is_empty() {
            return files.remove(&old_name);
        }
        let new = Current {
            side: 1 - old.side,
            generation: old.generation.wrapping_add(1),
        };
        let name = file_name(pack, new.side);
        let bytes = encode(new.generation, records);
        files.write(&name, &bytes)?;
        // The firmware does not report every failed write.
        if files.read(&name)? != Some(bytes) {
            let _ = files.remove(&name);
            return Err(Failed);
        }
        self.0[pack] = new;
        // Of two complete versions the newer one counts.
        let _ = files.remove(&old_name);
        Ok(())
    }
}

#[cfg(test)]
pub mod memory {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// A folder with the limits of the firmware that can lose its power.
    #[derive(Default)]
    pub struct Memory {
        pub files: RefCell<BTreeMap<String, Vec<u8>>>,
        /// The next write stops after so many bytes and fails, like all later
        /// changes.
        pub cut: Cell<Option<usize>>,
        dead: Cell<bool>,
    }

    impl Memory {
        pub fn power_on(&self) {
            self.dead.set(false);
        }

        pub fn quota(&self) -> usize {
            let files = self.files.borrow();
            files.values().map(|f| f.len().div_ceil(4096).max(1)).sum()
        }
    }

    impl Files for Memory {
        fn list(&self) -> Vec<String> {
            self.files.borrow().keys().cloned().collect()
        }

        fn read(&self, name: &str) -> Result<Option<Vec<u8>>, Failed> {
            Ok(self.files.borrow().get(name).cloned())
        }

        fn write(&self, name: &str, data: &[u8]) -> Result<(), Failed> {
            if self.dead.get() {
                return Err(Failed);
            }
            let cut = self.cut.take();
            self.dead.set(cut.is_some());
            let data = data[..cut.unwrap_or(data.len()).min(data.len())].to_vec();
            self.files.borrow_mut().insert(name.into(), data);
            assert!(self.quota() <= 128, "quota");
            if cut.is_some() {
                Err(Failed)
            } else {
                Ok(())
            }
        }

        fn remove(&self, name: &str) -> Result<(), Failed> {
            if self.dead.get() {
                return Err(Failed);
            }
            self.files
                .borrow_mut()
                .remove(name)
                .map(|_| ())
                .ok_or(Failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::Memory;
    use super::*;

    fn records(count: u8) -> Vec<Vec<u8>> {
        (0..count)
            .map(|i| vec![i; RECORD_MAX - usize::from(i)])
            .collect()
    }

    #[test]
    fn sizes() {
        assert_eq!((PACKS, PACKS * SLOTS, RECORD_MAX), (59, 413, 1162));
        const { assert!((PACKS + 1) * PACK_LEN + crate::stock::FILES * 4096 < 512 * 1024) };
        assert!(encode(1, &records(7)).len() <= PACK_LEN);
    }

    #[test]
    fn a_damaged_record_loses_only_itself() {
        let good = records(7);
        let bytes = encode(5, &good);
        for at in 0..bytes.len() {
            let mut bad = bytes.clone();
            bad[at] ^= 0x41;
            let version = decode(&bad);
            let slot = at.checked_sub(HEADER_LEN).map(|at| at / SLOT_LEN);
            let rest = |lost: &usize| Some(*lost) != slot;
            let expected: Vec<_> = (0..7).filter(rest).map(|i| good[i].clone()).collect();
            // A change in the filling behind a record harms nothing.
            assert!(
                version.records == expected || version.records == good,
                "{at}"
            );
            assert_eq!(version.records.len() + version.lost, 7);
        }
        for len in 0..bytes.len() {
            assert!(!decode(&bytes[..len]).complete);
        }
    }

    #[test]
    fn an_interrupted_write_keeps_the_old_version() {
        let (old, new) = (records(6), records(7));
        let len = encode(1, &new).len();
        for cut in [0, 1, 11, 12, 13, 1180, 5000, len - 1] {
            let files = Memory::default();
            let mut packs = Packs::new();
            packs.write(&files, 3, &old).unwrap();
            files.cut.set(Some(cut));
            assert_eq!(packs.write(&files, 3, &new), Err(Failed));
            files.power_on();
            let mut packs = Packs::new();
            assert_eq!(Packs::stored(&files), [3]);
            assert_eq!(packs.open(&files, 3), (old.clone(), 0), "cut {cut}");
            assert_eq!(files.list().len(), 1);
            packs.write(&files, 3, &new).unwrap();
            assert_eq!(packs.read(&files, 3), Ok(new.clone()));
        }
    }

    #[test]
    fn the_newer_of_two_versions_counts() {
        let files = Memory::default();
        let mut packs = Packs::new();
        packs.write(&files, 0, &records(1)).unwrap();
        let old = files.files.borrow().clone();
        packs.write(&files, 0, &records(2)).unwrap();
        // Power was lost before the old version was deleted.
        files.files.borrow_mut().extend(old);
        assert_eq!(files.list().len(), 2);
        assert_eq!(Packs::new().open(&files, 0).0.len(), 2);
        assert_eq!(files.list().len(), 1);
    }
}
