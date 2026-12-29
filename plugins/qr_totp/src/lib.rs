//! \file
//! \brief QR reader: keeps the QR codes, matrix codes and barcodes read by a GM6x scanner on the Grove pins,
//!        shows them as text or as a QR code, saves contacts and adds
//!        otpauth:// codes to the badge's 2FA store.
//!
//! Wiring (Raspberry Pi header labels): scanner TXD -> GV1 (GPIO 3, our RX),
//! scanner RXD -> GV0 (GPIO 2, our TX), GND -> GND, VCC -> 3V3.
//!
//! Every 2FA code goes through the firmware's key_access consent flow: the
//! badge shows account and issuer, asks for Y and the badge PIN, and reports
//! the outcome back to `plugin_on_action`. The plugin never sees a stored
//! secret or a code.

// no_std only on the badge; host-side `cargo test` builds against std.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

#[cfg(target_arch = "wasm32")]
mod app;
pub mod code;
pub mod collect;
pub mod contact;
pub mod history;
pub mod kind;
pub mod repeat;
pub mod scan;
pub mod scanner;
pub mod session;
pub mod settings;
pub mod text;
