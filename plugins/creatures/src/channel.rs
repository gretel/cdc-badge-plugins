//! \file
//! \brief Messages between two badges that take turns, independent of the
//!        transport. Pure, host-testable.
//!
//! The leader sends the message 0, the follower 1, and so on. The app
//! 1. gives every received message to [`Conversation::receive`],
//! 2. does what the conversation asks for,
//! 3. sends [`Channel::outgoing`] when there is one. The same message can be sent
//!    again; the other side answers a repeated one with its last message.
//!
//! The app checks that all messages come from the same badge.

use crate::rules::take;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

/// Version of the messages and of the battle rules; both badges need the same.
pub const VERSION: u8 = 2;
/// Time to wait for the other badge, whose user has to choose.
pub const TIMEOUT_MS: u64 = 300_000;

/// Every message starts with version, kind and session, and all but [`ABORT`] go
/// on with their number. Numbers are big-endian. The layout of [`HELLO`] up to the
/// session and that of [`ABORT`] are the same in all versions.
pub const HELLO: u8 = 1;
pub const ANSWER: u8 = 2;
/// Reason.
pub const ABORT: u8 = 6;

pub type Session = [u8; 8];
pub type Tag = [u8; 8];
pub type Hash = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Cancelled = 0,
    /// The badges have different versions of the plugin.
    Version = 1,
    Timeout = 2,
    /// The badges computed different states.
    Desync = 3,
    /// Something the rules do not allow.
    Cheat = 4,
    /// A creature is already in the journal of the badge that would get it.
    Known = 5,
    /// The copy could not be stored.
    Storage = 6,
}

impl Reason {
    fn from_byte(byte: u8) -> Self {
        [
            Self::Version,
            Self::Timeout,
            Self::Desync,
            Self::Cheat,
            Self::Known,
            Self::Storage,
        ]
        .into_iter()
        .find(|r| *r as u8 == byte)
        .unwrap_or(Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Received {
    /// The state changed.
    Progress,
    /// The other badge missed the last message; send [`Channel::outgoing`], if
    /// any, again.
    Repeated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The other badge has another version of the plugin.
    Version,
    /// Not a message that is due now. The state is unchanged.
    Unexpected,
}

/// What a received message is.
pub enum Incoming<'a> {
    Abort(Reason),
    Repeated,
    /// The message that is due, with its kind and fields. When these are fine,
    /// [`Channel::advance`] has to follow.
    Next(u8, &'a [u8]),
}

/// A battle or a trade between two badges.
pub trait Conversation {
    fn channel(&self) -> &Channel;
    fn is_finished(&self) -> bool;
    fn receive(&mut self, bytes: &[u8]) -> Result<Received, Error>;
    /// Ends it; the outgoing message tells the other side. A finished one stays as
    /// it is.
    fn abort(&mut self, reason: Reason);
    /// To be called now and then with the uptime. Ends it when the other side stays
    /// silent for [`TIMEOUT_MS`]; `true` when it did.
    fn tick(&mut self, now_ms: u64) -> bool;
}

/// Kind, session and body.
pub fn open(mut message: &[u8]) -> Result<(u8, Session, &[u8]), Error> {
    let [version, kind] = take(&mut message).ok_or(Error::Unexpected)?;
    if version != VERSION && kind != ABORT {
        return Err(Error::Version);
    }
    let session = take(&mut message).ok_or(Error::Unexpected)?;
    Ok((kind, session, message))
}

fn abort_message(session: &Session, reason: Reason) -> Vec<u8> {
    [&[VERSION, ABORT], &session[..], &[reason as u8]].concat()
}

/// Answer to a HELLO that is not accepted, also to one of another version. `None`
/// for any other message.
pub fn refuse(hello: &[u8], reason: Reason) -> Option<Vec<u8>> {
    let ([_, HELLO], rest) = hello.split_first_chunk()? else {
        return None;
    };
    Some(abort_message(rest.first_chunk()?, reason))
}

pub fn sha256(parts: &[&[u8]]) -> Hash {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

pub fn tag(hash: &Hash) -> Tag {
    let [a, b, c, d, e, f, g, h, ..] = *hash;
    [a, b, c, d, e, f, g, h]
}

#[derive(Debug)]
pub struct Channel {
    leader: bool,
    session: Session,
    /// Number of the next message; both sides count together.
    number: u16,
    outgoing: Option<Vec<u8>>,
    waiting_since: Option<u64>,
}

impl Channel {
    /// The end that starts. `seed` is fresh random data.
    pub fn lead(seed: &Hash) -> Self {
        Self::new(true, tag(&sha256(&[seed])), 0)
    }

    /// The end that got the HELLO of `session`.
    pub fn follow(session: Session) -> Self {
        Self::new(false, session, 1)
    }

    fn new(leader: bool, session: Session, number: u16) -> Self {
        Self {
            leader,
            session,
            number,
            outgoing: None,
            waiting_since: None,
        }
    }

    pub fn is_leader(&self) -> bool {
        self.leader
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn number(&self) -> u16 {
        self.number
    }

    /// Whether the next message is to be sent here.
    pub fn is_own_turn(&self) -> bool {
        self.number.is_multiple_of(2) == self.leader
    }

    /// Message to send, if one is due.
    pub fn outgoing(&self) -> Option<&[u8]> {
        self.outgoing.as_deref()
    }

    pub fn send(&mut self, kind: u8, fields: &[&[u8]]) {
        let number = self.number.to_be_bytes();
        let head = [&[VERSION, kind], &self.session[..], &number].concat();
        self.outgoing = Some([head, fields.concat()].concat());
        self.number = self.number.saturating_add(1);
        self.waiting_since = None;
    }

    pub fn send_abort(&mut self, reason: Reason) {
        self.outgoing = Some(abort_message(&self.session, reason));
    }

    /// Sorts a message in. `is_over` after an abort.
    pub fn receive<'a>(&mut self, bytes: &'a [u8], is_over: bool) -> Result<Incoming<'a>, Error> {
        let (kind, session, mut body) = open(bytes)?;
        if session != self.session {
            return Err(Error::Unexpected);
        }
        if kind == ABORT {
            let [reason] = take(&mut body).ok_or(Error::Unexpected)?;
            return Ok(Incoming::Abort(Reason::from_byte(reason)));
        }
        if is_over {
            return Ok(Incoming::Repeated);
        }
        let number = u16::from_be_bytes(take(&mut body).ok_or(Error::Unexpected)?);
        if number.is_multiple_of(2) == self.leader {
            return Err(Error::Unexpected);
        }
        let last_received = if self.is_own_turn() { 1 } else { 2 };
        if number.checked_add(last_received) == Some(self.number) {
            return Ok(Incoming::Repeated);
        }
        if number != self.number {
            return Err(Error::Unexpected);
        }
        Ok(Incoming::Next(kind, body))
    }

    /// The message that was due arrived: the own last one is delivered.
    pub fn advance(&mut self) {
        self.number = self.number.saturating_add(1);
        self.outgoing = None;
        self.waiting_since = None;
    }

    /// Nothing is left to say.
    pub fn close(&mut self) {
        self.outgoing = None;
    }

    /// Whether the other side was silent for too long. Counts only while
    /// `is_waiting`.
    pub fn is_expired(&mut self, now_ms: u64, is_waiting: bool) -> bool {
        if !is_waiting {
            return false;
        }
        let since = *self.waiting_since.get_or_insert(now_ms);
        now_ms.saturating_sub(since) >= TIMEOUT_MS
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Delivers the message of `from`, twice, and returns it.
    pub fn deliver<C: Conversation>(ends: &mut [C; 2], from: usize) -> Vec<u8> {
        let bytes = ends[from].channel().outgoing().unwrap().to_vec();
        assert!(bytes.len() <= cdc_badge_plugin::msg::PAYLOAD_MAX);
        let to = &mut ends[1 - from];
        assert_eq!(to.receive(&bytes), Ok(Received::Progress));
        if bytes[1] != ABORT {
            assert_eq!(to.receive(&bytes), Ok(Received::Repeated));
        }
        bytes
    }
}
