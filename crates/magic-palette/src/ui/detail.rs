//! Blitz view: detail pane and the markdown subset (`#`, lists, `code`, links; no HTML).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md).

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::proto::DetailFormat;

pub struct DetailNodes {
    pub title: NodeId,
    pub body: NodeId,
    last: Option<(String, String)>,
}

impl DetailNodes {
    pub fn lookup(dom: &Dom) -> Option<Self> {
        Some(Self {
            title: dom.query("#d-title")?,
            body: dom.query("#d-body")?,
            last: None,
        })
    }

    pub fn set(&mut self, dom: &mut Dom, title: &str, text: &str, format: DetailFormat) {
        dom.set_text(self.title, title);
        let key = (text.to_string(), format!("{format:?}"));
        if self.last.as_ref() == Some(&key) {
            return;
        }
        let (class, html) = match format {
            DetailFormat::Plain => ("plain", escape(text)),
            DetailFormat::Md => ("md", md_to_html(text)),
        };
        dom.set_attr(self.body, "class", class);
        dom.base().mutate().set_inner_html(self.body, &html);
        self.last = Some(key);
    }
}

pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

fn safe_href(u: &str) -> bool {
    u.starts_with("https://") || u.starts_with("http://") || u.starts_with("mailto:")
}

/// Inline: `code` and `[text](url)` (http, https, mailto only); everything else is escaped text.
fn inline(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`'
            && let Some(len) = chars[i + 1..].iter().position(|&c| c == '`')
            && len > 0
        {
            let code: String = chars[i + 1..i + 1 + len].iter().collect();
            out.push_str(&format!("<code>{}</code>", escape(&code)));
            i += len + 2;
            continue;
        }
        if chars[i] == '['
            && let Some(close) = chars[i..].iter().position(|&c| c == ']')
            && chars.get(i + close + 1) == Some(&'(')
            && let Some(end) = chars[i + close + 2..].iter().position(|&c| c == ')')
        {
            let text: String = chars[i + 1..i + close].iter().collect();
            let url: String = chars[i + close + 2..i + close + 2 + end].iter().collect();
            if safe_href(&url) {
                out.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    escape(&url),
                    escape(&text)
                ));
            } else {
                out.push_str(&escape(&text));
            }
            i += close + end + 3;
            continue;
        }
        let mut buf = [0u8; 4];
        out.push_str(&escape(chars[i].encode_utf8(&mut buf)));
        i += 1;
    }
    out
}

/// `| a | b |` → trimmed cells; `None` unless the line starts and ends with `|` and has two or
/// more cells.
fn table_cells(line: &str) -> Option<Vec<&str>> {
    let inner = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    let cells: Vec<&str> = inner.split('|').map(str::trim).collect();
    (cells.len() >= 2).then_some(cells)
}

/// A whole line `![alt](file:///…)` = a block image (local files only: the document's net
/// provider serves the clipboard history blobs, see `img_net`).
fn image_line(t: &str) -> Option<String> {
    let rest = t.trim().strip_prefix("![")?;
    let (alt, rest) = rest.split_once("](")?;
    let url = rest.strip_suffix(')')?;
    if !url.starts_with("file:///") || url.chars().any(|c| c.is_whitespace() || c == '"') {
        return None;
    }
    Some(format!(
        "<img class=\"pimg\" src=\"{}\" alt=\"{}\">",
        escape(url),
        escape(alt)
    ))
}

pub fn md_to_html(src: &str) -> String {
    let mut out = String::new();
    let mut in_list = false;
    let mut para: Vec<String> = Vec::new();
    let flush = |out: &mut String, para: &mut Vec<String>| {
        if !para.is_empty() {
            out.push_str(&format!("<p>{}</p>", para.join(" ")));
            para.clear();
        }
    };
    for line in src.lines() {
        let t = line.trim_end();
        if let Some(img) = image_line(t) {
            flush(&mut out, &mut para);
            if in_list {
                out.push_str("</ul>");
                in_list = false;
            }
            out.push_str(&img);
            continue;
        }
        let item = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| t.trim_start().strip_prefix("- "));
        if let Some(rest) = item {
            flush(&mut out, &mut para);
            if !in_list {
                out.push_str("<ul>");
                in_list = true;
            }
            out.push_str(&format!("<li>{}</li>", inline(rest)));
            continue;
        }
        if in_list {
            out.push_str("</ul>");
            in_list = false;
        }
        if let Some(cells) = table_cells(t) {
            flush(&mut out, &mut para);
            if !cells
                .iter()
                .all(|c| !c.is_empty() && c.chars().all(|x| matches!(x, '-' | ':')))
            {
                let (k, v) = cells.split_first().expect("at least two cells");
                let v: Vec<String> = v.iter().map(|c| inline(c)).collect();
                out.push_str(&format!(
                    "<div class=\"kv\"><span class=\"k\">{}</span><span class=\"v\">{}</span></div>",
                    inline(k),
                    v.join(" · ")
                ));
            }
            continue;
        }
        let hashes = t.chars().take_while(|&c| c == '#').count();
        if (1..=3).contains(&hashes) && t[hashes..].starts_with(' ') {
            flush(&mut out, &mut para);
            out.push_str(&format!(
                "<h{hashes}>{}</h{hashes}>",
                inline(t[hashes..].trim())
            ));
        } else if t.trim().is_empty() {
            flush(&mut out, &mut para);
        } else {
            para.push(inline(t.trim()));
        }
    }
    if in_list {
        out.push_str("</ul>");
    }
    flush(&mut out, &mut para);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md_table() {
        let cases: &[(&str, &str)] = &[
            ("# Title", "<h1>Title</h1>"),
            ("### Deep", "<h3>Deep</h3>"),
            ("#### four", "<p>#### four</p>"),
            ("#nospace", "<p>#nospace</p>"),
            ("- a\n- b", "<ul><li>a</li><li>b</li></ul>"),
            ("* a", "<ul><li>a</li></ul>"),
            ("x `a<b` y", "<p>x <code>a&lt;b</code> y</p>"),
            ("one\ntwo\n\nthree", "<p>one two</p><p>three</p>"),
            (
                "[docs](https://x.dev/a?b=1&c=2)",
                "<p><a href=\"https://x.dev/a?b=1&amp;c=2\">docs</a></p>",
            ),
            ("[evil](javascript:x)", "<p>evil</p>"),
            (
                "<script>x</script>",
                "<p>&lt;script&gt;x&lt;/script&gt;</p>",
            ),
            ("- a\n\ntext", "<ul><li>a</li></ul><p>text</p>"),
            ("`open", "<p>`open</p>"),
            ("[no](", "<p>[no](</p>"),
            ("日本語 `コード`", "<p>日本語 <code>コード</code></p>"),
            (
                "![Image 2×1](file:///s/clipboard/a.png)\n\n- PNG",
                "<img class=\"pimg\" src=\"file:///s/clipboard/a.png\" alt=\"Image 2×1\"><ul><li>PNG</li></ul>",
            ),
            // not a local image: unchanged inline handling (a link, or plain text)
            (
                "![x](https://e.test/a.png)",
                "<p>!<a href=\"https://e.test/a.png\">x</a></p>",
            ),
            ("![x](file:///a b.png)", "<p>!x</p>"),
            // Tables: key/value rows (first cell = key, the rest joined), separator skipped.
            (
                "| Key | Value |\n|---|:--|\n| plan | `max` |\n| a | b | c |",
                "<div class=\"kv\"><span class=\"k\">Key</span><span class=\"v\">Value</span></div>\
<div class=\"kv\"><span class=\"k\">plan</span><span class=\"v\"><code>max</code></span></div>\
<div class=\"kv\"><span class=\"k\">a</span><span class=\"v\">b · c</span></div>",
            ),
            (
                "text\n| k | v |",
                "<p>text</p><div class=\"kv\"><span class=\"k\">k</span><span class=\"v\">v</span></div>",
            ),
            ("| lone", "<p>| lone</p>"),
        ];
        for (src, want) in cases {
            assert_eq!(md_to_html(src), *want, "{src:?}");
        }
    }
}
