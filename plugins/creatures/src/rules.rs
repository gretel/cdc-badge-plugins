//! \file
//! \brief Rules of the game: levels, stats and the battle. Two badges that
//!        play the same choices reach the same state. Pure, host-testable.

use crate::card::{Card, PAYLOAD_LEN};
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

/// Rules of https://creaturecards.de/docs.
pub const LEVEL_MAX: u8 = 100;
pub const TEAM_SLOTS: usize = 3;
pub const BLOCK_USES: u8 = 8;
pub const CHARGE_USES: u8 = 5;
/// Rounds a move is not available after its use.
const BLOCK_COOLDOWN: u8 = 1;
const CHARGE_COOLDOWN: u8 = 2;
const LEVELS_PER_TRAINING: u8 = 10;

/// Formulas of this plugin; creaturecards.de does not publish its own.
///
/// stat = (LEVEL_OFFSET + level) * weight * (100 + gene + trained * TRAINING_PERCENT) / 1000
///
/// `gene` is -GENE_MAX to GENE_MAX, `trained` the training points of the stat.
const LEVEL_OFFSET: u32 = 10;
/// Tenths of a point for each level, in the order of [`Stat`].
const WEIGHTS: [u32; 4] = [10, 12, 8, 56];
const GENE_MAX: i32 = 10;
const TRAINING_PERCENT: u32 = 3;
/// Strikes a charge makes stronger.
const CHARGED_STRIKES: u8 = 2;
/// A practice battle gives the points of a battle divided by this, rounded up.
const PRACTICE_XP_DIVISOR: u8 = 2;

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
    pub fn from_bytes([level, xp, training @ ..]: [u8; Self::LEN]) -> Option<Self> {
        let new = Self {
            level,
            xp,
            training,
        };
        let spent: u32 = training.iter().map(|t| u32::from(*t)).sum();
        let valid = (1..=LEVEL_MAX).contains(&level)
            && xp < new.next_level_cost().unwrap_or(1)
            && spent <= u32::from(level / LEVELS_PER_TRAINING);
        valid.then_some(new)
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

/// Points for a practice battle.
pub fn practice_xp_gain(opponent_level: u8, won: bool) -> u8 {
    xp_gain(opponent_level, won).div_ceil(PRACTICE_XP_DIVISOR)
}

/// A card and what its creature gained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Creature {
    pub card: Card,
    pub progress: Progress,
}

impl Creature {
    pub const LEN: usize = Progress::LEN + PAYLOAD_LEN;

    /// Stored and transferred form: progress, then the payload of the card.
    pub fn to_bytes(&self) -> Vec<u8> {
        [&self.progress.to_bytes()[..], self.card.payload()].concat()
    }

    /// `None` for a wrong length, an unknown type or impossible progress.
    pub fn from_bytes(mut bytes: &[u8]) -> Option<Self> {
        Some(Self {
            progress: Progress::from_bytes(take(&mut bytes)?)?,
            card: Card::from_payload(bytes)?,
        })
    }

    /// Percent the genes add to each stat, in the order of [`Stat`]. They
    /// come from the card, so every badge computes the same.
    pub fn genes(&self) -> [i32; 4] {
        let [a, b, c, d, ..] = self.card.public_digest();
        [a, b, c, d].map(|byte| i32::from(byte) % (2 * GENE_MAX + 1) - GENE_MAX)
    }

    pub fn stats(&self) -> Stats {
        Stats::new(&self.progress, self.genes())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Damage of a strike.
    pub strike: u32,
    /// Damage a block takes before it is gone.
    pub block: u32,
    /// Damage a charge adds to each of the next strikes.
    pub charge: u32,
    pub hp: u32,
}

impl Stats {
    fn new(progress: &Progress, genes: [i32; 4]) -> Self {
        let stat = |stat: Stat| {
            let i = stat as usize;
            let trained = u32::from(progress.training[i]) * TRAINING_PERCENT;
            let percent = 100u32.saturating_add_signed(genes[i]) + trained;
            (LEVEL_OFFSET + u32::from(progress.level)) * WEIGHTS[i] * percent / 1000
        };
        Self {
            strike: stat(Stat::Strike),
            block: stat(Stat::Block),
            charge: stat(Stat::Charge),
            hp: stat(Stat::Hp),
        }
    }
}

/// One creature in a battle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fighter {
    pub stats: Stats,
    pub hp: u32,
    /// Damage the current block still takes.
    pub shield: u32,
    /// Strikes that still have the bonus of the charge.
    pub charged: u8,
    pub block_uses: u8,
    pub charge_uses: u8,
    block_wait: u8,
    charge_wait: u8,
}

impl Fighter {
    fn new(stats: Stats) -> Self {
        Self {
            stats,
            hp: stats.hp,
            shield: 0,
            charged: 0,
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

    /// Rounds until a move is available again.
    pub fn wait(&self, choice: Move) -> u8 {
        match choice {
            Move::Strike => 0,
            Move::Block => self.block_wait,
            Move::Charge => self.charge_wait,
        }
    }

    fn act(&mut self, choice: Move, target: &mut Self) {
        self.block_wait = self.block_wait.saturating_sub(1);
        self.charge_wait = self.charge_wait.saturating_sub(1);
        match choice {
            Move::Strike => {
                let mut damage = self.stats.strike;
                if self.charged > 0 {
                    self.charged -= 1;
                    damage += self.stats.charge;
                }
                let blocked = damage.min(target.shield);
                target.shield -= blocked;
                target.hp = target.hp.saturating_sub(damage - blocked);
            }
            Move::Block => {
                self.block_uses -= 1;
                self.block_wait = BLOCK_COOLDOWN;
                self.shield = self.stats.block;
            }
            Move::Charge => {
                self.charge_uses -= 1;
                self.charge_wait = CHARGE_COOLDOWN;
                self.charged = CHARGED_STRIKES;
            }
        }
    }
}

/// A battle. Both badges number the sides the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battle {
    pub sides: [Fighter; 2],
    /// Side that acts first in each round, 0 or 1.
    first: usize,
    /// Rounds played.
    pub rounds: u16,
}

impl Battle {
    /// `first` won rock paper scissors, 0 or 1.
    pub fn new(stats: [Stats; 2], first: usize) -> Self {
        Self {
            sides: stats.map(Fighter::new),
            first: first & 1,
            rounds: 0,
        }
    }

    pub fn first(&self) -> usize {
        self.first
    }

    /// Plays a round. `false`, without a change, for a move that is not
    /// available or after the end.
    pub fn play(&mut self, moves: [Move; 2]) -> bool {
        if self.winner().is_some() || !self.sides[0].can(moves[0]) || !self.sides[1].can(moves[1]) {
            return false;
        }
        self.rounds += 1;
        let [a, b] = &mut self.sides;
        if self.first == 0 {
            a.act(moves[0], b);
            if b.hp > 0 {
                b.act(moves[1], a);
            }
        } else {
            b.act(moves[1], a);
            if a.hp > 0 {
                a.act(moves[0], b);
            }
        }
        true
    }

    pub fn winner(&self) -> Option<usize> {
        self.sides.iter().position(|s| s.hp == 0).map(|i| 1 - i)
    }

    /// Move of the practice opponent on `side`, `random` is any number.
    pub fn practice_move(&self, side: usize, random: u32) -> Move {
        let (me, other) = (&self.sides[side], &self.sides[1 - side]);
        let useful = |choice: Move| match choice {
            Move::Strike => true,
            Move::Block => me.shield == 0,
            Move::Charge => me.charged == 0 && other.hp > me.stats.strike,
        };
        let choice = Move::ALL[(random % 3) as usize];
        if me.can(choice) && useful(choice) {
            choice
        } else {
            Move::Strike
        }
    }

    /// Feeds the whole state into a hash.
    pub(crate) fn hash_into(&self, hash: &mut Sha256) {
        hash.update(self.rounds.to_be_bytes());
        hash.update([self.first as u8]);
        for s in &self.sides {
            for number in [s.hp, s.shield] {
                hash.update(number.to_be_bytes());
            }
            hash.update([
                s.charged,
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

    struct Random(u32);

    impl Random {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.0 >> 8
        }
    }

    fn equal(level: u8) -> [Stats; 2] {
        [Stats::new(&Progress::at_level(level), [0; 4]); 2]
    }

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
        let practice = [(6, true), (7, true), (10, false), (1, true), (1, false)];
        assert_eq!(
            practice.map(|(l, w)| practice_xp_gain(l, w)),
            [3, 4, 3, 1, 0]
        );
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
    fn a_training_point_every_ten_levels() {
        let mut p = Progress::at_level(29);
        let before = Stats::new(&p, [0; 4]);
        assert!(p.train(Stat::Hp) && p.train(Stat::Hp) && !p.train(Stat::Strike));
        assert_eq!(p.training(), [0, 0, 0, 2]);
        let after = Stats::new(&p, [0; 4]);
        assert_eq!((before.hp, after.hp), (218, 231));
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
        let p = Progress::from_bytes([42, 7, 1, 2, 0, 1]).unwrap();
        assert_eq!(Progress::from_bytes(p.to_bytes()), Some(p));
    }

    #[test]
    fn genes_belong_to_the_card() {
        let creature = |id| Creature {
            card: sample::card(id, 1),
            progress: Progress::at_level(50),
        };
        assert_eq!(creature(1).stats(), creature(1).stats());
        assert_ne!(creature(1).genes(), creature(2).genes());
        for id in 0..50 {
            let genes = creature(id).genes();
            assert!(genes.iter().all(|g| g.abs() <= GENE_MAX), "{:?}", genes);
        }
    }

    #[test]
    fn moves_do_what_the_rules_say() {
        // Level 10: strike 20, block 24, charge 16, HP 112.
        let mut b = Battle::new(equal(10), 0);
        assert!(b.play([Move::Charge, Move::Block]));
        assert_eq!((b.sides[0].charged, b.sides[1].shield), (2, 24));
        // A charged strike of 36 meets a block of 24.
        assert!(b.play([Move::Strike, Move::Strike]));
        assert_eq!(
            (b.sides[1].hp, b.sides[1].shield, b.sides[0].hp),
            (100, 0, 92)
        );
        assert!(b.play([Move::Strike, Move::Strike]));
        assert!(b.play([Move::Strike, Move::Strike]));
        assert_eq!(b.sides[1].hp, 100 - 36 - 20);
        assert_eq!(b.rounds, 4);
    }

    #[test]
    fn cooldowns_and_uses() {
        let strong = Stats {
            hp: u32::MAX,
            ..equal(1)[0]
        };
        for (choice, cooldown, uses) in
            [(Move::Block, 1, BLOCK_USES), (Move::Charge, 2, CHARGE_USES)]
        {
            let mut b = Battle::new([strong; 2], 0);
            for _ in 0..uses {
                assert!(b.play([choice, Move::Strike]));
                for _ in 0..cooldown {
                    let before = b.clone();
                    assert!(!b.play([choice, Move::Strike]));
                    assert_eq!(b, before);
                    assert!(b.play([Move::Strike; 2]));
                }
            }
            assert!(!b.sides[0].can(choice) && b.sides[0].can(Move::Strike));
        }
    }

    #[test]
    fn the_first_side_wins_a_tie_and_the_battle_stops() {
        for first in [0, 1] {
            let mut b = Battle::new(equal(7), first);
            while b.play([Move::Strike; 2]) {}
            assert_eq!((b.winner(), b.rounds), (Some(first), 6));
            assert!(b.sides[first].hp > 0);
        }
    }

    #[test]
    fn the_engine_is_symmetric() {
        let mut random = Random(5);
        let [a, _] = equal(20);
        let [b, _] = equal(22);
        for first in [0, 1] {
            let mut one = Battle::new([a, b], first);
            let mut two = Battle::new([b, a], 1 - first);
            while one.winner().is_none() {
                let moves = [0, 1].map(|side| one.practice_move(side, random.next()));
                assert!(one.play(moves) && two.play([moves[1], moves[0]]));
                assert_eq!([one.sides[0], one.sides[1]], [two.sides[1], two.sides[0]]);
            }
        }
    }

    /// Rounds of a battle and whether the first side won.
    fn simulate(
        level: u8,
        random: &mut Random,
        pick: fn(&Battle, usize, u32) -> Move,
    ) -> (u16, bool) {
        let stats = [0; 2].map(|_| {
            let genes = [0; 4].map(|_| (random.next() % 21) as i32 - GENE_MAX);
            Stats::new(&Progress::at_level(level), genes)
        });
        let mut battle = Battle::new(stats, 0);
        while battle.winner().is_none() {
            let moves = [0, 1].map(|side| pick(&battle, side, random.next()));
            assert!(battle.play(moves));
        }
        (battle.rounds, battle.winner() == Some(0))
    }

    #[test]
    fn equal_creatures_fight_six_to_twelve_rounds() {
        const BATTLES: u32 = 200;
        let mut random = Random(1);
        let (mut shortest, mut longest, mut total, mut first_wins) = (u16::MAX, 0, 0, 0);
        let mut inside = 0;
        for level in 1..=LEVEL_MAX {
            let mut sum = 0;
            for _ in 0..BATTLES {
                let (rounds, first) = simulate(level, &mut random, Battle::practice_move);
                shortest = shortest.min(rounds);
                longest = longest.max(rounds);
                inside += u32::from((6..=12).contains(&rounds));
                sum += u32::from(rounds);
                first_wins += u32::from(first);
            }
            assert!(
                (6 * BATTLES..=12 * BATTLES).contains(&sum),
                "level {}",
                level
            );
            total += sum;
        }
        let battles = BATTLES * u32::from(LEVEL_MAX);
        println!(
            "rounds {} to {}, mean {}.{:02}, {} % in 6..=12, first side wins {} %",
            shortest,
            longest,
            total / battles,
            total * 100 / battles % 100,
            inside * 100 / battles,
            first_wins * 100 / battles
        );
        assert!(inside * 100 / battles >= 90);
    }

    /// Both sides avoid damage as long as the rules let them.
    #[test]
    fn stalling_ends() {
        let stall = |battle: &Battle, side: usize, _: u32| {
            [Move::Block, Move::Charge, Move::Strike]
                .into_iter()
                .find(|m| battle.sides[side].can(*m))
                .unwrap()
        };
        for level in 1..=LEVEL_MAX {
            let (rounds, _) = simulate(level, &mut Random(level.into()), stall);
            assert!(rounds <= 25, "{} rounds", rounds);
        }
    }
}
