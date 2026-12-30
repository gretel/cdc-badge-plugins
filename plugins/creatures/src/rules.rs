//! \file
//! \brief Rules of the game: levels, stats and the battle, those of the original
//!        badge. Pure, host-testable.
//!
//! Ported from https://codeberg.org/Mysteryhack/creature-fw, commit 6d56a14
//! (`src/Creature.cpp`, `src/Creature.hpp`, `src/com/battle.cpp`,
//! `src/com/battle.hpp`).
//! SPDX-License-Identifier: GPL-3.0-or-later
//! Copyright (C) 2026 MysteryHack

use crate::card::{Card, KIND_NAMES, PAYLOAD_LEN};
use crate::genes::{self, Random};
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

pub const LEVEL_MAX: u8 = 100;
pub const TEAM_SLOTS: usize = 3;
pub const BLOCK_USES: u8 = 8;
pub const CHARGE_USES: u8 = 5;
/// Own turns a move is not available after its use.
const BLOCK_COOLDOWN: u8 = 1;
const CHARGE_COOLDOWN: u8 = 2;
const LEVELS_PER_TRAINING: u8 = 10;
/// A strike does up to this percent more or less damage.
const SPREAD: u8 = 10;
/// Percent of the strikes that are critical, and their damage as a fraction.
const CRIT_CHANCE: i32 = 10;
const CRIT: (i32, i32) = (3, 2);

/// Growth at the levels 1, 10, 20 to 100, in tenths.
const STEPS: [i32; 11] = [10, 11, 13, 15, 17, 19, 21, 24, 27, 30, 33];

/// How a stat grows, in the order of [`Stat`].
struct Growth {
    /// Hundredths of a point for each step.
    points: i32,
    /// Percent for a training point.
    training: i16,
    minimum: i32,
    /// The type that many places on in the cycle suffers from this stat, and the
    /// percent the stat gains. 0 for none.
    beats: u8,
    bonus: i16,
}

const GROWTH: [Growth; 4] = [
    growth(100, 4, 0, 1, 12),
    growth(130, 8, 1, 3, 30),
    growth(20, 16, 1, 0, 0),
    growth(800, 4, 1, 0, 0),
];

const fn growth(points: i32, training: i16, minimum: i32, beats: u8, bonus: i16) -> Growth {
    Growth {
        points,
        training,
        minimum,
        beats,
        bonus,
    }
}

/// Reads the front of untrusted bytes.
pub(crate) fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*head)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stat {
    Strike,
    Block,
    Charge,
    Hp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand {
    Rock,
    Paper,
    Scissors,
}

impl Hand {
    pub const ALL: [Self; 3] = [Self::Rock, Self::Paper, Self::Scissors];

    pub fn beats(self, other: Self) -> bool {
        (self as u8 + 2) % 3 == other as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Strike,
    Block,
    Charge,
}

impl Move {
    /// In the order of the traits on the card.
    pub const ALL: [Self; 3] = [Self::Strike, Self::Block, Self::Charge];
}

/// What a creature gained in battles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    level: u8,
    /// Points toward the next level.
    xp: u8,
    /// Training points spent, in the order of [`Stat`].
    training: [u8; 4],
}

impl Progress {
    pub const LEN: usize = 6;

    /// A creature of `level`, 1 to 100, without training.
    pub fn at_level(level: u8) -> Self {
        Self {
            level: level.clamp(1, LEVEL_MAX),
            xp: 0,
            training: [0; 4],
        }
    }

    pub fn level(&self) -> u8 {
        self.level
    }

    pub fn xp(&self) -> u8 {
        self.xp
    }

    pub fn training(&self) -> [u8; 4] {
        self.training
    }

    /// Points the next level costs, `None` at the highest one.
    pub fn next_level_cost(&self) -> Option<u8> {
        (self.level < LEVEL_MAX).then_some(self.level + 1)
    }

    /// Adds points and returns the number of levels gained.
    pub fn add_xp(&mut self, points: u8) -> u8 {
        let before = self.level;
        let mut xp = u16::from(self.xp) + u16::from(points);
        while let Some(cost) = self.next_level_cost().map(u16::from).filter(|c| xp >= *c) {
            xp -= cost;
            self.level += 1;
        }
        // Below the cost of a level, which is at most LEVEL_MAX.
        self.xp = if self.level < LEVEL_MAX { xp as u8 } else { 0 };
        self.level - before
    }

    pub fn open_training(&self) -> u8 {
        let spent: u8 = self.training.iter().sum();
        self.level / LEVELS_PER_TRAINING - spent
    }

    /// Spends a training point; `false` without one.
    pub fn train(&mut self, stat: Stat) -> bool {
        let open = self.open_training() > 0;
        if open {
            self.training[stat as usize] += 1;
        }
        open
    }

    pub fn to_bytes(self) -> [u8; Self::LEN] {
        let [a, b, c, d] = self.training;
        [self.level, self.xp, a, b, c, d]
    }

    /// `None` for values no creature can reach.
    pub fn from_bytes(bytes: [u8; Self::LEN]) -> Option<Self> {
        let [level, xp, training @ ..] = bytes;
        let new = Self::clamped(level, xp, training);
        (new.to_bytes() == bytes).then_some(new)
    }

    /// Values of another badge, brought into the limits.
    pub fn clamped(level: u8, xp: u8, training: [u8; 4]) -> Self {
        let mut new = Self::at_level(level);
        new.xp = xp.min(new.next_level_cost().map_or(0, |cost| cost - 1));
        let mut left = new.level / LEVELS_PER_TRAINING;
        new.training = training.map(|spent| {
            let spent = spent.min(left);
            left -= spent;
            spent
        });
        new
    }
}

/// Points for a battle: the level of the other side for the winner, half of it
/// for the loser.
pub fn xp_gain(opponent_level: u8, won: bool) -> u8 {
    if won {
        opponent_level
    } else {
        opponent_level / 2
    }
}

/// A card and what makes this one creature of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Creature {
    pub card: Card,
    pub progress: Progress,
    /// Percent the genes add to each stat, in the order of [`Stat`].
    pub genes: [i8; 4],
    /// Tells the creatures of the same card apart, never 0.
    pub fingerprint: u64,
}

impl Creature {
    pub const LEN: usize = Self::TRAITS_LEN + PAYLOAD_LEN;
    /// Bytes in front of the card.
    pub const TRAITS_LEN: usize = Progress::LEN + 4 + 8;

    /// A creature at level 1. `random` is any number.
    pub fn fresh(card: Card, random: u64) -> Self {
        Self {
            genes: genes::roll(card.secret_bytes()),
            card,
            progress: Progress::at_level(1),
            fingerprint: random.max(1),
        }
    }

    /// Progress, genes and fingerprint, numbers little-endian.
    pub fn traits_to_bytes(&self) -> Vec<u8> {
        let genes = self.genes.map(|gene| gene as u8);
        let fingerprint = self.fingerprint.to_le_bytes();
        [&self.progress.to_bytes()[..], &genes, &fingerprint].concat()
    }

    /// The creature of a card and [`Self::traits_to_bytes`]; `None` for traits
    /// no creature can have.
    pub fn from_traits(bytes: [u8; Self::TRAITS_LEN], card: Card) -> Option<Self> {
        let mut bytes = &bytes[..];
        let progress = Progress::from_bytes(take(&mut bytes)?)?;
        let genes = take::<4>(&mut bytes)?.map(|gene| gene as i8);
        let fingerprint = u64::from_le_bytes(take(&mut bytes)?);
        (genes::clamp(genes) == genes && fingerprint != 0).then_some(Self {
            card,
            progress,
            genes,
            fingerprint,
        })
    }

    /// The traits, then the payload of the card.
    pub fn to_bytes(&self) -> Vec<u8> {
        [&self.traits_to_bytes()[..], self.card.payload()].concat()
    }

    /// `None` for a wrong length, an unknown type or impossible traits.
    pub fn from_bytes(mut bytes: &[u8]) -> Option<Self> {
        let traits = take(&mut bytes)?;
        Self::from_traits(traits, Card::from_payload(bytes)?)
    }

    pub fn stats(&self) -> Stats {
        self.derive(None)
    }

    /// Percent the type adds to a stat against `other`.
    pub fn type_bonus(&self, stat: Stat, other: &Self) -> i16 {
        let growth = &GROWTH[stat as usize];
        match (self.card.battle_kind(), other.card.battle_kind()) {
            (Some(own), Some(theirs))
                if growth.beats > 0
                    && (own - 1 + growth.beats) % KIND_NAMES.len() as u8 == theirs - 1 =>
            {
                growth.bonus
            }
            _ => 0,
        }
    }

    fn derive(&self, other: Option<&Self>) -> Stats {
        let level = self.progress.level;
        let (steps, parts) = if level < 10 {
            let growth = (STEPS[1] - STEPS[0]) * i32::from(level - 1);
            (STEPS[0] * 9 + growth, 9)
        } else {
            let (i, extra) = (usize::from(level / 10), i32::from(level % 10));
            let next = STEPS.get(i + 1).unwrap_or(&STEPS[i]);
            (STEPS[i] * 10 + (next - STEPS[i]) * extra, 10)
        };
        let stat = |stat: Stat| {
            let (i, growth) = (stat as usize, &GROWTH[stat as usize]);
            let trained = i16::from(self.progress.training[i]) * growth.training;
            let of_type = other.map_or(0, |other| self.type_bonus(stat, other));
            let percent = 100 + i32::from(i16::from(self.genes[i]) + trained + of_type);
            let value = (steps * growth.points * percent + parts * 5000) / (parts * 10_000);
            value.max(growth.minimum) as u16
        };
        Stats {
            strike: stat(Stat::Strike),
            block: stat(Stat::Block),
            charge: stat(Stat::Charge),
            hp: stat(Stat::Hp),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Damage of a strike.
    pub strike: u16,
    /// Damage a block takes before it is gone.
    pub block: u16,
    /// Damage each charge adds to all later strikes.
    pub charge: u16,
    pub hp: u16,
}

/// What chance adds to a strike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dice {
    /// Percent of the damage, 90 to 110.
    percent: i32,
    crit: bool,
}

impl Dice {
    pub fn roll(random: &mut Random) -> Self {
        let spread = i32::from(SPREAD);
        Self {
            percent: 100 - spread + random.range(0, 2 * spread + 1),
            crit: random.range(0, 100) < CRIT_CHANCE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strike {
    pub damage: u16,
    pub crit: bool,
}

/// A move that was played; `strike` is all 0 for the other moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Played {
    pub choice: Move,
    pub strike: Strike,
}

/// One creature in a battle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fighter {
    /// With the bonus of the type.
    pub stats: Stats,
    /// The part of `stats.strike` that comes from the type.
    type_strike: u16,
    pub hp: u16,
    /// Damage the blocks still take.
    pub shield: u16,
    pub charges: u8,
    pub block_uses: u8,
    pub charge_uses: u8,
    pub block_wait: u8,
    pub charge_wait: u8,
}

impl Fighter {
    fn new(creature: &Creature, other: &Creature) -> Self {
        let stats = creature.derive(Some(other));
        Self {
            stats,
            type_strike: stats.strike - creature.stats().strike,
            hp: stats.hp,
            shield: 0,
            charges: 0,
            block_uses: BLOCK_USES,
            charge_uses: CHARGE_USES,
            block_wait: 0,
            charge_wait: 0,
        }
    }

    pub fn can(&self, choice: Move) -> bool {
        self.uses(choice) != Some(0) && self.wait(choice) == 0
    }

    /// Uses left in this battle, `None` without a limit.
    pub fn uses(&self, choice: Move) -> Option<u8> {
        match choice {
            Move::Strike => None,
            Move::Block => Some(self.block_uses),
            Move::Charge => Some(self.charge_uses),
        }
    }

    /// Own turns until a move is available again.
    pub fn wait(&self, choice: Move) -> u8 {
        match choice {
            Move::Strike => 0,
            Move::Block => self.block_wait,
            Move::Charge => self.charge_wait,
        }
    }

    pub fn strike(&self, dice: Dice) -> Strike {
        let charged = i32::from(self.stats.charge) * i32::from(self.charges);
        let base = i32::from(self.stats.strike - self.type_strike) + charged;
        let (times, by) = if dice.crit { CRIT } else { (1, 1) };
        let sum = (base * dice.percent + i32::from(self.type_strike) * 100) * times;
        let parts = 100 * by;
        Strike {
            damage: ((sum + parts / 2) / parts) as u16,
            crit: dice.crit,
        }
    }

    /// Damage of the weakest and the strongest strike that is not critical.
    pub fn strike_range(&self) -> [u16; 2] {
        let spread = i32::from(SPREAD);
        [100 - spread, 100 + spread].map(|percent| {
            let dice = Dice {
                percent,
                crit: false,
            };
            self.strike(dice).damage
        })
    }

    /// Whether some dice give this strike.
    pub fn is_possible(&self, strike: Strike) -> bool {
        let spread = i32::from(SPREAD);
        (100 - spread..=100 + spread).any(|percent| {
            let crit = strike.crit;
            self.strike(Dice { percent, crit }) == strike
        })
    }

    fn take_damage(&mut self, damage: u16) {
        let blocked = damage.min(self.shield);
        self.shield -= blocked;
        self.hp = self.hp.saturating_sub(damage - blocked);
    }
}

/// A battle. Both badges number the sides the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battle {
    pub sides: [Fighter; 2],
    /// Side that opens the battle, 0 or 1.
    first: usize,
    /// Moves played; the sides take turns.
    pub turn: u8,
    /// The same moves in their order.
    pub log: Vec<Played>,
}

impl Battle {
    /// `first` won rock paper scissors, 0 or 1.
    pub fn new(creatures: [&Creature; 2], first: usize) -> Self {
        let [a, b] = creatures;
        Self {
            sides: [Fighter::new(a, b), Fighter::new(b, a)],
            first: first & 1,
            turn: 0,
            log: Vec::new(),
        }
    }

    /// Side that opens the battle.
    pub fn first(&self) -> usize {
        self.first
    }

    /// Side whose turn it is.
    pub fn mover(&self) -> usize {
        (self.first + usize::from(self.turn)) % 2
    }

    /// Plays the move of [`Self::mover`]; `strike` counts for a strike only.
    /// `false`, without a change, for a move that is not available or after the
    /// end.
    pub fn play(&mut self, choice: Move, strike: Strike) -> bool {
        let mover = self.mover();
        if self.winner().is_some() || !self.sides[mover].can(choice) {
            return false;
        }
        let [a, b] = &mut self.sides;
        let (me, other) = if mover == 0 { (a, b) } else { (b, a) };
        me.block_wait = me.block_wait.saturating_sub(1);
        me.charge_wait = me.charge_wait.saturating_sub(1);
        let mut played = Played {
            choice,
            strike: Strike {
                damage: 0,
                crit: false,
            },
        };
        match choice {
            Move::Strike => {
                played.strike = strike;
                other.take_damage(strike.damage);
            }
            Move::Block => {
                me.shield = me.shield.saturating_add(me.stats.block);
                me.block_uses -= 1;
                me.block_wait = BLOCK_COOLDOWN;
            }
            Move::Charge => {
                me.charges += 1;
                me.charge_uses -= 1;
                me.charge_wait = CHARGE_COOLDOWN;
            }
        }
        self.log.push(played);
        self.turn = self.turn.wrapping_add(1);
        true
    }

    /// Plays the move of [`Self::mover`] with these dice.
    pub fn play_dice(&mut self, choice: Move, dice: Dice) -> bool {
        let strike = self.sides[self.mover()].strike(dice);
        self.play(choice, strike)
    }

    pub fn winner(&self) -> Option<usize> {
        self.sides.iter().position(|s| s.hp == 0).map(|i| 1 - i)
    }

    /// Move the badge picks for the side whose turn it is.
    pub fn computed_move(&self, random: &mut Random) -> Move {
        let (me, other) = (&self.sides[self.mover()], &self.sides[1 - self.mover()]);
        let useful = |choice: Move| match choice {
            Move::Strike => true,
            Move::Block => me.shield == 0,
            Move::Charge => other.hp > 2 * me.stats.strike,
        };
        let choice = Move::ALL[random.range(0, 3) as usize];
        if me.can(choice) && useful(choice) {
            choice
        } else {
            Move::Strike
        }
    }

    /// Feeds the whole state into a hash.
    pub(crate) fn hash_into(&self, hash: &mut Sha256) {
        hash.update([self.first as u8, self.turn]);
        for s in &self.sides {
            for number in [s.hp, s.shield] {
                hash.update(number.to_be_bytes());
            }
            hash.update([
                s.charges,
                s.block_uses,
                s.charge_uses,
                s.block_wait,
                s.charge_wait,
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample;

    /// A creature without genes.
    fn plain(level: u8, kind: u8) -> Creature {
        Creature {
            progress: Progress::at_level(level),
            genes: [0; 4],
            ..Creature::fresh(sample::card(1, kind), 1)
        }
    }

    const MEAN: Dice = Dice {
        percent: 100,
        crit: false,
    };

    #[test]
    fn hands() {
        use Hand::*;
        for (a, b) in [(Rock, Scissors), (Paper, Rock), (Scissors, Paper)] {
            assert!(a.beats(b) && !b.beats(a) && !a.beats(a));
        }
    }

    #[test]
    fn xp_example_of_the_rules() {
        assert_eq!((xp_gain(6, true), xp_gain(10, false)), (6, 5));
    }

    #[test]
    fn levels_cost_their_number() {
        let mut p = Progress::at_level(10);
        assert_eq!((p.add_xp(10), p.level(), p.xp()), (0, 10, 10));
        assert_eq!((p.add_xp(1), p.level(), p.xp()), (1, 11, 0));
        let mut p = Progress::at_level(1);
        assert_eq!((p.add_xp(100), p.level(), p.xp()), (12, 13, 10));
        let mut p = Progress::at_level(99);
        assert_eq!((p.add_xp(100), p.add_xp(100)), (1, 0));
        assert_eq!((p.level(), p.xp(), p.next_level_cost()), (100, 0, None));
    }

    #[test]
    fn stats_of_the_original() {
        let stats = |level| {
            let s = plain(level, 1).stats();
            [s.strike, s.block, s.charge, s.hp]
        };
        assert_eq!(stats(1), [10, 13, 2, 80]);
        assert_eq!(stats(65), [23, 29, 5, 180]);
        assert_eq!(stats(100), [33, 43, 7, 264]);
    }

    #[test]
    fn a_training_point_every_ten_levels() {
        let mut creature = plain(29, 1);
        let before = creature.stats();
        let p = &mut creature.progress;
        assert!(p.train(Stat::Hp) && p.train(Stat::Hp) && !p.train(Stat::Strike));
        assert_eq!(p.training(), [0, 0, 0, 2]);
        let after = creature.stats();
        assert_eq!((before.hp, after.hp), (118, 128));
        assert_eq!(before.strike, after.strike);
    }

    #[test]
    fn impossible_progress_is_refused() {
        let ok = |b: [u8; 6]| Progress::from_bytes(b).is_some();
        assert!(ok([1, 1, 0, 0, 0, 0]) && ok([100, 0, 5, 5, 0, 0]) && ok([99, 99, 9, 0, 0, 0]));
        for bad in [
            [0, 0, 0, 0, 0, 0],
            [101, 0, 0, 0, 0, 0],
            [1, 2, 0, 0, 0, 0],
            [100, 1, 0, 0, 0, 0],
            [9, 0, 1, 0, 0, 0],
            [100, 0, 255, 255, 255, 13],
        ] {
            assert!(!ok(bad), "{:?}", bad);
        }
        let clamped = Progress::clamped(255, 9, [4, 255, 255, 1]).to_bytes();
        assert_eq!(clamped, [100, 0, 4, 6, 0, 0]);
        assert_eq!(
            Progress::clamped(0, 9, [1; 4]).to_bytes(),
            [1, 1, 0, 0, 0, 0]
        );
    }

    #[test]
    fn genes_belong_to_the_card() {
        let fresh = |id, random| Creature::fresh(sample::card(id, 1), random);
        assert_eq!(fresh(1, 5).genes, fresh(2, 6).genes);
        assert_eq!((fresh(1, 0).fingerprint, fresh(1, 7).fingerprint), (1, 7));
        let creature = fresh(1, 7);
        assert_eq!(
            Creature::from_bytes(&creature.to_bytes()),
            Some(creature.clone())
        );
        let mut bad = creature.to_bytes();
        bad[Progress::LEN] = 16;
        assert_eq!(Creature::from_bytes(&bad), None);
    }

    #[test]
    fn types_beat_types_in_a_cycle() {
        for a in 1..=8 {
            for b in 1..=8 {
                let (own, other) = (plain(50, a), plain(50, b));
                let bonus = [Stat::Strike, Stat::Block, Stat::Charge, Stat::Hp]
                    .map(|stat| own.type_bonus(stat, &other));
                let expected = match (b + 8 - a) % 8 {
                    1 => [12, 0, 0, 0],
                    3 => [0, 30, 0, 0],
                    _ => [0; 4],
                };
                assert_eq!(bonus, expected);
            }
        }
        let battle = Battle::new([&plain(1, 8), &plain(1, 1)], 0);
        let strikes = battle.sides.map(|s| s.stats.strike);
        assert_eq!(strikes, [11, 10]);
    }

    #[test]
    fn moves_do_what_the_rules_say() {
        // Level 100: strike 33, block 43, charge 7, HP 264.
        let creature = plain(100, 1);
        let mut b = Battle::new([&creature; 2], 1);
        for (mover, choice) in [
            (1, Move::Charge),
            (0, Move::Block),
            (1, Move::Strike),
            (0, Move::Strike),
            (1, Move::Strike),
        ] {
            assert_eq!(b.mover(), mover);
            assert!(b.play_dice(choice, MEAN));
        }
        // 40 of the first strike and 3 of the second one meet the shield.
        assert_eq!((b.sides[0].shield, b.sides[0].hp), (0, 264 - 37));
        assert_eq!((b.sides[1].charges, b.sides[1].hp), (1, 264 - 33));
        let played = b.log[4];
        assert_eq!((played.choice, played.strike.damage), (Move::Strike, 40));
    }

    #[test]
    fn dice_make_strikes_different() {
        let mut fighter = Battle::new([&plain(100, 1), &plain(100, 2)], 0).sides[0];
        fighter.charges = 5;
        // Strike 33 and 5 charges of 7 vary, 4 of the type do not.
        assert_eq!(fighter.strike_range(), [65, 79]);
        let strike = |percent, crit| fighter.strike(Dice { percent, crit }).damage;
        assert_eq!((strike(100, true), strike(110, true)), (108, 118));
        let possible = |damage, crit| fighter.is_possible(Strike { damage, crit });
        assert!(possible(65, false) && possible(118, true) && !possible(64, false));
        assert!(!possible(80, false) && !possible(119, true) && !possible(65, true));
        let mut random = Random::new(3);
        let mut crits = 0;
        for _ in 0..10_000 {
            let dice = Dice::roll(&mut random);
            assert!((90..=110).contains(&dice.percent));
            crits += u32::from(dice.crit);
        }
        assert!((850..1150).contains(&crits), "{}", crits);
    }

    #[test]
    fn cooldowns_and_uses() {
        for (choice, cooldown, uses) in
            [(Move::Block, 1, BLOCK_USES), (Move::Charge, 2, CHARGE_USES)]
        {
            let creature = plain(1, 1);
            let mut b = Battle::new([&creature; 2], 0);
            b.sides[0].hp = u16::MAX;
            b.sides[1].hp = u16::MAX;
            for _ in 0..uses {
                assert!(b.play_dice(choice, MEAN) && b.play_dice(Move::Strike, MEAN));
                for _ in 0..cooldown {
                    let before = b.clone();
                    assert!(!b.play_dice(choice, MEAN));
                    assert_eq!(b, before);
                    assert!(b.play_dice(Move::Strike, MEAN) && b.play_dice(Move::Strike, MEAN));
                }
            }
            assert!(!b.sides[0].can(choice) && b.sides[0].can(Move::Strike));
        }
    }

    #[test]
    fn a_battle_of_equals_is_fair_and_ends() {
        let mut random = Random::new(1);
        let mut first_wins = 0;
        for level in 1..=LEVEL_MAX {
            for _ in 0..50 {
                let creature = plain(level, 1);
                let mut battle = Battle::new([&creature; 2], 0);
                while battle.winner().is_none() {
                    let choice = battle.computed_move(&mut random);
                    assert!(battle.play_dice(choice, Dice::roll(&mut random)));
                    assert!(battle.turn < 100);
                }
                assert!(!battle.play_dice(Move::Strike, MEAN));
                first_wins += u32::from(battle.winner() == Some(0));
            }
        }
        assert!(
            (2500..=4000).contains(&first_wins),
            "{} of 5000",
            first_wins
        );
    }
}
