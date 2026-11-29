//! The bundled list of common Linux commands (`data/commands.txt`, written for shellf).

use std::sync::OnceLock;

/// One bundled command: its name, a one-line description and its common options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub options: Vec<OptionInfo>,
}

/// One option or sub-command of a bundled command. `flags` holds every spelling, for example
/// `["-r", "-R", "--recursive"]`; sub-commands such as `git status` have one flag, `status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionInfo {
    pub flags: Vec<&'static str>,
    pub description: &'static str,
}

const DATA: &str = include_str!("../data/commands.txt");

/// The bundled commands, sorted by name. Parsed once, on first use.
pub fn builtin_commands() -> &'static [CommandInfo] {
    static PARSED: OnceLock<Vec<CommandInfo>> = OnceLock::new();
    PARSED.get_or_init(|| parse(DATA))
}

/// Parses the `name | description` / indented `-f, --flag | description` format.
fn parse(data: &'static str) -> Vec<CommandInfo> {
    let mut commands: Vec<CommandInfo> = Vec::new();
    for line in data.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((left, description)) = line.split_once(" | ") else {
            continue;
        };
        let description = description.trim();
        if line.starts_with(char::is_whitespace) {
            if let Some(command) = commands.last_mut() {
                let flags = left.split(", ").map(str::trim).filter(|f| !f.is_empty());
                command.options.push(OptionInfo {
                    flags: flags.collect(),
                    description,
                });
            }
        } else {
            commands.push(CommandInfo {
                name: left.trim(),
                description,
                options: Vec::new(),
            });
        }
    }
    commands.sort_by(|a, b| a.name.cmp(b.name));
    commands.dedup_by(|a, b| a.name == b.name);
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_list_parses_and_is_sorted() {
        let commands = builtin_commands();
        assert!(commands.len() > 100);
        assert!(commands.windows(2).all(|w| w[0].name < w[1].name));
        let ls = commands.iter().find(|c| c.name == "ls").unwrap();
        assert_eq!(ls.description, "List folder contents");
        let all = ls.options.iter().find(|o| o.flags.contains(&"-a")).unwrap();
        assert_eq!(all.flags, vec!["-a", "--all"]);
        assert!(commands.iter().all(|c| !c.description.is_empty()));
        assert!(
            commands
                .iter()
                .flat_map(|c| &c.options)
                .all(|o| !o.flags.is_empty() && !o.description.is_empty())
        );
    }

    #[test]
    fn parse_skips_comments_and_attaches_options() {
        let parsed = parse("# c\nzz | Zed\n  -q, --quiet | Quiet\naa | Ay\n");
        assert_eq!(parsed[0].name, "aa");
        assert_eq!(parsed[1].options[0].flags, vec!["-q", "--quiet"]);
    }
}
