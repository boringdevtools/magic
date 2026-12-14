//! Built-in `a`: the question offered to each AI assistant. Enter copies the question (some
//! assistants open an empty chat whatever the link says) and opens the link.
//!
//! Owner: T2.1 (docs/plans/palette-3-plan.md).

use palette_core::link::build as build_link_url;
use palette_core::modes::{ActionReq, Ctx, Links, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item};

pub struct Ask {
    meta: ModeMeta,
    links: Links,
}

fn rows(links: &Links, question: &str) -> Vec<Item> {
    let q = question.trim();
    links
        .assistants
        .iter()
        .map(|a| {
            let mut i = Item::new(
                format!("ai:{}:{q}", a.name.to_lowercase()),
                if q.is_empty() {
                    a.name.clone()
                } else {
                    format!("Ask {} “{q}”", a.name)
                },
            );
            i.subtitle = Some(build_link_url(a, q));
            i.score = Some(0.0);
            i
        })
        .collect()
}

impl Mode for Ask {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        sink.items(rows(&self.links, &q.text));
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        // Row id: `ai:<name lowercase>:<question>`; the question may contain `:`.
        let id = a.item.as_deref().unwrap_or("");
        let mut parts = id.splitn(3, ':');
        let (name, question) = match (parts.next(), parts.next(), parts.next()) {
            (Some("ai"), Some(n), Some(q)) => (n, q),
            _ => return sink.done(None),
        };
        let Some(entry) = self
            .links
            .assistants
            .iter()
            .find(|e| e.name.to_lowercase() == name)
        else {
            return sink.error(format!("unknown assistant {name}"));
        };
        if !question.is_empty() {
            sink.effect(Effect::Copy {
                text: question.into(),
                keep: true,
                secret: false,
            });
        }
        sink.effect(Effect::OpenUrl {
            url: build_link_url(entry, question),
        });
        sink.effect(Effect::Hide);
        sink.done(None);
    }

    fn links_changed(&mut self, links: &Links) {
        self.links = links.clone();
    }
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Ask {
        meta: ctx.meta,
        links: ctx.links,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::modes::Answer;
    use palette_core::proto::{LinkEntry, PluginMsg};

    fn mode() -> Ask {
        let e = |n: &str, u: &str| LinkEntry {
            name: n.into(),
            prefix: None,
            url: u.into(),
            params: vec![],
            description: None,
        };
        Ask {
            meta: crate::metas().into_iter().find(|m| m.id == "ask").unwrap(),
            links: Links {
                assistants: vec![
                    e("ChatGPT", "https://c.test/?q={query}"),
                    e("Claude", "https://cl.test/new?q={query}"),
                ],
                ..Links::default()
            },
        }
    }

    #[test]
    fn rows_per_assistant() {
        let m = mode();
        let r = rows(&m.links, "why: x");
        assert_eq!(r[1].id, "ai:claude:why: x");
        assert_eq!(r[1].title, "Ask Claude “why: x”");
        assert!(
            !r[1].host_enter(),
            "Enter goes through action (copy + open)"
        );
        assert_eq!(rows(&m.links, "")[0].title, "ChatGPT");
    }

    #[test]
    fn enter_copies_question_then_opens() {
        let mut m = mode();
        let (s, rx) = Sink::pair(1, "ask");
        m.action(
            &ActionReq {
                id: 1,
                action: "default".into(),
                item: Some("ai:claude:why: x".into()),
                ..Default::default()
            },
            s,
        );
        let a: Vec<Answer> = rx.try_iter().collect();
        assert!(
            matches!(&a[0].msg, PluginMsg::Effect { effect: Effect::Copy { text, keep: true , secret: false}, .. } if text == "why: x")
        );
        assert!(
            matches!(&a[1].msg, PluginMsg::Effect { effect: Effect::OpenUrl { url }, .. } if url.starts_with("https://cl.test/new?q=why"))
        );
        assert!(a.last().unwrap().msg.is_terminal());
    }
}
