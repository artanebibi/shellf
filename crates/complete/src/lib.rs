//! `shellf-complete`: Linux command autocomplete for the terminal (owner feedback item 4).
//! No AI and no network: suggestions come from three sources only.
//!
//! 1. A bundled list of common commands, options and one-line descriptions
//!    ([`builtin_commands`], written for shellf; no GPL completion data).
//! 2. The server's own command names: the UI runs `compgen -c` over SSH and hands the output
//!    to [`parse_compgen`] and [`Completer::set_server_commands`].
//! 3. The user's earlier lines ([`History`]), most recent and most frequent first. The
//!    history is machine data, so the UI stores it in the vault (hard rule 5).
//!
//! [`Completer::complete`] takes the text typed so far on the command line and returns
//! ranked [`Suggestion`]s plus the best one as ghost text to draw after the cursor.

mod builtin;
mod history;

use std::collections::HashMap;
use std::fmt;

pub use builtin::{CommandInfo, OptionInfo, builtin_commands};
pub use history::{History, MAX_ENTRIES, MAX_LINE_LEN};

/// Where a suggestion comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    /// A command name, in the first word of a command.
    Command,
    /// An option or sub-command of the current command, from the bundled list.
    Option,
    /// A whole earlier line from the history that starts with the typed text.
    HistoryLine,
}

/// One suggestion. Accepting it means appending [`Suggestion::append`] to the typed text.
#[derive(Clone, PartialEq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    /// What the list shows: the command, the option, or the whole earlier line.
    pub text: String,
    /// The characters to add after the typed text.
    pub append: String,
    /// One-line description for bundled commands and options.
    pub description: Option<&'static str>,
}

impl fmt::Debug for Suggestion {
    // History lines and server commands are machine data: never in logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Suggestion")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// The result for one keystroke.
#[derive(Clone, Default, PartialEq)]
pub struct Completion {
    /// Best first.
    pub suggestions: Vec<Suggestion>,
    /// Text to draw greyed out after the cursor (Right arrow accepts it). `None` = nothing.
    pub ghost: Option<String>,
}

impl fmt::Debug for Completion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Completion")
            .field("suggestions", &self.suggestions)
            .field("ghost", &self.ghost.as_ref().map(|_| "[masked]"))
            .finish()
    }
}

/// Words that run the next word as a command, such as `sudo ls`.
const WRAPPERS: &[&str] = &[
    "sudo", "time", "nohup", "nice", "watch", "xargs", "env", "exec", "command", "builtin",
];

#[derive(Clone)]
struct Entry {
    name: Box<str>,
    builtin: Option<usize>,
}

/// Ranks suggestions from the bundled list, the server's commands and the history.
#[derive(Clone)]
pub struct Completer {
    /// Sorted by name, no duplicates: the candidates for the first word.
    commands: Vec<Entry>,
}

impl Default for Completer {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Completer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Completer([{} commands])", self.commands.len())
    }
}

impl Completer {
    /// A completer with only the bundled command list.
    pub fn new() -> Self {
        let commands = builtin_commands()
            .iter()
            .enumerate()
            .map(|(i, c)| Entry {
                name: c.name.into(),
                builtin: Some(i),
            })
            .collect();
        Self { commands }
    }

    /// Replaces the command names with the server's own (from [`parse_compgen`]). Bundled
    /// commands the server lacks are no longer offered; their descriptions and options stay
    /// attached to the names the server has.
    pub fn set_server_commands<I, S>(&mut self, names: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let builtin = builtin_commands();
        let mut commands: Vec<Entry> = names
            .into_iter()
            .map(|name| {
                let name: String = name.into();
                let builtin = builtin.binary_search_by(|c| c.name.cmp(&name)).ok();
                Entry {
                    name: name.into_boxed_str(),
                    builtin,
                }
            })
            .collect();
        commands.sort_by(|a, b| a.name.cmp(&b.name));
        commands.dedup_by(|a, b| a.name == b.name);
        self.commands = commands;
    }

    /// Number of command names offered for the first word.
    pub fn command_count(&self) -> usize {
        self.commands.len()
    }

    /// Suggestions for `input`, the text typed so far on the command line (cursor at the
    /// end). At most `limit` suggestions.
    pub fn complete(&self, input: &str, history: &History, limit: usize) -> Completion {
        if input.trim().is_empty() || limit == 0 {
            return Completion::default();
        }
        let ctx = Context::parse(input);
        let lines = history_lines(input, history, limit);

        let mut tokens = match ctx.command {
            None if !ctx.token.is_empty() => self.commands_for(ctx.token, history, limit),
            None => Vec::new(),
            Some(command) => self.options_for(command, &ctx),
        };
        let ghost = lines
            .first()
            .or(tokens.first())
            .map(|s| s.append.clone())
            .filter(|a| !a.is_empty());
        let suggestions = if ctx.command.is_none() {
            tokens.extend(lines);
            tokens
        } else {
            let mut all = lines;
            all.extend(tokens);
            all
        };
        let mut suggestions = suggestions;
        suggestions.truncate(limit);
        Completion { suggestions, ghost }
    }

    fn commands_for(&self, token: &str, history: &History, limit: usize) -> Vec<Suggestion> {
        let start = self.commands.partition_point(|e| &*e.name < token);
        let matches = self.commands[start..]
            .iter()
            .take_while(|e| e.name.starts_with(token))
            .filter(|e| &*e.name != token);
        // How much the user ran each command as a first word.
        let mut used: HashMap<&str, f64> = HashMap::new();
        for (line, score) in history.scored() {
            if let Some(first) = first_command(line).filter(|c| c.starts_with(token)) {
                *used.entry(first).or_default() += score;
            }
        }
        let builtin = builtin_commands();
        let mut ranked: Vec<(&Entry, f64)> = matches
            .map(|e| (e, used.get(&*e.name).copied().unwrap_or(0.0)))
            .collect();
        let order = |(a, sa): &(&Entry, f64), (b, sb): &(&Entry, f64)| {
            sb.total_cmp(sa)
                .then(b.builtin.is_some().cmp(&a.builtin.is_some()))
                .then(a.name.len().cmp(&b.name.len()))
                .then(a.name.cmp(&b.name))
        };
        if ranked.len() > limit {
            ranked.select_nth_unstable_by(limit, order);
            ranked.truncate(limit);
        }
        ranked.sort_by(order);
        ranked
            .into_iter()
            .map(|(e, _)| Suggestion {
                kind: SuggestionKind::Command,
                text: e.name.to_string(),
                append: e.name[token.len()..].to_owned(),
                description: e.builtin.map(|i| builtin[i].description),
            })
            .collect()
    }

    fn options_for(&self, command: &str, ctx: &Context<'_>) -> Vec<Suggestion> {
        let builtin = builtin_commands();
        let Ok(index) = builtin.binary_search_by(|c| c.name.cmp(command)) else {
            return Vec::new();
        };
        let dash = ctx.token.starts_with('-');
        // Sub-commands (`git status`) only as the first argument; options anywhere.
        if !dash && ctx.args_before > 0 {
            return Vec::new();
        }
        builtin[index]
            .options
            .iter()
            .filter(|o| o.flags.iter().all(|f| !ctx.used.contains(f)))
            .filter_map(|o| {
                let flag = o
                    .flags
                    .iter()
                    .find(|f| f.starts_with('-') == dash && f.starts_with(ctx.token))?;
                (*flag != ctx.token).then(|| Suggestion {
                    kind: SuggestionKind::Option,
                    text: (*flag).to_owned(),
                    append: flag[ctx.token.len()..].to_owned(),
                    description: Some(o.description),
                })
            })
            .collect()
    }
}

/// Earlier lines that extend `input`, best first.
fn history_lines(input: &str, history: &History, limit: usize) -> Vec<Suggestion> {
    let mut lines: Vec<(&str, f64)> = history
        .scored_where(|line| line.len() > input.len() && line.starts_with(input))
        .collect();
    let order = |a: &(&str, f64), b: &(&str, f64)| b.1.total_cmp(&a.1);
    if lines.len() > limit {
        lines.select_nth_unstable_by(limit, order);
        lines.truncate(limit);
    }
    lines.sort_by(order);
    lines
        .into_iter()
        .map(|(line, _)| Suggestion {
            kind: SuggestionKind::HistoryLine,
            text: line.to_owned(),
            append: line[input.len()..].to_owned(),
            description: None,
        })
        .collect()
}

/// The command name a history line starts with, skipping wrappers such as `sudo`.
fn first_command(line: &str) -> Option<&str> {
    let first = line.split(['|', '&', ';', '(', '`']).next().unwrap_or("");
    let mut after_wrapper = false;
    first.split_whitespace().find(|word| {
        if WRAPPERS.contains(word) || (word.contains('=') && !word.starts_with('-')) {
            after_wrapper = true;
            false
        } else {
            !(after_wrapper && word.starts_with('-'))
        }
    })
}

/// The shape of the typed text around the cursor.
struct Context<'a> {
    /// The word being typed (empty right after a space).
    token: &'a str,
    /// The current command's name, or `None` when the token is itself the command name.
    command: Option<&'a str>,
    /// Arguments between the command name and the token.
    args_before: usize,
    /// Words already typed after the command name.
    used: Vec<&'a str>,
}

impl<'a> Context<'a> {
    fn parse(input: &'a str) -> Self {
        // The last simple command: after a pipe, `;`, `&&`, `||`, `(` or a backtick.
        let start = input.rfind(['|', '&', ';', '(', '`']).map_or(0, |i| i + 1);
        let segment = &input[start..];
        let mut words: Vec<&str> = segment.split_whitespace().collect();
        let token = if segment.ends_with(char::is_whitespace) {
            ""
        } else {
            words.pop().unwrap_or("")
        };
        // Skip `sudo -u x`, `FOO=1` and similar so the real command is found.
        let mut i = 0;
        while i < words.len() {
            let word = words[i];
            if WRAPPERS.contains(&word) || (word.contains('=') && !word.starts_with('-')) {
                i += 1;
                while i < words.len() && words[i].starts_with('-') {
                    i += 1;
                }
            } else {
                break;
            }
        }
        let rest = &words[i..];
        match rest.split_first() {
            None => Self {
                token,
                command: None,
                args_before: 0,
                used: Vec::new(),
            },
            Some((command, args)) => Self {
                token,
                command: Some(command),
                args_before: args.len(),
                used: args.to_vec(),
            },
        }
    }
}

/// Parses `compgen -c` output (one name per line) into command names: no duplicates, no
/// blank lines, and nothing that is not a plain command name (completion helper functions
/// starting with `_`, shell keywords such as `[[` or `{`, names with spaces or slashes).
pub fn parse_compgen(output: &str) -> Vec<String> {
    let mut names: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 128
                && !name.starts_with('_')
                && !name.starts_with('-')
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ':' | '@'))
        })
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests;
