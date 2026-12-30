//! \file
//! \brief The daily battle: once a day each creature may meet one that the badge
//!        plays. Pure, host-testable.

use crate::card::Card;
use crate::genes::Random;
use crate::rules::{Battle, Creature, Dice, Hand, Move, Progress};
use crate::show::Facts;

/// Largest difference between the levels of the two sides.
const LEVEL_SPREAD: i32 = 2;
const DAY_S: i64 = 86_400;

/// Local day in days since 1970, `None` while the clock is not set. `unix` is 0
/// then.
pub fn local_day(unix: i64, offset_s: i32) -> Option<u16> {
    let day = (unix + i64::from(offset_s)).div_euclid(DAY_S);
    u16::try_from(day).ok().filter(|_| unix > 0)
}

/// Where an opponent comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// The own journal.
    Journal,
    /// The site of the makers.
    Site,
    /// The plugin.
    Base,
}

pub struct Daily {
    pub mine: Creature,
    pub theirs: Creature,
    pub from: From,
    /// `None` until rock paper scissors is decided. Side 0 is the own one.
    pub battle: Option<Battle>,
    /// Own and other hand of the last throw.
    pub hands: Option<[u8; 2]>,
    throws: u8,
    random: Random,
}

impl Daily {
    /// `seed` is any number. Only the journal has the secret text that makes the
    /// genes; the others get random ones.
    pub fn new(mine: Creature, opponent: Card, from: From, seed: u32) -> Self {
        let mut random = Random::new(seed);
        let spread = random.range(-LEVEL_SPREAD, LEVEL_SPREAD + 1);
        let level = i32::from(mine.progress.level()) + spread;
        let mut theirs = Creature::fresh(opponent, 1);
        // At most the highest level and the spread; `at_level` clamps it.
        theirs.progress = Progress::at_level(level.max(1) as u8);
        if from != From::Journal {
            theirs.genes = crate::genes::roll(&seed.to_le_bytes());
        }
        Self {
            mine,
            theirs,
            from,
            battle: None,
            hands: None,
            throws: 0,
            random,
        }
    }

    /// Plays the hand or move `choice` and what the opponent does before the next
    /// choice. `false` for one that is not available.
    pub fn choose(&mut self, choice: u8) -> bool {
        let index = usize::from(choice);
        match &mut self.battle {
            Some(battle) => {
                let dice = Dice::roll(&mut self.random);
                let own = Move::ALL.get(index);
                if !own.is_some_and(|own| battle.play_dice(*own, dice)) {
                    return false;
                }
            }
            None => {
                let Some(own) = Hand::ALL.get(index) else {
                    return false;
                };
                let other = Hand::ALL[self.random.range(0, 3) as usize];
                self.hands = Some([choice, other as u8]);
                self.throws = self.throws.wrapping_add(1);
                if *own != other {
                    let first = usize::from(other.beats(*own));
                    self.battle = Some(Battle::new([&self.mine, &self.theirs], first));
                }
            }
        }
        if self.battle.as_ref().is_some_and(|b| b.mover() == 1) {
            self.play_computed();
        }
        true
    }

    /// Plays the move the badge picks for the side whose turn it is.
    fn play_computed(&mut self) {
        if let Some(battle) = &mut self.battle {
            let choice = battle.computed_move(&mut self.random);
            battle.play_dice(choice, Dice::roll(&mut self.random));
        }
    }

    /// Plays the whole battle for both sides.
    pub fn finish(&mut self) {
        while self.battle.is_none() {
            let hand = self.random.range(0, 3) as u8;
            self.choose(hand);
        }
        while self.won().is_none() {
            self.play_computed();
        }
    }

    pub fn facts(&self) -> Facts<'_> {
        Facts {
            mine: &self.mine,
            theirs: Some(&self.theirs),
            throws: self.throws,
            hands: self.hands,
            battle: self.battle.as_ref(),
            side: 0,
        }
    }

    /// Whether the own side won, `None` before the end.
    pub fn won(&self) -> Option<bool> {
        self.battle.as_ref()?.winner().map(|side| side == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample::card;

    fn daily(level: u8, seed: u32) -> Daily {
        let mine = Creature {
            progress: Progress::at_level(level),
            ..Creature::fresh(card(1, 1), 1)
        };
        let from = [From::Journal, From::Site][seed as usize % 2];
        Daily::new(mine, card(2, 1), from, seed)
    }

    #[test]
    fn days_change_at_local_midnight() {
        const NOON: i64 = 1_798_545_600;
        let day = local_day(NOON, 0).unwrap();
        assert_eq!(i64::from(day) * DAY_S, NOON - DAY_S / 2);
        assert_eq!(local_day(NOON + DAY_S / 2 - 1, 0), Some(day));
        assert_eq!(local_day(NOON + DAY_S / 2 - 1, 3600), Some(day + 1));
        assert_eq!(local_day(NOON - DAY_S / 2, -3600), Some(day - 1));
        assert_eq!(local_day(0, 3600), None);
        assert_eq!(local_day(i64::MAX / 2, 0), None);
    }

    #[test]
    fn the_opponent_has_a_level_near_the_own() {
        for (level, range) in [(1, 1..=3), (50, 48..=52), (100, 98..=100)] {
            let mut seen = [false; 101];
            for seed in 0..200 {
                let opponent = daily(level, seed).theirs;
                assert!(range.contains(&opponent.progress.level()));
                assert_eq!(opponent.progress.training(), [0; 4]);
                seen[usize::from(opponent.progress.level())] = true;
            }
            assert_eq!(seen.iter().filter(|s| **s).count(), range.count());
        }
        // Without a secret text the genes differ from battle to battle.
        assert_ne!(daily(5, 1).theirs.genes, daily(5, 3).theirs.genes);
        assert_eq!(daily(5, 2).theirs.genes, daily(5, 4).theirs.genes);
    }

    #[test]
    fn a_battle_runs_to_its_end() {
        for seed in 0..50 {
            let mut d = daily(10, seed);
            assert!(!d.choose(3));
            while d.battle.is_none() {
                assert!(d.choose(Hand::Rock as u8));
            }
            let first_turn = d.battle.as_ref().unwrap().turn;
            assert!(first_turn <= 1);
            assert!(d.choose(Move::Block as u8));
            let before = d.battle.clone();
            assert!(!d.choose(Move::Block as u8) && !d.choose(3));
            assert_eq!(d.battle, before);
            while d.won().is_none() {
                assert_eq!(d.battle.as_ref().unwrap().mover(), 0);
                assert!(d.choose(Move::Strike as u8));
            }
            assert!(!d.choose(Move::Strike as u8));
        }
    }

    #[test]
    fn the_badge_can_play_both_sides() {
        let mut wins = 0;
        for seed in 0..200 {
            let mut d = daily(30, seed);
            d.finish();
            wins += i32::from(d.won().unwrap());
        }
        assert!((60..140).contains(&wins), "{}", wins);
    }
}
