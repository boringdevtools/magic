//! Action log (`kh log`): `*.actionlog.md` files. Owner: C2.

use serde_json::{Value, json};

use super::kb::read_text;
use super::prompts::{library_files, target_file};
use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::action_log::{append_action_zoned, parse_action_log, serialize_action_log};
use crate::formats::business::paths::client_dir;

pub const SUFFIX: &str = ".actionlog.md";
pub const DEFAULT_FILE: &str = "log.actionlog.md";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Business,
    Personal,
}

impl Scope {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "all" => Some(Self::All),
            "business" => Some(Self::Business),
            "personal" => Some(Self::Personal),
            _ => None,
        }
    }

    fn holds(self, path: &str) -> bool {
        let business = path.contains("/business/");
        match self {
            Self::All => true,
            Self::Business => business,
            Self::Personal => !business,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub file: Option<String>,
    pub tag: Option<String>,
    /// `YYYY-MM-DD`: entries from that day on.
    pub since: Option<String>,
    pub scope: Scope,
}

/// `kh log list`: entries of every action log (oldest first within a file).
pub fn list(cx: &Ctx, f: &Filter) -> Result<Vec<Value>, KhError> {
    if let Some(s) = &f.since
        && !is_date(s)
    {
        return Err(KhError::Usage(format!(
            "--since {s:?}: expected YYYY-MM-DD"
        )));
    }
    let files = match &f.file {
        Some(p) => vec![p.clone()],
        None => library_files(cx, SUFFIX)?,
    };
    let mut out = Vec::new();
    for path in files.iter().filter(|p| f.scope.holds(p)) {
        let text = read_text(cx.store, path)?.unwrap_or_default();
        for e in parse_action_log(&text).entries {
            if f.tag
                .as_deref()
                .is_some_and(|t| !e.tags.iter().any(|x| x.eq_ignore_ascii_case(t)))
            {
                continue;
            }
            if f.since.as_deref().is_some_and(|s| &e.timestamp[..10] < s) {
                continue;
            }
            out.push(json!({
                "kind": "log", "path": path, "id": e.timestamp, "timestamp": e.timestamp,
                "description": e.description, "tags": e.tags,
            }));
        }
    }
    Ok(out)
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// `kh log add <text> [--tag] [--file] [--client]`: one line `- YYYY-MM-DD HH:mm:ss text #tags`
/// at the end of the file. `--client` writes that client's log.
pub fn add(
    cx: &Ctx,
    text: &str,
    tags: &[String],
    file: Option<&str>,
    client: Option<&str>,
) -> Result<Outcome, KhError> {
    let description = text.trim();
    if description.is_empty() {
        return Err(KhError::Usage("nothing to log".into()));
    }
    let path = match (client, file) {
        (Some(_), Some(_)) => {
            return Err(KhError::Usage(
                "--client and --file exclude each other".into(),
            ));
        }
        (Some(c), None) => format!("{}/log.actionlog.md", client_dir(c)),
        (None, f) => {
            // The business logs are the clients': a plain `log add` never picks one of them.
            let own: Vec<String> = library_files(cx, SUFFIX)?
                .into_iter()
                .filter(|p| Scope::Personal.holds(p))
                .collect();
            match (f, own.len()) {
                (Some(f), _) => target_file(cx, SUFFIX, Some(f), DEFAULT_FILE)?,
                (None, 0) => DEFAULT_FILE.to_string(),
                (None, 1) => own[0].clone(),
                (None, _) => {
                    return Err(KhError::Usage(format!(
                        "several action logs ({}): pass --file",
                        own.join(", ")
                    )));
                }
            }
        }
    };
    let c = cx
        .store
        .edit(&path, &cx.message(format!("kh: log add {path}")), &|old| {
            let old = std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
            let next = append_action_zoned(&parse_action_log(old), description, tags, &cx.now);
            Ok(serialize_action_log(&next).into_bytes())
        })?;
    Ok(Outcome::new("log.add").committed(&c).path(&path))
}
