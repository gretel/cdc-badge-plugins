//! \file
//! \brief The field of the reader: finds the reader and tells when a new tag
//!        comes into its field. Built for the badge only.

use crate::rc522::{Card, Error, Reader, Result};
use cdc_badge_plugin::i2c;

/// Buses that may carry the reader: Grove port and expansion bus.
const BUSES: [u8; 2] = [i2c::GROVE, i2c::EXPANSION];
const FIND_MS: u64 = 2000;
const POLL_MS: u64 = 400;
/// Polls without an answer until a tag counts as taken away.
const GONE_POLLS: u8 = 2;

pub struct Field {
    pub reader: Option<Reader>,
    /// Another plugin holds the port.
    pub held: bool,
    /// More than one tag in the field.
    pub several: bool,
    /// The tag in the field was handled, and the polls it missed since.
    present: bool,
    missed: u8,
    next_ms: u64,
}

impl Field {
    pub const fn new() -> Self {
        Self {
            reader: None,
            held: false,
            several: false,
            present: false,
            missed: 0,
            next_ms: 0,
        }
    }

    /// Whether it is time for [`Self::poll`] or [`Self::find`].
    pub fn is_due(&self, now: u64) -> bool {
        now >= self.next_ms
    }

    pub fn find(&mut self, now: u64) {
        let found = Reader::find(&BUSES);
        if found.is_err() {
            self.next_ms = now + FIND_MS;
        }
        self.held = matches!(found, Err(Error::Held));
        self.reader = found.ok();
    }

    /// Selects a tag that was not handled yet. The field stays on.
    pub fn poll(&mut self, reader: &Reader, now: u64) -> Result<Option<Card>> {
        reader.field(true)?;
        let found = reader.select();
        self.next_ms = now + POLL_MS;
        self.several = matches!(found, Err(Error::Collision));
        match found {
            Err(e @ (Error::Bus | Error::Held)) => Err(e),
            Err(Error::Silent) => {
                self.missed = self.missed.saturating_add(1);
                self.present &= self.missed < GONE_POLLS;
                Ok(None)
            }
            // A tag at the edge of the field; the next poll tries again.
            Err(_) => Ok(None),
            Ok(card) => {
                self.missed = 0;
                Ok((!self.present).then_some(card))
            }
        }
    }

    /// The tag in the field counts as handled until it is taken away.
    pub fn set_handled(&mut self, handled: bool) {
        self.present = handled;
    }
}
