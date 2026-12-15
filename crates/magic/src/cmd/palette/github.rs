//! `magic palette github status [--sync] [--notify] [--waybar|--json]`: PRs ready for your approval, from
//! the cache the palette's `>pr` mode shares (`palette_core::github`). Syncs only when the cache
//! is stale (5 min) or with `--sync`. Status-bar contract (`--waybar`): one JSON line on stdout,
//! never an error there, exit 0.

use palette_core::github::{self as gh, Cache, Config, GhCli, Skip, n_prs, pr_ref};
use palette_core::paths::Paths;
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Plain,
    Waybar,
    Json,
}

/// What `status` reports: approvable PRs per watch (watches with `approve = true`).
#[derive(Debug, Default)]
pub struct Report {
    /// (watch, approvable PRs of it; a PR in two watches counts in the first).
    pub watches: Vec<(String, Vec<gh::Pr>)>,
    pub fetched_at: u64,
    pub error: Option<String>,
}

impl Report {
    pub fn total(&self) -> usize {
        self.watches.iter().map(|(_, v)| v.len()).sum()
    }
}

pub fn report(cfg: &Config, cache: Option<&Cache>, error: Option<String>) -> Report {
    let Some(c) = cache else {
        return Report {
            error,
            ..Report::default()
        };
    };
    let list = gh::approvable(&gh::view(cfg, c));
    let watches = cfg
        .watch
        .iter()
        .filter(|w| w.approve)
        .map(|w| {
            let prs = list
                .iter()
                .filter(|(n, _)| *n == w.name)
                .map(|(_, p)| p.clone())
                .collect();
            (w.name.clone(), prs)
        })
        .collect();
    let error = error.or_else(|| {
        c.repos
            .iter()
            .find_map(|r| r.error.as_ref().map(|e| format!("{}: {e}", r.repo)))
    });
    Report {
        watches,
        fetched_at: c.fetched_at,
        error,
    }
}

/// The waybar line (no newline).
pub fn waybar(r: &Report) -> String {
    let n = r.total();
    if n == 0 {
        return json!({"text": "", "class": "none", "tooltip": "No PRs to approve"}).to_string();
    }
    let refs: Vec<String> = r
        .watches
        .iter()
        .flat_map(|(_, v)| v.iter().map(pr_ref))
        .collect();
    json!({
        "text": "■",
        "class": "pending",
        "tooltip": format!("{} to approve: {}", n_prs(n), refs.join(", ")),
        "alt": "pending",
    })
    .to_string()
}

pub fn to_json(r: &Report) -> String {
    json!({
        "total": r.total(),
        "fetchedAt": r.fetched_at,
        "error": r.error,
        "watches": r.watches.iter().map(|(name, prs)| json!({
            "name": name,
            "approvable": prs.len(),
            "prs": prs.iter().map(|p| json!({
                "repo": p.repo, "number": p.number, "title": p.title, "url": p.url,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
    .to_string()
}

pub fn plain(r: &Report) -> String {
    let mut s = format!("{} to approve\n", n_prs(r.total()));
    for (name, prs) in &r.watches {
        s.push_str(&format!("{name}: {}\n", prs.len()));
        for p in prs {
            s.push_str(&format!("  {} {}  {}\n", pr_ref(p), p.title, p.url));
        }
    }
    s
}

fn now_ms() -> u64 {
    palette_core::sock::now_ms()
}

/// Exit code: 0, or 1 for plain/json without a usable config.
pub fn status(sync: bool, format: Format, notify: bool) -> i32 {
    let paths = Paths::from_env();
    let cfg_path = gh::config_path(&paths.config);
    let cache_path = gh::cache_path(&paths.cache);
    let cfg = match gh::load_config(&cfg_path) {
        Ok(Some(c)) if !c.watch.is_empty() => c,
        other => {
            let why = match other {
                Err(e) => e,
                _ => format!("no [[watch]] in {}", cfg_path.display()),
            };
            return finish(format, &Report::default(), Some(why));
        }
    };
    let now = now_ms();
    let mut cache = gh::read_cache(&cache_path);
    let mut error = None;
    if sync || gh::needs_sync(&cfg, cache.as_ref(), now) {
        match gh::sync_shared(&cfg, &GhCli, &cache_path, now, sync) {
            Ok(c) => cache = Some(c),
            // Another process is syncing: report the cache as it is.
            Err(Skip::Busy) => {}
            Err(Skip::Io(e)) => error = Some(e),
        }
    }
    let r = report(&cfg, cache.as_ref(), error);
    if notify && cfg.notify_on() && cache.is_some() {
        notify_new(&r, &gh::notified_path(&cache_path));
    }
    finish(format, &r, None)
}

/// One notification for the approvable PRs not notified before; silent without a notifier.
fn notify_new(r: &Report, state: &std::path::Path) {
    let all: Vec<gh::Pr> = r.watches.iter().flat_map(|(_, v)| v.clone()).collect();
    let new = gh::take_unnotified(state, &all);
    if new.is_empty() {
        return;
    }
    let (title, body) = gh::notify_text(&new);
    gh::send_notification(&gh::notify_argv(std::env::consts::OS, &title, &body));
}

fn finish(format: Format, r: &Report, config_error: Option<String>) -> i32 {
    let err = config_error.clone().or_else(|| r.error.clone());
    if let Some(e) = &err {
        eprintln!("palette github: {e}");
    }
    match format {
        Format::Waybar => {
            println!("{}", waybar(r));
            0
        }
        Format::Json => {
            let r2 = Report {
                watches: r.watches.clone(),
                fetched_at: r.fetched_at,
                error: err,
            };
            println!("{}", to_json(&r2));
            i32::from(config_error.is_some())
        }
        Format::Plain => {
            if config_error.is_none() {
                print!("{}", plain(r));
            }
            i32::from(config_error.is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(repo: &str, n: u64) -> gh::Pr {
        gh::Pr {
            repo: repo.into(),
            number: n,
            title: format!("T{n}"),
            url: format!("https://github.com/{repo}/pull/{n}"),
            ..Default::default()
        }
    }

    #[test]
    fn waybar_contract() {
        let none = Report::default();
        assert_eq!(
            waybar(&none),
            r#"{"class":"none","text":"","tooltip":"No PRs to approve"}"#
        );
        let r = Report {
            watches: vec![
                ("review".into(), vec![pr("o/a", 1), pr("o/b", 2)]),
                ("ops".into(), vec![pr("o/c", 3)]),
            ],
            ..Default::default()
        };
        let v: serde_json::Value = serde_json::from_str(&waybar(&r)).unwrap();
        assert_eq!(
            v,
            json!({"text":"■","class":"pending","alt":"pending",
                "tooltip":"3 PRs to approve: o/a#1, o/b#2, o/c#3"})
        );
        let j: serde_json::Value = serde_json::from_str(&to_json(&r)).unwrap();
        assert_eq!(j["total"], 3);
        assert_eq!(j["watches"][0]["approvable"], 2);
        assert_eq!(
            j["watches"][1]["prs"][0]["url"],
            "https://github.com/o/c/pull/3"
        );
        assert!(plain(&r).starts_with("3 PRs to approve\nreview: 2\n  o/a#1 T1"));
    }
}
