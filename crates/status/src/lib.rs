//! `shellf-status`: status checks (spec F14). Pure rules ([`state`], [`schedule`]) plus the
//! checker that runs them on the tokio runtime ([`checker`]). ICMP itself lives in
//! `shellf-win` (hard rule 8) and comes in as a [`Pinger`].
//!
//! Network traffic only for machines whose checks the user turned on (hard rule 4). Host
//! names never reach a log line.

pub mod checker;
pub mod schedule;
pub mod state;

pub use checker::{JumpRoute, MAX_RUNNING, NoJumps, Pinger, ProbeFuture, StatusChecker, Target};
pub use state::{Outcome, State, Summary, next_state};
