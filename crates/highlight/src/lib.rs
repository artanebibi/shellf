//! `shellf-highlight`: keyword highlighting for terminal output (spec F12).
//!
//! - [`builtin_sets`]: the sets shellf ships, written by us.
//! - [`Matcher`]: every active rule compiled into one matcher; the first rule wins.
//! - [`Highlighter`]: a matcher plus a per-row cache, painting a [`shellf_term::Frame`] at
//!   draw time on visible rows only, and never while the alternate screen is active.
//! - [`Library`]: built-in and user sets, which ones are on, one highlighter per
//!   combination of active sets.
//!
//! Nothing here logs. User rules can name hosts, so keep their text out of logs.

mod builtin;
mod matcher;
mod paint;

use std::collections::HashMap;

use shellf_core::{HighlightChoice, HighlightSet};

pub use builtin::builtin_sets;
pub use matcher::{Match, Matcher, RuleProblem, RuleSource, explain, rule_pattern};
pub use paint::{ApplyStats, ColSpan, Highlighter};

/// The built-in and user sets, and the compiled highlighters for the combinations in use.
pub struct Library {
    builtins: Vec<HighlightSet>,
    user: Vec<HighlightSet>,
    compiled: HashMap<Vec<String>, Highlighter>,
    problems: Vec<String>,
}

impl Default for Library {
    fn default() -> Self {
        Self::new()
    }
}

impl Library {
    pub fn new() -> Self {
        Self {
            builtins: builtin_sets(),
            user: Vec::new(),
            compiled: HashMap::new(),
            problems: Vec::new(),
        }
    }

    /// Replaces the user's own sets (after unlock or an edit). Compiled matchers start over.
    pub fn set_user_sets(&mut self, sets: Vec<HighlightSet>) {
        self.user = sets;
        self.compiled.clear();
    }

    /// Forgets the user's sets and every cache (on lock).
    pub fn clear_user_sets(&mut self) {
        self.set_user_sets(Vec::new());
        self.problems.clear();
    }

    pub fn is_builtin(&self, id: &str) -> bool {
        self.builtins.iter().any(|s| s.id == id)
    }

    /// Every set in priority order: the user's own first, then the built-ins.
    pub fn sets(&self) -> impl Iterator<Item = &HighlightSet> {
        self.user.iter().chain(&self.builtins)
    }

    pub fn user_sets(&self) -> &[HighlightSet] {
        &self.user
    }

    pub fn builtins(&self) -> &[HighlightSet] {
        &self.builtins
    }

    /// The ids of the sets that are on, in priority order: each set's default, then the
    /// app settings, then the folders and the session (`look`, already combined).
    pub fn active_ids(&self, settings: &HighlightChoice, look: &HighlightChoice) -> Vec<String> {
        self.sets()
            .filter(|s| {
                look.get(&s.id)
                    .or_else(|| settings.get(&s.id))
                    .unwrap_or(s.on_by_default)
            })
            .map(|s| s.id.clone())
            .collect()
    }

    /// The highlighter for these active sets, compiled on first use.
    pub fn highlighter(&mut self, ids: &[String]) -> &mut Highlighter {
        if !self.compiled.contains_key(ids) {
            let sets: Vec<&HighlightSet> = ids
                .iter()
                .filter_map(|id| self.sets().find(|s| &s.id == id))
                .collect();
            let (matcher, problems) = compile(&sets, |id| self.is_builtin(id));
            for p in problems {
                if !self.problems.contains(&p) {
                    self.problems.push(p);
                }
            }
            self.compiled
                .insert(ids.to_vec(), Highlighter::new(matcher));
        }
        self.compiled
            .get_mut(ids)
            .unwrap_or_else(|| unreachable!("inserted above"))
    }

    /// Plain-words notices: rules that could not compile or were switched off for being
    /// slow. Each is returned once.
    pub fn take_notices(&mut self) -> Vec<String> {
        let mut out = std::mem::take(&mut self.problems);
        for h in self.compiled.values_mut() {
            out.extend(h.take_notices());
        }
        out
    }
}

/// Compiles the rules of `sets`, in order, into one matcher. Returns notices for rules
/// that could not be used.
pub fn compile(
    sets: &[&HighlightSet],
    is_builtin: impl Fn(&str) -> bool,
) -> (Matcher, Vec<String>) {
    let mut sources = Vec::new();
    for set in sets {
        let builtin = is_builtin(&set.id);
        for (i, rule) in set.rules.iter().enumerate() {
            sources.push(RuleSource {
                rule,
                builtin,
                label: format!("Rule {} in “{}”", i + 1, set.name),
            });
        }
    }
    let (matcher, problems) = Matcher::new(&sources);
    let notices = problems
        .into_iter()
        .map(|p| match sources.get(p.index) {
            Some(src) => format!("{} is not used: {}", src.label, p.message),
            None => p.message,
        })
        .collect();
    (matcher, notices)
}

#[cfg(test)]
mod tests;
