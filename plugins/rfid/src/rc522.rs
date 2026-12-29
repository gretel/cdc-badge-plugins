//! \file
//! \brief Driver of the MFRC522 reader chip (NXP data sheet, rev. 3.9) and compatible ones on an I2C
//!        bus: ISO 14443 A tags.

use alloc::vec::Vec;

use cdc_badge_plugin::{i2c, time};

const ADDRESS: u8 = 0x28;
/// Values of the version register without a chip behind it. Compatible chips
/// have versions of their own.
const NO_VERSION: [u8; 2] = [0x00, 0xFF];

const REG_COMMAND: u8 = 0x01;
const REG_COM_IRQ: u8 = 0x04;
const REG_ERROR: u8 = 0x06;
const REG_STATUS2: u8 = 0x08;
const REG_FIFO_DATA: u8 = 0x09;
const REG_FIFO_LEVEL: u8 = 0x0A;
const REG_CONTROL: u8 = 0x0C;
const REG_BIT_FRAMING: u8 = 0x0D;
const REG_COLL: u8 = 0x0E;
const REG_TX_CONTROL: u8 = 0x14;
const REG_VERSION: u8 = 0x37;

const CMD_IDLE: u8 = 0x00;
const CMD_TRANSCEIVE: u8 = 0x0C;
const CMD_AUTHENTICATE: u8 = 0x0E;
const CMD_SOFT_RESET: u8 = 0x0F;

const FIFO_FLUSH: u8 = 0x80;
const START_SEND: u8 = 0x80;
const IRQ_CLEAR: u8 = 0x7F;
const IRQ_RX: u8 = 0x20;
const IRQ_IDLE: u8 = 0x10;
const IRQ_TIMER: u8 = 0x01;
/// Buffer overflow, parity and protocol errors.
const ERROR_MASK: u8 = 0x13;
const ERROR_COLLISION: u8 = 0x08;

/// Registers after a reset: a 25 ms answer timeout, 100 % ASK, the CRC preset
/// 6363h, the highest receiver gain and the antenna off.
const SETUP: [(u8, u8); 8] = [
    (0x2A, 0x80),
    (0x2B, 0xA9),
    (0x2C, 0x03),
    (0x2D, 0xE8),
    (0x15, 0x40),
    (0x11, 0x3D),
    (0x26, 0x70),
    (REG_TX_CONTROL, FIELD_OFF),
];
const FIELD_ON: u8 = 0x83;
const FIELD_OFF: u8 = 0x80;
/// The Crypto1 unit encrypts the exchange with the tag.
const CRYPTO_ON: u8 = 0x08;
const RESET_MS: u64 = 10;
/// Time a tag gets to start after the field comes on.
const POWER_UP_MS: u64 = 6;
/// Upper bound for one exchange, above the timeout of the chip.
const EXCHANGE_MS: u64 = 60;

const REQA: u8 = 0x26;
const WUPA: u8 = 0x52;
const SHORT_FRAME_BITS: u8 = 7;
/// Select commands of the three cascade levels.
const SELECT: [u8; 3] = [0x93, 0x95, 0x97];
const NVB_ANTICOLLISION: u8 = 0x20;
const NVB_SELECT: u8 = 0x70;
/// First byte of a UID part that continues on the next cascade level.
const CASCADE_TAG: u8 = 0x88;
const SAK_CASCADE: u8 = 0x04;

const CMD_READ: u8 = 0x30;
const CMD_WRITE_PAGE: u8 = 0xA2;
const CMD_WRITE_BLOCK: u8 = 0xA0;
const CMD_GET_VERSION: u8 = 0x60;
/// Originality signature and counters of NTAG21x and Ultralight EV1.
const CMD_READ_SIGNATURE: [u8; 2] = [0x3C, 0x00];
const CMD_READ_COUNTER: u8 = 0x39;
/// RATS for frames of up to 64 bytes, card identifier 0.
const CMD_RATS: [u8; 2] = [0xE0, 0x50];
/// First step of the authentication of an Ultralight C.
const CMD_CHALLENGE: [u8; 2] = [0x1A, 0x00];
/// Answer of 4 bits to a command that writes.
const ACK: u8 = 0x0A;
const ACK_BITS: u8 = 4;
pub const PAGE_LEN: usize = 4;
pub const READ_LEN: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The chip does not answer on the bus.
    Bus,
    /// Another plugin holds the pins of the bus.
    Held,
    /// No answer from a tag.
    Silent,
    /// More than one tag in the field.
    Collision,
    /// The tag refuses the command or the key.
    Refused,
    /// An answer with a wrong length, checksum or parity.
    Garbled,
}

pub type Result<T> = core::result::Result<T, Error>;

/// A tag in the field, selected.
#[derive(Debug, Clone)]
pub struct Card {
    pub atqa: [u8; 2],
    pub sak: u8,
    pub uid: Vec<u8>,
}

/// CRC_A of ISO 14443-3, low byte first.
pub fn crc_a(data: &[u8]) -> [u8; 2] {
    let mut crc = 0x6363u16;
    for &byte in data {
        let mut b = byte ^ crc as u8;
        b ^= b << 4;
        let b = u16::from(b);
        crc = crc >> 8 ^ b << 8 ^ b << 3 ^ b >> 4;
    }
    crc.to_le_bytes()
}

fn bus_error(e: cdc_badge_plugin::Error) -> Error {
    match e {
        cdc_badge_plugin::Error::Busy => Error::Held,
        _ => Error::Bus,
    }
}

fn pause(ms: u64) {
    let t0 = time::uptime_ms();
    while time::uptime_ms() - t0 < ms {}
}

/// Key of a MIFARE Classic sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    A = 0x60,
    B = 0x61,
}

#[derive(Clone, Copy)]
pub struct Reader {
    bus: u8,
}

impl Reader {
    /// Looks for the chip on `buses` and sets it up. The field stays off.
    /// `Err(Error::Held)` when there is none and a bus is in use.
    pub fn find(buses: &[u8]) -> Result<Self> {
        let mut failure = Error::Bus;
        for &bus in buses {
            match (Self { bus }).start() {
                Err(Error::Held) => failure = Error::Held,
                Err(_) => {}
                found => return found,
            }
        }
        Err(failure)
    }

    fn start(self) -> Result<Self> {
        if NO_VERSION.contains(&self.get(REG_VERSION)?) {
            return Err(Error::Bus);
        }
        self.set(REG_COMMAND, CMD_SOFT_RESET)?;
        pause(RESET_MS);
        for (register, value) in SETUP {
            self.set(register, value)?;
        }
        Ok(self)
    }

    fn get(&self, register: u8) -> Result<u8> {
        Ok(self.get_all(register, 1)?[0])
    }

    /// Reads the same register `count` times.
    fn get_all(&self, register: u8, count: usize) -> Result<Vec<u8>> {
        i2c::write_read(self.bus, ADDRESS, &[register], count).map_err(bus_error)
    }

    fn set(&self, register: u8, value: u8) -> Result<()> {
        self.send(&[register, value])
    }

    /// Writes all bytes after the first one to the register it names.
    fn send(&self, data: &[u8]) -> Result<()> {
        i2c::write(self.bus, ADDRESS, data).map_err(bus_error)
    }

    /// Switches the field on or off. Off resets every tag in it.
    pub fn field(&self, on: bool) -> Result<()> {
        self.set(REG_STATUS2, 0)?;
        self.set(REG_TX_CONTROL, if on { FIELD_ON } else { FIELD_OFF })?;
        if on {
            pause(POWER_UP_MS);
        }
        Ok(())
    }

    /// Sends `data`, the last byte with `last_bits` bits (0 for all 8), and
    /// returns the answer and the bits of its last byte.
    fn exchange(&self, data: &[u8], last_bits: u8) -> Result<(Vec<u8>, u8)> {
        self.load(data)?;
        self.set(REG_COMMAND, CMD_TRANSCEIVE)?;
        self.set(REG_BIT_FRAMING, START_SEND | last_bits)?;
        self.wait(IRQ_RX | IRQ_IDLE)?;
        let error = self.get(REG_ERROR)?;
        if error & ERROR_COLLISION != 0 {
            return Err(Error::Collision);
        }
        if error & ERROR_MASK != 0 {
            return Err(Error::Garbled);
        }
        let answer = match self.get(REG_FIFO_LEVEL)? {
            0 => Vec::new(),
            count => self.get_all(REG_FIFO_DATA, usize::from(count))?,
        };
        Ok((answer, self.get(REG_CONTROL)? & 0x07))
    }

    /// Stops the running command and fills the FIFO with `data`.
    fn load(&self, data: &[u8]) -> Result<()> {
        self.set(REG_COMMAND, CMD_IDLE)?;
        self.set(REG_COM_IRQ, IRQ_CLEAR)?;
        self.set(REG_FIFO_LEVEL, FIFO_FLUSH)?;
        let mut fifo = Vec::with_capacity(data.len() + 1);
        fifo.push(REG_FIFO_DATA);
        fifo.extend_from_slice(data);
        self.send(&fifo)
    }

    /// Waits for one of the interrupts `done`.
    fn wait(&self, done: u8) -> Result<()> {
        let t0 = time::uptime_ms();
        loop {
            let irq = self.get(REG_COM_IRQ)?;
            if irq & done != 0 {
                return Ok(());
            }
            if irq & IRQ_TIMER != 0 || time::uptime_ms() - t0 > EXCHANGE_MS {
                return Err(Error::Silent);
            }
        }
    }

    /// Sends a command with its checksum and returns the checked answer without it.
    pub fn command(&self, data: &[u8]) -> Result<Vec<u8>> {
        let mut frame = data.to_vec();
        frame.extend_from_slice(&crc_a(data));
        let (mut answer, bits) = self.exchange(&frame, 0)?;
        if bits == ACK_BITS {
            return Err(Error::Refused);
        }
        let body = answer.len().checked_sub(2).ok_or(Error::Garbled)?;
        if bits != 0 || answer[body..] != crc_a(&answer[..body]) {
            return Err(Error::Garbled);
        }
        answer.truncate(body);
        Ok(answer)
    }

    /// Wakes the tag in the field, also a halted one, and selects it.
    pub fn select(&self) -> Result<Card> {
        self.set(REG_STATUS2, 0)?;
        self.set(REG_COLL, 0x00)?;
        let (atqa, _) = match self.exchange(&[REQA], SHORT_FRAME_BITS) {
            Err(Error::Silent) => self.exchange(&[WUPA], SHORT_FRAME_BITS)?,
            other => other?,
        };
        let atqa = <[u8; 2]>::try_from(atqa.as_slice()).map_err(|_| Error::Garbled)?;
        let mut uid = Vec::new();
        for level in SELECT {
            let (part, _) = self.exchange(&[level, NVB_ANTICOLLISION], 0)?;
            let part = <[u8; 5]>::try_from(part.as_slice()).map_err(|_| Error::Garbled)?;
            if part.iter().fold(0, |x, b| x ^ b) != 0 {
                return Err(Error::Garbled);
            }
            let [a, b, c, d, check] = part;
            let sak = self.command(&[level, NVB_SELECT, a, b, c, d, check])?;
            let sak = *sak.first().ok_or(Error::Garbled)?;
            if sak & SAK_CASCADE == 0 {
                uid.extend_from_slice(&part[..4]);
                return Ok(Card { atqa, sak, uid });
            }
            if a != CASCADE_TAG {
                return Err(Error::Garbled);
            }
            uid.extend_from_slice(&part[1..4]);
        }
        Err(Error::Garbled)
    }

    /// Four pages of a Type 2 tag, or one block of a MIFARE Classic.
    pub fn read(&self, page: u8) -> Result<[u8; READ_LEN]> {
        let data = self.command(&[CMD_READ, page])?;
        <[u8; READ_LEN]>::try_from(data.as_slice()).map_err(|_| Error::Garbled)
    }

    /// Sends data that the tag answers with an acknowledge.
    fn confirm(&self, data: &[u8]) -> Result<()> {
        let mut frame = data.to_vec();
        frame.extend_from_slice(&crc_a(data));
        match self.exchange(&frame, 0)? {
            (answer, ACK_BITS) if answer == [ACK] => Ok(()),
            _ => Err(Error::Refused),
        }
    }

    pub fn write_page(&self, page: u8, data: [u8; PAGE_LEN]) -> Result<()> {
        let [a, b, c, d] = data;
        self.confirm(&[CMD_WRITE_PAGE, page, a, b, c, d])
    }

    /// Writes a block of a MIFARE Classic after [`Reader::authenticate`].
    pub fn write_block(&self, block: u8, data: &[u8; READ_LEN]) -> Result<()> {
        self.confirm(&[CMD_WRITE_BLOCK, block])?;
        self.confirm(data)
    }

    /// Opens the sector of `block`. After a wrong key the tag has to be
    /// selected again.
    pub fn authenticate(&self, card: &Card, block: u8, kind: KeyKind, key: &[u8; 6]) -> Result<()> {
        let uid = card.uid.last_chunk::<4>().ok_or(Error::Garbled)?;
        let mut data = alloc::vec![kind as u8, block];
        data.extend_from_slice(key);
        data.extend_from_slice(uid);
        self.load(&data)?;
        self.set(REG_COMMAND, CMD_AUTHENTICATE)?;
        match self.wait(IRQ_IDLE) {
            Ok(()) if self.get(REG_STATUS2)? & CRYPTO_ON != 0 => Ok(()),
            Ok(()) | Err(Error::Silent) => Err(Error::Refused),
            Err(e) => Err(e),
        }
    }

    /// The version bytes of an NTAG or Ultralight EV1.
    pub fn version(&self) -> Result<Vec<u8>> {
        self.command(&[CMD_GET_VERSION])
    }

    pub fn signature(&self) -> Result<Vec<u8>> {
        self.command(&CMD_READ_SIGNATURE)
    }

    /// Value of the counter `number`.
    pub fn counter(&self, number: u8) -> Result<u32> {
        match self.command(&[CMD_READ_COUNTER, number])?[..] {
            [a, b, c] => Ok(u32::from_le_bytes([a, b, c, 0])),
            _ => Err(Error::Garbled),
        }
    }

    /// The ATS of a card of ISO 14443-4.
    pub fn ats(&self) -> Result<Vec<u8>> {
        self.command(&CMD_RATS)
    }

    /// Whether the tag answers the authentication of an Ultralight C. It has to
    /// be selected again afterwards.
    pub fn has_challenge(&self) -> bool {
        self.command(&CMD_CHALLENGE).is_ok()
    }
}
