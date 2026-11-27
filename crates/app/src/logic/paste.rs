//! A multi-line paste waiting for confirmation (spec F3) belongs to the tab it was pasted
//! into: it is shown only on that tab, pasted only into that session, and dropped when that
//! session is gone (M1 review M1).

/// Identifies a tab (same as `sessions::SessionId`).
pub type TabId = u64;

/// The text and the tab it is for.
pub struct PendingPaste<T> {
    tab: TabId,
    text: T,
}

impl<T> PendingPaste<T> {
    pub fn new(tab: TabId, text: T) -> Self {
        Self { tab, text }
    }

    /// Whether the confirmation is shown while `active` is the active tab.
    pub fn shown_on(&self, active: Option<TabId>) -> bool {
        active == Some(self.tab)
    }

    /// "Paste" was confirmed: the tab to paste into, and the text.
    pub fn confirm(self) -> (TabId, T) {
        (self.tab, self.text)
    }

    pub fn text(&self) -> &T {
        &self.text
    }
}

/// Drops the pending paste if its tab no longer exists.
pub fn drop_if_gone<T>(pending: &mut Option<PendingPaste<T>>, exists: impl Fn(TabId) -> bool) {
    if pending.as_ref().is_some_and(|p| !exists(p.tab)) {
        *pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_only_on_its_own_tab() {
        let p = PendingPaste::new(3, "ls\nrm -rf x");
        assert!(p.shown_on(Some(3)));
        assert!(!p.shown_on(Some(4)), "switching tabs hides it");
        assert!(!p.shown_on(None));
    }

    #[test]
    fn confirm_goes_to_the_original_tab() {
        let p = PendingPaste::new(3, "a\nb");
        // Whatever tab is active when the user confirms, the paste belongs to tab 3.
        assert_eq!(p.confirm(), (3, "a\nb"));
    }

    #[test]
    fn dropped_when_its_tab_closes() {
        let mut pending = Some(PendingPaste::new(3, "a\nb"));
        drop_if_gone(&mut pending, |tab| tab == 3);
        assert!(pending.is_some());
        drop_if_gone(&mut pending, |tab| tab == 4);
        assert!(pending.is_none());
        drop_if_gone(&mut pending, |_| false); // nothing pending: no change
        assert!(pending.is_none());
    }
}
