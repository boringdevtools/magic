//! Pictures that the config of cospace names, but that lie outside of what is kept: they are
//! copied beside it, and the config names the copy, so that it works on every computer.

use super::files::{MAX_PICTURE, Places, Scan, Settings, picture};
use crate::cmd::common::expand_home;
use crate::cmd::teach::store::write_atomic;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

const COSPACE: &str = "config/cospace/";
/// Written by `cospace wallpaper`, with paths relative to its folder and no `~`.
const CHOSEN: &str = "config/cospace/chosen.toml";
const PICTURES: &str = "config/cospace/wallpapers";
const KEY: &str = "wallpaper";
/// For a picture that belongs to no profile.
const SHARED: &str = "desktop";
/// Programs put these there, on every computer anew.
const NOT_OURS: [&str; 4] = [
    "home/.cache/",
    "home/.local/lib/",
    "home/.local/share/",
    "home/.local/state/",
];

/// What was done, in words.
#[derive(Debug, Default)]
pub struct Brought {
    /// Names of the files that are new or changed.
    pub files: Vec<String>,
    pub said: Vec<String>,
}

/// Each picture that `table` names, with the profile it is for.
fn pictures(table: &Table, profile: &str, out: &mut Vec<(String, String)>) {
    let name = table.get("name").and_then(Value::as_str);
    let profile = name.unwrap_or(profile);
    for (key, value) in table {
        match value {
            Value::Table(inner) => pictures(inner, profile, out),
            Value::Array(all) => {
                for value in all {
                    match value {
                        Value::Table(inner) => pictures(inner, profile, out),
                        Value::String(one) if key == KEY => {
                            out.push((one.clone(), profile.into()));
                        }
                        _ => {}
                    }
                }
            }
            Value::String(one) if key == KEY => out.push((one.clone(), profile.into())),
            _ => {}
        }
    }
}

fn replace(value: &mut Value, with: &BTreeMap<String, String>) {
    match value {
        Value::String(s) => {
            if let Some(new) = with.get(s) {
                s.clone_from(new);
            }
        }
        Value::Array(all) => all.iter_mut().for_each(|v| replace(v, with)),
        Value::Table(all) => all.iter_mut().for_each(|(_, v)| replace(v, with)),
        _ => {}
    }
}

/// `text` with other strings in it, comments and all else as they were. `None` if a string is
/// written in a way that this does not find.
fn rewrite(text: &str, with: &BTreeMap<String, String>) -> Option<String> {
    let mut wanted = Value::Table(text.parse().ok()?);
    replace(&mut wanted, with);
    let mut new = text.to_owned();
    for (from, to) in with {
        let to = Value::from(to.as_str()).to_string();
        for quoted in [
            Value::from(from.as_str()).to_string(),
            format!("\"{from}\""),
            format!("'{from}'"),
        ] {
            new = new.replace(&quoted, &to);
        }
    }
    (Value::Table(new.parse().ok()?) == wanted).then_some(new)
}

fn plain(name: &str) -> String {
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let name: String = name.chars().filter(|c| fine(*c)).collect();
    if name.is_empty() { SHARED.into() } else { name }
}

fn absolute(places: &Places, written: &str) -> Option<PathBuf> {
    let path = PathBuf::from(expand_home(written, places.home.to_str()?));
    path.is_absolute().then_some(path)
}

/// The place in `wallpapers/PROFILE/` for this picture: a free number, or where it is already.
fn place(places: &Places, profile: &str, from: &Path, bytes: &[u8]) -> Option<(String, bool)> {
    let end = from.extension().and_then(|e| e.to_str());
    let end = end.unwrap_or("png").to_lowercase();
    (1..1000).find_map(|n| {
        let name = format!("{PICTURES}/{}/{n}.{end}", plain(profile));
        match std::fs::read(places.to_home(&name)?) {
            Ok(there) => (there == bytes).then_some((name, false)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some((name, true)),
            Err(_) => None,
        }
    })
}

/// Copies the pictures and names the copies. The originals stay.
pub fn bring(places: &Places, settings: &Settings, scan: &Scan) -> Result<Brought> {
    let mut done = Brought::default();
    for (name, file) in &scan.files {
        if !name.starts_with(COSPACE) || !name.ends_with(".toml") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&file.bytes) else {
            continue;
        };
        let Ok(table) = text.parse::<Table>() else {
            continue;
        };
        let as_named = |kept: &str| match kept.strip_prefix(COSPACE) {
            Some(rest) if name == CHOSEN => Some(rest.to_owned()),
            _ if name == CHOSEN => None,
            _ => Some(places.shown(kept)).filter(|s| s.starts_with("~/")),
        };
        let mut named = Vec::new();
        pictures(&table, SHARED, &mut named);
        let mut with = BTreeMap::new();
        let mut copies = BTreeMap::new();
        for (written, profile) in named {
            let Some(path) = absolute(places, &written) else {
                continue;
            };
            let kept = places.to_repo(&path).filter(|n| {
                scan.files.contains_key(n) && (name != CHOSEN || n.starts_with(COSPACE))
            });
            if let Some(kept) = kept {
                // There on every computer, but not always below the same home.
                if let Some(better) = as_named(&kept).filter(|b| *b != written) {
                    with.insert(written, better);
                }
                continue;
            }
            let fits =
                std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_PICTURE);
            if with.contains_key(&written) || !fits || !picture(&path).unwrap_or(false) {
                continue;
            }
            let bytes = std::fs::read(&path).with_context(|| path.display().to_string())?;
            let Some((to, new)) = place(places, &profile, &path, &bytes) else {
                continue;
            };
            let Some(better) = as_named(&to).filter(|_| places.managed(settings, &to)) else {
                continue;
            };
            if new && let Some(file) = places.to_home(&to) {
                write_atomic(&file, &bytes, Some(0o644))?;
            }
            copies.insert(to.clone(), (written.clone(), new));
            with.insert(written, better);
        }
        if with.is_empty() {
            continue;
        }
        let Some(target) = places.to_home(name) else {
            continue;
        };
        // Not over a change made since the scan; the next sync looks again.
        let same = std::fs::read(&target).is_ok_and(|now| now == file.bytes);
        let Some(new) = rewrite(text, &with).filter(|_| same) else {
            for (to, (_, new)) in &copies {
                if let Some(file) = places.to_home(to).filter(|_| *new) {
                    std::fs::remove_file(file).ok();
                }
            }
            continue;
        };
        // A link, for example into dotfiles, stays one.
        let target = target.canonicalize().unwrap_or(target);
        let mode = std::fs::metadata(&target)?.permissions().mode() & 0o777;
        write_atomic(&target, new.as_bytes(), Some(mode))?;
        for (to, (from, _)) in copies {
            let (to_shown, file) = (places.shown(&to), places.shown(name));
            done.said.push(format!(
                "copied   {from} to {to_shown}, which {file} names now"
            ));
            done.files.push(to);
        }
        done.files.push(name.clone());
    }
    Ok(done)
}

/// The wallpapers that the files of cospace in `dir` name: the file, and what it says.
pub fn named_in(dir: &Path, names: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for name in names {
        if !name.starts_with(COSPACE) || !name.ends_with(".toml") {
            continue;
        }
        let text = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let mut named = Vec::new();
        pictures(&text.parse().unwrap_or_default(), SHARED, &mut named);
        // `wallpaper = "#1e1e2e"` is a color, and `drawn:mark` one that cospace draws.
        let file = |w: &str| !w.is_empty() && !w.starts_with('#') && !w.starts_with("drawn:");
        named.retain(|(written, _)| file(written));
        out.extend(
            named
                .into_iter()
                .map(|(written, _)| (name.clone(), written)),
        );
    }
    out
}

/// The name in the repository of a wallpaper that the file `name` calls `written`.
pub fn kept_as(name: &str, written: &str, places: &Places) -> Option<String> {
    match absolute(places, written) {
        Some(path) => places.to_repo(&path),
        None => Some(format!("{}/{written}", name.rsplit_once('/')?.0)),
    }
}

/// Files that the settings name and that other computers will not have.
pub fn missing(places: &Places, scan: &Scan) -> Vec<String> {
    let mut out = BTreeSet::new();
    let home = places.home.display().to_string();
    for (name, file) in &scan.files {
        let ours = name.starts_with(COSPACE) || name.starts_with("config/magic/");
        if !ours || !name.ends_with(".toml") {
            continue;
        }
        let text = String::from_utf8_lossy(&file.bytes);
        let Ok(table) = text.parse::<Table>() else {
            continue;
        };
        let shown = places.shown(name);
        let mut named = Vec::new();
        pictures(&table, SHARED, &mut named);
        for (written, _) in &named {
            if absolute(places, written).is_some_and(|p| !p.exists()) {
                out.insert(format!("{written}: {shown} names it, but it is not here"));
            }
        }
        let mut words = Vec::new();
        strings(&Value::Table(table), &mut words);
        for word in words {
            let word = word.replacen("$HOME/", "~/", 1);
            if !word.starts_with("~/") && !word.starts_with(&format!("{home}/")) {
                continue;
            }
            let Some(path) = absolute(places, &word).filter(|p| p.is_file()) else {
                continue;
            };
            let real = path.canonicalize().unwrap_or_else(|_| path.clone());
            let names = [places.to_repo(&path), places.to_repo(&real)];
            let known = names.iter().flatten().any(|n| {
                scan.files.contains_key(n)
                    || scan.held.contains_key(n)
                    || Places::forbidden(n)
                    || NOT_OURS.iter().any(|no| n.starts_with(no))
            });
            let large = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_PICTURE);
            if !known && large {
                out.insert(format!(
                    "{word}: {shown} names it, but it is larger than 50 MiB"
                ));
            } else if !known && named.iter().any(|(n, _)| *n == word) {
                out.insert(format!(
                    "{word}: {shown} names it; magic config sync copies it"
                ));
            } else if !known {
                out.insert(format!("{word}: {shown} names it; magic config add {word}"));
            }
        }
    }
    out.into_iter().collect()
}

/// The words of all strings: a command names its script somewhere in it.
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => {
            let apart = |c: char| c.is_whitespace() || "\"'`;|&()=<>".contains(c);
            out.extend(
                s.split(apart)
                    .filter(|w| w.contains('/'))
                    .map(str::to_owned),
            );
        }
        Value::Array(all) => all.iter().for_each(|v| strings(v, out)),
        Value::Table(all) => all.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_strings_change() {
        let with = BTreeMap::from([("/a/ü b.png".to_owned(), "~/c.png".to_owned())]);
        let text = "# keep\nx = [ '/a/ü b.png', \"/a/ü b.png.old\" ] # this\ny = \"/a/ü b.png\"\n";
        let new = "# keep\nx = [ \"~/c.png\", \"/a/ü b.png.old\" ] # this\ny = \"~/c.png\"\n";
        assert_eq!(rewrite(text, &with).as_deref(), Some(new));
        // Written in a way of its own: better untouched than half done.
        assert_eq!(rewrite("x = \"/a/\\u00fc b.png\"\n", &with), None);
    }

    #[test]
    fn a_wallpaper_that_is_no_file_is_not_missed() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("{COSPACE}chosen.toml");
        let path = dir.path().join(&name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (written, named) in [("drawn:mark", 0), ("#1e1e2e", 0), ("wallpapers/a.png", 1)] {
            std::fs::write(&path, format!("wallpaper = \"{written}\"\n")).unwrap();
            assert_eq!(
                named_in(dir.path(), std::slice::from_ref(&name)).len(),
                named,
                "{written}"
            );
        }
    }

    #[test]
    fn pictures_know_their_profile() {
        let text = "[look]\nwallpaper = \"a\"\n[[profile]]\nname = \"work\"\nwallpaper = [\"b\", \"c\"]\n\
                    [profile.look]\nwallpaper = \"d\"\n";
        let mut all = Vec::new();
        pictures(&text.parse().unwrap(), SHARED, &mut all);
        all.sort();
        let all: Vec<_> = all.iter().map(|(a, b)| (&**a, &**b)).collect();
        assert_eq!(
            all,
            [("a", SHARED), ("b", "work"), ("c", "work"), ("d", "work")]
        );
    }
}
