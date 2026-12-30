//! \file
//! \brief The order in which a battle is shown: one thing at a time, each with a
//!        few pictures. The battle itself may be ahead of it. Pure, host-testable.

use crate::rules::{Battle, Creature, Move, Played, Stat};
use alloc::collections::VecDeque;

/// Times of the pictures of a beat.
const MEET_MS: &[u64] = &[900, 1700];
const GO_MS: &[u64] = &[1600];
const TYPE_MS: &[u64] = &[2400];
const THROW_MS: &[u64] = &[900, 1700];
const DECIDED_MS: &[u64] = &[900, 1700, 1700];
const USE_MS: &[u64] = &[1400];
const HIT_MS: &[u64] = &[800, 1700];
const RAISE_MS: &[u64] = &[2000];
const FAINT_MS: &[u64] = &[900, 1700];
/// Percent of these times in a battle the user only watches.
const WATCH_PERCENT: u64 = 65;

/// One thing that is told. `own` is the side of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    /// The other creature appears.
    Meet,
    /// The own creature appears.
    Go,
    /// The type of a creature is the better one.
    Type {
        own: bool,
    },
    /// Own and other hand.
    Throw([u8; 2]),
    /// A creature begins its move.
    Use {
        own: bool,
        choice: Move,
    },
    /// What the move did; `blocked` is the damage the shield took.
    Effect {
        own: bool,
        played: Played,
        blocked: u16,
    },
    Faint {
        own: bool,
    },
}

impl Beat {
    fn times(self) -> &'static [u64] {
        match self {
            Self::Meet => MEET_MS,
            Self::Go => GO_MS,
            Self::Type { .. } => TYPE_MS,
            Self::Throw([own, other]) if own == other => THROW_MS,
            Self::Throw(_) => DECIDED_MS,
            Self::Use { .. } => USE_MS,
            Self::Effect { played, .. } if played.choice == Move::Strike => HIT_MS,
            Self::Effect { .. } => RAISE_MS,
            Self::Faint { .. } => FAINT_MS,
        }
    }
}

/// What is known about a battle.
pub struct Facts<'a> {
    pub mine: &'a Creature,
    pub theirs: Option<&'a Creature>,
    /// Throws so far, and own and other hand of the last one.
    pub throws: u8,
    pub hands: Option<[u8; 2]>,
    pub battle: Option<&'a Battle>,
    /// Own side in `battle`.
    pub side: usize,
}

pub struct Show {
    beats: VecDeque<Beat>,
    /// Picture of the first beat, and the uptime at which the next one follows.
    picture: usize,
    until_ms: u64,
    percent: u64,
    has_met: bool,
    throws: u8,
    /// The battle after all beats, and as the page shows it.
    ahead: Option<Battle>,
    shown: Option<Battle>,
}

impl Show {
    pub const fn new(is_watching: bool) -> Self {
        Self {
            beats: VecDeque::new(),
            picture: 0,
            until_ms: 0,
            percent: if is_watching { WATCH_PERCENT } else { 100 },
            has_met: false,
            throws: 0,
            ahead: None,
            shown: None,
        }
    }

    /// The beat of the page and the number of its picture, `None` once all is told.
    pub fn now(&self) -> Option<(Beat, usize)> {
        Some((*self.beats.front()?, self.picture))
    }

    pub fn is_playing(&self) -> bool {
        !self.beats.is_empty()
    }

    /// Whether the own creature has not appeared yet.
    pub fn is_own_hidden(&self) -> bool {
        self.beats.front() == Some(&Beat::Meet)
    }

    /// The battle as far as it was told.
    pub fn battle(&self) -> Option<&Battle> {
        self.shown.as_ref()
    }

    /// Adds what happened since the last call.
    pub fn update(&mut self, facts: &Facts, now: u64) {
        let was_playing = self.is_playing();
        let Some(theirs) = facts.theirs else {
            return;
        };
        if !self.has_met {
            self.has_met = true;
            self.beats.extend([Beat::Meet, Beat::Go]);
            for (own, a, b) in [(true, facts.mine, theirs), (false, theirs, facts.mine)] {
                if [Stat::Strike, Stat::Block]
                    .iter()
                    .any(|s| a.type_bonus(*s, b) > 0)
                {
                    self.beats.push_back(Beat::Type { own });
                }
            }
        }
        if let Some(hands) = facts.hands.filter(|_| facts.throws != self.throws) {
            self.throws = facts.throws;
            self.beats.push_back(Beat::Throw(hands));
        }
        if let Some(battle) = facts.battle {
            self.follow(battle, facts, theirs);
        }
        if !was_playing && self.is_playing() {
            self.begin(now);
        }
    }

    fn follow(&mut self, battle: &Battle, facts: &Facts, theirs: &Creature) {
        let ahead = self.ahead.get_or_insert_with(|| {
            let sides = match facts.side {
                0 => [facts.mine, theirs],
                _ => [theirs, facts.mine],
            };
            let start = Battle::new(sides, battle.first());
            self.shown = Some(start.clone());
            start
        });
        for played in battle.log.iter().skip(ahead.log.len()) {
            let mover = ahead.mover();
            let own = mover == facts.side;
            let shield = ahead.sides[1 - mover].shield;
            ahead.play(played.choice, played.strike);
            self.beats.extend([
                Beat::Use {
                    own,
                    choice: played.choice,
                },
                Beat::Effect {
                    own,
                    played: *played,
                    blocked: shield.min(played.strike.damage),
                },
            ]);
            if ahead.winner().is_some() {
                self.beats.push_back(Beat::Faint { own: !own });
            }
        }
    }

    /// Goes on when it is time. `true` when the page changed.
    pub fn tick(&mut self, now: u64) -> bool {
        if !self.is_playing() || now < self.until_ms {
            return false;
        }
        self.step(now);
        true
    }

    /// Ends the first beat.
    pub fn skip(&mut self, now: u64) {
        while self.is_playing() && !self.step(now) {}
    }

    pub fn skip_all(&mut self, now: u64) {
        while self.is_playing() {
            self.skip(now);
        }
    }

    /// Shows the next picture. `true` when it is that of another beat.
    fn step(&mut self, now: u64) -> bool {
        let pictures = self.beats.front().map_or(0, |beat| beat.times().len());
        self.picture += 1;
        let is_next = self.picture >= pictures;
        if is_next {
            self.beats.pop_front();
            self.picture = 0;
        }
        self.begin(now);
        is_next
    }

    /// Starts the time of a picture. The last one of an effect shows the new values.
    fn begin(&mut self, now: u64) {
        let Some(beat) = self.beats.front() else {
            return;
        };
        let times = beat.times();
        self.until_ms = now + times[self.picture] * self.percent / 100;
        if let (Beat::Effect { played, .. }, Some(shown)) = (beat, &mut self.shown) {
            if self.picture + 1 == times.len() {
                shown.play(played.choice, played.strike);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample::card;
    use crate::daily::{Daily, From};
    use crate::rules::{Hand, Progress};

    fn daily(seed: u32) -> Daily {
        let mine = Creature {
            progress: Progress::at_level(10),
            ..Creature::fresh(card(1, 1), 1)
        };
        Daily::new(mine, card(2, 1), From::Journal, seed)
    }

    fn update(show: &mut Show, daily: &Daily) {
        show.update(&daily.facts(), 0);
    }

    /// The beats that are left, one by one.
    fn told(show: &mut Show) -> Vec<Beat> {
        let mut beats = Vec::new();
        while let Some((beat, _)) = show.now() {
            beats.push(beat);
            show.skip(0);
        }
        beats
    }

    #[test]
    fn a_battle_opens_with_the_creatures_and_the_throw() {
        for seed in 0..50 {
            let mut d = daily(seed);
            let mut show = Show::new(false);
            update(&mut show, &d);
            assert_eq!(told(&mut show)[..2], [Beat::Meet, Beat::Go]);
            update(&mut show, &d);
            assert!(!show.is_playing());
            // The same hands again are one more throw.
            while d.battle.is_none() {
                assert!(d.choose(Hand::Rock as u8));
                update(&mut show, &d);
                let beats = told(&mut show);
                assert_eq!(beats[0], Beat::Throw(d.hands.unwrap()));
                let opens = d.battle.as_ref().is_some_and(|b| b.first() == 1);
                assert_eq!(beats.len(), if opens { 3 } else { 1 });
                assert_eq!(show.battle(), d.battle.as_ref());
            }
        }
    }

    #[test]
    fn each_move_is_told_before_its_effect() {
        let mut d = daily(3);
        d.finish();
        let mut show = Show::new(true);
        update(&mut show, &d);
        let mut now = 0;
        let mut hits = 0;
        while let Some((beat, picture)) = show.now() {
            let before = show.battle().unwrap().clone();
            let has_effect = matches!(beat, Beat::Effect { .. });
            now += 10_000;
            assert!(show.tick(now) && !show.tick(now));
            let turns = show.battle().unwrap().log.len() - before.log.len();
            // The values change inside or at the start of an effect only.
            let in_effect = matches!(show.now(), Some((Beat::Effect { .. }, _)));
            assert!(turns == 0 || in_effect);
            hits += usize::from(has_effect && picture == 0);
        }
        let battle = d.battle.as_ref();
        assert_eq!(show.battle(), battle);
        assert_eq!(hits, battle.unwrap().log.len());
    }

    #[test]
    fn a_skipped_battle_ends_like_the_real_one() {
        for seed in 0..50 {
            let mut d = daily(seed);
            d.finish();
            let mut show = Show::new(false);
            update(&mut show, &d);
            let last = *show.beats.back().unwrap();
            assert_eq!(
                last,
                Beat::Faint {
                    own: !d.won().unwrap()
                }
            );
            show.skip_all(0);
            assert_eq!(show.battle(), d.battle.as_ref());
            assert_eq!(show.now(), None);
        }
    }
}
