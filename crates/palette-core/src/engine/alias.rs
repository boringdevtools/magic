//! Engine: `[alias]` and `[prefix]` of `palette.toml` (plan palette-7 U5, eval section 6.4).
//!
//! - `ff = "apps:firefox.desktop"`: item alias; typing exactly `ff` makes the item the first root
//!   row.
//! - `cb = "clipboard"`: mode alias, typed like a prefix (`>cb `). A mode without a prefix gets
//!   `cb` as its prefix; otherwise `>cb` is rewritten to the mode's own prefix.
//! - `gh = "https://github.com/search?q={query}"`: URL alias; `gh rust` → a row opening the URL.
//! - `[prefix] wifi = "wf"` overrides a prefix, `""` removes it.
//!
//! A user alias / prefix that clashes with a mode's prefix wins; one problem line names the
//! loser. Ids with a `.` (plugin modes) are only checked once plugins are loaded.

use std::collections::{BTreeMap, HashMap};

use crate::modes::Links;
use crate::modes::{ActionReq, Mode, ModeMeta, Query, Sink};

/// What an alias points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Item { mode: String, item: String },
    Mode(String),
    Url(String),
}

/// `http(s)://…` = URL (must be a web URL); `mode:item`; else a mode id.
pub fn parse_target(s: &str) -> Option<Target> {
    let s = s.trim();
    if s.starts_with("http://") || s.starts_with("https://") {
        return crate::link::is_web_url(s).then(|| Target::Url(s.to_string()));
    }
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return None;
    }
    match s.split_once(':') {
        Some((m, i)) if !m.is_empty() && !i.is_empty() => Some(Target::Item {
            mode: m.to_string(),
            item: i.to_string(),
        }),
        Some(_) => None,
        None => Some(Target::Mode(s.to_string())),
    }
}

/// An alias name: what a prefix may be (`[A-Za-z0-9_]+`), lowercase.
fn alias_ok(a: &str) -> bool {
    !a.is_empty()
        && a.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// One problem line; `plugin` = it names a plugin mode (printed after plugins load).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub text: String,
    pub plugin: bool,
}

fn problem(text: String, ids: &[&str]) -> Problem {
    Problem {
        text: format!("palette.toml: {text}"),
        plugin: ids.iter().any(|i| i.contains('.')),
    }
}

/// The applied alias / prefix configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Mode id → prefix to use (only the ones that differ from the mode's own).
    pub prefixes: HashMap<String, String>,
    /// `>alias` → `>prefix` (mode aliases of modes that keep their own prefix).
    pub rewrites: Vec<(String, String)>,
    /// Plain-text aliases: item and URL targets.
    pub items: Vec<(String, Target)>,
}

/// Work out the plan for `metas` (`(id, own prefix)`). `plugins_loaded = false` skips unknown
/// plugin ids silently (they may arrive later).
pub fn plan(
    metas: &[(String, String)],
    alias: &BTreeMap<String, String>,
    prefix: &BTreeMap<String, String>,
    plugins_loaded: bool,
) -> (Plan, Vec<Problem>) {
    let mut out = Plan::default();
    let mut problems = Vec::new();
    let mut cur: Vec<(String, String)> = metas.to_vec();
    let known = |id: &str, cur: &[(String, String)]| cur.iter().any(|(m, _)| m == id);
    let skip = |id: &str| !plugins_loaded && id.contains('.');
    // [prefix]
    for (id, p) in prefix {
        if !known(id, &cur) {
            if !skip(id) {
                problems.push(problem(format!("prefix: unknown mode \"{id}\""), &[id]));
            }
            continue;
        }
        if !p.is_empty() && !alias_ok(p) {
            problems.push(problem(
                format!("prefix \"{p}\" for \"{id}\": lowercase letters, digits, _"),
                &[id],
            ));
            continue;
        }
        if let Some(c) = cur.iter_mut().find(|(m, _)| m == id) {
            c.1 = p.clone();
        }
    }
    // Clashes once every override is in: a mode keeping its own prefix loses it to the user's.
    for (id, p) in prefix {
        if p.is_empty()
            || cur
                .iter()
                .find(|(m, _)| m == id)
                .is_none_or(|(_, q)| q != p)
        {
            continue;
        }
        for (other, op) in cur.iter_mut() {
            if other != id && op == p {
                problems.push(problem(
                    format!(
                        "prefix \"{p}\" for \"{id}\" is also used by \"{other}\"; \"{other}\" loses it"
                    ),
                    &[id, other],
                ));
                op.clear();
            }
        }
    }
    // [alias]
    let mut mode_aliases = Vec::new();
    for (a, t) in alias {
        let target = match parse_target(t) {
            Some(t) if alias_ok(a) => t,
            _ => {
                problems.push(problem(
                    format!("alias \"{a}\": unknown target \"{t}\""),
                    &[t.as_str()],
                ));
                continue;
            }
        };
        let mode = match &target {
            Target::Item { mode, .. } | Target::Mode(mode) => Some(mode.clone()),
            Target::Url(_) => None,
        };
        if let Some(m) = &mode
            && !known(m, &cur)
        {
            if !skip(m) {
                problems.push(problem(
                    format!("alias \"{a}\": unknown target \"{t}\""),
                    &[m.as_str()],
                ));
            }
            continue;
        }
        match target {
            Target::Mode(m) => mode_aliases.push((a.clone(), m)),
            t => out.items.push((a.clone(), t)),
        }
    }
    for (a, m) in &mode_aliases {
        for (other, op) in cur.iter_mut() {
            if op == a && other != m {
                problems.push(problem(
                    format!("alias \"{a}\" hides prefix \"{a}\" of mode \"{other}\""),
                    &[other.as_str()],
                ));
                op.clear();
            }
        }
        let own = cur
            .iter_mut()
            .find(|(id, _)| id == m)
            .map(|(_, p)| p)
            .expect("checked above");
        if own.is_empty() {
            *own = a.clone();
        } else if own != a {
            out.rewrites.push((a.clone(), own.clone()));
        }
    }
    // A rewritten alias is typed like a prefix but is not one: a shorter prefix enters first.
    for (a, _) in &out.rewrites {
        if let Some((id, p)) = cur
            .iter()
            .find(|(_, p)| !p.is_empty() && a.starts_with(p.as_str()) && p != a)
        {
            problems.push(problem(
                format!(
                    "alias \"{a}\" cannot be typed: prefix \"{p}\" of mode \"{id}\" enters first"
                ),
                &[id.as_str()],
            ));
        }
    }
    for ((id, own), (_, now)) in metas.iter().zip(&cur) {
        if own != now {
            out.prefixes.insert(id.clone(), now.clone());
        }
    }
    (out, problems)
}

/// `>alias rest` (or `>alias` alone, nothing longer starting with it) → `>prefix rest`.
pub fn rewrite(text: &str, rewrites: &[(String, String)], prefixes: &[String]) -> Option<String> {
    let body = text.strip_prefix(super::prefix::MODE_MARK)?;
    for (a, p) in rewrites {
        let Some(after) = body.strip_prefix(a.as_str()) else {
            continue;
        };
        if after.is_empty() {
            let longer = rewrites.iter().map(|r| &r.0).chain(prefixes);
            if longer
                .into_iter()
                .any(|x| x != a && x.starts_with(a.as_str()))
            {
                return None;
            }
            return Some(format!(">{p} "));
        }
        if after.starts_with(char::is_whitespace) {
            return Some(format!(">{p}{after}"));
        }
    }
    None
}

/// A mode whose prefix the user changed: everything else delegates.
pub struct Prefixed {
    inner: Box<dyn Mode>,
    meta: ModeMeta,
}

impl Prefixed {
    pub fn wrap(inner: Box<dyn Mode>, prefix: &str) -> Box<dyn Mode> {
        let meta = ModeMeta {
            prefix: prefix.to_string(),
            ..inner.meta().clone()
        };
        Box::new(Prefixed { inner, meta })
    }
}

impl Mode for Prefixed {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }
    fn query(&mut self, q: &Query, sink: Sink) {
        self.inner.query(q, sink)
    }
    fn children(&mut self, item: &str, sink: Sink) {
        self.inner.children(item, sink)
    }
    fn action(&mut self, a: &ActionReq, sink: Sink) {
        self.inner.action(a, sink)
    }
    fn preview(&mut self, item: &str, sink: Sink) {
        self.inner.preview(item, sink)
    }
    fn links_changed(&mut self, links: &Links) {
        self.inner.links_changed(links)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metas() -> Vec<(String, String)> {
        [
            ("wifi", "w"),
            ("symbols", "s"),
            ("kaihuman.bookmarks", "cb"),
            ("apps", ""),
            ("convert", "k"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
    }

    fn map(v: &[(&str, &str)]) -> BTreeMap<String, String> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn texts(p: &[Problem]) -> Vec<&str> {
        p.iter().map(|p| p.text.as_str()).collect()
    }

    #[test]
    fn parse_targets() {
        assert_eq!(
            parse_target("apps:firefox.desktop"),
            Some(Target::Item {
                mode: "apps".into(),
                item: "firefox.desktop".into()
            })
        );
        assert_eq!(
            parse_target("clipboard"),
            Some(Target::Mode("clipboard".into()))
        );
        assert_eq!(
            parse_target("https://x.org/?q={query}"),
            Some(Target::Url("https://x.org/?q={query}".into()))
        );
        assert_eq!(parse_target("https://"), None);
        assert_eq!(parse_target("a b"), None);
        assert_eq!(parse_target(":x"), None);
    }

    #[test]
    fn prefix_override_and_removal_plan() {
        let (p, probs) = plan(
            &metas(),
            &BTreeMap::new(),
            &map(&[("wifi", "s"), ("convert", ""), ("nope", "x")]),
            true,
        );
        assert_eq!(p.prefixes["wifi"], "s");
        assert_eq!(p.prefixes["symbols"], "");
        assert_eq!(p.prefixes["convert"], "");
        assert_eq!(
            texts(&probs),
            [
                "palette.toml: prefix: unknown mode \"nope\"",
                "palette.toml: prefix \"s\" for \"wifi\" is also used by \"symbols\"; \"symbols\" loses it",
            ]
        );
    }

    #[test]
    fn alias_clash_problem_line() {
        let (p, probs) = plan(
            &metas(),
            &map(&[
                ("cb", "convert"),
                ("ff", "apps:nope.desktop"),
                ("gh", "https://github.com/search?q={query}"),
                ("ap", "apps"),
                ("x", "nope:item"),
                ("kp", "kaihuman.nope"),
            ]),
            &BTreeMap::new(),
            false,
        );
        assert_eq!(
            texts(&probs),
            [
                "palette.toml: alias \"x\": unknown target \"nope:item\"",
                "palette.toml: alias \"cb\" hides prefix \"cb\" of mode \"kaihuman.bookmarks\"",
            ],
            "kaihuman.nope waits for the plugins"
        );
        assert!(probs[1].plugin && !probs[0].plugin);
        assert_eq!(p.prefixes["kaihuman.bookmarks"], "");
        assert_eq!(p.prefixes["apps"], "ap", "prefix-less mode takes the alias");
        assert_eq!(p.rewrites, [("cb".to_string(), "k".to_string())]);
        assert_eq!(p.items.len(), 2);
        let (_, probs) = plan(
            &metas(),
            &map(&[("kp", "kaihuman.nope")]),
            &BTreeMap::new(),
            true,
        );
        assert_eq!(
            texts(&probs),
            ["palette.toml: alias \"kp\": unknown target \"kaihuman.nope\""]
        );
        let (_, probs) = plan(&metas(), &map(&[("sx", "convert")]), &BTreeMap::new(), true);
        assert_eq!(
            texts(&probs),
            [
                "palette.toml: alias \"sx\" cannot be typed: prefix \"s\" of mode \"symbols\" enters first"
            ]
        );
    }

    #[test]
    fn rewrite_rules() {
        let rw = vec![("cb".to_string(), "v".to_string())];
        let pre = vec!["c".to_string(), "v".to_string()];
        assert_eq!(rewrite(">cb", &rw, &pre).as_deref(), Some(">v "));
        assert_eq!(rewrite(">cb hello", &rw, &pre).as_deref(), Some(">v hello"));
        assert_eq!(rewrite(">cbx", &rw, &pre), None);
        assert_eq!(rewrite("cb", &rw, &pre), None);
        let longer = vec!["cbz".to_string()];
        assert_eq!(rewrite(">cb", &rw, &longer), None, "waits for a space");
        assert_eq!(rewrite(">cb x", &rw, &longer).as_deref(), Some(">v x"));
    }
}
