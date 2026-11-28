//! The highlight rule editor's state (spec F12 "Rule editor with a test box"): the user's
//! own sets as a working copy, the selected set and rule, the rule being edited (draft),
//! and the try-out preview. Built-in sets can be looked at and duplicated, not edited.

use shellf_core::{HighlightRule, HighlightSet, HighlightStyle, new_user_set_id};
use shellf_highlight::{Library, ascii_classes, compile, rule_pattern};

/// One piece of the try-out text: plain, or painted with a style.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub text: String,
    pub style: Option<HighlightStyle>,
}

pub struct EditorState {
    /// The user's own sets, in priority order.
    pub sets: Vec<HighlightSet>,
    /// Built-in sets (read-only).
    builtins: Vec<HighlightSet>,
    /// Id of the selected set.
    pub selected: Option<String>,
    /// The rule of the selected (user) set being edited; `None`: a new rule.
    pub rule: Option<usize>,
    /// The rule as edited so far.
    pub draft: HighlightRule,
}

impl EditorState {
    pub fn new(sets: Vec<HighlightSet>) -> Self {
        let builtins = Library::new().builtins().to_vec();
        let selected = sets.first().or(builtins.first()).map(|s| s.id.clone());
        Self {
            sets,
            builtins,
            selected,
            rule: None,
            draft: HighlightRule::default(),
        }
    }

    pub fn builtins(&self) -> &[HighlightSet] {
        &self.builtins
    }

    pub fn is_builtin(&self, id: &str) -> bool {
        self.builtins.iter().any(|s| s.id == id)
    }

    /// The selected set (user or built-in).
    pub fn current(&self) -> Option<&HighlightSet> {
        let id = self.selected.as_deref()?;
        self.sets.iter().chain(&self.builtins).find(|s| s.id == id)
    }

    /// The selected set if it is one of the user's (editable).
    fn current_mut(&mut self) -> Option<&mut HighlightSet> {
        let id = self.selected.clone()?;
        self.sets.iter_mut().find(|s| s.id == id)
    }

    pub fn current_is_editable(&self) -> bool {
        self.selected
            .as_deref()
            .is_some_and(|id| self.sets.iter().any(|s| s.id == id))
    }

    pub fn select(&mut self, id: &str) {
        self.selected = Some(id.to_string());
        self.new_rule();
    }

    /// Starts a new rule in the draft.
    pub fn new_rule(&mut self) {
        self.rule = None;
        self.draft = HighlightRule::default();
        self.draft.style.fg = Some(shellf_core::HighlightColor::Ansi(1));
    }

    /// Loads rule `index` of the selected set into the draft.
    pub fn select_rule(&mut self, index: usize) {
        if let Some(rule) = self.current().and_then(|s| s.rules.get(index)).cloned() {
            self.draft = rule;
            self.rule = Some(index);
        }
    }

    /// A new empty set of the user's, selected. Returns its id.
    pub fn add_set(&mut self, name: &str) -> String {
        let set = HighlightSet {
            name: name.to_string(),
            ..Default::default()
        };
        let id = set.id.clone();
        self.sets.insert(0, set);
        self.select(&id);
        id
    }

    /// Copies the selected set (built-in or own) into a new set of the user's.
    pub fn duplicate(&mut self) -> Option<String> {
        let source = self.current()?.clone();
        let builtin = self.is_builtin(&source.id);
        let mut copy = HighlightSet {
            id: new_user_set_id(),
            name: format!("{} (copy)", source.name),
            rules: source.rules,
            on_by_default: true,
        };
        if builtin {
            // Built-in patterns use ASCII word rules; keep them exactly as they matched.
            for rule in &mut copy.rules {
                rule.pattern = ascii_classes(&rule.pattern);
            }
        }
        let id = copy.id.clone();
        self.sets.insert(0, copy);
        self.select(&id);
        Some(id)
    }

    /// Deletes the selected set if it is the user's.
    pub fn delete_set(&mut self) -> bool {
        let Some(id) = self.selected.clone() else {
            return false;
        };
        let before = self.sets.len();
        self.sets.retain(|s| s.id != id);
        if self.sets.len() == before {
            return false;
        }
        self.selected = self
            .sets
            .first()
            .or(self.builtins.first())
            .map(|s| s.id.clone());
        self.new_rule();
        true
    }

    pub fn rename(&mut self, name: &str) -> bool {
        let name = name.trim();
        match self.current_mut() {
            Some(set) if !name.is_empty() && set.name != name => {
                set.name = name.to_string();
                true
            }
            _ => false,
        }
    }

    /// What is wrong with the draft, in plain words.
    pub fn draft_error(&self) -> Option<String> {
        rule_pattern(&self.draft, false).err()
    }

    /// Saves the draft into the selected set (replacing the rule being edited, or adding a
    /// new one at the end). `Err` explains why not.
    pub fn apply_draft(&mut self) -> Result<(), String> {
        if let Some(err) = self.draft_error() {
            return Err(err);
        }
        let draft = self.draft.clone();
        let index = self.rule;
        let set = self
            .current_mut()
            .ok_or("Built-in sets cannot be changed. Duplicate the set to change a copy.")?;
        match index {
            Some(i) if i < set.rules.len() => set.rules[i] = draft,
            _ => {
                set.rules.push(draft);
                self.rule = Some(set.rules.len() - 1);
            }
        }
        Ok(())
    }

    pub fn delete_rule(&mut self) -> bool {
        let Some(i) = self.rule else { return false };
        let Some(set) = self.current_mut() else {
            return false;
        };
        if i >= set.rules.len() {
            return false;
        }
        set.rules.remove(i);
        self.new_rule();
        true
    }

    /// Moves the rule being edited up (earlier = higher priority) or down.
    pub fn move_rule(&mut self, up: bool) -> bool {
        let Some(i) = self.rule else { return false };
        let Some(set) = self.current_mut() else {
            return false;
        };
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        match j {
            Some(j) if j < set.rules.len() && i < set.rules.len() => {
                set.rules.swap(i, j);
                self.rule = Some(j);
                true
            }
            _ => false,
        }
    }

    /// Moves the selected user set up or down in priority.
    pub fn move_set(&mut self, up: bool) -> bool {
        let Some(id) = self.selected.as_deref() else {
            return false;
        };
        let Some(i) = self.sets.iter().position(|s| s.id == id) else {
            return false;
        };
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        match j {
            Some(j) if j < self.sets.len() => {
                self.sets.swap(i, j);
                true
            }
            _ => false,
        }
    }

    /// The try-out text split into plain and highlighted pieces, using the selected set
    /// with the draft in place of the rule being edited (or added at the end).
    pub fn preview(&self, text: &str) -> Vec<Segment> {
        let Some(mut set) = self.current().cloned() else {
            return plain(text);
        };
        let builtin = self.is_builtin(&set.id);
        if !builtin && rule_pattern(&self.draft, false).is_ok() {
            match self.rule {
                Some(i) if i < set.rules.len() => set.rules[i] = self.draft.clone(),
                _ => set.rules.push(self.draft.clone()),
            }
        }
        let (mut matcher, _) = compile(&[&set], |_| builtin);
        let mut out = Vec::new();
        let mut at = 0;
        for m in matcher.find(text) {
            if m.start > at {
                out.push(Segment {
                    text: text[at..m.start].to_string(),
                    style: None,
                });
            }
            out.push(Segment {
                text: text[m.start..m.end].to_string(),
                style: Some(m.style),
            });
            at = m.end;
        }
        if at < text.len() {
            out.push(Segment {
                text: text[at..].to_string(),
                style: None,
            });
        }
        out
    }

    /// Plain-words problems of the selected set's saved rules (rule number and reason).
    pub fn problems(&self) -> Vec<String> {
        let Some(set) = self.current() else {
            return Vec::new();
        };
        let builtin = self.is_builtin(&set.id);
        compile(&[set], |_| builtin).1
    }
}

fn plain(text: &str) -> Vec<Segment> {
    vec![Segment {
        text: text.to_string(),
        style: None,
    }]
}

/// A short description of a rule for the list.
pub fn describe(rule: &HighlightRule) -> String {
    let mut parts = vec![if rule.regex {
        "regular expression"
    } else {
        "word"
    }];
    if rule.case_sensitive {
        parts.push("case-sensitive");
    }
    if rule.whole_word {
        parts.push("whole word");
    }
    if !rule.enabled {
        parts.push("off");
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_read_only_but_can_be_duplicated() {
        let mut s = EditorState::new(Vec::new());
        s.select("errors");
        assert!(!s.current_is_editable());
        s.draft.pattern = "boom".into();
        assert!(s.apply_draft().is_err());
        let id = s.duplicate().expect("copy");
        assert!(id.starts_with("user-"));
        assert!(s.current_is_editable());
        let copy = s.current().expect("set");
        assert_eq!(copy.name, "Errors (red) (copy)");
        assert!(copy.rules[0].pattern.contains("(?-u:\\b)"));
        // The copy still finds the same text.
        let hits: Vec<_> = s
            .preview("ssh: Connection refused")
            .into_iter()
            .filter(|p| p.style.is_some())
            .map(|p| p.text)
            .collect();
        assert_eq!(hits, ["Connection refused"]);
    }

    #[test]
    fn rules_are_added_edited_moved_and_deleted() {
        let mut s = EditorState::new(Vec::new());
        s.add_set("Mine");
        s.draft.pattern = "alpha".into();
        s.apply_draft().expect("add");
        s.new_rule();
        s.draft.pattern = "beta".into();
        s.apply_draft().expect("add");
        assert_eq!(s.rule, Some(1));
        assert!(s.move_rule(true));
        let patterns: Vec<_> = s.sets[0].rules.iter().map(|r| r.pattern.as_str()).collect();
        assert_eq!(patterns, ["beta", "alpha"]);
        s.select_rule(1);
        s.draft.pattern = "gamma".into();
        s.apply_draft().expect("edit");
        assert_eq!(s.sets[0].rules[1].pattern, "gamma");
        assert!(s.delete_rule());
        assert_eq!(s.sets[0].rules.len(), 1);
        assert!(s.rename("Renamed"));
        assert_eq!(s.sets[0].name, "Renamed");
        assert!(s.delete_set());
        assert!(s.sets.is_empty());
        assert_eq!(s.selected.as_deref(), Some("danger"));
    }

    #[test]
    fn the_draft_shows_live_and_bad_regexes_explain_themselves() {
        let mut s = EditorState::new(Vec::new());
        s.add_set("Mine");
        s.draft.pattern = "disk".into();
        let pieces = s.preview("a disk is full");
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces[1].text, "disk");
        assert!(pieces[1].style.is_some());
        s.draft.regex = true;
        s.draft.pattern = "(disk".into();
        let err = s.draft_error().expect("error");
        assert!(err.contains("bracket"), "{err}");
        assert!(s.apply_draft().is_err());
        // An invalid draft is left out of the preview, which still works.
        assert_eq!(s.preview("a disk").len(), 1);
    }
}
