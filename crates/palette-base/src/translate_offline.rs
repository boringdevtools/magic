//! Mode `dl`: translate on this computer with Argos Translate (`argos-translate`); no text leaves it.
//!
//! `es: hola` names the language it is from, `es:en: hola` both. Without that a text is German or
//! English, and goes into the other one. The text is written to the program's stdin: arguments are
//! visible to every user of the computer.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::Item;

const PROGRAM: &str = "argos-translate";
const MISSING: &str = "Argos Translate is not installed";
/// `torch` 2.9 and newer cannot load the language packages, and without `cpu` it brings gigabytes
/// for graphics cards.
const INSTALL: &str = "uv tool install --python 3.13 --torch-backend cpu --with 'torch<2.9' \
argostranslate && argospm update && argospm install translate-de_en && \
argospm install translate-en_de";

/// Words that only one of the two has.
const GERMAN: &[&str] = &[
    "aber", "auch", "auf", "bitte", "das", "dem", "den", "der", "die", "du", "ein", "eine", "es",
    "für", "gibt", "guten", "haben", "hat", "ich", "ihr", "im", "ist", "ja", "kann", "mit", "nach",
    "nein", "nicht", "oder", "sich", "sie", "sind", "und", "von", "wann", "warum", "was", "wie",
    "wir", "wo", "zu", "zum", "zur",
];
const ENGLISH: &[&str] = &[
    "a", "and", "are", "can", "do", "does", "for", "have", "how", "i", "is", "it", "my", "no",
    "not", "of", "on", "or", "please", "she", "that", "the", "they", "this", "to", "we", "what",
    "when", "where", "why", "with", "yes", "you", "your",
];

pub fn is_german(text: &str) -> bool {
    let text = text.to_lowercase();
    if text.contains(['ä', 'ö', 'ü', 'ß']) {
        return true;
    }
    let count = |of: &[&str]| {
        text.split(|c: char| !c.is_alphabetic())
            .filter(|w| of.contains(w))
            .count()
    };
    count(GERMAN) > count(ENGLISH)
}

/// `(from, to, text)`.
pub fn parse_query(query: &str) -> (String, String, String) {
    let code = |q: &str| -> Option<(String, String)> {
        let (code, rest) = q.split_once(':')?;
        let two = code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic());
        // `is: it far` is a text for nobody, but `10:30` and `at: 5` must stay one.
        (two && !rest.starts_with("//")).then(|| (code.to_lowercase(), rest.trim().to_string()))
    };
    let q = query.trim();
    if let Some((from, rest)) = code(q) {
        if let Some((to, text)) = code(&rest) {
            return (from, to, text);
        }
        let to = if from == "de" { "en" } else { "de" };
        return (from, to.into(), rest);
    }
    let (from, to) = if is_german(q) {
        ("de", "en")
    } else {
        ("en", "de")
    };
    (from.into(), to.into(), q.to_string())
}

/// On `PATH`, or where pip and pipx put it: the desktop's own `PATH` often lacks that.
fn program() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin"));
    std::env::split_paths(&path)
        .chain(home)
        .map(|d| d.join(PROGRAM))
        .find(|p| p.is_file())
        .unwrap_or_else(|| PROGRAM.into())
}

pub fn translate(program: &PathBuf, from: &str, to: &str, text: &str) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(["--from-lang", from, "--to-lang", to])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => MISSING.to_string(),
            _ => format!("Could not run {PROGRAM}: {e}"),
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        // It may end without reading, and then says why.
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && !said.is_empty() {
        return Ok(said);
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let why = err.lines().rev().find(|l| !l.trim().is_empty());
    Err(format!(
        "{} · argospm install translate-{from}_{to} adds these languages",
        why.map_or("It answered nothing", str::trim)
    ))
}

pub struct Offline {
    meta: ModeMeta,
    program: Option<PathBuf>,
}

impl Mode for Offline {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let (from, to, text) = parse_query(&q.text);
        if text.is_empty() {
            return sink.items(Vec::new());
        }
        let program = self.program.clone().unwrap_or_else(program);
        std::thread::spawn(move || match translate(&program, &from, &to, &text) {
            Ok(text) => {
                let mut i = Item::new("translation", &text);
                let langs = format!("{} → {}", from.to_uppercase(), to.to_uppercase());
                i.subtitle = Some(format!("{langs} · on this computer · ⏎ copies"));
                i.copy = Some(text);
                i.score = Some(0.0);
                i.ephemeral = true;
                sink.items(vec![i]);
            }
            Err(e) if e == MISSING => {
                let mut i = Item::new("install", MISSING);
                i.subtitle =
                    Some("⏎ copies the commands for a terminal · needs uv · 1.4 GB".into());
                i.copy = Some(INSTALL.into());
                i.score = Some(0.0);
                i.ephemeral = true;
                sink.items(vec![i]);
            }
            Err(e) => sink.error(e),
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let _ = a; // Enter copies, which the host does.
        sink.done(None);
    }
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Offline {
        meta: ctx.meta,
        program: None,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use palette_core::proto::PluginMsg;

    use super::*;

    #[test]
    fn languages_are_named_or_guessed() {
        let p = |q: &str| {
            let (from, to, text) = parse_query(q);
            format!("{from}>{to} {text}")
        };
        assert_eq!(p("Where is the station?"), "en>de Where is the station?");
        assert_eq!(p("Wo ist der Bahnhof?"), "de>en Wo ist der Bahnhof?");
        assert_eq!(p("Größe"), "de>en Größe");
        assert_eq!(p("es: hola"), "es>de hola");
        assert_eq!(p("DE: Bank"), "de>en Bank");
        assert_eq!(p("es:en: hola"), "es>en hola");
        assert_eq!(p("10:30 at the bank"), "en>de 10:30 at the bank");
        assert_eq!(p(" "), "en>de ");
    }

    fn ask_mode(mode: &mut Offline, text: &str) -> PluginMsg {
        let (s, rx) = Sink::pair(1, "translate_offline");
        let q = Query {
            id: 1,
            text: text.into(),
            submit: true,
            main: false,
        };
        mode.query(&q, s);
        rx.recv_timeout(Duration::from_secs(10)).unwrap().msg
    }

    #[test]
    fn the_text_goes_through_stdin_and_errors_say_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("argos");
        let script = "#!/bin/sh\n[ \"$2\" = xx ] && { echo \"'xx' is not installed\" >&2; exit 1; }\n\
                      echo \"$* [$(cat)]\"\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut mode = Offline {
            meta: palette_core::modes::meta("translate_offline", "dl", "", ""),
            program: Some(program),
        };
        let PluginMsg::Items { items, .. } = ask_mode(&mut mode, "the $(id) 'bank'") else {
            panic!()
        };
        let want = "--from-lang en --to-lang de [the $(id) 'bank']";
        assert_eq!(items[0].copy.as_deref(), Some(want));
        let PluginMsg::Error { message, .. } = ask_mode(&mut mode, "xx: hi") else {
            panic!()
        };
        assert!(message.contains("'xx' is not installed"), "{message}");
        assert!(message.contains("translate-xx_de"), "{message}");
        mode.program = Some(dir.path().join("none"));
        let PluginMsg::Items { items, .. } = ask_mode(&mut mode, "x") else {
            panic!()
        };
        assert_eq!(items[0].title, MISSING);
        assert_eq!(items[0].copy.as_deref(), Some(INSTALL));
    }
}
