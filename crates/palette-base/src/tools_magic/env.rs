//! Mode `env` (prefix `ee`): the encrypted env files `magic env` (ee) manages. Rows list the
//! files; Tab / the preview show the variables with MASKED values; Enter on a variable copies
//! its value (clipboard `secret`, kept out of history) and hides; `reveal` shows it in a detail.
//! Plaintext comes from `magic env decrypt <name>` on stdout and lives only in memory: never in
//! argv, logs, errors, or on disk. Locked store (exit 3) = a note, no password prompt here:
//! unlock in a terminal with any decrypting command, e.g. `ee show <name>` (there is no
//! `ee key unlock`).

use std::path::PathBuf;
use std::time::Duration;

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{DetailFormat, Effect, Item, ItemAction, PreviewFormat};

use super::{TIMEOUT, find_magic, run};

const ENVS: [(&str, &str); 2] = [("MAGIC_EE_NO_TTY", "1"), ("MAGIC_EE_NO_REFRESH", "1")];
const LOCKED: &str =
    "Locked: run `ee decrypt <name> >/dev/null` in a terminal once to enter the passphrase";
const SEP: char = '\x1f';

/// `ee ls` output (stderr): `(name, plain)`; `error:` / `warning:` lines are skipped.
pub fn parse_ls(text: &str) -> Vec<(String, bool)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("error:") && !l.starts_with("warning:"))
        .map(|l| match l.split_once("  ") {
            Some((n, rest)) if rest.trim() == "plain" => (n.trim().to_string(), true),
            _ => (l.to_string(), false),
        })
        .collect()
}

/// Dotenv text -> `(KEY, value)`: `export ` prefix, comments, blank lines, `'..'` (literal) and
/// `".."` (escapes `\n \t \r \" \\ \$`, may span lines), unquoted values lose a ` #` comment.
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let mut j = i;
        while j < c.len() && c[j] != '\n' {
            j += 1;
        }
        let line: String = c[i..j].iter().collect();
        let t = line.trim_start();
        let t = t.strip_prefix("export ").map(str::trim_start).unwrap_or(t);
        let Some((key, rest)) = t.split_once('=') else {
            i = j + 1;
            continue;
        };
        let key = key.trim();
        let valid = key
            .chars()
            .next()
            .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
            && key.chars().all(|k| k.is_ascii_alphanumeric() || k == '_');
        if t.starts_with('#') || !valid {
            i = j + 1;
            continue;
        }
        // `rest` starts at char offset of the value in `c`
        let vstart = i + (line.chars().count() - rest.chars().count());
        let mut k = vstart;
        while k < c.len() && (c[k] == ' ' || c[k] == '\t') {
            k += 1;
        }
        let (val, next) = match c.get(k) {
            Some(&q @ ('"' | '\'')) => {
                let mut v = String::new();
                let mut p = k + 1;
                while p < c.len() && c[p] != q {
                    if q == '"' && c[p] == '\\' && p + 1 < c.len() {
                        p += 1;
                        v.push(match c[p] {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            o => o,
                        });
                    } else {
                        v.push(c[p]);
                    }
                    p += 1;
                }
                while p < c.len() && c[p] != '\n' {
                    p += 1;
                }
                (v, p + 1)
            }
            _ => {
                let mut e = k;
                while e < c.len() && c[e] != '\n' {
                    e += 1;
                }
                let raw: String = c[k..e].iter().collect();
                let raw = match raw.find(" #") {
                    Some(h) => &raw[..h],
                    None => &raw,
                };
                (raw.trim_end().to_string(), e + 1)
            }
        };
        out.push((key.to_string(), val));
        i = next;
    }
    out
}

/// `••••` plus a length hint; never any part of the value.
pub fn mask(value: &str) -> String {
    match value.chars().count() {
        0 => "(empty)".into(),
        n => format!("•••• ({n} chars)"),
    }
}

pub fn var_id(name: &str, key: &str) -> String {
    format!("var:{name}{SEP}{key}")
}

fn split_var(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix("var:")?.split_once(SEP)
}

/// File rows (case-insensitive substring filter).
pub fn rows(files: &[(String, bool)], query: &str) -> Vec<Item> {
    let q = query.trim().to_lowercase();
    files
        .iter()
        .filter(|(n, _)| q.is_empty() || n.to_lowercase().contains(&q))
        .map(|(n, plain)| Item {
            subtitle: plain.then(|| "plain: run ee migrate".to_string()),
            ephemeral: true,
            preview: !plain,
            children: !plain,
            ..Item::new(format!("env:{n}"), n)
        })
        .collect()
}

/// Variable rows: title KEY, masked subtitle, ephemeral.
pub fn var_rows(name: &str, vars: &[(String, String)]) -> Vec<Item> {
    let act = |id: &str, title: &str| ItemAction {
        id: id.into(),
        title: title.into(),
        ..Default::default()
    };
    vars.iter()
        .map(|(k, v)| Item {
            subtitle: Some(mask(v)),
            ephemeral: true,
            actions: vec![act("copy", "Copy value"), act("reveal", "Reveal value")],
            ..Item::new(var_id(name, k), k)
        })
        .collect()
}

enum Dec {
    Vars(Vec<(String, String)>),
    Locked,
}

struct Env {
    meta: ModeMeta,
    bin: Option<PathBuf>,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Env {
        meta: ctx.meta,
        bin: None,
    })
}

fn decrypt(bin: &std::path::Path, name: &str) -> Result<Dec, String> {
    let o = run(bin, &["env", "decrypt", name], &ENVS, TIMEOUT)?;
    match o.code {
        0 => Ok(Dec::Vars(parse_env(&o.stdout))),
        3 => Ok(Dec::Locked),
        _ => Err(format!(
            "magic env decrypt {name}: {}",
            o.stderr.lines().next().unwrap_or("failed")
        )),
    }
}

impl Env {
    fn bin(&self, sink: &Sink) -> Option<PathBuf> {
        let b = self.bin.clone().or_else(find_magic);
        if b.is_none() {
            sink.error("the magic binary was not found (set MAGIC_PALETTE_MAGIC_BIN)");
        }
        b
    }
}

impl Mode for Env {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let Some(bin) = self.bin(&sink) else { return };
        let text = q.text.clone();
        std::thread::spawn(move || {
            let o = match run(&bin, &["env", "ls"], &ENVS, Duration::from_secs(5)) {
                Ok(o) => o,
                Err(e) => return sink.error(e),
            };
            let files = parse_ls(&o.stderr);
            if files.is_empty() {
                return match o.stderr.lines().find(|l| l.starts_with("error:")) {
                    Some(e) if o.code != 0 => sink.error(format!("magic env ls: {e}")),
                    _ => sink.empty("No env files: create one with ee new <name>"),
                };
            }
            let r = rows(&files, &text);
            if r.is_empty() {
                sink.empty("No matching env files")
            } else {
                sink.items(r)
            }
        });
    }

    fn children(&mut self, item: &str, sink: Sink) {
        let Some(name) = item.strip_prefix("env:").map(String::from) else {
            return sink.items(Vec::new());
        };
        let Some(bin) = self.bin(&sink) else { return };
        std::thread::spawn(move || match decrypt(&bin, &name) {
            Err(e) => sink.error(e),
            Ok(Dec::Locked) => sink.items(vec![Item::new("note", LOCKED)]),
            Ok(Dec::Vars(v)) if v.is_empty() => sink.empty("No variables"),
            Ok(Dec::Vars(v)) => sink.items(var_rows(&name, &v)),
        });
    }

    fn preview(&mut self, item: &str, sink: Sink) {
        let Some(name) = item.strip_prefix("env:").map(String::from) else {
            return sink.done(None);
        };
        let Some(bin) = self.bin(&sink) else { return };
        let id = item.to_string();
        std::thread::spawn(move || match decrypt(&bin, &name) {
            Err(e) => sink.error(e),
            Ok(Dec::Locked) => sink.preview(id, Some(name), PreviewFormat::Plain, LOCKED, vec![]),
            Ok(Dec::Vars(v)) => {
                let kv = v.iter().map(|(k, x)| (k.clone(), mask(x))).collect();
                sink.preview(id, Some(name), PreviewFormat::Kv, "", kv)
            }
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some((name, key)) = a.item.as_deref().and_then(split_var) else {
            return sink.done(None); // env file rows and the note: nothing to do
        };
        let (name, key, reveal) = (name.to_string(), key.to_string(), a.action == "reveal");
        let Some(bin) = self.bin(&sink) else { return };
        std::thread::spawn(move || {
            let value = match decrypt(&bin, &name) {
                Err(e) => return sink.error(e),
                Ok(Dec::Locked) => return sink.error(LOCKED),
                Ok(Dec::Vars(v)) => v.into_iter().find(|(k, _)| *k == key).map(|(_, x)| x),
            };
            let Some(value) = value else {
                return sink.error(format!("{key} is no longer in {name}"));
            };
            if reveal {
                return sink.detail(key, value, DetailFormat::Plain);
            }
            sink.effect(Effect::Copy {
                text: value,
                keep: false,
                secret: true,
            });
            sink.effect(Effect::Hide);
            sink.done(Some(format!("Copied {key}")));
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::fake_bin;
    use super::*;
    use palette_core::modes::Answer;
    use palette_core::proto::PluginMsg;
    use std::sync::mpsc::Receiver;

    fn drain(rx: &Receiver<Answer>) -> Vec<PluginMsg> {
        let mut out = Vec::new();
        loop {
            let a = rx.recv_timeout(Duration::from_secs(20)).expect("terminal");
            let t = a.msg.is_terminal();
            out.push(a.msg);
            if t {
                return out;
            }
        }
    }

    const FAKE: &str = r#"case "$2 $3" in
"ls ") echo "prod" >&2; echo "old  plain" >&2; echo "error: plain file old (run ee migrate)" >&2; exit 1;;
"decrypt prod") printf '# c\nexport A_KEY=s3cr3t\nB="x y\\n z" # c\nC='"'"'q#r'"'"'\nD=a#b # note\n';;
"decrypt locked") echo locked >&2; exit 3;;
"decrypt nope") echo "error: no env file" >&2; exit 1;;
esac"#;

    fn mode(d: &std::path::Path) -> Env {
        Env {
            meta: ModeMeta::default(),
            bin: Some(fake_bin(d, FAKE)),
        }
    }

    #[test]
    fn parse_env_forms() {
        let v = parse_env(
            "# c\n\nexport A=1\nB=\"x y\\n\\\"z\\\"\" # c\nC='q#r'\nD=a#b # note\nE=\nbad key=1\n1X=2\nM=\"l1\nl2\"\nF=last",
        );
        let kv = |k: &str| v.iter().find(|(n, _)| n == k).map(|(_, x)| x.as_str());
        assert_eq!(kv("A"), Some("1"));
        assert_eq!(kv("B"), Some("x y\n\"z\""));
        assert_eq!(kv("C"), Some("q#r"));
        assert_eq!(kv("D"), Some("a#b"));
        assert_eq!(kv("E"), Some(""));
        assert_eq!(kv("M"), Some("l1\nl2"));
        assert_eq!(kv("F"), Some("last"));
        assert_eq!(v.len(), 7);
    }

    #[test]
    fn mask_never_leaks() {
        assert_eq!(mask(""), "(empty)");
        let m = mask("hunter2");
        assert!(m.contains('7') && !m.contains("hunter"));
        assert_eq!(
            parse_ls("a\nb  plain\nerror: x\nwarning: y\n"),
            [("a".into(), false), ("b".into(), true)]
        );
    }

    #[test]
    fn list_preview_children_and_actions() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        let (s, rx) = Sink::pair(1, "env");
        m.query(
            &Query {
                id: 1,
                text: "".into(),
                ..Default::default()
            },
            s,
        );
        let PluginMsg::Items { items, .. } = drain(&rx).pop().unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), 2);
        assert!(items[0].ephemeral && items[0].preview && items[0].children);
        assert_eq!(items[1].subtitle.as_deref(), Some("plain: run ee migrate"));

        let (s, rx) = Sink::pair(2, "env");
        m.preview("env:prod", s);
        let PluginMsg::Preview { format, kv, .. } = drain(&rx).pop().unwrap() else {
            panic!()
        };
        assert_eq!(format, PreviewFormat::Kv);
        assert_eq!(kv.len(), 4);
        assert!(
            kv.iter()
                .all(|(_, v)| !v.contains("s3cr3t") && v.starts_with("••••"))
        );

        let (s, rx) = Sink::pair(3, "env");
        m.children("env:prod", s);
        let PluginMsg::Items { items, .. } = drain(&rx).pop().unwrap() else {
            panic!()
        };
        assert_eq!(items[0].id, "var:prod\u{1f}A_KEY");
        assert!(
            items
                .iter()
                .all(|i| i.ephemeral && !i.subtitle.as_ref().unwrap().contains("s3cr3t"))
        );

        let act = |m: &mut Env, action: &str| {
            let (s, rx) = Sink::pair(4, "env");
            m.action(
                &ActionReq {
                    id: 4,
                    action: action.into(),
                    item: Some("var:prod\u{1f}A_KEY".into()),
                    ..Default::default()
                },
                s,
            );
            drain(&rx)
        };
        let c = act(&mut m, "default");
        assert!(
            matches!(&c[0], PluginMsg::Effect { effect: Effect::Copy { text, keep: false, secret: true }, .. } if text == "s3cr3t")
        );
        assert!(matches!(
            &c[1],
            PluginMsg::Effect {
                effect: Effect::Hide,
                ..
            }
        ));
        assert!(matches!(c.last().unwrap(), PluginMsg::Done { .. }));
        let r = act(&mut m, "reveal");
        assert!(matches!(&r[0], PluginMsg::Detail { text, .. } if text == "s3cr3t"));
    }

    #[test]
    fn locked_and_missing() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        let (s, rx) = Sink::pair(1, "env");
        m.preview("env:locked", s);
        let PluginMsg::Preview { text, format, .. } = drain(&rx).pop().unwrap() else {
            panic!()
        };
        assert_eq!(format, PreviewFormat::Plain);
        assert!(text.starts_with("Locked"));
        let (s, rx) = Sink::pair(2, "env");
        m.children("env:locked", s);
        let PluginMsg::Items { items, .. } = drain(&rx).pop().unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        let (s, rx) = Sink::pair(3, "env");
        m.children("env:nope", s);
        assert!(matches!(drain(&rx).pop().unwrap(), PluginMsg::Error { .. }));
        let (s, rx) = Sink::pair(4, "env");
        m.action(
            &ActionReq {
                id: 4,
                action: "default".into(),
                item: Some("env:prod".into()),
                ..Default::default()
            },
            s,
        );
        assert!(matches!(drain(&rx).pop().unwrap(), PluginMsg::Done { .. }));
    }
}
