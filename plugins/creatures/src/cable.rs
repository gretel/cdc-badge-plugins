//! \file
//! \brief Battle and trade with an original badge over the cable: finding each
//!        other, the countdown and the session. Pure, host-testable.
//!
//! Ported from https://codeberg.org/Mysteryhack/creature-fw, commit 6d56a14
//! (`src/com/lobby.cpp`, `src/com/battle.cpp`, `src/com/trade.cpp`).
//! SPDX-License-Identifier: GPL-3.0-or-later
//! Copyright (C) 2026 MysteryHack
//!
//! What differs from the original:
//!
//! - A strike that no dice give ends the battle; the original believes any damage.
//! - The own move waits for the status frame about the last move of the other side.
//!   That frame describes the state before the own move and would not fit after it.
//! - In a trade this badge keeps its own creature. The original replaces its one by
//!   the copy it gets.
//! - The copy is stored before the own commit goes out. The original announces the
//!   creature it got; that counts as its commit when the frame itself was lost.

use crate::card::{BadgeId, Id};
use crate::link::{Availability, Event, Frame, Link, Player};
use crate::rules::{take, Battle, Creature, Dice, Fighter, Hand, Move, Strike};
use crate::show::Facts;
use alloc::vec::Vec;

const COUNTDOWN_MS: u64 = 1000;
const COUNTDOWN: u8 = 3;
/// Longest wait for the status frame of the other side.
const STATUS_MS: u64 = 2000;
/// Time a commit can still arrive after the user took the consent back.
const WITHDRAW_MS: u64 = 1500;
/// Longest time for the last frames before the line is left.
const LEAVE_MS: u64 = 3000;

/// Turn, move, damage (u16), flags.
const MOVE: u8 = 2;
/// Turn, then health and shield (u16 each), charges, uses and cooldowns of block and
/// charge: of the sender, of the receiver.
const STATUS: u8 = 3;
/// Hand.
const THROW: u8 = 6;
/// Message, fingerprints of the creatures of the sender and of the receiver.
const TRADE: u8 = 7;

const FLAG_CRIT: u8 = 1;
const READY: u8 = 0;
const COMMIT: u8 = 1;

/// Why a session ended before its time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The other badge left or is silent.
    Gone,
    /// A frame did not get through.
    Lost,
    /// The badges disagree about the state.
    Desync,
    /// The other badge did something the rules do not allow.
    Cheat,
    /// The other badge changed its creature.
    Changed,
    /// The creature of the other badge is already in the own journal.
    Known,
    /// The copy could not be stored.
    Storage,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Battle = 1,
    Trade = 2,
}

/// What the page shows. It is drawn again when this changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Badges on the line, and those that could start.
    Waiting {
        badges: usize,
        ready: usize,
    },
    Countdown(u8),
    /// Ask for rock, paper or scissors, then [`Cable::choose_hand`].
    Hand {
        throws: u8,
    },
    /// Ask for a move, then [`Cable::choose_move`].
    Move {
        turn: u8,
    },
    /// The other side has to choose.
    Wait {
        turn: u8,
    },
    /// Ask whether to trade, then [`Cable::agree`].
    Ask,
    /// The other side has to agree.
    Agreed,
    /// Store the copy, then [`Cable::stored`].
    Store,
    /// The battle is over.
    Over {
        won: bool,
    },
    /// The trade is done.
    Traded,
    Failed(Fault),
}

/// A creature on both sides, the own one first.
struct Sides {
    /// Addresses of both badges at the start.
    own: u8,
    other: u8,
    mine: Creature,
    theirs: Creature,
}

impl Sides {
    fn send(&self, link: &mut Link, kind: u8, payload: &[u8]) {
        link.send(self.own, self.other, kind, payload);
    }

    fn is_from_other(&self, frame: &Frame) -> bool {
        frame.sender() == self.other
    }
}

enum Stage {
    Waiting,
    Starting {
        other: u8,
        left: u8,
        since: u64,
    },
    Fight(Fight),
    Trade(Trade),
    /// The battle stays for its page.
    Over(View, Option<Fight>),
}

struct Fight {
    sides: Sides,
    hands: [Option<Hand>; 2],
    /// Both hands of the last throw, and how many there were.
    thrown: Option<[u8; 2]>,
    throws: u8,
    /// Side 0 is the own one. `None` until rock paper scissors is decided.
    battle: Option<Battle>,
    /// Since when the status about the last move of the other side is missing.
    status_since: Option<u64>,
}

struct Trade {
    sides: Sides,
    /// Of the other side.
    is_ready: bool,
    /// The own user agreed, and took that back at a time.
    is_agreed: bool,
    withdrawn_ms: Option<u64>,
    is_storing: bool,
}

pub struct Cable {
    link: Link,
    mode: Mode,
    mine: Creature,
    /// The creatures of the journal, which are not taken again.
    owned: Vec<Id>,
    /// The creature of the last session, and the badge that has it.
    met: Option<(Creature, BadgeId)>,
    stage: Stage,
    leave_ms: Option<u64>,
}

impl Cable {
    /// Goes on the line with the creature `mine`. `seed` is any number.
    pub fn new(mode: Mode, mine: Creature, badge: BadgeId, owned: Vec<Id>, seed: u32) -> Self {
        let mut link = Link::new(mode as u8, mine.clone(), badge, seed);
        link.set_availability(Availability::Available);
        Self {
            link,
            mode,
            mine,
            owned,
            met: None,
            stage: Stage::Waiting,
            leave_ms: None,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn mine(&self) -> &Creature {
        &self.mine
    }

    /// The creature of the other side from the countdown on.
    pub fn theirs(&self) -> Option<&Creature> {
        match &self.stage {
            Stage::Starting { other, .. } => {
                let (creature, _) = self.link.player(*other)?.creature()?;
                Some(creature)
            }
            Stage::Waiting => None,
            _ => self.met.as_ref().map(|(creature, _)| creature),
        }
    }

    /// The badge that has the creature of the other side.
    pub fn giver(&self) -> BadgeId {
        self.met
            .as_ref()
            .map_or(BadgeId::UNKNOWN, |(_, badge)| *badge)
    }

    fn fight(&self) -> Option<&Fight> {
        match &self.stage {
            Stage::Fight(fight) | Stage::Over(_, Some(fight)) => Some(fight),
            _ => None,
        }
    }

    /// `None` until rock paper scissors is decided. The own side is 0.
    pub fn battle(&self) -> Option<&Battle> {
        self.fight()?.battle.as_ref()
    }

    /// `None` before both sides are there for a battle.
    pub fn facts(&self) -> Option<Facts<'_>> {
        let fight = self.fight()?;
        Some(Facts {
            mine: &fight.sides.mine,
            theirs: Some(&fight.sides.theirs),
            throws: fight.throws,
            hands: fight.thrown,
            battle: fight.battle.as_ref(),
            side: 0,
        })
    }

    pub fn view(&self) -> View {
        match &self.stage {
            Stage::Waiting => View::Waiting {
                badges: self.link.players().len(),
                ready: self.open_players().count(),
            },
            Stage::Starting { left, .. } => View::Countdown(*left),
            Stage::Fight(fight) => fight.view(),
            Stage::Trade(trade) => trade.view(),
            Stage::Over(view, _) => *view,
        }
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.stage, Stage::Over(..))
    }

    fn open_players(&self) -> impl Iterator<Item = &Player> {
        let service = self.mode as u8;
        self.link
            .players()
            .iter()
            .filter(move |p| p.is_open(service))
    }

    /// Takes the bytes that came since the last call and returns those to send now.
    /// After the write [`Self::on_sent`] has to follow.
    pub fn poll(&mut self, now: u64, received: &[u8]) -> Option<Vec<u8>> {
        let Self {
            link,
            mode,
            mine,
            owned,
            met,
            stage,
            ..
        } = self;
        link.receive(now, received, |link, event| {
            if let (Stage::Starting { other, .. }, Event::Received(frame)) = (&*stage, &event) {
                // The other side is through with its countdown.
                let sender = frame.sender();
                let is_engaged = |p: &Player| p.is(Availability::Engaged);
                if sender == *other && link.player(sender).is_some_and(is_engaged) {
                    *stage = start(link, *mode, mine, owned, met, sender);
                }
            }
            let result = match stage {
                Stage::Fight(fight) => fight.on_event(link, now, event),
                Stage::Trade(trade) => trade.on_event(event),
                _ => Ok(()),
            };
            settle(link, stage, result);
        });
        self.go_on(now);
        self.link.poll(now)
    }

    pub fn on_sent(&mut self, now: u64) {
        self.link.on_sent(now);
    }

    /// Does what is due without a frame.
    fn go_on(&mut self, now: u64) {
        let mut open = self.open_players().map(|p| p.id);
        let only = open.next().filter(|_| open.next().is_none());
        drop(open);
        let service = self.mode as u8;
        let link = &mut self.link;
        let result = match &mut self.stage {
            Stage::Waiting => {
                if let Some(other) = only {
                    self.stage = Stage::Starting {
                        other,
                        left: COUNTDOWN,
                        since: now,
                    };
                    link.set_availability(Availability::Engaged);
                }
                Ok(())
            }
            Stage::Starting { other, left, since } => {
                let other = *other;
                let player = link.player(other).filter(|p| p.is_open(service));
                let is_engaged = player.is_some_and(|p| p.is(Availability::Engaged));
                if player.is_none() {
                    self.wait();
                } else if now.saturating_sub(*since) >= COUNTDOWN_MS {
                    (*left, *since) = (*left - 1, now);
                    if *left == 0 && is_engaged {
                        self.stage = start(
                            link,
                            self.mode,
                            &self.mine,
                            &self.owned,
                            &mut self.met,
                            other,
                        );
                    } else if *left == 0 {
                        self.wait();
                    }
                }
                Ok(())
            }
            Stage::Fight(fight) => fight.go_on(link, now),
            Stage::Trade(trade) => trade.go_on(link, now),
            Stage::Over(..) => Ok(()),
        };
        settle(&mut self.link, &mut self.stage, result);
    }

    fn wait(&mut self) {
        self.stage = Stage::Waiting;
        self.link.set_availability(Availability::Available);
    }

    pub fn choose_hand(&mut self, hand: Hand) -> bool {
        let Stage::Fight(fight) = &mut self.stage else {
            return false;
        };
        let can = matches!(fight.view(), View::Hand { .. });
        if can {
            fight.hands[0] = Some(hand);
            fight.sides.send(&mut self.link, THROW, &[hand as u8 + 1]);
            fight.resolve_throw();
        }
        can
    }

    /// `false` for a move that is not available.
    pub fn choose_move(&mut self, choice: Move) -> bool {
        let link = &mut self.link;
        let Stage::Fight(fight) = &mut self.stage else {
            return false;
        };
        let is_asked = matches!(fight.view(), View::Move { .. });
        let Some(battle) = fight.battle.as_mut().filter(|_| is_asked) else {
            return false;
        };
        let mut strike = Strike {
            damage: 0,
            crit: false,
        };
        if choice == Move::Strike {
            strike = battle.sides[0].strike(Dice::roll(link.random()));
        }
        if !battle.play(choice, strike) {
            return false;
        }
        let [a, b] = strike.damage.to_le_bytes();
        let flags = if strike.crit { FLAG_CRIT } else { 0 };
        let payload = [battle.turn, choice as u8 + 1, a, b, flags];
        fight.sides.send(link, MOVE, &payload);
        let result = fight.send_status(link);
        settle(link, &mut self.stage, result);
        true
    }

    /// The user wants the trade.
    pub fn agree(&mut self) {
        let Stage::Trade(trade) = &mut self.stage else {
            return;
        };
        if trade.view() == View::Ask {
            trade.is_agreed = true;
            trade.send(&mut self.link, READY);
            trade.commit_if_ready();
        }
    }

    /// The copy [`View::Store`] asks for is stored, or could not be.
    pub fn stored(&mut self, is_stored: bool) {
        let link = &mut self.link;
        let Stage::Trade(trade) = &mut self.stage else {
            return;
        };
        if !trade.is_storing {
            return;
        }
        if is_stored && trade.is_coordinator() {
            trade.send(link, COMMIT);
        }
        if is_stored {
            link.set_creature(trade.sides.theirs.clone());
        }
        let view = if is_stored {
            View::Traded
        } else {
            View::Failed(Fault::Storage)
        };
        self.stage = Stage::Over(view, None);
        link.set_availability(Availability::Unavailable);
    }

    /// The user leaves. A trade the other side may already have closed waits a
    /// moment for its commit, see [`Self::is_gone`].
    pub fn leave(&mut self, now: u64) {
        self.leave_ms.get_or_insert(now);
        match &mut self.stage {
            Stage::Over(..) => {}
            Stage::Trade(trade) if trade.is_agreed => {
                trade.withdrawn_ms.get_or_insert(now);
            }
            stage => {
                *stage = Stage::Over(View::Failed(Fault::Cancelled), None);
                self.link.set_availability(Availability::Unavailable);
            }
        }
    }

    /// Whether the line can be left: everything was said, or that takes too long.
    pub fn is_gone(&self, now: u64) -> bool {
        let is_late = |since| now.saturating_sub(since) >= LEAVE_MS;
        self.is_finished() && (self.link.is_idle() || self.leave_ms.is_some_and(is_late))
    }

    /// The bytes to send at once when the line has to be left now.
    pub fn flush(&mut self) -> Vec<u8> {
        self.link.set_availability(Availability::Unavailable);
        self.link.flush()
    }
}

/// The session with the badge `other`, whose creature is here.
fn start(
    link: &mut Link,
    mode: Mode,
    mine: &Creature,
    owned: &[Id],
    met: &mut Option<(Creature, BadgeId)>,
    other: u8,
) -> Stage {
    *met = link.player(other).and_then(Player::creature).cloned();
    let Some((theirs, _)) = met.clone() else {
        return Stage::Over(View::Failed(Fault::Gone), None);
    };
    let is_owned = owned.contains(&theirs.card.id());
    let sides = Sides {
        own: link.id(),
        other,
        mine: mine.clone(),
        theirs,
    };
    match mode {
        Mode::Battle => Stage::Fight(Fight {
            sides,
            hands: [None; 2],
            thrown: None,
            throws: 0,
            battle: None,
            status_since: None,
        }),
        Mode::Trade if is_owned => {
            link.set_availability(Availability::Unavailable);
            Stage::Over(View::Failed(Fault::Known), None)
        }
        Mode::Trade => Stage::Trade(Trade {
            sides,
            is_ready: false,
            is_agreed: false,
            withdrawn_ms: None,
            is_storing: false,
        }),
    }
}

/// Ends a session after a fault or a victory.
fn settle(link: &mut Link, stage: &mut Stage, result: Result<(), Fault>) {
    let winner = match stage {
        Stage::Fight(fight) => fight.battle.as_ref().and_then(Battle::winner),
        _ => None,
    };
    let view = match (result, winner) {
        (Err(fault), _) => View::Failed(fault),
        (_, Some(side)) => View::Over { won: side == 0 },
        _ => return,
    };
    let fight = match core::mem::replace(stage, Stage::Waiting) {
        Stage::Fight(fight) => Some(fight),
        _ => None,
    };
    *stage = Stage::Over(view, fight);
    link.set_availability(Availability::Unavailable);
}

/// A side as the status frame has it.
fn status(fighter: &Fighter) -> Vec<u8> {
    let mut out = [fighter.hp, fighter.shield].map(u16::to_le_bytes).concat();
    out.extend([
        fighter.charges,
        fighter.block_uses,
        fighter.charge_uses,
        fighter.block_wait,
        fighter.charge_wait,
    ]);
    out
}

impl Fight {
    fn view(&self) -> View {
        let throws = self.throws;
        match &self.battle {
            None if self.hands[0].is_none() => View::Hand { throws },
            None => View::Wait { turn: throws },
            Some(battle) if battle.mover() == 0 && self.status_since.is_none() => {
                View::Move { turn: battle.turn }
            }
            // Before the own turn the page stays as it was.
            Some(battle) if battle.mover() == 0 => View::Wait {
                turn: battle.turn.wrapping_sub(1),
            },
            Some(battle) => View::Wait { turn: battle.turn },
        }
    }

    fn resolve_throw(&mut self) {
        let [Some(own), Some(theirs)] = self.hands else {
            return;
        };
        self.hands = [None; 2];
        self.thrown = Some([own as u8, theirs as u8]);
        self.throws = self.throws.wrapping_add(1);
        if own != theirs {
            let creatures = [&self.sides.mine, &self.sides.theirs];
            let first = usize::from(theirs.beats(own));
            self.battle = Some(Battle::new(creatures, first));
        }
    }

    /// Tells how this side sees the battle.
    fn send_status(&self, link: &mut Link) -> Result<(), Fault> {
        let battle = self.battle.as_ref().ok_or(Fault::Desync)?;
        let sides = battle.sides.each_ref().map(status).concat();
        self.sides
            .send(link, STATUS, &[&[battle.turn], &sides[..]].concat());
        Ok(())
    }

    fn on_event(&mut self, link: &mut Link, now: u64, event: Event) -> Result<(), Fault> {
        let frame = match event {
            Event::Received(frame) => frame,
            Event::Dropped(frame) if [MOVE, STATUS, THROW].contains(&frame.kind()) => {
                return Err(Fault::Lost);
            }
            Event::Dropped(_) => return Ok(()),
        };
        if !self.sides.is_from_other(&frame) {
            return Ok(());
        }
        let mut payload = frame.payload();
        match (frame.kind(), &mut self.battle) {
            (THROW, None) => {
                let hand = payload.first().and_then(|hand| hand.checked_sub(1));
                let hand = hand.and_then(|hand| Hand::ALL.get(usize::from(hand)));
                if let Some(hand) = hand {
                    self.hands[1] = Some(*hand);
                    self.resolve_throw();
                }
            }
            (MOVE, Some(battle)) => {
                let Some([turn, choice, a, b, flags]) = take(&mut payload) else {
                    return Ok(());
                };
                if battle.mover() == 0 || turn != battle.turn.wrapping_add(1) {
                    return Err(Fault::Desync);
                }
                let choice = choice.checked_sub(1).map(usize::from);
                let Some(choice) = choice.and_then(|choice| Move::ALL.get(choice)) else {
                    return Ok(());
                };
                let strike = Strike {
                    damage: u16::from_le_bytes([a, b]),
                    crit: flags & FLAG_CRIT != 0,
                };
                let is_fair = *choice != Move::Strike || battle.sides[1].is_possible(strike);
                if !is_fair || !battle.play(*choice, strike) {
                    return Err(Fault::Cheat);
                }
                self.status_since = Some(now);
                self.send_status(link)?;
            }
            (STATUS, Some(battle)) => {
                let [own, theirs] = battle.sides.each_ref().map(status);
                let expected = [&[battle.turn], &theirs[..], &own].concat();
                if payload.len() < expected.len() {
                    return Ok(());
                }
                if !payload.starts_with(&expected) {
                    return Err(Fault::Desync);
                }
                self.status_since = None;
            }
            _ => {}
        }
        Ok(())
    }

    fn go_on(&mut self, link: &Link, now: u64) -> Result<(), Fault> {
        let is_late = |since: &u64| now.saturating_sub(*since) >= STATUS_MS;
        if self.status_since.as_ref().is_some_and(is_late) {
            self.status_since = None;
        }
        let other = link.player(self.sides.other).ok_or(Fault::Gone)?;
        if !other.is(Availability::Engaged) {
            return Err(Fault::Gone);
        }
        if other.fingerprint != self.sides.theirs.fingerprint {
            return Err(Fault::Changed);
        }
        Ok(())
    }
}

impl Trade {
    fn view(&self) -> View {
        match self.is_storing {
            true => View::Store,
            false if self.is_agreed => View::Agreed,
            false => View::Ask,
        }
    }

    /// The badge with the lower address closes the trade.
    fn is_coordinator(&self) -> bool {
        self.sides.own < self.sides.other
    }

    fn send(&self, link: &mut Link, message: u8) {
        let creatures = [&self.sides.mine, &self.sides.theirs];
        let fingerprints = creatures.map(|c| c.fingerprint.to_le_bytes()).concat();
        let payload = [&[message], &fingerprints[..]].concat();
        self.sides.send(link, TRADE, &payload);
    }

    fn commit_if_ready(&mut self) {
        let is_ready = self.is_agreed && self.is_ready && self.withdrawn_ms.is_none();
        self.is_storing |= is_ready && self.is_coordinator();
    }

    fn on_event(&mut self, event: Event) -> Result<(), Fault> {
        let Event::Received(frame) = event else {
            return Ok(());
        };
        if frame.kind() != TRADE || !self.sides.is_from_other(&frame) || self.is_storing {
            return Ok(());
        }
        let mut payload = frame.payload();
        let fields = (|| {
            let [message] = take(&mut payload)?;
            let fingerprints = [take(&mut payload)?, take(&mut payload)?];
            payload.is_empty().then_some((message, fingerprints))
        })();
        let (message, fingerprints) = fields.ok_or(Fault::Desync)?;
        let creatures = [&self.sides.theirs, &self.sides.mine];
        if fingerprints.map(u64::from_le_bytes) != creatures.map(|c| c.fingerprint) {
            return Err(Fault::Changed);
        }
        match message {
            READY => {
                self.is_ready = true;
                self.commit_if_ready();
            }
            COMMIT => self.is_storing = self.is_agreed && !self.is_coordinator(),
            _ => return Err(Fault::Desync),
        }
        Ok(())
    }

    fn go_on(&mut self, link: &Link, now: u64) -> Result<(), Fault> {
        if self.is_storing {
            return Ok(());
        }
        let other = link.player(self.sides.other);
        // The other side already has the own creature, so its commit was lost.
        let has_mine = |p: &Player| p.fingerprint == self.sides.mine.fingerprint;
        if self.is_agreed && other.is_some_and(has_mine) {
            self.is_storing = true;
            return Ok(());
        }
        let is_over = |since: u64| now.saturating_sub(since) >= WITHDRAW_MS;
        if self.withdrawn_ms.is_some_and(is_over) {
            return Err(Fault::Cancelled);
        }
        match other {
            Some(other) if !other.is(Availability::Engaged) => Err(Fault::Gone),
            Some(other) if other.fingerprint != self.sides.theirs.fingerprint => {
                Err(Fault::Changed)
            }
            Some(_) => Ok(()),
            None => Err(Fault::Gone),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample::card;
    use crate::genes::Random;
    use crate::link::TICK_MS;
    use crate::rules::Progress;

    const BADGES: [BadgeId; 2] = [BadgeId([1, 0, 0]), BadgeId([2, 0, 0])];

    /// Two ends on one line. Frames sent in the same tick destroy each other.
    struct Line {
        ends: [Cable; 2],
        now: u64,
        /// Bytes for both ends in the next tick.
        bytes: Vec<u8>,
        collisions: u32,
        random: Random,
    }

    impl Line {
        fn new(mode: Mode, seed: u32) -> Self {
            let end = |i: usize| {
                let id = 1 + i as u16;
                let mine = Creature {
                    progress: Progress::at_level(20 + 10 * i as u8),
                    ..Creature::fresh(card(id, id as u8), 100 + id as u64)
                };
                let owned = vec![mine.card.id()];
                Cable::new(mode, mine, BADGES[i], owned, seed * 2 + i as u32)
            };
            Self {
                ends: [end(0), end(1)],
                now: 100_000,
                bytes: Vec::new(),
                collisions: 0,
                random: Random::new(seed),
            }
        }

        fn tick(&mut self) {
            self.now += TICK_MS;
            let received = core::mem::take(&mut self.bytes);
            let now = self.now;
            let sent = self.ends.each_mut().map(|end| {
                let out = end.poll(now, &received);
                if out.is_some() {
                    end.on_sent(now);
                }
                out
            });
            self.bytes = match sent {
                [Some(a), Some(b)] => {
                    self.collisions += 1;
                    let mixed = a.iter().zip(&b).map(|(a, b)| a & b);
                    mixed.collect()
                }
                [a, b] => a.or(b).unwrap_or_default(),
            };
        }

        /// Runs until both ends show what `is_done` wants.
        fn until(&mut self, is_done: impl Fn([View; 2]) -> bool) {
            for _ in 0..2000 {
                if is_done(self.views()) {
                    return;
                }
                self.tick();
            }
            panic!("{:?}", self.views());
        }

        fn views(&self) -> [View; 2] {
            self.ends.each_ref().map(Cable::view)
        }

        /// Throws until rock paper scissors is decided; returns the first mover.
        fn decide(&mut self) -> usize {
            let is_fighting =
                |v: &View| matches!(v, View::Hand { .. } | View::Move { .. } | View::Wait { .. });
            loop {
                self.until(|v| v.iter().all(is_fighting));
                for end in &mut self.ends {
                    end.choose_hand(Hand::ALL[self.random.range(0, 3) as usize]);
                }
                self.tick();
                let mover = |v: [View; 2]| v.iter().position(|v| matches!(v, View::Move { .. }));
                if let Some(mover) = mover(self.views()) {
                    return mover;
                }
            }
        }
    }

    #[test]
    fn battles_over_the_cable_end_with_the_same_state() {
        let mut collisions = 0;
        for seed in 1..40 {
            let mut line = Line::new(Mode::Battle, seed);
            line.until(|v| v.contains(&View::Countdown(COUNTDOWN)));
            line.until(|v| v.contains(&View::Countdown(1)));
            let mut side = line.decide();
            let mut last = None;
            while !line.ends[0].is_finished() || !line.ends[1].is_finished() {
                let view = line.ends[side].view();
                if let View::Move { .. } = view {
                    let battle = line.ends[side].battle().unwrap();
                    let choice = battle.computed_move(&mut line.random);
                    assert!(line.ends[side].choose_move(choice));
                    assert!(!line.ends[side].choose_move(choice));
                    side = 1 - side;
                }
                line.tick();
                if let [Some(a), Some(b)] = line.ends.each_ref().map(Cable::battle) {
                    if a.turn == b.turn {
                        assert_eq!(a.sides[0], b.sides[1]);
                        assert_eq!(a.sides[1], b.sides[0]);
                        last = Some(a.turn);
                    }
                }
            }
            assert!(last.is_some());
            let [View::Over { won: a }, View::Over { won: b }] = line.views() else {
                panic!("{:?}", line.views());
            };
            assert_ne!(a, b);
            assert_eq!(line.ends[0].theirs(), Some(line.ends[1].mine()));
            let now = line.now + LEAVE_MS;
            line.ends[0].leave(now);
            assert!(line.ends[0].is_gone(now + LEAVE_MS));
            collisions += line.collisions;
        }
        assert!(collisions > 0);
    }

    /// Both ends of a trade that ask their users.
    fn asked(seed: u32) -> Line {
        let mut line = Line::new(Mode::Trade, seed);
        line.until(|v| v == [View::Ask; 2]);
        line
    }

    #[test]
    fn a_trade_stores_a_copy_on_both_sides() {
        for seed in 1..20 {
            let mut line = asked(seed);
            line.ends[1].agree();
            for _ in 0..100 {
                line.tick();
            }
            assert_eq!(line.views(), [View::Ask, View::Agreed]);
            line.ends[0].agree();
            let mut stored = [false; 2];
            while stored != [true; 2] {
                line.tick();
                for (i, end) in line.ends.iter_mut().enumerate() {
                    if end.view() == View::Store {
                        assert_eq!(end.giver(), BADGES[1 - i]);
                        assert_eq!(end.theirs().unwrap().card.id().creature, 2 - i as u16);
                        end.stored(true);
                        stored[i] = true;
                    }
                }
            }
            assert_eq!(line.views(), [View::Traded; 2]);
        }
    }

    #[test]
    fn leaving_a_trade_ends_it_on_both_sides() {
        for agreed in [false, true] {
            let mut line = asked(3);
            if agreed {
                line.ends[0].agree();
            }
            let now = line.now;
            line.ends[0].leave(now);
            line.until(|v| v.iter().all(|v| matches!(v, View::Failed(_))));
            let faults = [Fault::Cancelled, Fault::Gone].map(View::Failed);
            assert_eq!(line.views(), faults);
        }
    }

    #[test]
    fn a_copy_that_cannot_be_stored_stops_the_trade() {
        let mut line = asked(4);
        line.ends.iter_mut().for_each(Cable::agree);
        line.until(|v| v.contains(&View::Store));
        let first = line.views().iter().position(|v| *v == View::Store).unwrap();
        line.ends[first].stored(false);
        assert_eq!(line.views()[first], View::Failed(Fault::Storage));
        line.until(|v| v[1 - first] == View::Failed(Fault::Gone));
    }

    #[test]
    fn a_known_creature_is_refused_before_the_question() {
        let mut line = Line::new(Mode::Trade, 5);
        line.ends[0].owned.push(card(2, 2).id());
        line.until(|v| v[0] == View::Failed(Fault::Known));
        line.until(|v| !matches!(v[1], View::Countdown(_)));
        assert_ne!(line.views()[1], View::Ask);
    }

    #[test]
    fn strikes_nobody_can_do_end_the_battle() {
        // Damage, crit, and what the other side makes of it.
        for (change, is_fair) in [(0, true), (1000, false)] {
            let mut line = Line::new(Mode::Battle, 6);
            let mover = line.decide();
            let other = 1 - mover;
            let now = line.now;
            let Stage::Fight(fight) = &mut line.ends[other].stage else {
                panic!();
            };
            let fighter = fight.battle.as_ref().unwrap().sides[1];
            let damage = fighter.strike_range()[1] + change;
            let [a, b] = damage.to_le_bytes();
            let sides = &fight.sides;
            // The frame as the other badge would send it.
            let mut sender = Link::new(1, sides.theirs.clone(), BADGES[0], 1);
            sender.send(sides.other, sides.own, MOVE, &[1, 1, a, b, 0]);
            let bytes = sender.poll(now).unwrap();
            line.ends[other].poll(now + TICK_MS, &bytes);
            let cheat = View::Failed(Fault::Cheat);
            assert_eq!(line.ends[other].view() == cheat, !is_fair);
        }
    }

    #[test]
    fn hostile_bytes_never_panic() {
        for seed in 1..60 {
            let mode = if seed % 2 == 0 {
                Mode::Battle
            } else {
                Mode::Trade
            };
            let mut line = Line::new(mode, seed);
            let sessions = (seed / 2) % 3 * 60;
            for _ in 0..40 + sessions {
                line.tick();
            }
            for step in 0..400 {
                let random = &mut line.random;
                let kind = random.range(0, 9) as u8;
                let len = random.range(0, 40) as usize;
                let payload: Vec<u8> = (0..len)
                    .map(|_| match random.range(0, 3) {
                        0 => random.range(0, 5) as u8,
                        _ => random.range(0, 256) as u8,
                    })
                    .collect();
                let [a, b] = line.ends.each_ref().map(|end| end.link.id());
                let mut sender = Link::new(1, line.ends[1].mine.clone(), BADGES[1], 9);
                sender.send(b, a, kind, &payload);
                let mut bytes = sender.poll(1000).unwrap();
                if step % 3 == 0 {
                    let at = random.range(0, bytes.len() as i32) as usize;
                    bytes[at] = random.range(0, 256) as u8;
                }
                line.now += TICK_MS;
                let (now, end) = (line.now, &mut line.ends[0]);
                end.poll(now, &bytes);
                end.choose_hand(Hand::Rock);
                end.choose_move(Move::Strike);
                end.agree();
                end.stored(step % 2 == 0);
            }
        }
    }
}
