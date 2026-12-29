//! \file
//! \brief Holds back a code the scanner reads again and again while it stays
//!        in front of it. Pure, host-testable.

use crate::collect::Event;

/// A read of the same code within this time of its last read counts as the
/// same pass in front of the scanner. Must be longer than the interval at
/// which the scanner reads the same code again in continuous mode.
pub const GAP_MS: u64 = 5000;
/// Codes watched at a time, for several of them in front of the scanner and
/// for reads that fail now and then.
const WATCHED: usize = 4;

/// What was read, as a hash, so that no secret stays here, and when last.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    hash: u64,
    last_ms: u64,
}

#[derive(Default)]
pub struct RepeatGuard {
    seen: [Option<Seen>; WATCHED],
}

/// FNV-1a, 64 bits.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01B3)
    })
}

impl RepeatGuard {
    pub const fn new() -> Self {
        Self {
            seen: [None; WATCHED],
        }
    }

    /// `true` for the first of a run of equal events, `false` while it goes on.
    /// Each repeat restarts the gap at `now_ms`.
    pub fn admits(&mut self, event: &Event, now_ms: u64) -> bool {
        let hash = match event {
            Event::Scan(bytes) => hash(bytes),
            Event::TooLong => 1,
            Event::Incomplete => 2,
            Event::Reply(_) => return true,
        };
        let now = Some(Seen {
            hash,
            last_ms: now_ms,
        });
        let known = |s: &&mut Option<Seen>| s.is_some_and(|s| s.hash == hash);
        if let Some(slot) = self.seen.iter_mut().find(known) {
            let last_ms = slot.map_or(0, |s| s.last_ms);
            *slot = now;
            return now_ms.saturating_sub(last_ms) >= GAP_MS;
        }
        // An empty slot, else the one not seen for the longest time.
        if let Some(slot) = self.seen.iter_mut().min_by_key(|s| s.map(|s| s.last_ms)) {
            *slot = now;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::{Collector, IDLE_MS, MAX_SCAN};
    use alloc::vec::Vec;

    /// Interval at which the scanner reads a held code again.
    const REREAD_MS: u64 = 1000;

    fn scan(text: &str) -> Event {
        Event::Scan(text.as_bytes().to_vec())
    }

    /// Bytes as the scanner sends them, with the length header.
    fn frame(text: &str) -> Vec<u8> {
        let length = (text.len() as u16).to_be_bytes();
        [&[0x04], &length[..], text.as_bytes()].concat()
    }

    /// Admitted events while the scanner sends `reads` in turn for a minute.
    fn admitted(reads: &[Vec<u8>]) -> usize {
        let (mut rx, mut guard) = (Collector::new(), RepeatGuard::new());
        let mut count = 0;
        for i in 0..60 {
            let start = i * REREAD_MS;
            rx.feed(&reads[i as usize % reads.len()], start);
            for now in [start, start + IDLE_MS] {
                while let Some(event) = rx.poll(now) {
                    count += usize::from(guard.admits(&event, now));
                }
            }
        }
        count
    }

    #[test]
    fn held_code_of_any_kind_counts_once() {
        for text in [
            "hello",
            "https://example.org/",
            "WIFI:T:WPA;S:net;P:secret;;",
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:A\r\nEND:VCARD\r\n",
            "MECARD:N:Doe,Jane;;",
            "otpauth://totp/Test:alice?secret=JBSWY3DPEHPK3PXP&issuer=Test",
            "otpauth://totp/Test:alice?issuer=Test",
            "otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP&counter=1",
            "otpauth-migration://offline?data=AAAA",
        ] {
            assert_eq!(admitted(&[frame(text)]), 1, "{}", text);
            assert_eq!(admitted(&[text.as_bytes().to_vec()]), 1, "{}", text);
        }
    }

    #[test]
    fn failing_reads_count_once() {
        let too_long = alloc::vec![b'1'; MAX_SCAN + 100];
        let cut = frame("hello")[..5].to_vec();
        assert_eq!(admitted(&[too_long]), 1);
        assert_eq!(admitted(&[cut.clone()]), 1);
        // A held code with a failing read now and then: one of each.
        assert_eq!(admitted(&[frame("hello"), frame("hello"), cut]), 2);
    }

    #[test]
    fn two_codes_side_by_side_count_once_each() {
        assert_eq!(admitted(&[frame("a"), frame("b")]), 2);
    }

    #[test]
    fn code_passes_again_after_the_gap() {
        let mut g = RepeatGuard::new();
        assert!(g.admits(&scan("a"), 0));
        assert!(!g.admits(&scan("a"), GAP_MS - 1));
        assert!(g.admits(&scan("b"), GAP_MS));
        assert!(g.admits(&scan("a"), 2 * GAP_MS - 1));
    }

    #[test]
    fn the_code_seen_longest_ago_makes_room() {
        let mut g = RepeatGuard::new();
        for (i, text) in ["a", "b", "c", "d", "e"].into_iter().enumerate() {
            assert!(g.admits(&scan(text), i as u64));
        }
        assert!(!g.admits(&scan("b"), 10));
        assert!(g.admits(&scan("a"), 11));
    }

    #[test]
    fn replies_always_pass() {
        let mut g = RepeatGuard::new();
        assert!(g.admits(&Event::Reply(0), 0) && g.admits(&Event::Reply(0), 1));
    }
}
