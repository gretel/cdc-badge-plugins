//! \file
//! \brief Trade between two badges: both get a copy of a creature they lack.
//!        Messages and state machine. Pure, host-testable.
//!
//! The badges take turns (`channel`). At the start each one tells which creatures
//! it has, and the names of those the other one lacks. Then each user picks a
//! creature of the other side. The badge whose turn it is opens the swap:
//!
//! | Message | Content                       | Receiver                            |
//! |---------|-------------------------------|-------------------------------------|
//! | pick    | the creature wanted           | waits for the pick of its user      |
//! | reply   | own pick, the creature asked for | shows the swap, asks its user    |
//! | confirm | the creature asked for        | shows the swap, asks its user       |
//! | agree   |                               | stores its copy                     |
//!
//! The badge that agrees stores its copy just before. In place of confirm and agree
//! there can be decline, after which both users pick again. All cards are copies, so
//! nobody loses one. When the agree gets lost for good, one side has its copy and
//! the other one does not.
//!
//! Both sides keep both collections and compare a digest of them in each swap.

use crate::card::{pack, unpack, BadgeId, Card, Id, NAME_LEN};
use crate::channel::{
    open, sha256, tag, Channel, Conversation, Error, Hash, Incoming, Reason, Received, Session,
    Tag, ANSWER, HELLO,
};
use crate::rules::take;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::msg::PAYLOAD_MAX;

/// First field of a HELLO for a trade. Badge id and collection follow, as in the
/// answer, which goes on with names.
const MODE: u8 = 1;
/// More names, in the order of the ids; none when the sender has no more.
const NAMES: u8 = 7;
/// Digest, id.
const PICK: u8 = 8;
/// Digest, id, card.
const REPLY: u8 = 9;
/// Card.
const CONFIRM: u8 = 10;
const AGREE: u8 = 11;
const DECLINE: u8 = 12;

/// Fields in front of the names of an answer without its ids.
const ANSWER_HEAD: usize = 12 + 3 + 4;
const NAMES_HEAD: usize = 12;

/// A creature as the other badge lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: Id,
    pub name: String,
}

/// The creatures of a badge in the order of their ids, and the places it has for
/// more.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Collection {
    ids: Vec<Id>,
    places: usize,
}

impl Collection {
    fn has(&self, id: Id) -> bool {
        self.ids.binary_search(&id).is_ok()
    }

    fn add(&mut self, id: Id) {
        if let Err(at) = self.ids.binary_search(&id) {
            self.ids.insert(at, id);
            self.places = self.places.saturating_sub(1);
        }
    }

    /// Free places, number of creatures, then their ids.
    fn to_bytes(&self) -> Vec<u8> {
        let numbers = [self.places, self.ids.len()].map(|n| (n as u16).to_be_bytes());
        let mut out = numbers.concat();
        out.extend(self.ids.iter().flat_map(|id| id.to_bytes()));
        out
    }

    /// `None` unless the ids are in their order.
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        let places = u16::from_be_bytes(take(bytes)?);
        let count = u16::from_be_bytes(take(bytes)?);
        let ids: Option<Vec<Id>> = (0..count).map(|_| Id::from_bytes(take(bytes)?)).collect();
        let ids = ids.filter(|ids| ids.is_sorted_by(|a, b| a < b))?;
        Some(Self {
            ids,
            places: places.into(),
        })
    }
}

/// What the app has to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The lists of both sides are on their way.
    Wait,
    /// Show [`Swap::offers`] and ask for one, then [`Swap::pick`].
    Pick,
    /// The other user has still to pick or to confirm.
    Picked,
    /// Read the own creature of this id, then [`Swap::give`].
    Give(Id),
    /// Show [`Swap::cards`] and ask, then [`Swap::agree`] or [`Swap::decline`].
    Ask,
    /// Store the card of the other side, then [`Swap::stored`].
    Store,
    /// Nothing is left to swap.
    Over,
    Aborted(Reason),
}

/// First message of a trade, for the badge that gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub from: BadgeId,
    theirs: Collection,
    session: Session,
}

impl Hello {
    pub fn parse(message: &[u8]) -> Result<Self, Error> {
        let (HELLO, session, mut body) = open(message)? else {
            return Err(Error::Unexpected);
        };
        let mut parsed = || {
            let [0, 0, MODE] = take(&mut body)? else {
                return None;
            };
            let from = BadgeId(take(&mut body)?);
            let theirs = Collection::take(&mut body)?;
            body.is_empty().then_some(Self {
                from,
                theirs,
                session,
            })
        };
        parsed().ok_or(Error::Unexpected)
    }
}

/// The own side of a trade.
pub struct Own {
    pub badge: BadgeId,
    /// In the order of the ids.
    pub creatures: Vec<Listed>,
    /// Creatures the journal still takes.
    pub places: usize,
}

pub struct Swap {
    channel: Channel,
    partner: BadgeId,
    /// Own and other collection.
    own: Collection,
    theirs: Collection,
    /// All own names, until the other side has those it needs.
    names: Vec<Listed>,
    /// Creatures only the other side has. The names come one after the other.
    offers: Vec<Listed>,
    names_sent: usize,
    names_got: usize,
    /// What the own user wants.
    picked: Option<Id>,
    /// What the other user wants, and the card for it.
    wanted: Option<Id>,
    given: Option<Card>,
    got: Option<Card>,
    /// The other side opened this swap, so it confirms first.
    is_second: bool,
    step: Step,
    /// Swaps that are done.
    pub done: usize,
    /// The other side declined the last swap.
    pub is_declined: bool,
}

impl Swap {
    fn new(channel: Channel, own: Own) -> Self {
        Self {
            channel,
            partner: BadgeId::UNKNOWN,
            own: Collection {
                ids: own.creatures.iter().map(|c| c.id).collect(),
                places: own.places,
            },
            theirs: Collection {
                ids: Vec::new(),
                places: 0,
            },
            names: own.creatures,
            offers: Vec::new(),
            names_sent: 0,
            names_got: 0,
            picked: None,
            wanted: None,
            given: None,
            got: None,
            is_second: false,
            step: Step::Wait,
            done: 0,
            is_declined: false,
        }
    }

    /// Starts a trade as the leader. `seed` is fresh random data.
    pub fn start(own: Own, seed: &Hash) -> Self {
        let badge = own.badge;
        let mut swap = Self::new(Channel::lead(seed), own);
        let fields = [&[MODE], &badge.0[..], &swap.own.to_bytes()].concat();
        swap.channel.send(HELLO, &[&fields]);
        swap
    }

    /// Joins a trade as the follower.
    pub fn join(hello: Hello, own: Own) -> Self {
        let badge = own.badge;
        let mut swap = Self::new(Channel::follow(hello.session), own);
        swap.meet(hello.from, hello.theirs);
        let mut fields = [&badge.0[..], &swap.own.to_bytes()].concat();
        let room = PAYLOAD_MAX - ANSWER_HEAD - swap.own.ids.len() * Id::LEN;
        fields.extend(swap.next_names(room));
        swap.channel.send(ANSWER, &[&fields]);
        swap.go_on();
        swap
    }

    /// The other side told its collection.
    fn meet(&mut self, partner: BadgeId, theirs: Collection) {
        self.partner = partner;
        self.theirs = theirs;
        let missing = |c: &Listed| !self.theirs.has(c.id);
        self.names.retain(missing);
        let ids = self.theirs.ids.iter().filter(|id| !self.own.has(**id));
        self.offers = ids
            .map(|id| Listed {
                id: *id,
                name: String::new(),
            })
            .collect();
        if self.possible() == 0 {
            self.step = Step::Over;
        }
    }

    pub fn step(&self) -> Step {
        self.step
    }

    /// Known after the first message of the other side.
    pub fn partner(&self) -> BadgeId {
        self.partner
    }

    /// Creatures only this side has, and only the other one.
    pub fn counts(&self) -> [usize; 2] {
        let only = |a: &Collection, b: &Collection| a.ids.iter().filter(|id| !b.has(**id)).count();
        [only(&self.own, &self.theirs), only(&self.theirs, &self.own)]
    }

    /// Swaps that are possible: each side gives what the other one lacks and has a
    /// place for.
    pub fn possible(&self) -> usize {
        let [own, theirs] = self.counts();
        own.min(theirs).min(self.own.places).min(self.theirs.places)
    }

    /// Whether one of the journals is full: the own one, the other one.
    pub fn is_full(&self) -> [bool; 2] {
        [&self.own, &self.theirs].map(|c| c.places == 0)
    }

    /// Creatures of the other side the own user may pick.
    pub fn offers(&self) -> &[Listed] {
        &self.offers
    }

    pub fn picked(&self) -> Option<Id> {
        self.picked
    }

    /// The own creature and the one of the other side that would be swapped.
    pub fn cards(&self) -> Option<[&Card; 2]> {
        Some([self.given.as_ref()?, self.got.as_ref()?])
    }

    /// Names from the next one on that fit in `room` bytes.
    fn next_names(&mut self, room: usize) -> Vec<u8> {
        if self.step == Step::Over {
            return Vec::new();
        }
        let next = self.names.iter().skip(self.names_sent);
        let names: Vec<[u8; NAME_LEN]> =
            next.take(room / NAME_LEN).map(|c| pack(&c.name)).collect();
        self.names_sent += names.len();
        names.concat()
    }

    fn on_names(&mut self, bytes: &[u8]) -> Option<()> {
        let (names, []) = bytes.as_chunks::<NAME_LEN>() else {
            return None;
        };
        let mut places = self.offers[self.names_got..].iter_mut();
        for name in names {
            places.next()?.name = unpack(name);
        }
        self.names_got += names.len();
        Some(())
    }

    /// Lets the users pick once both sides have all names.
    fn go_on(&mut self) {
        let is_ready = self.names_sent == self.names.len() && self.names_got == self.offers.len();
        if self.step == Step::Wait && is_ready {
            self.step = Step::Pick;
        } else if self.step == Step::Wait && self.channel.is_own_turn() {
            let names = self.next_names(PAYLOAD_MAX - NAMES_HEAD);
            self.channel.send(NAMES, &[&names]);
            self.go_on();
        }
    }

    /// The user wants this creature of [`Self::offers`].
    pub fn pick(&mut self, id: Id) -> bool {
        let can = self.step == Step::Pick && self.offers.iter().any(|c| c.id == id);
        if can {
            self.picked = Some(id);
            self.is_declined = false;
            self.step = Step::Picked;
            self.tell_pick();
        }
        can
    }

    /// Tells the other side the own pick when it is the own turn.
    fn tell_pick(&mut self) {
        let Some(picked) = self.picked.filter(|_| self.channel.is_own_turn()) else {
            return;
        };
        let (digest, id) = (self.digest(), picked.to_bytes());
        match (self.wanted, &self.given) {
            (None, _) => self.channel.send(PICK, &[&digest, &id]),
            (Some(wanted), None) => self.step = Step::Give(wanted),
            (_, Some(card)) => self.channel.send(REPLY, &[&digest, &id, card.payload()]),
        }
    }

    /// The card [`Step::Give`] asks for, `None` when it cannot be read.
    pub fn give(&mut self, card: Option<Card>) {
        let Step::Give(id) = self.step else {
            return;
        };
        match card.filter(|card| card.id() == id) {
            None => self.abort(Reason::Storage),
            Some(card) => {
                self.given = Some(card);
                if self.got.is_some() {
                    self.step = Step::Ask;
                } else {
                    self.step = Step::Picked;
                    self.tell_pick();
                }
            }
        }
    }

    /// The user wants this swap. `is_owned` tells what the journal has now.
    pub fn agree(&mut self, is_owned: impl Fn(Id) -> bool) {
        if self.step != Step::Ask {
            return;
        }
        if self.picked.is_none_or(is_owned) {
            return self.abort(Reason::Known);
        }
        if self.is_second {
            self.step = Step::Store;
        } else if let Some(card) = &self.given {
            self.channel.send(CONFIRM, &[card.payload()]);
            self.step = Step::Picked;
        }
    }

    /// The user does not want this swap; both pick again.
    pub fn decline(&mut self) {
        if self.step == Step::Ask {
            self.channel.send(DECLINE, &[]);
            self.clear();
        }
    }

    /// The copy [`Step::Store`] asks for is stored, or could not be.
    pub fn stored(&mut self, result: Result<(), Reason>) {
        if self.step != Step::Store {
            return;
        }
        if let Err(reason) = result {
            return self.abort(reason);
        }
        if self.is_second {
            self.channel.send(AGREE, &[]);
        }
        if let (Some(got), Some(given)) = (self.picked, self.wanted) {
            self.own.add(got);
            self.theirs.add(given);
            self.offers.retain(|c| c.id != got);
            self.done += 1;
        }
        self.clear();
        if self.possible() == 0 {
            self.step = Step::Over;
        }
    }

    fn clear(&mut self) {
        (self.picked, self.wanted) = (None, None);
        (self.given, self.got) = (None, None);
        self.is_second = false;
        self.step = Step::Pick;
    }

    /// Over the collections of leader and follower.
    fn digest(&self) -> Tag {
        let sides = if self.channel.is_leader() {
            [&self.own, &self.theirs]
        } else {
            [&self.theirs, &self.own]
        };
        let [leader, follower] = sides.map(Collection::to_bytes);
        tag(&sha256(&[&leader, &follower]))
    }
}

/// Messages of a running trade.
impl Swap {
    /// Takes the fields of a message that is due. `Ok(false)` for a kind that is not
    /// due, `Err` for one that breaks the rules.
    fn on_message(&mut self, kind: u8, mut body: &[u8]) -> Result<bool, Reason> {
        let is_open = matches!(self.step, Step::Pick | Step::Picked) && self.wanted.is_none();
        match (kind, self.step) {
            (ANSWER, Step::Wait) if self.channel.number() == 1 => {
                let mut parsed = || Some((BadgeId(take(&mut body)?), Collection::take(&mut body)?));
                let (partner, theirs) = parsed().ok_or(Reason::Cheat)?;
                self.meet(partner, theirs);
                if self.step != Step::Over {
                    self.on_names(body).ok_or(Reason::Cheat)?;
                }
            }
            (NAMES, Step::Wait) => self.on_names(body).ok_or(Reason::Cheat)?,
            (PICK, _) if is_open => {
                self.is_second = true;
                self.on_wanted(&mut body)?;
            }
            (REPLY, Step::Picked) if is_open => {
                self.on_wanted(&mut body)?;
                self.on_card(body)?;
                self.step = Step::Give(self.wanted.ok_or(Reason::Cheat)?);
            }
            (CONFIRM, Step::Picked) if self.is_second => {
                self.on_card(body)?;
                self.step = Step::Ask;
            }
            (AGREE, Step::Picked) if !self.is_second && self.got.is_some() => {
                self.step = Step::Store;
            }
            (DECLINE, Step::Picked) if self.wanted.is_some() => {
                self.clear();
                self.is_declined = true;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Digest and id of the creature the other user picked.
    fn on_wanted(&mut self, body: &mut &[u8]) -> Result<(), Reason> {
        let digest: Tag = take(body).ok_or(Reason::Cheat)?;
        if digest != self.digest() {
            return Err(Reason::Desync);
        }
        let id = take(body).and_then(Id::from_bytes);
        let wanted = id.filter(|id| self.own.has(*id) && !self.theirs.has(*id));
        self.wanted = Some(wanted.ok_or(Reason::Cheat)?);
        Ok(())
    }

    fn on_card(&mut self, payload: &[u8]) -> Result<(), Reason> {
        let card = Card::from_payload(payload);
        let got = card.filter(|card| Some(card.id()) == self.picked);
        self.got = Some(got.ok_or(Reason::Cheat)?);
        Ok(())
    }
}

impl Conversation for Swap {
    fn channel(&self) -> &Channel {
        &self.channel
    }

    fn is_finished(&self) -> bool {
        matches!(self.step, Step::Over | Step::Aborted(_))
    }

    fn receive(&mut self, bytes: &[u8]) -> Result<Received, Error> {
        let is_aborted = matches!(self.step, Step::Aborted(_));
        let (kind, body) = match self.channel.receive(bytes, is_aborted)? {
            Incoming::Repeated => return Ok(Received::Repeated),
            Incoming::Abort(reason) => {
                if !self.is_finished() {
                    self.step = Step::Aborted(reason);
                    self.channel.close();
                }
                return Ok(Received::Progress);
            }
            Incoming::Next(kind, body) => (kind, body),
        };
        match self.on_message(kind, body) {
            Ok(false) => return Err(Error::Unexpected),
            Ok(true) => {
                self.channel.advance();
                self.go_on();
                if self.step == Step::Picked {
                    self.tell_pick();
                }
            }
            Err(reason) => {
                self.channel.advance();
                self.abort(reason);
            }
        }
        Ok(Received::Progress)
    }

    fn abort(&mut self, reason: Reason) {
        if !self.is_finished() {
            self.step = Step::Aborted(reason);
            self.channel.send_abort(reason);
        }
    }

    fn tick(&mut self, now_ms: u64) -> bool {
        let is_waiting = !self.is_finished() && !self.channel.is_own_turn();
        let expired = self.channel.is_expired(now_ms, is_waiting);
        if expired {
            self.abort(Reason::Timeout);
        }
        expired
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample::card;
    use crate::channel::testing::deliver;
    use crate::channel::{ABORT, TIMEOUT_MS};
    use crate::original::sample::original;
    use crate::pack::memory::Memory;
    use crate::rules::Creature;
    use crate::store::{self, Journal, MAX_ENTRIES};
    use std::ops::Range;

    const BADGES: [BadgeId; 2] = [BadgeId([1, 0, 0]), BadgeId([2, 0, 0])];

    /// A badge with its journal.
    struct Side {
        journal: Journal,
        files: Memory,
    }

    impl Side {
        fn new(ids: Range<u16>) -> Self {
            let mut side = Self {
                journal: Journal::new(),
                files: Memory::default(),
            };
            ids.for_each(|id| side.scan(id));
            side
        }

        fn scan(&mut self, id: u16) {
            let (card, tag) = (card(id, 1), original(&card(id, 1)));
            let scanned = self.journal.scan(&self.files, card, tag, 1, 1);
            scanned.unwrap();
        }

        fn own(&self, badge: BadgeId) -> Own {
            Own {
                badge,
                creatures: self.journal.listed(),
                places: MAX_ENTRIES - self.journal.heads().len(),
            }
        }

        fn has(&self, id: Id) -> bool {
            self.journal.head(id).is_some()
        }

        /// What the app does for the step; `true` when there was something.
        fn act(&mut self, swap: &mut Swap) -> bool {
            match swap.step() {
                Step::Give(id) => {
                    let entry = self.journal.load(&self.files, id);
                    swap.give(entry.map(|e| e.creature.card));
                }
                Step::Store => {
                    let copy = Creature::fresh(swap.cards().unwrap()[1].clone(), 5);
                    let from = swap.partner();
                    let stored = self.journal.add_traded(&self.files, copy, from, 9);
                    swap.stored(stored.map(|_| ()).map_err(|e| match e {
                        store::Error::Known => Reason::Known,
                        _ => Reason::Storage,
                    }));
                }
                _ => return false,
            }
            true
        }
    }

    struct Pair {
        sides: [Side; 2],
        swaps: [Swap; 2],
        /// Messages delivered so far.
        messages: usize,
    }

    impl Pair {
        fn new(ids: [Range<u16>; 2]) -> Self {
            let sides = ids.map(Side::new);
            let leader = Swap::start(sides[0].own(BADGES[0]), &[7; 32]);
            let hello = Hello::parse(leader.channel.outgoing().unwrap()).unwrap();
            assert_eq!(hello.from, BADGES[0]);
            let follower = Swap::join(hello, sides[1].own(BADGES[1]));
            let mut pair = Self {
                sides,
                swaps: [leader, follower],
                messages: 1,
            };
            pair.run();
            pair
        }

        /// Delivers and acts until both wait for their users.
        fn run(&mut self) {
            loop {
                let mut acted = false;
                for i in 0..2 {
                    while self.sides[i].act(&mut self.swaps[i]) {
                        acted = true;
                    }
                }
                let number = |s: &Swap| {
                    Some(u16::from_be_bytes(
                        *s.channel.outgoing()?.get(10..)?.first_chunk()?,
                    ))
                };
                let is_due = |i: &usize| {
                    number(&self.swaps[*i]) == Some(self.swaps[1 - *i].channel.number())
                };
                let due = (0..2).find(is_due);
                if let Some(from) = due {
                    deliver(&mut self.swaps, from);
                    self.messages += 1;
                } else if !acted {
                    return;
                }
            }
        }

        fn steps(&self) -> [Step; 2] {
            [self.swaps[0].step(), self.swaps[1].step()]
        }

        fn pick(&mut self, side: usize, place: usize) -> Id {
            let id = self.swaps[side].offers()[place].id;
            assert!(self.swaps[side].pick(id));
            self.run();
            id
        }

        /// Both users pick before a message is delivered.
        fn pick_both(&mut self, place: usize) {
            for swap in &mut self.swaps {
                let id = swap.offers()[place].id;
                assert!(swap.pick(id) && !swap.pick(id));
            }
        }

        /// The side that is asked first.
        fn asked(&self) -> usize {
            self.steps().iter().position(|s| *s == Step::Ask).unwrap()
        }

        fn agree(&mut self, side: usize) {
            let owned = &self.sides[side];
            self.swaps[side].agree(|id| owned.has(id));
            self.run();
        }

        fn swap(&mut self) {
            let picked = [self.pick(0, 0), self.pick(1, 0)];
            let first = self.asked();
            for side in [first, 1 - first] {
                let [given, got] = self.swaps[side].cards().unwrap();
                assert_eq!([got.id(), given.id()], [picked[side], picked[1 - side]]);
                self.agree(side);
            }
        }

        fn sizes(&self) -> [usize; 2] {
            [0, 1].map(|i| self.sides[i].journal.heads().len())
        }
    }

    #[test]
    fn fifty_against_ten_are_ten_swaps() {
        let mut pair = Pair::new([0..50, 100..110]);
        assert_eq!((pair.messages, pair.swaps[0].counts()), (3, [50, 10]));
        for done in 0..10 {
            assert_eq!(pair.steps(), [Step::Pick; 2]);
            assert_eq!(pair.swaps[0].offers().len(), 10 - done);
            assert_eq!(pair.swaps[1].offers().len(), 50 - done);
            for swap in &pair.swaps {
                assert_eq!((swap.possible(), swap.done), (10 - done, done));
                assert!(swap.offers().iter().all(|c| c.name == "Null-Pointer 7"));
            }
            let before = pair.messages;
            pair.swap();
            assert_eq!(pair.messages - before, 4);
        }
        assert_eq!((pair.steps(), pair.sizes()), ([Step::Over; 2], [60, 20]));
        for side in &pair.sides {
            let traded = side.journal.heads().iter().filter(|h| h.traded);
            assert_eq!(traded.count(), 10);
        }
        let entry = &pair.sides[0];
        let copy = entry.journal.load(&entry.files, card(100, 1).id()).unwrap();
        assert_eq!(
            (copy.giver(), copy.creature.card),
            (Some(BADGES[1]), card(100, 1))
        );
    }

    #[test]
    fn only_missing_creatures_are_swapped() {
        for (ids, possible) in [
            ([0..5, 0..5], 0),
            ([0..5, 3..5], 0),
            ([0..5, 3..6], 1),
            ([0..3, 5..9], 3),
            ([0..0, 0..9], 0),
            ([0..0, 0..0], 0),
        ] {
            let pair = Pair::new(ids);
            assert!(pair.swaps.iter().all(|s| s.possible() == possible));
            let step = if possible == 0 {
                Step::Over
            } else {
                Step::Pick
            };
            assert_eq!(pair.steps(), [step; 2]);
        }
    }

    #[test]
    fn large_and_full_journals() {
        let places = MAX_ENTRIES as u16;
        let pair = Pair::new([0..places, 1000..1001]);
        assert_eq!(pair.steps(), [Step::Over; 2]);
        assert_eq!(pair.swaps[0].is_full(), [true, false]);
        assert_eq!(pair.swaps[1].is_full(), [false, true]);
        // The names of the second side take more than one message.
        let mut pair = Pair::new([0..5, 1000..1000 + places - 1]);
        assert!(pair.messages > 3);
        assert_eq!(pair.swaps[0].possible(), 1);
        assert!(pair.swaps[0].offers().iter().all(|c| !c.name.is_empty()));
        pair.swap();
        assert_eq!(pair.steps(), [Step::Over; 2]);
        assert_eq!(pair.sizes(), [6, MAX_ENTRIES]);
    }

    #[test]
    fn both_pick_at_the_same_time() {
        let mut pair = Pair::new([0..5, 10..15]);
        pair.pick_both(2);
        pair.run();
        let first = pair.asked();
        assert_eq!(pair.swaps[1 - first].step(), Step::Picked);
        pair.agree(first);
        assert_eq!(pair.steps()[1 - first], Step::Ask);
        assert_eq!(pair.sizes(), [5, 5]);
        pair.agree(1 - first);
        assert_eq!((pair.steps(), pair.sizes()), ([Step::Pick; 2], [6, 6]));
    }

    #[test]
    fn a_declined_swap_changes_nothing() {
        for declines in [0, 1] {
            let mut pair = Pair::new([0..5, 10..15]);
            pair.pick(0, 0);
            pair.pick(1, 0);
            let first = pair.asked();
            let who = if declines == 0 { first } else { 1 - first };
            if declines == 1 {
                pair.agree(first);
            }
            pair.swaps[who].decline();
            pair.run();
            assert_eq!((pair.steps(), pair.sizes()), ([Step::Pick; 2], [5, 5]));
            assert!(!pair.swaps[who].is_declined && pair.swaps[1 - who].is_declined);
            pair.swap();
            assert_eq!(pair.sizes(), [6, 6]);
        }
    }

    #[test]
    fn an_end_at_any_message_loses_nothing() {
        // Number of the message that is lost, and the copies there are then.
        for (lost, copies) in [(0, 0), (1, 0), (2, 0), (3, 1)] {
            let mut pair = Pair::new([0..5, 10..15]);
            let mut sent = 0;
            let mut from = usize::from(pair.swaps[1].channel.is_own_turn());
            pair.pick_both(0);
            loop {
                for i in 0..2 {
                    while pair.sides[i].act(&mut pair.swaps[i]) {}
                    if pair.swaps[i].step() == Step::Ask {
                        pair.swaps[i].agree(|_| false);
                        while pair.sides[i].act(&mut pair.swaps[i]) {}
                    }
                }
                if sent == lost {
                    break;
                }
                deliver(&mut pair.swaps, from);
                from = 1 - from;
                sent += 1;
            }
            assert_eq!(pair.sizes().iter().sum::<usize>(), 10 + copies);
            // The side that waits gives up and tells the other one.
            for swap in &mut pair.swaps {
                swap.tick(0);
                swap.tick(TIMEOUT_MS);
            }
            assert!(pair
                .swaps
                .iter()
                .any(|s| s.step() == Step::Aborted(Reason::Timeout)));
        }
    }

    #[test]
    fn leaving_ends_the_trade_of_the_other_side() {
        let mut pair = Pair::new([0..5, 10..15]);
        pair.pick(0, 0);
        pair.swaps[0].abort(Reason::Cancelled);
        deliver(&mut pair.swaps, 0);
        assert_eq!(pair.steps(), [Step::Aborted(Reason::Cancelled); 2]);
        assert!(!pair.swaps[1].pick(card(0, 1).id()));
    }

    #[test]
    fn a_scan_during_the_trade_stops_the_swap() {
        let mut pair = Pair::new([0..5, 10..15]);
        let wanted = pair.pick(0, 0);
        pair.pick(1, 0);
        pair.sides[0].scan(wanted.creature);
        let first = pair.asked();
        for side in [first, 1 - first] {
            pair.agree(side);
        }
        assert!(pair.steps().contains(&Step::Aborted(Reason::Known)));
        // Only the scan changed something.
        assert_eq!(pair.sizes(), [6, 5]);
    }

    #[test]
    fn a_partner_that_lies_is_refused() {
        // It asks for a creature that it has, that nobody has, or gives another one.
        let picks: [fn(&mut Pair); 2] = [
            |pair| pair.swaps[1].offers[0].id = card(10, 1).id(),
            |pair| pair.swaps[1].offers[0].id = card(99, 1).id(),
        ];
        for lie in picks {
            let mut pair = Pair::new([0..5, 10..15]);
            lie(&mut pair);
            let id = pair.swaps[1].offers()[0].id;
            pair.pick(0, 0);
            pair.swaps[1].pick(id);
            pair.run_until_abort();
            assert_eq!(pair.swaps[0].step(), Step::Aborted(Reason::Cheat));
            assert_eq!(pair.sizes(), [5, 5]);
        }
        let mut pair = Pair::new([0..5, 10..15]);
        pair.pick(0, 0);
        pair.pick(1, 0);
        let first = pair.asked();
        pair.swaps[first].given = Some(card(4, 1));
        let owned = |_| false;
        pair.swaps[first].agree(owned);
        deliver(&mut pair.swaps, first);
        assert_eq!(pair.swaps[1 - first].step(), Step::Aborted(Reason::Cheat));
        // A collection that is not the one of the start.
        let mut pair = Pair::new([0..5, 10..15]);
        pair.swaps[1].own.add(card(77, 1).id());
        pair.pick(0, 0);
        let id = pair.swaps[1].offers()[0].id;
        pair.swaps[1].pick(id);
        pair.run_until_abort();
        let desync = Step::Aborted(Reason::Desync);
        assert!(pair.steps().contains(&desync));
    }

    impl Pair {
        /// Delivers until one side ends the trade.
        fn run_until_abort(&mut self) {
            for _ in 0..4 {
                for i in 0..2 {
                    while self.sides[i].act(&mut self.swaps[i]) {}
                    let Some(message) = self.swaps[i].channel.outgoing().map(<[u8]>::to_vec) else {
                        continue;
                    };
                    if message[1] != ABORT {
                        let _ = self.swaps[1 - i].receive(&message);
                    }
                }
            }
        }
    }

    #[test]
    fn wrong_lists_are_refused() {
        let hello = |ids: &[u8]| {
            let own = Side::new(0..2).own(BADGES[0]);
            let mut hello = Swap::start(own, &[1; 32])
                .channel
                .outgoing()
                .unwrap()
                .to_vec();
            hello.truncate(18);
            hello.extend((ids.len() as u16).to_be_bytes());
            for id in ids {
                hello.extend(card((*id).into(), 1).id().to_bytes());
            }
            Hello::parse(&hello).is_ok()
        };
        assert!(hello(&[]) && hello(&[1, 2]));
        assert!(!hello(&[2, 1]) && !hello(&[1, 1]));
    }

    /// Every message, cut or with a changed byte, at every point of a swap.
    #[test]
    fn hostile_messages_never_panic() {
        let play = |messages: usize| {
            let mut pair = Pair::new([0..3, 10..13]);
            let mut from = usize::from(pair.swaps[1].channel.is_own_turn());
            pair.pick_both(0);
            for i in 0..=messages {
                for side in 0..2 {
                    while pair.sides[side].act(&mut pair.swaps[side]) {}
                    pair.swaps[side].agree(|_| false);
                    while pair.sides[side].act(&mut pair.swaps[side]) {}
                }
                if i < messages {
                    deliver(&mut pair.swaps, from);
                    from = 1 - from;
                }
            }
            (pair, from)
        };
        for messages in 0..4 {
            let (pair, from) = play(messages);
            let good = pair.swaps[from].channel.outgoing().unwrap().to_vec();
            for at in (0..good.len().min(60)).chain([500, good.len() - 1]) {
                let (mut pair, _) = play(messages);
                let to = &mut pair.swaps[1 - from];
                let _ = to.receive(&good[..at.min(good.len())]);
                for value in [0, 1, 0x7F, 0xFF] {
                    let mut bad = good.clone();
                    if let Some(byte) = bad.get_mut(at) {
                        *byte = value;
                    }
                    let _ = to.receive(&bad);
                    to.cards();
                    to.possible();
                }
            }
        }
        let good = Swap::start(Side::new(0..3).own(BADGES[0]), &[1; 32]);
        let good = good.channel.outgoing().unwrap();
        for at in 0..good.len() {
            assert!(Hello::parse(&good[..at]).is_err());
        }
    }
}
