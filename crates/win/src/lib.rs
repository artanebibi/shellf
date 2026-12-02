//! `shellf-win`: the only crate with `unsafe` code (hard rule 8). Each module wraps a few
//! Windows API calls behind a safe interface; every `unsafe` block carries a `// SAFETY:`
//! comment. The only network I/O is [`ping`], for status checks the user turned on
//! (spec F14, hard rule 4).
//!
//! The whole crate is Windows-only: on other systems it compiles to nothing, so the logic
//! crates that depend on it can still be tested on a Linux dev box.
//!
//! INTERFACE CONTRACT: the app and vault crates are written against the public items below.
//! Add items freely; do not change or remove these signatures without telling the lead.
#![cfg(windows)]

pub mod accessibility;
pub mod clock;
pub mod dialog;
pub mod dpapi;
mod error;
pub mod events;
pub mod folders;
pub mod fs;
pub mod idle;
pub mod memory;
pub mod metrics;
pub mod ping;
pub mod registry;
pub mod sound;

pub use error::WinError;
