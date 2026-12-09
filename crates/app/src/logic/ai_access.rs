//! AI access (decision 195): what a local AI agent may see and run, decided from the vault.
//! Pure, so it is tested on any system. The app turns a [`Prepared`] run into an SSH exec
//! after the user approved it.

use std::collections::BTreeMap;

use shellf_core::{SessionId, VaultData};
use shellf_mcp::protocol::{CommandInfo, MachineInfo, ParamInfo};
use shellf_mcp::template;

use super::tree::TreeData;

/// The longest command output handed back to the AI (the rest is cut, with a note).
pub const MAX_OUTPUT: usize = 256 * 1024;

/// The machines the AI may use: picked in Settings and still saved.
pub fn machines(data: &VaultData) -> Vec<MachineInfo> {
    let tree = TreeData::from_vault(data);
    data.sessions
        .iter()
        .filter(|s| data.ai_access.machines.contains(&s.id))
        .map(|s| MachineInfo {
            id: s.id.to_string(),
            name: s.name.clone(),
            folder: s.folder.map(|f| tree.folder_path(f)),
        })
        .collect()
}

/// The commands the AI may run, with their parameters. A template that does not parse is
/// left out (Settings shows why).
pub fn commands(data: &VaultData) -> Vec<CommandInfo> {
    data.ai_access
        .commands
        .iter()
        .filter_map(|c| {
            let params = template::parse(&c.template).ok()?;
            Some(CommandInfo {
                id: c.id.to_string(),
                name: c.name.clone(),
                description: c.description.clone(),
                template: c.template.clone(),
                params: params
                    .iter()
                    .map(|p| ParamInfo {
                        name: p.name.clone(),
                        kind: p.kind.describe(),
                    })
                    .collect(),
            })
        })
        .collect()
}

/// A run that passed every check and waits for the user's approval (or runs at once).
#[derive(Clone, PartialEq, Eq)]
pub struct Prepared {
    pub machine: SessionId,
    pub machine_name: String,
    pub command_name: String,
    /// The command line as the user reads it in the approval dialog and the log.
    pub rendered: String,
    /// What goes to the SSH exec channel (`sh -c '…'` with stderr and the exit status).
    pub wrapped: String,
    /// One of the allowed commands (`false`: a command line the AI proposed, which always
    /// waits for the user's approval).
    pub allowed: bool,
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Prepared { .. }")
    }
}

/// Why a run was refused before it reached the user. The text goes back to the AI and into
/// the log; it names the rule, never a value.
pub fn prepare(
    data: &VaultData,
    machine: &str,
    command: &str,
    params: &BTreeMap<String, String>,
) -> Result<Prepared, String> {
    let session = data
        .sessions
        .iter()
        .find(|s| s.id.to_string() == machine.trim())
        .filter(|s| data.ai_access.machines.contains(&s.id))
        .ok_or_else(|| {
            "That machine is not one the AI may use. Call list_machines for the ids.".to_owned()
        })?;
    let cmd = data
        .ai_access
        .commands
        .iter()
        .find(|c| c.id.to_string() == command.trim())
        .ok_or_else(|| {
            "That command is not one the AI may run. Call list_commands for the ids.".to_owned()
        })?;
    let rendered = template::render(&cmd.template, params).map_err(|e| e.to_string())?;
    Ok(Prepared {
        machine: session.id,
        machine_name: session.name.clone(),
        command_name: cmd.name.clone(),
        wrapped: template::wrap_for_exec(&rendered),
        rendered,
        allowed: true,
    })
}

/// The longest command line the AI may propose.
pub const MAX_OTHER: usize = 4096;

/// A command line the AI proposed that is not in the allowed list. It is never run without
/// the user's approval; this only checks the machine and that the line is usable.
pub fn prepare_other(
    data: &VaultData,
    machine: &str,
    command_line: &str,
) -> Result<Prepared, String> {
    if !data.ai_access.allow_other {
        return Err(
            "The user only allows the commands from list_commands. Use run_command.".to_owned(),
        );
    }
    let session = data
        .sessions
        .iter()
        .find(|s| s.id.to_string() == machine.trim())
        .filter(|s| data.ai_access.machines.contains(&s.id))
        .ok_or_else(|| {
            "That machine is not one the AI may use. Call list_machines for the ids.".to_owned()
        })?;
    let line = command_line.trim();
    if line.is_empty() {
        return Err("The command line is empty.".to_owned());
    }
    if line.len() > MAX_OTHER || line.contains('\0') {
        return Err("The command line is too long or has a NUL byte.".to_owned());
    }
    Ok(Prepared {
        machine: session.id,
        machine_name: session.name.clone(),
        command_name: "Other command (not in the allowed list)".to_owned(),
        wrapped: template::wrap_for_exec(line),
        rendered: line.to_owned(),
        allowed: false,
    })
}

/// A command line turned into a template that runs exactly that line ("Allow and add to my
/// commands"): braces are doubled so they stay literal.
pub fn literal_template(command_line: &str) -> String {
    command_line.trim().replace('{', "{{").replace('}', "}}")
}

/// A short name for a command added from an approval: its first two words.
pub fn name_for(command_line: &str) -> String {
    let words: Vec<&str> = command_line.split_whitespace().take(2).collect();
    let name = words.join(" ");
    if name.is_empty() {
        "Command".to_owned()
    } else {
        name
    }
}

/// Splits the `[exit status N]` line the wrapper prints off the end of the output.
pub fn split_exit_status(output: &str) -> (String, Option<i32>) {
    let trimmed = output.trim_end_matches(['\n', '\r']);
    if let Some(at) = trimmed.rfind("[exit status ") {
        let tail = &trimmed[at + "[exit status ".len()..];
        if let Some(number) = tail.strip_suffix(']')
            && let Ok(code) = number.trim().parse::<i32>()
        {
            let body = trimmed[..at].trim_end_matches(['\n', '\r']);
            return (body.to_owned(), Some(code));
        }
    }
    (output.to_owned(), None)
}

/// Cuts output to [`MAX_OUTPUT`] bytes on a character boundary, with a note.
pub fn cap_output(mut text: String) -> String {
    if text.len() <= MAX_OUTPUT {
        return text;
    }
    let mut end = MAX_OUTPUT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str("\n[output cut: more than 256 KB]");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use shellf_core::{AiCommand, Auth, CountryCode, Location, Session};

    fn data() -> (VaultData, SessionId, SessionId, String, String) {
        let mut data = VaultData::default();
        let a = Session::new(
            "web-1",
            "10.0.0.1",
            "root",
            Location::country(CountryCode::parse("DE").unwrap()),
            Auth::Agent,
        );
        let b = Session::new(
            "db-1",
            "10.0.0.2",
            "root",
            Location::country(CountryCode::parse("DE").unwrap()),
            Auth::Agent,
        );
        let (ida, idb) = (a.id, b.id);
        data.sessions = vec![a, b];
        data.ai_access.machines = vec![ida];
        let status = AiCommand::new("Service status", "", "systemctl status {service}");
        let broken = AiCommand::new("Broken", "", "echo {oops");
        let (cmd, broken_id) = (status.id.to_string(), broken.id.to_string());
        data.ai_access.commands = vec![status, broken];
        (data, ida, idb, cmd, broken_id)
    }

    #[test]
    fn only_picked_machines_and_valid_commands_are_listed() {
        let (data, ida, _, cmd, _) = data();
        let m = machines(&data);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].id, ida.to_string());
        assert_eq!(m[0].name, "web-1");
        let c = commands(&data);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].id, cmd);
        assert_eq!(c[0].params[0].name, "service");
    }

    #[test]
    fn prepare_checks_machine_command_and_params() {
        let (data, ida, idb, cmd, broken) = data();
        let mut params = BTreeMap::new();
        params.insert("service".to_owned(), "nginx".to_owned());
        let ok = prepare(&data, &ida.to_string(), &cmd, &params).unwrap();
        assert_eq!(ok.machine, ida);
        assert_eq!(ok.rendered, "systemctl status 'nginx'");
        assert!(ok.wrapped.starts_with("sh -c "));
        // A machine that exists but was not picked.
        assert!(prepare(&data, &idb.to_string(), &cmd, &params).is_err());
        // An unknown command, a template that does not parse.
        assert!(prepare(&data, &ida.to_string(), "nope", &params).is_err());
        assert!(prepare(&data, &ida.to_string(), &broken, &params).is_err());
        // A value that would break out of the command is refused.
        params.insert("service".to_owned(), "x; rm -rf /".to_owned());
        let err = prepare(&data, &ida.to_string(), &cmd, &params).unwrap_err();
        assert!(!err.contains("rm -rf"));
        // A missing parameter.
        assert!(prepare(&data, &ida.to_string(), &cmd, &BTreeMap::new()).is_err());
    }

    #[test]
    fn other_commands_check_machine_switch_and_line() {
        let (mut data, ida, idb, _, _) = data();
        let ok = prepare_other(&data, &ida.to_string(), "  uname -a ").unwrap();
        assert!(!ok.allowed);
        assert_eq!(ok.rendered, "uname -a");
        assert!(ok.wrapped.starts_with("sh -c "));
        assert!(prepare_other(&data, &idb.to_string(), "uname").is_err());
        assert!(prepare_other(&data, &ida.to_string(), "   ").is_err());
        assert!(prepare_other(&data, &ida.to_string(), &"x".repeat(MAX_OTHER + 1)).is_err());
        data.ai_access.allow_other = false;
        assert!(prepare_other(&data, &ida.to_string(), "uname").is_err());
        // Added from an approval: the same line, braces kept literal.
        let t = literal_template("awk '{print $1}' /etc/hosts");
        assert_eq!(
            template::render(&t, &BTreeMap::new()).unwrap(),
            "awk '{print $1}' /etc/hosts"
        );
        assert_eq!(name_for("  df -h /var "), "df -h");
    }

    #[test]
    fn exit_status_and_cap() {
        assert_eq!(
            split_exit_status("hello\n\n[exit status 3]\n"),
            ("hello".to_owned(), Some(3))
        );
        assert_eq!(
            split_exit_status("no marker"),
            ("no marker".to_owned(), None)
        );
        let long = "é".repeat(MAX_OUTPUT);
        let capped = cap_output(long);
        assert!(capped.ends_with("more than 256 KB]"));
        assert!(capped.len() <= MAX_OUTPUT + 40);
    }
}
