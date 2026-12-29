//! \file
//! \brief The tag a creature was scanned from: everything it let the reader
//!        read, and the memory a copy gets. Pure, host-testable.

use crate::card::AREA_LEN;
use crate::details::{self, Facts};
use crate::image::{hex_line, Page};
use crate::rules::take;
use crate::tag::{Kind, PAGE_SIZE, UID_LENGTHS};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Pages of an NTAG216; more are not kept.
pub const PAGES_MAX: usize = 231;
/// Pages of the user memory that holds a creature.
pub const FIRST_USER: usize = 4;
pub const USER_END: usize = FIRST_USER + AREA_LEN / PAGE_SIZE;
/// Longest answers to GET_VERSION and READ_SIG that are kept.
const VERSION_MAX: usize = 8;
const SIGNATURE_MAX: usize = 32;
const COUNTERS_MAX: usize = 3;
/// Longest stored form.
pub const LEN_MAX: usize = 1
    + (1 + 10)
    + (1 + 2)
    + (1 + 1)
    + (1 + VERSION_MAX)
    + (1 + SIGNATURE_MAX)
    + (1 + 5 * COUNTERS_MAX)
    + 1
    + PAGES_MAX.div_ceil(8)
    + PAGES_MAX * PAGE_SIZE;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Original {
    pub kind: Kind,
    pub uid: Vec<u8>,
    pub facts: Facts,
    /// All pages from page 0 on; `None` for one that was not read.
    pub pages: Vec<Option<Page>>,
}

impl Original {
    pub fn new(kind: Kind, uid: Vec<u8>, mut facts: Facts, pages: usize) -> Self {
        facts.version.truncate(VERSION_MAX);
        facts.signature.truncate(SIGNATURE_MAX);
        facts.counters.truncate(COUNTERS_MAX);
        Self {
            kind,
            uid,
            facts,
            pages: vec![None; pages.min(PAGES_MAX)],
        }
    }

    pub fn is_complete(&self) -> bool {
        self.pages.iter().all(Option::is_some)
    }

    /// The user memory, `None` unless all of it was read.
    pub fn area(&self) -> Option<Vec<u8>> {
        let pages: Option<Vec<Page>> = self
            .pages
            .get(FIRST_USER..USER_END)?
            .iter()
            .copied()
            .collect();
        Some(pages?.into_flattened())
    }

    /// Takes over what `newer` knows more. Another tag with the same creature
    /// only replaces an incomplete one.
    pub fn complete_with(&mut self, newer: Self) {
        if self.uid != newer.uid {
            if newer.is_complete() && !self.is_complete() {
                *self = newer;
            }
            return;
        }
        for (page, new) in self.pages.iter_mut().zip(newer.pages) {
            *page = page.or(new);
        }
        let (old, new) = (&mut self.facts, newer.facts);
        if old.version.is_empty() {
            old.version = new.version;
        }
        if old.signature.is_empty() {
            old.signature = new.signature;
        }
        if old.counters.is_empty() {
            old.counters = new.counters;
        }
    }

    /// Kind and UID, for a title or a question.
    pub fn label(kind: Kind, uid: &[u8]) -> String {
        format!("{} {}", kind.name(), details::hex(uid))
    }

    /// Technical details as rows of a list, then every page.
    pub fn rows(&self) -> Vec<String> {
        let read = self.pages.iter().flatten().count();
        let mut lines = details::identity(self.kind, &self.uid, &self.facts);
        let start: Vec<Page> = self.pages.iter().map_while(|p| *p).collect();
        lines.extend(details::type2(self.kind, &start));
        lines.push(format!("Pages read: {} of {}", read, self.pages.len()));
        let mut rows = details::rows(&lines);
        rows.extend((0u8..).zip(&self.pages).map(|(n, page)| match page {
            Some(page) => hex_line(n, page),
            None => format!("{n:02X}  not read"),
        }));
        rows
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![self.kind.id()];
        let facts = &self.facts;
        let sak: &[u8] = facts.sak.as_slice();
        for field in [
            &self.uid[..],
            facts.atqa.as_ref().map_or(&[], |a| &a[..]),
            sak,
            &facts.version,
            &facts.signature,
        ] {
            out.push(field.len() as u8);
            out.extend(field);
        }
        out.push(facts.counters.len() as u8);
        for (number, value) in &facts.counters {
            out.push(*number);
            out.extend(value.to_le_bytes());
        }
        out.push(self.pages.len() as u8);
        out.extend(self.pages.chunks(8).map(|pages| {
            let bits = pages.iter().enumerate();
            bits.fold(0, |b, (i, page)| b | u8::from(page.is_some()) << i)
        }));
        out.extend(self.pages.iter().flatten().flatten());
        out
    }

    /// `None` for damaged bytes.
    pub fn from_bytes(mut bytes: &[u8]) -> Option<Self> {
        let bytes = &mut bytes;
        let [kind] = take(bytes)?;
        let kind = match Kind::from_id(kind) {
            None if kind == Kind::Type2.id() => Kind::Type2,
            kind => kind?,
        };
        let mut field = |max: usize| {
            let [len] = take(bytes)?;
            let (field, rest) = bytes.split_at_checked(usize::from(len))?;
            *bytes = rest;
            (field.len() <= max).then(|| field.to_vec())
        };
        let uid = field(10).filter(|uid| UID_LENGTHS.contains(&uid.len()))?;
        let (atqa, sak) = (field(2)?, field(1)?);
        let (version, signature) = (field(VERSION_MAX)?, field(SIGNATURE_MAX)?);
        let [count] = take(bytes)?;
        let counters: Option<Vec<(u8, u32)>> = (0..count)
            .map(|_| {
                let [number] = take(bytes)?;
                Some((number, u32::from_le_bytes(take(bytes)?)))
            })
            .collect();
        let counters = counters.filter(|c| c.len() <= COUNTERS_MAX)?;
        let [count] = take(bytes)?;
        let count = usize::from(count);
        let (bits, data) = bytes.split_at_checked(count.div_ceil(8))?;
        let (data, []) = data.as_chunks::<PAGE_SIZE>() else {
            return None;
        };
        let mut data = data.iter();
        let pages: Option<Vec<Option<Page>>> = (0..count)
            .map(|i| match bits[i / 8] >> (i % 8) & 1 {
                0 => Some(None),
                _ => data.next().map(|page| Some(*page)),
            })
            .collect();
        let pages = pages.filter(|p| p.len() <= PAGES_MAX && data.next().is_none())?;
        Some(Self {
            kind,
            uid,
            facts: Facts {
                atqa: atqa.try_into().ok(),
                sak: sak.first().copied(),
                version,
                ats: Vec::new(),
                signature,
                counters,
            },
            pages,
        })
    }
}

#[cfg(test)]
pub mod sample {
    use super::*;
    use crate::card::Card;

    /// A complete NTAG216 with the creature of `card`.
    pub fn original(card: &Card) -> Original {
        let facts = Facts {
            atqa: Some([0x44, 0x00]),
            sak: Some(0),
            version: vec![0, 4, 4, 2, 1, 0, 0x13, 3],
            signature: vec![0xAB; 32],
            counters: vec![(2, 77)],
            ..Facts::default()
        };
        let mut o = Original::new(Kind::Ntag216, vec![4, 1, 2, 3, 4, 5, 6], facts, PAGES_MAX);
        o.pages.fill(Some([0; 4]));
        o.pages[3] = Some([0xE1, 0x10, 0x6D, 0]);
        let area = card.user_memory();
        for (page, data) in o.pages[FIRST_USER..].iter_mut().zip(area.as_chunks().0) {
            *page = Some(*data);
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::sample::original;
    use super::*;
    use crate::card::sample::card;
    use crate::image::{user_writes, Error};

    #[test]
    fn stored_form_round_trips() {
        let full = original(&card(1, 2));
        assert!(full.is_complete());
        assert_eq!(full.to_bytes().len(), LEN_MAX - 3 - 10);
        let mut part = full.clone();
        part.pages[227..].fill(None);
        part.pages[1] = None;
        for o in [&full, &part] {
            assert_eq!(Original::from_bytes(&o.to_bytes()).as_ref(), Some(o));
        }
        assert!(!part.is_complete());
        assert_eq!(part.area(), full.area());
        assert!(part.rows().iter().any(|r| r == "E3  not read"));
        part.pages[100] = None;
        assert_eq!(part.area(), None);
    }

    #[test]
    fn damaged_bytes_never_panic() {
        let good = original(&card(1, 2)).to_bytes();
        for len in 0..good.len() {
            assert_eq!(Original::from_bytes(&good[..len]), None);
        }
        for at in 0..100 {
            for value in [0, 1, 0x7F, 0xFF] {
                let mut bad = good.clone();
                bad[at] = value;
                if let Some(o) = Original::from_bytes(&bad) {
                    o.to_bytes();
                    o.rows();
                }
            }
        }
    }

    #[test]
    fn long_answers_are_cut() {
        let facts = Facts {
            version: vec![1; 60],
            signature: vec![2; 60],
            counters: vec![(0, u32::MAX); 9],
            atqa: Some([1, 2]),
            sak: Some(0),
            ..Facts::default()
        };
        let mut o = Original::new(Kind::Type2, vec![9; 10], facts, 256);
        o.pages.fill(Some([7; 4]));
        assert_eq!(o.to_bytes().len(), LEN_MAX);
        assert_eq!(Original::from_bytes(&o.to_bytes()), Some(o));
    }

    #[test]
    fn a_second_scan_fills_the_gaps() {
        let full = original(&card(1, 2));
        let mut part = full.clone();
        part.pages[226..].fill(None);
        part.facts.signature.clear();
        let mut filled = part.clone();
        filled.complete_with(full.clone());
        assert_eq!(filled, full);
        // An incomplete scan takes nothing away.
        filled.complete_with(part.clone());
        assert_eq!(filled, full);
        let mut other = full.clone();
        other.uid = vec![4, 9, 9, 9, 9, 9, 9];
        filled.complete_with(other.clone());
        assert_eq!(filled, full);
        part.complete_with(other.clone());
        assert_eq!(part, other);
    }

    #[test]
    fn a_copy_needs_an_ntag216() {
        let area = card(1, 2).user_memory();
        let writes = user_writes(Kind::Ntag216, &area).unwrap();
        let pages: Vec<u8> = writes.iter().map(|w| w.page).collect();
        assert_eq!(pages, (4..=225).collect::<Vec<u8>>());
        for kind in [
            Kind::Ultralight,
            Kind::UltralightC,
            Kind::UltralightEv1Large,
            Kind::Ntag213,
            Kind::Ntag215,
        ] {
            let refused = user_writes(kind, &area);
            assert!(matches!(refused, Err(Error::TooSmall { .. })), "{kind:?}");
        }
        for kind in [Kind::Type2, Kind::Classic1k, Kind::Unknown] {
            assert_eq!(user_writes(kind, &area), Err(Error::UnsupportedKind));
        }
    }
}
