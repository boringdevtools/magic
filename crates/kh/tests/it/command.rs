//! `kh command` tests. Owner: C2.

use crate::harness::Kh;

const FILE: &str = "# Commands\n\n## Deploy #ops\n\nShip it.\n\n```sh\nkubectl apply -f {{file}} -n {{ns}}\n```\n\n## Uptime\n\n```sh\nuptime\n```\n";

fn kh() -> Kh {
    let kh = Kh::new();
    kh.gh.put_file("ops.commands.md", FILE);
    kh
}

#[test]
fn list_show_and_params() {
    let kh = kh();
    let l = kh.run(&["command", "list"]).ok().lines();
    assert_eq!(l.len(), 2);
    assert_eq!(l[0]["params"], serde_json::json!(["file", "ns"]));
    assert_eq!(
        (l[0]["note"].as_str(), l[0]["command"].as_str()),
        (
            Some("Ship it."),
            Some("kubectl apply -f {{file}} -n {{ns}}")
        )
    );
    assert_eq!(
        kh.run(&["command", "list", "--tag", "ops"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(
        kh.run(&["command", "show", "uptime"]).ok().json()["command"],
        "uptime"
    );
    assert_eq!(kh.run(&["command", "show", "nope"]).code, 5);
}

#[test]
fn fill_prints_the_command_and_never_runs_it() {
    let kh = kh();
    let o = kh
        .run(&["command", "fill", "Deploy", "file=a.yaml", "ns=prod"])
        .ok()
        .json();
    assert_eq!(o["filled"], "kubectl apply -f a.yaml -n prod");
    let missing = kh.run(&["command", "fill", "Deploy", "file=a.yaml"]);
    assert_eq!(missing.code, 2);
    assert!(missing.stderr.contains("ns"));
    assert_eq!(kh.run(&["command", "fill", "Deploy", "oops"]).code, 2);
}

#[test]
fn add_and_rm() {
    let kh = kh();
    let o = kh
        .run(&[
            "command",
            "add",
            "Disk",
            "df -h",
            "--tag",
            "ops",
            "--note",
            "Free space",
        ])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["path"].as_str()),
        (Some("command.add"), Some("ops.commands.md"))
    );
    let f = kh.gh.file("ops.commands.md").unwrap();
    assert!(f.contains("## Disk #ops\n\nFree space\n\n```sh\ndf -h\n```"));
    assert_eq!(kh.run(&["command", "add", "disk", "df"]).code, 4);
    assert_eq!(kh.run(&["command", "rm", "Uptime"]).code, 2);
    kh.run(&["command", "rm", "uptime", "--yes"]).ok();
    let f = kh.gh.file("ops.commands.md").unwrap();
    assert!(f.starts_with("# Commands\n") && !f.contains("Uptime") && f.contains("Deploy"));
    assert_eq!(kh.run(&["command", "rm", "Uptime", "--yes"]).code, 5);
}
