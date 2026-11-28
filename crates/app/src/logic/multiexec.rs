//! MultiExec (spec F5): while on, typed input and pastes go to every pane that takes
//! part, in every tab. Every pane takes part by default; a click excludes or includes it.
//!
//! The target check runs once per pane per keystroke, so it is a small linear scan with no
//! allocation (there are at most a few dozen panes).

#[derive(Clone, Debug, Default)]
pub struct MultiExec<T> {
    on: bool,
    excluded: Vec<T>,
}

impl<T: Copy + Eq> MultiExec<T> {
    pub fn new() -> Self {
        Self {
            on: false,
            excluded: Vec::new(),
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Ctrl+Shift+M. Turning it on starts with every pane taking part. Returns the new
    /// state.
    pub fn toggle(&mut self) -> bool {
        self.on = !self.on;
        if self.on {
            self.excluded.clear();
        }
        self.on
    }

    /// Takes part in MultiExec (whether or not it is on).
    pub fn includes(&self, pane: T) -> bool {
        !self.excluded.contains(&pane)
    }

    /// Input typed into `pane` goes to every target: MultiExec is on and `pane` takes part.
    pub fn is_target(&self, pane: T) -> bool {
        self.on && self.includes(pane)
    }

    /// The pane's checkbox.
    pub fn toggle_pane(&mut self, pane: T) {
        if let Some(i) = self.excluded.iter().position(|&p| p == pane) {
            self.excluded.swap_remove(i);
        } else {
            self.excluded.push(pane);
        }
    }

    /// A pane closed.
    pub fn forget(&mut self, pane: T) {
        self.excluded.retain(|&p| p != pane);
    }

    /// How many of `panes` take part, for the toolbar ("MultiExec · 6 panes").
    pub fn count(&self, panes: impl Iterator<Item = T>) -> usize {
        if !self.on {
            return 0;
        }
        panes.filter(|&p| self.includes(p)).count()
    }
}

/// Toolbar label: "MultiExec" when off, "MultiExec · 3 panes" when on.
pub fn label(on: bool, count: usize) -> String {
    match (on, count) {
        (false, _) => "MultiExec".to_string(),
        (true, 1) => "MultiExec \u{b7} 1 pane".to_string(),
        (true, n) => format!("MultiExec \u{b7} {n} panes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_panes_by_default() {
        let mut m: MultiExec<u32> = MultiExec::new();
        assert!(!m.is_target(1));
        assert_eq!(m.count([1, 2, 3].into_iter()), 0);
        assert!(m.toggle());
        assert!(m.is_target(1) && m.is_target(2));
        assert_eq!(m.count([1, 2, 3].into_iter()), 3);
    }

    #[test]
    fn exclude_and_include() {
        let mut m: MultiExec<u32> = MultiExec::new();
        m.toggle();
        m.toggle_pane(2);
        assert!(!m.is_target(2));
        assert!(m.is_target(1));
        assert_eq!(m.count([1, 2, 3].into_iter()), 2);
        m.toggle_pane(2);
        assert!(m.is_target(2));
        m.toggle_pane(3);
        m.forget(3);
        assert!(m.is_target(3));
    }

    #[test]
    fn turning_on_again_resets_choices() {
        let mut m: MultiExec<u32> = MultiExec::new();
        m.toggle();
        m.toggle_pane(1);
        assert!(!m.toggle());
        assert!(!m.is_target(1));
        assert!(m.toggle());
        assert!(m.is_target(1));
    }

    #[test]
    fn labels() {
        assert_eq!(label(false, 4), "MultiExec");
        assert_eq!(label(true, 1), "MultiExec \u{b7} 1 pane");
        assert_eq!(label(true, 16), "MultiExec \u{b7} 16 panes");
    }
}
