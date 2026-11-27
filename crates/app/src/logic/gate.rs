//! Cancels slow vault work when the app locks (hard rule 6).
//!
//! An unlock attempt runs Argon2id for 1 to 2 seconds in the background. If the app locks
//! in that time (Windows lock, sleep, Ctrl+Shift+L), the attempt's result must not open the
//! workspace. Each attempt takes a [`Ticket`] when it starts; a lock calls
//! [`AttemptGate::cancel_all`]; when the attempt finishes, [`AttemptGate::finish`] says
//! whether to go on or to throw the result away.

/// What to do with a finished attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// No lock happened meanwhile: use the result.
    Proceed,
    /// The app locked meanwhile: drop the opened vault and stay locked.
    Discard,
}

/// Proof that an attempt started; hand it back to [`AttemptGate::finish`].
#[derive(Debug, PartialEq, Eq)]
#[must_use = "an attempt must be finished through the gate"]
pub struct Ticket {
    epoch: u64,
}

/// Counts locks, so attempts started before a lock can be recognised.
#[derive(Debug, Default)]
pub struct AttemptGate {
    epoch: u64,
}

impl AttemptGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// An attempt starts.
    pub fn begin(&self) -> Ticket {
        Ticket { epoch: self.epoch }
    }

    /// The app locks: every attempt in flight will be discarded.
    pub fn cancel_all(&mut self) {
        self.epoch += 1;
    }

    /// An attempt is done.
    pub fn finish(&self, ticket: Ticket) -> Verdict {
        if ticket.epoch == self.epoch {
            Verdict::Proceed
        } else {
            Verdict::Discard
        }
    }
}

/// Where first-run setup goes once its save has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterSetupSave {
    /// Saved, no lock waiting: open the workspace.
    OpenWorkspace,
    /// Saved, but a lock arrived during the save: drop the vault and show the unlock screen.
    Lock,
    /// Not saved and a lock arrived: drop the vault and start setup again (decision 025).
    RestartSetup,
    /// Not saved, no lock: stay on the error message (the user may retry).
    ShowError,
}

/// Decision 025 after the first-run save, whether it worked or not.
pub fn after_setup_save(saved: bool, lock_pending: bool) -> AfterSetupSave {
    match (saved, lock_pending) {
        (true, false) => AfterSetupSave::OpenWorkspace,
        (true, true) => AfterSetupSave::Lock,
        (false, true) => AfterSetupSave::RestartSetup,
        (false, false) => AfterSetupSave::ShowError,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempt_without_lock_proceeds() {
        let gate = AttemptGate::new();
        let t = gate.begin();
        assert_eq!(gate.finish(t), Verdict::Proceed);
    }

    #[test]
    fn lock_during_attempt_discards_it() {
        let mut gate = AttemptGate::new();
        let t = gate.begin();
        gate.cancel_all();
        assert_eq!(gate.finish(t), Verdict::Discard);
    }

    #[test]
    fn attempts_after_a_lock_proceed() {
        let mut gate = AttemptGate::new();
        let old = gate.begin();
        gate.cancel_all();
        let new = gate.begin();
        assert_eq!(gate.finish(new), Verdict::Proceed);
        assert_eq!(gate.finish(old), Verdict::Discard);
    }

    #[test]
    fn lock_with_nothing_in_flight_is_harmless() {
        let mut gate = AttemptGate::new();
        gate.cancel_all();
        let t = gate.begin();
        assert_eq!(gate.finish(t), Verdict::Proceed);
    }

    #[test]
    fn setup_save_outcomes() {
        assert_eq!(after_setup_save(true, false), AfterSetupSave::OpenWorkspace);
        assert_eq!(after_setup_save(true, true), AfterSetupSave::Lock);
        assert_eq!(after_setup_save(false, true), AfterSetupSave::RestartSetup);
        assert_eq!(after_setup_save(false, false), AfterSetupSave::ShowError);
    }
}
