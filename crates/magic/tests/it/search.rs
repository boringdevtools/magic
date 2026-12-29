//! `magic search` with a stand-in for all engines and pages, and a stand-in for Claude Code.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use serde_json::{Value as Json, json};

use crate::common::{code, err, out};

type Log = Arc<Mutex<Vec<(String, String)>>>;

struct World {
    tmp: tempfile::TempDir,
    url: String,
    log: Log,
}

const LONG: &str = "Some more words, so that this page is long enough to count as one with a text.";

fn answer(path: &str, head: &str, body: &str, url: &str) -> (u16, String) {
    let page = |t: &str| format!("<html><title>{t}</title><nav>Menu</nav><p>{LONG}</p>");
    let found = |n: &[&str]| -> Vec<Json> {
        n.iter()
            .map(|n| json!({"title": format!("Page {n}"), "url": format!("{url}/page/{n}"), "description": format!("about {n}")}))
            .collect()
    };
    match path {
        "/exa/mcp" => {
            let ask: Json = serde_json::from_str(body).unwrap_or_default();
            if ask["method"] != "tools/call" {
                return (200, json!({"id": 1, "result": {}}).to_string());
            }
            let text = format!(
                "Title: Page a\nURL: {url}/page/a\nHighlights:\nabout a\n\nTitle: Page b\nURL: {url}/page/b\n"
            );
            let v = json!({"id": 2, "result": {"content": [{"type": "text", "text": text}]}});
            (200, format!("event: message\ndata: {v}\n\n"))
        }
        "/exa/search" if head.contains("x-api-key: k-exa") => (
            200,
            json!({"results": [{"title": "Page a", "url": format!("{url}/page/a")}]}).to_string(),
        ),
        "/exa/search" => (401, "{}".into()),
        "/firecrawl/v2/search" if head.contains("authorization: bearer k-fire") => {
            let web = found(&["b", "gone"]);
            (
                200,
                json!({"success": true, "data": {"web": web}}).to_string(),
            )
        }
        "/firecrawl/mcp" => (429, "{}".into()),
        "/page/a" => (200, page("A") + "<p>Yes, it is &ldquo;so&rdquo;.</p>"),
        "/page/b" => (200, page("B") + "<p>No, it is not.</p>"),
        _ => (404, "nothing".into()),
    }
}

fn serve(mut s: TcpStream, url: &str, log: &Log) {
    let mut buf = Vec::new();
    let mut b = [0u8; 4096];
    let (mut end, mut len) = (None, 0);
    loop {
        if let Some(e) = end
            && buf.len() >= e + len
        {
            break;
        }
        let n = s.read(&mut b).unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&b[..n]);
        if end.is_none()
            && let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
            let said = head.lines().find_map(|l| l.strip_prefix("content-length:"));
            len = said.and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            end = Some(p + 4);
        }
    }
    let end = end.unwrap_or(0);
    let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
    let body = String::from_utf8_lossy(&buf[end..]).into_owned();
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
    log.lock().unwrap().push((path.clone(), body.clone()));
    let (status, text) = answer(&path, &head, &body, url);
    let _ = write!(
        s,
        "HTTP/1.1 {status} x\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
        text.len()
    );
}

/// Writes an answer with the sources `$QUOTE` and `$URL`, as Claude Code would.
const CLAUDE: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/claude.log"
case "$*" in *stream-json*)
  echo '{"type":"user","message":{"content":[{"type":"tool_result","content":"Links: [{\"title\":\"Page a\",\"url\":\"'"$MAGIC_SEARCH_API"'/page/a\"}]"}]}}'
  exit 0;;
esac
[ -n "$FAIL" ] && { echo '{"is_error":true,"result":"Not logged in"}'; exit 1; }
f=$(ls 20*/*.md | head -1)
sed -i "s|^## Answer|## Answer\n\nIt is so [1].|; s|^## Sources|## Sources\n\n1. [Page a]($MAGIC_SEARCH_API/page/a) · exa\n   > $QUOTE|" "$f"
echo '{"is_error":false,"result":"It is so."}'
"#;

impl World {
    fn new() -> World {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let log = Log::default();
        let (u, g) = (url.clone(), log.clone());
        std::thread::spawn(move || {
            for s in l.incoming().map_while(Result::ok) {
                let (u, g) = (u.clone(), g.clone());
                std::thread::spawn(move || serve(s, &u, &g));
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("claude"), CLAUDE).unwrap();
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        World { tmp, url, log }
    }

    fn command(&self, home: &str) -> Command {
        let home = self.tmp.path().join(home);
        std::fs::create_dir_all(&home).unwrap();
        let path = std::env::var("PATH").unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("search")
            .env_clear()
            .env("HOME", &home)
            .env(
                "PATH",
                format!("{}:{path}", self.tmp.path().join("bin").display()),
            )
            .env("MAGIC_SEARCH_API", &self.url)
            .env("MAGIC_SEARCH_ALLOW_LOCAL", "1")
            .env("QUOTE", "Yes, it is \"so\".")
            .env("MAGIC_EE_NO_TTY", "1");
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command("home").args(args).output().unwrap()
    }

    fn file(&self, home: &str, name: &str) -> PathBuf {
        let dir = self.tmp.path().join(home).join(".local/share/magic/search");
        let year = std::fs::read_dir(dir).unwrap().flatten();
        let mut all = year.map(|y| y.path().join(format!("{name}.md")));
        all.find(|p| p.exists()).expect(name)
    }
}

#[test]
fn a_question_gets_a_checked_answer() {
    let w = World::new();
    let o = w.run(&["--tag", "test", "Is", "it so?"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).starts_with("It is so [1]."), "{}", out(&o));
    assert!(out(&o).contains("[1] Page a ✓"), "{}", out(&o));
    assert!(
        err(&o).contains("firecrawl: its limit is reached"),
        "{}",
        err(&o)
    );
    let text = std::fs::read_to_string(w.file("home", "so")).unwrap();
    assert!(text.contains("tags: [test]"), "{text}");
    assert!(text.contains("`Is it so?` · claude 1, exa 2"), "{text}");
    let list = w.tmp.path().join("home/.cache/magic/search/so/list.md");
    let list = std::fs::read_to_string(list).unwrap();
    // Two engines have it, so it is first; Claude's web search counts as one.
    assert!(list.lines().nth(2).unwrap().contains("Page a"), "{list}");
    assert!(list.contains("claude"), "{list}");

    // Asked again: no engine hears of it.
    let before = w.log.lock().unwrap().len();
    let o = w.run(&["is it so?"]);
    assert!(err(&o).contains("--again") && out(&o).contains("It is so"));
    assert_eq!(w.log.lock().unwrap().len(), before);

    // The right quote passes, also when the cache is gone; a wrong one does not.
    assert_eq!(code(&w.run(&["check", "so"])), 0);
    std::fs::remove_dir_all(w.tmp.path().join("home/.cache/magic/search/so")).unwrap();
    let o = w.run(&["check", "so"]);
    assert_eq!(code(&o), 0, "{}", out(&o));
    let list: Json = serde_json::from_str(&out(&w.run(&["list", "--json", "IS", "so"]))).unwrap();
    assert_eq!(list[0]["status"], "done");
    assert_eq!(list[0]["sources"], 1);
    std::fs::write(
        w.file("home", "so"),
        text.replace("Yes, it is", "Yes, it was"),
    )
    .unwrap();
    let o = w.run(&["check", "so"]);
    assert_eq!(code(&o), 4);
    assert!(out(&o).contains("source 1: the quote is not on the page"));
    assert_eq!(out(&w.run(&["list", "nothing-like-it"])), "nothing found\n");
    assert!(out(&w.run(&["show", "--text"])).contains("status: open"));
}

#[test]
fn keys_more_pages_and_failures() {
    let w = World::new();
    let ask = |keys: &str| {
        w.command("home")
            .env("EXA_API_KEY", "k-exa")
            .env("FIRECRAWL_API_KEY", keys)
            .args([
                "ask",
                "--no-answer",
                "--engines",
                "exa,firecrawl",
                "two things",
            ])
            .output()
            .unwrap()
    };
    let o = ask("k-fire");
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        out(&o).contains("Page a") && out(&o).contains("Page b"),
        "{}",
        out(&o)
    );
    assert!(
        out(&o).contains("not read: there is no such page"),
        "{}",
        out(&o)
    );
    let o = ask("wrong-key");
    assert!(!err(&o).contains("wrong-key") && !out(&o).contains("wrong-key"));
    // No key in a file.
    let all = Command::new("grep")
        .args(["-rl", "k-exa"])
        .arg(w.tmp.path().join("home"))
        .output()
        .unwrap();
    assert_eq!(out(&all), "");

    let o = w.run(&["more", "two-things", &format!("{}/page/b?x=1", w.url)]);
    assert_eq!(code(&o), 1, "that page does not exist: {}", out(&o));
    let o = w.run(&["more", "two-things", "other", "words"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("no new page"), "{}", out(&o));
    let text = std::fs::read_to_string(w.file("home", "two-things")).unwrap();
    assert!(text.contains("`other words`"), "{text}");

    let o = w
        .command("home")
        .env("FAIL", "1")
        .args(["--engines", "exa", "a failure"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("Claude: Not logged in"), "{}", err(&o));
    // Nothing found leaves nothing behind.
    let o = w.run(&["--engines", "firecrawl", "nobody knows"]);
    assert_eq!(code(&o), 1);
    assert!(!out(&w.run(&["list"])).contains("nobody"));
    assert_eq!(code(&w.run(&["--engines", "google", "x"])), 2);
    assert_eq!(code(&w.run(&["open", "no-such"])), 1);
    assert_eq!(code(&w.run(&["rm", "failure"])), 2, "asks first");
    assert_eq!(code(&w.run(&["rm", "failure", "--yes"])), 0);
}

#[test]
fn two_computers_share_the_searches() {
    let w = World::new();
    let server = w.tmp.path().join("server.git");
    let git = Command::new("git")
        .args(["init", "-q", "--bare", "-b", "main"])
        .arg(&server)
        .status();
    assert!(git.unwrap().success());
    let server = server.display().to_string();
    for (home, q) in [("one", "first question"), ("two", "second question")] {
        let run = |args: &[&str]| {
            let o = w.command(home).args(args).output().unwrap();
            assert_eq!(code(&o), 0, "{home} {args:?}: {}", err(&o));
        };
        run(&["ask", "--no-answer", "--engines", "exa", q]);
        run(&["init", &server]);
    }
    let o = w.command("one").arg("sync").output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let list = out(&w.command("one").arg("list").output().unwrap());
    assert!(list.contains("first question") && list.contains("second question"));
}

#[test]
fn a_search_keeps_the_account_of_its_profile() {
    let w = World::new();
    let put = |name: &str, text: &str| {
        let p = w.tmp.path().join("bin").join(name);
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    put(
        "claude",
        &CLAUDE.replacen(
            "printf",
            "echo \"account=${CLAUDE_CONFIG_DIR-usual}\" >> \"$HOME/accounts\"\n[ \"$1\" = auth ] && { echo '{\"loggedIn\":true,\"email\":\"me@example.com\"}'; exit; }\nprintf",
            1,
        ),
    );
    put(
        "cospace",
        "#!/bin/sh\n[ -e \"$HOME/profile\" ] || exit 1\nsed \"s/@/$(cat \"$HOME/profile\")/\" <<'E'\n{\"state\":{\"windows\":[],\"profiles\":[{\"name\":\"@\",\"active\":true}]}}\nE\n",
    );
    let home = w.tmp.path().join("home");
    std::fs::create_dir_all(home.join(".config/magic")).unwrap();
    let toml = home.join(".config/magic/claude.toml");
    let two = "[[profile]]\nname = \"work\"\nconfig_dir = \"~/.claude\"\n[[profile]]\nname = \"personal\"\nconfig_dir = \"~/.claude-personal\"\n";
    std::fs::write(&toml, two).unwrap();
    let on = |profile: &str, args: &[&str]| {
        std::fs::write(home.join("profile"), profile).unwrap();
        _ = std::fs::remove_file(home.join("accounts"));
        let mut c = w.command("home");
        let o = c.env("XDG_CURRENT_DESKTOP", "cospace").args(args).output();
        let used = std::fs::read_to_string(home.join("accounts")).unwrap_or_default();
        (o.unwrap(), used)
    };
    let personal = format!("account={}\n", home.join(".claude-personal").display());

    // The web search and the answer.
    let (o, used) = on("personal", &["Is it so?"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(used, personal.repeat(2));
    let text = std::fs::read_to_string(w.file("home", "so")).unwrap();
    assert!(text.contains("\naccount: personal\n---\n"), "{text}");
    // It stays with it in another profile, and a new one does not take it.
    let (o, used) = on("work", &["more", "so", "other words"]);
    assert_eq!((code(&o), used.as_str()), (0, personal.as_str()));
    let (_, used) = on("work", &["Another one?"]);
    assert_eq!(used, "account=usual\n".repeat(2));
    let (o, _) = on("personal", &["config"]);
    assert!(out(&o).contains("personal (") && out(&o).contains("me@example.com"));

    // The account is gone: no other one instead.
    std::fs::write(
        &toml,
        two.split("[[profile]]\nname = \"personal").next().unwrap(),
    )
    .unwrap();
    let (o, used) = on("work", &["more", "so", "third words"]);
    assert_eq!((code(&o), used.as_str()), (0, ""));
    assert!(out(&o).contains("no such [[profile]]"), "{}", out(&o));
}
