//! Tiny XML writer for the e-invoice serialisers: escaping, indentation and nothing else (REF
//! formats/business/xml.ts). Owner: E1 (docs/plans/kh-cli-plan.md section 7).

/// An element: text, or children (empty children = self-closing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlNode {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
    pub text: Option<String>,
}

/// An element with child elements; `None` children are dropped (TS: null/undefined/false).
pub fn el(name: &str, attrs: &[(&str, &str)], children: Vec<Option<XmlNode>>) -> XmlNode {
    XmlNode {
        name: name.to_string(),
        attrs: own(attrs),
        children: children.into_iter().flatten().collect(),
        text: None,
    }
}

/// `Some(el(..))`, for child lists.
pub fn sel(name: &str, children: Vec<Option<XmlNode>>) -> Option<XmlNode> {
    Some(el(name, &[], children))
}

/// An element holding text, or `None` when there is no text: blank text counts as none.
pub fn txt(name: &str, text: Option<&str>, attrs: &[(&str, &str)]) -> Option<XmlNode> {
    let text = text.filter(|t| !t.trim().is_empty())?;
    Some(XmlNode {
        name: name.to_string(),
        attrs: own(attrs),
        children: Vec::new(),
        text: Some(text.to_string()),
    })
}

fn own(attrs: &[(&str, &str)]) -> Vec<(String, String)> {
    attrs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// XML 1.0: tab, LF, CR and everything from U+0020 except U+FFFE/U+FFFF (Rust `char` has no
/// lone surrogates).
fn legal(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}')
        || c >= '\u{10000}'
}

/// Illegal characters are stripped, the five specials escaped.
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().filter(|&c| legal(c)) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn open(node: &XmlNode, extra: &[(String, String)]) -> String {
    // TS `{...extra, ...node.attrs}`: a key in both keeps extra's position, node's value.
    let mut attrs: Vec<(String, String)> = extra.to_vec();
    for (k, v) in &node.attrs {
        match attrs.iter_mut().find(|(ek, _)| ek == k) {
            Some(slot) => slot.1 = v.clone(),
            None => attrs.push((k.clone(), v.clone())),
        }
    }
    let mut s = node.name.clone();
    for (k, v) in attrs {
        s.push_str(&format!(" {k}=\"{}\"", escape_xml(&v)));
    }
    s
}

fn write(node: &XmlNode, depth: usize, extra: &[(String, String)], out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    let o = open(node, extra);
    if let Some(text) = &node.text {
        out.push(format!("{pad}<{o}>{}</{}>", escape_xml(text), node.name));
    } else if node.children.is_empty() {
        out.push(format!("{pad}<{o}/>"));
    } else {
        out.push(format!("{pad}<{o}>"));
        for k in &node.children {
            write(k, depth + 1, &[], out);
        }
        out.push(format!("{pad}</{}>", node.name));
    }
}

/// `namespaces` maps a prefix to its URI (`""` = default namespace), declared on the root in
/// the given order.
pub fn render_xml(root: &XmlNode, namespaces: &[(&str, &str)]) -> String {
    let decl: Vec<(String, String)> = namespaces
        .iter()
        .map(|(p, uri)| {
            let k = if p.is_empty() {
                "xmlns".to_string()
            } else {
                format!("xmlns:{p}")
            };
            (k, uri.to_string())
        })
        .collect();
    let mut out = vec![r#"<?xml version="1.0" encoding="UTF-8"?>"#.to_string()];
    write(root, 0, &decl, &mut out);
    format!("{}\n", out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_the_five_special_characters_in_text_and_attributes() {
        assert_eq!(
            escape_xml(r#"a & b < c > "d" 'e'"#),
            "a &amp; b &lt; c &gt; &quot;d&quot; &apos;e&apos;"
        );
        let node = txt("a", Some("x & y"), &[("k", "\"<&")]).unwrap();
        assert!(render_xml(&node, &[]).contains(r#"<a k="&quot;&lt;&amp;">x &amp; y</a>"#));
    }

    #[test]
    fn indents_with_two_spaces_drops_empty_children_and_self_closes() {
        let xml = render_xml(
            &el(
                "r",
                &[],
                vec![
                    sel("a", vec![txt("b", Some("1"), &[]), None, None, None]),
                    sel("c", vec![]),
                ],
            ),
            &[("x", "urn:x"), ("", "urn:d")],
        );
        assert_eq!(
            xml,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<r xmlns:x=\"urn:x\" xmlns=\"urn:d\">\n  <a>\n    <b>1</b>\n  </a>\n  <c/>\n</r>\n"
        );
    }

    #[test]
    fn strips_illegal_control_characters_keeps_tab_newline_astral() {
        assert_eq!(
            escape_xml("a\u{0}b\u{8}c\u{b}d\u{fffe}e\tf\ng\u{1F600}"),
            "abcde\tf\ng\u{1F600}"
        );
    }

    #[test]
    fn txt_is_none_without_text_including_blank() {
        assert_eq!(txt("a", None, &[]), None);
        assert_eq!(txt("a", Some(""), &[]), None);
        assert_eq!(txt("a", Some("  "), &[]), None);
        assert_eq!(txt("a", Some("0"), &[]).unwrap().text.as_deref(), Some("0"));
    }
}
