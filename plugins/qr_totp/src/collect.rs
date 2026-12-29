//! \file
//! \brief Cuts the byte stream of the scanner into complete scans and command
//!        replies. A code may hold line breaks of its own (vCard, calendar,
//!        text), so a line break never ends a scan: its length header does,
//!        or silence for a scan without one. Pure, host-testable.

use crate::scan::wipe;
use crate::scanner::{find_reply, REPLY_LEN, REPLY_MARK};
use alloc::vec::Vec;
use core::ops::Range;

/// Longest scan kept: the digits of the largest QR code (version 40, level L).
pub const MAX_SCAN: usize = 7089;
/// Header of a framed scan: 0x03 or 0x04, then the length, high byte first.
const HEADER_LEN: usize = 3;
const HEADER_MARKS: [u8; 2] = [0x03, 0x04];
/// Bytes held at most: a framed scan and a reply behind it.
const BUF_MAX: usize = HEADER_LEN + MAX_SCAN + REPLY_LEN;
/// Silence that ends a plain scan whose last byte is CR or LF. Must be longer
/// than one plugin tick plus the 125 ms in which the UART driver collects a
/// chunk at 9600 baud.
pub const TERMINATED_MS: u64 = 300;
/// Silence that ends any other plain scan, and an incomplete frame.
pub const IDLE_MS: u64 = 500;

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The bytes of one scan. They may hold a secret: wipe them.
    Scan(Vec<u8>),
    /// The data byte of a reply to a register command.
    Reply(u8),
    /// More bytes than any QR code holds.
    TooLong,
    /// A frame ended before its length.
    Incomplete,
}

/// The bytes received and not yet handed out.
#[derive(Default)]
pub struct Collector {
    buf: Vec<u8>,
    last_ms: u64,
    overflow: bool,
}

impl Collector {
    pub const fn new() -> Self {
        Self {
            buf: Vec::new(),
            last_ms: 0,
            overflow: false,
        }
    }

    /// Adds bytes read at `now_ms`.
    pub fn feed(&mut self, bytes: &[u8], now_ms: u64) {
        if bytes.is_empty() {
            return;
        }
        self.last_ms = now_ms;
        if self.overflow || self.buf.len() + bytes.len() > BUF_MAX {
            self.reset();
            self.overflow = true;
            return;
        }
        // The full size at once: a growing buffer leaves copies of a secret in
        // the freed memory.
        self.buf.reserve_exact(BUF_MAX - self.buf.len());
        self.buf.extend_from_slice(bytes);
    }

    /// The next event complete by `now_ms`. Call it after each [`feed`] until
    /// it returns `None`, and when nothing more waits.
    ///
    /// [`feed`]: Self::feed
    pub fn poll(&mut self, now_ms: u64) -> Option<Event> {
        let silence = now_ms.saturating_sub(self.last_ms);
        if self.overflow {
            if silence < IDLE_MS {
                return None;
            }
            self.overflow = false;
            return Some(Event::TooLong);
        }
        let last = *self.buf.last()?;
        let head = self.buf[0];
        if HEADER_MARKS.contains(&head) {
            if let Some(end) = self.frame_end().filter(|end| *end <= self.buf.len()) {
                let scan = self.buf[HEADER_LEN..end].to_vec();
                self.cut(0..end);
                return Some(Event::Scan(scan));
            }
        } else if let Some((at, data)) = find_reply(&self.buf) {
            self.cut(at..at + REPLY_LEN);
            return Some(Event::Reply(data));
        }
        let needed = match last {
            b'\r' | b'\n' => TERMINATED_MS,
            _ => IDLE_MS,
        };
        if HEADER_MARKS.contains(&head) || head == REPLY_MARK {
            if silence < IDLE_MS {
                return None;
            }
            self.reset();
            return Some(Event::Incomplete);
        }
        (silence >= needed).then(|| Event::Scan(core::mem::take(&mut self.buf)))
    }

    /// Nothing is half received by `now_ms` and nothing arrived lately, so the
    /// next bytes belong to a new scan.
    pub fn is_quiet(&self, now_ms: u64) -> bool {
        self.buf.is_empty()
            && !self.overflow
            && now_ms.saturating_sub(self.last_ms) >= TERMINATED_MS
    }

    /// When the last bytes came.
    pub fn last_rx_ms(&self) -> u64 {
        self.last_ms
    }

    /// End of the frame at the start of the buffer, once its length is there.
    fn frame_end(&self) -> Option<usize> {
        let length = self.buf.get(1..HEADER_LEN)?;
        Some(HEADER_LEN + usize::from(u16::from_be_bytes([length[0], length[1]])))
    }

    /// Removes a range and wipes the bytes left behind it.
    fn cut(&mut self, range: Range<usize>) {
        let left = self.buf.len() - range.len();
        self.buf.copy_within(range.end.., range.start);
        wipe(&mut self.buf[left..]);
        self.buf.truncate(left);
    }

    /// Wipes and forgets the bytes received so far.
    pub fn reset(&mut self) {
        wipe(&mut self.buf);
        self.buf.clear();
        self.overflow = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Acknowledged register write.
    const ACK: [u8; REPLY_LEN] = [0x02, 0x00, 0x00, 0x01, 0x00, 0x33, 0x31];

    fn scan(bytes: &[u8]) -> Option<Event> {
        Some(Event::Scan(bytes.to_vec()))
    }

    #[test]
    fn frame_ends_at_its_length_without_waiting() {
        let mut c = Collector::new();
        c.feed(b"\x04\x00\x05a\r\n", 0);
        assert_eq!(c.poll(0), None);
        c.feed(b"bc\x03\x00\x01x\x04", 50);
        assert_eq!(c.poll(50), scan(b"a\r\nbc"));
        assert_eq!(c.poll(50), scan(b"x"));
        assert_eq!(c.poll(50), None);
        c.feed(b"\x00\x01y", 100);
        assert_eq!(c.poll(100), scan(b"y"));
        assert_eq!(c.poll(10_000), None);
    }

    #[test]
    fn frame_length_has_two_bytes() {
        let mut c = Collector::new();
        c.feed(b"\x04\x01\x02", 0);
        c.feed(&[b'a'; 0x102], 10);
        assert_eq!(c.poll(10), scan(&[b'a'; 0x102]));
    }

    #[test]
    fn replies_and_frames_in_one_stream() {
        let mut c = Collector::new();
        c.feed(&[&ACK[..], b"\x04\x00\x02hi", &ACK, &ACK[..3]].concat(), 0);
        assert_eq!(c.poll(0), Some(Event::Reply(0)));
        assert_eq!(c.poll(0), scan(b"hi"));
        assert_eq!(c.poll(0), Some(Event::Reply(0)));
        assert_eq!(c.poll(0), None);
        c.feed(&ACK[3..], 10);
        assert_eq!(c.poll(10), Some(Event::Reply(0)));
        // A frame that contains a reply is one scan.
        c.feed(&[b"\x03\x00\x07", &ACK[..]].concat(), 20);
        assert_eq!(c.poll(20), scan(&ACK));
    }

    #[test]
    fn reply_behind_a_plain_scan() {
        let mut c = Collector::new();
        c.feed(&[b"plain", &ACK[..]].concat(), 0);
        assert_eq!(c.poll(0), Some(Event::Reply(0)));
        assert_eq!(c.poll(IDLE_MS - 1), None);
        assert_eq!(c.poll(IDLE_MS), scan(b"plain"));
    }

    #[test]
    fn quiet_only_between_scans() {
        let mut c = Collector::new();
        c.feed(b"\x04\x00\x02a", 1000);
        assert!(!c.is_quiet(1000 + TERMINATED_MS));
        c.feed(b"b", 1400);
        assert_eq!(c.poll(1400), scan(b"ab"));
        assert!(!c.is_quiet(1400 + TERMINATED_MS - 1));
        assert!(c.is_quiet(1400 + TERMINATED_MS));
    }

    #[test]
    fn incomplete_frame_is_dropped() {
        let mut c = Collector::new();
        c.feed(b"\x04\x00\x09abc\r", 0);
        assert_eq!(c.poll(IDLE_MS - 1), None);
        assert_eq!(c.poll(IDLE_MS), Some(Event::Incomplete));
        c.feed(b"\x04\x00\x01z", 2000);
        assert_eq!(c.poll(2000), scan(b"z"));
    }

    #[test]
    fn line_breaks_stay_inside_a_plain_scan() {
        let mut c = Collector::new();
        c.feed(b"BEGIN:VCARD\r\nFN:A\r", 0);
        assert_eq!(c.poll(TERMINATED_MS - 1), None);
        c.feed(b"\nEND:VCARD\r", 150);
        assert_eq!(c.poll(150 + TERMINATED_MS - 1), None);
        assert_eq!(
            c.poll(150 + TERMINATED_MS),
            scan(b"BEGIN:VCARD\r\nFN:A\r\nEND:VCARD\r")
        );
        assert_eq!(c.poll(10_000), None);
    }

    #[test]
    fn plain_scan_without_terminator_needs_longer_silence() {
        let mut c = Collector::new();
        c.feed(b"abc", 1000);
        assert_eq!(c.poll(1000 + TERMINATED_MS), None);
        assert_eq!(c.poll(1000 + IDLE_MS), scan(b"abc"));
    }

    #[test]
    fn largest_code_fits_and_more_is_refused() {
        let mut c = Collector::new();
        c.feed(&[b'1'; MAX_SCAN], 0);
        assert_eq!(c.poll(IDLE_MS), scan(&[b'1'; MAX_SCAN]));
        c.feed(&[b'1'; BUF_MAX], 0);
        c.feed(b"1", 10);
        c.feed(b"tail", 20);
        assert_eq!(c.poll(20 + IDLE_MS - 1), None);
        assert_eq!(c.poll(20 + IDLE_MS), Some(Event::TooLong));
        c.feed(b"next\r", 2000);
        assert_eq!(c.poll(2000 + IDLE_MS), scan(b"next\r"));
    }
}
