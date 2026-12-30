//! \file
//! \brief The journal of collected creatures. The list is in memory, cards and
//!        original tags stay in the packs. Pure, host-testable.

use crate::card::{BadgeId, Card, Id, KIND_NAMES};
use crate::original::{self, Original};
use crate::pack::{Failed, Files, Packs, PACKS, RECORD_MAX, SLOTS};
use crate::rules::{take, Creature, Progress, TEAM_SLOTS};
use crate::swap::Listed;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;

/// Places for creatures.
pub const MAX_ENTRIES: usize = PACKS * SLOTS;

/// Record: format, id (event u16, creature u16, type), team and favourite (0 or
/// 1 each), signature (index in [`SIGNATURES`]), number, Unix time of the first scan
/// (i64), scans, wins, losses, day of the last daily battle (u16 each), traits of
/// the creature, source, then the original tag, or the giver and the payload of the
/// card. Numbers are little-endian.
const FORMAT: u8 = 3;
/// Like [`FORMAT`], but without the day and the giver, and with the progress in
/// place of the traits. Released with version 0.1.0; a save turns it into [`FORMAT`].
const FORMAT_0_1: u8 = 2;
const HEAD_LEN: usize = 28 + Creature::TRAITS_LEN;
const SIGNATURES: [Option<bool>; 3] = [None, Some(true), Some(false)];
const FROM_PAYLOAD: u8 = 0;
const FROM_TAG: u8 = 1;
const _: () = assert!(HEAD_LEN + original::LEN_MAX <= RECORD_MAX);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The journal has [`MAX_ENTRIES`] creatures.
    Full,
    /// The creature is already there.
    Known,
    /// A file could not be read or written. Nothing changed.
    Storage,
}

impl From<Failed> for Error {
    fn from(_: Failed) -> Self {
        Self::Storage
    }
}

/// Where a creature comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Its card was scanned.
    Card(Original),
    /// A copy that this badge gave.
    Traded(BadgeId),
}

/// What a scan changed in the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    New,
    /// The creature was only a traded one before.
    Upgraded,
    /// The card was scanned before.
    Known,
}

/// A creature with all that is stored of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub creature: Creature,
    pub source: Source,
    /// Place in the order of finds, from 1 on. It stays when others are deleted.
    pub number: u16,
    /// Unix time of the first scan, or of the trade. 0 when the clock was not set.
    pub first_scan: i64,
    pub scans: u16,
    pub wins: u16,
    pub losses: u16,
    /// Local day of the last daily battle, in days since 1970. 0 for none.
    pub fought: u16,
    pub in_team: bool,
    pub favourite: bool,
    /// Whether the organisers signed the card, `None` until it was checked.
    pub genuine: Option<bool>,
}

impl Entry {
    fn new(creature: Creature, source: Source, number: u16, at: i64) -> Self {
        Self {
            creature,
            source,
            number,
            first_scan: at,
            scans: 0,
            wins: 0,
            losses: 0,
            fought: 0,
            in_team: false,
            favourite: false,
            genuine: None,
        }
    }

    pub fn id(&self) -> Id {
        self.creature.card.id()
    }

    /// Uses the daily battle of the day `today`. `false` when that was done.
    pub fn use_daily_battle(&mut self, today: u16) -> bool {
        core::mem::replace(&mut self.fought, today) != today
    }

    /// Counts a battle that gave `points` and returns the number of levels
    /// gained.
    pub fn finish_battle(&mut self, won: bool, points: u8) -> u8 {
        let count = if won {
            &mut self.wins
        } else {
            &mut self.losses
        };
        *count = count.saturating_add(1);
        self.creature.progress.add_xp(points)
    }

    /// The scanned tag, `None` for a traded creature.
    pub fn original(&self) -> Option<&Original> {
        match &self.source {
            Source::Card(original) => Some(original),
            Source::Traded(_) => None,
        }
    }

    /// The badge that gave the copy, `None` for a scanned one.
    pub fn giver(&self) -> Option<BadgeId> {
        match self.source {
            Source::Card(_) => None,
            Source::Traded(giver) => Some(giver),
        }
    }

    /// Takes the tag of a scan at the time `at`.
    fn scanned(&mut self, card: Card, newer: Original, at: i64) -> Found {
        let mut found = Found::Known;
        match &mut self.source {
            Source::Card(original) => {
                original.complete_with(newer);
                self.scans = self.scans.saturating_add(1);
            }
            Source::Traded(_) => {
                self.source = Source::Card(newer);
                (self.first_scan, self.scans, self.genuine) = (at, 1, None);
                self.creature.card = card;
                found = Found::Upgraded;
            }
        }
        let area = self.original().and_then(Original::area);
        if let Some(card) = area.and_then(|a| Card::from_tag(&a).ok()) {
            if card != self.creature.card {
                self.creature.card = card;
                self.genuine = None;
            }
        }
        found
    }

    fn to_bytes(&self) -> Vec<u8> {
        let id = self.id();
        let mut out = Vec::from([FORMAT]);
        out.extend(id.event.to_le_bytes());
        out.extend(id.creature.to_le_bytes());
        let signature = match self.genuine {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        };
        let flags = [self.in_team, self.favourite].map(u8::from);
        out.extend([id.kind, flags[0], flags[1], signature]);
        out.extend(self.number.to_le_bytes());
        out.extend(self.first_scan.to_le_bytes());
        for count in [self.scans, self.wins, self.losses] {
            out.extend(count.to_le_bytes());
        }
        out.extend(self.fought.to_le_bytes());
        out.extend(self.creature.traits_to_bytes());
        match &self.source {
            Source::Card(original) => {
                out.push(FROM_TAG);
                out.extend(original.to_bytes());
            }
            Source::Traded(giver) => {
                out.push(FROM_PAYLOAD);
                out.extend(giver.0);
                out.extend(self.creature.card.payload());
            }
        }
        out
    }

    /// `None` for damaged bytes or another format.
    fn from_bytes(mut bytes: &[u8]) -> Option<Self> {
        let (id, record) = (record_id(bytes)?, bytes);
        let [format, _, _, _, _, _, team @ (0 | 1), favourite @ (0 | 1), signature] =
            take(&mut bytes)?
        else {
            return None;
        };
        let number = u16::from_le_bytes(take(&mut bytes)?);
        let first_scan = i64::from_le_bytes(take(&mut bytes)?);
        let mut count = || take(&mut bytes).map(u16::from_le_bytes);
        let (scans, wins, losses) = (count()?, count()?, count()?);
        let is_old = format == FORMAT_0_1;
        let fought = if is_old { 0 } else { count()? };
        let progress = Progress::from_bytes(*bytes.first_chunk()?)?;
        let traits_len = if is_old {
            Progress::LEN
        } else {
            Creature::TRAITS_LEN
        };
        let (traits, rest) = bytes.split_at_checked(traits_len)?;
        bytes = rest;
        let (card, source) = match take(&mut bytes)? {
            [FROM_PAYLOAD] => {
                let giver = if is_old { [0; 3] } else { take(&mut bytes)? };
                (Card::from_payload(bytes)?, Source::Traded(BadgeId(giver)))
            }
            [FROM_TAG] => {
                let original = Original::from_bytes(bytes)?;
                let card = Card::from_tag(&original.area()?).ok()?;
                (card, Source::Card(original))
            }
            _ => return None,
        };
        let creature = match traits.try_into() {
            Ok(traits) => Creature::from_traits(traits, card)?,
            Err(_) => Creature {
                progress,
                ..Creature::fresh(card, hash(record))
            },
        };
        let entry = Self {
            creature,
            source,
            number,
            first_scan,
            scans,
            wins,
            losses,
            fought,
            in_team: team == 1,
            favourite: favourite == 1,
            genuine: *SIGNATURES.get(usize::from(signature))?,
        };
        (entry.id() == id).then_some(entry)
    }
}

/// FNV-1a. The fingerprint of a creature from a record without one, so it stays
/// the same until the record is saved.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x100_0000_01B3)
    })
}

/// Id of the creature in a record.
fn record_id(record: &[u8]) -> Option<Id> {
    let [FORMAT | FORMAT_0_1, a, b, c, d, kind, ..] = *record else {
        return None;
    };
    Some(Id {
        event: u16::from_le_bytes([a, b]),
        creature: u16::from_le_bytes([c, d]),
        kind,
    })
}

/// What the list and the overview need of a creature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub id: Id,
    pub name: String,
    pub number: u16,
    pub first_scan: i64,
    pub scans: u16,
    pub level: u8,
    /// Like [`Entry::fought`].
    pub fought: u16,
    pub in_team: bool,
    pub favourite: bool,
    pub genuine: Option<bool>,
    /// A copy of another badge.
    pub traded: bool,
    pack: u8,
}

impl Head {
    fn new(entry: &Entry, pack: usize) -> Self {
        Self {
            id: entry.id(),
            name: entry.creature.card.name(),
            number: entry.number,
            first_scan: entry.first_scan,
            scans: entry.scans,
            level: entry.creature.progress.level(),
            fought: entry.fought,
            in_team: entry.in_team,
            favourite: entry.favourite,
            genuine: entry.genuine,
            traded: entry.giver().is_some(),
            pack: pack as u8,
        }
    }
}

/// Order of the journal on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Newest,
    Name,
    Kind,
    Event,
    Favourites,
    Level,
    /// Creatures that may still fight today first.
    Daily,
}

impl Sort {
    pub const ALL: [Self; 7] = [
        Self::Newest,
        Self::Name,
        Self::Kind,
        Self::Event,
        Self::Favourites,
        Self::Level,
        Self::Daily,
    ];
}

/// The collection in numbers.
#[derive(Debug, PartialEq, Eq)]
pub struct Overview<'a> {
    pub creatures: usize,
    /// Those of them that are copies of other badges. Signatures, scans and times
    /// count for the scanned ones only.
    pub traded: usize,
    pub events: usize,
    /// Creatures of each type, in the order of `card::KIND_NAMES`.
    pub kinds: [usize; KIND_NAMES.len()],
    pub signed: usize,
    pub scans: u32,
    /// Among the creatures with a known time.
    pub first: Option<&'a Head>,
    pub latest: Option<&'a Head>,
}

/// The creatures in the order of their ids.
#[derive(Debug, Default)]
pub struct Journal {
    heads: Vec<Head>,
    packs: Packs,
}

impl Journal {
    pub const fn new() -> Self {
        Self {
            heads: Vec::new(),
            packs: Packs::new(),
        }
    }

    /// Reads the heads of a pack, one of [`Packs::stored`], and returns the
    /// number of damaged records.
    pub fn open(&mut self, files: &impl Files, pack: usize) -> usize {
        let (records, mut lost) = self.packs.open(files, pack);
        for record in records {
            match Entry::from_bytes(&record).map(|e| (self.find(e.id()), e)) {
                Some((Err(at), entry)) => self.heads.insert(at, Head::new(&entry, pack)),
                _ => lost += 1,
            }
        }
        lost
    }

    pub fn heads(&self) -> &[Head] {
        &self.heads
    }

    /// The creatures for a trade, in the order of their ids.
    pub fn listed(&self) -> Vec<Listed> {
        let listed = |h: &Head| Listed {
            id: h.id,
            name: h.name.clone(),
        };
        self.heads.iter().map(listed).collect()
    }

    fn find(&self, id: Id) -> Result<usize, usize> {
        self.heads.binary_search_by_key(&id, |head| head.id)
    }

    pub fn head(&self, id: Id) -> Option<&Head> {
        self.find(id).ok().map(|i| &self.heads[i])
    }

    fn next_number(&self) -> u16 {
        let last = self.heads.iter().map(|h| h.number).max();
        last.map_or(1, |n| n.saturating_add(1))
    }

    /// Whether the creature has a place.
    pub fn has_room(&self, id: Id) -> bool {
        self.find(id).is_ok() || self.free_pack().is_some()
    }

    fn used(&self, pack: usize) -> usize {
        let in_pack = |head: &&Head| usize::from(head.pack) == pack;
        self.heads.iter().filter(in_pack).count()
    }

    fn free_pack(&self) -> Option<usize> {
        (0..PACKS).find(|pack| self.used(*pack) < SLOTS)
    }

    /// Records of the pack but the one of `id`.
    fn others(&self, files: &impl Files, pack: usize, id: Id) -> Result<Vec<Vec<u8>>, Failed> {
        if self.used(pack) == 0 {
            return Ok(Vec::new());
        }
        let mut records = self.packs.read(files, pack)?;
        records.retain(|record| record_id(record) != Some(id));
        Ok(records)
    }

    /// Reads a creature, `None` for an unknown one or after a failure.
    pub fn load(&self, files: &impl Files, id: Id) -> Option<Entry> {
        let pack = usize::from(self.head(id)?.pack);
        let records = self.packs.read(files, pack).ok()?;
        let record = records.iter().find(|r| record_id(r) == Some(id))?;
        Entry::from_bytes(record)
    }

    /// Stores a new or changed creature.
    pub fn save(&mut self, files: &impl Files, entry: &Entry) -> Result<(), Error> {
        let id = entry.id();
        let place = self.find(id);
        let pack = match place {
            Ok(at) => usize::from(self.heads[at].pack),
            Err(_) => self.free_pack().ok_or(Error::Full)?,
        };
        let mut records = self.others(files, pack, id)?;
        records.push(entry.to_bytes());
        self.packs.write(files, pack, &records)?;
        let head = Head::new(entry, pack);
        match place {
            Ok(at) => self.heads[at] = head,
            Err(at) => self.heads.insert(at, head),
        }
        Ok(())
    }

    pub fn remove(&mut self, files: &impl Files, id: Id) -> Result<(), Error> {
        let at = self.find(id).map_err(|_| Error::Storage)?;
        let pack = usize::from(self.heads[at].pack);
        let records = self.others(files, pack, id)?;
        self.packs.write(files, pack, &records)?;
        self.heads.remove(at);
        Ok(())
    }

    /// Adds a scanned card at level 1. A known creature counts one more scan and
    /// gets what was missing of its tag; a traded one becomes a scanned one and
    /// keeps what it gained. `random` is any number.
    pub fn scan(
        &mut self,
        files: &impl Files,
        card: Card,
        original: Original,
        at: i64,
        random: u64,
    ) -> Result<(Entry, Found), Error> {
        let id = card.id();
        let (entry, found) = if self.head(id).is_some() {
            let mut entry = self.load(files, id).ok_or(Error::Storage)?;
            let found = entry.scanned(card, original, at);
            (entry, found)
        } else {
            let creature = Creature::fresh(card, random);
            let source = Source::Card(original);
            let mut entry = Entry::new(creature, source, self.next_number(), at);
            entry.scans = 1;
            (entry, Found::New)
        };
        self.save(files, &entry)?;
        Ok((entry, found))
    }

    /// Adds a copy that the badge `giver` gave.
    pub fn add_traded(
        &mut self,
        files: &impl Files,
        creature: Creature,
        giver: BadgeId,
        at: i64,
    ) -> Result<Entry, Error> {
        if self.head(creature.card.id()).is_some() {
            return Err(Error::Known);
        }
        let entry = Entry::new(creature, Source::Traded(giver), self.next_number(), at);
        self.save(files, &entry)?;
        Ok(entry)
    }

    /// Whether the team has a place.
    pub fn team_has_room(&self) -> bool {
        self.heads.iter().filter(|h| h.in_team).count() < TEAM_SLOTS
    }

    /// Creatures that may still have their daily battle on the day `today`.
    pub fn open_battles(&self, today: u16) -> usize {
        self.heads.iter().filter(|h| h.fought != today).count()
    }

    /// Ids of the creatures with `search` in their name, in the order `sort`:
    /// the newest, the favourites or the highest level first. `today` is a day like
    /// [`Entry::fought`].
    pub fn sorted(&self, sort: Sort, search: &str, today: Option<u16>) -> Vec<Id> {
        let search = search.to_lowercase();
        let found = |h: &&Head| h.name.to_lowercase().contains(&search);
        let mut heads: Vec<&Head> = self.heads.iter().filter(found).collect();
        // The id starts with the event, so the heads are in its order.
        match sort {
            Sort::Newest => heads.sort_by_key(|h| Reverse(h.number)),
            Sort::Name => heads.sort_by_cached_key(|h| h.name.to_lowercase()),
            Sort::Kind => heads.sort_by_key(|h| h.id.kind),
            Sort::Event => {}
            Sort::Favourites => heads.sort_by_key(|h| (!h.favourite, Reverse(h.number))),
            Sort::Level => heads.sort_by_key(|h| Reverse(h.level)),
            Sort::Daily => heads.sort_by_key(|h| (Some(h.fought) == today, Reverse(h.number))),
        }
        heads.into_iter().map(|h| h.id).collect()
    }

    pub fn overview(&self) -> Overview<'_> {
        let mut kinds = [0; KIND_NAMES.len()];
        for head in &self.heads {
            kinds[usize::from(head.id.kind) - 1] += 1;
        }
        let scanned = || self.heads.iter().filter(|h| !h.traded);
        let dated = || scanned().filter(|h| h.first_scan > 0);
        Overview {
            creatures: self.heads.len(),
            traded: self.heads.iter().filter(|h| h.traded).count(),
            events: self.heads.chunk_by(|a, b| a.id.event == b.id.event).count(),
            kinds,
            signed: scanned().filter(|h| h.genuine == Some(true)).count(),
            scans: scanned().map(|h| u32::from(h.scans)).sum(),
            first: dated().min_by_key(|h| h.first_scan),
            latest: dated().max_by_key(|h| h.first_scan),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample::card;
    use crate::original::sample::original;
    use crate::pack::memory::Memory;
    use crate::rules::Stat;

    fn scan(j: &mut Journal, files: &Memory, card: Card, at: i64) -> Result<Entry, Error> {
        let original = original(&card);
        Ok(j.scan(files, card, original, at, 7)?.0)
    }

    /// The journal after a restart, and its damaged records.
    fn restart(files: &Memory) -> (Journal, usize) {
        let mut j = Journal::new();
        let lost = Packs::stored(files)
            .into_iter()
            .map(|p| j.open(files, p))
            .sum();
        (j, lost)
    }

    fn change(j: &mut Journal, files: &Memory, id: Id, f: impl FnOnce(&mut Entry)) {
        let mut entry = j.load(files, id).unwrap();
        f(&mut entry);
        j.save(files, &entry).unwrap();
    }

    #[test]
    fn duplicates_count_up() {
        let (mut j, files) = (Journal::new(), Memory::default());
        assert_eq!(scan(&mut j, &files, card(7, 2), 100).unwrap().scans, 1);
        scan(&mut j, &files, card(7, 3), 150).unwrap();
        change(&mut j, &files, card(7, 2).id(), |e| {
            e.finish_battle(true, 9);
        });
        let again = scan(&mut j, &files, card(7, 2), 200).unwrap();
        assert_eq!((again.scans, again.first_scan), (2, 100));
        assert_eq!(again.creature.progress.level(), 4);
        assert_eq!(j.heads().len(), 2);
        assert_eq!(files.list().len(), 1);
    }

    const GIVER: BadgeId = BadgeId([0xC3, 0xB2, 0xA1]);

    fn copy(id: u16, level: u8) -> Creature {
        Creature {
            progress: Progress::at_level(level),
            ..Creature::fresh(card(id, 1), level.into())
        }
    }

    #[test]
    fn a_traded_creature_names_the_badge_that_gave_it() {
        let (mut j, files) = (Journal::new(), Memory::default());
        let traded = j.add_traded(&files, copy(1, 5), GIVER, 9).unwrap();
        assert_eq!((&traded.creature, traded.first_scan), (&copy(1, 5), 9));
        assert_eq!((traded.number, traded.scans), (1, 0));
        let (j, _) = restart(&files);
        let entry = j.load(&files, card(1, 1).id()).unwrap();
        assert_eq!(entry.giver(), Some(GIVER));
        assert_eq!(GIVER.text().as_deref(), Some("A1B2C3"));
        assert!(entry.original().is_none() && j.heads()[0].traded);
        // A badge that gives the copy to a third one is its giver there.
        let (mut third, files) = (Journal::new(), Memory::default());
        let other = BadgeId::from_number(0xAB);
        let entry = third.add_traded(&files, entry.creature, other, 9).unwrap();
        assert_eq!(other.text().as_deref(), Some("0000AB"));
        assert_eq!(entry.giver(), Some(other));
    }

    #[test]
    fn a_trade_never_changes_a_known_creature() {
        let (mut j, files) = (Journal::new(), Memory::default());
        let mut before = scan(&mut j, &files, card(1, 1), 5).unwrap();
        before.genuine = Some(true);
        j.save(&files, &before).unwrap();
        j.add_traded(&files, copy(2, 1), GIVER, 9).unwrap();
        for id in [1, 2] {
            let refused = j.add_traded(&files, copy(id, 90), BadgeId::UNKNOWN, 10);
            assert_eq!(refused, Err(Error::Known));
        }
        let (j, _) = restart(&files);
        assert_eq!(j.load(&files, before.id()), Some(before));
        let traded = j.load(&files, card(2, 1).id()).unwrap();
        assert_eq!((traded.giver(), traded.first_scan), (Some(GIVER), 9));
    }

    #[test]
    fn the_card_of_a_traded_creature_makes_it_a_find() {
        let (mut j, files) = (Journal::new(), Memory::default());
        scan(&mut j, &files, card(7, 1), 5).unwrap();
        let mut traded = j.add_traded(&files, copy(1, 42), GIVER, 9).unwrap();
        assert!(traded.creature.progress.train(Stat::Block));
        traded.favourite = true;
        j.save(&files, &traded).unwrap();
        let tag = original(&card(1, 1));
        let found = j.scan(&files, card(1, 1), tag.clone(), 77, 8).unwrap();
        let expected = Entry {
            source: Source::Card(tag),
            first_scan: 77,
            scans: 1,
            ..traded
        };
        assert_eq!(found, (expected.clone(), Found::Upgraded));
        let (mut j, _) = restart(&files);
        assert_eq!(j.load(&files, expected.id()), Some(expected.clone()));
        assert!(!j.head(expected.id()).unwrap().traded);
        let again = scan(&mut j, &files, card(1, 1), 99).unwrap();
        assert_eq!((again.scans, again.first_scan), (2, 77));
    }

    /// The record of an entry as version 0.1.0 wrote it.
    fn old_record(entry: &Entry) -> Vec<u8> {
        let mut record = entry.to_bytes();
        record[0] = FORMAT_0_1;
        record.drain(25..27);
        let progress_end = 25 + Progress::LEN;
        record.drain(progress_end..25 + Creature::TRAITS_LEN);
        if record[progress_end] == FROM_PAYLOAD {
            record.drain(progress_end + 1..progress_end + 4);
        }
        record
    }

    #[test]
    fn records_of_the_first_version_are_converted() {
        let tag = Source::Card(original(&card(1, 1)));
        let mut scanned = Entry::new(copy(1, 34), tag, 5, 99);
        assert!(scanned.creature.progress.train(Stat::Charge));
        (scanned.scans, scanned.wins, scanned.losses) = (3, 2, 1);
        (scanned.genuine, scanned.favourite, scanned.in_team) = (Some(true), true, true);
        let mut traded = Entry::new(copy(2, 7), Source::Traded(BadgeId::UNKNOWN), 6, 98);
        traded.scans = 2;
        let files = Memory::default();
        let records = [&scanned, &traded].map(old_record);
        Packs::new().write(&files, 0, &records).unwrap();
        let (mut j, lost) = restart(&files);
        assert_eq!((j.heads().len(), lost), (2, 0));
        for (mut expected, record) in [scanned, traded].into_iter().zip(&records) {
            let entry = j.load(&files, expected.id()).unwrap();
            expected.creature.fingerprint = hash(record);
            assert_eq!(entry, expected);
            // After the first save the pack holds records of both formats.
            j.save(&files, &entry).unwrap();
            assert_eq!(restart(&files).0.load(&files, entry.id()), Some(entry));
        }
        assert_eq!(restart(&files).1, 0);
        for record in &records {
            for len in 0..record.len() {
                assert_eq!(Entry::from_bytes(&record[..len]), None);
            }
        }
    }

    /// CREATURES_FOLDER names a copy of the files of a badge with version 0.1.0.
    #[test]
    #[ignore = "needs the files of a badge"]
    fn a_real_journal_is_converted() {
        let files = Memory::default();
        let folder = std::env::var("CREATURES_FOLDER").unwrap();
        for file in std::fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().into();
            let data = std::fs::read(&path).unwrap();
            files.files.borrow_mut().insert(name, data);
        }
        let mut raw = Vec::new();
        for pack in Packs::stored(&files) {
            raw.extend(Packs::new().open(&files, pack).0);
        }
        let (mut j, lost) = restart(&files);
        assert_eq!((j.heads().len(), lost), (raw.len(), 0));
        let load = |j: &Journal, record: &[u8]| j.load(&files, record_id(record).unwrap()).unwrap();
        let before: Vec<Entry> = raw.iter().map(|record| load(&j, record)).collect();
        for (entry, record) in before.iter().zip(&raw) {
            assert!(old_record(entry) == *record, "number {}", entry.number);
            j.save(&files, entry).unwrap();
        }
        let (j, lost) = restart(&files);
        assert_eq!((j.heads().len(), lost), (raw.len(), 0));
        for (entry, record) in before.iter().zip(&raw) {
            assert!(load(&j, record) == *entry, "number {}", entry.number);
            assert_eq!(entry.to_bytes()[0], FORMAT);
        }
        println!("{} creatures", raw.len());
    }

    #[test]
    fn records_round_trip() {
        let (mut j, files) = (Journal::new(), Memory::default());
        let mut partly = original(&card(8, 1));
        partly.pages[227] = None;
        j.scan(&files, card(8, 1), partly.clone(), 5, 0).unwrap();
        scan(&mut j, &files, card(7, 2), 1_798_500_000).unwrap();
        change(&mut j, &files, card(7, 2).id(), |e| {
            e.finish_battle(true, 100);
            e.finish_battle(false, 50);
            assert!(e.creature.progress.train(Stat::Block));
            (e.genuine, e.favourite, e.in_team) = (Some(false), true, true);
        });
        let (restored, lost) = restart(&files);
        assert_eq!(lost, 0);
        assert_eq!(restored.heads(), j.heads());
        for id in [card(7, 2).id(), card(8, 1).id()] {
            let entry = restored.load(&files, id).unwrap();
            assert_eq!(Some(entry.clone()), j.load(&files, id));
            assert_eq!(Entry::from_bytes(&entry.to_bytes()), Some(entry));
        }
        let entry = restored.load(&files, card(8, 1).id()).unwrap();
        assert_eq!(entry.original(), Some(&partly));
    }

    #[test]
    fn damaged_records_never_panic() {
        let tag = Source::Card(original(&card(1, 1)));
        for source in [Source::Traded(GIVER), tag] {
            let entry = Entry::new(copy(1, 20), source, 1, 1);
            let good = entry.to_bytes();
            for len in 0..good.len() {
                assert_eq!(Entry::from_bytes(&good[..len]), None);
            }
            assert_eq!(Entry::from_bytes(&[&good[..], &[0]].concat()), None);
            for at in 0..good.len() {
                for flip in [1, 0x80, 0xFF] {
                    let mut bad = good.clone();
                    bad[at] ^= flip;
                    if let Some(e) = Entry::from_bytes(&bad) {
                        e.creature.stats();
                        e.to_bytes();
                    }
                }
            }
        }
    }

    #[test]
    fn a_full_journal_takes_only_known_creatures() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for i in 0..MAX_ENTRIES as u16 {
            scan(&mut j, &files, card(i, 1), 5).unwrap();
        }
        assert_eq!(files.quota(), 118);
        let new = card(9999, 1);
        assert!(!j.has_room(new.id()) && j.has_room(card(3, 1).id()));
        assert_eq!(scan(&mut j, &files, new.clone(), 0), Err(Error::Full));
        assert_eq!(scan(&mut j, &files, card(3, 1), 0).unwrap().scans, 2);
        j.remove(&files, card(200, 1).id()).unwrap();
        assert!(scan(&mut j, &files, new, 0).is_ok());
        let (restored, lost) = restart(&files);
        assert_eq!((restored.heads(), lost), (j.heads(), 0));
        assert!(j.heads().is_sorted_by_key(|h| h.id));
        // Version 0.1.0 filled more packs; these are still read and changed.
        let late = copy(8888, 3);
        let entry = Entry::new(late, Source::Traded(GIVER), 999, 1);
        Packs::new().write(&files, 61, &[entry.to_bytes()]).unwrap();
        let (mut j, lost) = restart(&files);
        assert_eq!((j.heads().len(), lost), (MAX_ENTRIES + 1, 0));
        change(&mut j, &files, entry.id(), |e| e.favourite = true);
        assert!(
            restart(&files)
                .0
                .load(&files, entry.id())
                .unwrap()
                .favourite
        );
    }

    #[test]
    fn an_interrupted_write_loses_only_the_change() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for i in 0..5 {
            scan(&mut j, &files, card(i, 1), 5).unwrap();
        }
        let before = j.heads().to_vec();
        for (cut, id) in [(0, 2), (3000, 2), (3000, 6)] {
            files.cut.set(Some(cut));
            assert_eq!(scan(&mut j, &files, card(id, 1), 9), Err(Error::Storage));
            assert_eq!(j.heads(), before);
            files.power_on();
            assert_eq!(restart(&files).0.heads(), before);
        }
    }

    #[test]
    fn a_damaged_pack_keeps_the_other_records() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for i in 0..5 {
            scan(&mut j, &files, card(i, 1), 5).unwrap();
        }
        let name = files.list().remove(0);
        // In the third slot.
        files.files.borrow_mut().get_mut(&name).unwrap()[12 + 2 * 1168 + 500] ^= 1;
        let (mut j, lost) = restart(&files);
        assert_eq!((j.heads().len(), lost), (4, 1));
        for i in 5..9 {
            scan(&mut j, &files, card(i, 1), 5).unwrap();
        }
        assert_eq!(restart(&files).0.heads().len(), 8);
    }

    #[test]
    fn deleting_the_last_creature_deletes_the_file() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for i in 0..2 {
            scan(&mut j, &files, card(i, 1), 5).unwrap();
        }
        j.remove(&files, card(0, 1).id()).unwrap();
        assert_eq!(restart(&files).0.heads(), j.heads());
        j.remove(&files, card(1, 1).id()).unwrap();
        assert!(files.list().is_empty() && j.heads().is_empty());
        assert_eq!(j.remove(&files, card(1, 1).id()), Err(Error::Storage));
        scan(&mut j, &files, card(1, 1), 5).unwrap();
        assert_eq!(restart(&files).0.heads(), j.heads());
    }

    #[test]
    fn the_team_has_three_places() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for i in 0..4 {
            scan(&mut j, &files, card(i, 1), 5).unwrap();
        }
        for i in 0..3 {
            assert!(j.team_has_room());
            change(&mut j, &files, card(i, 1).id(), |e| e.in_team = true);
        }
        assert!(!j.team_has_room());
    }

    #[test]
    fn each_creature_fights_once_a_day() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for i in 0..3 {
            scan(&mut j, &files, card(i, 1), 5).unwrap();
        }
        assert_eq!(j.open_battles(100), 3);
        for left in (0..3).rev() {
            let id = j.sorted(Sort::Daily, "", Some(100))[0];
            // The day is stored before the battle, which breaks off.
            change(&mut j, &files, id, |e| assert!(e.use_daily_battle(100)));
            j = restart(&files).0;
            assert_eq!(j.open_battles(100), left);
            change(&mut j, &files, id, |e| assert!(!e.use_daily_battle(100)));
        }
        // The next day, and a clock that was turned back.
        assert_eq!((j.open_battles(101), j.open_battles(99)), (3, 3));
        change(&mut j, &files, card(1, 1).id(), |e| {
            assert!(e.use_daily_battle(99));
            assert!(e.use_daily_battle(100));
        });
    }

    #[test]
    fn sorting() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for (i, kind, at) in [(1, 5, 30), (2, 1, 10), (3, 3, 20)] {
            scan(&mut j, &files, card(i, kind), at).unwrap();
        }
        change(&mut j, &files, card(3, 3).id(), |e| {
            e.finish_battle(true, 50);
        });
        change(&mut j, &files, card(2, 1).id(), |e| e.favourite = true);
        change(&mut j, &files, card(3, 3).id(), |e| e.fought = 9);
        let order = |sort| -> Vec<u16> {
            let ids = j.sorted(sort, "pointer", Some(9));
            ids.iter().map(|id| id.creature).collect()
        };
        let expected = [
            vec![3, 2, 1],
            vec![1, 2, 3],
            vec![2, 3, 1],
            vec![1, 2, 3],
            vec![2, 3, 1],
            vec![3, 1, 2],
            vec![2, 1, 3],
        ];
        assert_eq!(Sort::ALL.map(order), expected);
        assert!(j.sorted(Sort::Name, "pointer 8", None).is_empty());
    }

    #[test]
    fn numbers_follow_the_finds_without_a_clock() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for creature in [9, 2, 5] {
            scan(&mut j, &files, card(creature, 1), 0).unwrap();
        }
        j.remove(&files, card(2, 1).id()).unwrap();
        scan(&mut j, &files, card(1, 1), 0).unwrap();
        scan(&mut j, &files, card(9, 1), 0).unwrap();
        let number = |creature| j.head(card(creature, 1).id()).unwrap().number;
        assert_eq!([9, 5, 1].map(number), [1, 3, 4]);
        let newest = j.sorted(Sort::Newest, "", None);
        assert_eq!(newest[0], card(1, 1).id());
    }

    #[test]
    fn the_overview_counts() {
        let (mut j, files) = (Journal::new(), Memory::default());
        let empty = j.overview();
        assert_eq!((empty.events, empty.scans, empty.first), (0, 0, None));
        for (i, kind, at) in [(1, 5, 30), (2, 1, 0), (3, 5, 20), (1, 5, 40)] {
            scan(&mut j, &files, card(i, kind), at).unwrap();
        }
        let mut payload = *card(4, 8).payload();
        payload[0] = 0x39;
        let other = Card::from_payload(&payload).unwrap();
        scan(&mut j, &files, other, 25).unwrap();
        change(&mut j, &files, card(3, 5).id(), |e| e.genuine = Some(true));
        let o = j.overview();
        assert_eq!((o.creatures, o.events, o.signed, o.scans), (4, 2, 1, 5));
        assert_eq!(o.traded, 0);
        assert_eq!(o.kinds, [1, 0, 0, 0, 2, 0, 0, 1]);
        let found = [o.first, o.latest].map(|h| h.unwrap().id.creature);
        assert_eq!(found, [3, 1]);
        let mut traded = j.add_traded(&files, copy(50, 1), GIVER, 99).unwrap();
        (traded.genuine, traded.scans) = (Some(true), 4);
        j.save(&files, &traded).unwrap();
        let o = j.overview();
        assert_eq!((o.creatures, o.traded, o.signed, o.scans), (5, 1, 1, 5));
        assert_eq!(o.latest.unwrap().id.creature, 1);
    }
}
