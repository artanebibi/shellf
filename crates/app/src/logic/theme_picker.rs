//! The theme picker's state (spec F11 "Picker with live preview"): moving the selection
//! previews a theme, Enter applies it, Esc goes back to what was there when it opened.

/// What the view must do after a key or click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    /// Nothing changed.
    None,
    /// Show this theme on the active terminal and the window, without saving.
    Preview(String),
    /// Make this the terminal theme, save the settings and close.
    Apply(String),
    /// Put back the theme that was there when the picker opened, and close.
    Revert(String),
}

#[derive(Clone, Debug)]
pub struct ThemePickerState {
    names: Vec<String>,
    selected: usize,
    /// The terminal theme when the picker opened.
    original: String,
    /// The theme being previewed, if it differs from `original`.
    previewing: Option<String>,
}

impl ThemePickerState {
    /// `names` in display order; `current` is the theme in use (selected at the start).
    pub fn new(names: Vec<String>, current: &str) -> Self {
        let selected = position(&names, current).unwrap_or(0);
        Self {
            names,
            selected,
            original: current.to_string(),
            previewing: None,
        }
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn selected_name(&self) -> Option<&str> {
        self.names.get(self.selected).map(String::as_str)
    }

    /// Moves the selection by `delta` rows (clamped at both ends) and previews it.
    pub fn move_by(&mut self, delta: isize) -> PickerAction {
        if self.names.is_empty() {
            return PickerAction::None;
        }
        let last = self.names.len() - 1;
        let target = self.selected.saturating_add_signed(delta).min(last);
        self.select(target)
    }

    /// Jumps to the first (`false`) or last (`true`) theme.
    pub fn jump(&mut self, to_end: bool) -> PickerAction {
        let target = if to_end {
            self.names.len().saturating_sub(1)
        } else {
            0
        };
        self.select(target)
    }

    /// Selects a row (a click) and previews it.
    pub fn select(&mut self, index: usize) -> PickerAction {
        if index >= self.names.len() || index == self.selected && self.previewing.is_some() {
            return PickerAction::None;
        }
        self.selected = index;
        let name = self.names[index].clone();
        if name.eq_ignore_ascii_case(&self.original) && self.previewing.is_none() {
            return PickerAction::None;
        }
        self.previewing = Some(name.clone());
        PickerAction::Preview(name)
    }

    /// Enter: apply the selected theme.
    pub fn apply(&self) -> PickerAction {
        match self.selected_name() {
            Some(name) => PickerAction::Apply(name.to_string()),
            None => self.cancel(),
        }
    }

    /// Esc: back to the theme from before.
    pub fn cancel(&self) -> PickerAction {
        PickerAction::Revert(self.original.clone())
    }

    /// The list changed (import, duplicate, delete): keep `select` (or the old selection
    /// when it is gone) selected. Returns a preview of the new selection when it moved to
    /// a different theme.
    pub fn set_names(&mut self, names: Vec<String>, select: Option<&str>) -> PickerAction {
        let wanted = select
            .map(str::to_string)
            .or_else(|| self.selected_name().map(str::to_string));
        let old_index = self.selected;
        self.names = names;
        let found = wanted.as_deref().and_then(|w| position(&self.names, w));
        match found {
            Some(i) if Some(self.names[i].as_str()) == wanted.as_deref() && select.is_none() => {
                self.selected = i;
                PickerAction::None
            }
            Some(i) => {
                self.previewing = None;
                self.selected = usize::MAX;
                self.select(i)
            }
            None => {
                self.previewing = None;
                self.selected = usize::MAX;
                let i = old_index.min(self.names.len().saturating_sub(1));
                self.select(i)
            }
        }
    }
}

fn position(names: &[String], name: &str) -> Option<usize> {
    names.iter().position(|n| n.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        ["Campbell", "Dracula", "Nord", "One Dark"]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn opens_on_the_current_theme() {
        let s = ThemePickerState::new(names(), "nord");
        assert_eq!(s.selected_name(), Some("Nord"));
        let s = ThemePickerState::new(names(), "gone");
        assert_eq!(s.selected(), 0);
    }

    #[test]
    fn moving_previews_and_clamps() {
        let mut s = ThemePickerState::new(names(), "Campbell");
        assert_eq!(s.move_by(-1), PickerAction::None);
        assert_eq!(s.move_by(1), PickerAction::Preview("Dracula".into()));
        assert_eq!(s.move_by(10), PickerAction::Preview("One Dark".into()));
        assert_eq!(s.move_by(1), PickerAction::None);
        // Back on the original theme: still a preview, so the screen shows it again.
        assert_eq!(s.jump(false), PickerAction::Preview("Campbell".into()));
    }

    #[test]
    fn enter_applies_and_esc_reverts() {
        let mut s = ThemePickerState::new(names(), "Nord");
        s.move_by(1);
        assert_eq!(s.apply(), PickerAction::Apply("One Dark".into()));
        assert_eq!(s.cancel(), PickerAction::Revert("Nord".into()));
        let empty = ThemePickerState::new(Vec::new(), "Nord");
        assert_eq!(empty.apply(), PickerAction::Revert("Nord".into()));
    }

    #[test]
    fn list_changes_keep_or_move_the_selection() {
        let mut s = ThemePickerState::new(names(), "Nord");
        let mut more = names();
        more.push("Nord (2)".into());
        // An import selects (and previews) the new theme.
        assert_eq!(
            s.set_names(more.clone(), Some("Nord (2)")),
            PickerAction::Preview("Nord (2)".into())
        );
        // Deleting it moves to the row that took its place.
        assert_eq!(
            s.set_names(names(), None),
            PickerAction::Preview("One Dark".into())
        );
        // A reload that keeps the selected theme changes nothing.
        assert_eq!(s.set_names(more, None), PickerAction::None);
        assert_eq!(s.selected_name(), Some("One Dark"));
        assert_eq!(s.cancel(), PickerAction::Revert("Nord".into()));
    }
}
