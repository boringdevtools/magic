//! Enable / disable plugins and base modes in `palette.toml` (generic `toml::Table` edit, so
//! the user's other keys survive). Shared by `magic palette plugin enable|disable` and the
//! palette's plugin manager mode. A running daemon does not see the change until it restarts.

use crate::host::registry::{self, Installed, StartError, lock_key};
use crate::manifest;
use crate::paths::Paths;
use std::fs;

/// Why a toggle failed. `code` is the CLI exit code (1 error, 4 integrity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub code: i32,
    /// First lines are details (prefix clashes), the last is the summary.
    pub lines: Vec<String>,
}

impl Fail {
    fn one(code: i32, msg: impl Into<String>) -> Fail {
        Fail {
            code,
            lines: vec![msg.into()],
        }
    }

    pub fn message(&self) -> String {
        self.lines.last().cloned().unwrap_or_default()
    }
}

/// What a toggle did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    Changed,
    /// Already in the wanted state.
    Unchanged,
}

pub fn load_table(paths: &Paths) -> Result<toml::Table, Fail> {
    let f = paths.settings_file();
    match fs::read_to_string(&f) {
        Ok(t) => toml::from_str(&t).map_err(|e| Fail::one(1, format!("{}: {e}", f.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(Fail::one(1, format!("{}: {e}", f.display()))),
    }
}

/// Atomic write (unique tmp + rename); comments in the file are not kept.
pub fn save_table(paths: &Paths, t: &toml::Table) -> Result<(), Fail> {
    let f = paths.settings_file();
    let text = toml::to_string(t).map_err(|e| Fail::one(1, format!("palette.toml: {e}")))?;
    let io = |e: std::io::Error| Fail::one(1, format!("{}: {e}", f.display()));
    if let Some(d) = f.parent() {
        fs::create_dir_all(d).map_err(io)?;
    }
    let tmp = f.with_extension(format!("toml.tmp{}", std::process::id()));
    fs::write(&tmp, text).map_err(io)?;
    fs::rename(&tmp, &f).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io(e)
    })
}

fn string_list(t: &toml::Table, table: &str, key: &str) -> Vec<String> {
    t.get(table)
        .and_then(toml::Value::as_table)
        .and_then(|p| p.get(key))
        .and_then(toml::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn set_string_list(t: &mut toml::Table, table: &str, key: &str, list: &[String]) {
    let arr = toml::Value::Array(list.iter().cloned().map(toml::Value::String).collect());
    match t.get_mut(table).and_then(toml::Value::as_table_mut) {
        Some(p) => {
            p.insert(key.into(), arr);
        }
        None => {
            let mut p = toml::Table::new();
            p.insert(key.into(), arr);
            t.insert(table.into(), toml::Value::Table(p));
        }
    }
}

/// `[plugins] enabled`.
pub fn enabled_list(t: &toml::Table) -> Vec<String> {
    string_list(t, "plugins", "enabled")
}

pub fn set_enabled(t: &mut toml::Table, list: &[String]) {
    set_string_list(t, "plugins", "enabled", list);
}

/// `[base] disable`.
pub fn base_disabled(t: &toml::Table) -> Vec<String> {
    string_list(t, "base", "disable")
}

/// Does an `enabled` entry (`name` or `name@market`) name this installed plugin?
pub fn entry_matches(entry: &str, inst: &Installed) -> bool {
    match entry.split_once('@') {
        Some((n, m)) => n == inst.name && m == inst.market,
        None => entry == inst.name,
    }
}

pub fn is_enabled(t: &toml::Table, inst: &Installed) -> bool {
    enabled_list(t).iter().any(|e| entry_matches(e, inst))
}

fn changed(e: &StartError) -> Fail {
    let code = if matches!(e, StartError::Changed { .. }) {
        4
    } else {
        1
    };
    Fail::one(code, e.message())
}

/// Enable an installed plugin: integrity check, manifest, prefix clashes with built-ins and
/// the other enabled plugins, then `[plugins] enabled`.
pub fn enable(paths: &Paths, inst: &Installed) -> Result<Done, Fail> {
    registry::verify(inst).map_err(|e| changed(&e))?;
    let man = registry::load_manifest(&inst.dir)
        .map_err(|e| Fail::one(1, format!("{}: {e}", inst.name)))?;
    let mut settings = load_table(paths)?;
    let mut list = enabled_list(&settings);
    let mut taken: Vec<(String, String)> = crate::modes::RESERVED_PREFIXES
        .iter()
        .map(|p| (p.to_string(), "built-in".to_string()))
        .collect();
    let others: Vec<String> = list
        .iter()
        .filter(|e| !entry_matches(e, inst))
        .cloned()
        .collect();
    let (ok, _) = registry::enabled(paths, &others);
    for o in &ok {
        for md in &o.manifest.modes {
            taken.push((md.prefix.clone(), o.manifest.name.clone()));
        }
    }
    let clashes = manifest::prefix_clashes(&man, &taken);
    if !clashes.is_empty() {
        let mut lines: Vec<String> = clashes
            .iter()
            .map(|c| format!("{}: {c}", inst.name))
            .collect();
        lines.push(format!("{} not enabled: prefix clash", inst.name));
        return Err(Fail { code: 1, lines });
    }
    if list.iter().any(|e| entry_matches(e, inst)) {
        return Ok(Done::Unchanged);
    }
    let several = registry::installed(paths)
        .map(|v| v.iter().filter(|i| i.name == inst.name).count() > 1)
        .unwrap_or(false);
    list.push(if several {
        lock_key(&inst.name, &inst.market)
    } else {
        inst.name.clone()
    });
    set_enabled(&mut settings, &list);
    save_table(paths, &settings)?;
    Ok(Done::Changed)
}

/// Remove an installed plugin from `[plugins] enabled` (error when it is not there).
pub fn disable(paths: &Paths, inst: &Installed) -> Result<Done, Fail> {
    let mut settings = load_table(paths)?;
    let list = enabled_list(&settings);
    let kept: Vec<String> = list
        .iter()
        .filter(|e| !entry_matches(e, inst))
        .cloned()
        .collect();
    if kept.len() == list.len() {
        return Err(Fail::one(1, format!("{} is not enabled", inst.name)));
    }
    set_enabled(&mut settings, &kept);
    save_table(paths, &settings)?;
    Ok(Done::Changed)
}

/// Add or remove a mode id in `[base] disable`.
pub fn set_base_disabled(paths: &Paths, id: &str, disabled: bool) -> Result<Done, Fail> {
    let mut settings = load_table(paths)?;
    let mut list = base_disabled(&settings);
    let has = list.iter().any(|d| d == id);
    if has == disabled {
        return Ok(Done::Unchanged);
    }
    if disabled {
        list.push(id.to_string());
    } else {
        list.retain(|d| d != id);
    }
    set_string_list(&mut settings, "base", "disable", &list);
    save_table(paths, &settings)?;
    Ok(Done::Changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Env;

    fn paths(dir: &std::path::Path) -> Paths {
        let e = Env {
            config: Some(dir.join("cfg").to_string_lossy().into_owned()),
            ..Env::default()
        };
        Paths::from(&e)
    }

    #[test]
    fn base_disable_roundtrip_keeps_other_keys() {
        let d = tempfile::tempdir().unwrap();
        let p = paths(d.path());
        fs::create_dir_all(p.settings_file().parent().unwrap()).unwrap();
        fs::write(
            p.settings_file(),
            "theme = \"dark\"\n[base]\ndisable = [\"wifi\"]\n",
        )
        .unwrap();
        assert_eq!(set_base_disabled(&p, "files", true), Ok(Done::Changed));
        assert_eq!(set_base_disabled(&p, "files", true), Ok(Done::Unchanged));
        let t = load_table(&p).unwrap();
        assert_eq!(base_disabled(&t), ["wifi", "files"]);
        assert_eq!(t["theme"].as_str(), Some("dark"));
        assert_eq!(set_base_disabled(&p, "wifi", false), Ok(Done::Changed));
        assert_eq!(base_disabled(&load_table(&p).unwrap()), ["files"]);
        // the settings the daemon parses accept the file
        let s = fs::read_to_string(p.settings_file()).unwrap();
        assert_eq!(
            crate::settings::Settings::parse(&s).unwrap().base.disable,
            ["files"]
        );
    }
}
