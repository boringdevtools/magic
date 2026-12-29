//! `magic mcp` as a client sees it, with a cospace that only notes what it is told.

use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

const COSPACE: &str = r##"#!/bin/sh
dir=$HOME/.config/cospace
echo "$*" >>"$HOME/calls"
case "$*" in
"settings --json")
  echo '{"groups":[{"title":"Windows","at":"look","fields":[{"key":"gap","title":"Gap","type":"int","default":1}]},
    {"title":"Agents","at":"agent","type":"tables","fields":[]}],"actions":[],"keys":[],"suggest":{},
    "files":[{"path":"'$dir'/cospace.toml","kind":"main"},{"path":"'$dir'/desktop.toml","kind":"own"}]}' ;;
check*)
  if grep -q bad; then echo '{"ok":false,"problem":"look.gap: bad value"}'; exit 1; fi
  echo '{"ok":true}' ;;
"--json ctl -- state") echo '{"ok":true,"state":{"windows":[{"id":7,"title":"Notes","pid":1}]}}' ;;
"--json ctl -- fail") echo '{"ok":false,"error":{"message":"no such thing"}}'; exit 1 ;;
"theme set nord") echo "nord it is" ;;
esac
"##;

fn home() -> TempDir {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/cospace");
    fs::create_dir_all(&config).unwrap();
    let text = "include = [\"desktop.toml\"]\n[look]\ngap = 1 # shipped\n";
    fs::write(config.join("cospace.toml"), text).unwrap();
    script(home.path(), "cospace", COSPACE);
    home
}

fn script(home: &Path, name: &str, text: &str) {
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join(name), text).unwrap();
    fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
}

fn magic(home: &Path) -> Command {
    let mut magic = Command::new(env!("CARGO_BIN_EXE_magic"));
    let path = format!("{}:/usr/bin:/bin", home.join("bin").display());
    magic
        .arg("mcp")
        .env_clear()
        .env("HOME", home)
        .env("PATH", path);
    magic
}

/// One session: all the answers, in their order.
fn session(home: &Path, requests: &[Value]) -> Vec<Value> {
    let mut child = magic(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for (i, request) in requests.iter().enumerate() {
        let mut request = request.clone();
        request["jsonrpc"] = "2.0".into();
        if request["method"] != "notifications/initialized" {
            request["id"] = i.into();
        }
        writeln!(stdin, "{request}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn call(name: &str, arguments: Value) -> Value {
    json!({ "method": "tools/call", "params": { "name": name, "arguments": arguments } })
}

/// The text of an answer, and whether it is an error.
fn said(answer: &Value) -> (Value, bool) {
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    let text = serde_json::from_str(text).unwrap_or_else(|_| text.into());
    (text, answer["result"]["isError"] == true)
}

#[test]
fn a_client_changes_a_setting_and_takes_it_back() {
    let home = home();
    let gap = |value: Value| json!({ "doc": "cospace", "path": ["look", "gap"], "value": value });
    let all = session(
        home.path(),
        &[
            json!({ "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
            json!({ "method": "notifications/initialized" }),
            json!({ "method": "tools/list" }),
            call("settings", json!({ "find": "gap" })),
            call("change", gap(json!("bad"))),
            call("change", gap(json!(5))),
            call(
                "settings",
                json!({ "doc": "cospace", "path": ["look", "gap"] }),
            ),
            call("undo", json!({ "id": 1 })),
            call(
                "change",
                json!({ "doc": "cospace", "path": ["agent"], "op": "add", "value": { "name": "x" } }),
            ),
            json!({ "method": "tools/call", "params": { "name": "nope" } }),
            json!({ "method": "nope" }),
        ],
    );
    assert_eq!(all.len(), 10);
    assert_eq!(all[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(all[1]["result"]["tools"].as_array().unwrap().len(), 6);
    assert_eq!(said(&all[2]).0["found"][0]["now"], 1);
    let (why, wrong) = said(&all[3]);
    assert!(wrong && why.as_str().unwrap().contains("look.gap: bad value"));
    let done =
        json!({ "undo": 1, "file": "~/.config/cospace/desktop.toml", "before": 1, "now": 5 });
    assert_eq!(said(&all[4]), (done, false));
    let (now, _) = said(&all[5]);
    assert_eq!(
        (&now["now"], &now["file"]),
        (&json!(5), &json!("~/.config/cospace/desktop.toml"))
    );
    assert_eq!(said(&all[6]), (json!({ "undone": 1 }), false));
    assert!(!home.path().join(".config/cospace/desktop.toml").exists());
    let (why, wrong) = said(&all[7]);
    assert!(wrong && why.as_str().unwrap().contains("for the user"));
    assert_eq!(all[8]["error"]["code"], -32602);
    assert_eq!(all[9]["error"]["code"], -32601);
}

#[test]
fn a_client_works_the_desktop() {
    let home = home();
    let all = session(
        home.path(),
        &[
            call("desktop", json!({})),
            call(
                "act",
                json!({ "actions": ["focus-window 7", "arrange columns"] }),
            ),
            call("act", json!({ "actions": ["balance", "fail", "maximize"] })),
            call("act", json!({ "actions": ["maximize", "spawn x"] })),
            call(
                "run",
                json!({ "command": ["cospace", "theme", "set", "nord"] }),
            ),
            call("run", json!({ "command": ["magic", "env", "ls"] })),
            call("run", json!({})),
        ],
    );
    let windows = json!([{ "id": 7, "title": "Notes" }]);
    assert_eq!(said(&all[0]), (json!({ "windows": windows }), false));
    assert_eq!(said(&all[1]).0["done"], 2);
    let (why, wrong) = said(&all[2]);
    assert!(wrong);
    assert_eq!(why, "`fail`: no such thing; done before it: balance");
    assert!(said(&all[3]).1);
    assert_eq!(
        said(&all[4]).0,
        json!({ "exit": 0, "output": "nord it is" })
    );
    assert!(said(&all[5]).1);
    assert!(said(&all[6]).0["commands"].as_array().unwrap().len() > 40);
    let calls = fs::read_to_string(home.path().join("calls")).unwrap();
    assert!(
        calls.contains("ctl -- focus-window 7\n") && calls.contains("ctl -- arrange columns\n")
    );
    assert!(
        !calls.contains("maximize") && !calls.contains("spawn"),
        "{calls}"
    );
}

fn text(out: &Output) -> (String, String) {
    let text = |b: &[u8]| String::from_utf8(b.to_vec()).unwrap();
    (text(&out.stdout), text(&out.stderr))
}

#[test]
fn without_mcp_and_in_a_sandbox() {
    let home = home();
    let ask = ["call", "settings", r#"{"find":"gap"}"#];
    let out = magic(home.path()).args(ask).output().unwrap();
    assert!(out.status.success() && text(&out).0.contains("\"look\""));
    let out = magic(home.path()).args(["call", "nope"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let out = magic(home.path())
        .args(ask)
        .env("COSPACE_SOCKET", "/x")
        .output()
        .unwrap();
    assert!(!out.status.success() && text(&out).1.contains("cospace mcp"));
}

#[test]
fn setup_tells_every_claude_profile() {
    let home = home();
    let out = magic(home.path()).arg("setup").output().unwrap();
    assert!(
        text(&out).0.contains("\"mcpServers\""),
        "without Claude Code"
    );
    script(
        home.path(),
        "claude",
        "#!/bin/sh\necho \"${CLAUDE_CONFIG_DIR:-own} $*\" >>\"$HOME/claude\"\n",
    );
    fs::create_dir_all(home.path().join(".config/magic")).unwrap();
    let profiles = "[[profile]]\nname = \"me\"\nconfig_dir = \"~/.claude\"\n[[profile]]\nname = \"work\"\nconfig_dir = \"~/.claude-work\"\n";
    fs::write(home.path().join(".config/magic/claude.toml"), profiles).unwrap();
    let out = magic(home.path()).arg("setup").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let told = fs::read_to_string(home.path().join("claude")).unwrap();
    let adds: Vec<&str> = told.lines().filter(|l| l.contains("mcp add")).collect();
    assert_eq!(adds.len(), 2);
    assert!(
        adds[0].starts_with("own mcp add --scope user magic -- /")
            && adds[0].ends_with("/magic mcp")
    );
    assert!(adds[1].contains("/.claude-work mcp add"));
}
