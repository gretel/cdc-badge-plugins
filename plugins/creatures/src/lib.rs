//! \file
//! \brief Creature cards: reads them with an NFC reader, keeps them in a
//!        journal, trains them, and battles and trades with another badge.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod arena;
pub mod base;
pub mod cable;
#[cfg(target_arch = "wasm32")]
mod cable_ui;
pub mod card;
pub mod channel;
#[allow(dead_code)]
#[path = "../../rfid/src/classic.rs"]
mod classic;
pub mod daily;
#[allow(dead_code)]
#[path = "../../rfid/src/details.rs"]
mod details;
#[cfg(target_arch = "wasm32")]
mod draw;
pub mod duel;
#[cfg(target_arch = "wasm32")]
mod duel_ui;
#[cfg(target_arch = "wasm32")]
#[path = "../../rfid/src/field.rs"]
mod field;
pub mod genes;
#[cfg(target_arch = "wasm32")]
mod guide;
pub mod icons;
#[allow(dead_code)]
#[path = "../../rfid/src/image.rs"]
mod image;
pub mod link;
#[allow(dead_code)]
#[path = "../../rfid/src/ndef.rs"]
mod ndef;
pub mod original;
pub mod outbox;
pub mod pack;
#[cfg(target_arch = "wasm32")]
mod paint;
#[allow(dead_code)]
#[path = "../../rfid/src/presence.rs"]
mod presence;
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
#[path = "../../rfid/src/rc522.rs"]
mod rc522;
pub mod rules;
#[cfg(target_arch = "wasm32")]
mod scan;
pub mod show;
#[cfg(target_arch = "wasm32")]
mod site;
pub mod sprite;
pub mod stock;
pub mod store;
pub mod swap;
#[cfg(target_arch = "wasm32")]
mod swap_ui;
#[allow(dead_code)]
#[path = "../../rfid/src/tag.rs"]
mod tag;
#[cfg(target_arch = "wasm32")]
#[path = "../../rfid/src/tagio.rs"]
mod tagio;
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
#[path = "../../qr_totp/src/text.rs"]
mod text;
