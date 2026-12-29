//! \file
//! \brief The list of the last tags, newest first, and its storage format: one
//!        file for each tag, so a new tag writes one file. Pure, host-testable.

use crate::tag::{Kind, UID_LENGTHS};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Tags kept, and files.
pub const MAX_ENTRIES: usize = 30;

/// Record: format, id (u32), Unix time (i64), kind, UID length, UID, memory of
/// the tag. Numbers are little-endian.
const FORMAT: u8 = 1;
/// No record is longer up to the memory of the tag.
pub const HEAD_MAX: usize = 25;

/// Kinds that [`Kind::from_id`] does not know.
const OTHER_KINDS: [Kind; 8] = [
    Kind::Unknown,
    Kind::ClassicMini,
    Kind::Classic1k,
    Kind::Classic4k,
    Kind::Plus,
    Kind::DesFire,
    Kind::IsoDep,
    Kind::Type2,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Higher for a newer scan.
    pub id: u32,
    /// Unix time of the scan, 0 when the clock was not set.
    pub at: i64,
    pub kind: Kind,
    pub uid: Vec<u8>,
    slot: usize,
}

fn file(slot: usize) -> String {
    format!("h{:02}.tag", slot)
}

/// Splits `N` bytes off untrusted ones.
fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*head)
}

impl Entry {
    /// Name of the file with the record.
    pub fn file(&self) -> String {
        file(self.slot)
    }

    pub fn record(&self, memory: &[u8]) -> Vec<u8> {
        let mut out = alloc::vec![FORMAT];
        out.extend(self.id.to_le_bytes());
        out.extend(self.at.to_le_bytes());
        out.extend([self.kind.id(), self.uid.len() as u8]);
        out.extend(&self.uid);
        out.extend(memory);
        out
    }

    /// Entry and memory of the tag, `None` for a damaged record.
    fn parse(slot: usize, mut record: &[u8]) -> Option<(Self, &[u8])> {
        let [FORMAT] = take(&mut record)? else {
            return None;
        };
        let id = u32::from_le_bytes(take(&mut record)?);
        let at = i64::from_le_bytes(take(&mut record)?);
        let [kind, uid_len] = take(&mut record)?;
        let kind = Kind::from_id(kind)
            .or_else(|| OTHER_KINDS.into_iter().find(|known| known.id() == kind))?;
        let uid_len = usize::from(uid_len);
        let (uid, memory) = record.split_at_checked(uid_len)?;
        UID_LENGTHS.contains(&uid_len).then(|| {
            let uid = uid.to_vec();
            (
                Self {
                    id,
                    at,
                    kind,
                    uid,
                    slot,
                },
                memory,
            )
        })
    }

    /// Memory of the tag in the record of this entry.
    pub fn memory<'a>(&self, record: &'a [u8]) -> Option<&'a [u8]> {
        let (entry, memory) = Self::parse(self.slot, record)?;
        (entry == *self).then_some(memory)
    }
}

#[derive(Debug, Default)]
pub struct History {
    entries: Vec<Entry>,
}

impl History {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Loads the entries. `read` gives the first [`HEAD_MAX`] bytes of a file;
    /// a damaged or missing one is left out.
    pub fn load(read: impl Fn(&str) -> Option<Vec<u8>>) -> Self {
        let mut entries: Vec<Entry> = (0..MAX_ENTRIES)
            .filter_map(|slot| Some(Entry::parse(slot, &read(&file(slot))?)?.0))
            .collect();
        entries.sort_by_key(|e| core::cmp::Reverse(e.id));
        Self { entries }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Puts a tag in front; its record is to be written. It takes the place of
    /// an older scan of the same tag, or of the oldest one in a full list.
    pub fn add(&mut self, kind: Kind, uid: &[u8], at: i64) -> &Entry {
        let id = self.entries.first().map_or(1, |e| e.id.saturating_add(1));
        let same = self
            .entries
            .iter()
            .position(|e| e.kind == kind && e.uid == uid);
        let last = (self.entries.len() >= MAX_ENTRIES).then(|| self.entries.len() - 1);
        let slot = match same.or(last) {
            Some(i) => self.entries.remove(i).slot,
            None => (0..MAX_ENTRIES)
                .find(|slot| self.entries.iter().all(|e| e.slot != *slot))
                .unwrap_or(0),
        };
        let uid = uid.to_vec();
        self.entries.insert(
            0,
            Entry {
                id,
                at,
                kind,
                uid,
                slot,
            },
        );
        &self.entries[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    type Files = BTreeMap<String, Vec<u8>>;

    fn scan(h: &mut History, files: &mut Files, n: u8, memory: &[u8]) {
        let entry = h.add(Kind::Ntag213, &[4, 1, 2, 3, 4, 5, n], 1000 + i64::from(n));
        files.insert(entry.file(), entry.record(memory));
    }

    fn load(files: &Files) -> History {
        History::load(|name| {
            let bytes = files.get(name)?;
            Some(bytes[..bytes.len().min(HEAD_MAX)].to_vec())
        })
    }

    #[test]
    fn the_last_thirty_survive_a_restart() {
        let (mut h, mut files) = (History::new(), Files::new());
        for n in 0..40 {
            scan(&mut h, &mut files, n, &[n; 200]);
        }
        assert_eq!(files.len(), MAX_ENTRIES);
        let h = load(&files);
        let last: Vec<u8> = h.entries().iter().map(|e| e.uid[6]).collect();
        assert_eq!(last, (10..40).rev().collect::<Vec<u8>>());
        for e in h.entries() {
            assert_eq!(e.memory(&files[&e.file()]), Some(&[e.uid[6]; 200][..]));
        }
    }

    #[test]
    fn a_known_tag_moves_to_the_front() {
        let (mut h, mut files) = (History::new(), Files::new());
        for n in [1, 2, 3, 1] {
            scan(&mut h, &mut files, n, &[]);
        }
        let mut h = load(&files);
        let order: Vec<u8> = h.entries().iter().map(|e| e.uid[6]).collect();
        assert_eq!((order, files.len()), (vec![1, 3, 2], 3));
        assert!(h.add(Kind::IsoDep, &[8, 1, 2, 3], 0).id > 4);
    }

    #[test]
    fn every_kind_and_uid_length_is_stored() {
        for id in 0..=u8::MAX {
            let known = Kind::from_id(id).or(OTHER_KINDS.into_iter().find(|k| k.id() == id));
            let Some(kind) = known else { continue };
            for len in UID_LENGTHS {
                let mut h = History::new();
                let record = h.add(kind, &vec![7; len], 5).record(&[]);
                assert!(record.len() <= HEAD_MAX);
                assert_eq!(Entry::parse(0, &record).unwrap().0, h.entries()[0]);
            }
        }
    }

    #[test]
    fn damaged_records_are_left_out() {
        let mut h = History::new();
        let entry = h.add(Kind::Classic1k, &[1, 2, 3, 4], 5).clone();
        let good = entry.record(&[]);
        for len in 0..good.len() {
            assert_eq!(Entry::parse(0, &good[..len]), None);
        }
        for (at, value) in [(0, 9), (13, 200), (14, 5)] {
            let mut bad = good.clone();
            bad[at] = value;
            assert_eq!(Entry::parse(0, &bad), None);
        }
        let other = h.add(Kind::Classic1k, &[9, 2, 3, 4], 5).record(&[]);
        assert_eq!(entry.memory(&other), None);
    }
}
