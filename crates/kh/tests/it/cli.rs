//! T0: help, usage errors, stubs, exit codes.

use crate::harness::Kh;

const NOUNS: &[&str] = &[
    "status",
    "auth",
    "repo",
    "help",
    "file",
    "search",
    "note",
    "dash",
    "navbar",
    "todo",
    "log",
    "kb",
    "wiki",
    "idea",
    "dump",
    "prompt",
    "command",
    "skills",
    "bookmark",
    "settings",
    "later",
    "streams",
    "rss",
    "travel",
    "vacation",
    "tz",
    "habit",
    "event",
    "time",
    "stocks",
    "consumption",
    "csv",
    "sheet",
    "business",
    "client",
    "project",
    "btime",
    "payment",
    "offer",
    "draft",
    "invoice",
    "expense",
    "contract",
    "vat",
    "doc",
    "share",
];

#[test]
fn help_lists_every_noun() {
    let r = Kh::new().run(&["--help"]).ok();
    for n in NOUNS {
        assert!(
            r.stdout
                .lines()
                .any(|l| l.trim_start().starts_with(&format!("{n} "))),
            "{n} missing:\n{}",
            r.stdout
        );
    }
}

#[test]
fn help_agent_is_one_line_per_command() {
    let r = Kh::new().run(&["help", "--agent"]).ok();
    assert!(r.stdout.contains("kh repo use <repo>  # "), "{}", r.stdout);
    assert!(r.stdout.contains("kh auth login [--paste]  # "));
    assert!(r.stdout.lines().all(|l| l.starts_with("kh ")));
    let one = Kh::new().run(&["help", "--agent", "repo"]).ok();
    assert_eq!(one.stdout.lines().count(), 3, "{}", one.stdout);
}

#[test]
fn usage_errors_exit_2() {
    let kh = Kh::new();
    assert_eq!(kh.run(&["nope"]).code, 2);
    assert_eq!(kh.run(&["status", "--bogus"]).code, 2);
    let r = kh.run(&["help", "--agent", "nope"]);
    assert_eq!(
        (r.code, r.error()["error"]["code"].as_str()),
        (2, Some("usage"))
    );
}

#[test]
fn stubs_exit_1_with_a_json_error() {
    let r = Kh::new().run(&["todo", "list", "--view", "today"]);
    assert_eq!(r.code, 1);
    assert_eq!(r.error()["error"]["code"], "error");
    assert_eq!(
        r.error()["error"]["message"],
        "kh todo: not implemented yet"
    );
    assert!(r.stdout.is_empty());
}
