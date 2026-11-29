//! The user's earlier command lines. Machine data: the UI keeps this inside the vault
//! (hard rule 5), so it is serializable, has a redacting `Debug` and is wiped on drop.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Most lines kept; the least useful are dropped first.
pub const MAX_ENTRIES: usize = 2000;
/// Longer lines are not recorded (pasted scripts, not commands).
pub const MAX_LINE_LEN: usize = 1000;

/// Earlier command lines with use counts, ranked most recent and most frequent first.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct History {
    entries: Vec<HistoryEntry>,
    /// Increases by one for every recorded line; ages are counted in commands, not time.
    #[serde(default)]
    tick: u64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
struct HistoryEntry {
    line: String,
    count: u32,
    last: u64,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a line the user ran. Like bash's `ignorespace`, a line typed with a leading
    /// space is not recorded, so users can keep a command out of the history.
    pub fn record(&mut self, line: &str) {
        if line.starts_with(' ') || line.len() > MAX_LINE_LEN {
            return;
        }
        let line = line.trim_end();
        if line.trim().is_empty() || line.contains(['\n', '\r']) {
            return;
        }
        self.tick += 1;
        let tick = self.tick;
        if let Some(entry) = self.entries.iter_mut().find(|e| e.line == line) {
            entry.count = entry.count.saturating_add(1);
            entry.last = tick;
            return;
        }
        self.entries.push(HistoryEntry {
            line: line.to_owned(),
            count: 1,
            last: tick,
        });
        if self.entries.len() > MAX_ENTRIES {
            let worst = (0..self.entries.len())
                .min_by(|&a, &b| self.score(a).total_cmp(&self.score(b)))
                .unwrap_or(0);
            self.entries.swap_remove(worst).zeroize();
        }
    }

    /// Removes one line (for example one the user regrets typing).
    pub fn forget(&mut self, line: &str) {
        if let Some(i) = self.entries.iter().position(|e| e.line == line) {
            self.entries.remove(i).zeroize();
        }
    }

    /// Removes every line.
    pub fn clear(&mut self) {
        self.zeroize();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every line with its rank score, in no particular order.
    pub(crate) fn scored(&self) -> impl Iterator<Item = (&str, f64)> {
        self.scored_where(|_| true)
    }

    /// Like [`Self::scored`], scoring only the lines that pass `keep`.
    pub(crate) fn scored_where(
        &self,
        keep: impl Fn(&str) -> bool,
    ) -> impl Iterator<Item = (&str, f64)> {
        (0..self.entries.len())
            .filter(move |&i| keep(&self.entries[i].line))
            .map(|i| (self.entries[i].line.as_str(), self.score(i)))
    }

    /// Lines, best first.
    pub fn ranked(&self) -> Vec<&str> {
        let mut lines: Vec<_> = self.scored().collect();
        lines.sort_by(|a, b| b.1.total_cmp(&a.1));
        lines.into_iter().map(|(line, _)| line).collect()
    }

    /// Frecency: the last few commands win, then frequency matters more as lines age.
    fn score(&self, i: usize) -> f64 {
        let entry = &self.entries[i];
        let age = self.tick.saturating_sub(entry.last) as f64;
        10.0 * f64::from(entry.count).ln_1p() + 30.0 / (1.0 + age)
    }
}

impl fmt::Debug for History {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "History([{} lines masked])", self.entries.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_counts_and_ranks() {
        let mut h = History::new();
        for _ in 0..20 {
            h.record("ls -la");
        }
        for i in 0..30 {
            h.record(&format!("echo {i}"));
        }
        h.record("df -h");
        let ranked = h.ranked();
        assert_eq!(ranked[0], "df -h", "the most recent line comes first");
        assert_eq!(ranked[1], "ls -la", "then the most frequent");
        assert_eq!(h.len(), 32);
    }

    #[test]
    fn skips_space_prefixed_empty_and_multiline() {
        let mut h = History::new();
        h.record(" mysql -p secret");
        h.record("   ");
        h.record("a\nb");
        h.record(&"x".repeat(MAX_LINE_LEN + 1));
        assert!(h.is_empty());
        h.record("uptime   ");
        assert_eq!(h.ranked(), vec!["uptime"]);
    }

    #[test]
    fn caps_entries_and_forgets() {
        let mut h = History::new();
        for i in 0..MAX_ENTRIES + 10 {
            h.record(&format!("cmd {i}"));
        }
        assert_eq!(h.len(), MAX_ENTRIES);
        h.forget("cmd 5");
        h.forget(&format!("cmd {}", MAX_ENTRIES + 9));
        assert_eq!(h.len(), MAX_ENTRIES - 1);
        h.clear();
        assert!(h.is_empty());
    }

    #[test]
    fn debug_redacts_and_serde_round_trips() {
        let mut h = History::new();
        h.record("ssh admin@10.0.0.1");
        let debug = format!("{h:?}");
        assert!(!debug.contains("admin") && !debug.contains("10.0"));
        let bytes = rmp_serde::to_vec(&h).unwrap();
        let back: History = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(back, h);
    }
}
