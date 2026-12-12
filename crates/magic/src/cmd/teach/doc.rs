//! Doc schema 1: parse and lint (caps, charset, names, `TODO`, undeclared vars). Pure.

use std::borrow::Cow;

use anyhow::{Result, anyhow, bail};

use super::types::{Doc, Issue, Kind, RESERVED, VarKind};

/// The string rule shared by docs and overlays: single line, ≤ 300 bytes, no control, bidi or
/// zero-width characters. `None` = fine, else the reason (never the value).
pub fn string_problem(s: &str) -> Option<Cow<'static, str>> {
    if s.len() > MAX_STRING {
        return Some(Cow::Owned(format!("longer than {MAX_STRING} bytes")));
    }
    if s.contains('\n') || s.contains('\r') {
        return Some(Cow::Borrowed("not a single line"));
    }
    for c in s.chars() {
        if c.is_control() {
            return Some(Cow::Borrowed("control character"));
        }
        if matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
        {
            return Some(Cow::Borrowed("bidi control character"));
        }
        if matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}') {
            return Some(Cow::Borrowed("zero-width character"));
        }
    }
    None
}

/// Deserialize a doc; `schema > 1` = error "update magic". Does not lint.
pub fn parse(text: &str) -> Result<Doc> {
    let table: toml::Table = toml::from_str(text).map_err(|e| anyhow!("invalid TOML: {e}"))?;
    if let Some(toml::Value::Integer(n)) = table.get("schema")
        && *n > 1
    {
        bail!("schema {n} is newer than this magic reads (1): update magic");
    }
    if let Some(toml::Value::Array(vars)) = table.get("var") {
        for (i, v) in vars.iter().enumerate() {
            match v.get("kind") {
                None => {}
                Some(toml::Value::String(s)) if s == "string" || s == "list" => {}
                Some(_) => bail!("var[{i}].kind: must be \"string\" or \"list\""),
            }
        }
    }
    toml::from_str(text).map_err(|e| anyhow!("invalid doc: {e}"))
}

pub const MAX_BYTES: usize = 12 * 1024;
/// Longest string value (bytes), see [`string_problem`].
pub const MAX_STRING: usize = 300;
pub const METHODS: [&str; 6] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"];
/// Most `[[var]]` entries that may be `kind = "list"`.
pub const MAX_LIST_VARS: usize = 4;

pub const TOP_KEYS: [&str; 14] = [
    "schema",
    "name",
    "kind",
    "summary",
    "doc_version",
    "tool_version",
    "var",
    "auth",
    "task",
    "gotcha",
    "output",
    "command",
    "api",
    "endpoint",
];

/// Known keys of the sub-tables (`[auth]`, `[output]`, `[api]`) and the arrays of tables.
pub const SUB_KEYS: [(&str, &[&str]); 8] = [
    ("auth", &["steps", "check"]),
    ("output", &["json_flag", "errors", "paging"]),
    ("api", &["base_url", "auth", "token_var"]),
    (
        "var",
        &[
            "name",
            "description",
            "example",
            "default",
            "secret",
            "kind",
        ],
    ),
    ("task", &["title", "run", "parse"]),
    ("gotcha", &["text"]),
    ("command", &["name", "summary"]),
    ("endpoint", &["method", "path", "summary"]),
];

/// `(what, max)` entry caps enforced by [`lint`].
pub const CAPS: [(&str, usize); 7] = [
    ("var", 12),
    ("list var", MAX_LIST_VARS),
    ("task", 15),
    ("gotcha", 10),
    ("auth.steps", 6),
    ("command", 40),
    ("endpoint", 40),
];

/// `[a-z0-9][a-z0-9-]{0,39}`
pub fn valid_doc_name(s: &str) -> bool {
    let mut cs = s.chars();
    let ok0 = matches!(cs.next(), Some('a'..='z' | '0'..='9'));
    ok0 && s.len() <= 40 && cs.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-'))
}

/// `[a-z][a-z0-9_]{0,31}`
pub fn valid_var_name(s: &str) -> bool {
    let mut cs = s.chars();
    let ok0 = matches!(cs.next(), Some('a'..='z'));
    ok0 && s.len() <= 32 && cs.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'))
}

/// Names inside `{{...}}` in `s`, in order.
pub fn placeholders(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(a) = rest.find("{{") {
        let after = &rest[a + 2..];
        match after.find("}}") {
            Some(b) => {
                out.push(&after[..b]);
                rest = &after[b + 2..];
            }
            None => break,
        }
    }
    out
}

fn unknown_keys(t: &toml::Table, known: &[&str], path: &str, out: &mut Vec<Issue>) {
    for k in t.keys() {
        if !known.contains(&k.as_str()) {
            let p = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            out.push(Issue::warning(format!("{p}: unknown key")));
        }
    }
}

fn unknown_walk(t: &toml::Table) -> Vec<Issue> {
    let mut out = Vec::new();
    unknown_keys(t, &TOP_KEYS, "", &mut out);
    for (name, known) in SUB_KEYS {
        match t.get(name) {
            Some(toml::Value::Table(s)) => unknown_keys(s, known, name, &mut out),
            Some(toml::Value::Array(a)) => {
                for (i, e) in a.iter().enumerate() {
                    if let Some(e) = e.as_table() {
                        unknown_keys(e, known, &format!("{name}[{i}]"), &mut out);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Every string value of the doc with its key path.
fn strings(d: &Doc) -> Vec<(String, &str)> {
    let mut v: Vec<(String, &str)> = vec![("name".into(), &d.name), ("summary".into(), &d.summary)];
    if let Some(t) = &d.tool_version {
        v.push(("tool_version".into(), t));
    }
    for (i, x) in d.vars.iter().enumerate() {
        v.push((format!("var[{i}].name"), &x.name));
        v.push((format!("var[{i}].description"), &x.description));
        if let Some(s) = &x.example {
            v.push((format!("var[{i}].example"), s));
        }
        if let Some(s) = &x.default {
            v.push((format!("var[{i}].default"), s));
        }
    }
    if let Some(a) = &d.auth {
        for (i, s) in a.steps.iter().enumerate() {
            v.push((format!("auth.steps[{i}]"), s));
        }
        if let Some(s) = &a.check {
            v.push(("auth.check".into(), s));
        }
    }
    for (i, t) in d.tasks.iter().enumerate() {
        v.push((format!("task[{i}].title"), &t.title));
        v.push((format!("task[{i}].run"), &t.run));
        if let Some(s) = &t.parse {
            v.push((format!("task[{i}].parse"), s));
        }
    }
    for (i, g) in d.gotchas.iter().enumerate() {
        v.push((format!("gotcha[{i}].text"), &g.text));
    }
    if let Some(o) = &d.output {
        for (k, s) in [
            ("json_flag", &o.json_flag),
            ("errors", &o.errors),
            ("paging", &o.paging),
        ] {
            if let Some(s) = s {
                v.push((format!("output.{k}"), s));
            }
        }
    }
    for (i, c) in d.commands.iter().enumerate() {
        v.push((format!("command[{i}].name"), &c.name));
        v.push((format!("command[{i}].summary"), &c.summary));
    }
    if let Some(a) = &d.api {
        v.push(("api.base_url".into(), &a.base_url));
        v.push(("api.auth".into(), &a.auth));
        v.push(("api.token_var".into(), &a.token_var));
    }
    for (i, e) in d.endpoints.iter().enumerate() {
        v.push((format!("endpoint[{i}].method"), &e.method));
        v.push((format!("endpoint[{i}].path"), &e.path));
        v.push((format!("endpoint[{i}].summary"), &e.summary));
    }
    v
}

fn cap(out: &mut Vec<Issue>, what: &str, n: usize) {
    let max = CAPS
        .iter()
        .find(|(w, _)| *w == what)
        .map_or(usize::MAX, |c| c.1);
    if n > max {
        out.push(Issue::error(format!("{what}: {n} entries, at most {max}")));
    }
}

/// Every rule of the plan's "Data formats" table; `stem` = the file stem the name must equal.
pub fn lint(text: &str, stem: &str) -> Vec<Issue> {
    let mut out = Vec::new();
    if text.len() > MAX_BYTES {
        out.push(Issue::error(format!(
            "file: {} bytes, larger than {} KiB",
            text.len(),
            MAX_BYTES / 1024
        )));
    }
    let d = match parse(text) {
        Ok(d) => d,
        Err(e) => {
            out.push(Issue::error(e.to_string().replace(['\n', '\r'], " ")));
            return out;
        }
    };
    if let Ok(t) = toml::from_str::<toml::Table>(text) {
        out.extend(unknown_walk(&t));
    }

    if !valid_doc_name(&d.name) {
        out.push(Issue::error("name: must match [a-z0-9][a-z0-9-]{0,39}"));
    } else if RESERVED.contains(&d.name.as_str()) {
        out.push(Issue::error(format!("name: reserved name `{}`", d.name)));
    }
    if d.name != stem {
        out.push(Issue::error("name: must equal the file stem"));
    }
    if d.doc_version < 1 {
        out.push(Issue::error("doc_version: must be at least 1"));
    }
    if d.schema < 1 {
        out.push(Issue::error("schema: must be 1"));
    }

    // vars
    cap(&mut out, "var", d.vars.len());
    let mut seen: Vec<&str> = Vec::new();
    for (i, v) in d.vars.iter().enumerate() {
        if !valid_var_name(&v.name) {
            out.push(Issue::error(format!(
                "var[{i}].name: must match [a-z][a-z0-9_]{{0,31}}"
            )));
        }
        if seen.contains(&v.name.as_str()) {
            out.push(Issue::error(format!("var[{i}].name: duplicate name")));
        }
        seen.push(&v.name);
        if let Some(dv) = &v.default
            && !super::overlay::plain_ok(dv)
        {
            out.push(Issue::error(format!(
                "var[{i}].default: must match {}",
                super::overlay::PLAIN_CHARSET
            )));
        }
        if v.secret && v.default.is_some() {
            out.push(Issue::error(format!(
                "var[{i}].default: a secret var must not have a default"
            )));
        }
        if v.kind == VarKind::List {
            if v.secret {
                out.push(Issue::error(format!(
                    "var[{i}].secret: a list var must not be secret"
                )));
            }
            if v.default.is_some() {
                out.push(Issue::error(format!(
                    "var[{i}].default: a list var must not have a default"
                )));
            }
        }
    }
    cap(
        &mut out,
        "list var",
        d.vars.iter().filter(|v| v.kind == VarKind::List).count(),
    );

    // counts
    cap(&mut out, "task", d.tasks.len());
    cap(&mut out, "gotcha", d.gotchas.len());
    if let Some(a) = &d.auth {
        cap(&mut out, "auth.steps", a.steps.len());
    }

    // kind-specific sections
    match d.kind {
        Kind::Cli => {
            cap(&mut out, "command", d.commands.len());
            if d.api.is_some() {
                out.push(Issue::error("api: not allowed for kind cli"));
            }
            if !d.endpoints.is_empty() {
                out.push(Issue::error("endpoint: not allowed for kind cli"));
            }
        }
        Kind::Api => {
            if !d.commands.is_empty() {
                out.push(Issue::error("command: not allowed for kind api"));
            }
            cap(&mut out, "endpoint", d.endpoints.len());
            match &d.api {
                None => out.push(Issue::error("api: required for kind api")),
                Some(a) => {
                    if !a.base_url.starts_with("https://") {
                        out.push(Issue::error("api.base_url: must start with https://"));
                    }
                    // Rendered inside a double-quoted shell string in a code span.
                    if a.base_url
                        .chars()
                        .any(|c| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '$' | '\\'))
                    {
                        out.push(Issue::error(
                            "api.base_url: must not contain whitespace, quotes, backticks, $ or \\",
                        ));
                    }
                    let ok_auth = a.auth == "bearer"
                        || a.auth == "basic"
                        || a.auth.strip_prefix("header:").is_some_and(|n| {
                            !n.is_empty()
                                && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        });
                    if !ok_auth {
                        out.push(Issue::error(
                            "api.auth: must be bearer, basic or header:<Name> (Name: [A-Za-z0-9-])",
                        ));
                    }
                    if !d.vars.iter().any(|v| v.name == a.token_var && v.secret) {
                        out.push(Issue::error("api.token_var: must name a secret var"));
                    }
                }
            }
            for (i, e) in d.endpoints.iter().enumerate() {
                if !METHODS.contains(&e.method.as_str()) {
                    out.push(Issue::error(format!(
                        "endpoint[{i}].method: must be one of {}",
                        METHODS.join(" ")
                    )));
                }
                if !e.path.starts_with('/') {
                    out.push(Issue::error(format!(
                        "endpoint[{i}].path: must start with /"
                    )));
                }
            }
        }
    }

    // strings
    for (key, s) in strings(&d) {
        if let Some(why) = string_problem(s) {
            out.push(Issue::error(format!("{key}: {why}")));
        }
        if s.contains("TODO") {
            out.push(Issue::error(format!("{key}: contains TODO")));
        }
        let substituted = key.starts_with("auth.steps[")
            || key == "auth.check"
            || key == "api.base_url"
            || (key.starts_with("gotcha[") && key.ends_with("].text"))
            || (key.starts_with("task[") && (key.ends_with("].run") || key.ends_with("].parse")));
        for n in placeholders(s) {
            if !d.vars.iter().any(|v| v.name == n) {
                out.push(Issue::error(format!(
                    "{key}: undeclared variable `{{{{{n}}}}}`"
                )));
            } else if d
                .vars
                .iter()
                .any(|v| v.name == n && v.kind == VarKind::List)
            {
                out.push(Issue::error(format!(
                    "{key}: `{{{{{n}}}}}` is a list var and is never substituted"
                )));
            } else if !substituted {
                out.push(Issue::warning(format!(
                    "{key}: `{{{{{n}}}}}` is not substituted in this field"
                )));
            }
        }
        let code = key.starts_with("auth.steps[")
            || key == "auth.check"
            || key == "output.json_flag"
            || (key.starts_with("task[") && (key.ends_with("].run") || key.ends_with("].parse")));
        if code && s.contains('`') {
            out.push(Issue::error(format!("{key}: contains a backtick")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_rule() {
        assert_eq!(string_problem("ok `x` {{y}}"), None);
        assert!(string_problem(&"a".repeat(301)).is_some());
        assert_eq!(string_problem(&"a".repeat(300)), None);
        assert!(string_problem("a\nb").is_some());
        assert!(string_problem("a\tb").is_some());
        assert!(string_problem("a\u{202E}b").is_some());
        assert!(string_problem("a\u{200B}b").is_some());
    }

    use super::super::types::Level;

    const OK: &str = include_str!("../../../tests/fixtures/teach/docs/auth0.toml");

    fn errs(text: &str, stem: &str) -> Vec<String> {
        lint(text, stem)
            .into_iter()
            .filter(|i| i.level == Level::Error)
            .map(|i| i.msg)
            .collect()
    }

    fn has(text: &str, stem: &str, needle: &str) -> bool {
        errs(text, stem).iter().any(|m| m.contains(needle))
    }

    #[test]
    fn fixture_clean_and_parses() {
        assert_eq!(lint(OK, "auth0"), vec![]);
        assert_eq!(parse(OK).unwrap().name, "auth0");
    }

    macro_rules! bad {
        ($file:literal) => {
            include_str!(concat!(
                "../../../tests/fixtures/teach/bad/",
                $file,
                ".toml"
            ))
        };
    }

    #[test]
    fn bad_fixtures() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (bad!("name_bad"), "Demo", "name: must match", "name"),
            (bad!("name_reserved"), "list", "reserved name", "reserved"),
            (bad!("name_stem"), "other", "file stem", "stem"),
            (bad!("kind_unknown"), "demo", "kind", "kind"),
            (
                bad!("doc_version_zero"),
                "demo",
                "doc_version: must be at least 1",
                "dv",
            ),
            (
                bad!("var_name_bad"),
                "demo",
                "var[0].name: must match",
                "vn",
            ),
            (
                bad!("var_duplicate"),
                "demo",
                "var[1].name: duplicate",
                "vd",
            ),
            (bad!("var_secret_default"), "demo", "var[0].default", "sd"),
            (
                bad!("undeclared_var"),
                "demo",
                "task[0].run: undeclared variable",
                "uv",
            ),
            (
                bad!("todo"),
                "demo",
                "gotcha[0].text: contains TODO",
                "todo",
            ),
            (
                bad!("backtick_auth_steps"),
                "demo",
                "auth.steps[0]: contains a backtick",
                "b1",
            ),
            (
                bad!("backtick_auth_check"),
                "demo",
                "auth.check: contains a backtick",
                "b2",
            ),
            (
                bad!("backtick_task_run"),
                "demo",
                "task[2].run: contains a backtick",
                "b3",
            ),
            (
                bad!("backtick_task_parse"),
                "demo",
                "task[0].parse: contains a backtick",
                "b4",
            ),
            (
                bad!("backtick_json_flag"),
                "demo",
                "output.json_flag: contains a backtick",
                "b5",
            ),
            (
                bad!("string_newline"),
                "demo",
                "gotcha[0].text: not a single line",
                "nl",
            ),
            (
                bad!("string_control"),
                "demo",
                "gotcha[0].text: control character",
                "cc",
            ),
            (bad!("api_missing"), "demo", "api: required", "am"),
            (
                bad!("base_url_http"),
                "demo",
                "api.base_url: must start with https://",
                "bu",
            ),
            (
                bad!("base_url_quote"),
                "demo",
                "api.base_url: must not contain",
                "bq",
            ),
            (
                bad!("var_default_charset"),
                "demo",
                "var[0].default: must match",
                "dc",
            ),
            (bad!("api_auth_bad"), "demo", "api.auth", "aa"),
            (bad!("token_var_not_secret"), "demo", "api.token_var", "tv"),
            (bad!("endpoint_method"), "demo", "endpoint[0].method", "em"),
            (bad!("endpoint_path"), "demo", "endpoint[0].path", "ep"),
            (
                bad!("wrong_kind_command_on_api"),
                "demo",
                "command: not allowed for kind api",
                "wk1",
            ),
            (
                bad!("wrong_kind_api_on_cli"),
                "demo",
                "api: not allowed for kind cli",
                "wk2",
            ),
            (
                bad!("wrong_kind_endpoint_on_cli"),
                "demo",
                "endpoint: not allowed for kind cli",
                "wk3",
            ),
        ];
        for (text, stem, needle, id) in cases {
            assert!(has(text, stem, needle), "{id}: {:?}", lint(text, stem));
        }
    }

    #[test]
    fn unknown_keys_warn_only() {
        let issues = lint(bad!("unknown_key"), "demo");
        assert!(
            issues.iter().all(|i| i.level == Level::Warning),
            "{issues:?}"
        );
        let msgs: Vec<_> = issues.iter().map(|i| i.msg.as_str()).collect();
        assert_eq!(msgs.len(), 3, "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("extra")));
        assert!(msgs.iter().any(|m| m.contains("auth.oops")));
        assert!(msgs.iter().any(|m| m.contains("task[0].bogus")));
    }

    #[test]
    fn list_var_rules() {
        let v = |extra: &str| {
            format!(
                "{}[[var]]\nname = \"t\"\ndescription = \"d\"\n{extra}",
                head()
            )
        };
        assert!(lint(&v("kind = \"list\"\n"), "demo").is_empty());
        assert!(lint(&v("kind = \"string\"\n"), "demo").is_empty());
        assert!(has(&v("kind = \"map\"\n"), "demo", "var[0].kind"));
        assert!(has(
            &v("kind = \"list\"\nsecret = true\n"),
            "demo",
            "var[0].secret"
        ));
        assert!(has(
            &v("kind = \"list\"\ndefault = \"x\"\n"),
            "demo",
            "var[0].default"
        ));
        let mut s = v("kind = \"list\"\n");
        s.push_str("[[task]]\ntitle = \"a\"\nrun = \"echo {{t}}\"\n");
        assert!(has(&s, "demo", "task[0].run: `{{t}}` is a list var"));
        let many = repeat(5, |i| {
            format!("[[var]]\nname = \"l{i}\"\ndescription = \"d\"\nkind = \"list\"\n")
        });
        assert!(has(&many, "demo", "list var: 5 entries"));
    }

    #[test]
    fn schema_two_is_update_magic() {
        let t = "schema = 2\nname = \"x\"\n";
        assert!(parse(t).unwrap_err().to_string().contains("update magic"));
        assert!(has(t, "x", "update magic"));
        assert_eq!(lint("not [toml", "x").len(), 1);
    }

    fn head() -> String {
        "schema = 1\nname = \"demo\"\nkind = \"cli\"\nsummary = \"Demo\"\ndoc_version = 1\n".into()
    }

    fn repeat(n: usize, block: impl Fn(usize) -> String) -> String {
        let mut s = head();
        for i in 0..n {
            s.push_str(&block(i));
        }
        s
    }

    #[test]
    fn caps() {
        type Gen = Box<dyn Fn(usize) -> String>;
        let cases: Vec<(&str, usize, Gen)> = vec![
            (
                "var",
                12,
                Box::new(|i| format!("[[var]]\nname = \"v{i}\"\ndescription = \"d\"\n")),
            ),
            (
                "task",
                15,
                Box::new(|_| "[[task]]\ntitle = \"t\"\nrun = \"r\"\n".into()),
            ),
            (
                "gotcha",
                10,
                Box::new(|_| "[[gotcha]]\ntext = \"g\"\n".into()),
            ),
            (
                "command",
                40,
                Box::new(|i| format!("[[command]]\nname = \"c{i}\"\nsummary = \"s\"\n")),
            ),
        ];
        for (what, cap, f) in &cases {
            assert_eq!(lint(&repeat(*cap, f), "demo"), vec![], "{what} at cap");
            let over = lint(&repeat(*cap + 1, f), "demo");
            assert!(
                over.iter()
                    .any(|i| i.level == Level::Error && i.msg.contains(what)),
                "{what}: {over:?}"
            );
        }
        let steps = |n: usize| {
            format!(
                "{}[auth]\nsteps = [{}]\n",
                head(),
                vec!["\"s\""; n].join(",")
            )
        };
        assert_eq!(lint(&steps(6), "demo"), vec![]);
        assert!(has(&steps(7), "demo", "auth.steps"));
        let ep = |n: usize| {
            let mut s = "schema = 1\nname = \"demo\"\nkind = \"api\"\nsummary = \"S\"\ndoc_version = 1\n[[var]]\nname = \"t\"\ndescription = \"d\"\nsecret = true\n[api]\nbase_url = \"https://x.test\"\nauth = \"header:X-Key\"\ntoken_var = \"t\"\n".to_string();
            for _ in 0..n {
                s.push_str("[[endpoint]]\nmethod = \"GET\"\npath = \"/a\"\nsummary = \"s\"\n");
            }
            s
        };
        assert_eq!(lint(&ep(40), "demo"), vec![]);
        assert!(has(&ep(41), "demo", "endpoint"));
        // 12 KiB file cap
        let pad = |n: usize| format!("{}# {}\n", head(), "x".repeat(n));
        let base = pad(0).len();
        assert_eq!(lint(&pad(12 * 1024 - base), "demo"), vec![]);
        assert!(has(&pad(12 * 1024 - base + 1), "demo", "12 KiB"));
        // var name length 32 ok, 33 not
        let vn = |n: usize| {
            format!(
                "{}[[var]]\nname = \"{}\"\ndescription = \"d\"\n",
                head(),
                "a".repeat(n)
            )
        };
        assert_eq!(lint(&vn(32), "demo"), vec![]);
        assert!(has(&vn(33), "demo", "var[0].name"));
        let nm = |n: usize| {
            let name = "a".repeat(n);
            (head().replace("demo", &name), name)
        };
        let (t, s) = nm(40);
        assert_eq!(lint(&t, &s), vec![]);
        let (t, s) = nm(41);
        assert!(has(&t, &s, "name"));
    }

    #[test]
    fn review_rules() {
        let base = "schema = 1\nname = \"demo\"\nkind = \"api\"\nsummary = \"Demo\"\ndoc_version = 1\n[[var]]\nname = \"tok\"\ndescription = \"token\"\nsecret = true\n[api]\nbase_url = \"https://x.test\"\ntoken_var = \"tok\"\n";
        let ok = format!("{base}auth = \"header:X-Api-Key\"\n");
        assert!(lint(&ok, "demo").is_empty(), "{:?}", lint(&ok, "demo"));
        let bad = format!("{base}auth = 'header:X\"; id'\n");
        assert!(has(&bad, "demo", "api.auth: must be"));
        let cli = "schema = 1\nname = \"demo\"\nkind = \"cli\"\nsummary = \"uses {{x}}\"\ndoc_version = 1\n[[var]]\nname = \"x\"\ndescription = \"d\"\ndefault = \"eu-1\"\n";
        let is = lint(cli, "demo");
        assert_eq!(is.len(), 1, "{is:?}");
        assert_eq!(is[0].level, Level::Warning);
        assert!(is[0].msg.starts_with("summary: `{{x}}` is not substituted"));
    }
}
