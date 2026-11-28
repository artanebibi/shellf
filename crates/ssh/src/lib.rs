//! `shellf-ssh`: SSH client sessions built on russh (spec F2 "Auth" and "Connection", F3
//! PTY and resize, F9 known hosts, "Security": modern algorithms, SHA-2 RSA signatures,
//! no agent forwarding).
//!
//! **Threading (spec rules 2 and 3):** each session is one tokio task that owns its
//! connection and channel. The app talks to it only through channels: commands go down
//! through a [`SessionHandle`], [`Event`]s come up through a receiver, and server output
//! goes straight to an [`OutputSink`] (the terminal parser), never through the UI thread.
//!
//! Logging: never log hosts, users, passwords, keys or terminal data; log the session
//! label only.
//!
//! INTERFACE CONTRACT: the app crate is written against the public items below. Add items
//! freely; do not change or remove these signatures without telling the lead.

mod algorithms;
mod auth;
pub mod keyinfo;
pub mod known_hosts;
pub mod proxy;
mod session;
mod task;
pub mod tunnel;

pub use keyinfo::{KeyInfo, KeyInfoError, key_info};
pub use known_hosts::{HostKeyCheck, check_host_key, fingerprint_sha256};
pub use proxy::{Proxy, ProxyKind};
pub use session::{
    AuthPlan, CloseReason, ConnectParams, Event, Hop, KbdPrompt, KeySource, LoginActions,
    OutputSink, Prompt, PtySize, SessionHandle, Status, SubsystemStream, Timeouts, start,
};
pub use tunnel::{TunnelHandle, TunnelSpec, TunnelState};
