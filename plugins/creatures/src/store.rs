//! \file
//! \brief The journal of collected creatures. The list is in memory, cards and
//!        original tags stay in the packs. Pure, host-testable.

use crate::card::{Card, Id, KIND_NAMES};
use crate::original::{self, Original};
use crate::pack::{Failed, Files, Packs, PACKS, RECORD_MAX, SLOTS};
use crate::rules::{take, Creature, Progress, TEAM_SLOTS};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;

/// Most creatures.
pub const MAX_ENTRIES: usize = PACKS * SLOTS;

/// Record: format, id (event u16, creature u16, type), team and favourite (0 or
/// 1 each), signature (index in [`SIGNATURES`]), number, Unix time of the first scan
/// (i64), scans, wins, losses (u16 each), progress, source, then the original
/// tag or the payload of the card. Numbers are little-endian.
const FORMAT: u8 = 2;
const HEAD_LEN: usize = 26 + Progress::LEN;
const SIGNATURES: [Option<bool>; 3] = [None, Some(true), Some(false)];
const FROM_PAYLOAD: u8 = 0;
const FROM_TAG: u8 = 1;
const _: () = assert!(HEAD_LEN + original::LEN_MAX <= RECORD_MAX);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The journal has [`MAX_ENTRIES`] creatures.
    Full,
    /// A file could not be read or written. Nothing changed.
    Storage,
}

impl From<Failed> for Error {
    fn from(_: Failed) -> Self {
        Self::Storage
    }
}

/// A creature with all that is stored of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub creature: Creature,
    /// The scanned tag, `None` for a creature received by trade.
    pub original: Option<Original>,
    /// Place in the order of finds, from 1 on. It stays when others are deleted.
    pub number: u16,
    /// Unix time, 0 when the clock was not set.
    pub first_scan: i64,
    /// Scans and trades that brought the creature.
    pub scans: u16,
    pub wins: u16,
    pub losses: u16,
    pub in_team: bool,
    pub favourite: bool,
    /// Whether the organisers signed the card, `None` until it was checked.
    pub genuine: Option<bool>,
}

impl Entry {
    fn new(creature: Creature, number: u16, at: i64) -> Self {
        Self {
            creature,
            original: None,
            number,
            first_scan: at,
            scans: 0,
            wins: 0,
            losses: 0,
            in_team: false,
            favourite: false,
            genuine: None,
        }
    }

    pub fn id(&self) -> Id {
        self.creature.card.id()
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

    /// User memory for a copy: that of the original tag, or one rebuilt from
    /// the card.
    pub fn user_memory(&self) -> Vec<u8> {
        self.original
            .as_ref()
            .and_then(Original::area)
            .unwrap_or_else(|| self.creature.card.user_memory())
    }

    fn set_original(&mut self, newer: Original) {
        match &mut self.original {
            Some(original) => original.complete_with(newer),
            None => self.original = Some(newer),
        }
        let area = self.original.as_ref().and_then(Original::area);
        if let Some(card) = area.and_then(|a| Card::from_tag(&a).ok()) {
            if card != self.creature.card {
                self.creature.card = card;
                self.genuine = None;
            }
        }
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
        out.extend(self.creature.progress.to_bytes());
        match &self.original {
            Some(original) => {
                out.push(FROM_TAG);
                out.extend(original.to_bytes());
            }
            None => {
                out.push(FROM_PAYLOAD);
                out.extend(self.creature.card.payload());
            }
        }
        out
    }

    /// `None` for damaged bytes or another format.
    fn from_bytes(mut bytes: &[u8]) -> Option<Self> {
        let id = record_id(bytes)?;
        let [_, _, _, _, _, _, team @ (0 | 1), favourite @ (0 | 1), signature] = take(&mut bytes)?
        else {
            return None;
        };
        let number = u16::from_le_bytes(take(&mut bytes)?);
        let first_scan = i64::from_le_bytes(take(&mut bytes)?);
        let mut count = || take(&mut bytes).map(u16::from_le_bytes);
        let (scans, wins, losses) = (count()?, count()?, count()?);
        let progress = Progress::from_bytes(take(&mut bytes)?)?;
        let (card, original) = match take(&mut bytes)? {
            [FROM_PAYLOAD] => (Card::from_payload(bytes)?, None),
            [FROM_TAG] => {
                let original = Original::from_bytes(bytes)?;
                (Card::from_tag(&original.area()?).ok()?, Some(original))
            }
            _ => return None,
        };
        let entry = Self {
            creature: Creature { card, progress },
            original,
            number,
            first_scan,
            scans,
            wins,
            losses,
            in_team: team == 1,
            favourite: favourite == 1,
            genuine: *SIGNATURES.get(usize::from(signature))?,
        };
        (entry.id() == id).then_some(entry)
    }
}

/// Id of the creature in a record.
fn record_id(record: &[u8]) -> Option<Id> {
    let [FORMAT, a, b, c, d, kind, ..] = *record else {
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
    pub in_team: bool,
    pub favourite: bool,
    pub genuine: Option<bool>,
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
            in_team: entry.in_team,
            favourite: entry.favourite,
            genuine: entry.genuine,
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
}

impl Sort {
    pub const ALL: [Self; 6] = [
        Self::Newest,
        Self::Name,
        Self::Kind,
        Self::Event,
        Self::Favourites,
        Self::Level,
    ];
}

/// The collection in numbers.
#[derive(Debug, PartialEq, Eq)]
pub struct Overview<'a> {
    pub creatures: usize,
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

    /// Adds a scanned card at level 1, or counts one more scan and adds what
    /// was missing of its tag.
    pub fn scan(
        &mut self,
        files: &impl Files,
        card: Card,
        original: Original,
        at: i64,
    ) -> Result<Entry, Error> {
        let progress = Progress::at_level(1);
        self.add(files, Creature { card, progress }, Some(original), at)
    }

    /// Adds a creature of another badge. One that is already here keeps the
    /// higher level.
    pub fn receive(
        &mut self,
        files: &impl Files,
        creature: Creature,
        at: i64,
    ) -> Result<Entry, Error> {
        self.add(files, creature, None, at)
    }

    fn add(
        &mut self,
        files: &impl Files,
        creature: Creature,
        original: Option<Original>,
        at: i64,
    ) -> Result<Entry, Error> {
        let id = creature.card.id();
        let progress = creature.progress;
        let mut entry = match self.head(id) {
            Some(_) => self.load(files, id).ok_or(Error::Storage)?,
            None => Entry::new(creature, self.next_number(), at),
        };
        entry.scans = entry.scans.saturating_add(1);
        let rank = |p: &Progress| (p.level(), p.xp());
        if rank(&progress) > rank(&entry.creature.progress) {
            entry.creature.progress = progress;
        }
        if let Some(original) = original {
            entry.set_original(original);
        }
        self.save(files, &entry)?;
        Ok(entry)
    }

    /// Whether the team has a place.
    pub fn team_has_room(&self) -> bool {
        self.heads.iter().filter(|h| h.in_team).count() < TEAM_SLOTS
    }

    /// Ids of the creatures with `search` in their name, in the order `sort`:
    /// the newest, the favourites or the highest level first.
    pub fn sorted(&self, sort: Sort, search: &str) -> Vec<Id> {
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
        }
        heads.into_iter().map(|h| h.id).collect()
    }

    pub fn overview(&self) -> Overview<'_> {
        let mut kinds = [0; KIND_NAMES.len()];
        for head in &self.heads {
            kinds[usize::from(head.id.kind) - 1] += 1;
        }
        let dated = || self.heads.iter().filter(|h| h.first_scan > 0);
        Overview {
            creatures: self.heads.len(),
            events: self.heads.chunk_by(|a, b| a.id.event == b.id.event).count(),
            kinds,
            signed: self
                .heads
                .iter()
                .filter(|h| h.genuine == Some(true))
                .count(),
            scans: self.heads.iter().map(|h| u32::from(h.scans)).sum(),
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
        j.scan(files, card, original, at)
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

    #[test]
    fn a_received_creature_keeps_the_higher_level() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for (level, kept) in [(5, 5), (3, 5), (30, 30)] {
            let creature = Creature {
                card: card(1, 1),
                progress: Progress::at_level(level),
            };
            let entry = j.receive(&files, creature, 0).unwrap();
            assert_eq!(entry.creature.progress.level(), kept);
            assert_eq!(entry.original, None);
            assert_eq!(Card::from_tag(&entry.user_memory()), Ok(card(1, 1)));
        }
        // A scan of the card brings the tag.
        let entry = scan(&mut j, &files, card(1, 1), 0).unwrap();
        assert_eq!(entry.original, Some(original(&card(1, 1))));
        assert_eq!(entry.creature.progress.level(), 30);
    }

    #[test]
    fn records_round_trip() {
        let (mut j, files) = (Journal::new(), Memory::default());
        let mut partly = original(&card(8, 1));
        partly.pages[227] = None;
        j.scan(&files, card(8, 1), partly.clone(), 5).unwrap();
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
        assert_eq!(entry.original, Some(partly));
    }

    #[test]
    fn damaged_records_never_panic() {
        let creature = |level| Creature {
            card: card(1, 1),
            progress: Progress::at_level(level),
        };
        let mut tagged = Entry::new(creature(20), 1, 1);
        tagged.set_original(original(&card(1, 1)));
        for entry in [Entry::new(creature(20), 1, 1), tagged] {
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
                        e.user_memory();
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
        assert_eq!(files.quota(), 124);
        let new = card(9999, 1);
        assert!(!j.has_room(new.id()) && j.has_room(card(3, 1).id()));
        assert_eq!(scan(&mut j, &files, new.clone(), 0), Err(Error::Full));
        assert_eq!(scan(&mut j, &files, card(3, 1), 0).unwrap().scans, 2);
        j.remove(&files, card(200, 1).id()).unwrap();
        assert!(scan(&mut j, &files, new, 0).is_ok());
        let (restored, lost) = restart(&files);
        assert_eq!((restored.heads(), lost), (j.heads(), 0));
        assert!(j.heads().is_sorted_by_key(|h| h.id));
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
    fn sorting() {
        let (mut j, files) = (Journal::new(), Memory::default());
        for (i, kind, at) in [(1, 5, 30), (2, 1, 10), (3, 3, 20)] {
            scan(&mut j, &files, card(i, kind), at).unwrap();
        }
        change(&mut j, &files, card(3, 3).id(), |e| {
            e.finish_battle(true, 50);
        });
        change(&mut j, &files, card(2, 1).id(), |e| e.favourite = true);
        let order = |sort| -> Vec<u16> {
            let ids = j.sorted(sort, "pointer");
            ids.iter().map(|id| id.creature).collect()
        };
        let expected = [
            vec![3, 2, 1],
            vec![1, 2, 3],
            vec![2, 3, 1],
            vec![1, 2, 3],
            vec![2, 3, 1],
            vec![3, 1, 2],
        ];
        assert_eq!(Sort::ALL.map(order), expected);
        assert!(j.sorted(Sort::Name, "pointer 8").is_empty());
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
        let newest = j.sorted(Sort::Newest, "");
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
        assert_eq!(o.kinds, [1, 0, 0, 0, 2, 0, 0, 1]);
        let found = [o.first, o.latest].map(|h| h.unwrap().id.creature);
        assert_eq!(found, [3, 1]);
    }
}
