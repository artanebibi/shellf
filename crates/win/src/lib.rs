//! `shellf-win`: the only crate with `unsafe` code (hard rule 8). Each module wraps a few
//! Windows API calls behind a safe interface; every `unsafe` block carries a `// SAFETY:`
//! comment. Nothing here does network I/O.
//!
//! The whole crate is Windows-only: on other systems it compiles to nothing, so the logic
//! crates that depend on it can still be tested on a Linux dev box.
//!
//! INTERFACE CONTRACT: the app and vault crates are written against the public items below.
//! Add items freely; do not change or remove these signatures without telling the lead.
#![cfg(windows)]

pub mod dialog;
mod error;
pub mod events;
pub mod folders;
pub mod idle;
pub mod memory;
pub mod metrics;

pub use error::WinError;
