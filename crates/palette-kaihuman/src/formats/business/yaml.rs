//! YAML 1.2 core schema in and out (REF formats/business/yaml.ts, built on the `yaml` npm
//! package). Ported: `parse_yaml`, `stringify_yaml`, `edit_yaml` (a line patcher for block mappings, not an
//! AST round trip; see its doc).
//!
//! Parsing is yaml-rust2 (duplicate keys and syntax errors are issues with a 1-based line);
//! writing is a small emitter that follows the `yaml` package's string rules (plain unless the
//! text would re-read as another type or needs quoting, `|-` blocks for multi-line text, double
//! quotes by default, no line folding), checked against the package on a fuzz corpus.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use std::cmp::Ordering;

use serde_json::{Map, Number, Value};
use yaml_rust2::{Yaml, YamlLoader};

use super::validate_kit::{Issue, Res};

/// Whole floats inside the safe range become integers, as JS has one number type.
fn number(f: f64) -> Value {
    if f.is_finite() && f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0 {
        Value::from(f as i64)
    } else {
        Number::from_f64(f).map_or(Value::Null, Value::Number)
    }
}

fn to_value(y: &Yaml) -> Value {
    match y {
        Yaml::Real(s) => number(s.parse::<f64>().unwrap_or(f64::NAN)),
        Yaml::Integer(i) => Value::from(*i),
        Yaml::String(s) => Value::String(s.clone()),
        Yaml::Boolean(b) => Value::Bool(*b),
        Yaml::Array(a) => Value::Array(a.iter().map(to_value).collect()),
        Yaml::Hash(h) => Value::Object(
            h.iter()
                .map(|(k, v)| {
                    let key = match k {
                        Yaml::String(s) => s.clone(),
                        Yaml::Integer(i) => i.to_string(),
                        Yaml::Real(s) => s.clone(),
                        Yaml::Boolean(b) => b.to_string(),
                        Yaml::Null => "null".to_string(),
                        _ => String::new(),
                    };
                    (key, to_value(v))
                })
                .collect::<Map<_, _>>(),
        ),
        Yaml::Null | Yaml::BadValue | Yaml::Alias(_) => Value::Null,
    }
}

/// YAML 1.2 core schema, so `no` and `2026-10-26` stay strings; duplicate keys are errors. A
/// leading BOM is dropped. Error messages are yaml-rust2's, not the npm package's.
pub fn parse_yaml(text: &str) -> Res<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match YamlLoader::load_from_str(text) {
        Err(e) => Err(vec![Issue {
            path: String::new(),
            message: e.to_string(),
            line: Some(e.marker().line()).filter(|l| *l > 0),
        }]),
        Ok(docs) if docs.len() > 1 => Err(vec![Issue::new(
            "",
            "Source contains multiple documents; please use YAML.parseAllDocuments()",
        )]),
        Ok(docs) => Ok(docs.first().map_or(Value::Null, to_value)),
    }
}

// ---- writing -----------------------------------------------------------------------------

/// JS `a < b` on strings compares UTF-16 code units.
fn js_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Map entries as the TS `ordered` yields them: `key_order` keys first, the rest alphabetical.
fn ordered_entries<'a>(
    map: &'a Map<String, Value>,
    key_order: &[&str],
) -> Vec<(&'a String, &'a Value)> {
    let rank = |k: &str| {
        key_order
            .iter()
            .position(|o| *o == k)
            .unwrap_or(key_order.len())
    };
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by(|(a, _), (b, _)| rank(a).cmp(&rank(b)).then_with(|| js_cmp(a, b)));
    entries
}

fn contains_document_marker(s: &str) -> bool {
    s.split('\n')
        .any(|l| l.starts_with('%') || l.starts_with("---") || l.starts_with("..."))
}

/// Appends `indent` after every maximal run of newlines (`/\n+/g` -> `$&${indent}`).
fn indent_newline_runs(s: &str, indent: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in s.chars() {
        if c == '\n' {
            in_run = true;
        } else if in_run {
            out.push_str(indent);
            in_run = false;
        }
        out.push(c);
    }
    if in_run {
        out.push_str(indent);
    }
    out
}

fn double_quoted(value: &str, indent_ctx: &str, implicit_key: bool) -> String {
    let json: Vec<char> = serde_json::to_string(value)
        .unwrap_or_default()
        .chars()
        .collect();
    let at = |i: usize| json.get(i).copied();
    let slice = |a: usize, b: usize| {
        json[a.min(json.len())..b.min(json.len())]
            .iter()
            .collect::<String>()
    };
    let indent = if indent_ctx.is_empty() && contains_document_marker(value) {
        "  "
    } else {
        indent_ctx
    };
    let json_len_utf16: usize = json.iter().map(|c| c.len_utf16()).sum();
    let mut out = String::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while let Some(mut ch) = at(i) {
        if ch == ' ' && at(i + 1) == Some('\\') && at(i + 2) == Some('n') {
            out.push_str(&slice(start, i));
            out.push_str("\\ ");
            i += 1;
            start = i;
            ch = '\\';
        }
        if ch == '\\' {
            match at(i + 1) {
                Some('u') => {
                    out.push_str(&slice(start, i));
                    let code = slice(i + 2, i + 6);
                    match code.as_str() {
                        "0000" => out.push_str("\\0"),
                        "0007" => out.push_str("\\a"),
                        "000b" => out.push_str("\\v"),
                        "001b" => out.push_str("\\e"),
                        "0085" => out.push_str("\\N"),
                        "00a0" => out.push_str("\\_"),
                        "2028" => out.push_str("\\L"),
                        "2029" => out.push_str("\\P"),
                        c if c.starts_with("00") => {
                            out.push_str("\\x");
                            out.push_str(&c[2..]);
                        }
                        _ => out.push_str(&slice(i, i + 6)),
                    }
                    i += 5;
                    start = i + 1;
                }
                Some('n') => {
                    if implicit_key || at(i + 2) == Some('"') || json_len_utf16 < 40 {
                        i += 1;
                    } else {
                        out.push_str(&slice(start, i));
                        out.push_str("\n\n");
                        while at(i + 2) == Some('\\')
                            && at(i + 3) == Some('n')
                            && at(i + 4) != Some('"')
                        {
                            out.push('\n');
                            i += 2;
                        }
                        out.push_str(indent);
                        if at(i + 2) == Some(' ') {
                            out.push('\\');
                        }
                        i += 1;
                        start = i + 1;
                    }
                }
                _ => i += 1,
            }
        }
        i += 1;
    }
    if start > 0 {
        out.push_str(&slice(start, json.len()));
        out
    } else {
        json.iter().collect()
    }
}

fn single_quoted(value: &str, indent_ctx: &str, implicit_key: bool) -> String {
    let has_ws_newline = {
        let c: Vec<char> = value.chars().collect();
        c.windows(2).any(|w| {
            (matches!(w[0], ' ' | '\t') && w[1] == '\n')
                || (w[0] == '\n' && matches!(w[1], ' ' | '\t'))
        })
    };
    if (implicit_key && value.contains('\n')) || has_ws_newline {
        return double_quoted(value, indent_ctx, implicit_key);
    }
    let indent = if indent_ctx.is_empty() && contains_document_marker(value) {
        "  "
    } else {
        indent_ctx
    };
    format!(
        "'{}'",
        indent_newline_runs(&value.replace('\'', "''"), indent)
    )
}

fn quoted(value: &str, indent: &str, implicit_key: bool) -> String {
    let has_double = value.contains('"');
    let has_single = value.contains('\'');
    if has_double && !has_single {
        single_quoted(value, indent, implicit_key)
    } else {
        double_quoted(value, indent, implicit_key)
    }
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// `/\n[\t ]+$/`
fn ends_with_newline_then_blank(value: &str) -> bool {
    let trimmed = value.trim_end_matches(is_ws);
    trimmed.len() < value.len() && trimmed.ends_with('\n')
}

/// The block literal form (`|`, `|-`, `|+`), lineWidth 0 so never folded.
fn block_string(
    value: &str,
    indent_ctx: &str,
    implicit_key: bool,
    force_block_indent: bool,
) -> String {
    if ends_with_newline_then_blank(value) {
        return quoted(value, indent_ctx, implicit_key);
    }
    let indent = if !indent_ctx.is_empty() {
        indent_ctx
    } else if force_block_indent || contains_document_marker(value) {
        "  "
    } else {
        ""
    };
    if value.is_empty() {
        return "|\n".to_string();
    }
    let end_start = value.trim_end_matches(['\n', '\t', ' ']).len();
    let mut end = value[end_start..].to_string();
    let mut body = value.to_string();
    let chomp = match end.find('\n') {
        None => "-",
        Some(pos) if value == end || pos != end.len() - 1 => "+",
        Some(_) => "",
    };
    if !end.is_empty() {
        body.truncate(body.len() - end.len());
        if end.ends_with('\n') {
            end.pop();
        }
        // Newline runs that are not at the very end of `end` get the indent.
        let mut out = String::new();
        let chars: Vec<char> = end.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '\n' {
                let mut j = i;
                while j < chars.len() && chars[j] == '\n' {
                    j += 1;
                }
                out.extend(&chars[i..j]);
                if j < chars.len() {
                    out.push_str(indent);
                }
                i = j;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        end = out;
    }
    // Leading spaces/newlines decide the indentation indicator.
    let mut start_with_space = false;
    let mut start_end = 0;
    let mut start_nl: isize = -1;
    for (idx, ch) in body.char_indices() {
        match ch {
            ' ' => start_with_space = true,
            '\n' => start_nl = idx as isize,
            _ => break,
        }
        start_end = idx + 1;
    }
    let start_len = if start_nl < start_end as isize {
        (start_nl + 1) as usize
    } else {
        start_end
    };
    let mut start = body[..start_len].to_string();
    if !start.is_empty() {
        body = body[start_len..].to_string();
        start = indent_newline_runs(&start, indent);
    }
    let header = format!(
        "{}{chomp}",
        if start_with_space {
            if indent.is_empty() { "1" } else { "2" }
        } else {
            ""
        }
    );
    let body = indent_newline_runs(&body, indent);
    format!("|{header}\n{indent}{start}{body}{end}")
}

fn is_indicator_start(c: char) -> bool {
    "\n\t ,[]{}#&*!|>'\"%@`".contains(c)
}

/// The `plainString` quoting test of the `yaml` package.
fn needs_quotes_or_block(v: &str) -> bool {
    let chars: Vec<char> = v.chars().collect();
    let Some(&first) = chars.first() else {
        return false;
    };
    if is_indicator_start(first) {
        return true;
    }
    if (first == '?' || first == '-') && (chars.len() == 1 || is_ws(chars[1])) {
        return true;
    }
    if chars.windows(2).any(|w| {
        ((w[0] == '\n' || w[0] == ':') && is_ws(w[1]))
            || (is_ws(w[0]) && w[1] == '\n')
            || ((w[0] == '\n' || is_ws(w[0])) && w[1] == '#')
    }) {
        return true;
    }
    matches!(chars.last(), Some('\n' | '\t' | ' ' | ':'))
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a plain scalar `s` would be read back as null, bool, int or float (core schema).
fn resolves_to_non_string(s: &str) -> bool {
    if matches!(s, "" | "~" | "null" | "Null" | "NULL") {
        return true;
    }
    if matches!(s, "true" | "True" | "TRUE" | "false" | "False" | "FALSE") {
        return true;
    }
    if let Some(oct) = s.strip_prefix("0o")
        && !oct.is_empty()
        && oct.bytes().all(|b| (b'0'..=b'7').contains(&b))
    {
        return true;
    }
    if let Some(hex) = s.strip_prefix("0x")
        && !hex.is_empty()
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return true;
    }
    let signed = s.strip_prefix(['-', '+']).unwrap_or(s);
    if all_digits(signed) {
        return true;
    }
    if matches!(
        s,
        ".nan"
            | ".NaN"
            | ".NAN"
            | ".inf"
            | ".Inf"
            | ".INF"
            | "-.inf"
            | "-.Inf"
            | "-.INF"
            | "+.inf"
            | "+.Inf"
            | "+.INF"
    ) {
        return true;
    }
    // [-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?  but a plain float needs a dot or exponent
    let (mantissa, exp) = match signed.find(['e', 'E']) {
        Some(p) => (&signed[..p], Some(&signed[p + 1..])),
        None => (signed, None),
    };
    let mantissa_ok = |dot_required: bool| match mantissa.split_once('.') {
        Some((int, frac)) => {
            (all_digits(int) && frac.bytes().all(|b| b.is_ascii_digit()))
                || (int.is_empty() && all_digits(frac))
        }
        None => !dot_required && all_digits(mantissa),
    };
    match exp {
        Some(e) => {
            let e = e.strip_prefix(['-', '+']).unwrap_or(e);
            mantissa_ok(false) && all_digits(e)
        }
        // The plain float tag: `.5`, `5.`, `5.25` (not a bare `5`, the int tag took that).
        None => match mantissa.split_once('.') {
            Some((int, frac)) => {
                (int.is_empty() && all_digits(frac))
                    || (all_digits(int) && frac.bytes().all(|b| b.is_ascii_digit()))
            }
            None => false,
        },
    }
}

fn needs_forced_double(v: &str) -> bool {
    v.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
}

fn plain_string(value: &str, indent: &str, implicit_key: bool) -> String {
    if implicit_key && value.contains('\n') {
        return quoted(value, indent, implicit_key);
    }
    if needs_quotes_or_block(value) {
        return if implicit_key || !value.contains('\n') {
            quoted(value, indent, implicit_key)
        } else {
            block_string(value, indent, implicit_key, false)
        };
    }
    if !implicit_key && value.contains('\n') {
        return block_string(value, indent, implicit_key, false);
    }
    if contains_document_marker(value) {
        if implicit_key {
            // Checked on the corpus: a root key is quoted, a nested key stays plain.
            if indent.is_empty() {
                return quoted(value, indent, implicit_key);
            }
        } else if indent.is_empty() {
            return block_string(value, indent, implicit_key, true);
        }
    }
    if resolves_to_non_string(value) {
        return quoted(value, indent, implicit_key);
    }
    value.to_string()
}

fn string_scalar(value: &str, indent: &str, implicit_key: bool) -> String {
    if needs_forced_double(value) {
        return double_quoted(value, indent, implicit_key);
    }
    plain_string(value, indent, implicit_key)
}

fn scalar(v: &Value, indent: &str) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => string_scalar(s, indent, false),
        _ => String::new(),
    }
}

fn is_empty_collection(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

fn is_collection(v: &Value) -> bool {
    matches!(v, Value::Array(_) | Value::Object(_))
}

/// Writes `v` as a block node whose lines start at `indent`; `first_inline` = the first line's
/// prefix was already written by the caller (`- ` of a sequence item).
fn emit_node(v: &Value, indent: &str, first_inline: bool, out: &mut String) {
    let child = format!("{indent}  ");
    match v {
        Value::Object(map) => {
            for (n, (k, val)) in ordered_entries(map, &[]).into_iter().enumerate() {
                emit_entry(k, val, indent, n == 0 && first_inline, out);
            }
        }
        Value::Array(items) => {
            for (n, item) in items.iter().enumerate() {
                if !(n == 0 && first_inline) {
                    out.push_str(indent);
                }
                out.push('-');
                if is_collection(item) && !is_empty_collection(item) {
                    out.push(' ');
                    emit_node(item, &child, true, out);
                } else {
                    out.push(' ');
                    out.push_str(&leaf(item, &child));
                    out.push('\n');
                }
            }
        }
        _ => {}
    }
}

fn leaf(v: &Value, indent: &str) -> String {
    match v {
        Value::Array(_) => "[]".to_string(),
        Value::Object(_) => "{}".to_string(),
        _ => scalar(v, indent),
    }
}

fn emit_entry(key: &str, val: &Value, indent: &str, inline: bool, out: &mut String) {
    if !inline {
        out.push_str(indent);
    }
    out.push_str(&string_scalar(key, indent, true));
    out.push(':');
    let child = format!("{indent}  ");
    if is_collection(val) && !is_empty_collection(val) {
        out.push('\n');
        emit_node(val, &child, false, out);
    } else {
        out.push(' ');
        out.push_str(&leaf(val, &child));
        out.push('\n');
    }
}

/// `key_order` keys lead at the top level; everything else is alphabetical, so diffs stay small.
pub fn stringify_yaml(value: &Value, key_order: &[&str]) -> String {
    let mut out = String::new();
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (k, v) in ordered_entries(map, key_order) {
                emit_entry(k, v, "", false, &mut out);
            }
        }
        Value::Array(a) if !a.is_empty() => emit_node(value, "", false, &mut out),
        other => {
            out.push_str(&leaf(other, ""));
            out.push('\n');
        }
    }
    out
}

/// One scalar edit for [`edit_yaml`]: a path of mapping keys and the new string value.
pub struct YamlEdit<'a> {
    pub path: &'a [&'a str],
    pub value: &'a str,
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn is_blank_or_comment(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// The key of a `key:` line at `indent`, and what follows the colon.
fn split_key(line: &str, indent: usize) -> Option<(String, &str)> {
    let rest = line.get(indent..)?;
    let (key, after) = if let Some(q) = rest.strip_prefix('"') {
        let mut esc = false;
        let end = q.char_indices().find(|(_, c)| {
            let hit = *c == '"' && !esc;
            esc = *c == '\\' && !esc;
            hit
        })?;
        let raw = &rest[..end.0 + 2];
        let key: String = serde_json::from_str(raw).ok()?;
        (key, &rest[end.0 + 2..])
    } else if let Some(q) = rest.strip_prefix('\'') {
        let mut key = String::new();
        let mut it = q.char_indices().peekable();
        let mut close = None;
        while let Some((i, c)) = it.next() {
            if c == '\'' {
                if matches!(it.peek(), Some((_, '\''))) {
                    key.push('\'');
                    it.next();
                } else {
                    close = Some(i);
                    break;
                }
            } else {
                key.push(c);
            }
        }
        (key, &rest[close? + 2..])
    } else {
        let end = rest.find(':')?;
        (rest[..end].trim_end().to_string(), &rest[end..])
    };
    let after = after.strip_prefix(':')?;
    (after.is_empty() || after.starts_with(' ')).then_some((key, after))
}

fn unsupported(why: &str) -> Vec<Issue> {
    vec![Issue::new(
        "",
        format!("cannot edit this YAML in place: {why}"),
    )]
}

/// Splits what follows `key:` into (leading space, scalar text, trailing comment incl. space).
fn split_value(after: &str) -> Option<(&str, &str)> {
    let v = after.trim_start_matches(' ');
    if let Some(inner) = v.strip_prefix('"') {
        let mut esc = false;
        let end = inner.char_indices().find(|(_, c)| {
            let hit = *c == '"' && !esc;
            esc = *c == '\\' && !esc;
            hit
        })?;
        let n = end.0 + 2;
        Some((&v[..n], &v[n..]))
    } else if let Some(q) = v.strip_prefix('\'') {
        let mut i = 0;
        let b = q.as_bytes();
        while i < b.len() {
            if b[i] == b'\'' {
                if b.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                let n = i + 2;
                return Some((&v[..n], &v[n..]));
            }
            i += 1;
        }
        None
    } else {
        let end = v.find(" #").unwrap_or(v.len());
        let text = v[..end].trim_end();
        Some((text, &v[text.len()..]))
    }
}

/// Sets scalar values in a file a person may have edited, keeping its comments, key order and
/// quoting: an existing scalar keeps its quote style and only its value changes; a missing key is
/// appended at the end of its mapping (and missing parents are created). The TS version
/// round-trips through the `yaml` AST; this patches lines and so handles block mappings only
/// (flow mappings, block scalars, anchors and multi-line scalars on the edited path are refused).
pub fn edit_yaml(text: &str, edits: &[YamlEdit]) -> Res<String> {
    parse_yaml(text)?;
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    if !text.is_empty() && !matches!(parse_yaml(text)?, Value::Object(_) | Value::Null) {
        return Err(unsupported("the document is not a mapping"));
    }
    if text.contains('\r') {
        return Err(unsupported("CRLF line endings"));
    }
    for edit in edits {
        patch(&mut lines, edit)?;
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

fn patch(lines: &mut Vec<String>, edit: &YamlEdit) -> Res<()> {
    if edit.value.contains('\n') {
        return Err(unsupported("multi-line value"));
    }
    let (mut start, mut end, mut indent) = (0usize, lines.len(), 0usize);
    let depth = edit.path.len();
    for (d, key) in edit.path.iter().enumerate() {
        let last = d + 1 == depth;
        // Indent of this mapping: its first content line.
        if let Some(first) = lines[start..end].iter().find(|l| !is_blank_or_comment(l)) {
            indent = indent_of(first);
        }
        let found = (start..end).find(|&i| {
            !is_blank_or_comment(&lines[i])
                && indent_of(&lines[i]) == indent
                && split_key(&lines[i], indent).is_some_and(|(k, _)| k == *key)
        });
        match found {
            Some(i) => {
                let (_, after) = split_key(&lines[i], indent).expect("matched above");
                let child_end = (i + 1..end)
                    .find(|&j| !is_blank_or_comment(&lines[j]) && indent_of(&lines[j]) <= indent)
                    .unwrap_or(end);
                let has_children = (i + 1..child_end).any(|j| !is_blank_or_comment(&lines[j]));
                if last {
                    if has_children {
                        return Err(unsupported("the target is not a scalar"));
                    }
                    let kpart = lines[i][..lines[i].len() - after.len()].to_string();
                    let (old, comment) = if after.trim().is_empty() {
                        ("", "")
                    } else {
                        split_value(after).ok_or_else(|| unsupported("multi-line scalar"))?
                    };
                    if old.starts_with(['|', '>', '[', '{', '&', '*', '!']) {
                        return Err(unsupported("block, flow or anchored value"));
                    }
                    let new = if old.starts_with('"') {
                        double_quoted(edit.value, "", false)
                    } else if old.starts_with('\'') {
                        single_quoted(edit.value, "", false)
                    } else {
                        string_scalar(edit.value, "", false)
                    };
                    let comment = comment.to_string();
                    lines[i] = format!("{kpart} {new}{comment}");
                    return Ok(());
                }
                if !has_children {
                    return Err(unsupported("the parent is not a block mapping"));
                }
                start = i + 1;
                end = child_end;
                indent = 0;
            }
            None => {
                // Append the rest of the path at the end of this mapping's content.
                let at = (start..end)
                    .rev()
                    .find(|&j| !is_blank_or_comment(&lines[j]))
                    .map_or(start, |j| j + 1);
                let base = if d == 0 { 0 } else { indent };
                let mut add = Vec::new();
                for (n, k) in edit.path[d..].iter().enumerate() {
                    let pad = " ".repeat(base + 2 * n);
                    let key_text = string_scalar(k, "", true);
                    if d + n + 1 == depth {
                        add.push(format!(
                            "{pad}{key_text}: {}",
                            string_scalar(edit.value, "", false)
                        ));
                    } else {
                        add.push(format!("{pad}{key_text}:"));
                    }
                }
                lines.splice(at..at, add);
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// `[value, expected]` pairs produced by `yaml@2.8.1` `stringify(..., { version: '1.2',
    /// schema: 'core', lineWidth: 0 })` over a corpus of awkward strings (a wider run of 1201
    /// cases, in map, nested map, list and key positions, matched exactly).
    const GOLDEN: &str = r####"[
[{"k":""},"k: \"\"\n"],
[{"a":{"b":""}},"a:\n  b: \"\"\n"],
[{"l":[""]},"l:\n  - \"\"\n"],
[{"l":[{"x":"","y":1}]},"l:\n  - x: \"\"\n    y: 1\n"],
[{"":1},"\"\": 1\n"],
[{"k":"19"},"k: \"19\"\n"],
[{"a":{"b":"19"}},"a:\n  b: \"19\"\n"],
[{"l":["19"]},"l:\n  - \"19\"\n"],
[{"l":[{"x":"19","y":1}]},"l:\n  - x: \"19\"\n    y: 1\n"],
[{"k":"7.5"},"k: \"7.5\"\n"],
[{"a":{"b":"7.5"}},"a:\n  b: \"7.5\"\n"],
[{"l":["7.5"]},"l:\n  - \"7.5\"\n"],
[{"l":[{"x":"7.5","y":1}]},"l:\n  - x: \"7.5\"\n    y: 1\n"],
[{"k":".5"},"k: \".5\"\n"],
[{"a":{"b":".5"}},"a:\n  b: \".5\"\n"],
[{"l":[".5"]},"l:\n  - \".5\"\n"],
[{"l":[{"x":".5","y":1}]},"l:\n  - x: \".5\"\n    y: 1\n"],
[{"k":"0x1F"},"k: \"0x1F\"\n"],
[{"a":{"b":"0x1F"}},"a:\n  b: \"0x1F\"\n"],
[{"l":["0x1F"]},"l:\n  - \"0x1F\"\n"],
[{"l":[{"x":"0x1F","y":1}]},"l:\n  - x: \"0x1F\"\n    y: 1\n"],
[{"k":"true"},"k: \"true\"\n"],
[{"a":{"b":"true"}},"a:\n  b: \"true\"\n"],
[{"l":["true"]},"l:\n  - \"true\"\n"],
[{"l":[{"x":"true","y":1}]},"l:\n  - x: \"true\"\n    y: 1\n"],
[{"k":"null"},"k: \"null\"\n"],
[{"a":{"b":"null"}},"a:\n  b: \"null\"\n"],
[{"l":["null"]},"l:\n  - \"null\"\n"],
[{"l":[{"x":"null","y":1}]},"l:\n  - x: \"null\"\n    y: 1\n"],
[{"k":"~"},"k: \"~\"\n"],
[{"a":{"b":"~"}},"a:\n  b: \"~\"\n"],
[{"l":["~"]},"l:\n  - \"~\"\n"],
[{"l":[{"x":"~","y":1}]},"l:\n  - x: \"~\"\n    y: 1\n"],
[{"k":"2026-11-03T09:00:00.000Z"},"k: 2026-11-03T09:00:00.000Z\n"],
[{"a":{"b":"2026-11-03T09:00:00.000Z"}},"a:\n  b: 2026-11-03T09:00:00.000Z\n"],
[{"l":["2026-11-03T09:00:00.000Z"]},"l:\n  - 2026-11-03T09:00:00.000Z\n"],
[{"l":[{"x":"2026-11-03T09:00:00.000Z","y":1}]},"l:\n  - x: 2026-11-03T09:00:00.000Z\n    y: 1\n"],
[{"k":"a: b"},"k: \"a: b\"\n"],
[{"a":{"b":"a: b"}},"a:\n  b: \"a: b\"\n"],
[{"l":["a: b"]},"l:\n  - \"a: b\"\n"],
[{"l":[{"x":"a: b","y":1}]},"l:\n  - x: \"a: b\"\n    y: 1\n"],
[{"a: b":1},"\"a: b\": 1\n"],
[{"k":"- a"},"k: \"- a\"\n"],
[{"a":{"b":"- a"}},"a:\n  b: \"- a\"\n"],
[{"l":["- a"]},"l:\n  - \"- a\"\n"],
[{"l":[{"x":"- a","y":1}]},"l:\n  - x: \"- a\"\n    y: 1\n"],
[{"k":"#a"},"k: \"#a\"\n"],
[{"a":{"b":"#a"}},"a:\n  b: \"#a\"\n"],
[{"l":["#a"]},"l:\n  - \"#a\"\n"],
[{"l":[{"x":"#a","y":1}]},"l:\n  - x: \"#a\"\n    y: 1\n"],
[{"k":"a #b"},"k: \"a #b\"\n"],
[{"a":{"b":"a #b"}},"a:\n  b: \"a #b\"\n"],
[{"l":["a #b"]},"l:\n  - \"a #b\"\n"],
[{"l":[{"x":"a #b","y":1}]},"l:\n  - x: \"a #b\"\n    y: 1\n"],
[{"k":"[a]"},"k: \"[a]\"\n"],
[{"a":{"b":"[a]"}},"a:\n  b: \"[a]\"\n"],
[{"l":["[a]"]},"l:\n  - \"[a]\"\n"],
[{"l":[{"x":"[a]","y":1}]},"l:\n  - x: \"[a]\"\n    y: 1\n"],
[{"k":"\"a"},"k: '\"a'\n"],
[{"a":{"b":"\"a"}},"a:\n  b: '\"a'\n"],
[{"l":["\"a"]},"l:\n  - '\"a'\n"],
[{"l":[{"x":"\"a","y":1}]},"l:\n  - x: '\"a'\n    y: 1\n"],
[{"k":"a\"b"},"k: a\"b\n"],
[{"a":{"b":"a\"b"}},"a:\n  b: a\"b\n"],
[{"l":["a\"b"]},"l:\n  - a\"b\n"],
[{"l":[{"x":"a\"b","y":1}]},"l:\n  - x: a\"b\n    y: 1\n"],
[{"k":"a'b"},"k: a'b\n"],
[{"a":{"b":"a'b"}},"a:\n  b: a'b\n"],
[{"l":["a'b"]},"l:\n  - a'b\n"],
[{"l":[{"x":"a'b","y":1}]},"l:\n  - x: a'b\n    y: 1\n"],
[{"k":" a"},"k: \" a\"\n"],
[{"a":{"b":" a"}},"a:\n  b: \" a\"\n"],
[{"l":[" a"]},"l:\n  - \" a\"\n"],
[{"l":[{"x":" a","y":1}]},"l:\n  - x: \" a\"\n    y: 1\n"],
[{"k":"a "},"k: \"a \"\n"],
[{"a":{"b":"a "}},"a:\n  b: \"a \"\n"],
[{"l":["a "]},"l:\n  - \"a \"\n"],
[{"l":[{"x":"a ","y":1}]},"l:\n  - x: \"a \"\n    y: 1\n"],
[{"k":"a\nb"},"k: |-\n  a\n  b\n"],
[{"a":{"b":"a\nb"}},"a:\n  b: |-\n    a\n    b\n"],
[{"l":["a\nb"]},"l:\n  - |-\n    a\n    b\n"],
[{"l":[{"x":"a\nb","y":1}]},"l:\n  - x: |-\n      a\n      b\n    y: 1\n"],
[{"k":"a\nb\n"},"k: |\n  a\n  b\n"],
[{"a":{"b":"a\nb\n"}},"a:\n  b: |\n    a\n    b\n"],
[{"l":["a\nb\n"]},"l:\n  - |\n    a\n    b\n"],
[{"l":[{"x":"a\nb\n","y":1}]},"l:\n  - x: |\n      a\n      b\n    y: 1\n"],
[{"k":"a\n\n"},"k: |+\n  a\n\n"],
[{"a":{"b":"a\n\n"}},"a:\n  b: |+\n    a\n\n"],
[{"l":["a\n\n"]},"l:\n  - |+\n    a\n\n"],
[{"l":[{"x":"a\n\n","y":1}]},"l:\n  - x: |+\n      a\n\n    y: 1\n"],
[{"k":"\na"},"k: |-\n  \n  a\n"],
[{"a":{"b":"\na"}},"a:\n  b: |-\n    \n    a\n"],
[{"l":["\na"]},"l:\n  - |-\n    \n    a\n"],
[{"l":[{"x":"\na","y":1}]},"l:\n  - x: |-\n      \n      a\n    y: 1\n"],
[{"k":"a\n b"},"k: |-\n  a\n   b\n"],
[{"a":{"b":"a\n b"}},"a:\n  b: |-\n    a\n     b\n"],
[{"l":["a\n b"]},"l:\n  - |-\n    a\n     b\n"],
[{"l":[{"x":"a\n b","y":1}]},"l:\n  - x: |-\n      a\n       b\n    y: 1\n"],
[{"k":"a\nb\n  "},"k: \"a\\nb\\n  \"\n"],
[{"a":{"b":"a\nb\n  "}},"a:\n  b: \"a\\nb\\n  \"\n"],
[{"l":["a\nb\n  "]},"l:\n  - \"a\\nb\\n  \"\n"],
[{"l":[{"x":"a\nb\n  ","y":1}]},"l:\n  - x: \"a\\nb\\n  \"\n    y: 1\n"],
[{"k":"x\ny\n\n\n"},"k: |+\n  x\n  y\n\n\n"],
[{"a":{"b":"x\ny\n\n\n"}},"a:\n  b: |+\n    x\n    y\n\n\n"],
[{"l":["x\ny\n\n\n"]},"l:\n  - |+\n    x\n    y\n\n\n"],
[{"l":[{"x":"x\ny\n\n\n","y":1}]},"l:\n  - x: |+\n      x\n      y\n\n\n    y: 1\n"],
[{"k":"---"},"k: ---\n"],
[{"a":{"b":"---"}},"a:\n  b: ---\n"],
[{"l":["---"]},"l:\n  - ---\n"],
[{"l":[{"x":"---","y":1}]},"l:\n  - x: ---\n    y: 1\n"],
[{"---":1},"\"---\": 1\n"],
[{"a":{"---":1}},"a:\n  ---: 1\n"],
[{"k":"a\u0000b"},"k: \"a\\0b\"\n"],
[{"a":{"b":"a\u0000b"}},"a:\n  b: \"a\\0b\"\n"],
[{"l":["a\u0000b"]},"l:\n  - \"a\\0b\"\n"],
[{"l":[{"x":"a\u0000b","y":1}]},"l:\n  - x: \"a\\0b\"\n    y: 1\n"],
[{"k":"ab"},"k: \"ab\"\n"],
[{"a":{"b":"ab"}},"a:\n  b: \"ab\"\n"],
[{"l":["ab"]},"l:\n  - \"ab\"\n"],
[{"l":[{"x":"ab","y":1}]},"l:\n  - x: \"ab\"\n    y: 1\n"],
[{"k":"é"},"k: é\n"],
[{"a":{"b":"é"}},"a:\n  b: é\n"],
[{"l":["é"]},"l:\n  - é\n"],
[{"l":[{"x":"é","y":1}]},"l:\n  - x: é\n    y: 1\n"],
[{"k":"a\tb"},"k: a\tb\n"],
[{"a":{"b":"a\tb"}},"a:\n  b: a\tb\n"],
[{"l":["a\tb"]},"l:\n  - a\tb\n"],
[{"l":[{"x":"a\tb","y":1}]},"l:\n  - x: a\tb\n    y: 1\n"],
[{"k":"a \"quoted\" b"},"k: a \"quoted\" b\n"],
[{"a":{"b":"a \"quoted\" b"}},"a:\n  b: a \"quoted\" b\n"],
[{"l":["a \"quoted\" b"]},"l:\n  - a \"quoted\" b\n"],
[{"l":[{"x":"a \"quoted\" b","y":1}]},"l:\n  - x: a \"quoted\" b\n    y: 1\n"],
[{"k":"x\u0000\ny and a long enough tail to pass forty"},"k: \"x\\0\n\n  y and a long enough tail to pass forty\"\n"],
[{"a":{"b":"x\u0000\ny and a long enough tail to pass forty"}},"a:\n  b: \"x\\0\n\n    y and a long enough tail to pass forty\"\n"],
[{"l":["x\u0000\ny and a long enough tail to pass forty"]},"l:\n  - \"x\\0\n\n    y and a long enough tail to pass forty\"\n"],
[{"l":[{"x":"x\u0000\ny and a long enough tail to pass forty","y":1}]},"l:\n  - x: \"x\\0\n\n      y and a long enough tail to pass forty\"\n    y: 1\n"],
[{"k":"key: value\nother: x"},"k: |-\n  key: value\n  other: x\n"],
[{"a":{"b":"key: value\nother: x"}},"a:\n  b: |-\n    key: value\n    other: x\n"],
[{"l":["key: value\nother: x"]},"l:\n  - |-\n    key: value\n    other: x\n"],
[{"l":[{"x":"key: value\nother: x","y":1}]},"l:\n  - x: |-\n      key: value\n      other: x\n    y: 1\n"],
[{"a":null,"b":true,"c":false,"d":5,"e":-3,"f":1.5,"g":[],"h":{},"i":[[]],"j":[{}]},"a: null\nb: true\nc: false\nd: 5\ne: -3\nf: 1.5\ng: []\nh: {}\ni:\n  - []\nj:\n  - {}\n"],
[{"a":[{}],"b":[[1,2],[3]],"c":{"d":{}}},"a:\n  - {}\nb:\n  - - 1\n    - 2\n  - - 3\nc:\n  d: {}\n"]
]"####;

    #[test]
    fn rejects_duplicate_keys_with_a_line() {
        let issues = parse_yaml("a: 1\na: 2\n").unwrap_err();
        assert_eq!(issues[0].line, Some(2), "{issues:?}");
    }

    #[test]
    fn reports_syntax_errors_with_a_line() {
        let issues = parse_yaml("a: 1\nb: [1, 2\n").unwrap_err();
        assert!(issues[0].line.unwrap_or(0) > 0, "{issues:?}");
    }

    #[test]
    fn keeps_dates_and_no_as_strings() {
        assert_eq!(
            parse_yaml("d: 2026-10-26\nno: no\n"),
            Ok(json!({"d": "2026-10-26", "no": "no"}))
        );
    }

    #[test]
    fn strips_a_bom() {
        assert_eq!(parse_yaml("\u{feff}a: 1\n"), Ok(json!({"a": 1})));
    }

    #[test]
    fn reads_whole_floats_as_integers_like_js() {
        assert_eq!(
            parse_yaml("a: 2.0\nb: 1e3\nc: 7.5\n"),
            Ok(json!({"a": 2, "b": 1000, "c": 7.5}))
        );
    }

    #[test]
    fn puts_key_order_first_then_the_rest_alphabetically() {
        assert_eq!(
            stringify_yaml(&json!({"b": 1, "a": "x", "number": "RE-1"}), &["number"]),
            "number: RE-1\na: x\nb: 1\n"
        );
    }

    #[test]
    fn sorts_nested_objects_including_inside_lists() {
        assert_eq!(
            stringify_yaml(
                &json!({"l": [{"z": 1, "a": 2}], "n": {"y": 1, "x": 2}}),
                &[]
            ),
            "l:\n  - a: 2\n    z: 1\nn:\n  x: 2\n  y: 1\n"
        );
    }

    #[test]
    fn quotes_strings_that_would_reparse_as_another_type() {
        let value = json!({"v": "19", "d": "2026-01-01", "t": "true", "n": "null", "f": "7.5"});
        let text = stringify_yaml(&value, &[]);
        assert!(text.contains("v: \"19\""), "{text}");
        assert_eq!(parse_yaml(&text), Ok(value));
    }

    #[test]
    fn uses_lf_and_ends_with_a_newline() {
        let text = stringify_yaml(&json!({"a": "x\ny"}), &[]);
        assert!(!text.contains('\r'));
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn matches_the_yaml_package_on_awkward_strings() {
        let cases: Vec<(Value, String)> = serde_json::from_str(GOLDEN).unwrap();
        let bad: Vec<_> = cases
            .iter()
            .filter_map(|(value, want)| {
                let got = stringify_yaml(value, &[]);
                (got != *want).then(|| format!("{value}\nwant {want:?}\ngot  {got:?}"))
            })
            .collect();
        assert!(
            bad.is_empty(),
            "{} of {} differ:\n{}",
            bad.len(),
            cases.len(),
            bad.join("\n\n")
        );
    }

    fn edit(text: &str, path: &[&str], value: &str) -> Res<String> {
        edit_yaml(text, &[YamlEdit { path, value }])
    }

    #[test]
    fn edit_keeps_comments_quotes_and_order() {
        let text = "# head\nname: Acme # c\nstage: active # since 2025\nq: \"x\" # k\ns: 'a'\nn:\n  a: 1\n";
        assert_eq!(
            edit(text, &["stage"], "past").unwrap(),
            text.replace("stage: active #", "stage: past #")
        );
        assert_eq!(
            edit(text, &["q"], "y").unwrap(),
            text.replace("\"x\"", "\"y\"")
        );
        assert_eq!(edit(text, &["s"], "b").unwrap(), text.replace("'a'", "'b'"));
        assert_eq!(
            edit(text, &["n", "a"], "2").unwrap(),
            text.replace("a: 1", "a: \"2\"")
        );
    }

    #[test]
    fn edit_nested_and_missing_keys() {
        let text = "slug: w\nretainer:\n  amount: 5\n  next_date: 2026-10-01\nz: 1\n";
        assert_eq!(
            edit(text, &["retainer", "next_date"], "2026-11-01").unwrap(),
            text.replace("2026-10-01", "2026-11-01")
        );
        assert_eq!(
            edit(text, &["retainer", "note"], "hi").unwrap(),
            "slug: w\nretainer:\n  amount: 5\n  next_date: 2026-10-01\n  note: hi\nz: 1\n"
        );
        assert_eq!(
            edit(text, &["x", "y"], "1").unwrap(),
            format!("{text}x:\n  y: \"1\"\n")
        );
        assert_eq!(edit("a: 1", &["b"], "v").unwrap(), "a: 1\nb: v\n");
    }

    #[test]
    fn edit_refuses_broken_or_unsupported_files() {
        assert!(edit("name: [", &["stage"], "past").is_err());
        assert!(edit("a:\n  b: 1\n", &["a"], "x").is_err());
    }
}
