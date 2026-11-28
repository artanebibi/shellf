use shellf_core::{HighlightChoice, HighlightColor, HighlightRule, HighlightSet, HighlightStyle};
use shellf_term::{Frame, FrameLine, Rgb, Run, Underline};

use super::*;

const FG: Rgb = Rgb {
    r: 200,
    g: 200,
    b: 200,
};
const BG: Rgb = Rgb { r: 0, g: 0, b: 0 };

fn ansi() -> [Rgb; 16] {
    std::array::from_fn(|i| Rgb {
        r: i as u8 * 10,
        g: 1,
        b: 2,
    })
}

fn run(start: u16, text: &str) -> Run {
    Run {
        start_col: start,
        width: text.chars().count() as u16,
        text: text.into(),
        fg: FG,
        bg: BG,
        bold: false,
        italic: false,
        underline: Underline::None,
        strikethrough: false,
    }
}

fn frame(lines: &[&str]) -> Frame {
    Frame {
        cols: 80,
        rows: lines.len() as u16,
        lines: lines
            .iter()
            .map(|l| FrameLine {
                runs: vec![run(0, l)],
            })
            .collect(),
        cursor: None,
        display_offset: 0,
        history_size: 0,
        default_fg: FG,
        default_bg: BG,
        alt_screen: false,
        ansi: ansi(),
    }
}

fn library_matcher(ids: &[&str]) -> Matcher {
    let lib = Library::new();
    let sets: Vec<&HighlightSet> = ids
        .iter()
        .map(|id| lib.builtins().iter().find(|s| s.id == *id).expect("set"))
        .collect();
    let (m, problems) = compile(&sets, |_| true);
    assert!(problems.is_empty(), "{problems:?}");
    m
}

/// The matched texts of `line` for one built-in set.
fn hits(id: &str, line: &str) -> Vec<String> {
    let mut m = library_matcher(&[id]);
    m.find(line)
        .into_iter()
        .map(|x| line[x.start..x.end].to_string())
        .collect()
}

fn word(pattern: &str, fg: u8) -> HighlightRule {
    HighlightRule {
        pattern: pattern.into(),
        style: HighlightStyle {
            fg: Some(HighlightColor::Ansi(fg)),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn user_set(id: &str, rules: Vec<HighlightRule>) -> HighlightSet {
    HighlightSet {
        id: id.into(),
        name: "Mine".into(),
        rules,
        on_by_default: true,
    }
}

#[test]
fn every_builtin_set_compiles_and_has_unique_ids() {
    let sets = builtin_sets();
    assert!(sets.len() >= 13);
    let all: Vec<&HighlightSet> = sets.iter().collect();
    let (m, problems) = compile(&all, |_| true);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(!m.is_empty());
    let mut ids: Vec<&str> = sets.iter().map(|s| s.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), sets.len());
    let off: Vec<&str> = sets
        .iter()
        .filter(|s| !s.on_by_default)
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(off, ["paths", "numbers"]);
}

#[test]
fn builtin_sets_find_what_the_spec_lists() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "errors",
            "ssh: connect: Connection refused",
            &["Connection refused"],
        ),
        (
            "errors",
            "ls: x: No such file or directory",
            &["No such file or directory"],
        ),
        (
            "errors",
            "Build FAILED with 2 errors",
            &["FAILED", "errors"],
        ),
        ("errors", "terror and errorless", &[]),
        (
            "warnings",
            "warning: deprecated option",
            &["warning", "deprecated"],
        ),
        ("warnings", "bash: foo: command not found", &["not found"]),
        ("success", "[  OK  ] Started nginx", &["[  OK  ]"]),
        ("success", "tests passed, build done", &["passed", "done"]),
        ("success", "token booking", &[]),
        ("log-levels", "12:00 INFO start DEBUG x", &["INFO", "DEBUG"]),
        (
            "log-levels",
            "EMERG CRIT ALERT NOTICE",
            &["EMERG", "CRIT", "ALERT", "NOTICE"],
        ),
        ("network", "ping 192.168.1.10/24 ok", &["192.168.1.10/24"]),
        ("network", "not an ip 999.1.1.1", &[]),
        (
            "network",
            "addr fe80::1ff:fe23:4567:890a and ::1",
            &["fe80::1ff:fe23:4567:890a", "::1"],
        ),
        ("network", "std::vector<int>", &[]),
        (
            "network",
            "ether 00:1a:2b:3c:4d:5e brd",
            &["00:1a:2b:3c:4d:5e"],
        ),
        (
            "network",
            "see https://example.com/a?b=1.",
            &["https://example.com/a?b=1"],
        ),
        ("network", "mail ops@example.org now", &["ops@example.org"]),
        (
            "network",
            "listen db.example.com:5432",
            &["db.example.com:5432"],
        ),
        ("network", "time 10:20:30", &[]),
        (
            "identifiers",
            "id 3c1e9a52-7d41-4b6e-9f0a-2a8e6c1d5b77",
            &["3c1e9a52-7d41-4b6e-9f0a-2a8e6c1d5b77"],
        ),
        ("identifiers", "a1b2c3d fix the bug", &["a1b2c3d"]),
        (
            "time",
            "2026-11-28T10:20:30.5Z start",
            &["2026-11-28T10:20:30.5Z"],
        ),
        ("time", "Nov  3 04:05:06 host sshd", &["Nov  3 04:05:06"]),
        ("time", "took 12ms then 3.4s", &["12ms", "3.4s"]),
        ("http", "\"GET /x HTTP/1.1\" 404 12", &["GET", "\" 404"]),
        ("http", "< HTTP/2 200", &["HTTP/2 200"]),
        (
            "services",
            "Active: active (running) since",
            &["active (running)"],
        ),
        ("services", "Active: inactive (dead)", &["inactive (dead)"]),
        (
            "danger",
            "root@web-01:~# rm -rf /tmp/x",
            &["root@web-01", "rm -rf"],
        ),
        ("danger", "mysql> drop table users;", &["drop table"]),
        (
            "danger",
            "sudo shutdown -h now; mkfs.ext4 /dev/sdb",
            &["shutdown", "mkfs.ext4"],
        ),
        ("danger", "rm -f file; ls -rf", &[]),
        (
            "packages",
            "E: Unable to locate package foo",
            &["E: Unable to locate package foo"],
        ),
        ("packages", "npm ERR! code ENOENT", &["npm ERR!"]),
        ("paths", "tail /var/log/syslog now", &["/var/log/syslog"]),
        ("paths", "a/b is relative", &[]),
        ("numbers", "3 files, 4.5 GB", &["3", "4.5"]),
    ];
    for (id, line, want) in cases {
        assert_eq!(hits(id, line), *want, "set {id}: {line}");
    }
}

#[test]
fn builtins_handle_non_ascii_lines() {
    assert_eq!(hits("errors", "Ärger: error über alles"), ["error"]);
    assert_eq!(hits("time", "dauerte 5µs"), ["5µs"]);
}

#[test]
fn first_rule_wins_and_overlaps_are_dropped() {
    let set = user_set(
        "user-a",
        vec![
            word("connection refused", 1),
            word("refused", 2),
            word("con", 3),
        ],
    );
    let (mut m, _) = compile(&[&set], |_| false);
    let found = m.find("ssh: Connection refused, refused");
    let got: Vec<(usize, usize, Option<HighlightColor>)> =
        found.iter().map(|x| (x.start, x.end, x.style.fg)).collect();
    assert_eq!(
        got,
        [
            (5, 23, Some(HighlightColor::Ansi(1))),
            (25, 32, Some(HighlightColor::Ansi(2)))
        ]
    );
}

#[test]
fn plain_words_are_literal_and_respect_switches() {
    let mut r = word("[x]", 1);
    r.whole_word = false;
    let set = user_set("user-a", vec![r]);
    let (mut m, p) = compile(&[&set], |_| false);
    assert!(p.is_empty());
    assert_eq!(m.find("a [x] b x").len(), 1);

    let mut r = word("Fail", 1);
    r.case_sensitive = true;
    let (mut m, _) = compile(&[&user_set("u", vec![r])], |_| false);
    assert_eq!(m.find("fail Fail Failing").len(), 1);

    let mut r = word("fail", 1);
    r.whole_word = false;
    let (mut m, _) = compile(&[&user_set("u", vec![r])], |_| false);
    assert_eq!(m.find("FAILING").len(), 1);

    // Whole word around non-word characters at the edges still works.
    let (mut m, _) = compile(&[&user_set("u", vec![word("[ OK ]", 2)])], |_| false);
    assert_eq!(m.find("x [ OK ] y").len(), 1);
}

#[test]
fn invalid_regexes_are_explained_in_plain_words() {
    let bad = [
        ("(abc", "bracket"),
        ("[abc", "[ is opened"),
        ("*abc", "nothing before it"),
        ("a{2,x}", ""),
        (r"\q", "no special meaning"),
        ("(?=x)", "Look-ahead"),
    ];
    for (pattern, words) in bad {
        let rule = HighlightRule {
            pattern: pattern.into(),
            regex: true,
            ..Default::default()
        };
        let err = rule_pattern(&rule, false).expect_err(pattern);
        assert!(err.contains(words), "{pattern}: {err}");
        assert!(!err.contains("regex parse error"), "{err}");
    }
    let (_, problems) = compile(
        &[&user_set(
            "u",
            vec![HighlightRule {
                pattern: "(".into(),
                regex: true,
                ..Default::default()
            }],
        )],
        |_| false,
    );
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].starts_with("Rule 1 in “Mine”"),
        "{}",
        problems[0]
    );
    let empty = HighlightRule::default();
    assert!(rule_pattern(&empty, false).is_err());
}

#[test]
fn painting_splits_runs_and_uses_theme_colours() {
    let (m, _) = compile(&[&user_set("u", vec![word("error", 1)])], |_| false);
    let mut h = Highlighter::new(m);
    let mut f = frame(&["an error here"]);
    h.apply(&mut f);
    let runs = &f.lines[0].runs;
    let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["an ", "error", " here"]);
    assert_eq!(runs[1].start_col, 3);
    assert_eq!(runs[1].width, 5);
    assert_eq!(runs[1].fg, ansi()[1]);
    assert_eq!(runs[2].start_col, 8);
    assert_eq!(runs[0].fg, FG);
}

#[test]
fn program_colours_stay_unless_the_rule_says_so() {
    let green = Rgb { r: 0, g: 255, b: 0 };
    let make = || {
        let mut f = frame(&[""]);
        let mut coloured = run(3, "error");
        coloured.fg = green;
        f.lines[0].runs = vec![run(0, "an "), coloured, run(8, " error")];
        f
    };
    let (m, _) = compile(&[&user_set("u", vec![word("error", 1)])], |_| false);
    let mut h = Highlighter::new(m);
    let mut f = make();
    h.apply(&mut f);
    let runs = &f.lines[0].runs;
    assert_eq!(runs[1].fg, green, "program colour kept");
    assert_eq!(runs.last().map(|r| r.fg), Some(ansi()[1]));

    let mut rule = word("error", 1);
    rule.style.over_program_colours = true;
    rule.style.bold = true;
    rule.style.underline = true;
    rule.style.bg = Some(HighlightColor::Rgb(shellf_core::RgbColor::new(9, 8, 7)));
    let (m, _) = compile(&[&user_set("u", vec![rule])], |_| false);
    let mut h = Highlighter::new(m);
    let mut f = make();
    h.apply(&mut f);
    let r = &f.lines[0].runs[1];
    assert_eq!(r.fg, ansi()[1]);
    assert_eq!(r.bg, Rgb { r: 9, g: 8, b: 7 });
    assert!(r.bold);
    assert_eq!(r.underline, Underline::Single);
}

#[test]
fn matches_across_runs_and_wide_characters() {
    let (m, _) = compile(&[&user_set("u", vec![word("error", 1)])], |_| false);
    let mut h = Highlighter::new(m);
    let mut f = frame(&[""]);
    let mut wide = run(0, "中");
    wide.width = 2;
    f.lines[0].runs = vec![wide, run(2, " err"), run(6, "or!")];
    h.apply(&mut f);
    let runs: Vec<(u16, u16, &str, bool)> = f.lines[0]
        .runs
        .iter()
        .map(|r| (r.start_col, r.width, r.text.as_str(), r.fg == ansi()[1]))
        .collect();
    assert_eq!(
        runs,
        [
            (0, 2, "中", false),
            (2, 1, " ", false),
            (3, 3, "err", true),
            (6, 2, "or", true),
            (8, 1, "!", false)
        ]
    );
}

#[test]
fn alternate_screen_is_left_alone_and_rows_are_cached() {
    let (m, _) = compile(&[&user_set("u", vec![word("error", 1)])], |_| false);
    let mut h = Highlighter::new(m);
    let mut f = frame(&["error", "fine"]);
    f.alt_screen = true;
    let before = f.clone();
    let stats = h.apply(&mut f);
    assert_eq!(f, before);
    assert_eq!(stats.rows, 0);

    let mut f = frame(&["error", "fine", "error"]);
    let stats = h.apply(&mut f);
    assert_eq!(
        stats,
        ApplyStats {
            rows: 3,
            matched: 2
        }
    );
    let mut again = frame(&["fine", "error", "error"]);
    let stats = h.apply(&mut again);
    assert_eq!(stats.matched, 0, "scrolled rows come from the cache");
    assert_eq!(again.lines[1].runs[0].fg, ansi()[1]);
}

#[test]
fn library_resolves_which_sets_are_on() {
    let mut lib = Library::new();
    lib.set_user_sets(vec![user_set("user-1", vec![word("boom", 1)])]);
    let none = HighlightChoice::default();
    let ids = lib.active_ids(&none, &none);
    assert_eq!(
        ids.first().map(String::as_str),
        Some("user-1"),
        "user sets first"
    );
    assert!(ids.iter().any(|i| i == "errors"));
    assert!(!ids.iter().any(|i| i == "numbers"));

    let mut settings = HighlightChoice::default();
    settings.set("numbers", Some(true));
    settings.set("errors", Some(false));
    let mut look = HighlightChoice::default();
    look.set("errors", Some(true));
    look.set("user-1", Some(false));
    let ids = lib.active_ids(&settings, &look);
    assert!(ids.iter().any(|i| i == "numbers"));
    assert!(ids.iter().any(|i| i == "errors"));
    assert!(!ids.iter().any(|i| i == "user-1"));

    let h = lib.highlighter(&ids);
    let mut f = frame(&["error 42"]);
    h.apply(&mut f);
    assert!(f.lines[0].runs.len() > 1);
    assert!(lib.take_notices().is_empty());

    lib.clear_user_sets();
    assert!(lib.user_sets().is_empty());
    assert!(lib.is_builtin("errors") && !lib.is_builtin("user-1"));
}

#[test]
fn prepared_highlighters_are_used_unless_the_sets_changed() {
    let mut lib = Library::new();
    let none = HighlightChoice::default();
    let ids = lib.active_ids(&none, &none);
    let work = lib.prepare(&ids);
    let generation = lib.generation();
    let prepared = std::thread::spawn(work).join().expect("compile");
    lib.insert(generation, ids.clone(), prepared);
    let mut f = frame(&["error"]);
    assert_eq!(lib.highlighter(&ids).apply(&mut f).matched, 1);

    let stale = lib.prepare(&ids);
    let generation = lib.generation();
    lib.set_user_sets(Vec::new());
    lib.insert(generation, ids.clone(), stale());
    // Dropped: the library starts over after the change and compiles on demand.
    let mut f = frame(&["error"]);
    assert_eq!(lib.highlighter(&ids).apply(&mut f).matched, 1);
}
