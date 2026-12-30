//! \file
//! \brief RFID reader: reads tags with an MFRC522 reader on the Grove port or the
//!        expansion bus, shows and stores their content and writes it to tags.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod app;
pub mod classic;
pub mod details;
#[cfg(target_arch = "wasm32")]
mod field;
pub mod history;
pub mod image;
pub mod ndef;
pub mod presence;
#[cfg(target_arch = "wasm32")]
mod rc522;
pub mod tag;
#[cfg(target_arch = "wasm32")]
mod tagio;
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
#[path = "../../qr_totp/src/text.rs"]
mod text;
