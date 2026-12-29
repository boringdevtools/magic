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

struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

fn post(host: &str, key: &str, path: &str, body: Json) -> (u16, Json) {
    let body = body.to_string();
    let mut s = TcpStream::connect(host).unwrap();
    write!(s, "POST {path} HTTP/1.1\r\nHost: {host}\r\nX-Magic-Key: {key}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut all = String::new();
    s.read_to_string(&mut all).unwrap();
    let (head, body) = all.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or_default())
}

#[test]
fn the_page_shows_a_search_and_goes_to_others() {
    let w = World::new();
    let home = w.tmp.path().join("home");
    let run = w.tmp.path().join("run");
    std::fs::create_dir(&run).unwrap();
    for (name, log) in [
        ("google-chrome", "chrome"),
        ("term", "terminals"),
        ("xdg-open", "opened"),
    ] {
        let p = w.tmp.path().join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho \"$*\" >> \"$HOME/{log}\"\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let read = |name: &str| std::fs::read_to_string(home.join(name)).unwrap_or_default();
    let until = |what: &str, done: &mut dyn FnMut() -> bool| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !done() {
            assert!(std::time::Instant::now() < end, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    };
    let desktop = |args: &[&str]| {
        let mut c = w.command("home");
        c.args(args)
            .env("XDG_RUNTIME_DIR", &run)
            .env("WAYLAND_DISPLAY", "none")
            .env("TERMINAL", "term")
            .env("NO_PROXY", "127.0.0.1");
        c
    };
    assert_eq!(code(&w.run(&["is it so?"])), 0);
    let _server = Server(desktop(&["serve"]).spawn().unwrap());
    until("the server", &mut || {
        run.join("magic/search/pages.lock").exists()
    });

    let mut open = Server(desktop(&["open", "so"]).spawn().unwrap());
    until("a window", &mut || read("chrome").contains("#c="));
    let window = read("chrome");
    let (host, secret) = window.trim().split_once("/#c=").unwrap();
    let host = host.rsplit("//").next().unwrap();
    // Nobody else gets in.
    assert_eq!(post(host, "x", "/api/list", json!({})).0, 403);
    let (status, start) = post(host, "", "/api/start", json!({ "code": secret }));
    assert_eq!(status, 200);
    assert_eq!(
        post(host, "", "/api/start", json!({ "code": secret })).0,
        403
    );
    let key = start["key"].as_str().unwrap();
    let ask = |path: &str, body: Json| post(host, key, path, body);
    let good = |path: &str, body: Json| {
        let (status, v) = ask(path, body);
        assert_eq!(status, 200, "{path}: {v}");
        v
    };

    let news = good("/api/news", json!({}));
    let s = &news["search"];
    assert_eq!(s["question"], "is it so?");
    assert_eq!(s["answer"], "It is so [1].");
    assert_eq!(s["stage"], "ready");
    assert_eq!(s["sources"][0]["proven"], true, "{s}");
    assert_eq!(s["found"].as_array().unwrap().len(), 1, "{s}");
    // A page that waits for news is a window; then Claude comes beside it.
    std::thread::scope(|t| {
        t.spawn(|| ask("/api/news", json!({ "seen": news["version"] })));
        until("Claude", &mut || {
            read("terminals").contains("search claude so")
        });
        assert_eq!(good("/api/list", json!({ "words": "SO" }))["count"], 1);
        // What waits hears of this.
        let url = format!("{}/page/b", w.url);
        good("/api/keep", json!({ "name": "so", "url": url }));
    });
    until("the end of open", &mut || {
        open.0.try_wait().unwrap().is_some()
    });
    let s = &good("/api/news", json!({ "seen": news["version"] }))["search"];
    assert_eq!(s["sources"][1]["kept"], true, "{s}");
    assert_eq!(s["found"], json!([]));

    let url = format!("{}/page/a", w.url);
    let page = good("/api/read", json!({ "name": "so", "url": url }));
    let marked: Vec<&Json> = page["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p[1] == true)
        .collect();
    assert_eq!(marked.len(), 1, "{page}");
    assert_eq!(marked[0][0], "Yes, it is “so”.");
    good("/api/open", json!({ "name": "so", "url": url }));
    until("the source", &mut || {
        read("opened").contains("/page/a#:~:text=")
    });
    // Only what the search has found, and only in the search that the page shows.
    assert_eq!(
        ask(
            "/api/open",
            json!({ "name": "so", "url": "https://evil.example/" })
        )
        .0,
        409
    );
    assert_eq!(
        ask(
            "/api/read",
            json!({ "name": "so", "url": "file:///etc/passwd" })
        )
        .0,
        409
    );
    assert_eq!(
        ask("/api/drop", json!({ "name": "other", "url": url })).0,
        409
    );
    assert_eq!(ask("/api/go", json!({ "name": "../../x" })).0, 400);

    good("/api/new", json!({ "words": "two things" }));
    let mut last = Json::Null;
    until("the engines", &mut || {
        last = good("/api/news", json!({}))["search"].take();
        let past = last["searches"][0].as_str().unwrap_or_default();
        last["stage"] == "ready" && past.contains("`two things`") && last["found"][0].is_object()
    });
    assert_eq!(last["question"], "two things");
    good("/api/remove", json!({ "name": "two-things" }));
    assert_eq!(good("/api/news", json!({}))["search"], Json::Null);
    assert_eq!(good("/api/list", json!({}))["count"], 1);
    good("/api/go", json!({ "name": "so" }));
    assert_eq!(good("/api/news", json!({}))["search"]["name"], "so");
    good("/api/close", json!({}));
    assert_eq!(good("/api/news", json!({}))["search"], Json::Null);
}
