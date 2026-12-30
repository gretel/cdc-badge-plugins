//! \file
//! \brief Opponents for the daily battle from https://creaturecards.de: what is
//!        loaded, how it is checked and how it is stored. Pure, host-testable.
//!
//! The site names no secret text, so these cards have none and no signature. They
//! are opponents only.
//!
//! Each file holds up to [`PER_FILE`] cards and is replaced on its own, so a load
//! that breaks off leaves older ones next to the new ones. Layout: format, number of
//! cards, day of the load (u16, little-endian, days since 1970), the fronts of the
//! cards, checksum.

use crate::card::{Card, Facts, Id, FRONT_LEN, KIND_NAMES, SPRITE_LEN};
use crate::pack::{checksum, Failed, Files};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde::Deserialize;

pub const HOST: &str = "https://creaturecards.de";
/// Largest pages that are read.
pub const PAGE_MAX: usize = 128 * 1024;
const CREATURE_MAX: usize = 16 * 1024;
/// Opponents that are kept.
pub const PLACES: usize = 32;
const PER_FILE: usize = 5;
pub const FILES: usize = PLACES.div_ceil(PER_FILE);
const FORMAT: u8 = 1;
const HEAD_LEN: usize = 4;
const SUM_LEN: usize = 4;
/// Longest file, one cluster.
const FILE_MAX: usize = 4096;
const _: () = assert!(HEAD_LEN + PER_FILE * FRONT_LEN + SUM_LEN <= FILE_MAX);
/// Creatures in a row that could not be loaded, after which a load ends.
const FAILURES_MAX: usize = 3;

fn file_name(file: usize) -> String {
    format!("o{}.bin", file)
}

fn encode(day: u16, cards: &[Card]) -> Vec<u8> {
    let mut out = Vec::from([FORMAT, cards.len() as u8]);
    out.extend(day.to_le_bytes());
    cards.iter().for_each(|card| out.extend(card.front()));
    out.extend(checksum(&out));
    out
}

/// Day and cards of a file, `None` for damaged bytes.
fn decode(bytes: &[u8]) -> Option<(u16, Vec<Card>)> {
    let (body, sum) = bytes.split_last_chunk::<SUM_LEN>()?;
    let ([FORMAT, count, a, b], cards) = body.split_first_chunk()? else {
        return None;
    };
    let (cards, []) = cards.as_chunks::<FRONT_LEN>() else {
        return None;
    };
    let is_whole = checksum(body) == *sum && cards.len() == usize::from(*count);
    if !is_whole {
        return None;
    }
    let cards: Option<Vec<Card>> = cards.iter().map(Card::from_front).collect();
    Some((u16::from_le_bytes([*a, *b]), cards?))
}

/// The opponents that are stored.
#[derive(Debug, Default)]
pub struct Stock {
    /// Cards in each file, and the day of its load.
    files: [(u16, usize); FILES],
}

impl Stock {
    pub const fn new() -> Self {
        Self {
            files: [(0, 0); FILES],
        }
    }

    pub fn open(files: &impl Files) -> Self {
        let names = files.list();
        let read = |file: usize| {
            let name = file_name(file);
            let bytes = names.contains(&name).then(|| files.read(&name).ok()?)?;
            decode(&bytes?).map(|(day, cards)| (day, cards.len()))
        };
        Self {
            files: core::array::from_fn(|file| read(file).unwrap_or_default()),
        }
    }

    pub fn len(&self) -> usize {
        self.files.iter().map(|(_, count)| count).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads the card at a place below [`Self::len`].
    pub fn card(&self, files: &impl Files, mut place: usize) -> Option<Card> {
        for (file, (_, count)) in self.files.iter().enumerate() {
            if place < *count {
                let bytes = files.read(&file_name(file)).ok()??;
                return decode(&bytes)?.1.into_iter().nth(place);
            }
            place -= count;
        }
        None
    }

    fn store(
        &mut self,
        files: &impl Files,
        file: usize,
        day: u16,
        cards: &[Card],
    ) -> Result<(), Failed> {
        files.write(&file_name(file), &encode(day, cards))?;
        self.files[file] = (day, cards.len());
        Ok(())
    }
}

/// Ids of the creatures the index page links to, each one once.
fn index(page: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for rest in page.split("/creature/").skip(1) {
        let is_digit = |c: &u8| c.is_ascii_hexdigit();
        let id = rest.as_bytes().iter().take_while(|c| is_digit(c)).count();
        let id = rest[..id].to_ascii_uppercase();
        if id.len() == 4 && ids.len() < PLACES && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// The fields of a creature that are used.
#[derive(Deserialize)]
struct Page<'a> {
    #[serde(borrow)]
    event_id: Text<'a>,
    #[serde(borrow)]
    creature_id: Text<'a>,
    #[serde(borrow)]
    creature_type: Text<'a>,
    #[serde(borrow)]
    name: Text<'a>,
    #[serde(borrow, default)]
    trait1: Text<'a>,
    #[serde(borrow, default)]
    trait2: Text<'a>,
    #[serde(borrow, default)]
    trait3: Text<'a>,
    #[serde(borrow)]
    sprite_data: Text<'a>,
}

type Text<'a> = alloc::borrow::Cow<'a, str>;

fn hex(text: &str) -> Option<u16> {
    let is_id = text.len() == 4 && text.bytes().all(|c| c.is_ascii_hexdigit());
    is_id.then(|| u16::from_str_radix(text, 16).ok()).flatten()
}

/// Bytes of standard base64 with exactly `N` bytes.
fn base64<const N: usize>(text: &str) -> Option<[u8; N]> {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let digits = text.trim_end_matches('=').as_bytes();
    if text.len() != N.div_ceil(3) * 4 || digits.len() != (N * 8).div_ceil(6) {
        return None;
    }
    let mut out = [0; N];
    let (mut bits, mut count) = (0u32, 0);
    let mut places = out.iter_mut();
    for digit in digits {
        bits = bits << 6 | DIGITS.iter().position(|d| d == digit)? as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            *places.next()? = (bits >> count) as u8;
        }
    }
    Some(out)
}

/// The card of the creature `id`, `None` for anything that is not in order.
fn creature(id: &str, json: &str) -> Option<Card> {
    let page: Page = serde_json::from_str(json).ok()?;
    let kind = KIND_NAMES
        .iter()
        .position(|kind| kind.eq_ignore_ascii_case(&page.creature_type))?;
    let id = hex(&page.creature_id).filter(|number| hex(id) == Some(*number))?;
    let card = Card::from_facts(&Facts {
        id: Id {
            event: hex(&page.event_id)?,
            creature: id,
            kind: kind as u8 + 1,
        },
        sprite: &base64::<SPRITE_LEN>(&page.sprite_data)?,
        name: &page.name,
        traits: [&page.trait1, &page.trait2, &page.trait3],
    })?;
    (!card.name().is_empty()).then_some(card)
}

/// What comes next in a load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Get this page, at most so many bytes of it, then [`Load::on_page`].
    Page(String, usize),
    /// The load is over; so many creatures came.
    Done(usize),
}

/// A load of new opponents, one page after the other.
pub struct Load {
    day: u16,
    /// `None` before the index page came.
    ids: Option<Vec<String>>,
    has_answer: bool,
    next: usize,
    failures: usize,
    /// Cards for the next file.
    cards: Vec<Card>,
    file: usize,
    loaded: usize,
}

impl Load {
    pub fn new(day: u16) -> Self {
        Self {
            day,
            ids: None,
            has_answer: false,
            next: 0,
            failures: 0,
            cards: Vec::new(),
            file: 0,
            loaded: 0,
        }
    }

    /// The site answered at least once, so there is no other load today.
    pub fn is_counted(&self) -> bool {
        self.has_answer
    }

    pub fn day(&self) -> u16 {
        self.day
    }

    pub fn next(&self) -> Next {
        let Some(ids) = &self.ids else {
            return Next::Page(format!("{}/index", HOST), PAGE_MAX);
        };
        match ids.get(self.next) {
            Some(id) if self.failures < FAILURES_MAX => {
                Next::Page(format!("{}/api/creature/{}", HOST, id), CREATURE_MAX)
            }
            _ => Next::Done(self.loaded),
        }
    }

    /// Takes the page [`Self::next`] asked for, `None` when it did not come.
    pub fn on_page(&mut self, files: &impl Files, stock: &mut Stock, page: Option<&str>) {
        let Some(ids) = &self.ids else {
            // Without an index there is nothing more to ask for.
            self.has_answer = page.is_some();
            self.ids = Some(page.map(index).unwrap_or_default());
            return;
        };
        let card = ids.get(self.next).zip(page);
        match card.and_then(|(id, json)| creature(id, json)) {
            Some(card) => {
                self.failures = 0;
                self.cards.push(card);
            }
            None => self.failures += 1,
        }
        self.next += 1;
        let is_last = matches!(self.next(), Next::Done(_));
        // A few cards at the end do not replace a file with more of them.
        let old = stock.files.get(self.file).map_or(0, |(_, count)| *count);
        let is_enough = is_last && !self.cards.is_empty() && self.cards.len() >= old;
        if self.cards.len() == PER_FILE || is_enough {
            let cards = core::mem::take(&mut self.cards);
            if stock.store(files, self.file, self.day, &cards).is_ok() {
                self.loaded += cards.len();
            }
            self.file += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample;
    use crate::pack::memory::Memory;

    fn encode_base64(bytes: &[u8]) -> String {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for part in bytes.chunks(3) {
            let mut three = [0; 3];
            three[..part.len()].copy_from_slice(part);
            let bits = u32::from_be_bytes([0, three[0], three[1], three[2]]);
            for i in 0..4 {
                let digit = DIGITS[(bits >> (18 - 6 * i) & 63) as usize];
                let is_filled = i <= part.len();
                out.push(if is_filled { char::from(digit) } else { '=' });
            }
        }
        out
    }

    /// What the site sends for a made-up creature.
    fn json(id: u16) -> String {
        let sprite = encode_base64(&sample::card(id, 1).payload()[9..731]);
        format!(
            r#"{{"event_id":"40C3","creature_type":"Cyber","creature_id":"{id:04X}",
            "custom_flags":0,"player_id":null,"sprite_data":"{sprite}","name":"Made \u0055p",
            "trait1":"One","trait2":"Two","trait3":null,"printed":3}}"#
        )
        .replace("null,\"printed\"", "\"\",\"printed\"")
    }

    fn page(ids: impl Iterator<Item = u16>) -> String {
        ids.map(|id| format!("<a href=\"/creature/{id:04X}\">x</a>\n"))
            .collect()
    }

    /// Runs a load; `site` answers for a creature.
    fn load(
        files: &Memory,
        stock: &mut Stock,
        index: Option<&str>,
        site: impl Fn(u16) -> Option<String>,
    ) -> (usize, usize) {
        let mut load = Load::new(20_000);
        let mut pages = 0;
        loop {
            let url = match load.next() {
                Next::Page(url, _) => url,
                Next::Done(count) => return (count, pages),
            };
            pages += 1;
            assert!(pages <= 1 + PLACES);
            let answer = match url.strip_prefix("https://creaturecards.de/api/creature/") {
                Some(id) => site(u16::from_str_radix(id, 16).unwrap()),
                None => {
                    assert_eq!(url, "https://creaturecards.de/index");
                    index.map(String::from)
                }
            };
            load.on_page(files, stock, answer.as_deref());
            assert_eq!(load.is_counted(), index.is_some());
        }
    }

    #[test]
    fn a_load_fills_the_stock() {
        let (files, mut stock) = (Memory::default(), Stock::new());
        let index = page(0x10..0x40);
        let got = load(&files, &mut stock, Some(&index), |id| Some(json(id)));
        assert_eq!(got, (PLACES, 1 + PLACES));
        assert_eq!(files.quota(), FILES);
        let stock = Stock::open(&files);
        assert_eq!(stock.len(), PLACES);
        for place in 0..PLACES {
            let card = stock.card(&files, place).unwrap();
            assert_eq!(card.id().creature, 0x10 + place as u16);
            assert_eq!((card.name(), card.kind_name()), ("Made Up".into(), "CYBER"));
            assert_eq!(card.traits(), ["One", "Two", ""]);
            assert_eq!(card.payload()[9..731], sample::card(1, 1).payload()[9..731]);
            assert!(card.secret().is_empty() && !card.is_genuine());
        }
        assert_eq!(stock.card(&files, PLACES), None);
    }

    #[test]
    fn a_broken_load_keeps_older_opponents() {
        let (files, mut stock) = (Memory::default(), Stock::new());
        let index = page(0x10..0x30);
        load(&files, &mut stock, Some(&index), |id| Some(json(id)));
        for none in [None, Some(""), Some("<html>")] {
            let (count, pages) = load(&files, &mut stock, none, |_| None);
            assert_eq!((count, pages, stock.len()), (0, 1, PLACES));
        }
        // The site is gone after seven creatures.
        let index = page(0x50..0x70);
        let some = |id| (id < 0x57).then(|| json(id));
        let (count, pages) = load(&files, &mut stock, Some(&index), some);
        assert_eq!((count, pages), (5, 1 + 7 + FAILURES_MAX));
        let stock = Stock::open(&files);
        assert_eq!(stock.len(), PLACES);
        let first = |place| stock.card(&files, place).unwrap().id().creature;
        assert_eq!([first(0), first(4), first(5)], [0x50, 0x54, 0x15]);
        // A file that lost its power while it was written is left out.
        files.files.borrow_mut().get_mut("o1.bin").unwrap()[500] ^= 1;
        let stock = Stock::open(&files);
        assert_eq!(stock.len(), PLACES - PER_FILE);
        assert!((0..stock.len()).all(|place| stock.card(&files, place).is_some()));
    }

    #[test]
    fn single_failures_are_left_out() {
        let (files, mut stock) = (Memory::default(), Stock::new());
        let index = page(0..12);
        let odd = |id| (id % 2 == 1).then(|| json(id));
        let (count, _) = load(&files, &mut stock, Some(&index), odd);
        assert_eq!((count, stock.len()), (6, 6));
    }

    #[test]
    fn the_index_is_checked() {
        let ids = index(
            "<a href='/creature/40c3'></a>/creature/40C3 /creature/12345 /creature/12G4
             /creature/ /creature/../x /creature/<script> /creature/00ff?x=1 /creature/\u{fc}000",
        );
        assert_eq!(ids, ["40C3", "00FF"]);
        assert_eq!(index(&page(0..5000)).len(), PLACES);
        assert_eq!(index("/creature/abc"), Vec::<String>::new());
    }

    #[test]
    fn only_whole_creatures_are_taken() {
        let good = json(0x40);
        assert!(creature("0040", &good).is_some());
        assert_eq!(creature("0041", &good), None);
        for (from, to) in [
            ("Cyber", "Dragon"),
            ("Cyber", ""),
            ("\"Cyber\"", "3"),
            ("40C3", "40C3A"),
            ("40C3", "+0C3"),
            ("Made \\u0055p", ""),
            ("Made \\u0055p", "<>\u{fc}"),
            ("\"Made", "[\"Made"),
            ("=\"", "\""),
            ("=\"", "A\""),
            ("=\"", "AAAA=\""),
            ("sprite_data", "sprite"),
        ] {
            let bad = good.replacen(from, to, 1);
            assert_ne!(bad, good);
            assert_eq!(creature("0040", &bad), None, "{from} {to}");
        }
        for len in 0..good.len() {
            assert_eq!(creature("0040", &good[..len]), None);
        }
        assert_eq!(creature("0040", &"[".repeat(CREATURE_MAX)), None);
        let script = good.replacen("Made", "<script>alert(1)</script>\\n", 1);
        let name = creature("0040", &script).unwrap().name();
        assert_eq!(name, "scriptalert1script Up");
    }

    #[test]
    fn damaged_files_never_panic() {
        let good = encode(7, &[sample::card(1, 1), sample::card(2, 2)]);
        assert_eq!(decode(&good).unwrap().1.len(), 2);
        for len in 0..good.len() {
            assert!(decode(&good[..len]).is_none());
        }
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(decode(&bad).is_none());
        }
        let mut wrong = good[..good.len() - SUM_LEN].to_vec();
        wrong[1] = 3;
        wrong.extend(checksum(&wrong));
        assert!(decode(&wrong).is_none());
    }
}
