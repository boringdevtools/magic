//! `runtime = "declarative"`: manifest → [`Mode`]s, no process. The host performs every effect, so
//! permissions are enforced here: a static item's `run` argv[0] must be in `permissions.run`
//! (lint checks it too; this is the runtime guard), URLs must pass `manifest::url_problem`.

use crate::manifest::{self, Manifest, ModeDecl, Permissions};
use crate::modes::{ActionReq, Mode, ModeMeta, Query, Sink};
use crate::proto::{Effect, Item, LinkParam};

/// `encodeURIComponent` (path part of a link).
fn enc_component(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `application/x-www-form-urlencoded` (URLSearchParams): space → `+`.
fn enc_form(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"*-._".contains(&b) {
            o.push(b as char);
        } else if b == b' ' {
            o.push('+');
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// REF `buildLinkUrl` (kaihuman `formats/palette-settings.ts`): `{query}` → `%20` in the path,
/// `+` in the query string; params appended form-encoded, `empty` used for an empty term.
/// Kept local so declarative plugins do not wait on T1.2; same cases as `link.rs`.
pub fn build_url(url: &str, params: &[LinkParam], query: &str) -> String {
    const Q: &str = "{query}";
    let term = query.trim();
    let (path, search) = match url.find('?') {
        Some(i) => url.split_at(i),
        None => (url, ""),
    };
    let u = path.replace(Q, &enc_component(term)) + &search.replace(Q, &enc_form(term));
    if params.is_empty() {
        return u;
    }
    let ps: Vec<String> = params
        .iter()
        .map(|p| {
            let v = match (&p.empty, term.is_empty()) {
                (Some(e), true) => e.clone(),
                _ => p.value.replace(Q, term),
            };
            format!("{}={}", enc_form(&p.key), enc_form(&v))
        })
        .collect();
    format!(
        "{u}{}{}",
        if u.contains('?') { '&' } else { '?' },
        ps.join("&")
    )
}

struct Static {
    item: Item,
    run: Option<Vec<String>>,
}

pub struct DeclMode {
    meta: ModeMeta,
    link: Option<(String, Vec<LinkParam>)>,
    items: Vec<Static>,
    perms: Permissions,
}

impl DeclMode {
    fn new(plugin: &str, md: &ModeDecl, perms: &Permissions) -> DeclMode {
        let items = md
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| Static {
                item: Item {
                    subtitle: it.subtitle.clone(),
                    url: it
                        .url
                        .clone()
                        .filter(|u| manifest::url_problem(u).is_none()),
                    copy: it.copy.clone(),
                    ..Item::new(format!("i{i}"), it.title.clone())
                },
                run: it.run.clone(),
            })
            .collect();
        DeclMode {
            meta: meta(plugin, md),
            link: md
                .url
                .clone()
                .filter(|u| manifest::url_problem(u).is_none())
                .map(|u| (u, md.params.iter().map(LinkParam::from).collect())),
            items,
            perms: perms.clone(),
        }
    }
}

/// [`ModeMeta`] of a manifest mode: id `<plugin>.<id>`.
pub fn meta(plugin: &str, md: &ModeDecl) -> ModeMeta {
    ModeMeta {
        id: format!("{plugin}.{}", md.id),
        prefix: md.prefix.clone(),
        title: md.title.clone(),
        placeholder: md.placeholder.clone().unwrap_or_default(),
        main: md.main,
        submit: md.submit,
        history: md.history,
        recents: true,
        debounce_ms: md.debounce_ms,
    }
}

impl Mode for DeclMode {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let mut out = Vec::new();
        if let Some((url, params)) = &self.link {
            let t = q.text.trim();
            // Unprefixed search: offer the link only for a typed term.
            if !(q.main && t.is_empty()) {
                out.push(Item {
                    url: Some(build_url(url, params, t)),
                    subtitle: Some(self.meta.title.clone()),
                    ..Item::new(
                        "link",
                        if t.is_empty() {
                            self.meta.title.clone()
                        } else {
                            format!("{}: {t}", self.meta.title)
                        },
                    )
                });
            }
        }
        out.extend(self.items.iter().map(|s| s.item.clone()));
        sink.items(out);
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let found = a
            .item
            .as_deref()
            .and_then(|id| self.items.iter().find(|s| s.item.id == id));
        let Some(s) = found else {
            sink.error("unknown item");
            return;
        };
        let Some(argv) = &s.run else {
            if let Some(u) = &s.item.url {
                sink.effect(Effect::OpenUrl { url: u.clone() });
            } else if let Some(c) = &s.item.copy {
                sink.effect(Effect::Copy {
                    text: c.clone(),
                    keep: false,
                });
            }
            sink.done(None);
            return;
        };
        let effect = Effect::RunBackground {
            argv: argv.clone(),
            notify: true,
        };
        match effect.permission() {
            Some(crate::proto::Perm::Run(p)) if self.perms.run.iter().any(|r| r == p) => {
                sink.effect(effect);
                sink.done(None);
            }
            _ => sink.error(format!(
                "{:?} is not in this plugin's permissions.run",
                argv.first().map_or("", String::as_str)
            )),
        }
    }
}

/// Every mode of a declarative manifest.
pub fn modes(m: &Manifest) -> Vec<Box<dyn Mode>> {
    m.modes
        .iter()
        .map(|md| Box::new(DeclMode::new(&m.name, md, &m.permissions)) as Box<dyn Mode>)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::Answer;
    use crate::proto::PluginMsg;

    fn lp(k: &str, v: &str, e: Option<&str>) -> LinkParam {
        LinkParam {
            key: k.into(),
            value: v.into(),
            empty: e.map(String::from),
        }
    }

    #[test]
    fn build_url_cases() {
        // REF palette-settings.test.ts buildLinkUrl cases
        let cases: &[(&str, Vec<LinkParam>, &str, &str)] = &[
            (
                "https://duckduckgo.com/?q={query}",
                vec![],
                " a b+c ",
                "https://duckduckgo.com/?q=a+b%2Bc",
            ),
            (
                "https://en.wikipedia.org/wiki/{query}",
                vec![],
                "C++ lang",
                "https://en.wikipedia.org/wiki/C%2B%2B%20lang",
            ),
            (
                "https://chat.example.com/",
                vec![lp("q", "{query}", None), lp("model", "x", None)],
                "hi there",
                "https://chat.example.com/?q=hi+there&model=x",
            ),
            (
                "https://x.example.com/?a=1",
                vec![lp("q", "{query}", Some(""))],
                "",
                "https://x.example.com/?a=1&q=",
            ),
        ];
        for (url, params, q, want) in cases {
            assert_eq!(build_url(url, params, q), *want, "{url} {q:?}");
        }
    }

    const M: &str = r#"
schema = 1
protocol = 1
name = "links"
version = "0.1.0"
summary = "links"
runtime = "declarative"
[permissions]
run = ["true"]
[[mode]]
id = "gh"
prefix = "gh"
title = "GitHub"
url = "https://github.com/search?q={query}"
[[mode]]
id = "go"
prefix = "zg"
title = "Go"
[[mode.item]]
title = "Notifications"
url = "https://github.com/notifications"
[[mode.item]]
title = "Run true"
run = ["true"]
"#;

    fn answers(rx: &std::sync::mpsc::Receiver<Answer>) -> Vec<PluginMsg> {
        rx.try_iter().map(|a| a.msg).collect()
    }

    #[test]
    fn modes_query_and_enforced_run() {
        let (m, _) = manifest::load(M).unwrap();
        let mut ms = modes(&m);
        assert_eq!(ms.len(), 2);
        let md = &mut ms[0];
        assert_eq!(md.meta().id, "links.gh");
        assert_eq!(md.meta().prefix, "gh");
        let (s, rx) = Sink::pair(1, "links.gh");
        md.query(
            &Query {
                id: 1,
                text: "rust lang".into(),
                ..Query::default()
            },
            s,
        );
        let a = answers(&rx);
        let PluginMsg::Items { items, more, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert!(!more);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "GitHub: rust lang");
        assert_eq!(
            items[0].url.as_deref(),
            Some("https://github.com/search?q=rust+lang")
        );
        let md = &mut ms[1];
        let (s, rx) = Sink::pair(5, "links.go");
        md.query(&Query::default(), s);
        let a = answers(&rx);
        let PluginMsg::Items { items, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert_eq!(items.len(), 2);
        assert!(items[0].host_enter());
        assert!(!items[1].host_enter());

        let (s, rx) = Sink::pair(2, "links.go");
        md.action(
            &ActionReq {
                id: 2,
                action: "default".into(),
                item: Some("i1".into()),
                ..ActionReq::default()
            },
            s,
        );
        let a = answers(&rx);
        assert!(
            matches!(&a[0], PluginMsg::Effect { effect: Effect::RunBackground { argv, .. }, .. } if argv == &["true"])
        );
        assert!(a[1].is_terminal());

        // runtime guard: a run not in permissions (lint would reject this file)
        let mut m2 = m.clone();
        m2.permissions.run.clear();
        let mut ms = modes(&m2);
        let (s, rx) = Sink::pair(3, "links.go");
        ms[1].action(
            &ActionReq {
                id: 3,
                action: "default".into(),
                item: Some("i1".into()),
                ..ActionReq::default()
            },
            s,
        );
        let a = answers(&rx);
        assert_eq!(a.len(), 1);
        assert!(
            matches!(&a[0], PluginMsg::Error { message, .. } if message.contains("permissions.run"))
        );
    }
}
