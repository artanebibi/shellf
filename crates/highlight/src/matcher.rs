//! One compiled matcher for a list of rules (spec F12 "Performance").
//!
//! A single [`RegexSet`] built from every active rule finds, in one pass over a line, which
//! rules match at all. Most lines match few rules or none, so only those rules then run on
//! their own to find positions, in priority order. A match that overlaps text an earlier
//! rule already claimed is dropped, so the first rule in the list wins.

use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder, RegexSet, RegexSetBuilder};
use shellf_core::{HighlightRule, HighlightStyle};

/// Compiled programs bigger than this are refused as too complex (per rule).
const SIZE_LIMIT: usize = 2 * 1024 * 1024;

/// A rule that takes longer than this on one line is slow (spec: 1 ms). Debug builds are
/// far slower, so they get more room.
const RULE_BUDGET: Duration = if cfg!(debug_assertions) {
    Duration::from_millis(25)
} else {
    Duration::from_millis(1)
};

/// A slow rule is switched off after this many slow lines, so one cold start (the lazy
/// DFA builds its states on first use) cannot switch off a good rule.
const STRIKES: u8 = 3;

/// A rule to compile, with where it came from (for notices).
#[derive(Clone)]
pub struct RuleSource<'a> {
    pub rule: &'a HighlightRule,
    /// Treat `\b`, `\d` and `\w` as ASCII (built-in rules).
    pub builtin: bool,
    /// Shown in notices, e.g. "Errors (red), rule 1".
    pub label: String,
}

/// A rule that could not be used, in plain words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleProblem {
    /// Index into the list given to [`Matcher::new`].
    pub index: usize,
    pub message: String,
}

/// A match: byte range in the line and the style to paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    pub style: HighlightStyle,
    /// Index into the list given to [`Matcher::new`].
    pub rule: usize,
}

struct Compiled {
    regex: Regex,
    style: HighlightStyle,
    index: usize,
    label: String,
    strikes: u8,
    off: bool,
}

/// All active rules as one matcher.
pub struct Matcher {
    set: RegexSet,
    rules: Vec<Compiled>,
    notices: Vec<String>,
}

/// The full pattern for a rule, with its case and whole-word switches applied.
pub fn rule_pattern(rule: &HighlightRule, builtin: bool) -> Result<String, String> {
    if rule.pattern.is_empty() {
        return Err("The rule has nothing to look for yet.".into());
    }
    let core = if rule.regex {
        let p = if builtin {
            crate::builtin::ascii_classes(&rule.pattern)
        } else {
            rule.pattern.clone()
        };
        check(&p)?;
        p
    } else {
        regex::escape(&rule.pattern)
    };
    let mut p = format!("(?:{core})");
    if rule.whole_word {
        p = format!(r"(?-u:\b{{start-half}}){p}(?-u:\b{{end-half}})");
    }
    if !rule.case_sensitive {
        p = format!("(?i:{p})");
    }
    check(&p)?;
    Ok(p)
}

fn build(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern).size_limit(SIZE_LIMIT).build()
}

fn check(pattern: &str) -> Result<(), String> {
    build(pattern).map(|_| ()).map_err(|e| explain(&e))
}

/// A regex error in plain words.
pub fn explain(err: &regex::Error) -> String {
    let text = match err {
        regex::Error::CompiledTooBig(_) => {
            return "This pattern is too complex. Try a shorter or simpler one.".into();
        }
        regex::Error::Syntax(text) => text.as_str(),
        _ => "",
    };
    let hint = if text.contains("unclosed group") {
        "A bracket ( is opened but never closed with )."
    } else if text.contains("unopened group") {
        "There is a ) without a matching (."
    } else if text.contains("unclosed character class") {
        "A [ is opened but never closed with ]."
    } else if text.contains("repetition operator missing expression") {
        "A *, + or ? has nothing before it to repeat. Put a \\ in front to look for the sign itself."
    } else if text.contains("invalid repetition count") || text.contains("decimal") {
        "A count in { } is not valid. Write it like {3} or {2,5}, or put a \\ before {."
    } else if text.contains("unrecognized escape") || text.contains("incomplete escape") {
        "A \\ is followed by a letter that has no special meaning. Use \\\\ to look for a backslash."
    } else if text.contains("look-around") {
        "Look-ahead and look-behind, such as (?= or (?<=, are not supported."
    } else if text.contains("backreference") {
        "Back-references such as \\1 are not supported."
    } else if text.contains("invalid character class range") {
        "A range in [ ] goes backwards, such as [z-a]. Put the smaller character first."
    } else if text.contains("empty character class") {
        "A [ ] contains nothing."
    } else if text.contains("flag") {
        "A (?...) switch is not valid. Supported switches are i, m, s, x and u."
    } else {
        "This is not a valid regular expression. Check brackets, backslashes and the signs ( ) [ ] { } * + ? | that have a special meaning."
    };
    hint.to_string()
}

impl Matcher {
    /// Compiles every enabled rule. Rules that cannot compile are left out and reported.
    pub fn new(sources: &[RuleSource<'_>]) -> (Self, Vec<RuleProblem>) {
        let mut problems = Vec::new();
        let mut patterns = Vec::new();
        let mut rules = Vec::new();
        for (index, src) in sources.iter().enumerate() {
            if !src.rule.enabled {
                continue;
            }
            match rule_pattern(src.rule, src.builtin)
                .and_then(|p| build(&p).map(|r| (p, r)).map_err(|e| explain(&e)))
            {
                Ok((pattern, regex)) => {
                    patterns.push(pattern);
                    rules.push(Compiled {
                        regex,
                        style: src.rule.style,
                        index,
                        label: src.label.clone(),
                        strikes: 0,
                        off: false,
                    });
                }
                Err(message) => problems.push(RuleProblem { index, message }),
            }
        }
        let set = RegexSetBuilder::new(&patterns)
            .size_limit(SIZE_LIMIT.saturating_mul(patterns.len().max(1)))
            .build()
            .unwrap_or_else(|_| {
                // Each pattern compiled alone, so only the combined size can fail: fall back
                // to "every rule may match" and let each rule run on its own.
                problems.push(RuleProblem {
                    index: usize::MAX,
                    message: "The rules together are too complex for one fast matcher; \
                              highlighting may be slower."
                        .into(),
                });
                RegexSet::empty()
            });
        (
            Self {
                set,
                rules,
                notices: Vec::new(),
            },
            problems,
        )
    }

    /// No rules at all.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The matches in `line`, sorted by position, never overlapping.
    pub fn find(&mut self, line: &str) -> Vec<Match> {
        let mut out: Vec<Match> = Vec::new();
        if self.rules.is_empty() || line.trim().is_empty() {
            return out;
        }
        let hits: Vec<usize> = if self.set.len() == self.rules.len() {
            self.set.matches(line).into_iter().collect()
        } else {
            (0..self.rules.len()).collect()
        };
        for i in hits {
            let rule = &mut self.rules[i];
            if rule.off {
                continue;
            }
            let started = Instant::now();
            for m in rule.regex.find_iter(line) {
                if m.is_empty() {
                    continue;
                }
                let at = out.partition_point(|x| x.start < m.start());
                let clash_before = at > 0 && out[at - 1].end > m.start();
                let clash_after = at < out.len() && out[at].start < m.end();
                if !clash_before && !clash_after {
                    out.insert(
                        at,
                        Match {
                            start: m.start(),
                            end: m.end(),
                            style: rule.style,
                            rule: rule.index,
                        },
                    );
                }
            }
            if started.elapsed() > RULE_BUDGET {
                rule.strikes += 1;
                if rule.strikes >= STRIKES {
                    rule.off = true;
                    self.notices.push(format!(
                        "{} was switched off: it took more than 1 ms per line.",
                        rule.label
                    ));
                }
            }
        }
        out
    }

    /// Notices about rules switched off for being slow, once each.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }
}
