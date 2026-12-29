//! \file
//! \brief A battle against a creature that the badge plays. Pure,
//!        host-testable.

use crate::card::Card;
use crate::rules::{Battle, Creature, Hand, Move, Progress};

/// Largest difference between the levels of the two sides.
const LEVEL_SPREAD: u32 = 2;

pub struct Practice {
    pub mine: Creature,
    pub theirs: Creature,
    /// `None` until rock paper scissors is decided. Side 0 is the own one.
    pub battle: Option<Battle>,
    /// Own and other choice of the last round, as in `Duel::last`.
    pub last: Option<[u8; 2]>,
}

impl Practice {
    /// `random` is any number.
    pub fn new(mine: Creature, opponent: Card, random: u32) -> Self {
        let level = u32::from(mine.progress.level()) + random % (2 * LEVEL_SPREAD + 1);
        // At most LEVEL_MAX + LEVEL_SPREAD; `at_level` clamps it.
        let progress = Progress::at_level(level.saturating_sub(LEVEL_SPREAD) as u8);
        Self {
            mine,
            theirs: Creature {
                card: opponent,
                progress,
            },
            battle: None,
            last: None,
        }
    }

    /// Plays a round with the hand or move `choice`. `false` for one that is
    /// not available.
    pub fn choose(&mut self, choice: u8, random: u32) -> bool {
        let index = usize::from(choice);
        let other = match &mut self.battle {
            Some(battle) => {
                let Some(own) = Move::ALL.get(index) else {
                    return false;
                };
                let other = battle.practice_move(1, random);
                if !battle.play([*own, other]) {
                    return false;
                }
                other as u8
            }
            None => {
                let Some(own) = Hand::ALL.get(index) else {
                    return false;
                };
                let other = Hand::ALL[(random % 3) as usize];
                if *own != other {
                    let first = usize::from(other.beats(*own));
                    let stats = [self.mine.stats(), self.theirs.stats()];
                    self.battle = Some(Battle::new(stats, first));
                }
                other as u8
            }
        };
        self.last = Some([choice, other]);
        true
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

    fn practice(level: u8, random: u32) -> Practice {
        let mine = Creature {
            card: card(1, 1),
            progress: Progress::at_level(level),
        };
        Practice::new(mine, card(2, 2), random)
    }

    #[test]
    fn the_opponent_has_a_level_near_the_own() {
        for (level, expected) in [(1, [1, 1, 1, 2, 3]), (50, [48, 49, 50, 51, 52])] {
            let levels = [0, 1, 2, 3, 4].map(|r| practice(level, r).theirs.progress.level());
            assert_eq!(levels, expected);
        }
        assert_eq!(practice(100, 4).theirs.progress.level(), 100);
    }

    #[test]
    fn a_practice_battle_runs_to_its_end() {
        let mut p = practice(10, 2);
        assert!(!p.choose(3, 0));
        // A tie decides nothing.
        assert!(p.choose(Hand::Rock as u8, Hand::Rock as u32));
        assert!(p.battle.is_none() && p.last == Some([0, 0]));
        assert!(p.choose(Hand::Rock as u8, Hand::Paper as u32));
        assert_eq!(p.battle.as_ref().unwrap().first(), 1);
        assert!(p.choose(Move::Block as u8, 0));
        let before = p.last;
        assert!(!p.choose(Move::Block as u8, 0) && !p.choose(3, 0));
        assert_eq!(p.last, before);
        while p.won().is_none() {
            assert!(p.choose(Move::Strike as u8, 0));
        }
        assert!(!p.choose(Move::Strike as u8, 0));
    }
}
