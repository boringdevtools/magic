//! Built-in link tools (`m n i` + contributed ones): `>l term` offers the one link built from
//! `term`. One mode owns every tool prefix; the engine routes `<prefix> <term>` here: `Query.text`
//! is the whole text after `>` (tool prefix, one space, term). [`prefixes`] lists them.
//!
//! Owner: T2.1 (docs/plans/palette-3-plan.md).

use palette_core::link::build as build_link_url;
use palette_core::modes::{Ctx, Links, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Item, LinkEntry};

pub struct Tools {
    meta: ModeMeta,
    links: Links,
}

/// Tool prefixes in order (entries without a prefix are skipped).
pub fn prefixes(links: &Links) -> Vec<String> {
    links
        .tools
        .iter()
        .filter_map(|t| t.prefix.clone())
        .collect()
}

fn find<'a>(links: &'a Links, prefix: &str) -> Option<&'a LinkEntry> {
    links
        .tools
        .iter()
        .find(|t| t.prefix.as_deref() == Some(prefix))
}

/// The row for `term` in `tool`.
pub fn row(tool: &LinkEntry, term: &str) -> Item {
    let term = term.trim();
    let prefix = tool.prefix.as_deref().unwrap_or("");
    let mut i = Item::new(
        format!("tool:{prefix}:{term}"),
        if term.is_empty() {
            tool.name.clone()
        } else {
            format!("{} “{term}”", tool.name)
        },
    );
    i.subtitle = Some(tool.description.clone().unwrap_or_default());
    i.url = Some(build_link_url(tool, term));
    i.score = Some(0.0);
    i
}

impl Mode for Tools {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let (prefix, term) = q.text.split_once(' ').unwrap_or((q.text.as_str(), ""));
        match find(&self.links, prefix) {
            Some(tool) => sink.items(vec![row(tool, term)]),
            None => sink.items(Vec::new()),
        }
    }

    fn links_changed(&mut self, links: &Links) {
        self.links = links.clone();
    }
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Tools {
        meta: ctx.meta,
        links: ctx.links,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::proto::PluginMsg;

    fn tool(p: &str, name: &str, url: &str) -> LinkEntry {
        LinkEntry {
            name: name.into(),
            prefix: Some(p.into()),
            url: url.into(),
            params: vec![],
            description: Some("d".into()),
        }
    }

    fn run(m: &mut Tools, text: &str) -> Vec<Item> {
        let (s, rx) = Sink::pair(1, "tools");
        m.query(
            &Query {
                id: 1,
                text: text.into(),
                ..Query::default()
            },
            s,
        );
        let PluginMsg::Items { items, .. } = rx.recv().unwrap().msg else {
            panic!()
        };
        items
    }

    #[test]
    fn prefix_routes_to_one_link() {
        let links = Links {
            tools: vec![
                tool("ki", "Kibana", "https://k.test/?q={query}"),
                tool("i", "IMDb", "https://i.test/{query}"),
            ],
            ..Links::default()
        };
        assert_eq!(prefixes(&links), vec!["ki", "i"]);
        let mut m = Tools {
            meta: crate::metas()
                .into_iter()
                .find(|m| m.id == "tools")
                .unwrap(),
            links,
        };
        let r = run(&mut m, "ki  error 500");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].id, "tool:ki:error 500");
        assert_eq!(r[0].title, "Kibana “error 500”");
        assert!(r[0].host_enter());
        assert_eq!(run(&mut m, "i")[0].title, "IMDb");
        assert!(run(&mut m, "zz x").is_empty());
    }
}
