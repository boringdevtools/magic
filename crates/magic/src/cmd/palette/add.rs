//! `magic palette plugin add <owner/repo>[:<plugin>]`: marketplace add + plugin install + enable +
//! daemon restart in one step, one consent (the plugin's manifest, permissions and pinned commit;
//! `--yes` skips the question). Reuses `market::{fetch, apply}`, so the sha256 / lock rules are
//! the ones of `plugin install`. A marketplace with the same URL is reused; a new one is recorded
//! only after the consent. Exit codes: 0 ok, 1 error, 2 usage, 3 no such plugin, 4 integrity.

use anyhow::Result;
use palette_core::host::registry::MarketLock;
use palette_core::host::registry::lock_key;
use palette_core::paths::Paths;

use super::client::{self, Restarted};
use super::market::{
    Applied, allow_file, apply, coded, configured, derive_name, fetch, load_settings, lock_read,
    lock_write, save_settings, set_configured, valid_plugin_name,
};
use super::plugin_cli;
use crate::cmd::teach::index::{Marketplace, check_market_name, check_ref, normalize_url};
use crate::cmd::teach::store::escape_controls;

/// `owner/repo[:plugin]`, `https://host/o/r[:plugin]`, `git@host:o/r[:plugin]`: the plugin is the
/// text after the last `:` when that is a valid plugin name (a URL's own colons never are).
pub fn split_spec(s: &str) -> (&str, Option<&str>) {
    if let Some((url, name)) = s.rsplit_once(':')
        && !url.is_empty()
        && valid_plugin_name(name)
        && !matches!(url, "http" | "https" | "ssh" | "git" | "file")
    {
        return (url, Some(name));
    }
    (s, None)
}

pub fn run(
    spec: &str,
    name: Option<&str>,
    git_ref: Option<&str>,
    restart: bool,
    yes: bool,
    paths: &Paths,
) -> Result<()> {
    let (url, want) = split_spec(spec);
    let url = normalize_url(url, allow_file()).map_err(|e| coded(2, e.to_string()))?;
    if let Some(r) = git_ref {
        check_ref(r).map_err(|e| coded(2, e.to_string()))?;
    }
    let mut settings = load_settings(paths)?;
    let mut list = configured(&settings)?;
    let existing = list.iter().find(|m| m.url == url).cloned();
    let is_new = existing.is_none();
    let m = match existing {
        Some(m) => m,
        None => {
            let n = name.map_or_else(|| derive_name(&url), str::to_string);
            check_market_name(&n).map_err(|e| coded(2, e.to_string()))?;
            if list.iter().any(|x| x.name == n) {
                return Err(coded(
                    1,
                    format!("a marketplace named `{n}` exists with another url: add --name"),
                ));
            }
            Marketplace {
                name: n,
                url: url.clone(),
                git_ref: git_ref.map(String::from),
            }
        }
    };
    let forget = |paths: &Paths| {
        if is_new {
            let _ = std::fs::remove_dir_all(paths.market_src(&m.name));
        }
    };
    let co = match fetch(paths, &m) {
        Ok(c) => c,
        Err(e) => {
            forget(paths);
            return Err(e);
        }
    };
    let entry = match want {
        Some(w) => co.index.plugins.iter().find(|p| p.name == w),
        None => match co.index.plugins.as_slice() {
            [only] => Some(only),
            [] => None,
            many => {
                forget(paths);
                return Err(coded(
                    2,
                    format!(
                        "{} has {} plugins; name one: {spec}:<plugin> ({})",
                        m.name,
                        many.len(),
                        many.iter()
                            .map(|p| escape_controls(&p.name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
            }
        },
    };
    let Some(entry) = entry else {
        forget(paths);
        return Err(coded(
            3,
            match want {
                Some(w) => format!("no plugin {} in {}", escape_controls(w), m.name),
                None => format!("{} lists no plugins", m.name),
            },
        ));
    };
    if is_new {
        eprintln!("marketplace {} (new): {}", m.name, m.url);
    }
    let applied = match apply(paths, &m, &co, entry, yes, "Install and enable") {
        Ok(a) => a,
        Err(e) => {
            forget(paths);
            return Err(e);
        }
    };
    let key = lock_key(&entry.name, &m.name);
    if is_new {
        let mut lock = lock_read(paths)?;
        lock.market.insert(
            m.name.clone(),
            MarketLock {
                url: m.url.clone(),
                git_ref: m.git_ref.clone(),
                commit: co.sha.clone(),
            },
        );
        list.push(m.clone());
        set_configured(&mut settings, &list)?;
        save_settings(paths, &settings)?;
        lock_write(paths, &lock)?;
        eprintln!("added marketplace {}", m.name);
    }
    match applied {
        Applied::Current => eprintln!("{key} is already installed at {}", co.sha),
        Applied::Done => eprintln!("installed {key}"),
    }
    plugin_cli::enable_with(&key, paths, true)?;
    if !restart {
        eprintln!("restart the palette to load it: magic palette quit");
        return Ok(());
    }
    match client::restart_daemon(&paths.socket()) {
        Ok(Restarted::Restarted) => eprintln!("palette daemon restarted; {key} is active"),
        Ok(Restarted::NotRunning) => {
            eprintln!("the palette daemon is not running; {key} loads when it starts");
        }
        Err(e) => {
            eprintln!("note: {e:#}\nrestart it yourself: magic palette quit");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_splits_only_on_a_plugin_name() {
        for (s, want) in [
            ("acme/plugins", ("acme/plugins", None)),
            ("acme/plugins:kaihuman", ("acme/plugins", Some("kaihuman"))),
            ("https://github.com/a/b", ("https://github.com/a/b", None)),
            (
                "https://github.com/a/b:x-1",
                ("https://github.com/a/b", Some("x-1")),
            ),
            ("git@github.com:a/b", ("git@github.com:a/b", None)),
            (
                "git@github.com:a/b.git:p",
                ("git@github.com:a/b.git", Some("p")),
            ),
            ("file:///tmp/r.git", ("file:///tmp/r.git", None)),
            ("https:abc", ("https:abc", None)),
            ("/tmp/bare.git:linky", ("/tmp/bare.git", Some("linky"))),
        ] {
            assert_eq!(split_spec(s), want, "{s}");
        }
    }
}
