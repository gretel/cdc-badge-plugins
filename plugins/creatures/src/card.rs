//! \file
//! \brief Creature card: the record on the tag, its fields and its signature.
//!        Pure, host-testable.
//!
//! Format, type names and public key: https://codeberg.org/Mysteryhack/creature-code
//! (`read-creature/read-creature.py`), MIT, Copyright (c) 2026 Mysteryhack.

use crate::ndef::{self, Record};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;
use p192::ecdsa::signature::hazmat::PrehashVerifier;
use p192::ecdsa::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

/// Bytes of the user memory of an NTAG216, which starts at page 4.
pub const AREA_LEN: usize = 888;
pub const PAYLOAD_LEN: usize = 858;
/// Pixels of a side of the sprite.
pub const SPRITE_SIDE: usize = 38;

const RECORD_TNF: u8 = 4;
/// First and last record of its message.
#[cfg(test)]
const FLAGS_ONLY_RECORD: u8 = 0xC0;
const RECORD_TYPE: &[u8] = b"mysteryhack.com:cc1";

const EVENT_AT: usize = 0;
const KIND_AT: usize = 2;
const KIND_MASK: u8 = 0x0F;
const CREATURE_AT: usize = 3;
const SPRITE: Range<usize> = 9..731;
pub const SPRITE_LEN: usize = SPRITE.end - SPRITE.start;
const NAME: Range<usize> = 731..749;
pub const NAME_LEN: usize = NAME.end - NAME.start;
const TRAITS: [Range<usize>; 3] = [749..761, 761..773, 773..785];
const SECRET: Range<usize> = 785..809;
/// Bytes in front of the secret text.
pub const FRONT_LEN: usize = SECRET.start;
const SIGNED: Range<usize> = 0..809;
const SIGNATURE: Range<usize> = 809..857;

const ALPHABET: &[u8; 64] = b" ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-";

pub const KIND_NAMES: [&str; 8] = [
    "Default",
    "Blueprint",
    "CYBER",
    "Nature",
    "Fossil",
    "Ghost",
    "Daemon",
    "Fairy",
];

/// Uncompressed SEC1 point of the P-192 key that signs the cards.
const PUBLIC_KEY: [u8; 49] = [
    0x04, 0x49, 0xab, 0x5f, 0x34, 0x1e, 0xca, 0x43, 0x5b, 0xb3, 0xe1, 0xbf, 0x72, 0x1a, 0x09, 0xe0,
    0xf6, 0x8e, 0x24, 0xc8, 0xb4, 0xb8, 0xa3, 0xdc, 0xfd, 0x0a, 0x36, 0x0e, 0xdb, 0x16, 0xc0, 0xb4,
    0x40, 0x4c, 0x63, 0x68, 0x97, 0xf2, 0x52, 0x2a, 0xe9, 0x7b, 0xc7, 0x7f, 0xf1, 0xd6, 0x6e, 0x68,
    0x4e,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The tag has no readable NDEF message.
    Ndef(ndef::Error),
    /// The tag holds something else.
    NotACreature,
    /// A creature record with a wrong length or an unknown type.
    Broken,
}

/// Number of a badge, of which 24 bits count. 0 for an unknown one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadgeId(pub [u8; 3]);

impl BadgeId {
    pub const UNKNOWN: Self = Self([0; 3]);

    pub fn from_number(number: u32) -> Self {
        let [a, b, c, _] = number.to_le_bytes();
        Self([a, b, c])
    }

    /// Six hexadecimal digits, `None` for an unknown badge.
    pub fn text(self) -> Option<String> {
        let [a, b, c] = self.0;
        let number = u32::from_le_bytes([a, b, c, 0]);
        (self != Self::UNKNOWN).then(|| format!("{:06X}", number))
    }
}

/// Identity of a creature; two cards with the same id show the same creature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id {
    pub event: u16,
    pub creature: u16,
    /// Type, 1 to 8.
    pub kind: u8,
}

impl Id {
    pub const LEN: usize = 5;

    pub fn to_bytes(self) -> [u8; Self::LEN] {
        let ([a, b], [c, d]) = (self.event.to_be_bytes(), self.creature.to_be_bytes());
        [a, b, c, d, self.kind]
    }

    /// `None` for an unknown type.
    pub fn from_bytes([a, b, c, d, kind]: [u8; Self::LEN]) -> Option<Self> {
        (1..=KIND_NAMES.len())
            .contains(&usize::from(kind))
            .then_some(Self {
                event: u16::from_be_bytes([a, b]),
                creature: u16::from_be_bytes([c, d]),
                kind,
            })
    }

    pub fn kind_name(self) -> &'static str {
        KIND_NAMES[usize::from(self.kind) - 1]
    }
}

/// A payload of the right length with a known type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card(Box<[u8; PAYLOAD_LEN]>);

/// What a page of the organisers tells about a creature.
pub struct Facts<'a> {
    pub id: Id,
    pub sprite: &'a [u8; SPRITE_LEN],
    pub name: &'a str,
    pub traits: [&'a str; 3],
}

impl Card {
    pub fn from_facts(facts: &Facts) -> Option<Self> {
        let mut payload = [0; PAYLOAD_LEN];
        payload[EVENT_AT..EVENT_AT + 2].copy_from_slice(&facts.id.event.to_be_bytes());
        payload[KIND_AT] = facts.id.kind;
        payload[CREATURE_AT..CREATURE_AT + 2].copy_from_slice(&facts.id.creature.to_be_bytes());
        payload[SPRITE].copy_from_slice(facts.sprite);
        payload[NAME].copy_from_slice(&pack::<NAME_LEN>(facts.name));
        for (range, name) in TRAITS.into_iter().zip(facts.traits) {
            payload[range].copy_from_slice(&pack::<12>(name));
        }
        Self::from_payload(&payload)
    }

    /// The creature in the user memory of a tag, read from page 4 on.
    pub fn from_tag(area: &[u8]) -> Result<Self, Error> {
        let message = ndef::find_message(area)
            .map_err(Error::Ndef)?
            .ok_or(Error::NotACreature)?;
        match ndef::decode(message).map_err(Error::Ndef)?.as_slice() {
            [Record::Other {
                tnf: RECORD_TNF,
                kind,
                data,
            }] if kind == RECORD_TYPE => Self::from_payload(data).ok_or(Error::Broken),
            _ => Err(Error::NotACreature),
        }
    }

    pub fn from_payload(payload: &[u8]) -> Option<Self> {
        let card = Self(Box::new(payload.try_into().ok()?));
        (1..=KIND_NAMES.len())
            .contains(&usize::from(card.id().kind))
            .then_some(card)
    }

    pub fn payload(&self) -> &[u8; PAYLOAD_LEN] {
        &self.0
    }

    /// The user memory of a tag with this card alone, filled up with zeros.
    #[cfg(test)]
    pub fn user_memory(&self) -> Vec<u8> {
        user_memory(RECORD_TYPE, &self.0[..])
    }

    pub fn id(&self) -> Id {
        let number = |at: usize| u16::from_be_bytes([self.0[at], self.0[at + 1]]);
        Id {
            event: number(EVENT_AT),
            creature: number(CREATURE_AT),
            kind: self.0[KIND_AT] & KIND_MASK,
        }
    }

    /// Type for the rules of a battle. The original badge takes the whole byte, so
    /// a card that uses its upper half has none.
    pub fn battle_kind(&self) -> Option<u8> {
        Some(self.0[KIND_AT]).filter(|kind| (1..=KIND_NAMES.len()).contains(&usize::from(*kind)))
    }

    /// The bytes in front of the secret text.
    pub fn front(&self) -> &[u8; FRONT_LEN] {
        const { assert!(FRONT_LEN <= PAYLOAD_LEN) };
        // The array is longer than its front.
        self.0.first_chunk().unwrap_or(&[0; FRONT_LEN])
    }

    /// A card without a secret text and a signature.
    pub fn from_front(front: &[u8; FRONT_LEN]) -> Option<Self> {
        let mut payload = [0; PAYLOAD_LEN];
        payload[..FRONT_LEN].copy_from_slice(front);
        Self::from_payload(&payload)
    }

    pub fn kind_name(&self) -> &'static str {
        self.id().kind_name()
    }

    pub fn name(&self) -> String {
        unpack(&self.0[NAME])
    }

    /// Names of the three moves: strike, block, charge.
    pub fn traits(&self) -> [String; 3] {
        TRAITS.map(|range| unpack(&self.0[range]))
    }

    pub fn secret_bytes(&self) -> &[u8] {
        &self.0[SECRET]
    }

    /// The secret text; control characters show as a middle dot.
    pub fn secret(&self) -> String {
        String::from_utf8_lossy(&self.0[SECRET])
            .trim_end_matches('\0')
            .chars()
            .map(|c| if c.is_control() { '\u{b7}' } else { c })
            .collect()
    }

    /// Palette index of a sprite pixel, 0 to 15. `x` and `y` are below
    /// [`SPRITE_SIDE`].
    pub fn pixel(&self, x: usize, y: usize) -> u8 {
        let i = y * SPRITE_SIDE + x;
        let pair = self.0[SPRITE][i / 2];
        if i.is_multiple_of(2) {
            pair >> 4
        } else {
            pair & 0x0F
        }
    }

    /// SHA-256 of the signed part.
    fn digest(&self) -> [u8; 32] {
        Sha256::digest(&self.0[SIGNED]).into()
    }

    /// The card with an empty secret text. The signature is empty too, because
    /// it would confirm a guess of the text.
    pub fn without_secret(&self) -> Self {
        let mut payload = self.0.clone();
        payload[SECRET.start..].fill(0);
        Self(payload)
    }

    /// Whether the organisers signed the card. Slow: about 10 million WASM
    /// instructions.
    pub fn is_genuine(&self) -> bool {
        self.is_signed_by(&PUBLIC_KEY)
    }

    fn is_signed_by(&self, key: &[u8]) -> bool {
        let (Ok(key), Ok(signature)) = (
            VerifyingKey::from_sec1_bytes(key),
            Signature::from_slice(&self.0[SIGNATURE]),
        ) else {
            return false;
        };
        key.verify_prehash(&self.digest(), &signature).is_ok()
    }
}

/// The user memory of a tag with one record.
#[cfg(test)]
fn user_memory(kind: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut message = Vec::from([FLAGS_ONLY_RECORD | RECORD_TNF, kind.len() as u8]);
    message.extend((payload.len() as u32).to_be_bytes());
    message.extend(kind);
    message.extend(payload);
    // A payload of PAYLOAD_LEN fits with one byte to spare.
    let mut area = ndef::wrap(&message, AREA_LEN).unwrap_or_default();
    area.resize(AREA_LEN, 0);
    area
}

/// Text as [`unpack`] reads it. What is not in the alphabet is left out, what does
/// not fit is cut off.
pub fn pack<const N: usize>(text: &str) -> [u8; N] {
    let mut out = [0; N];
    let places = text
        .bytes()
        .filter_map(|c| ALPHABET.iter().position(|a| *a == c));
    for (i, place) in places.take(N * 8 / 6).enumerate() {
        for bit in (0..6).filter(|bit| place >> bit & 1 == 1) {
            let at = i * 6 + bit;
            out[at / 8] |= 1 << (at % 8);
        }
    }
    out
}

/// Text of 6-bit characters in one little-endian number, without outer spaces.
pub fn unpack(bytes: &[u8]) -> String {
    let text: Vec<u8> = bytes
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|c| {
            let bits = u32::from_le_bytes([c[0], c[1], c[2], 0]);
            [0, 6, 12, 18].map(|shift| ALPHABET[(bits >> shift & 63) as usize])
        })
        .collect();
    String::from_utf8_lossy(&text).trim().into()
}

/// Cards for the tests of all modules.
#[cfg(test)]
pub mod sample {
    use super::*;

    /// An unsigned card of type `kind`; pixel (x, y) has the colour (x + y) % 16.
    pub fn card(creature: u16, kind: u8) -> Card {
        let mut p = [0u8; PAYLOAD_LEN];
        p[..2].copy_from_slice(&0x40C3u16.to_be_bytes());
        p[KIND_AT] = kind;
        p[CREATURE_AT..CREATURE_AT + 2].copy_from_slice(&creature.to_be_bytes());
        for i in 0..SPRITE_SIDE * SPRITE_SIDE {
            let colour = ((i / SPRITE_SIDE + i % SPRITE_SIDE) % 16) as u8;
            p[SPRITE.start + i / 2] |= if i % 2 == 0 { colour << 4 } else { colour };
        }
        p[NAME].copy_from_slice(&pack::<NAME_LEN>("Null-Pointer 7"));
        for (range, name) in TRAITS
            .into_iter()
            .zip(["Segfault", "Guard Page", "Zz9-ABCDEFGHIJKL"])
        {
            p[range].copy_from_slice(&pack::<12>(name));
        }
        p[SECRET][..11].copy_from_slice("gr\u{fc}n\n12345".as_bytes());
        Card::from_payload(&p).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_gives_all_fields() {
        let area = user_memory(RECORD_TYPE, sample::card(0x1234, 3).payload());
        assert_eq!(area[..4], [0x03, 0xFF, 0x03, 0x73]);
        let card = Card::from_tag(&area).unwrap();
        let id = Id {
            event: 0x40C3,
            creature: 0x1234,
            kind: 3,
        };
        assert_eq!(card.id(), id);
        assert_eq!((card.kind_name(), card.battle_kind()), ("CYBER", Some(3)));
        assert_eq!(card.name(), "Null-Pointer 7");
        assert_eq!(
            card.traits(),
            ["Segfault", "Guard Page", "Zz9-ABCDEFGHIJKL"]
        );
        assert_eq!(card.secret(), "gr\u{fc}n\u{b7}12345");
        assert_eq!(
            [card.pixel(0, 0), card.pixel(1, 0), card.pixel(37, 37)],
            [0, 1, 10]
        );
    }

    #[test]
    fn a_rebuilt_memory_holds_the_same_card() {
        let card = sample::card(0x1234, 3);
        let area = card.user_memory();
        assert_eq!(area.len(), AREA_LEN);
        // The terminator takes the last byte.
        assert_eq!(area[AREA_LEN - 2..], [0, 0xFE]);
        assert_eq!(Card::from_tag(&area), Ok(card));
    }

    /// Key and signature of `sample::card(1, 1)`, made with OpenSSL.
    const TEST_KEY: [u8; 49] = [
        0x04, 0xad, 0x85, 0xb2, 0x3e, 0xc1, 0x87, 0x30, 0xb0, 0x6f, 0xcd, 0x3d, 0x12, 0x95, 0xd8,
        0x5c, 0xd2, 0x46, 0x22, 0x12, 0x4b, 0x99, 0x55, 0xd3, 0x28, 0x60, 0x03, 0x79, 0x83, 0x69,
        0x47, 0x47, 0x65, 0x7d, 0xe4, 0xc3, 0xe6, 0x33, 0xa2, 0xe2, 0x71, 0xfa, 0x8e, 0x30, 0x23,
        0x05, 0x1d, 0x74, 0x6a,
    ];
    const TEST_SIGNATURE: [u8; 48] = [
        0x55, 0xe9, 0x9d, 0x1d, 0xaa, 0x22, 0x95, 0x55, 0xfc, 0x2e, 0x71, 0x2b, 0x25, 0x18, 0x7b,
        0xe1, 0x8b, 0xf1, 0x38, 0x15, 0xbb, 0x86, 0x7c, 0x9c, 0xfa, 0x62, 0x1f, 0xcc, 0x24, 0xb1,
        0x39, 0xe4, 0x43, 0xeb, 0x2c, 0x44, 0x40, 0x3a, 0xc9, 0xca, 0x31, 0x6a, 0x07, 0x1b, 0x50,
        0x87, 0x60, 0xd0,
    ];

    #[test]
    fn signature_covers_the_signed_part() {
        let mut good = *sample::card(1, 1).payload();
        good[KIND_AT] |= 0xA0;
        good[SIGNATURE].copy_from_slice(&TEST_SIGNATURE);
        let signed = |p: &[u8]| Card::from_payload(p).unwrap().is_signed_by(&TEST_KEY);
        assert!(signed(&good));
        let card = Card::from_payload(&good).unwrap();
        assert!(!card.is_genuine());
        assert_eq!((card.id().kind, card.battle_kind()), (1, None));
        for (at, valid) in [
            (0, false),
            (808, false),
            (809, false),
            (856, false),
            (857, true),
        ] {
            let mut p = good;
            p[at] ^= 1;
            assert_eq!(signed(&p), valid, "byte {}", at);
        }
        good[SIGNATURE].fill(0);
        assert!(!signed(&good));
    }

    #[test]
    fn the_public_card_hides_only_the_secret() {
        let card = sample::card(1, 1);
        let public = card.without_secret();
        assert_eq!((public.id(), public.name()), (card.id(), card.name()));
        assert_eq!(public.traits(), card.traits());
        assert_eq!(public.secret(), "");
        assert!(public.payload()[SECRET.start..].iter().all(|b| *b == 0));
    }

    #[test]
    fn public_key_is_a_point_of_the_curve() {
        assert!(VerifyingKey::from_sec1_bytes(&PUBLIC_KEY).is_ok());
    }

    #[test]
    fn other_tags_are_no_creatures() {
        let good = sample::card(1, 1);
        let from = |kind: &[u8], payload: &[u8]| Card::from_tag(&user_memory(kind, payload));
        assert_eq!(
            from(b"mysteryhack.com:cc2", good.payload()),
            Err(Error::NotACreature)
        );
        assert_eq!(from(RECORD_TYPE, &good.payload()[1..]), Err(Error::Broken));
        for kind in [0, 9, 15] {
            let mut p = *good.payload();
            p[KIND_AT] = kind;
            assert_eq!(from(RECORD_TYPE, &p), Err(Error::Broken));
        }
        assert_eq!(Card::from_tag(&[0; AREA_LEN]), Err(Error::NotACreature));
        let area = user_memory(RECORD_TYPE, good.payload());
        for len in 0..area.len() {
            let _ = Card::from_tag(&area[..len]);
        }
        assert_eq!(
            Card::from_tag(&area[..500]),
            Err(Error::Ndef(ndef::Error::Truncated))
        );
    }

    #[test]
    fn texts_are_packed() {
        let name = |text: &str| unpack(&pack::<NAME_LEN>(text));
        assert_eq!(name("Zz9- A"), "Zz9- A");
        assert_eq!(name("<b>J\u{fc}rgen\n"), "bJrgen");
        assert_eq!(name(&"x".repeat(99)), "x".repeat(24));
    }

    #[test]
    fn a_card_from_facts() {
        let card = sample::card(0x1234, 3);
        let traits = card.traits();
        let facts = Facts {
            id: card.id(),
            sprite: card.payload()[SPRITE].try_into().unwrap(),
            name: &card.name(),
            traits: [&traits[0], &traits[1], &traits[2]],
        };
        let built = Card::from_facts(&facts).unwrap();
        assert_eq!(built.front(), card.front());
        assert_eq!(built.secret(), "");
        assert_eq!(Card::from_front(card.front()), Some(built));
        assert_eq!(Id::from_bytes(card.id().to_bytes()), Some(card.id()));
        assert_eq!(Id::from_bytes([1, 2, 3, 4, 9]), None);
    }

    #[test]
    fn any_text_bytes_decode() {
        let mut p = *sample::card(1, 1).payload();
        p[9..809].fill(0xFF);
        let card = Card::from_payload(&p).unwrap();
        assert_eq!(card.name(), "-".repeat(24));
        assert_eq!(card.secret().chars().count(), 24);
        p[9..809].fill(0);
        let empty = Card::from_payload(&p).unwrap();
        assert_eq!(
            (empty.name(), empty.secret()),
            (String::new(), String::new())
        );
    }
}
