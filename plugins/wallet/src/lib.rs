//! \file
//! \brief Wallet: passes (`.pkpass`) and scanned codes as cards, with their
//!        QR, Aztec, PDF417 or Code 128 code on the screen.
//!
//! Everything but `app` is pure and host-testable; `app` holds the views, the
//! files and the lifecycle exports, built for the badge only.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod app;
pub mod cli;
pub mod code;
#[cfg(target_arch = "wasm32")]
mod draw;
pub mod layout;
pub mod names;
pub mod pass;
pub mod strings;
pub mod zip;
