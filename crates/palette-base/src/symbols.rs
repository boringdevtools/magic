//! Built-in mode: symbols (table in symbols.tsv, ported from REF `palette/symbols.ts`).
//!
//! Owner: T2.3 (docs/plans/palette-3-plan.md). Rows are `group TAB symbol TAB name TAB keywords`
//! (`\\`, `\t`, `\n` escaped). Items carry no `score`: the host fuzzy-ranks `title` + `subtitle`
//! (the keywords), as REF ranks title + keywords. Enter copies (`item.copy`, no actions).

use std::sync::OnceLock;

use palette_core::modes::{Mode, ModeMeta, Query, Sink};
use palette_core::proto::Item;

const TABLE: &str = include_str!("symbols.tsv");

#[derive(Debug, PartialEq, Eq)]
struct Symbol {
    group: String,
    symbol: String,
    name: String,
    keywords: String,
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

fn parse(text: &str) -> Vec<Symbol> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (group, symbol, name) = (f.next()?, f.next()?, f.next()?);
            Some(Symbol {
                group: unescape(group),
                symbol: unescape(symbol),
                name: unescape(name),
                keywords: unescape(f.next().unwrap_or("")),
            })
        })
        .collect()
}

fn symbols() -> &'static [Symbol] {
    static ROWS: OnceLock<Vec<Symbol>> = OnceLock::new();
    ROWS.get_or_init(|| parse(TABLE))
}

fn to_item(s: &Symbol) -> Item {
    // Spaces would show as nothing, so they show as the visible space (REF).
    let shown = if s
        .symbol
        .chars()
        .all(|c| c.is_whitespace() || c == '\u{200b}')
    {
        "\u{2423}"
    } else {
        s.symbol.as_str()
    };
    Item {
        id: format!("symbol:{}", s.name),
        title: format!("{shown}  {}", s.name),
        subtitle: (!s.keywords.is_empty()).then(|| s.keywords.clone()),
        section: Some(s.group.clone()),
        copy: Some(s.symbol.clone()),
        ..Item::default()
    }
}

/// Every symbol as an item, in table order.
pub fn items() -> Vec<Item> {
    symbols().iter().map(to_item).collect()
}

struct Symbols(ModeMeta);

impl Mode for Symbols {
    fn meta(&self) -> &ModeMeta {
        &self.0
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        sink.items(items());
    }
}

/// Registry constructor (signature frozen).
pub fn new(ctx: palette_core::modes::Ctx) -> Box<dyn palette_core::modes::Mode> {
    Box::new(Symbols(ctx.meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::modes::Answer;
    use palette_core::proto::PluginMsg;

    /// Rows in REF `symbols.ts` (counted when the table was ported).
    const REF_ROWS: usize = 127;

    fn find<'a>(items: &'a [Item], title: &str) -> &'a Item {
        items
            .iter()
            .find(|i| i.title == title)
            .unwrap_or_else(|| panic!("{title}"))
    }

    #[test]
    fn row_count_equals_ref() {
        assert_eq!(items().len(), REF_ROWS);
        assert_eq!(TABLE.lines().count(), REF_ROWS);
    }

    #[test]
    fn lookups() {
        let all = items();
        let arrow = find(&all, "\u{2192}  Right arrow");
        assert_eq!(arrow.copy.as_deref(), Some("\u{2192}"));
        assert_eq!(arrow.section.as_deref(), Some("Arrows"));
        assert_eq!(arrow.subtitle.as_deref(), Some("to next"));
        assert!(arrow.actions.is_empty() && arrow.host_enter());
        // REF actions.test: the no-break space shows as a visible space.
        let nbsp = all
            .iter()
            .find(|i| i.copy.as_deref() == Some("\u{a0}"))
            .unwrap();
        assert_eq!(nbsp.title, "\u{2423}  Non-breaking space");
        let zw = all
            .iter()
            .find(|i| i.copy.as_deref() == Some("\u{200b}"))
            .unwrap();
        assert!(zw.title.starts_with("\u{2423}  "));
        // Backslash survives the TSV escaping.
        let shrug = find(&all, "\u{af}\\_(\u{30c4})_/\u{af}  Shrug");
        assert_eq!(shrug.copy.as_deref(), Some("\u{af}\\_(\u{30c4})_/\u{af}"));
        assert_eq!(
            find(&all, "CHF  Swiss franc").section.as_deref(),
            Some("Currency")
        );
        let mut ids: Vec<&str> = all.iter().map(|i| i.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), REF_ROWS, "ids unique");
    }

    #[test]
    fn mode_answers_all_rows() {
        let meta = ModeMeta {
            id: "symbols".into(),
            prefix: "s".into(),
            ..ModeMeta::default()
        };
        let mut m = Symbols(meta);
        let (sink, rx) = Sink::pair(1, "symbols");
        m.query(
            &Query {
                id: 1,
                text: "arrow".into(),
                ..Query::default()
            },
            sink,
        );
        let a: Vec<Answer> = rx.try_iter().collect();
        assert_eq!(a.len(), 1);
        match &a[0].msg {
            PluginMsg::Items {
                items, more: false, ..
            } => assert_eq!(items.len(), REF_ROWS),
            o => panic!("{o:?}"),
        }
    }
}
