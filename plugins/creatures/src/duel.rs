//! \file
//! \brief Battle and trade between two badges: messages and state machine,
//!        independent of the transport. Pure, host-testable.
//!
//! The leader starts, the follower answers, then the badges take turns, so
//! each side sends one message for each choice. The app
//! 1. gives every received message to [`Duel::receive`],
//! 2. does what [`Duel::step`] asks for,
//! 3. sends [`Duel::outgoing`] when there is one. The same message can be sent
//!    again; the other side answers a repeated one with its last message.
//!
//! The app checks that all messages come from the same badge.
//!
//! In a battle the leader sends a hash of its choice first, the follower then
//! sends its choice openly, and the leader opens the hash together with the
//! hash of its next choice. Each message carries a digest of all that happened.
//!
//! A trade moves the creatures. No side removes its creature before the other
//! one has stored it:
//!
//! | Message | Sent by  | Receiver                                          |
//! |---------|----------|---------------------------------------------------|
//! | agree   | leader   | asks its user                                     |
//! | agree   | follower | [`Step::Take`]: stores the follower's creature    |
//! | stored  | leader   | [`Step::Swap`]: stores the leader's, removes its own |
//! | stored  | follower | [`Step::Release`]: removes its own                |
//!
//! The creatures of a battle travel without the secret text of their cards.
//!
//! When the link breaks, nothing changed, or one creature is on both badges;
//! none is lost.

use crate::rules::{take, Battle, Creature, Hand, Move};
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

/// Version of the messages and of the battle rules; both badges need the same.
pub const VERSION: u8 = 1;
/// Time to wait for the other badge, whose user has to choose.
pub const TIMEOUT_MS: u64 = 300_000;

/// Every message starts with version, kind and session. The other fields
/// follow as listed, numbers are big-endian. The layout of [`ABORT`] is the
/// same in all versions.
///
/// Mode, creature.
const HELLO: u8 = 1;
/// Creature.
const ANSWER: u8 = 2;
/// From the leader: number, digest, flags, choice and nonce if [`HAS_OPENED`],
/// hash if [`HAS_HASH`].
const TURN: u8 = 3;
/// From the follower: number, digest, choice.
const REPLY: u8 = 4;
/// Number, digest.
const TRADE: u8 = 5;
/// Reason.
const ABORT: u8 = 6;

const HAS_OPENED: u8 = 1;
const HAS_HASH: u8 = 2;

type Session = [u8; 8];
type Tag = [u8; 8];
type Nonce = [u8; 16];
type Hash = [u8; 32];

/// Numbers of the messages of a trade; HELLO is 0.
const TRADE_LEADER_AGREES: u16 = 2;
const TRADE_FOLLOWER_AGREES: u16 = 3;
const TRADE_LEADER_STORED: u16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Battle,
    Trade,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Cancelled = 0,
    /// The badges have different versions of the plugin.
    Version = 1,
    Timeout = 2,
    /// The badges computed different states.
    Desync = 3,
    /// A choice that is not available or does not match its hash.
    Cheat = 4,
    /// Both sides offer the same creature for trade.
    SameCreature = 5,
}

impl Reason {
    fn from_byte(byte: u8) -> Self {
        [
            Self::Version,
            Self::Timeout,
            Self::Desync,
            Self::Cheat,
            Self::SameCreature,
        ]
        .into_iter()
        .find(|r| *r as u8 == byte)
        .unwrap_or(Self::Cancelled)
    }
}

/// What the app has to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Wait for the other badge.
    Wait,
    /// Ask for rock, paper or scissors, then [`Duel::choose_hand`].
    Hand,
    /// Ask for a move, then [`Duel::choose_move`].
    Move,
    /// Show both creatures and ask, then [`Duel::agree`] or [`Duel::abort`].
    Agree,
    /// Store the other creature before sending.
    Take,
    /// Store the other creature and remove the own one before sending. The
    /// trade is complete.
    Swap,
    /// Remove the own creature. The trade is complete.
    Release,
    /// The battle is over.
    Over {
        won: bool,
    },
    Aborted(Reason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Received {
    /// The state changed, see [`Duel::step`].
    Progress,
    /// The other badge missed the last message; send [`Duel::outgoing`], if
    /// any, again.
    Repeated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The other badge has another version of the plugin.
    Version,
    /// Not a message of this duel that is due now. The state is unchanged.
    Unexpected,
}

/// First message of a duel, for the badge that gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub mode: Mode,
    pub creature: Creature,
    session: Session,
    digest: Hash,
}

impl Hello {
    pub fn parse(message: &[u8]) -> Result<Self, Error> {
        let (kind, session, mut body) = open(message)?;
        let mut parsed = || {
            let mode = match take(&mut body)? {
                [0] => Mode::Battle,
                [1] => Mode::Trade,
                _ => return None,
            };
            Some(Self {
                mode,
                creature: Creature::from_bytes(body)?,
                session,
                digest: sha256(&[message]),
            })
        };
        if kind == HELLO { parsed() } else { None }.ok_or(Error::Unexpected)
    }

    /// Answer to a HELLO that is not accepted.
    pub fn refusal(&self, reason: Reason) -> Vec<u8> {
        message(ABORT, &self.session, &[&[reason as u8]])
    }
}

/// Like [`Hello::refusal`], also for a HELLO of another version.
/// `None` for any other message.
pub fn refuse(hello: &[u8], reason: Reason) -> Option<Vec<u8>> {
    let ([_, HELLO], rest) = hello.split_first_chunk()? else {
        return None;
    };
    Some(message(ABORT, rest.first_chunk()?, &[&[reason as u8]]))
}

fn message(kind: u8, session: &Session, fields: &[&[u8]]) -> Vec<u8> {
    [&[VERSION, kind], &session[..], &fields.concat()].concat()
}

/// The creature as the other badge gets it.
fn shared(mode: Mode, creature: &Creature) -> Vec<u8> {
    match mode {
        Mode::Trade => creature.to_bytes(),
        Mode::Battle => Creature {
            card: creature.card.without_secret(),
            progress: creature.progress,
        }
        .to_bytes(),
    }
}

/// Kind, session and body.
fn open(mut message: &[u8]) -> Result<(u8, Session, &[u8]), Error> {
    let [version, kind] = take(&mut message).ok_or(Error::Unexpected)?;
    if version != VERSION && kind != ABORT {
        return Err(Error::Version);
    }
    let session = take(&mut message).ok_or(Error::Unexpected)?;
    Ok((kind, session, message))
}

fn sha256(parts: &[&[u8]]) -> Hash {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

/// A choice, 0 to 2, and what hides it.
#[derive(Clone, Copy)]
struct Secret {
    choice: u8,
    nonce: Nonce,
}

impl Secret {
    fn hash(&self, session: &Session, number: u16) -> Hash {
        sha256(&[session, &number.to_be_bytes(), &[self.choice], &self.nonce])
    }
}

/// Parsed fields of the messages after ANSWER.
struct Fields {
    digest: Tag,
    opened: Option<Secret>,
    hash: Option<Hash>,
    choice: Option<u8>,
}

impl Fields {
    /// Fields after the number.
    fn parse(kind: u8, mut body: &[u8]) -> Option<Self> {
        let mut fields = Self {
            digest: take(&mut body)?,
            opened: None,
            hash: None,
            choice: None,
        };
        match kind {
            TURN => {
                let [flags] = take(&mut body)?;
                if flags & HAS_OPENED != 0 {
                    let [choice] = take(&mut body)?;
                    let nonce = take(&mut body)?;
                    fields.opened = Some(Secret { choice, nonce });
                }
                if flags & HAS_HASH != 0 {
                    fields.hash = Some(take(&mut body)?);
                }
            }
            REPLY => {
                let [choice] = take(&mut body)?;
                fields.choice = Some(choice);
            }
            _ => {}
        }
        body.is_empty().then_some(fields)
    }
}

pub struct Duel {
    leader: bool,
    mode: Mode,
    session: Session,
    /// Source of the nonces, secret.
    seed: Hash,
    mine: Creature,
    theirs: Option<Creature>,
    /// Hash over all that happened.
    digest: Hash,
    /// Number of the next message; both sides count together.
    number: u16,
    /// `None` before rock paper scissors is decided.
    battle: Option<Battle>,
    /// Own choice of this round.
    choice: Option<Secret>,
    /// Choices of leader and follower in the last round.
    last: Option<[u8; 2]>,
    /// The leader's hash of its choice, on the follower.
    hash: Hash,
    step: Step,
    outgoing: Option<Vec<u8>>,
    waiting_since: Option<u64>,
}

impl Duel {
    fn new(leader: bool, mode: Mode, mine: Creature, seed: Hash) -> Self {
        Self {
            leader,
            mode,
            session: Session::default(),
            seed,
            mine,
            theirs: None,
            digest: Hash::default(),
            number: 1,
            battle: None,
            choice: None,
            last: None,
            hash: Hash::default(),
            step: Step::Wait,
            outgoing: None,
            waiting_since: None,
        }
    }

    /// Starts a duel as the leader. `seed` is fresh random data.
    pub fn start(mode: Mode, mine: Creature, seed: [u8; 32]) -> Self {
        let mut duel = Self::new(true, mode, mine, seed);
        duel.session.copy_from_slice(&sha256(&[&seed])[..8]);
        let hello = message(
            HELLO,
            &duel.session,
            &[&[mode as u8], &shared(mode, &duel.mine)],
        );
        duel.digest = sha256(&[&hello]);
        duel.outgoing = Some(hello);
        duel
    }

    /// Joins a duel as the follower. `seed` is fresh random data.
    pub fn join(hello: Hello, mine: Creature, seed: [u8; 32]) -> Self {
        let mut duel = Self::new(false, hello.mode, mine, seed);
        duel.session = hello.session;
        let answer = message(ANSWER, &duel.session, &[&shared(duel.mode, &duel.mine)]);
        duel.digest = sha256(&[&hello.digest, &answer]);
        duel.theirs = Some(hello.creature);
        duel.send(answer);
        if duel.same_creature() {
            duel.abort(Reason::SameCreature);
        }
        duel
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn mode(&self) -> Mode {
        self.mode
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
        usize::from(!self.leader)
    }

    /// Own and other choice of the last round: hands until a round of the
    /// battle was played, then moves.
    pub fn last(&self) -> Option<[u8; 2]> {
        self.last
            .map(|[a, b]| if self.leader { [a, b] } else { [b, a] })
    }

    /// Message to send, if one is due.
    pub fn outgoing(&self) -> Option<&[u8]> {
        self.outgoing.as_deref()
    }

    pub fn choose_hand(&mut self, hand: Hand) -> bool {
        self.step == Step::Hand && self.choose(hand as u8)
    }

    /// `false` for a move that is not available.
    pub fn choose_move(&mut self, choice: Move) -> bool {
        let can = |battle: &Battle| battle.sides[self.side()].can(choice);
        self.step == Step::Move
            && self.battle.as_ref().is_some_and(can)
            && self.choose(choice as u8)
    }

    /// The user wants the trade that both creatures show.
    pub fn agree(&mut self) -> bool {
        let asked = self.step == Step::Agree;
        if asked {
            self.send_trade();
            self.step = Step::Wait;
        }
        asked
    }

    /// Ends the duel; the outgoing message tells the other side. A finished
    /// duel stays as it is.
    pub fn abort(&mut self, reason: Reason) {
        if !self.is_finished() {
            self.step = Step::Aborted(reason);
            self.outgoing = Some(message(ABORT, &self.session, &[&[reason as u8]]));
        }
    }

    /// To be called now and then with the uptime. Ends the duel when the
    /// other side stays silent for [`TIMEOUT_MS`]; `true` when it did.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if !self.is_waiting() {
            return false;
        }
        let since = *self.waiting_since.get_or_insert(now_ms);
        let expired = now_ms.saturating_sub(since) >= TIMEOUT_MS;
        if expired {
            self.abort(Reason::Timeout);
        }
        expired
    }

    pub fn receive(&mut self, bytes: &[u8]) -> Result<Received, Error> {
        let (kind, session, mut body) = open(bytes)?;
        if session != self.session {
            return Err(Error::Unexpected);
        }
        if kind == ABORT {
            let [reason] = take(&mut body).ok_or(Error::Unexpected)?;
            if !self.is_finished() {
                self.step = Step::Aborted(Reason::from_byte(reason));
                self.outgoing = None;
            }
            return Ok(Received::Progress);
        }
        if matches!(self.step, Step::Aborted(_)) {
            return Ok(Received::Repeated);
        }
        let number = match kind {
            HELLO => 0,
            ANSWER => 1,
            _ => u16::from_be_bytes(take(&mut body).ok_or(Error::Unexpected)?),
        };
        // The follower gets the even numbers.
        if (number % 2 == 0) == self.leader {
            return Err(Error::Unexpected);
        }
        let last_received = if self.outgoing.is_some() { 2 } else { 1 };
        if number.checked_add(last_received) == Some(self.number) {
            return Ok(Received::Repeated);
        }
        if !self.is_waiting() || number != self.number {
            return Err(Error::Unexpected);
        }
        let expected = match (kind, self.mode) {
            (ANSWER, _) => number == 1,
            (TURN, Mode::Battle) => !self.leader,
            (REPLY, Mode::Battle) => self.leader,
            (TRADE, Mode::Trade) => true,
            _ => false,
        };
        if !expected || (kind != ANSWER && number == 1) {
            return Err(Error::Unexpected);
        }
        if kind == ANSWER {
            let theirs = Creature::from_bytes(body).ok_or(Error::Unexpected)?;
            self.digest = sha256(&[&self.digest, bytes]);
            self.theirs = Some(theirs);
            self.advance();
            self.step = match self.mode {
                Mode::Battle => Step::Hand,
                Mode::Trade => Step::Agree,
            };
            if self.same_creature() {
                self.abort(Reason::SameCreature);
            }
            return Ok(Received::Progress);
        }
        let fields = Fields::parse(kind, body).ok_or(Error::Unexpected)?;
        self.advance();
        let result = match kind {
            TURN => self.turn(fields),
            REPLY => self.reply(fields),
            _ => self.trade(number, fields),
        };
        if let Err(reason) = result {
            self.step = Step::Wait;
            self.abort(reason);
        }
        Ok(Received::Progress)
    }

    /// A valid message arrived: the own last one is delivered.
    fn advance(&mut self) {
        self.number = self.number.saturating_add(1);
        self.outgoing = None;
        self.waiting_since = None;
    }

    fn send(&mut self, message: Vec<u8>) {
        self.outgoing = Some(message);
        self.number = self.number.saturating_add(1);
        self.waiting_since = None;
    }

    fn is_waiting(&self) -> bool {
        matches!(self.step, Step::Wait | Step::Take)
    }

    pub fn is_finished(&self) -> bool {
        matches!(
            self.step,
            Step::Swap | Step::Release | Step::Over { .. } | Step::Aborted(_)
        )
    }

    fn same_creature(&self) -> bool {
        let same = |theirs: &Creature| theirs.card.id() == self.mine.card.id();
        self.mode == Mode::Trade && self.theirs.as_ref().is_some_and(same)
    }

    fn tag(&self) -> Tag {
        let [a, b, c, d, e, f, g, h, ..] = self.digest;
        [a, b, c, d, e, f, g, h]
    }

    fn check(&self, digest: Tag) -> Result<(), Reason> {
        if digest == self.tag() {
            Ok(())
        } else {
            Err(Reason::Desync)
        }
    }

    fn choose(&mut self, choice: u8) -> bool {
        let mut nonce = Nonce::default();
        let random = sha256(&[&self.seed, &self.number.to_be_bytes()]);
        nonce.copy_from_slice(&random[..16]);
        let last = self.choice.replace(Secret { choice, nonce });
        if self.leader {
            self.send_turn(last);
        } else {
            self.send_reply(choice);
        }
        self.step = Step::Wait;
        true
    }

    /// Opens the choice `last` and hides the current one.
    fn send_turn(&mut self, last: Option<Secret>) {
        let hash = self.choice.map(|c| c.hash(&self.session, self.number));
        let mut flags = 0;
        let mut fields = Vec::new();
        if let Some(Secret { choice, nonce }) = last {
            flags |= HAS_OPENED;
            fields.push(choice);
            fields.extend(nonce);
        }
        if let Some(hash) = hash {
            flags |= HAS_HASH;
            fields.extend(hash);
        }
        self.send(message(
            TURN,
            &self.session,
            &[&self.number.to_be_bytes(), &self.tag(), &[flags], &fields],
        ));
    }

    fn send_reply(&mut self, choice: u8) {
        self.send(message(
            REPLY,
            &self.session,
            &[&self.number.to_be_bytes(), &self.tag(), &[choice]],
        ));
    }

    fn send_trade(&mut self) {
        self.send(message(
            TRADE,
            &self.session,
            &[&self.number.to_be_bytes(), &self.tag()],
        ));
    }

    /// Follower: the leader opened its last choice and hid the next one.
    fn turn(&mut self, fields: Fields) -> Result<(), Reason> {
        if let Some(own) = self.choice.take() {
            let opened = fields.opened.ok_or(Reason::Cheat)?;
            // The hash came with the message before the own reply.
            if opened.hash(&self.session, self.number - 3) != self.hash {
                return Err(Reason::Cheat);
            }
            self.play([opened.choice, own.choice])?;
        } else {
            self.step = Step::Hand;
        }
        self.check(fields.digest)?;
        if !matches!(self.step, Step::Over { .. }) {
            self.hash = fields.hash.ok_or(Reason::Cheat)?;
        }
        Ok(())
    }

    /// Leader: the follower chose.
    fn reply(&mut self, fields: Fields) -> Result<(), Reason> {
        self.check(fields.digest)?;
        let theirs = fields.choice.ok_or(Reason::Cheat)?;
        let own = self.choice.ok_or(Reason::Cheat)?;
        self.play([own.choice, theirs])?;
        if matches!(self.step, Step::Over { .. }) {
            let last = self.choice.take();
            self.send_turn(last);
        }
        Ok(())
    }

    /// Plays the choices of leader and follower and sets the next step.
    fn play(&mut self, choices: [u8; 2]) -> Result<(), Reason> {
        let [Some(leader), Some(follower)] = choices.map(|c| Move::ALL.get(usize::from(c))) else {
            return Err(Reason::Cheat);
        };
        if let Some(battle) = &mut self.battle {
            if !battle.play([*leader, *follower]) {
                return Err(Reason::Cheat);
            }
        } else {
            let [leader, follower] = choices.map(|c| Hand::ALL[usize::from(c)]);
            if leader != follower {
                self.battle = self.new_battle(usize::from(follower.beats(leader)));
            }
        }
        self.last = Some(choices);
        let mut hash = Sha256::new();
        hash.update(self.digest);
        hash.update(choices);
        if let Some(battle) = &self.battle {
            battle.hash_into(&mut hash);
        }
        self.digest = hash.finalize().into();
        self.step = match &self.battle {
            None => Step::Hand,
            Some(battle) => match battle.winner() {
                None => Step::Move,
                Some(side) => Step::Over {
                    won: side == self.side(),
                },
            },
        };
        Ok(())
    }

    fn new_battle(&self, first: usize) -> Option<Battle> {
        let (mine, theirs) = (self.mine.stats(), self.theirs.as_ref()?.stats());
        let stats = if self.leader {
            [mine, theirs]
        } else {
            [theirs, mine]
        };
        Some(Battle::new(stats, first))
    }

    fn trade(&mut self, number: u16, fields: Fields) -> Result<(), Reason> {
        self.check(fields.digest)?;
        self.step = match number {
            TRADE_LEADER_AGREES => Step::Agree,
            TRADE_FOLLOWER_AGREES => Step::Take,
            TRADE_LEADER_STORED => Step::Swap,
            _ => Step::Release,
        };
        if matches!(self.step, Step::Take | Step::Swap) {
            self.send_trade();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample::card;
    use crate::rules::Progress;

    fn creature(id: u16, level: u8) -> Creature {
        Creature {
            card: card(id, 1),
            progress: Progress::at_level(level),
        }
    }

    /// Leader and follower after HELLO, before ANSWER arrives.
    fn pair(mode: Mode) -> [Duel; 2] {
        let leader = Duel::start(mode, creature(1, 10), [1; 32]);
        let hello = Hello::parse(leader.outgoing().unwrap()).unwrap();
        assert_eq!(hello.mode, mode);
        assert_eq!(hello.creature.stats(), leader.mine().stats());
        [leader, Duel::join(hello, creature(2, 12), [2; 32])]
    }

    /// Delivers the message of `from`, twice, and returns it.
    fn deliver(duels: &mut [Duel; 2], from: usize) -> Vec<u8> {
        let bytes = duels[from].outgoing().unwrap().to_vec();
        let to = &mut duels[1 - from];
        assert_eq!(to.receive(&bytes), Ok(Received::Progress));
        let step = to.step();
        if !matches!(step, Step::Aborted(_)) {
            assert_eq!(to.receive(&bytes), Ok(Received::Repeated));
            assert_eq!(to.step(), step);
        }
        bytes
    }

    /// Battle in its first round, the leader is to choose and acts first.
    fn in_battle() -> [Duel; 2] {
        let mut duels = pair(Mode::Battle);
        deliver(&mut duels, 1);
        for hands in [[Hand::Rock, Hand::Rock], [Hand::Rock, Hand::Scissors]] {
            assert!(duels[0].choose_hand(hands[0]));
            deliver(&mut duels, 0);
            assert!(duels[1].choose_hand(hands[1]));
            deliver(&mut duels, 1);
        }
        assert_eq!(duels[0].step(), Step::Move);
        assert_eq!(duels[0].battle().unwrap().first(), 0);
        let hands = [Hand::Rock as u8, Hand::Scissors as u8];
        assert_eq!(duels[0].last(), Some(hands));
        duels
    }

    #[test]
    fn a_battle_ends_with_the_same_state() {
        let mut duels = in_battle();
        let mut random = 1;
        loop {
            for side in [0, 1] {
                assert_eq!(duels[side].step(), Step::Move);
                random = (random * 75 + 74) % 65_537;
                let choice = duels[side].battle().unwrap().practice_move(side, random);
                assert!(duels[side].choose_move(choice));
                deliver(&mut duels, side);
            }
            if duels[0].step() != Step::Move {
                break;
            }
        }
        deliver(&mut duels, 0);
        assert_eq!(duels[0].battle(), duels[1].battle());
        let winner = duels[0].battle().unwrap().winner().unwrap();
        for side in [0, 1] {
            assert_eq!(duels[side].side(), side);
            let won = winner == side;
            assert_eq!(duels[side].step(), Step::Over { won });
            duels[side].abort(Reason::Cancelled);
            assert_eq!(duels[side].step(), Step::Over { won });
        }
        assert!(duels[1].outgoing().is_none());
    }

    #[test]
    fn only_a_trade_shares_the_secret() {
        for (mode, shared) in [(Mode::Battle, ""), (Mode::Trade, "gr\u{fc}n\u{b7}12345")] {
            let mut duels = pair(mode);
            deliver(&mut duels, 1);
            for duel in &duels {
                assert_eq!(duel.theirs().unwrap().card.secret(), shared);
            }
        }
    }

    #[test]
    fn the_hash_tells_nothing_and_binds() {
        let mut duels = in_battle();
        assert!(duels[0].choose_move(Move::Charge));
        let turn = deliver(&mut duels, 0);
        let hashes = Move::ALL.map(|m| {
            let guess = Secret {
                choice: m as u8,
                nonce: [0; 16],
            };
            guess.hash(&duels[0].session, duels[0].number - 1)
        });
        assert!(hashes.iter().all(|h| !turn.ends_with(h)));
        assert!(duels[1].choose_move(Move::Strike));
        deliver(&mut duels, 1);
        assert!(duels[0].choose_move(Move::Strike));
        let mut turn = duels[0].outgoing().unwrap().to_vec();
        // The opened choice follows header, number, digest and flags.
        assert_eq!(turn[21], Move::Charge as u8);
        turn[21] = Move::Block as u8;
        assert_eq!(duels[1].receive(&turn), Ok(Received::Progress));
        assert_eq!(duels[1].step(), Step::Aborted(Reason::Cheat));
        deliver(&mut duels, 1);
        assert_eq!(duels[0].step(), Step::Aborted(Reason::Cheat));
    }

    #[test]
    fn moves_that_are_not_available_are_refused() {
        let mut duels = in_battle();
        for _ in 0..2 {
            assert!(duels[0].choose_move(Move::Strike));
            deliver(&mut duels, 0);
            if duels[1].choose_move(Move::Block) {
                deliver(&mut duels, 1);
            }
        }
        // The block waits; a changed badge sends it all the same.
        assert_eq!(duels[1].step(), Step::Move);
        assert!(duels[1].choose(Move::Block as u8));
        deliver(&mut duels, 1);
        assert_eq!(duels[0].step(), Step::Aborted(Reason::Cheat));
    }

    #[test]
    fn different_states_are_found() {
        let mut duels = in_battle();
        duels[0].battle.as_mut().unwrap().sides[1].hp -= 1;
        assert!(duels[0].choose_move(Move::Strike));
        deliver(&mut duels, 0);
        assert!(duels[1].choose_move(Move::Strike));
        deliver(&mut duels, 1);
        assert!(duels[0].choose_move(Move::Strike));
        deliver(&mut duels, 0);
        assert_eq!(duels[1].step(), Step::Aborted(Reason::Desync));
    }

    #[test]
    fn a_trade_removes_only_what_is_stored_elsewhere() {
        // Copies of (leader's, follower's) creature on each side after each
        // number of delivered messages.
        let expected = [
            [[1, 0], [0, 1]],
            [[1, 0], [0, 1]],
            [[1, 1], [0, 1]],
            [[1, 1], [1, 0]],
            [[0, 1], [1, 0]],
        ];
        for (delivered, expected) in expected.into_iter().enumerate() {
            let mut duels = pair(Mode::Trade);
            let mut owned = [[1, 0], [0, 1]];
            for from in [1, 0, 1, 0, 1].into_iter().take(delivered + 1) {
                deliver(&mut duels, from);
                let to = 1 - from;
                match duels[to].step() {
                    Step::Agree => assert!(duels[to].agree()),
                    Step::Take => owned[to][from] += 1,
                    Step::Swap => {
                        owned[to][from] += 1;
                        owned[to][to] -= 1;
                    }
                    Step::Release => owned[to][to] -= 1,
                    other => panic!("{:?}", other),
                }
            }
            assert_eq!(owned, expected);
            // The link breaks: nobody has to do anything more.
            for duel in &mut duels {
                duel.tick(0);
                duel.tick(TIMEOUT_MS);
                assert!(duel.is_finished());
            }
        }
    }

    #[test]
    fn the_same_creature_is_not_traded() {
        let leader = Duel::start(Mode::Trade, creature(1, 10), [1; 32]);
        let hello = Hello::parse(leader.outgoing().unwrap()).unwrap();
        let mut duels = [leader, Duel::join(hello, creature(1, 50), [2; 32])];
        deliver(&mut duels, 1);
        for duel in &duels {
            assert_eq!(duel.step(), Step::Aborted(Reason::SameCreature));
        }
    }

    #[test]
    fn silence_ends_the_duel() {
        let mut duels = pair(Mode::Battle);
        assert!(!duels[1].tick(1_000) && !duels[1].tick(TIMEOUT_MS + 999));
        assert!(duels[1].tick(TIMEOUT_MS + 1_000));
        deliver(&mut duels, 1);
        assert_eq!(duels[0].step(), Step::Aborted(Reason::Timeout));
        // The own choice has no time limit.
        let mut duels = in_battle();
        assert!(!duels[0].tick(0) && !duels[0].tick(u64::MAX));
    }

    #[test]
    fn a_late_message_gets_the_abort_again() {
        let mut duels = pair(Mode::Trade);
        duels[1].abort(Reason::Cancelled);
        let [leader, follower] = &mut duels;
        let hello = leader.outgoing().unwrap();
        assert_eq!(follower.receive(hello), Ok(Received::Repeated));
        assert_eq!(follower.outgoing().unwrap()[1], ABORT);
    }

    #[test]
    fn other_versions_are_refused() {
        let mut leader = Duel::start(Mode::Battle, creature(1, 10), [1; 32]);
        let mut hello = leader.outgoing().unwrap().to_vec();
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
    fn a_refusal_ends_the_duel_of_the_leader() {
        let mut leader = Duel::start(Mode::Trade, creature(1, 10), [1; 32]);
        let hello = leader.outgoing().unwrap().to_vec();
        let refusal = Hello::parse(&hello).unwrap().refusal(Reason::Cancelled);
        assert_eq!(refuse(&hello, Reason::Cancelled), Some(refusal.clone()));
        assert_eq!(leader.receive(&refusal), Ok(Received::Progress));
        assert_eq!(leader.step(), Step::Aborted(Reason::Cancelled));
    }

    #[test]
    fn impossible_creatures_are_refused() {
        let hello = Duel::start(Mode::Battle, creature(1, 10), [1; 32]);
        let hello = hello.outgoing().unwrap();
        assert!(hello.len() <= cdc_badge_plugin::msg::PAYLOAD_MAX);
        for (at, value) in [(10, 2), (11, 0), (11, 101), (12, 11), (13, 2), (19, 0)] {
            let mut bad = hello.to_vec();
            bad[at] = value;
            assert_eq!(Hello::parse(&bad), Err(Error::Unexpected), "byte {}", at);
        }
        for len in 0..hello.len() {
            assert_eq!(Hello::parse(&hello[..len]), Err(Error::Unexpected));
        }
    }

    /// Every message, cut or with a changed byte, at every point of a duel.
    #[test]
    fn hostile_messages_never_panic() {
        let battle = in_battle;
        let trade = || {
            let mut duels = pair(Mode::Trade);
            deliver(&mut duels, 1);
            duels
        };
        for start in [battle as fn() -> [Duel; 2], trade] {
            for turns in 0..4 {
                let play = || {
                    let mut duels = start();
                    for turn in 0..turns {
                        let side = turn % 2;
                        let _ = duels[side].choose_move(Move::Strike) || duels[side].agree();
                        deliver(&mut duels, side);
                    }
                    let side = turns % 2;
                    let _ = duels[side].choose_move(Move::Charge) || duels[side].agree();
                    duels
                };
                let good = play()[turns % 2].outgoing().unwrap().to_vec();
                for at in 0..good.len() {
                    let mut duels = play();
                    let to = &mut duels[1 - turns % 2];
                    let _ = to.receive(&good[..at]);
                    for value in [0, 1, 2, 3, 0x7F, 0xFF] {
                        let mut bad = good.clone();
                        bad[at] = value;
                        let _ = to.receive(&bad);
                        to.choose_move(Move::Strike);
                    }
                }
            }
        }
    }
}
