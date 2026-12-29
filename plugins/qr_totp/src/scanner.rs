//! \file
//! \brief The register commands of the Hangzhou Grow GM6x scanners and the
//!        registers this plugin uses. Pure, host-testable.
//!
//! Writes change the running settings only; the scanner has its saved ones
//! back after a power cycle. [`save_command`] saves all running settings.

use alloc::vec::Vec;

/// Reading mode and lights ([`Settings::mode`]).
///
/// [`Settings::mode`]: crate::settings::Settings::mode
pub const REG_MODE: u16 = 0x0000;
/// Two registers: automatic sleep (bit 15) and the idle time before it in
/// 100 ms, high byte first.
pub const REG_SLEEP: u16 = 0x0007;
/// Brightness of the reading light, 1 to 99.
pub const REG_LIGHT_LEVEL: u16 = 0x0015;
/// First of the ring registers ([`Settings::ring_registers`]).
///
/// [`Settings::ring_registers`]: crate::settings::Settings::ring_registers
pub const REG_RING: u16 = 0x001B;
/// Character set of the codes in bits 5-4 and of the output in bits 3-2, `11` is
/// UTF-8. With `10` for the codes, which detects it, firmware V1.08 sends only
/// the first byte of the length header for a code of plain ASCII.
pub const REG_ENCODING: u16 = 0x000D;
pub const ENCODING_UTF8: u8 = 0x3C;
/// Bit 7: each scan goes out with a length header. Bits 3 and 2: a prefix and
/// an identifier of the code type go in front of the data.
pub const REG_OUTPUT: u16 = 0x0060;
pub const OUTPUT_FRAMED: u8 = 0x80;
pub const OUTPUT_TYPED: u8 = 0x0C;
/// Lengths of prefix (bits 7-4) and suffix, then the bytes of the prefix.
pub const REG_PREFIX: u16 = 0x0062;
pub const PREFIX_ONE_BYTE: u8 = 0x10;
/// First of the registers that choose the code types.
pub const REG_TYPES: u16 = 0x002E;
/// Most registers set by one command: a resting scanner with firmware V1.08
/// does not answer a command with 17 or more.
pub const WRITE_MAX: usize = 8;
/// All types on, from EAN-13 to Data Matrix: 1 reads a type, the pairs up to 255
/// are its shortest and longest length. Interleaved 2 of 5 needs a shortest one,
/// because a part of such a code also reads as a code. Off are the add-ons of EAN and UPC and
/// the variants of Code 39, which change how a plain code reads.
pub const ALL_TYPES: [u8; 33] = [
    1, 0, 0, // EAN-13 and its add-ons
    1, 0, 0, // EAN-8
    1, 0, 0, // UPC-A
    1, // UPC-E0
    1, 0, 0, // UPC-E1
    1, 0, 255, // Code 128
    1, 0, 0, 0, 255, // Code 39, Code 32, full ASCII
    1, 0, 255, // Code 93
    1, 0, 255, // Codabar
    1,   // QR
    1, 4, 255, // Interleaved 2 of 5
    1,   // PDF417
    1,   // Data Matrix
];

/// Bytes in front of the part the CRC covers, in commands and replies.
const HEAD_LEN: usize = 2;
const COMMAND_HEAD: [u8; HEAD_LEN] = [0x7E, 0x00];
const TYPE_READ: u8 = 0x07;
const TYPE_WRITE: u8 = 0x08;
const TYPE_SAVE: u8 = 0x09;
/// First byte of a reply.
pub const REPLY_MARK: u8 = 0x02;
/// Reply head, the type "succeeded" and the length: one data byte.
const REPLY_START: [u8; 4] = [REPLY_MARK, 0x00, 0x00, 0x01];
const REPLY_DATA_AT: usize = REPLY_START.len();
const REPLY_CRC_AT: usize = REPLY_DATA_AT + 1;
/// Bytes of a reply that carries one data byte.
pub const REPLY_LEN: usize = REPLY_CRC_AT + 2;

/// CRC-CCITT with polynomial 0x1021 and start value 0.
fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0, |crc, b| {
        (0..8).fold(crc ^ (u16::from(*b) << 8), |c, _| {
            (c << 1) ^ if c & 0x8000 != 0 { 0x1021 } else { 0 }
        })
    })
}

/// `count` is the length of `data` in a write, and 1 in a read.
fn command(kind: u8, count: u8, register: u16, data: &[u8]) -> Vec<u8> {
    let [hi, lo] = register.to_be_bytes();
    let body = [&[kind, count, hi, lo], data].concat();
    [&COMMAND_HEAD[..], &body, &crc16(&body).to_be_bytes()].concat()
}

/// The command that reads one register.
pub fn read_command(register: u16) -> Vec<u8> {
    command(TYPE_READ, 1, register, &[1])
}

/// The command that sets the registers from `register` on, at most 255, until
/// the scanner loses power.
pub fn write_command(register: u16, values: &[u8]) -> Vec<u8> {
    command(TYPE_WRITE, values.len() as u8, register, values)
}

/// The command that writes all running settings to the scanner's flash.
pub fn save_command() -> Vec<u8> {
    command(TYPE_SAVE, 1, 0, &[0])
}

/// Position and data byte of the first reply in `received`.
pub fn find_reply(received: &[u8]) -> Option<(usize, u8)> {
    received
        .windows(REPLY_LEN)
        .position(|w| {
            w.starts_with(&REPLY_START)
                && w[REPLY_CRC_AT..] == crc16(&w[HEAD_LEN..REPLY_CRC_AT]).to_be_bytes()
        })
        .map(|at| (at, received[at + REPLY_DATA_AT]))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Frames from the GM60 manual, sections 2.1.1 to 2.1.3.
    #[test]
    fn commands_match_the_manual() {
        assert_eq!(
            read_command(0x000A),
            [0x7E, 0x00, 0x07, 0x01, 0x00, 0x0A, 0x01, 0xEE, 0x8A]
        );
        assert_eq!(
            write_command(0x000A, &[0x3E]),
            [0x7E, 0x00, 0x08, 0x01, 0x00, 0x0A, 0x3E, 0x4C, 0xCF]
        );
        assert_eq!(
            save_command(),
            [0x7E, 0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0xDE, 0xC8]
        );
    }

    #[test]
    fn write_of_several_registers() {
        let bytes = write_command(REG_RING, &[0x0A, 0, 0, 0, 5]);
        let expected = [0x7E, 0, 8, 5, 0, 0x1B, 0x0A, 0, 0, 0, 5];
        assert_eq!(bytes[..11], expected);
        assert_eq!(bytes.len(), 13);
    }

    #[test]
    fn replies() {
        const READ: [u8; 7] = [0x02, 0x00, 0x00, 0x01, 0x3E, 0xE4, 0xAC];
        const WRITTEN: [u8; 7] = [0x02, 0x00, 0x00, 0x01, 0x00, 0x33, 0x31];
        assert_eq!(find_reply(&READ), Some((0, 0x3E)));
        assert_eq!(find_reply(&WRITTEN), Some((0, 0)));
        assert_eq!(find_reply(&[b"scan", &READ[..]].concat()), Some((4, 0x3E)));
        assert_eq!(find_reply(&READ[..6]), None);
        let broken = [0x02, 0x00, 0x00, 0x01, 0x3F, 0xE4, 0xAC];
        assert_eq!(find_reply(&broken), None);
    }
}
