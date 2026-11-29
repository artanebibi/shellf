use std::time::Instant;

use super::*;

fn texts(c: &Completion) -> Vec<&str> {
    c.suggestions.iter().map(|s| s.text.as_str()).collect()
}

#[test]
fn first_word_suggests_commands_with_descriptions() {
    let c = Completer::new().complete("sy", &History::new(), 10);
    assert_eq!(texts(&c), vec!["systemctl"]);
    assert_eq!(c.suggestions[0].kind, SuggestionKind::Command);
    assert_eq!(c.suggestions[0].append, "stemctl");
    assert!(c.suggestions[0].description.is_some());
    assert_eq!(c.ghost.as_deref(), Some("stemctl"));
}

#[test]
fn shorter_and_used_commands_rank_first() {
    let completer = Completer::new();
    let c = completer.complete("ap", &History::new(), 10);
    assert_eq!(texts(&c), vec!["apt", "apt-get"]);
    let mut h = History::new();
    h.record("apt-get update");
    let c = completer.complete("ap", &h, 10);
    assert_eq!(texts(&c)[0], "apt-get");
}

#[test]
fn history_line_wins_the_ghost_text() {
    let mut h = History::new();
    h.record("git status");
    let c = Completer::new().complete("gi", &h, 10);
    assert_eq!(c.ghost.as_deref(), Some("t status"));
    assert_eq!(texts(&c), vec!["git", "git status"]);
    let c = Completer::new().complete("git s", &h, 10);
    assert_eq!(c.suggestions[0].kind, SuggestionKind::HistoryLine);
    assert_eq!(c.ghost.as_deref(), Some("tatus"));
}

#[test]
fn options_after_the_command() {
    let completer = Completer::new();
    let c = completer.complete("ls --a", &History::new(), 10);
    assert_eq!(texts(&c), vec!["--all", "--almost-all"]);
    assert_eq!(c.ghost.as_deref(), Some("ll"));
    // Options already typed are not offered again.
    let c = completer.complete("ls -a -", &History::new(), 50);
    assert!(!texts(&c).contains(&"-a") && !texts(&c).contains(&"--all"));
    assert!(texts(&c).contains(&"-l"));
}

#[test]
fn subcommands_only_as_first_argument() {
    let completer = Completer::new();
    let c = completer.complete("systemctl re", &History::new(), 10);
    assert_eq!(texts(&c), vec!["restart", "reload"]);
    let c = completer.complete("git ", &History::new(), 100);
    assert!(texts(&c).contains(&"status"));
    let c = completer.complete("systemctl restart ng", &History::new(), 10);
    assert!(c.suggestions.is_empty());
}

#[test]
fn wrappers_pipes_and_env_are_skipped() {
    let completer = Completer::new();
    let h = History::new();
    assert_eq!(
        texts(&completer.complete("sudo -E systemc", &h, 5)),
        vec!["systemctl"]
    );
    assert_eq!(
        texts(&completer.complete("ps aux | gre", &h, 5)),
        vec!["grep"]
    );
    assert_eq!(
        texts(&completer.complete("LANG=C sor", &h, 5)),
        vec!["sort"]
    );
    // A fully typed option has nothing left to append.
    assert!(!texts(&completer.complete("dmesg | grep -i", &h, 5)).contains(&"-i"));
    assert_eq!(
        texts(&completer.complete("dmesg | grep --ignore", &h, 5)),
        vec!["--ignore-case"]
    );
}

#[test]
fn empty_input_and_unknown_commands_give_nothing() {
    let completer = Completer::new();
    assert_eq!(
        completer.complete("", &History::new(), 10),
        Completion::default()
    );
    assert_eq!(
        completer.complete("   ", &History::new(), 10),
        Completion::default()
    );
    assert!(
        completer
            .complete("frobnicate --x", &History::new(), 10)
            .suggestions
            .is_empty()
    );
    assert!(
        completer
            .complete("ls", &History::new(), 0)
            .suggestions
            .is_empty()
    );
}

#[test]
fn limit_is_respected() {
    let c = Completer::new().complete("git ", &History::new(), 3);
    assert_eq!(c.suggestions.len(), 3);
}

#[test]
fn compgen_output_is_cleaned() {
    let out = "ls\n\nls\n_comp_helper\n[[\n{\nmy-tool\nfoo bar\n /bin/x\npython3.12\nif\n";
    assert_eq!(
        parse_compgen(out),
        vec!["if", "ls", "my-tool", "python3.12"]
    );
}

#[test]
fn server_commands_replace_the_list_but_keep_descriptions() {
    let mut completer = Completer::new();
    completer.set_server_commands(parse_compgen("apt\nzypper-custom\nls\n"));
    assert_eq!(completer.command_count(), 3);
    let h = History::new();
    assert_eq!(texts(&completer.complete("ap", &h, 5)), vec!["apt"]);
    assert!(
        completer.complete("ap", &h, 5).suggestions[0]
            .description
            .is_some()
    );
    let c = completer.complete("zy", &h, 5);
    assert_eq!(texts(&c), vec!["zypper-custom"]);
    assert_eq!(c.suggestions[0].description, None);
}

#[test]
fn debug_output_hides_machine_data() {
    let mut h = History::new();
    h.record("ssh root@db1.example.org");
    let c = Completer::new().complete("ssh ", &h, 5);
    let debug = format!("{c:?} {:?}", Completer::new());
    assert!(!debug.contains("db1") && !debug.contains("root"));
}

#[test]
fn fast_with_5000_commands_and_full_history() {
    let mut completer = Completer::new();
    completer.set_server_commands((0..5000).map(|i| format!("cmd{i:04}")));
    let mut h = History::new();
    for i in 0..MAX_ENTRIES {
        h.record(&format!("cmd{:04} --flag value {i}", i % 5000));
    }
    let inputs = ["c", "cm", "cmd1", "cmd0042 ", "cmd0042 --f", "ls -", "x"];
    let rounds = 20;
    let start = Instant::now();
    for _ in 0..rounds {
        for input in inputs {
            std::hint::black_box(completer.complete(input, &h, 20));
        }
    }
    let per_call = start.elapsed() / (rounds * inputs.len() as u32);
    // Debug builds are far slower than release; the target is well under 1 ms in release.
    let budget_us = if cfg!(debug_assertions) { 20_000 } else { 1000 };
    assert!(
        per_call.as_micros() < budget_us,
        "complete() took {per_call:?} per call"
    );
}
