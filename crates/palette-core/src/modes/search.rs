//! Built-in `search`: the web-search fallback of the unprefixed search, one row per engine
//! (the first engine is the default Enter). Rows carry `url`, so the host opens them itself.
//!
//! Owner: T2.1 (docs/plans/palette-3-plan.md).

use super::{Ctx, Links, Mode, ModeMeta, Query, Sink};
use crate::link::build as build_link_url;
use crate::proto::Item;

pub struct Search {
    meta: ModeMeta,
    links: Links,
}

/// Rows for `query`, one per engine; none for an empty query.
pub fn rows(links: &Links, query: &str) -> Vec<Item> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    links
        .engines
        .iter()
        .map(|e| {
            let url = build_link_url(e, q);
            let mut i = Item::new(
                format!("web:{}:{q}", e.name.to_lowercase()),
                format!("Search {} for “{q}”", e.name),
            );
            i.subtitle = Some(url.clone());
            i.url = Some(url);
            i.score = Some(0.0);
            i
        })
        .collect()
}

impl Mode for Search {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        sink.items(rows(&self.links, &q.text));
    }

    fn links_changed(&mut self, links: &Links) {
        self.links = links.clone();
    }
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Search {
        meta: ctx.meta,
        links: ctx.links,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{LinkEntry, LinkParam};

    pub(crate) fn entry(name: &str, url: &str) -> LinkEntry {
        LinkEntry {
            name: name.into(),
            prefix: None,
            url: url.into(),
            params: Vec::<LinkParam>::new(),
            description: None,
        }
    }

    #[test]
    fn one_row_per_engine_first_is_default() {
        let links = Links {
            engines: vec![
                entry("Google", "https://g.test/search?q={query}"),
                entry("Duck", "https://d.test/?q={query}"),
            ],
            ..Links::default()
        };
        let r = rows(&links, "  a b ");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].id, "web:google:a b");
        assert_eq!(r[0].title, "Search Google for “a b”");
        assert_eq!(r[0].url.as_deref(), Some("https://g.test/search?q=a+b"));
        assert!(r[0].host_enter());
        assert!(rows(&links, "  ").is_empty());
    }

    #[test]
    fn links_changed_replaces_engines() {
        let meta = crate::modes::Registry::new().metas().remove(0);
        let mut m = Search {
            meta,
            links: Links::default(),
        };
        m.links_changed(&Links {
            engines: vec![entry("X", "https://x.test/{query}")],
            ..Links::default()
        });
        let (s, rx) = Sink::pair(1, "search");
        m.query(
            &Query {
                id: 1,
                text: "q".into(),
                ..Query::default()
            },
            s,
        );
        let crate::proto::PluginMsg::Items { items, .. } = rx.recv().unwrap().msg else {
            panic!()
        };
        assert_eq!(items.len(), 1);
    }
}
