//! \file
//! \brief What kind of ISO 14443 A tag answered, and which part of its memory
//!        belongs to the user. Pure, host-testable.
//!
//! The rules follow NXP AN10833: the ATQA is not evaluated, GET_VERSION
//! decides where a tag supports it, the SAK decides for the others.

use core::ops::RangeInclusive;

/// Bytes of a page of a Type 2 tag.
pub const PAGE_SIZE: usize = 4;

/// UID lengths of ISO 14443-3.
pub const UID_LENGTHS: [usize; 3] = [4, 7, 10];

const NXP: u8 = 0x04;

/// SAK bits: UID not complete, ISO 14443-4 supported.
const SAK_CASCADE: u8 = 0x04;
const SAK_ISO_DEP: u8 = 0x20;

/// Format and interface bytes in the ATS of a DESFire, after the length byte: card,
/// JCOP and JCOP3.
const DESFIRE_ATS: [[u8; 4]; 3] = [
    [0x75, 0x77, 0x81, 0x02],
    [0x75, 0xF7, 0xB1, 0x02],
    [0x78, 0x77, 0x71, 0x02],
];

/// The value of each kind identifies it in a stored dump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Unknown = 0,
    ClassicMini = 1,
    Classic1k = 2,
    Classic4k = 3,
    /// MIFARE Plus in security level 2.
    Plus = 4,
    DesFire = 5,
    /// Any other card with ISO 14443-4: bank cards, passports, phones.
    IsoDep = 6,
    /// Type 2 tag of an unknown model.
    Type2 = 7,
    Ultralight = 16,
    UltralightC = 17,
    UltralightEv1Small = 18,
    UltralightEv1Large = 19,
    Ntag210 = 20,
    Ntag212 = 21,
    Ntag213 = 22,
    Ntag215 = 23,
    Ntag216 = 24,
}

/// Models with a known page map, the only ones a dump can come from.
const MAPPED: [Kind; 9] = [
    Kind::Ultralight,
    Kind::UltralightC,
    Kind::UltralightEv1Small,
    Kind::UltralightEv1Large,
    Kind::Ntag210,
    Kind::Ntag212,
    Kind::Ntag213,
    Kind::Ntag215,
    Kind::Ntag216,
];

/// Tags of one family have the same layout and differ in size only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Ultralight,
    UltralightC,
    UltralightEv1,
    Ntag21x,
}

/// What the plugin can do with the memory of a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    None,
    Read,
    ReadWrite,
}

/// Memory in pages of 4 bytes, for MIFARE Classic in blocks of 16 bytes. The
/// user blocks of a MIFARE Classic include the sector trailers with the keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub units: u16,
    pub first_user: u8,
    pub last_user: u8,
}

impl Memory {
    pub fn user(&self) -> RangeInclusive<u8> {
        self.first_user..=self.last_user
    }
}

/// What a tag answered.
#[derive(Debug, Clone, Copy, Default)]
pub struct Answers<'a> {
    /// SAK of the last cascade level.
    pub sak: u8,
    pub uid: &'a [u8],
    /// Answer to GET_VERSION (60h) without the CRC. For ISO 14443-4 cards the
    /// 7 bytes of the first frame without its status.
    pub version: Option<&'a [u8]>,
    /// The tag answered AUTHENTICATE (1Ah) with a challenge.
    pub authenticates: bool,
    /// Whole ATS with its length byte, without the CRC.
    pub ats: Option<&'a [u8]>,
}

impl Kind {
    pub fn of(tag: &Answers) -> Self {
        if tag.sak & SAK_CASCADE != 0 {
            return Kind::Unknown;
        }
        if tag.sak & SAK_ISO_DEP != 0 {
            return iso_dep(tag);
        }
        match tag.sak {
            0x00 => type2(tag),
            0x08 | 0x88 => Kind::Classic1k,
            0x09 => Kind::ClassicMini,
            0x18 => Kind::Classic4k,
            0x10 | 0x11 => Kind::Plus,
            _ => Kind::Unknown,
        }
    }

    /// Kind of a stored dump.
    pub fn from_id(id: u8) -> Option<Self> {
        MAPPED.into_iter().find(|k| k.id() == id)
    }

    pub fn id(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Unknown => "Unknown",
            Kind::ClassicMini => "MIFARE Mini",
            Kind::Classic1k => "MIFARE Classic 1K",
            Kind::Classic4k => "MIFARE Classic 4K",
            Kind::Plus => "MIFARE Plus",
            Kind::DesFire => "MIFARE DESFire",
            Kind::IsoDep => "ISO 14443-4",
            Kind::Type2 => "Type 2",
            Kind::Ultralight => "Ultralight",
            Kind::UltralightC => "Ultralight C",
            Kind::UltralightEv1Small => "Ultralight EV1 48",
            Kind::UltralightEv1Large => "Ultralight EV1 128",
            Kind::Ntag210 => "NTAG210",
            Kind::Ntag212 => "NTAG212",
            Kind::Ntag213 => "NTAG213",
            Kind::Ntag215 => "NTAG215",
            Kind::Ntag216 => "NTAG216",
        }
    }

    pub fn memory(self) -> Option<Memory> {
        let (units, first_user, last_user) = match self {
            Kind::Unknown | Kind::Plus | Kind::DesFire | Kind::IsoDep | Kind::Type2 => return None,
            Kind::ClassicMini => (20, 1, 19),
            Kind::Classic1k => (64, 1, 63),
            Kind::Classic4k => (256, 1, 255),
            Kind::Ultralight => (16, 4, 15),
            Kind::UltralightC => (48, 4, 39),
            Kind::UltralightEv1Small | Kind::Ntag210 => (20, 4, 15),
            Kind::UltralightEv1Large | Kind::Ntag212 => (41, 4, 35),
            Kind::Ntag213 => (45, 4, 39),
            Kind::Ntag215 => (135, 4, 129),
            Kind::Ntag216 => (231, 4, 225),
        };
        Some(Memory {
            units,
            first_user,
            last_user,
        })
    }

    pub fn family(self) -> Option<Family> {
        match self {
            Kind::Ultralight => Some(Family::Ultralight),
            Kind::UltralightC => Some(Family::UltralightC),
            Kind::UltralightEv1Small | Kind::UltralightEv1Large => Some(Family::UltralightEv1),
            Kind::Ntag210 | Kind::Ntag212 | Kind::Ntag213 | Kind::Ntag215 | Kind::Ntag216 => {
                Some(Family::Ntag21x)
            }
            _ => None,
        }
    }

    pub fn access(self) -> Access {
        match self {
            Kind::Type2 => Access::Read,
            _ if self.family().is_some() => Access::ReadWrite,
            _ => Access::None,
        }
    }
}

fn iso_dep(tag: &Answers) -> Kind {
    let by_version = matches!(tag.version, Some([NXP, product, ..]) if product & 0x0F == 0x01);
    let by_ats = tag
        .ats
        .and_then(|ats| ats.get(1..5))
        .is_some_and(|head| DESFIRE_ATS.iter().any(|known| known == head));
    if by_version || by_ats {
        Kind::DesFire
    } else {
        Kind::IsoDep
    }
}

/// An NXP tag without GET_VERSION and AUTHENTICATE counts as an Ultralight.
/// shortcut: NTAG203 is taken for an Ultralight, probe page 41 to tell them apart.
fn type2(tag: &Answers) -> Kind {
    match tag.version {
        Some(&[0x00, NXP, product, _, 0x01, _, size, 0x03]) => match (product, size) {
            (0x03, 0x0B) => Kind::UltralightEv1Small,
            (0x03, 0x0E) => Kind::UltralightEv1Large,
            (0x04, 0x0B) => Kind::Ntag210,
            (0x04, 0x0E) => Kind::Ntag212,
            (0x04, 0x0F) => Kind::Ntag213,
            (0x04, 0x11) => Kind::Ntag215,
            (0x04, 0x13) => Kind::Ntag216,
            _ => Kind::Type2,
        },
        Some(_) => Kind::Type2,
        None if manufacturer_code(tag.uid) != Some(NXP) => Kind::Type2,
        None if tag.authenticates => Kind::UltralightC,
        None => Kind::Ultralight,
    }
}

/// UIDs of 4 bytes carry no manufacturer code.
fn manufacturer_code(uid: &[u8]) -> Option<u8> {
    match uid.len() {
        7 | 10 => uid.first().copied(),
        _ => None,
    }
}

/// Manufacturer by the register of ISO/IEC 7816-6.
pub fn manufacturer(uid: &[u8]) -> Option<&'static str> {
    Some(match manufacturer_code(uid)? {
        0x02 => "STMicroelectronics",
        NXP => "NXP",
        0x05 => "Infineon",
        0x07 => "Texas Instruments",
        0x0E => "Samsung",
        0x1D => "Fudan",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UID: [u8; 7] = [0x04, 0xE1, 0x41, 0x12, 0x4C, 0x28, 0x80];

    fn kind(sak: u8, version: Option<&[u8]>) -> Kind {
        Kind::of(&Answers {
            sak,
            uid: &UID,
            version,
            ..Default::default()
        })
    }

    #[test]
    fn get_version_of_the_data_sheets() {
        for (product, subtype, size, expected) in [
            (3, 1, 0x0B, Kind::UltralightEv1Small),
            (3, 2, 0x0E, Kind::UltralightEv1Large),
            (4, 1, 0x0B, Kind::Ntag210),
            (4, 1, 0x0E, Kind::Ntag212),
            (4, 2, 0x0F, Kind::Ntag213),
            (4, 2, 0x11, Kind::Ntag215),
            (4, 2, 0x13, Kind::Ntag216),
        ] {
            let version = [0, 4, product, subtype, 1, 0, size, 3];
            assert_eq!(kind(0, Some(&version)), expected);
            assert_eq!(expected.access(), Access::ReadWrite);
            assert_eq!(Kind::from_id(expected.id()), Some(expected));
        }
    }

    #[test]
    fn foreign_versions_are_read_only() {
        let i2c_plus = [0, 4, 4, 5, 2, 1, 0x13, 3];
        for version in [&i2c_plus[..], &i2c_plus[..3], &[]] {
            assert_eq!(kind(0, Some(version)), Kind::Type2);
        }
        assert_eq!(Kind::Type2.access(), Access::Read);
        assert_eq!(Kind::Type2.memory(), None);
    }

    #[test]
    fn sak_decides_without_a_version() {
        assert_eq!(kind(0x00, None), Kind::Ultralight);
        assert_eq!(kind(0x08, None), Kind::Classic1k);
        assert_eq!(kind(0x09, None), Kind::ClassicMini);
        assert_eq!(kind(0x18, None), Kind::Classic4k);
        assert_eq!(kind(0x10, None), Kind::Plus);
        assert_eq!(kind(0x04, None), Kind::Unknown);
        assert_eq!(kind(0x40, None), Kind::Unknown);
        assert_eq!(kind(0x28, None), Kind::IsoDep);
        let mut tag = Answers {
            uid: &UID,
            authenticates: true,
            ..Default::default()
        };
        assert_eq!(Kind::of(&tag), Kind::UltralightC);
        tag.uid = &[0x05, 1, 2, 3, 4, 5, 6];
        assert_eq!(Kind::of(&tag), Kind::Type2);
    }

    #[test]
    fn desfire_and_other_cards() {
        let with_ats = |ats| {
            Kind::of(&Answers {
                sak: 0x20,
                uid: &UID,
                ats: Some(ats),
                ..Default::default()
            })
        };
        assert_eq!(
            with_ats(&[0x06, 0x75, 0x77, 0x81, 0x02, 0x80]),
            Kind::DesFire
        );
        assert_eq!(with_ats(&[0x05, 0x78, 0x80, 0x70, 0x02]), Kind::IsoDep);
        assert_eq!(with_ats(&[0x01]), Kind::IsoDep);
        assert_eq!(with_ats(&[]), Kind::IsoDep);
        let version = [4, 1, 1, 0x12, 0, 0x16, 5];
        assert_eq!(kind(0x20, Some(&version)), Kind::DesFire);
        assert_eq!(Kind::IsoDep.access(), Access::None);
    }

    #[test]
    fn only_long_uids_name_the_manufacturer() {
        assert_eq!(manufacturer(&UID), Some("NXP"));
        assert_eq!(manufacturer(&UID[..4]), None);
        assert_eq!(manufacturer(&[]), None);
    }

    #[test]
    fn ids_of_dumps_are_mapped_kinds() {
        for id in 0..=u8::MAX {
            if let Some(kind) = Kind::from_id(id) {
                let memory = kind.memory().unwrap();
                assert!(u16::from(memory.last_user) < memory.units);
                assert!(kind.family().is_some());
            }
        }
        assert_eq!(Kind::from_id(Kind::Classic1k.id()), None);
    }
}
