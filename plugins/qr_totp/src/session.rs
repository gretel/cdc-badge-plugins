//! \file
//! \brief Sends a list of register commands to the scanner one after the
//!        other, without waiting: the caller asks for the next step on every
//!        tick and hands in the replies. Pure, host-testable.

use crate::scanner::{read_command, save_command, write_command, REG_ENCODING};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// Silence after which the scanner counts as not answering.
pub const REPLY_SILENCE_MS: u64 = 400;
/// Times a command is sent again: a scanner that is reading a code can miss one.
const RETRIES: u8 = 2;
/// Longest wait for a reply while scans keep coming in.
pub const REPLY_MAX_MS: u64 = 3000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Sets the registers from the first one on.
    Write(u16, Vec<u8>),
    /// Sets or clears bits of a register and leaves its other bits.
    Bits { register: u16, bits: u8, on: bool },
    /// Saves all running settings in the scanner.
    Save,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing to do now.
    Wait,
    /// Bytes to send to the scanner.
    Send(Vec<u8>),
    /// The scanner took every command.
    Done,
    /// The scanner does not answer; the rest is dropped.
    Failed,
}

#[derive(Default)]
pub struct Session {
    ops: VecDeque<Op>,
    running: bool,
    /// New value of the register a [`Op::Bits`] has read.
    value: Option<u8>,
    sent_ms: Option<u64>,
    /// The reply that is due belongs to a dropped command.
    stale: bool,
    /// See [`Session::found_reset`].
    found_reset: bool,
    /// Times the present command was sent again.
    retries: u8,
}

impl Session {
    pub const fn new() -> Self {
        Self {
            ops: VecDeque::new(),
            running: false,
            value: None,
            sent_ms: None,
            stale: false,
            found_reset: false,
            retries: 0,
        }
    }

    /// Starts with new commands in place of those not sent yet.
    pub fn start(&mut self, ops: Vec<Op>) {
        self.ops = ops.into();
        self.running = true;
        self.value = None;
        self.retries = 0;
        self.stale = self.sent_ms.is_some();
    }

    /// The scanner did not have the character set that every session sets, so
    /// it runs on settings that this plugin never saved.
    pub fn found_reset(&self) -> bool {
        self.found_reset
    }

    /// Takes the data byte of a reply.
    pub fn reply(&mut self, data: u8) {
        if self.sent_ms.take().is_none() || core::mem::take(&mut self.stale) {
            return;
        }
        self.retries = 0;
        if let (Some(Op::Bits { register, bits, on }), None) = (self.ops.front(), self.value) {
            let new = if *on { data | bits } else { data & !bits };
            if new != data {
                self.found_reset |= *register == REG_ENCODING;
                self.value = Some(new);
                return;
            }
        }
        self.value = None;
        self.ops.pop_front();
    }

    /// The next step at `now_ms`; `last_rx_ms` is when the scanner sent
    /// something last.
    pub fn step(&mut self, now_ms: u64, last_rx_ms: u64) -> Step {
        if let Some(sent) = self.sent_ms {
            let silence = now_ms.saturating_sub(sent.max(last_rx_ms));
            if silence < REPLY_SILENCE_MS && now_ms.saturating_sub(sent) < REPLY_MAX_MS {
                return Step::Wait;
            }
            if self.retries == RETRIES {
                *self = Self::new();
                return Step::Failed;
            }
            self.retries += 1;
            self.sent_ms = None;
            self.stale = false;
        }
        if !self.running {
            return Step::Wait;
        }
        let bytes = match (self.ops.front(), self.value) {
            (None, _) => {
                self.running = false;
                return Step::Done;
            }
            (Some(Op::Write(register, values)), _) => write_command(*register, values),
            (Some(Op::Save), _) => save_command(),
            (Some(Op::Bits { register, .. }), None) => read_command(*register),
            (Some(Op::Bits { register, .. }), Some(new)) => write_command(*register, &[new]),
        };
        self.sent_ms = Some(now_ms);
        Step::Send(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn bits(on: bool) -> Op {
        Op::Bits {
            register: 0x60,
            bits: 0x80,
            on,
        }
    }

    #[test]
    fn one_command_at_a_time() {
        let mut s = Session::new();
        assert_eq!(s.step(0, 0), Step::Wait);
        s.start(vec![Op::Write(7, vec![1, 2]), bits(true)]);
        assert_eq!(s.step(0, 0), Step::Send(write_command(7, &[1, 2])));
        assert_eq!(s.step(50, 0), Step::Wait);
        s.reply(0);
        assert_eq!(s.step(100, 60), Step::Send(read_command(0x60)));
        s.reply(0x01);
        assert_eq!(s.step(150, 110), Step::Send(write_command(0x60, &[0x81])));
        s.reply(0);
        assert_eq!(s.step(200, 160), Step::Done);
        assert_eq!(s.step(250, 160), Step::Wait);
    }

    #[test]
    fn bits_that_are_set_are_not_written() {
        let mut s = Session::new();
        s.start(vec![bits(true), bits(false)]);
        s.step(0, 0);
        s.reply(0x80);
        assert_eq!(s.step(50, 10), Step::Send(read_command(0x60)));
        s.reply(0x00);
        assert_eq!(s.step(100, 60), Step::Done);
    }

    #[test]
    fn a_scanner_without_the_character_set_was_reset() {
        let encoding = Op::Bits {
            register: REG_ENCODING,
            bits: 0x0C,
            on: true,
        };
        for (register, reset) in [(0xA0, true), (0xAC, false)] {
            let mut s = Session::new();
            s.start(vec![encoding.clone(), bits(true)]);
            s.step(0, 0);
            s.reply(register);
            assert_eq!(s.found_reset(), reset);
        }
        let mut s = Session::new();
        s.start(vec![bits(true)]);
        s.step(0, 0);
        s.reply(0);
        assert!(!s.found_reset());
    }

    #[test]
    fn save_comes_after_the_settings() {
        let mut s = Session::new();
        s.start(vec![Op::Write(7, vec![1]), Op::Save]);
        assert_eq!(s.step(0, 0), Step::Send(write_command(7, &[1])));
        s.reply(0);
        assert_eq!(s.step(50, 10), Step::Send(save_command()));
        s.reply(0);
        assert_eq!(s.step(100, 60), Step::Done);
    }

    #[test]
    fn no_answer_fails_after_silence() {
        let mut s = Session::new();
        s.start(vec![bits(true)]);
        s.step(1000, 0);
        // A scan that is coming in extends the wait, but not for ever.
        assert_eq!(s.step(1399, 0), Step::Wait);
        assert_eq!(s.step(1500, 1450), Step::Wait);
        let mut now = 1000 + REPLY_MAX_MS;
        for _ in 0..RETRIES {
            assert_eq!(s.step(now, now - 10), Step::Send(read_command(0x60)));
            now += REPLY_MAX_MS;
        }
        assert_eq!(s.step(now, now - 10), Step::Failed);
        assert_eq!(s.step(now + 9000, 0), Step::Wait);
    }

    #[test]
    fn a_missed_command_is_sent_again() {
        let mut s = Session::new();
        s.start(vec![bits(true), Op::Save]);
        s.step(0, 0);
        assert_eq!(s.step(REPLY_SILENCE_MS, 0), Step::Send(read_command(0x60)));
        s.reply(0x80);
        assert_eq!(s.step(450, 440), Step::Send(save_command()));
        s.reply(0);
        assert_eq!(s.step(500, 490), Step::Done);
    }

    #[test]
    fn new_commands_do_not_take_the_reply_of_an_old_one() {
        let mut s = Session::new();
        s.start(vec![bits(true)]);
        s.step(0, 0);
        s.start(vec![bits(false)]);
        assert_eq!(s.step(50, 0), Step::Wait);
        s.reply(0x55);
        assert_eq!(s.step(100, 60), Step::Send(read_command(0x60)));
        s.reply(0x81);
        assert_eq!(s.step(150, 110), Step::Send(write_command(0x60, &[0x01])));
    }
}
