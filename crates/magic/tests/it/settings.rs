//! `magic settings` as a program: the address it prints, the key, a change in a file of cospace.

use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use tempfile::TempDir;

/// Takes any value but `bad`.
const COSPACE: &str = r##"#!/bin/sh
dir=$HOME/.config/cospace
case "$1" in
settings)
  echo '{"groups":[{"id":"look","section":"Appearance","title":"Windows","at":"look","fields":[]}],"actions":[],"keys":[],"suggest":{},
    "files":[{"path":"'$dir'/cospace.toml","kind":"main"},{"path":"'$dir'/desktop.toml","kind":"own"}]}' ;;
check)
  if [ "$3" = --instead ] && grep -q bad; then
    echo '{"ok":false,"problem":"look.gap: bad value","file":"x","line":1}'; exit 1
  fi
  echo '{"ok":true}' ;;
esac
"##;

struct Page {
    child: Child,
    host: String,
    key: String,
}

impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Page {
    fn open(home: &Path) -> Page {
        let bin = home.join("bin");
        let mut child = Command::new(env!("CARGO_BIN_EXE_magic"))
            .args(["settings", "--no-open", "two words"])
            .env_clear()
            .env("HOME", home)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut url = String::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdout.read_line(&mut url).unwrap();
        let (address, rest) = url.trim().split_once("/#c=").unwrap();
        let (code, search) = rest.split_once('&').unwrap();
        assert_eq!(search, "q=two%20words");
        let host = address.strip_prefix("http://").unwrap().to_owned();
        assert!(host.starts_with("127.0.0.1:"));
        let mut page = Page {
            child,
            host,
            key: String::new(),
        };
        let (status, answer) = page.post("/api/start", json!({ "code": code }));
        assert_eq!(status, 200);
        page.key = answer["key"].as_str().unwrap().to_owned();
        page
    }

    fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let body = body.to_string();
        let mut stream = TcpStream::connect(&self.host).unwrap();
        write!(
            stream,
            "POST {path} HTTP/1.1\r\nHost: {}\r\nX-Magic-Key: {}\r\nContent-Length: {}\r\n\r\n{body}",
            self.host,
            self.key,
            body.len()
        )
        .unwrap();
        let mut all = String::new();
        stream.read_to_string(&mut all).unwrap();
        let (head, body) = all.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap())
    }

    fn set(&self, value: Value, was: Value) -> (u16, Value) {
        let edit = json!({ "doc": "cospace", "path": ["look", "gap"], "op": "set", "value": value, "was": was });
        self.post("/api/edit", edit)
    }
}

fn home() -> TempDir {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/cospace");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("cospace.toml"),
        "include = [\"desktop.toml\"]\n[look]\ngap = 1 # shipped\n",
    )
    .unwrap();
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("cospace"), COSPACE).unwrap();
    fs::set_permissions(bin.join("cospace"), fs::Permissions::from_mode(0o755)).unwrap();
    home
}

#[test]
fn a_change_of_cospace_goes_to_the_own_file() {
    let home = home();
    let own = home.path().join(".config/cospace/desktop.toml");
    let page = Page::open(home.path());
    let (_, all) = page.post("/api/all", json!({}));
    assert_eq!(all["docs"]["cospace"]["value"]["look"]["gap"], 1);
    assert_eq!(all["groups"][0]["doc"], "cospace");

    let (status, answer) = page.set(json!("bad"), json!(1));
    assert_eq!(
        (status, answer["error"].as_str()),
        (400, Some("look.gap: bad value"))
    );
    assert!(!own.exists());

    let (status, answer) = page.set(json!(5), json!(1));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["file"], "~/.config/cospace/desktop.toml");
    assert_eq!(fs::read_to_string(&own).unwrap(), "[look]\ngap = 5\n");
    assert_eq!(
        answer["all"]["docs"]["cospace"]["under"][r#"["look","gap"]"#],
        1
    );
    assert_eq!(page.set(json!(6), json!(1)).0, 409);

    let (status, _) = page.post("/api/undo", json!({ "id": answer["undo"] }));
    assert_eq!(status, 200);
    assert!(!own.exists());
}

#[test]
fn without_a_cospace_that_knows_it_there_is_magic() {
    let home = home();
    fs::write(home.path().join("bin/cospace"), "#!/bin/sh\nexit 2\n").unwrap();
    let page = Page::open(home.path());
    let (_, all) = page.post("/api/all", json!({}));
    assert!(all["notice"].as_str().unwrap().contains("newer cospace"));
    assert!(all["docs"]["shot"].is_object() && all["docs"]["cospace"].is_null());
}
