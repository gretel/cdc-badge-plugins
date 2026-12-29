//! \file
//! \brief Decides when the message for the other badge is sent, sent again or
//!        given up. Pure, host-testable.
//!
//! The firmware opens a connection for each message and runs one send at a
//! time. It keeps the connection of a received message for a moment, so an
//! answer waits for [`SETTLE_MS`].

use alloc::vec::Vec;
use cdc_badge_plugin::msg::{SendFailure, SendStatus};

const SETTLE_MS: u64 = 1500;
const RETRY_MS: u64 = 4000;
const TRIES_MAX: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Todo {
    Nothing,
    /// Hand [`Outbox::message`] to the firmware.
    Send,
    /// The message was not delivered. [`Outbox::retry`] starts again.
    GiveUp,
}

#[derive(Debug, Default)]
pub struct Outbox {
    message: Option<Vec<u8>>,
    due_ms: u64,
    failures: u8,
    /// The firmware has a message.
    sending: bool,
    /// That one was replaced meanwhile.
    replaced: bool,
}

impl Outbox {
    pub const fn new() -> Self {
        Self {
            message: None,
            due_ms: 0,
            failures: 0,
            sending: false,
            replaced: false,
        }
    }

    /// Replaces the message; `None` when there is nothing more to send.
    pub fn put(&mut self, message: Option<Vec<u8>>, now: u64) {
        self.message = message;
        self.due_ms = now + SETTLE_MS;
        self.failures = 0;
        self.replaced = self.sending;
    }

    pub fn message(&self) -> Option<&[u8]> {
        self.message.as_deref()
    }

    /// Notes that the firmware took the message just put, out of turn.
    pub fn set_sending(&mut self) {
        self.sending = true;
        self.replaced = false;
    }

    pub fn is_sending(&self) -> bool {
        self.sending
    }

    /// The message that was given up gets new tries.
    pub fn retry(&mut self, now: u64) {
        self.failures = 0;
        self.due_ms = now;
    }

    /// The firmware did not take the message.
    pub fn refused(&mut self, now: u64) -> Todo {
        self.sending = false;
        self.failures += 1;
        self.due_ms = now + RETRY_MS;
        self.verdict()
    }

    /// To be called now and then; `status` is the state of the last send.
    pub fn poll(&mut self, now: u64, status: SendStatus) -> Todo {
        if self.sending {
            if status == SendStatus::Pending {
                return Todo::Nothing;
            }
            self.sending = false;
            if core::mem::take(&mut self.replaced) {
                self.due_ms = now + SETTLE_MS;
                return Todo::Nothing;
            }
            return match status {
                SendStatus::Delivered => {
                    self.message = None;
                    Todo::Nothing
                }
                SendStatus::Failed(failure) if is_final(failure) => {
                    self.failures = TRIES_MAX;
                    self.verdict()
                }
                _ => self.refused(now),
            };
        }
        if self.message.is_none() || self.failures >= TRIES_MAX || now < self.due_ms {
            return Todo::Nothing;
        }
        self.sending = true;
        Todo::Send
    }

    fn verdict(&self) -> Todo {
        if self.failures >= TRIES_MAX {
            Todo::GiveUp
        } else {
            Todo::Nothing
        }
    }
}

/// Whether the other badge or a user said no, so that a repetition only asks
/// again.
fn is_final(failure: SendFailure) -> bool {
    matches!(
        failure,
        SendFailure::NoHandler
            | SendFailure::Declined
            | SendFailure::PairFailed
            | SendFailure::Unconfirmed
            | SendFailure::Cancelled
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use SendStatus::{Delivered, Failed, Idle, Pending};

    const LOST: SendStatus = Failed(SendFailure::Disconnected);

    #[test]
    fn a_message_goes_out_once() {
        let mut o = Outbox::new();
        assert_eq!(o.poll(0, Idle), Todo::Nothing);
        o.put(Some(alloc::vec![1]), 100);
        assert_eq!(o.poll(100 + SETTLE_MS - 1, Idle), Todo::Nothing);
        assert_eq!(o.poll(100 + SETTLE_MS, Idle), Todo::Send);
        assert_eq!(o.message(), Some(&[1][..]));
        for status in [Pending, Pending, Delivered, Delivered] {
            assert_eq!(o.poll(9_000, status), Todo::Nothing);
        }
        assert_eq!(o.message(), None);
    }

    #[test]
    fn failures_are_repeated_a_few_times() {
        let mut o = Outbox::new();
        let mut now = SETTLE_MS;
        o.put(Some(alloc::vec![1]), 0);
        for _ in 0..2 {
            for try_number in 1..=TRIES_MAX {
                assert_eq!(o.poll(now, LOST), Todo::Send);
                let last = try_number == TRIES_MAX;
                let expected = if last { Todo::GiveUp } else { Todo::Nothing };
                assert_eq!(o.poll(now, LOST), expected);
                assert_eq!(o.poll(now, LOST), Todo::Nothing);
                now += RETRY_MS;
            }
            assert_eq!(o.poll(now, LOST), Todo::Nothing);
            o.retry(now);
        }
    }

    #[test]
    fn a_refusal_is_not_repeated() {
        let mut o = Outbox::new();
        o.put(Some(alloc::vec![1]), 0);
        o.set_sending();
        let declined = Failed(SendFailure::Declined);
        assert_eq!(o.poll(1, declined), Todo::GiveUp);
        assert_eq!(o.poll(90_000, declined), Todo::Nothing);
    }

    #[test]
    fn a_replaced_message_waits_for_the_running_send() {
        let mut o = Outbox::new();
        o.put(Some(alloc::vec![1]), 0);
        assert_eq!(o.poll(SETTLE_MS, Idle), Todo::Send);
        o.put(Some(alloc::vec![2]), 2_000);
        assert_eq!(o.poll(9_000, Pending), Todo::Nothing);
        assert_eq!(o.poll(9_100, Delivered), Todo::Nothing);
        assert_eq!(o.message(), Some(&[2][..]));
        assert_eq!(o.poll(9_100 + SETTLE_MS, Delivered), Todo::Send);
        assert_eq!(o.poll(20_000, Delivered), Todo::Nothing);
        assert_eq!(o.message(), None);
    }
}
