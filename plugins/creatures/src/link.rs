//! \file
//! \brief The cable to original badges: frames on one shared line, the badges on it
//!        and their creatures. Pure, host-testable.
//!
//! Ported from https://codeberg.org/Mysteryhack/creature-fw, commit 6d56a14
//! (`src/com/Frame.cpp`, `src/com/FrameParser.cpp`, `src/com/link.cpp`,
//! `src/utils/utils.cpp`, and the files of creatures in `src/Creature.cpp`).
//! SPDX-License-Identifier: GPL-3.0-or-later
//! Copyright (C) 2026 MysteryHack
//!
//! Every badge reads its own bytes back. A frame that does not come back was
//! disturbed by another one and is sent again after a random time.
//!
//! The original looks at the line every millisecond, this badge every
//! [`TICK_MS`]. That only adds silence in front of its own frames:
//!
//! - It sees the last byte at most a tick late, so it waits at least the quiet time.
//! - A frame comes back within the tick after it was sent: the write returns with at
//!   most 128 bytes left to send, 11 ms of the 100 ms for the readback.
//! - The receive buffer holds 89 ms of a busy line. A longer pause can cost a frame
//!   with a creature, which is asked for again after a second. The frames of a
//!   battle or a trade have at most 30 bytes.
//! - Two frames can arrive in one tick with a broken one in front. The parser
//!   therefore looks for the next frame inside of one that does not fit, and gives up
//!   an incomplete one after a tick without bytes.

use crate::card::{BadgeId, Card, PAYLOAD_LEN};
use crate::genes::{self, Random};
use crate::rules::{take, Creature, Progress};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// Time between two calls of [`Link::poll`].
pub const TICK_MS: u64 = 50;
/// Silence after which an incomplete frame is given up: less than a tick, as an
/// empty tick may be a little short.
const GAP_MS: u64 = 30;
const READBACK_MS: u64 = 100;
const QUIET_MS: u64 = 100;
const PLAYER_MS: u64 = 5000;
const BEACON_MS: u64 = 2000;
const REQUEST_MS: u64 = 1000;
const RETRIES_MAX: u8 = 3;
/// Other badges that are kept.
const PLAYERS_MAX: usize = 8;

/// Header: magic, version, flags, sender, receiver, sequence, kind, length of the
/// payload (u16). A checksum follows the payload. Numbers are little-endian.
const MAGIC: u8 = 0xAA;
const VERSION: u8 = 1;
const HEADER_LEN: usize = 9;
const CRC_LEN: usize = 2;
const PAYLOAD_LEN_MAX: usize = 1024;
/// Longest frame.
pub const FRAME_MAX: usize = HEADER_LEN + PAYLOAD_LEN_MAX + CRC_LEN;
const KIND_MAX: u8 = 7;
const BROADCAST: u8 = 0xFF;

const BEACON: u8 = 1;
const CREATURE: u8 = 4;
const REQUEST: u8 = 5;

/// File of a creature: magic, version (u16), fingerprint (u64), card with its ids in
/// little-endian order, level, points, health (u16), stats (4 u16), genes, training,
/// badge, 9 bytes 0, checksum.
const FILE_LEN: usize = 906;
const FILE_MAGIC: [u8; 4] = [0xAA; 4];
const FILE_VERSION: u16 = 1;
const FILE_RESERVED: usize = 9;

const CRC_TABLE: [u16; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < table.len() {
        let mut crc = i as u16;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 {
                crc >> 1 ^ 0xA001
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// CRC-16/MODBUS.
fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |crc, byte| {
        crc >> 8 ^ CRC_TABLE[usize::from(crc as u8 ^ byte)]
    })
}

/// The payload of a card with its ids in the other byte order.
fn swap_ids(payload: &[u8; PAYLOAD_LEN]) -> [u8; PAYLOAD_LEN] {
    let mut out = *payload;
    out.swap(0, 1);
    out.swap(3, 4);
    out
}

pub fn encode_file(creature: &Creature, badge: BadgeId) -> Vec<u8> {
    let progress = &creature.progress;
    let stats = creature.stats();
    let mut out = FILE_MAGIC.to_vec();
    out.extend(FILE_VERSION.to_le_bytes());
    out.extend(creature.fingerprint.to_le_bytes());
    out.extend(swap_ids(creature.card.payload()));
    out.extend([progress.level(), progress.xp()]);
    for number in [stats.hp, stats.strike, stats.block, stats.charge, stats.hp] {
        out.extend(number.to_le_bytes());
    }
    out.extend(creature.genes.map(|gene| gene as u8));
    out.extend(progress.training());
    out.extend(badge.0);
    out.extend([0; FILE_RESERVED]);
    out.extend(crc16(&out).to_le_bytes());
    out
}

/// The creature and the badge that wrote it. Its values are brought into the limits;
/// `None` for damaged bytes or a card that is none.
pub fn decode_file(bytes: &[u8]) -> Option<(Creature, BadgeId)> {
    let (body, crc) = bytes.split_last_chunk()?;
    if bytes.len() != FILE_LEN || crc16(body) != u16::from_le_bytes(*crc) {
        return None;
    }
    let mut body = body;
    let bytes = &mut body;
    if take(bytes)? != FILE_MAGIC || u16::from_le_bytes(take(bytes)?) > FILE_VERSION {
        return None;
    }
    let fingerprint = u64::from_le_bytes(take(bytes)?);
    let card = Card::from_payload(&swap_ids(&take(bytes)?))?;
    let [level, xp] = take(bytes)?;
    // Health and stats follow from the rest.
    let _: [u8; 10] = take(bytes)?;
    let genes = take(bytes)?.map(|gene: u8| gene as i8);
    let creature = Creature {
        card,
        genes: genes::clamp(genes),
        progress: Progress::clamped(level, xp, take(bytes)?),
        fingerprint,
    };
    (fingerprint != 0).then_some((creature, BadgeId(take(bytes)?)))
}

/// A frame with the length and the checksum that belong to its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame(Vec<u8>);

impl Frame {
    /// The sequence number and the checksum come when it is queued.
    fn new(kind: u8, sender: u8, receiver: u8, payload: &[u8]) -> Self {
        let [a, b] = (payload.len() as u16).to_le_bytes();
        let header = [MAGIC, VERSION, 0, sender, receiver, 0, kind, a, b];
        Self([&header[..], payload, &[0; CRC_LEN]].concat())
    }

    pub fn sender(&self) -> u8 {
        self.0[3]
    }

    fn receiver(&self) -> u8 {
        self.0[4]
    }

    fn sequence(&self) -> u8 {
        self.0[5]
    }

    pub fn kind(&self) -> u8 {
        self.0[6]
    }

    pub fn payload(&self) -> &[u8] {
        &self.0[HEADER_LEN..self.0.len() - CRC_LEN]
    }

    fn seal(&mut self, sequence: u8) {
        self.0[5] = sequence;
        let end = self.0.len() - CRC_LEN;
        let crc = crc16(&self.0[..end]);
        self.0[end..].copy_from_slice(&crc.to_le_bytes());
    }
}

/// What the front of the received bytes is.
enum Front {
    Frame(usize),
    Incomplete,
    Broken,
}

fn front(bytes: &[u8]) -> Front {
    let Some([MAGIC, VERSION, _, _, _, _, kind, a, b]) = bytes.first_chunk::<HEADER_LEN>() else {
        let is_start = bytes.iter().zip([MAGIC, VERSION]).all(|(a, b)| *a == b);
        return if is_start && bytes.len() < HEADER_LEN {
            Front::Incomplete
        } else {
            Front::Broken
        };
    };
    let payload = usize::from(u16::from_le_bytes([*a, *b]));
    if payload > PAYLOAD_LEN_MAX || !(1..=KIND_MAX).contains(kind) {
        return Front::Broken;
    }
    let len = HEADER_LEN + payload + CRC_LEN;
    match bytes.get(..len).and_then(<[u8]>::split_last_chunk) {
        None => Front::Incomplete,
        Some((body, crc)) if crc16(body) == u16::from_le_bytes(*crc) => Front::Frame(len),
        Some(_) => Front::Broken,
    }
}

/// Finds the frames in the received bytes.
#[derive(Default)]
struct Parser(Vec<u8>);

impl Parser {
    fn next(&mut self) -> Option<Frame> {
        loop {
            let start = self.0.iter().position(|byte| *byte == MAGIC);
            self.0.drain(..start.unwrap_or(self.0.len()));
            match front(&self.0) {
                Front::Frame(len) => return Some(Frame(self.0.drain(..len).collect())),
                Front::Broken if !self.0.is_empty() => {
                    self.0.remove(0);
                }
                _ => return None,
            }
        }
    }

    /// Gives up the incomplete frame at the front.
    fn skip(&mut self) {
        if !self.0.is_empty() {
            self.0.remove(0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Availability {
    Unavailable = 1,
    Available = 2,
    /// In a countdown or a session.
    Engaged = 3,
}

/// Another badge on the line.
#[derive(Debug, Clone)]
pub struct Player {
    pub id: u8,
    service: u8,
    availability: u8,
    /// Of the creature it wants to use, 0 for none.
    pub fingerprint: u64,
    /// The creature it sent last, and the badge that stored it.
    creature: Option<(Creature, BadgeId)>,
    seen: u64,
    sequence: u8,
}

impl Player {
    pub fn is(&self, availability: Availability) -> bool {
        self.availability == availability as u8
    }

    /// The creature it wants to use, once it is here.
    pub fn creature(&self) -> Option<&(Creature, BadgeId)> {
        let is_current =
            |(creature, _): &&(Creature, BadgeId)| self.fingerprint == creature.fingerprint;
        self.creature.as_ref().filter(is_current)
    }

    /// Whether it can start a session of this service, or is in one.
    pub fn is_open(&self, service: u8) -> bool {
        self.service == service
            && self.creature().is_some()
            && (self.is(Availability::Available) || self.is(Availability::Engaged))
    }
}

/// Something for the session.
#[derive(Debug)]
pub enum Event {
    Received(Frame),
    /// An own frame could not be delivered.
    Dropped(Frame),
}

pub struct Link {
    id: u8,
    badge: BadgeId,
    service: u8,
    availability: Availability,
    creature: Creature,
    players: Vec<Player>,
    parser: Parser,
    queue: VecDeque<Frame>,
    /// The last frame, until it was read back.
    sent: Option<Frame>,
    sequence: u8,
    retries: u8,
    backoff: u64,
    received_ms: u64,
    sent_ms: u64,
    collision_ms: u64,
    request_ms: u64,
    random: Random,
}

impl Link {
    pub fn new(service: u8, creature: Creature, badge: BadgeId, seed: u32) -> Self {
        let mut random = Random::new(seed);
        Self {
            id: new_id(&mut random),
            badge,
            service,
            availability: Availability::Unavailable,
            creature,
            players: Vec::new(),
            parser: Parser::default(),
            queue: VecDeque::new(),
            sent: None,
            sequence: 0,
            retries: 0,
            backoff: 0,
            received_ms: 0,
            sent_ms: 0,
            collision_ms: 0,
            request_ms: 0,
            random,
        }
    }

    pub fn id(&self) -> u8 {
        self.id
    }

    pub fn random(&mut self) -> &mut Random {
        &mut self.random
    }

    pub fn players(&self) -> &[Player] {
        &self.players
    }

    pub fn player(&self, id: u8) -> Option<&Player> {
        self.players.iter().find(|p| p.id == id)
    }

    pub fn set_availability(&mut self, availability: Availability) {
        if self.availability != availability {
            self.availability = availability;
            self.send_beacon();
        }
    }

    /// The creature to use from now on.
    pub fn set_creature(&mut self, creature: Creature) {
        self.creature = creature;
        self.send_beacon();
        self.send_creature();
    }

    fn send_beacon(&mut self) {
        let mut payload = Vec::from([self.service, self.availability as u8]);
        payload.extend(self.creature.fingerprint.to_le_bytes());
        self.inform(BEACON, BROADCAST, &payload);
    }

    fn send_creature(&mut self) {
        let file = encode_file(&self.creature, self.badge);
        self.inform(CREATURE, BROADCAST, &file);
    }

    /// Queues a frame that only tells a state, unless the last one of its kind in the
    /// queue says the same.
    fn inform(&mut self, kind: u8, receiver: u8, payload: &[u8]) {
        let last = self.queue.iter().rfind(|f| f.kind() == kind);
        if last.is_none_or(|f| f.payload() != payload || f.receiver() != receiver) {
            self.send(self.id, receiver, kind, payload);
        }
    }

    /// Queues a frame. A session keeps the `sender` it began with.
    pub fn send(&mut self, sender: u8, receiver: u8, kind: u8, payload: &[u8]) {
        let mut frame = Frame::new(kind, sender, receiver, payload);
        frame.seal(self.sequence);
        self.sequence = self.sequence.wrapping_add(1);
        self.queue.push_back(frame);
    }

    /// All frames were sent and read back.
    pub fn is_idle(&self) -> bool {
        self.queue.is_empty() && self.sent.is_none()
    }

    /// Takes the bytes that came since the last call, and calls `on_event` for each
    /// frame of a session.
    pub fn receive(&mut self, now: u64, bytes: &[u8], mut on_event: impl FnMut(&mut Self, Event)) {
        self.parser.0.extend(bytes);
        self.read_frames(now, &mut on_event);
        if !bytes.is_empty() {
            self.received_ms = now;
        } else if now.saturating_sub(self.received_ms) >= GAP_MS {
            while !self.parser.0.is_empty() {
                self.parser.skip();
                self.read_frames(now, &mut on_event);
            }
        }
        self.check_readback(now, &mut on_event);
        self.players
            .retain(|p| now.saturating_sub(p.seen) <= PLAYER_MS);
    }

    fn read_frames(&mut self, now: u64, on_event: &mut impl FnMut(&mut Self, Event)) {
        while let Some(frame) = self.parser.next() {
            if let Some(event) = self.on_frame(now, frame) {
                on_event(self, event);
            }
        }
    }

    fn on_frame(&mut self, now: u64, frame: Frame) -> Option<Event> {
        if self.sent.as_ref() == Some(&frame) {
            self.sent = None;
            self.retries = 0;
            return None;
        }
        let sender = frame.sender();
        let known = self.players.iter_mut().find(|p| p.id == sender);
        let is_own = sender == self.id;
        let mut is_repeated = false;
        if let Some(player) = known {
            player.seen = now;
            if [BROADCAST, self.id].contains(&frame.receiver()) {
                is_repeated = player.sequence == frame.sequence();
                player.sequence = frame.sequence();
            }
        } else if !is_own {
            if self.players.len() == PLAYERS_MAX {
                return None;
            }
            self.players.push(Player {
                id: sender,
                service: 0,
                availability: 0,
                fingerprint: 0,
                creature: None,
                seen: now,
                sequence: frame.sequence(),
            });
            self.send_beacon();
        }
        if is_repeated || ![BROADCAST, self.id].contains(&frame.receiver()) {
            return None;
        }
        match frame.kind() {
            BEACON if is_own => self.id = new_id(&mut self.random),
            BEACON => self.on_beacon(&frame)?,
            REQUEST => self.send_creature(),
            CREATURE => {
                let creature = decode_file(frame.payload())?;
                let player = self.players.iter_mut().find(|p| p.id == sender)?;
                player.creature = Some(creature);
            }
            _ => return Some(Event::Received(frame)),
        }
        None
    }

    fn on_beacon(&mut self, frame: &Frame) -> Option<()> {
        let mut payload = frame.payload();
        let [service, availability] = take(&mut payload)?;
        let fingerprint = u64::from_le_bytes(take(&mut payload)?);
        let player = self.players.iter_mut().find(|p| p.id == frame.sender())?;
        (player.service, player.availability) = (service, availability);
        player.fingerprint = fingerprint;
        Some(())
    }

    /// Sends a frame again that did not come back.
    fn check_readback(&mut self, now: u64, on_event: &mut impl FnMut(&mut Self, Event)) {
        if now.saturating_sub(self.sent_ms) < READBACK_MS {
            return;
        }
        let Some(lost) = self.sent.take() else {
            return;
        };
        self.backoff = self.random.range(1, 100) as u64;
        self.collision_ms = now;
        if self.retries < RETRIES_MAX {
            self.retries += 1;
            self.queue.push_front(lost);
        } else {
            self.retries = 0;
            on_event(self, Event::Dropped(lost));
        }
    }

    /// The bytes to put on the line now. [`Self::on_sent`] has to follow.
    pub fn poll(&mut self, now: u64) -> Option<Vec<u8>> {
        let since = |then: u64| now.saturating_sub(then);
        let is_quiet = since(self.received_ms) >= QUIET_MS + self.backoff
            && since(self.collision_ms) >= self.backoff;
        let next = if self.sent.is_none() && is_quiet {
            self.queue.pop_front()
        } else {
            None
        };
        let bytes = next.as_ref().map(|frame| frame.0.clone());
        if next.is_some() {
            self.sent = next;
            self.sent_ms = now;
        }
        if self.queue.is_empty() && since(self.sent_ms) > BEACON_MS {
            self.send_beacon();
        }
        if since(self.request_ms) >= REQUEST_MS {
            let is_missing = |p: &&Player| p.fingerprint != 0 && p.creature().is_none();
            if let Some(id) = self.players.iter().find(is_missing).map(|p| p.id) {
                self.inform(REQUEST, id, &[]);
                self.request_ms = now;
            }
        }
        bytes
    }

    /// The bytes of [`Self::poll`] are on the line.
    pub fn on_sent(&mut self, now: u64) {
        self.sent_ms = now;
    }

    /// All that is left to say, to be sent at once before the line is left.
    pub fn flush(&mut self) -> Vec<u8> {
        self.sent = None;
        self.queue.drain(..).flat_map(|frame| frame.0).collect()
    }
}

/// Address of a badge, 1 to 254.
fn new_id(random: &mut Random) -> u8 {
    random.range(1, 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::sample::card;

    const BADGE: BadgeId = BadgeId([0x56, 0x34, 0x12]);

    fn creature(id: u16) -> Creature {
        Creature {
            progress: Progress::clamped(37, 5, [1, 0, 2, 0]),
            ..Creature::fresh(card(id, 3), 0x0102_0304_0506_0708)
        }
    }

    fn link(seed: u32) -> Link {
        Link::new(1, creature(seed as u16), BADGE, seed)
    }

    fn sealed(kind: u8, sender: u8, receiver: u8, sequence: u8, payload: &[u8]) -> Vec<u8> {
        let mut frame = Frame::new(kind, sender, receiver, payload);
        frame.seal(sequence);
        frame.0
    }

    /// Payloads of the application frames that arrive.
    fn receive(link: &mut Link, now: u64, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut got = Vec::new();
        link.receive(now, bytes, |_, event| {
            if let Event::Received(frame) = event {
                got.push(frame.payload().to_vec());
            }
        });
        got
    }

    #[test]
    fn a_creature_file_has_the_layout_of_the_original() {
        assert_eq!(crc16(b"123456789"), 0x4B37);
        let creature = creature(0x1234);
        let file = encode_file(&creature, BADGE);
        assert_eq!(file.len(), FILE_LEN);
        assert_eq!(file[..6], [0xAA, 0xAA, 0xAA, 0xAA, 1, 0]);
        assert_eq!(file[6..14], [8, 7, 6, 5, 4, 3, 2, 1]);
        // The card has its ids in the other order.
        assert_eq!(file[14..19], [0xC3, 0x40, 3, 0x34, 0x12]);
        assert_eq!(file[872..874], [37, 5]);
        assert_eq!(file[888..895], [1, 0, 2, 0, 0x56, 0x34, 0x12]);
        assert_eq!(decode_file(&file), Some((creature, BADGE)));
        for at in 0..file.len() {
            let mut bad = file.clone();
            bad[at] ^= 1;
            assert_eq!(decode_file(&bad), None);
            assert_eq!(decode_file(&file[..at]), None);
        }
    }

    #[test]
    fn values_of_another_badge_are_brought_into_the_limits() {
        let change = |at: usize, value: u8| {
            let mut file = encode_file(&creature(1), BADGE);
            file[at] = value;
            let crc = crc16(&file[..FILE_LEN - 2]).to_le_bytes();
            file[FILE_LEN - 2..].copy_from_slice(&crc);
            decode_file(&file).map(|(creature, _)| creature)
        };
        assert_eq!(change(872, 0).unwrap().progress.level(), 1);
        assert_eq!(change(872, 255).unwrap().progress.level(), 100);
        assert_eq!(change(884, 0x80).unwrap().genes[0], -15);
        assert_eq!(change(886, 0x7F).unwrap().genes[2], 40);
        assert_eq!(change(888, 255).unwrap().progress.training(), [3, 0, 0, 0]);
        assert_eq!(change(16, 9), None);
        assert_eq!(change(4, 2), None);
    }

    #[test]
    fn frames_are_found_between_other_bytes() {
        let mut link = link(1);
        let me = link.id;
        let frame = |n: u8| sealed(6, 0x33, me, n, &[n]);
        let all = [&[0, MAGIC, 7, MAGIC][..], &frame(1), &[MAGIC], &frame(2)].concat();
        assert_eq!(receive(&mut link, 1000, &all), [[1], [2]]);
        // In two parts, then twice with the same number.
        let next = frame(3);
        assert!(receive(&mut link, 1050, &next[..5]).is_empty());
        assert_eq!(receive(&mut link, 1100, &next[5..]), [[3]]);
        assert!(receive(&mut link, 1150, &next).is_empty());
        // For another badge, or damaged.
        assert!(receive(&mut link, 1200, &sealed(6, 0x33, me ^ 1, 4, &[4])).is_empty());
        let mut bad = frame(5);
        bad[9] ^= 1;
        assert!(receive(&mut link, 1250, &bad).is_empty());
    }

    #[test]
    fn a_broken_frame_does_not_hide_the_next_one() {
        let mut link = link(1);
        let me = link.id;
        let long = sealed(4, 0x33, BROADCAST, 1, &[MAGIC; 900]);
        let short = sealed(6, 0x33, me, 2, &[2]);
        // Both in one tick: found once the line is silent.
        let both = [&long[..300], &short].concat();
        assert!(receive(&mut link, 1000, &both).is_empty());
        assert_eq!(receive(&mut link, 1050, &[]), [[2]]);
        // In two ticks with an empty one between them.
        assert!(receive(&mut link, 1100, &long[..300]).is_empty());
        assert!(receive(&mut link, 1150, &[]).is_empty());
        let short = sealed(6, 0x33, me, 3, &[3]);
        assert_eq!(receive(&mut link, 1200, &short), [[3]]);
    }

    #[test]
    fn a_frame_without_readback_is_sent_four_times() {
        let mut link = link(1);
        link.send(link.id, 9, 6, &[1]);
        let mut sent = Vec::new();
        let mut dropped = 0;
        for tick in 0..60 {
            let now = 10_000 + tick * TICK_MS;
            link.receive(now, &[], |_, event| {
                dropped += u32::from(matches!(event, Event::Dropped(_)));
            });
            if let Some(bytes) = link.poll(now) {
                sent.push((now, bytes));
                link.on_sent(now);
            }
        }
        let frames: Vec<&Vec<u8>> = sent.iter().map(|(_, b)| b).filter(|b| b[6] == 6).collect();
        assert_eq!((frames.len(), dropped), (4, 1));
        assert!(frames.iter().all(|f| *f == frames[0]));
        assert!(sent.windows(2).all(|w| w[1].0 - w[0].0 >= READBACK_MS));
        // With the readback it is sent once.
        let mut link = super::tests::link(1);
        link.send(link.id, 9, 6, &[2]);
        let mut now = 20_000;
        link.receive(now, &[], |_, _| {});
        let bytes = link.poll(now).unwrap();
        link.on_sent(now);
        now += TICK_MS;
        link.receive(now, &bytes, |_, _| panic!());
        assert!(link.is_idle());
    }

    #[test]
    fn a_busy_line_is_left_alone() {
        let mut link = link(1);
        link.send(link.id, 9, 6, &[1]);
        link.receive(10_000, &[1, 2, 3], |_, _| {});
        assert!(link.poll(10_000).is_none() && link.poll(10_099).is_none());
        assert!(link.poll(10_100).is_some());
    }

    #[test]
    fn badges_come_and_go() {
        let mut link = link(1);
        let mut beacon = vec![1, 2];
        beacon.extend(77u64.to_le_bytes());
        receive(
            &mut link,
            10_000,
            &sealed(BEACON, 0x33, BROADCAST, 1, &beacon),
        );
        assert_eq!(link.players().len(), 1);
        assert!(!link.players()[0].is_open(1));
        let kinds = |link: &Link| link.queue.iter().map(Frame::kind).collect::<Vec<u8>>();
        assert_eq!(kinds(&link), [BEACON]);
        // Its creature is asked for, once a second.
        link.poll(10_000);
        link.poll(10_050);
        assert_eq!(kinds(&link), [BEACON, REQUEST]);
        receive(&mut link, 15_000, &[]);
        assert_eq!(link.players().len(), 1);
        receive(&mut link, 15_001, &[]);
        assert!(link.players().is_empty());
        // Another badge has the same address.
        let old = link.id;
        receive(
            &mut link,
            15_050,
            &sealed(BEACON, old, BROADCAST, 1, &beacon),
        );
        assert_ne!(link.id, old);
    }

    #[test]
    fn a_flood_does_not_fill_the_memory() {
        let mut link = link(1);
        for i in 0..20_000u32 {
            let (sender, sequence) = (1 + (i % 254) as u8, (i / 254) as u8);
            let kind = [REQUEST, BEACON, CREATURE, 7][(i % 4) as usize];
            receive(
                &mut link,
                10_000,
                &sealed(kind, sender, BROADCAST, sequence, &[1; 10]),
            );
        }
        assert!(link.players().len() <= PLAYERS_MAX && link.queue.len() < 10);
    }
}
