//! Built-in mode: local files (`o`, submit). Port of kaihuman `files.rs` + `local-files.ts`.
//!
//! The home directory is searched, or with `a:` the whole file system but its virtual parts
//! (`/proc`, `/sys`, `/dev`, `/run`): names with `fd` (else `find`), `c:` contents with `rg` (else
//! `grep -r`). Hidden entries and `node_modules` are left out. The tools' output is read as it
//! comes and the tool is stopped after 25 hits per kind or the time limit (10 s, `a:` 30 s).
//! Searching runs on a thread: names arrive as `more`, the final list as `items`.
//! Enter opens (`xdg-open` / `open`, as a background effect); children: folder, terminal.

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction, MAX_PREVIEW, PreviewFormat};

/// Hits listed per kind of search; names and contents each get this many.
const LIMIT: usize = 25;
/// A search of the home directory stops here and answers with what it has.
const TIME_LIMIT: Duration = Duration::from_secs(10);
/// The whole file system takes longer to walk.
const EVERYWHERE_TIME_LIMIT: Duration = Duration::from_secs(30);
/// Top-level folders that hold no files of anyone's.
const VIRTUAL: [&str; 4] = ["proc", "sys", "dev", "run"];
/// A matched line is shown after the file's folder, so only its start.
const LINE_LENGTH: usize = 120;

#[derive(Debug, Clone, PartialEq)]
struct Hit {
    path: String,
    folder: bool,
    /// For a match in the contents: the first matching line, `12:text`.
    line: Option<String>,
}

/// Leading `c:` searches the contents too and `a:` the whole file system, in either order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Parsed {
    text: String,
    contents: bool,
    everywhere: bool,
}

fn parse_query(query: &str) -> Parsed {
    let mut text = query.trim();
    let (mut contents, mut everywhere) = (false, false);
    loop {
        let b = text.as_bytes();
        if b.len() >= 2 && b[1] == b':' && matches!(b[0].to_ascii_lowercase(), b'a' | b'c') {
            if b[0].eq_ignore_ascii_case(&b'c') {
                contents = true;
            } else {
                everywhere = true;
            }
            text = text[2..].trim_start();
        } else {
            break;
        }
    }
    Parsed {
        text: text.trim().to_string(),
        contents,
        everywhere,
    }
}

/// `/home/me/Documents` -> `~/Documents`.
fn tidy(path: &str, home: &str) -> String {
    if !home.is_empty() && (path == home || path.starts_with(&format!("{home}/"))) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

fn split(path: &str) -> (String, String) {
    match path.rfind('/') {
        Some(cut) => {
            let folder = &path[..cut];
            (
                if folder.is_empty() { "/" } else { folder }.to_string(),
                path[cut + 1..].to_string(),
            )
        }
        None => ("/".to_string(), path.to_string()),
    }
}

/// `find -iname` reads `*`, `?`, `[` and `\` as a pattern; escaped, the query is matched as typed.
fn glob_escape(text: &str) -> String {
    text.chars()
        .flat_map(|c| match c {
            '*' | '?' | '[' | ']' | '\\' => vec!['\\', c],
            _ => vec![c],
        })
        .collect()
}

/// Where programs are looked up (injectable, so tests can hide `fd` / `rg`).
#[derive(Debug, Clone)]
struct Tools {
    path: OsString,
}

impl Tools {
    fn has(&self, program: &str) -> bool {
        std::env::split_paths(&self.path).any(|dir| dir.join(program).is_file())
    }

    fn command(&self, program: &str) -> Command {
        // Resolved through the injected PATH, not the process one.
        match std::env::split_paths(&self.path)
            .map(|d| d.join(program))
            .find(|p| p.is_file())
        {
            Some(found) => Command::new(found),
            None => Command::new(program),
        }
    }

    fn names(&self, query: &str, roots: &[PathBuf]) -> Command {
        if self.has("fd") {
            let mut c = self.command("fd");
            c.args(["--ignore-case", "--fixed-strings", "--absolute-path"])
                .args(["--color", "never", "--exclude", "node_modules", "--"])
                .arg(query)
                .args(roots);
            c
        } else {
            let mut c = Command::new("find");
            c.args(roots)
                .args(["-mindepth", "1", "(", "-name", ".*", "-o", "-name"])
                .args(["node_modules", ")", "-prune", "-o", "-iname"])
                .arg(format!("*{}*", glob_escape(query)))
                .arg("-print");
            c
        }
    }

    /// Both tools print `path`, a NUL, then `line:text`: one line per file.
    fn contents(&self, query: &str, roots: &[PathBuf]) -> Command {
        if self.has("rg") {
            let mut c = self.command("rg");
            c.args(["--ignore-case", "--fixed-strings", "--max-count", "1"])
                .args([
                    "--line-number",
                    "--null",
                    "--no-heading",
                    "--color",
                    "never",
                ])
                .args(["--no-messages", "--max-filesize", "10M"])
                .args(["--glob", "!node_modules", "--"])
                .arg(query)
                .args(roots);
            c
        } else {
            let mut c = Command::new("grep");
            c.args(["-r", "-I", "-i", "-F", "-m", "1", "-n", "-Z", "-s"])
                .args(["--exclude-dir=.*", "--exclude-dir=node_modules", "--"])
                .arg(query)
                .args(roots);
            c
        }
    }
}

fn name_hit(line: &str) -> Option<Hit> {
    let path = line.trim_end_matches('/');
    (!path.is_empty()).then(|| Hit {
        path: path.to_string(),
        folder: Path::new(path).is_dir(),
        line: None,
    })
}

fn contents_hit(line: &str) -> Option<Hit> {
    let (path, matched) = line.split_once('\0')?;
    let matched = matched.trim();
    let shown: String = matched.chars().take(LINE_LENGTH).collect();
    Some(Hit {
        path: path.to_string(),
        folder: false,
        line: Some(if shown.len() < matched.len() {
            format!("{shown}…")
        } else {
            shown
        }),
    })
}

/// Hits from the tool's output until `LIMIT`, its end, or `deadline`; the tool is stopped then.
/// Non-UTF-8 paths are skipped.
fn collect(
    mut command: Command,
    parse: fn(&str) -> Option<Hit>,
    deadline: Instant,
) -> Result<(Vec<Hit>, bool), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run {program}: {e}"))?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return Err(format!("Could not read {program}"));
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).unwrap_or(0) > 0 {
            if let Ok(text) = std::str::from_utf8(&line)
                && tx.send(text.trim_end_matches('\n').to_string()).is_err()
            {
                break;
            }
            line.clear();
        }
    });
    let mut hits = Vec::new();
    let mut timed_out = false;
    while hits.len() < LIMIT {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => hits.extend(parse(&line)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    hits.truncate(LIMIT);
    let _ = child.kill();
    let _ = child.wait();
    Ok((hits, timed_out))
}

/// Names under `roots` holding `query` (ignoring case); with `contents` also files whose text does,
/// after the names, each file once. `on_names` sees the names as soon as they are in.
fn search_in(
    tools: &Tools,
    roots: &[PathBuf],
    query: &str,
    contents: bool,
    time_limit: Duration,
    on_names: &mut dyn FnMut(&[Hit]),
) -> Result<Vec<Hit>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Type part of a file name to search for".into());
    }
    let deadline = Instant::now() + time_limit;
    let mut names_out: Result<(Vec<Hit>, bool), String> = Ok((Vec::new(), false));
    let by_contents = std::thread::scope(|scope| {
        let by_contents = contents
            .then(|| scope.spawn(|| collect(tools.contents(query, roots), contents_hit, deadline)));
        names_out = collect(tools.names(query, roots), name_hit, deadline);
        if contents && let Ok((names, _)) = &names_out {
            on_names(names);
        }
        by_contents.map(|h| {
            h.join()
                .unwrap_or_else(|_| Err("the contents search failed".into()))
        })
    });
    let (mut hits, mut timed_out) = names_out?;
    if let Some(found) = by_contents {
        let (found, stopped) = found?;
        timed_out |= stopped;
        let named: Vec<String> = hits.iter().map(|h| h.path.clone()).collect();
        hits.extend(found.into_iter().filter(|h| !named.contains(&h.path)));
    }
    if hits.is_empty() && timed_out {
        return Err(format!(
            "Nothing found in {} s, when the search stops: try a longer part of the name",
            time_limit.as_secs()
        ));
    }
    Ok(hits)
}

/// Every top-level folder of `top` but the virtual ones, so a search never walks `/proc`.
fn file_system_roots(top: &Path) -> Result<Vec<PathBuf>, String> {
    let entries =
        std::fs::read_dir(top).map_err(|e| format!("Could not list {}: {e}", top.display()))?;
    let mut roots: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|k| k.is_dir()))
        .filter(|e| !VIRTUAL.iter().any(|n| e.file_name() == *n))
        .map(|e| e.path())
        .collect();
    roots.sort();
    Ok(roots)
}

/// The folder `path` names, or the one its file is in.
fn folder_of(path: &Path) -> &Path {
    if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    }
}

pub(crate) fn opener() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    App,
    FileManager,
    Terminal,
}

impl How {
    fn tag(self) -> &'static str {
        match self {
            How::App => "app",
            How::FileManager => "fm",
            How::Terminal => "term",
        }
    }
}

fn child_item(how: How, path: &str, title: String) -> Item {
    Item::new(format!("{}:{path}", how.tag()), title)
}

fn hit_item(hit: &Hit, home: &str, contents: bool) -> Item {
    let (folder, name) = split(&hit.path);
    let mut item = Item::new(
        format!("file:{}", hit.path),
        if hit.folder { format!("{name}/") } else { name },
    );
    let sub = [tidy(&folder, home), hit.line.clone().unwrap_or_default()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    item.subtitle = (!sub.is_empty()).then_some(sub);
    item.score = Some(0.0);
    if contents {
        // Headings only tell the two searches apart.
        item.section = Some(
            if hit.line.is_none() {
                "Names"
            } else {
                "Contents"
            }
            .into(),
        );
    }
    item.children = true;
    item.preview = !hit.folder;
    item.actions = vec![
        ItemAction {
            id: "copy_path".into(),
            title: "Copy path".into(),
            ..Default::default()
        },
        ItemAction {
            id: "reveal".into(),
            title: "Reveal in the file manager".into(),
            ..Default::default()
        },
    ];
    item
}

/// Text preview of a file: markdown for `.md`, else plain; at most [`MAX_PREVIEW`] bytes, cut
/// at a character boundary with `…` after the cut. `None` for folders, unreadable or binary files.
pub(crate) fn preview_of(path: &Path) -> Option<(PreviewFormat, String)> {
    use std::io::Read;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None; // a FIFO or device would block the open or the read
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_PREVIEW as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let cut = bytes.len() > MAX_PREVIEW;
    bytes.truncate(MAX_PREVIEW);
    if bytes.contains(&0) {
        return None;
    }
    let text = match std::str::from_utf8(&bytes) {
        Ok(t) => t,
        Err(e) if cut && e.error_len().is_none() => {
            std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    let md = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
    let mut text = text.to_string();
    if cut {
        text.push('…');
    }
    Some((
        if md {
            PreviewFormat::Md
        } else {
            PreviewFormat::Plain
        },
        text,
    ))
}

fn children_of(path: &str, home: &str) -> Vec<Item> {
    let p = Path::new(path);
    let is_dir = p.is_dir();
    let (folder, _) = split(path);
    let where_ = tidy(if is_dir { path } else { &folder }, home);
    let mut v = Vec::new();
    if !is_dir {
        v.push(child_item(
            How::App,
            path,
            "Open with the default app".into(),
        ));
    }
    v.push(child_item(
        How::FileManager,
        path,
        format!("Open {where_} in the file manager"),
    ));
    v.push(child_item(
        How::Terminal,
        path,
        format!("Open {where_} in a terminal"),
    ));
    v
}

struct Files {
    meta: ModeMeta,
    home: PathBuf,
    fs_top: PathBuf,
    tools: Tools,
    time: Duration,
    time_all: Duration,
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Files {
        meta: ctx.meta,
        home: PathBuf::from(std::env::var_os("HOME").unwrap_or_default()),
        fs_top: PathBuf::from("/"),
        tools: Tools {
            path: std::env::var_os("PATH").unwrap_or_default(),
        },
        time: TIME_LIMIT,
        time_all: EVERYWHERE_TIME_LIMIT,
    })
}

impl Mode for Files {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let p = parse_query(&q.text);
        if p.text.is_empty() {
            sink.empty("Type part of a file name, c: for contents too, a: for the whole disk");
            return;
        }
        let tools = self.tools.clone();
        let home = self.home.clone();
        let top = self.fs_top.clone();
        let limit = if p.everywhere {
            self.time_all
        } else {
            self.time
        };
        std::thread::spawn(move || {
            let roots = if p.everywhere {
                match file_system_roots(&top) {
                    Ok(r) => r,
                    Err(e) => return sink.error(e),
                }
            } else {
                vec![home.clone()]
            };
            let home_s = home.to_string_lossy().into_owned();
            let result = search_in(&tools, &roots, &p.text, p.contents, limit, &mut |names| {
                if !names.is_empty() {
                    let items = names.iter().map(|h| hit_item(h, &home_s, true)).collect();
                    sink.more(items, true);
                }
            });
            match result {
                Ok(hits) if hits.is_empty() => sink.empty("No files found"),
                Ok(hits) => sink.items(
                    hits.iter()
                        .map(|h| hit_item(h, &home_s, p.contents))
                        .collect(),
                ),
                Err(e) => sink.error(e),
            }
        });
    }

    fn children(&mut self, item: &str, sink: Sink) {
        let home = self.home.to_string_lossy().into_owned();
        match item.strip_prefix("file:") {
            Some(path) => sink.items(children_of(path, &home)),
            None => sink.items(Vec::new()),
        }
    }

    fn preview(&mut self, item: &str, sink: Sink) {
        let Some(path) = item.strip_prefix("file:") else {
            return sink.done(None);
        };
        match preview_of(Path::new(path)) {
            Some((format, text)) => {
                let (_, name) = split(path);
                sink.preview(item, Some(name), format, text, Vec::new());
            }
            None => sink.done(None),
        }
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(id) = a.item.as_deref() else {
            return sink.done(None);
        };
        if matches!(a.action.as_str(), "copy_path" | "reveal") {
            let Some(path) = id
                .strip_prefix("file:")
                .filter(|p| Path::new(p).is_absolute())
            else {
                return sink.error(format!("unknown item {id}"));
            };
            if a.action == "copy_path" {
                sink.effect(Effect::Copy {
                    text: path.to_string(),
                    keep: false,
                    secret: false,
                });
            } else {
                let parent = Path::new(path).parent().unwrap_or(Path::new("/"));
                sink.effect(Effect::RunBackground {
                    argv: vec![opener().to_string(), parent.to_string_lossy().into_owned()],
                    notify: false,
                });
            }
            sink.effect(Effect::Hide);
            return sink.done(None);
        }
        let (how, path) = if let Some(p) = id.strip_prefix("file:") {
            (How::App, p)
        } else if let Some(p) = id.strip_prefix("app:") {
            (How::App, p)
        } else if let Some(p) = id.strip_prefix("fm:") {
            (How::FileManager, p)
        } else if let Some(p) = id.strip_prefix("term:") {
            (How::Terminal, p)
        } else {
            return sink.error(format!("unknown item {id}"));
        };
        let path = Path::new(path);
        if !path.is_absolute() || !path.exists() {
            return sink.error(format!("{} is not there any more", path.display()));
        }
        let os = |p: &Path| p.as_os_str().to_string_lossy().into_owned();
        let argv = match how {
            How::App => vec![opener().to_string(), os(path)],
            How::FileManager => vec![opener().to_string(), os(folder_of(path))],
            How::Terminal => vec![
                "sh".into(),
                "-c".into(),
                "cd \"$1\" && exec \"${SHELL:-sh}\"".into(),
                "sh".into(),
                os(folder_of(path)),
            ],
        };
        sink.effect(if how == How::Terminal {
            Effect::RunTerminal { argv }
        } else {
            Effect::RunBackground {
                argv,
                notify: false,
            }
        });
        sink.effect(Effect::Hide);
        sink.done(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::modes::{Answer, Links};
    use palette_core::paths::{Env, Paths};
    use palette_core::proto::PluginMsg;
    use std::sync::mpsc::Receiver;

    #[test]
    fn files_preview_skips_fifo() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pipe");
        match std::process::Command::new("mkfifo").arg(&p).status() {
            Ok(s) if s.success() => {}
            _ => return, // no mkfifo here
        }
        assert!(preview_of(&p).is_none());
    }

    /// A home directory of its own per test (not hidden: `grep` skips those).
    struct Tree(tempfile::TempDir);

    impl Tree {
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::Builder::new()
                .prefix("palette-files-")
                .tempdir()
                .unwrap();
            for (path, content) in files {
                let file = dir.path().join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, content).unwrap();
            }
            Tree(dir)
        }
        fn root(&self) -> PathBuf {
            self.0.path().to_path_buf()
        }
        fn path(&self, rel: &str) -> String {
            self.0.path().join(rel).to_string_lossy().into_owned()
        }
    }

    fn sys_tools() -> Tools {
        Tools {
            path: std::env::var_os("PATH").unwrap_or_default(),
        }
    }

    /// No `fd` / `rg`: only `find` / `grep` (resolved through the process PATH).
    fn bare_tools() -> Tools {
        Tools {
            path: OsString::new(),
        }
    }

    fn search(
        tools: &Tools,
        roots: &[PathBuf],
        q: &str,
        contents: bool,
    ) -> Result<Vec<Hit>, String> {
        search_in(tools, roots, q, contents, TIME_LIMIT, &mut |_| {})
    }

    fn paths(hits: &[Hit]) -> Vec<String> {
        let mut p: Vec<String> = hits.iter().map(|h| h.path.clone()).collect();
        p.sort();
        p
    }

    /// Runs `check` with the system tools and with the `find` / `grep` fallbacks.
    fn both(check: impl Fn(&Tools)) {
        check(&sys_tools());
        check(&bare_tools());
    }

    fn mode(tree: &Tree, tools: Tools) -> Files {
        let meta = crate::metas()
            .into_iter()
            .find(|m| m.id == "files")
            .unwrap();
        // Also checks the frozen constructor.
        let built = new(Ctx {
            meta: meta.clone(),
            paths: Paths::from(&Env::default()),
            links: Links::default(),
        });
        assert_eq!(built.meta().prefix, "o");
        Files {
            meta,
            home: tree.root(),
            fs_top: tree.root(),
            tools,
            time: TIME_LIMIT,
            time_all: EVERYWHERE_TIME_LIMIT,
        }
    }

    fn q(id: u64, text: &str) -> Query {
        Query {
            id,
            text: text.into(),
            submit: true,
            main: false,
        }
    }

    fn drain(rx: &Receiver<Answer>) -> Vec<PluginMsg> {
        let mut out = Vec::new();
        loop {
            let a = rx.recv_timeout(Duration::from_secs(20)).expect("terminal");
            let term = a.msg.is_terminal();
            out.push(a.msg);
            if term {
                return out;
            }
        }
    }

    fn final_items(msgs: &[PluginMsg]) -> Vec<Item> {
        match msgs.last() {
            Some(PluginMsg::Items { items, more, .. }) => {
                assert!(!more);
                items.clone()
            }
            other => panic!("not items: {other:?}"),
        }
    }

    #[test]
    fn names_in_home_unless_c_or_a_prefix() {
        let n = |t: &str| Parsed {
            text: t.into(),
            contents: false,
            everywhere: false,
        };
        assert_eq!(parse_query("  tax report "), n("tax report"));
        assert_eq!(parse_query("abc: x"), n("abc: x"));
        assert_eq!(parse_query("x c: y"), n("x c: y"));
    }

    #[test]
    fn c_is_contents_a_is_everywhere_in_either_order() {
        let p = |t: &str, c, e| Parsed {
            text: t.into(),
            contents: c,
            everywhere: e,
        };
        assert_eq!(parse_query("c: budget"), p("budget", true, false));
        assert_eq!(parse_query("C:budget 2026"), p("budget 2026", true, false));
        assert_eq!(parse_query("a: nginx"), p("nginx", false, true));
        assert_eq!(parse_query("a: c: nginx"), p("nginx", true, true));
        assert_eq!(parse_query("c:a:nginx"), p("nginx", true, true));
    }

    #[test]
    fn is_o_and_submit() {
        let meta = crate::metas()
            .into_iter()
            .find(|m| m.id == "files")
            .unwrap();
        assert_eq!(meta.prefix, "o");
        assert!(meta.submit);
    }

    #[test]
    fn flags_alone_search_nothing() {
        let tree = Tree::new(&[("c.txt", "")]);
        let mut m = mode(&tree, bare_tools());
        for text in ["c:", "a: c:", "  "] {
            let (sink, rx) = Sink::pair(1, "files");
            m.query(&q(1, text), sink);
            assert!(final_items(&drain(&rx)).is_empty(), "{text}");
        }
    }

    #[test]
    fn lists_hits_by_name_with_folder_shortened_to_tilde() {
        let home = "/home/me";
        let file = Hit {
            path: "/home/me/Documents/tax.pdf".into(),
            folder: false,
            line: None,
        };
        let dir = Hit {
            path: "/home/me/reports".into(),
            folder: true,
            line: None,
        };
        let (a, b) = (hit_item(&file, home, false), hit_item(&dir, home, false));
        assert_eq!(a.title, "tax.pdf");
        assert_eq!(a.subtitle.as_deref(), Some("~/Documents"));
        assert_eq!(b.title, "reports/");
        assert_eq!(b.subtitle.as_deref(), Some("~"));
        assert_eq!(a.section, None);
        assert!(a.children && a.actions.len() == 2);
    }

    #[test]
    fn contents_search_shows_line_and_tells_names_from_contents() {
        let home = "/home/me";
        let names = Hit {
            path: "/home/me/budget.txt".into(),
            folder: false,
            line: None,
        };
        let text = Hit {
            path: "/srv/notes.md".into(),
            folder: false,
            line: Some("2:The budget for 2026".into()),
        };
        let a = hit_item(&names, home, true);
        let b = hit_item(&text, home, true);
        assert_eq!(a.subtitle.as_deref(), Some("~"));
        assert_eq!(a.section.as_deref(), Some("Names"));
        assert_eq!(b.subtitle.as_deref(), Some("/srv · 2:The budget for 2026"));
        assert_eq!(b.section.as_deref(), Some("Contents"));
    }

    #[test]
    fn children_of_a_file_and_of_a_folder() {
        let tree = Tree::new(&[("Documents/tax.pdf", "")]);
        let home = tree.root().to_string_lossy().into_owned();
        let titles = |v: Vec<Item>| v.into_iter().map(|i| i.title).collect::<Vec<_>>();
        assert_eq!(
            titles(children_of(&tree.path("Documents/tax.pdf"), &home)),
            [
                "Open with the default app",
                "Open ~/Documents in the file manager",
                "Open ~/Documents in a terminal"
            ]
        );
        assert_eq!(
            titles(children_of(&tree.path("Documents"), &home)),
            [
                "Open ~/Documents in the file manager",
                "Open ~/Documents in a terminal"
            ]
        );
    }

    #[test]
    fn files_preview_cut() {
        let tree = Tree::new(&[
            ("a.md", "# hi"),
            ("b.txt", &"é".repeat(MAX_PREVIEW)),
            ("c.bin", "a\0b"),
        ]);
        let (f, t) = preview_of(Path::new(&tree.path("a.md"))).unwrap();
        assert_eq!((f, t.as_str()), (PreviewFormat::Md, "# hi"));
        let (f, t) = preview_of(Path::new(&tree.path("b.txt"))).unwrap();
        assert_eq!(f, PreviewFormat::Plain);
        assert!(t.ends_with('…') && t.len() <= MAX_PREVIEW + 3);
        assert!(preview_of(Path::new(&tree.path("c.bin"))).is_none());
        assert!(preview_of(&tree.root()).is_none());
        let mut m = mode(&tree, bare_tools());
        let (sink, rx) = Sink::pair(5, "files");
        m.preview(&format!("file:{}", tree.path("a.md")), sink);
        assert!(matches!(
            rx.try_iter().next().unwrap().msg,
            PluginMsg::Preview {
                format: PreviewFormat::Md,
                ..
            }
        ));
    }

    #[test]
    fn files_actions() {
        let tree = Tree::new(&[("dir/file.txt", "")]);
        let mut m = mode(&tree, bare_tools());
        let file = tree.path("dir/file.txt");
        let run = |m: &mut Files, action: &str| {
            let (sink, rx) = Sink::pair(2, "files");
            m.action(
                &ActionReq {
                    id: 2,
                    action: action.into(),
                    item: Some(format!("file:{file}")),
                    inputs: Default::default(),
                },
                sink,
            );
            rx.try_iter().map(|a| a.msg).collect::<Vec<_>>()
        };
        match &run(&mut m, "copy_path")[0] {
            PluginMsg::Effect {
                effect: Effect::Copy { text, .. },
                ..
            } => assert_eq!(text, &file),
            e => panic!("{e:?}"),
        }
        match &run(&mut m, "reveal")[0] {
            PluginMsg::Effect {
                effect: Effect::RunBackground { argv, .. },
                ..
            } => {
                assert_eq!(argv, &[opener().to_string(), tree.path("dir")])
            }
            e => panic!("{e:?}"),
        }
        let items = final_items(&drain(&{
            let (sink, rx) = Sink::pair(3, "files");
            sink.items(vec![hit_item(
                &Hit {
                    path: file.clone(),
                    folder: false,
                    line: None,
                },
                "",
                false,
            )]);
            rx
        }));
        let ids: Vec<_> = items[0].actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["copy_path", "reveal"]);
        assert!(items[0].preview);
    }

    #[test]
    fn enter_opens_in_background_and_children_open_folder_or_terminal() {
        let tree = Tree::new(&[("dir/file.txt", "")]);
        let mut m = mode(&tree, bare_tools());
        let file = tree.path("dir/file.txt");
        let run = |m: &mut Files, id: String| {
            let (sink, rx) = Sink::pair(2, "files");
            m.action(
                &ActionReq {
                    id: 2,
                    action: "default".into(),
                    item: Some(id),
                    inputs: Default::default(),
                },
                sink,
            );
            rx.try_iter().map(|a| a.msg).collect::<Vec<_>>()
        };
        let eff = |msgs: &[PluginMsg]| match &msgs[0] {
            PluginMsg::Effect { effect, .. } => effect.clone(),
            m => panic!("{m:?}"),
        };
        let msgs = run(&mut m, format!("file:{file}"));
        assert_eq!(
            eff(&msgs),
            Effect::RunBackground {
                argv: vec![opener().into(), file.clone()],
                notify: false
            }
        );
        assert!(msgs.last().unwrap().is_terminal());
        let msgs = run(&mut m, format!("fm:{file}"));
        assert_eq!(
            eff(&msgs),
            Effect::RunBackground {
                argv: vec![opener().into(), tree.path("dir")],
                notify: false
            }
        );
        let msgs = run(&mut m, format!("term:{file}"));
        match eff(&msgs) {
            Effect::RunTerminal { argv } => assert_eq!(argv.last().unwrap(), &tree.path("dir")),
            e => panic!("{e:?}"),
        }
        let msgs = run(&mut m, "file:/no/such/palette/file".into());
        assert!(
            matches!(&msgs[0], PluginMsg::Error { message, .. } if message.contains("not there"))
        );
        let msgs = run(&mut m, "file:relative/file".into());
        assert!(matches!(&msgs[0], PluginMsg::Error { .. }));
    }

    #[test]
    fn folder_of_file_and_dir() {
        let tree = Tree::new(&[("dir/file.txt", "")]);
        let dir = tree.root().join("dir");
        assert_eq!(folder_of(&dir.join("file.txt")), dir);
        assert_eq!(folder_of(&dir), dir);
    }

    #[test]
    fn finds_files_and_folders_by_name_ignoring_case() {
        both(|tools| {
            let tree = Tree::new(&[
                ("Documents/Tax-Report.pdf", ""),
                ("reports/q3.txt", ""),
                ("notes.md", "the tax report is due"),
            ]);
            let hits = search(tools, &[tree.root()], "report", false).unwrap();
            assert_eq!(
                paths(&hits),
                [tree.path("Documents/Tax-Report.pdf"), tree.path("reports")]
            );
            assert!(hits.iter().any(|h| h.folder && h.path.ends_with("reports")));
            assert!(hits.iter().all(|h| h.line.is_none()));
        });
    }

    #[test]
    fn leaves_out_hidden_files_and_node_modules() {
        both(|tools| {
            let tree = Tree::new(&[
                (".cache/report.txt", "report"),
                ("node_modules/report/index.js", "report"),
                ("work/report.txt", "report"),
            ]);
            assert_eq!(
                paths(&search(tools, &[tree.root()], "report", true).unwrap()),
                [tree.path("work/report.txt")]
            );
        });
    }

    #[test]
    fn matches_names_as_typed_not_as_patterns() {
        both(|tools| {
            let tree = Tree::new(&[("a*b.txt", ""), ("axb.txt", "")]);
            assert_eq!(
                paths(&search(tools, &[tree.root()], "a*b", false).unwrap()),
                [tree.path("a*b.txt")]
            );
        });
    }

    #[test]
    fn also_searches_contents_listing_names_first() {
        both(|tools| {
            let tree = Tree::new(&[
                ("budget.txt", "nothing here"),
                ("notes.md", "intro\nThe BUDGET for 2026\nmore budget"),
            ]);
            assert_eq!(
                paths(&search(tools, &[tree.root()], "budget", false).unwrap()),
                [tree.path("budget.txt")]
            );
            assert_eq!(
                search(tools, &[tree.root()], "budget", true).unwrap(),
                [
                    Hit {
                        path: tree.path("budget.txt"),
                        folder: false,
                        line: None
                    },
                    Hit {
                        path: tree.path("notes.md"),
                        folder: false,
                        line: Some("2:The BUDGET for 2026".into())
                    },
                ]
            );
        });
    }

    #[test]
    fn lists_a_file_once_when_name_and_text_match() {
        both(|tools| {
            let tree = Tree::new(&[("budget.txt", "budget")]);
            assert_eq!(
                search(tools, &[tree.root()], "budget", true).unwrap().len(),
                1
            );
        });
    }

    #[test]
    fn searches_several_roots_at_once() {
        both(|tools| {
            let tree = Tree::new(&[("one/report.txt", "report"), ("two/report.md", "")]);
            let roots = [tree.root().join("one"), tree.root().join("two")];
            assert_eq!(
                paths(&search(tools, &roots, "report", true).unwrap()),
                [tree.path("one/report.txt"), tree.path("two/report.md")]
            );
        });
    }

    #[test]
    fn at_most_25_names_and_25_contents() {
        both(|tools| {
            let mut files: Vec<(String, String)> = Vec::new();
            for i in 0..40 {
                files.push((format!("n/item{i:02}.txt"), String::new()));
                files.push((format!("c/doc{i:02}.txt"), "item inside".into()));
            }
            let refs: Vec<(&str, &str)> = files
                .iter()
                .map(|(a, b)| (a.as_str(), b.as_str()))
                .collect();
            let tree = Tree::new(&refs);
            let hits = search(tools, &[tree.root()], "item", true).unwrap();
            assert_eq!(hits.iter().filter(|h| h.line.is_none()).count(), 25);
            assert_eq!(hits.iter().filter(|h| h.line.is_some()).count(), 25);
        });
    }

    #[test]
    fn leaves_virtual_file_systems_out_of_the_whole_file_system() {
        let tree = Tree::new(&[
            ("etc/hosts", ""),
            ("home/me/notes.md", ""),
            ("proc/1/status", ""),
            ("sys/kernel/x", ""),
            ("dev/null", ""),
            ("run/user/x", ""),
            ("file-at-the-top", ""),
        ]);
        assert_eq!(
            file_system_roots(&tree.root()).unwrap(),
            [tree.root().join("etc"), tree.root().join("home")]
        );
    }

    #[test]
    fn refuses_an_empty_query() {
        assert_eq!(
            search(&bare_tools(), &[PathBuf::from("/")], "  ", false).unwrap_err(),
            "Type part of a file name to search for"
        );
    }

    #[test]
    fn shortens_a_long_matching_line() {
        let hit = contents_hit(&format!("/a\x001:{}", "x".repeat(200))).unwrap();
        assert_eq!(hit.line.unwrap().chars().count(), LINE_LENGTH + 1);
    }

    #[test]
    fn fallbacks_are_used_without_fd_and_rg() {
        let t = bare_tools();
        assert!(!t.has("fd") && !t.has("rg"));
        let find = t.names("x", &[PathBuf::from("/tmp")]);
        assert_eq!(find.get_program(), "find");
        let grep = t.contents("x", &[PathBuf::from("/tmp")]);
        assert_eq!(grep.get_program(), "grep");
        assert!(grep.get_args().any(|a| a == "-r"));
    }

    #[cfg(unix)]
    fn script_dir(scripts: &[(&str, &str)]) -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        for (name, body) in scripts {
            let p = bin.path().join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }

    #[cfg(unix)]
    #[test]
    fn fd_and_rg_are_preferred_when_on_the_path() {
        let bin = script_dir(&[("fd", "#!/bin/sh\n"), ("rg", "#!/bin/sh\n")]);
        let t = Tools {
            path: bin.path().as_os_str().to_owned(),
        };
        assert!(
            t.names("x", &[])
                .get_program()
                .to_string_lossy()
                .ends_with("/fd")
        );
        assert!(
            t.contents("x", &[])
                .get_program()
                .to_string_lossy()
                .ends_with("/rg")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_tool_is_stopped_at_the_time_limit() {
        let bin = script_dir(&[("fd", "#!/bin/sh\nexec sleep 30\n")]);
        let t = Tools {
            path: bin.path().as_os_str().to_owned(),
        };
        let start = Instant::now();
        let err = search_in(
            &t,
            &[PathBuf::from("/tmp")],
            "x",
            false,
            Duration::from_millis(300),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(err.starts_with("Nothing found in"), "{err}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn limits_are_10_and_30_seconds() {
        assert_eq!(TIME_LIMIT.as_secs(), 10);
        assert_eq!(EVERYWHERE_TIME_LIMIT.as_secs(), 30);
    }

    #[test]
    fn real_run_answers_names_first_then_everything() {
        let tree = Tree::new(&[
            ("Docs/budget.txt", "nothing"),
            ("Docs/notes.md", "intro\nThe BUDGET\n"),
        ]);
        for tools in [sys_tools(), bare_tools()] {
            let mut m = mode(&tree, tools);
            let (sink, rx) = Sink::pair(5, "files");
            m.query(&q(5, "c: budget"), sink);
            let msgs = drain(&rx);
            assert!(msgs.len() >= 2, "{msgs:?}");
            assert!(matches!(
                &msgs[0],
                PluginMsg::Items {
                    more: true,
                    replace: true,
                    ..
                }
            ));
            let items = final_items(&msgs);
            let titles: Vec<_> = items.iter().map(|i| i.title.as_str()).collect();
            assert_eq!(titles, ["budget.txt", "notes.md"]);
            assert_eq!(items[1].section.as_deref(), Some("Contents"));
            assert_eq!(items[1].subtitle.as_deref(), Some("~/Docs · 2:The BUDGET"));
        }
    }

    #[test]
    fn real_run_everywhere_uses_the_top_level_folders() {
        let tree = Tree::new(&[("srv/budget.txt", ""), ("proc/budget.txt", "")]);
        let mut m = mode(&tree, bare_tools());
        let (sink, rx) = Sink::pair(6, "files");
        m.query(&q(6, "a: budget"), sink);
        let items = final_items(&drain(&rx));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, format!("file:{}", tree.path("srv/budget.txt")));
    }

    #[test]
    fn nothing_found_is_an_empty_list() {
        let tree = Tree::new(&[("a.txt", "")]);
        let mut m = mode(&tree, bare_tools());
        let (sink, rx) = Sink::pair(7, "files");
        m.query(&q(7, "zzzqqq"), sink);
        assert!(final_items(&drain(&rx)).is_empty());
    }
}
