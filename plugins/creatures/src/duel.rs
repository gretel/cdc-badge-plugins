//! \file
//! \brief Battle between two badges: messages and state machine. Pure,
//!        host-testable.
//!
//! The badges take turns (`channel`), and so do the creatures. A message ends with
//! the hash of a secret of its sender, and the next message of the same badge opens
//! it. The secrets do two things:
//!
//! - In rock paper scissors the leader hides its hand in the hash, the follower
//!   sends its hand openly, and the leader opens the hash.
//! - The dice of a move come from the secret that the message with the move opens
//!   and the one that the answer opens. Each was fixed before its badge saw the
//!   other one, so nobody can choose or foresee the dice.
//!
//! A move therefore counts once the answer came. Each message carries a digest of
//! all that counted before it. The creatures travel without the secret text of
//! their cards.

use crate::channel::{
    open, sha256, tag, Channel, Conversation, Error, Hash, Incoming, Reason, Received, Session,
    Tag, ANSWER, HELLO,
};
use crate::genes::Random;
use crate::rules::{take, Battle, Creature, Dice, Hand, Move};
use crate::show::Facts;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

/// First field of a HELLO for a battle; the creature follows. The answer has the
/// creature only.
const MODE: u8 = 0;
/// Digest, flags, then what the flags announce, in their order: a secret, a hand or
/// move, a hash.
const TURN: u8 = 3;

const HAS_SECRET: u8 = 1;
const HAS_CHOICE: u8 = 2;
const HAS_HASH: u8 = 4;

type Nonce = [u8; 16];

/// What the app has to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Wait for the other badge.
    Wait,
    /// Ask for rock, paper or scissors, then [`Duel::choose_hand`].
    Hand,
    /// Ask for a move, then [`Duel::choose_move`].
    Move,
    Over {
        won: bool,
    },
    Aborted(Reason),
}

/// First message of a battle, for the badge that gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub creature: Creature,
    session: Session,
    digest: Hash,
}

impl Hello {
    /// `Ok(None)` for the first message of a trade.
    pub fn parse(message: &[u8]) -> Result<Option<Self>, Error> {
        let (HELLO, session, mut body) = open(message)? else {
            return Err(Error::Unexpected);
        };
        let [0, 0, mode] = take(&mut body).ok_or(Error::Unexpected)? else {
            return Err(Error::Unexpected);
        };
        if mode != MODE {
            return Ok(None);
        }
        Ok(Some(Self {
            creature: Creature::from_bytes(body).ok_or(Error::Unexpected)?,
            session,
            digest: sha256(&[message]),
        }))
    }
}

/// The creature as the other badge gets it.
fn public(creature: &Creature) -> Vec<u8> {
    Creature {
        card: creature.card.without_secret(),
        ..creature.clone()
    }
    .to_bytes()
}

/// What a hash hides: a nonce, and the hand of the leader or 0.
#[derive(Clone, Copy)]
struct Secret {
    hand: u8,
    nonce: Nonce,
}

impl Secret {
    /// `number` is that of the message with the hash.
    fn hash(&self, session: &Session, number: u16) -> Hash {
        sha256(&[session, &number.to_be_bytes(), &[self.hand], &self.nonce])
    }
}

/// Fields of a TURN.
struct Fields {
    digest: Tag,
    secret: Option<Secret>,
    choice: Option<u8>,
    hash: Option<Hash>,
}

impl Fields {
    fn parse(mut body: &[u8]) -> Option<Self> {
        let body = &mut body;
        let mut fields = Self {
            digest: take(body)?,
            secret: None,
            choice: None,
            hash: None,
        };
        let [flags] = take(body)?;
        if flags & HAS_SECRET != 0 {
            let [hand] = take(body)?;
            let nonce = take(body)?;
            fields.secret = Some(Secret { hand, nonce });
        }
        if flags & HAS_CHOICE != 0 {
            let [choice] = take(body)?;
            fields.choice = Some(choice);
        }
        if flags & HAS_HASH != 0 {
            fields.hash = Some(take(body)?);
        }
        body.is_empty().then_some(fields)
    }
}

/// An own move that waits for its dice, and the nonce that was opened with it.
struct Pending {
    choice: Move,
    nonce: Nonce,
}

pub struct Duel {
    channel: Channel,
    /// Source of the nonces, secret.
    seed: Hash,
    mine: Creature,
    theirs: Option<Creature>,
    /// Hash over all that counted.
    digest: Hash,
    /// `None` before rock paper scissors is decided.
    battle: Option<Battle>,
    /// The secret behind the hash of the own last message.
    secret: Option<Secret>,
    /// The hash in the last message of the other side.
    hash: Option<Hash>,
    pending: Option<Pending>,
    /// Hands of leader and follower in the last throw.
    hands: Option<[u8; 2]>,
    throws: u8,
    /// On the follower: its hand of this throw.
    hand: Option<Hand>,
    step: Step,
}

impl Duel {
    fn new(channel: Channel, mine: Creature, seed: Hash) -> Self {
        Self {
            channel,
            seed,
            mine,
            theirs: None,
            digest: Hash::default(),
            battle: None,
            secret: None,
            hash: None,
            pending: None,
            hands: None,
            throws: 0,
            hand: None,
            step: Step::Wait,
        }
    }

    /// Starts a battle as the leader. `seed` is fresh random data.
    pub fn start(mine: Creature, seed: Hash) -> Self {
        let mut duel = Self::new(Channel::lead(&seed), mine, seed);
        duel.channel.send(HELLO, &[&[MODE], &public(&duel.mine)]);
        duel.digest = sha256(&[duel.channel.outgoing().unwrap_or_default()]);
        duel
    }

    /// Joins a battle as the follower. `seed` is fresh random data.
    pub fn join(hello: Hello, mine: Creature, seed: Hash) -> Self {
        let mut duel = Self::new(Channel::follow(hello.session), mine, seed);
        duel.channel.send(ANSWER, &[&public(&duel.mine)]);
        let answer = duel.channel.outgoing().unwrap_or_default();
        duel.digest = sha256(&[&hello.digest, answer]);
        duel.theirs = Some(hello.creature);
        duel
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn mine(&self) -> &Creature {
        &self.mine
    }

    /// Known after the answer.
    pub fn theirs(&self) -> Option<&Creature> {
        self.theirs.as_ref()
    }

    /// `None` until rock paper scissors is decided.
    pub fn battle(&self) -> Option<&Battle> {
        self.battle.as_ref()
    }

    /// Index of the own side in [`Battle::sides`].
    pub fn side(&self) -> usize {
        usize::from(!self.channel.is_leader())
    }

    /// Own and other hand of the last throw.
    pub fn hands(&self) -> Option<[u8; 2]> {
        let [leader, follower] = self.hands?;
        Some(if self.channel.is_leader() {
            [leader, follower]
        } else {
            [follower, leader]
        })
    }

    pub fn facts(&self) -> Facts<'_> {
        Facts {
            mine: &self.mine,
            theirs: self.theirs(),
            throws: self.throws,
            hands: self.hands(),
            battle: self.battle(),
            side: self.side(),
        }
    }

    pub fn choose_hand(&mut self, hand: Hand) -> bool {
        if self.step != Step::Hand {
            return false;
        }
        if self.channel.is_leader() {
            self.send(None, Some(hand as u8));
        } else {
            self.hand = Some(hand);
            self.send(Some(hand as u8), Some(0));
        }
        self.step = Step::Wait;
        true
    }

    /// `false` for a move that is not available.
    pub fn choose_move(&mut self, choice: Move) -> bool {
        let can = |battle: &Battle| battle.sides[self.side()].can(choice);
        self.step == Step::Move && self.battle.as_ref().is_some_and(can) && self.send_move(choice)
    }

    fn send_move(&mut self, choice: Move) -> bool {
        let nonce = self.secret.map(|secret| secret.nonce).unwrap_or_default();
        self.pending = Some(Pending { choice, nonce });
        self.send(Some(choice as u8), Some(0));
        self.step = Step::Wait;
        true
    }

    /// Opens the last secret, adds `choice`, and hides a new secret with `hand`,
    /// unless that is `None`.
    fn send(&mut self, choice: Option<u8>, hand: Option<u8>) {
        let number = self.channel.number();
        let mut flags = 0;
        let mut fields = Vec::new();
        if let Some(Secret { hand, nonce }) = self.secret.take() {
            flags |= HAS_SECRET;
            fields.push(hand);
            fields.extend(nonce);
        }
        if let Some(choice) = choice {
            flags |= HAS_CHOICE;
            fields.push(choice);
        }
        if let Some(hand) = hand {
            let mut nonce = Nonce::default();
            nonce.copy_from_slice(&sha256(&[&self.seed, &number.to_be_bytes()])[..16]);
            let secret = Secret { hand, nonce };
            flags |= HAS_HASH;
            fields.extend(secret.hash(self.channel.session(), number));
            self.secret = Some(secret);
        }
        self.channel
            .send(TURN, &[&tag(&self.digest), &[flags], &fields]);
    }

    /// `number` is that of the message with the fields.
    fn turn(&mut self, number: u16, fields: Fields) -> Result<(), Reason> {
        let opened = match (self.hash.take(), fields.secret) {
            (None, None) => None,
            (Some(hash), Some(secret))
                if secret.hash(self.channel.session(), number.saturating_sub(2)) == hash =>
            {
                Some(secret)
            }
            _ => return Err(Reason::Cheat),
        };
        if let (Some(own), Some(opened)) = (self.hand.take(), opened) {
            self.throw([opened.hand, own as u8])?;
        }
        if let (Some(own), Some(opened)) = (self.pending.take(), opened) {
            self.play(own.choice, [own.nonce, opened.nonce])?;
        }
        if fields.digest != tag(&self.digest) {
            return Err(Reason::Desync);
        }
        if let Step::Over { .. } = self.step {
            return Ok(());
        }
        self.hash = Some(fields.hash.ok_or(Reason::Cheat)?);
        match (self.battle.is_some(), fields.choice) {
            (true, choice) => self.next_move(choice, opened),
            (false, Some(hand)) => self.on_hand(hand),
            (false, None) if !self.channel.is_leader() => {
                self.step = Step::Hand;
                Ok(())
            }
            _ => Err(Reason::Cheat),
        }
    }

    /// Leader: the follower threw.
    fn on_hand(&mut self, theirs: u8) -> Result<(), Reason> {
        let own = self.secret.filter(|_| self.channel.is_leader());
        self.throw([own.ok_or(Reason::Cheat)?.hand, theirs])?;
        match &self.battle {
            None => self.step = Step::Hand,
            Some(battle) if battle.mover() == self.side() => self.step = Step::Move,
            // Opens the hand and leaves the first move to the other side.
            Some(_) => self.send(None, Some(0)),
        }
        Ok(())
    }

    /// Plays the move of the other side, if it is its turn, and goes on with the
    /// own one.
    fn next_move(&mut self, choice: Option<u8>, opened: Option<Secret>) -> Result<(), Reason> {
        let battle = self.battle.as_ref().ok_or(Reason::Desync)?;
        match (battle.mover() == self.side(), choice, opened, self.secret) {
            (true, None, _, _) => {}
            (false, Some(choice), Some(opened), Some(own)) => {
                let choice = *Move::ALL.get(usize::from(choice)).ok_or(Reason::Cheat)?;
                self.play(choice, [opened.nonce, own.nonce])?;
            }
            _ => return Err(Reason::Cheat),
        }
        if let Step::Over { .. } = self.step {
            // The other side needs the secret for the dice of its last move.
            self.send(None, None);
        } else {
            self.step = Step::Move;
        }
        Ok(())
    }

    /// Decides who opens the battle; a tie decides nothing. The hands are those of
    /// leader and follower.
    fn throw(&mut self, hands: [u8; 2]) -> Result<(), Reason> {
        let [Some(leader), Some(follower)] = hands.map(|h| Hand::ALL.get(usize::from(h))) else {
            return Err(Reason::Cheat);
        };
        if leader != follower {
            let theirs = self.theirs.as_ref().ok_or(Reason::Desync)?;
            let creatures = if self.channel.is_leader() {
                [&self.mine, theirs]
            } else {
                [theirs, &self.mine]
            };
            let first = usize::from(follower.beats(*leader));
            self.battle = Some(Battle::new(creatures, first));
        }
        self.hands = Some(hands);
        self.throws = self.throws.wrapping_add(1);
        self.count(&hands);
        Ok(())
    }

    /// Plays a move with the dice of the nonces of its side and the other one.
    fn play(&mut self, choice: Move, [own, other]: [Nonce; 2]) -> Result<(), Reason> {
        let [a, b, c, d, ..] = sha256(&[self.channel.session(), &own, &other]);
        let dice = Dice::roll(&mut Random::new(u32::from_be_bytes([a, b, c, d])));
        let battle = self.battle.as_mut().ok_or(Reason::Desync)?;
        if !battle.play_dice(choice, dice) {
            return Err(Reason::Cheat);
        }
        if let Some(winner) = battle.winner() {
            let won = winner == self.side();
            self.step = Step::Over { won };
        }
        self.count(&[choice as u8]);
        Ok(())
    }

    /// Adds what happened to the digest.
    fn count(&mut self, choices: &[u8]) {
        let mut hash = Sha256::new();
        hash.update(self.digest);
        hash.update(choices);
        if let Some(battle) = &self.battle {
            battle.hash_into(&mut hash);
        }
        self.digest = hash.finalize().into();
    }
}

impl Conversation for Duel {
    fn channel(&self) -> &Channel {
        &self.channel
    }

    fn is_finished(&self) -> bool {
        matches!(self.step, Step::Over { .. } | Step::Aborted(_))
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
        if self.is_finished() {
            return Err(Error::Unexpected);
        }
        match (kind, &self.theirs) {
            (ANSWER, None) => {
                self.theirs = Some(Creature::from_bytes(body).ok_or(Error::Unexpected)?);
                self.digest = sha256(&[&self.digest, bytes]);
                self.channel.advance();
                self.step = Step::Hand;
            }
            (TURN, Some(_)) => {
                let fields = Fields::parse(body).ok_or(Error::Unexpected)?;
                let number = self.channel.number();
                self.channel.advance();
                if let Err(reason) = self.turn(number, fields) {
                    self.step = Step::Wait;
                    self.abort(reason);
                }
            }
            _ => return Err(Error::Unexpected),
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
        let expired = self.channel.is_expired(now_ms, self.step == Step::Wait);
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
    use crate::channel::{refuse, ABORT, TIMEOUT_MS, VERSION};
    use crate::rules::Progress;

    fn creature(id: u16, level: u8) -> Creature {
        Creature {
            progress: Progress::at_level(level),
            ..Creature::fresh(card(id, id as u8), id.into())
        }
    }

    fn joined(leader: &Duel, seed: u8) -> Duel {
        let hello = Hello::parse(leader.channel.outgoing().unwrap());
        let hello = hello.unwrap().unwrap();
        assert_eq!(hello.creature.stats(), leader.mine().stats());
        Duel::join(hello, creature(2, 12), [seed; 32])
    }

    /// Leader and follower after the answer.
    fn pair(seed: u8) -> [Duel; 2] {
        let leader = Duel::start(creature(1, 10), [seed; 32]);
        let follower = joined(&leader, seed ^ 0x80);
        let mut duels = [leader, follower];
        deliver(&mut duels, 1);
        duels
    }

    /// Throws once and returns whether that decided.
    fn throw(duels: &mut [Duel; 2], hands: [Hand; 2]) -> bool {
        for (side, hand) in hands.into_iter().enumerate() {
            assert_eq!(duels[side].step(), Step::Hand);
            assert!(duels[side].choose_hand(hand));
            deliver(duels, side);
        }
        let [a, b] = hands.map(|hand| hand as u8);
        assert_eq!(duels[0].hands(), Some([a, b]));
        duels[0].battle().is_some()
    }

    /// Battle that the side `first` opens. It is to choose.
    fn in_battle(seed: u8, first: usize) -> [Duel; 2] {
        let mut duels = pair(seed);
        assert!(!throw(&mut duels, [Hand::Rock; 2]));
        deliver_if_due(&mut duels, 0);
        let other = [Hand::Scissors, Hand::Paper][first];
        assert!(throw(&mut duels, [Hand::Rock, other]));
        deliver_if_due(&mut duels, 0);
        assert_eq!(duels[first].step(), Step::Move);
        assert_eq!(duels[1 - first].step(), Step::Wait);
        duels
    }

    fn deliver_if_due(duels: &mut [Duel; 2], from: usize) {
        if duels[from].channel.outgoing().is_some() {
            deliver(duels, from);
        }
    }

    #[test]
    fn battles_end_with_the_same_state() {
        let (mut winners, mut crits, mut strikes) = ([0; 2], 0, 0);
        for seed in 0..100 {
            let mut duels = in_battle(seed, usize::from(seed % 2));
            let mut random = Random::new(seed.into());
            let mut side = usize::from(seed % 2);
            while duels[side].step() == Step::Move {
                let choice = duels[side].battle().unwrap().computed_move(&mut random);
                assert!(duels[side].choose_move(choice));
                assert!(!duels[side].choose_move(choice));
                deliver(&mut duels, side);
                side = 1 - side;
                let mover = *duels[side].battle().unwrap().log.last().unwrap();
                strikes += i32::from(mover.choice == Move::Strike);
                crits += i32::from(mover.strike.crit);
            }
            deliver(&mut duels, side);
            assert_eq!(duels[0].battle(), duels[1].battle());
            assert_eq!(duels[0].digest, duels[1].digest);
            let winner = duels[0].battle().unwrap().winner().unwrap();
            winners[winner] += 1;
            for (side, duel) in duels.iter_mut().enumerate() {
                let won = winner == side;
                assert_eq!((duel.side(), duel.step()), (side, Step::Over { won }));
                duel.abort(Reason::Cancelled);
                assert_eq!(duel.step(), Step::Over { won });
            }
        }
        assert!(winners.iter().all(|w| *w > 10), "{:?}", winners);
        assert!(
            (5..15).contains(&(crits * 100 / strikes)),
            "{crits} {strikes}"
        );
    }

    #[test]
    fn a_battle_does_not_share_the_secret() {
        let duels = pair(1);
        for duel in &duels {
            assert_eq!(duel.theirs().unwrap().card.secret(), "");
        }
        assert_eq!(duels[0].theirs().unwrap().genes, duels[1].mine().genes);
    }

    #[test]
    fn a_changed_secret_or_hand_is_found() {
        for (at, value) in [(21, Hand::Paper as u8), (22, 0)] {
            let mut duels = pair(1);
            assert!(!throw(&mut duels, [Hand::Rock; 2]));
            assert!(duels[0].choose_hand(Hand::Rock));
            // The secret follows version, kind, session, number, digest and flags.
            let mut turn = duels[0].channel.outgoing().unwrap().to_vec();
            assert_eq!(turn[21], Hand::Rock as u8);
            turn[at] = value;
            assert_eq!(duels[1].receive(&turn), Ok(Received::Progress));
            assert_eq!(duels[1].step(), Step::Aborted(Reason::Cheat));
            deliver(&mut duels, 1);
            assert_eq!(duels[0].step(), Step::Aborted(Reason::Cheat));
        }
    }

    #[test]
    fn moves_that_are_not_available_are_refused() {
        let mut duels = in_battle(1, 0);
        assert!(duels[0].choose_move(Move::Block));
        deliver(&mut duels, 0);
        assert!(duels[1].choose_move(Move::Strike));
        deliver(&mut duels, 1);
        assert!(!duels[0].choose_move(Move::Block));
        // A changed badge sends it all the same.
        assert!(duels[0].send_move(Move::Block));
        deliver(&mut duels, 0);
        assert_eq!(duels[1].step(), Step::Aborted(Reason::Cheat));
    }

    #[test]
    fn different_states_are_found() {
        let mut duels = in_battle(1, 0);
        duels[0].battle.as_mut().unwrap().sides[1].hp -= 1;
        assert!(duels[0].choose_move(Move::Strike));
        deliver(&mut duels, 0);
        assert!(duels[1].choose_move(Move::Strike));
        deliver(&mut duels, 1);
        assert_eq!(duels[0].step(), Step::Aborted(Reason::Desync));
    }

    #[test]
    fn silence_ends_the_duel() {
        let mut duels = in_battle(1, 0);
        assert!(!duels[1].tick(1_000) && !duels[1].tick(TIMEOUT_MS + 999));
        assert!(duels[1].tick(TIMEOUT_MS + 1_000));
        deliver(&mut duels, 1);
        assert_eq!(duels[0].step(), Step::Aborted(Reason::Timeout));
        // The own choice has no time limit.
        let mut duels = in_battle(1, 0);
        assert!(!duels[0].tick(0) && !duels[0].tick(u64::MAX));
    }

    #[test]
    fn a_late_message_gets_the_abort_again() {
        let mut leader = Duel::start(creature(1, 10), [1; 32]);
        let mut follower = joined(&leader, 2);
        follower.abort(Reason::Cancelled);
        let hello = leader.channel.outgoing().unwrap().to_vec();
        assert_eq!(follower.receive(&hello), Ok(Received::Repeated));
        let abort = follower.channel.outgoing().unwrap();
        assert_eq!(abort[1], ABORT);
        assert_eq!(leader.receive(abort), Ok(Received::Progress));
        assert_eq!(leader.step(), Step::Aborted(Reason::Cancelled));
    }

    #[test]
    fn other_versions_are_refused() {
        let mut leader = Duel::start(creature(1, 10), [1; 32]);
        let mut hello = leader.channel.outgoing().unwrap().to_vec();
        hello[0] = VERSION + 1;
        assert_eq!(Hello::parse(&hello), Err(Error::Version));
        let mut refusal = refuse(&hello, Reason::Version).unwrap();
        refusal[0] = VERSION + 1;
        assert_eq!(leader.receive(&refusal), Ok(Received::Progress));
        assert_eq!(leader.step(), Step::Aborted(Reason::Version));
        assert_eq!(refuse(&refusal, Reason::Version), None);
        assert_eq!(refuse(&hello[..9], Reason::Version), None);
    }

    #[test]
    fn impossible_creatures_are_refused() {
        let hello = Duel::start(creature(1, 10), [1; 32]);
        let hello = hello.channel.outgoing().unwrap();
        // Number and mode, then level, points, training and genes.
        for (at, value) in [(11, 2), (13, 0), (13, 101), (14, 11), (15, 2), (19, 16)] {
            let mut bad = hello.to_vec();
            bad[at] = value;
            assert_eq!(Hello::parse(&bad), Err(Error::Unexpected), "byte {}", at);
        }
        for len in 0..hello.len() {
            assert_eq!(Hello::parse(&hello[..len]), Err(Error::Unexpected));
        }
    }

    /// Every message, cut or with a changed byte, at every point of a battle.
    #[test]
    fn hostile_messages_never_panic() {
        for turns in 0..5 {
            let play = || {
                let mut duels = in_battle(3, 0);
                for turn in 0..turns {
                    duels[turn % 2].choose_move(Move::Strike);
                    deliver(&mut duels, turn % 2);
                }
                duels[turns % 2].choose_move(Move::Charge);
                duels
            };
            let good = play()[turns % 2].channel.outgoing().unwrap().to_vec();
            for at in 0..good.len() {
                for value in [0, 1, 2, 3, 0x7F, 0xFF] {
                    let mut duels = play();
                    let to = &mut duels[1 - turns % 2];
                    let _ = to.receive(&good[..at]);
                    let mut bad = good.clone();
                    bad[at] = value;
                    let _ = to.receive(&bad);
                    to.choose_move(Move::Strike);
                }
            }
        }
    }
}
