//! \file
//! \brief Steps with the tag in the field that more than one plugin needs:
//!        what it is, and writing a page. Built for the badge only.

use crate::details::Facts;
use crate::image::PageWrite;
use crate::rc522::{Card, Error, Reader, Result};
use crate::tag::{Answers, Family, Kind};

const SAK_ISO_DEP: u8 = 0x20;

/// Finds out what the selected tag is and selects it again.
pub fn identify(reader: &Reader, card: &Card) -> Result<(Kind, Facts)> {
    let mut facts = Facts {
        atqa: Some(card.atqa),
        sak: Some(card.sak),
        ..Facts::default()
    };
    let mut authenticates = false;
    if card.sak & SAK_ISO_DEP != 0 {
        facts.ats = reader.ats().unwrap_or_default();
    } else if card.sak == 0 {
        facts.version = reader.version().unwrap_or_default();
        if facts.version.is_empty() {
            reselect(reader, card)?;
            authenticates = reader.has_challenge();
        }
        reselect(reader, card)?;
    }
    let known = |bytes: &[u8]| !bytes.is_empty();
    let kind = Kind::of(&Answers {
        sak: card.sak,
        uid: &card.uid,
        version: Some(&facts.version[..]).filter(|v| known(v)),
        authenticates,
        ats: Some(&facts.ats[..]).filter(|a| known(a)),
    });
    let counters = match kind.family() {
        Some(Family::Ntag21x) => 2..3,
        Some(Family::UltralightEv1) => 0..3,
        _ => 0..0,
    };
    if !counters.is_empty() {
        match reader.signature() {
            Ok(signature) => facts.signature = signature,
            // A refused command ends the session with the tag.
            Err(_) => reselect(reader, card)?,
        }
    }
    for number in counters {
        match reader.counter(number) {
            Ok(value) => facts.counters.push((number, value)),
            Err(_) => reselect(reader, card)?,
        }
    }
    Ok((kind, facts))
}

/// Selects `card` again; another tag counts as none.
pub fn reselect(reader: &Reader, card: &Card) -> Result<()> {
    reader.field(false)?;
    reader.field(true)?;
    match reader.select()? {
        found if found.uid == card.uid => Ok(()),
        _ => Err(Error::Silent),
    }
}

/// Writes page `next` of `writes` and reads it back. `false` when all were
/// written.
pub fn write_page(reader: &Reader, card: &Card, writes: &[PageWrite], next: usize) -> Result<bool> {
    if next == 0 {
        reselect(reader, card)?;
    }
    let Some(write) = writes.get(next) else {
        return Ok(false);
    };
    reader.write_page(write.page, write.data)?;
    if !reader.read(write.page)?.starts_with(&write.data) {
        return Err(Error::Refused);
    }
    Ok(true)
}
