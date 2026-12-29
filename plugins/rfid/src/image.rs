//! \file
//! \brief Static dump of a Type 2 tag: stored form, hex view and the page
//!        writes that restore it. Pure, host-testable.
//!
//! Stored form: magic, version, kind, UID length, UID, number of pages, pages
//! from page 0 on.

use crate::tag::{Kind, Memory, PAGE_SIZE, UID_LENGTHS};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const MAGIC: [u8; 2] = *b"NF";
const VERSION: u8 = 1;

pub type Page = [u8; PAGE_SIZE];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The bytes are not a dump, or a damaged one.
    Malformed,
    UnsupportedVersion(u8),
    /// The page map of the tag is not known.
    UnsupportedKind,
    /// The dump does not hold all user pages.
    Incomplete,
    OtherFamily,
    /// Sizes in user pages.
    TooSmall {
        needed: usize,
        available: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageWrite {
    pub page: u8,
    pub data: Page,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dump {
    kind: Kind,
    uid: Vec<u8>,
    pages: Vec<Page>,
}

impl Dump {
    /// `pages` are the readable pages from page 0 on.
    pub fn new(kind: Kind, uid: &[u8], pages: Vec<Page>) -> Result<Self, Error> {
        let memory = map(kind)?;
        if !UID_LENGTHS.contains(&uid.len()) || pages.len() > usize::from(memory.units) {
            return Err(Error::Malformed);
        }
        Ok(Self {
            kind,
            uid: uid.to_vec(),
            pages,
        })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn uid(&self) -> &[u8] {
        &self.uid
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::from(MAGIC);
        out.extend([VERSION, self.kind.id(), self.uid.len() as u8]);
        out.extend(&self.uid);
        out.push(self.pages.len() as u8);
        out.extend(self.pages.as_flattened());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let [m0, m1, version, kind, uid_len, rest @ ..] = bytes else {
            return Err(Error::Malformed);
        };
        if [*m0, *m1] != MAGIC {
            return Err(Error::Malformed);
        }
        if *version != VERSION {
            return Err(Error::UnsupportedVersion(*version));
        }
        let kind = Kind::from_id(*kind).ok_or(Error::UnsupportedKind)?;
        let (uid, rest) = rest
            .split_at_checked(usize::from(*uid_len))
            .ok_or(Error::Malformed)?;
        let (count, data) = rest.split_first().ok_or(Error::Malformed)?;
        let (pages, tail) = data.as_chunks();
        if pages.len() != usize::from(*count) || !tail.is_empty() {
            return Err(Error::Malformed);
        }
        Self::new(kind, uid, pages.to_vec())
    }

    /// Writes that put the user pages on `target`. All other pages stay as
    /// they are.
    pub fn restore(&self, target: Kind) -> Result<Vec<PageWrite>, Error> {
        map(target)?;
        if self.kind.family() != target.family() {
            return Err(Error::OtherFamily);
        }
        let user = map(self.kind)?.user();
        let pages = self
            .pages
            .get(usize::from(*user.start())..=usize::from(*user.end()))
            .ok_or(Error::Incomplete)?;
        user_writes(target, pages.as_flattened())
    }
}

fn map(kind: Kind) -> Result<Memory, Error> {
    kind.family()
        .and(kind.memory())
        .ok_or(Error::UnsupportedKind)
}

/// Writes that put `data` at the start of the user pages of `kind`, the last
/// page filled with zeros. No other page is ever part of the plan.
pub fn user_writes(kind: Kind, data: &[u8]) -> Result<Vec<PageWrite>, Error> {
    let user = map(kind)?.user();
    let needed = data.len().div_ceil(PAGE_SIZE);
    let available = user.len();
    if needed > available {
        return Err(Error::TooSmall { needed, available });
    }
    Ok(user
        .zip(data.chunks(PAGE_SIZE))
        .map(|(page, chunk)| {
            let mut data = Page::default();
            data[..chunk.len()].copy_from_slice(chunk);
            PageWrite { page, data }
        })
        .collect())
}

/// Page number, bytes in hex and as ASCII: `04  03 1A D1 01  ....`.
pub fn hex_line(page: u8, data: &Page) -> String {
    let [a, b, c, d] = *data;
    let ascii: String = data
        .iter()
        .map(|b| match b {
            b' '..=b'~' => char::from(*b),
            _ => '.',
        })
        .collect();
    format!("{page:02X}  {a:02X} {b:02X} {c:02X} {d:02X}  {ascii}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const UID: [u8; 7] = [0x04, 0xE1, 0x41, 0x12, 0x4C, 0x28, 0x80];
    const TYPE2: [Kind; 9] = [
        Kind::Ultralight,
        Kind::UltralightC,
        Kind::UltralightEv1Small,
        Kind::UltralightEv1Large,
        Kind::Ntag210,
        Kind::Ntag212,
        Kind::Ntag213,
        Kind::Ntag215,
        Kind::Ntag216,
    ];

    fn dump(kind: Kind) -> Dump {
        let units = kind.memory().unwrap().units as u8;
        Dump::new(kind, &UID, (0..units).map(|p| [p; 4]).collect()).unwrap()
    }

    #[test]
    fn stored_form() {
        let small = Dump::new(Kind::Ntag213, &UID, vec![[1, 2, 3, 4]]).unwrap();
        let bytes = b"NF\x01\x16\x07\x04\xE1\x41\x12\x4C\x28\x80\x01\x01\x02\x03\x04";
        assert_eq!(small.to_bytes(), bytes);
        for kind in TYPE2 {
            assert_eq!(Dump::from_bytes(&dump(kind).to_bytes()), Ok(dump(kind)));
        }
    }

    #[test]
    fn damaged_dumps_are_refused() {
        let good = dump(Kind::Ultralight).to_bytes();
        for len in 0..good.len() {
            assert_eq!(Dump::from_bytes(&good[..len]), Err(Error::Malformed));
        }
        let with = |at: usize, value: u8| {
            let mut bytes = good.clone();
            bytes[at] = value;
            Dump::from_bytes(&bytes)
        };
        assert_eq!(with(0, b'X'), Err(Error::Malformed));
        assert_eq!(with(2, 2), Err(Error::UnsupportedVersion(2)));
        assert_eq!(with(3, Kind::Classic1k.id()), Err(Error::UnsupportedKind));
        assert_eq!(with(4, 0xFF), Err(Error::Malformed));
        assert_eq!(with(12, 0xFF), Err(Error::Malformed));
        let too_many = vec![[0; 4]; 17];
        assert_eq!(
            Dump::new(Kind::Ultralight, &UID, too_many),
            Err(Error::Malformed)
        );
    }

    /// Last user page of each data sheet.
    #[test]
    fn restore_writes_user_pages_only() {
        for (kind, last) in TYPE2
            .into_iter()
            .zip([0x0F, 0x27, 0x0F, 0x23, 0x0F, 0x23, 0x27, 0x81, 0xE1])
        {
            let plan = dump(kind).restore(kind).unwrap();
            let pages: Vec<u8> = plan.iter().map(|w| w.page).collect();
            assert_eq!(pages, (4..=last).collect::<Vec<u8>>());
            assert!(plan.iter().all(|w| w.data == [w.page; 4]));
        }
    }

    #[test]
    fn restore_needs_a_large_enough_tag_of_the_family() {
        let source = dump(Kind::Ntag213);
        assert_eq!(source.restore(Kind::Ntag215).unwrap().len(), 36);
        assert_eq!(
            source.restore(Kind::Ntag212),
            Err(Error::TooSmall {
                needed: 36,
                available: 32
            })
        );
        assert_eq!(source.restore(Kind::UltralightC), Err(Error::OtherFamily));
        assert_eq!(source.restore(Kind::Type2), Err(Error::UnsupportedKind));
        assert_eq!(source.restore(Kind::Classic1k), Err(Error::UnsupportedKind));
        let part = Dump::new(Kind::Ntag213, &UID, vec![[0; 4]; 39]).unwrap();
        assert_eq!(part.restore(Kind::Ntag213), Err(Error::Incomplete));
    }

    #[test]
    fn data_is_padded_to_pages() {
        let plan = user_writes(Kind::Ntag213, &[3, 0, 0xFE, 0, 9]).unwrap();
        assert_eq!(plan[1].page, 5);
        assert_eq!(plan[1].data, [9, 0, 0, 0]);
        assert!(user_writes(Kind::Ntag213, &[0; 144]).is_ok());
        assert!(user_writes(Kind::Ntag213, &[0; 145]).is_err());
    }

    #[test]
    fn hex_view() {
        assert_eq!(
            hex_line(4, &[0x03, b'a', b' ', 0xFF]),
            "04  03 61 20 FF  .a ."
        );
    }
}
