//! OpenAPI 3 JSON -> api `Doc` (pure). `teach new --from-openapi` wires it; no `$ref` resolution,
//! YAML is rejected with a hint. Plan: docs/plans/teach-3-plan.md (T10).
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;

use super::doc;
use super::types::{Api, Doc, Endpoint, Kind, Var};

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENDPOINTS: usize = 40;
const METHODS: [&str; 6] = ["get", "post", "put", "patch", "delete", "head"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenapiError {
    /// The input looks like YAML (`openapi:` first line); convert with `yq -o json`.
    Yaml,
    TooLarge,
    /// More than 40 operations: tags with operation counts, sorted by tag.
    TooMany {
        total: usize,
        tags: Vec<(String, usize)>,
    },
    Invalid(String),
}

impl fmt::Display for OpenapiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenapiError::Yaml => write!(
                f,
                "the spec is YAML; only JSON is read (convert: yq -o json spec.yaml)"
            ),
            OpenapiError::TooLarge => write!(f, "the spec is larger than 8 MiB"),
            OpenapiError::TooMany { total, tags } => {
                let list: Vec<String> = tags.iter().map(|(t, n)| format!("{t} ({n})")).collect();
                write!(
                    f,
                    "{total} operations, at most {MAX_ENDPOINTS} fit in a doc; choose one with --tag: {}",
                    list.join(", ")
                )
            }
            OpenapiError::Invalid(m) => write!(f, "invalid OpenAPI spec: {m}"),
        }
    }
}

impl std::error::Error for OpenapiError {}

/// Single line, no control/bidi/zero-width characters, no `{{`, at most 300 bytes.
fn clean(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let bad = matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}');
        if bad {
            continue;
        }
        out.push(if c.is_whitespace() || c.is_control() {
            ' '
        } else {
            c
        });
    }
    let mut out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    while out.contains("{{") {
        out = out.replace("{{", "{ {");
    }
    while out.len() > 300 {
        out.pop();
    }
    out.trim_end().to_string()
}

fn or_todo(s: &str) -> String {
    let c = clean(s);
    if c.is_empty() { "TODO".into() } else { c }
}

fn var_name(tool: &str) -> String {
    let mut n: String = tool
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9') => c,
            _ => '_',
        })
        .collect();
    n.truncate(26);
    if !n.starts_with(|c: char| c.is_ascii_lowercase()) {
        return "token".into();
    }
    format!("{n}_token")
}

fn auth_of(spec: &Value, warnings: &mut Vec<String>) -> Option<String> {
    let schemes = spec.pointer("/components/securitySchemes")?.as_object()?;
    for (name, s) in schemes {
        let ty = s.get("type").and_then(Value::as_str).unwrap_or("");
        match ty {
            "http" => match s
                .get("scheme")
                .and_then(Value::as_str)
                .map(str::to_lowercase)
            {
                Some(x) if x == "bearer" => return Some("bearer".into()),
                Some(x) if x == "basic" => return Some("basic".into()),
                _ => {}
            },
            "apiKey" if s.get("in").and_then(Value::as_str) == Some("header") => {
                let h = s.get("name").and_then(Value::as_str).unwrap_or("");
                if !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return Some(format!("header:{h}"));
                }
            }
            _ => {}
        }
        warnings.push(format!("security scheme `{}` not supported", clean(name)));
    }
    None
}

/// Convert OpenAPI 3 JSON `text` to an api doc for `tool`. Warnings are non-fatal notes.
/// `tag` keeps only operations carrying that tag.
pub fn convert(
    text: &str,
    tool: &str,
    tag: Option<&str>,
) -> Result<(Doc, Vec<String>), OpenapiError> {
    if text.len() > MAX_BYTES {
        return Err(OpenapiError::TooLarge);
    }
    let first = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("");
    if first == "---"
        || first.starts_with("--- ")
        || first.starts_with("openapi:")
        || first.starts_with("swagger:")
    {
        return Err(OpenapiError::Yaml);
    }
    let spec: Value =
        serde_json::from_str(text).map_err(|e| OpenapiError::Invalid(e.to_string()))?;
    let version = spec.get("openapi").and_then(Value::as_str).unwrap_or("");
    if !version.starts_with("3.") {
        return Err(OpenapiError::Invalid(
            "`openapi` must be a 3.x version string".into(),
        ));
    }
    let paths = spec
        .get("paths")
        .and_then(Value::as_object)
        .ok_or_else(|| OpenapiError::Invalid("`paths` is missing".into()))?;

    let mut warnings = Vec::new();
    // (method, path, summary, tags)
    let mut ops: Vec<(String, String, String, Vec<String>)> = Vec::new();
    for (path, item) in paths {
        if item.get("$ref").is_some() {
            warnings.push(format!("path {}: `$ref` path item skipped", clean(path)));
            continue;
        }
        if !path.starts_with('/') {
            warnings.push(format!(
                "path {}: does not start with /, skipped",
                clean(path)
            ));
            continue;
        }
        let Some(item) = item.as_object() else {
            continue;
        };
        for (m, op) in item {
            if !METHODS.contains(&m.as_str()) {
                if m == "options" || m == "trace" {
                    warnings.push(format!(
                        "{} {}: method skipped",
                        m.to_uppercase(),
                        clean(path)
                    ));
                }
                continue;
            }
            let s = op
                .get("summary")
                .and_then(Value::as_str)
                .filter(|s| !clean(s).is_empty())
                .or_else(|| op.get("operationId").and_then(Value::as_str))
                .unwrap_or("");
            let tags = op
                .get("tags")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            ops.push((m.to_uppercase(), clean(path), or_todo(s), tags));
        }
    }
    // Method order within a path follows the spec's key order (sorted); keep it stable.
    if let Some(t) = tag {
        ops.retain(|o| o.3.iter().any(|x| x == t));
        if ops.is_empty() {
            return Err(OpenapiError::Invalid(format!("no operation has tag `{t}`")));
        }
    }
    if ops.len() > MAX_ENDPOINTS {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for o in &ops {
            if o.3.is_empty() {
                *counts.entry("(untagged)".into()).or_default() += 1;
            }
            for t in &o.3 {
                *counts.entry(clean(t)).or_default() += 1;
            }
        }
        return Err(OpenapiError::TooMany {
            total: ops.len(),
            tags: counts.into_iter().collect(),
        });
    }

    let base_url = match spec
        .pointer("/servers/0/url")
        .and_then(Value::as_str)
        .map(|u| u.trim_end_matches('/'))
    {
        Some(u)
            if u.starts_with("https://")
                && doc::string_problem(u).is_none()
                && !u.contains("{{")
                && !u
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '$' | '\\')) =>
        {
            u.to_string()
        }
        Some(u) => {
            warnings.push(format!(
                "server url `{}` is not a plain https:// URL",
                clean(u)
            ));
            "TODO".into()
        }
        None => {
            warnings.push("no `servers` entry".into());
            "TODO".into()
        }
    };
    let auth = auth_of(&spec, &mut warnings).unwrap_or_else(|| {
        warnings.push("no supported security scheme".into());
        "TODO".into()
    });
    let token_var = var_name(tool);
    let title = spec
        .pointer("/info/title")
        .and_then(Value::as_str)
        .unwrap_or("");

    let doc = Doc {
        schema: 1,
        name: tool.to_string(),
        kind: Kind::Api,
        summary: or_todo(title),
        doc_version: 1,
        tool_version: None,
        vars: vec![Var {
            name: token_var.clone(),
            description: "API credential".into(),
            example: None,
            default: None,
            secret: true,
        }],
        auth: None,
        tasks: vec![],
        gotchas: vec![],
        output: None,
        commands: vec![],
        api: Some(Api {
            base_url,
            auth,
            token_var,
        }),
        endpoints: ops
            .into_iter()
            .map(|(method, path, summary, _)| Endpoint {
                method,
                path,
                summary,
            })
            .collect(),
    };
    Ok((doc, warnings))
}

#[cfg(test)]
mod tests {
    use super::super::doc;
    use super::super::types::Level;
    use super::*;
    use serde_json::json;

    const PETS: &str = include_str!("../../../tests/fixtures/teach/openapi/pets.json");

    fn spec() -> Value {
        serde_json::from_str(PETS).unwrap()
    }

    fn conv(v: &Value, tag: Option<&str>) -> Result<(Doc, Vec<String>), OpenapiError> {
        convert(&v.to_string(), "pets", tag)
    }

    /// Render the doc as TOML (test only) to run `doc::lint` over it.
    fn lint_errors(d: &Doc) -> Vec<String> {
        let q = |s: &str| toml::Value::String(s.into()).to_string();
        let a = d.api.as_ref().unwrap();
        let mut t = format!(
            "schema = 1\nname = {}\nkind = \"api\"\nsummary = {}\ndoc_version = 1\n",
            q(&d.name),
            q(&d.summary)
        );
        for v in &d.vars {
            t += &format!(
                "[[var]]\nname = {}\ndescription = {}\nsecret = {}\n",
                q(&v.name),
                q(&v.description),
                v.secret
            );
        }
        t += &format!(
            "[api]\nbase_url = {}\nauth = {}\ntoken_var = {}\n",
            q(&a.base_url),
            q(&a.auth),
            q(&a.token_var)
        );
        for e in &d.endpoints {
            t += &format!(
                "[[endpoint]]\nmethod = {}\npath = {}\nsummary = {}\n",
                q(&e.method),
                q(&e.path),
                q(&e.summary)
            );
        }
        doc::lint(&t, &d.name)
            .into_iter()
            .filter(|i| i.level == Level::Error)
            .map(|i| i.msg)
            .collect()
    }

    #[test]
    fn fixture_converts_and_lints_except_todo() {
        let (d, w) = convert(PETS, "pets", None).unwrap();
        assert_eq!(d.kind, Kind::Api);
        assert_eq!(d.summary, "Pet store");
        let a = d.api.clone().unwrap();
        assert_eq!(a.base_url, "https://pets.example.com/v1");
        assert_eq!(a.auth, "bearer");
        assert_eq!(a.token_var, "pets_token");
        assert!(d.vars[0].secret);
        let got: Vec<(&str, &str, &str)> = d
            .endpoints
            .iter()
            .map(|e| (e.method.as_str(), e.path.as_str(), e.summary.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("GET", "/health", "TODO"),
                ("GET", "/owners", "List owners"),
                ("GET", "/pets", "List pets"),
                ("POST", "/pets", "createPet"),
                ("DELETE", "/pets/{id}", "Remove a pet"),
                ("GET", "/pets/{id}", "Show a pet with a long name"),
            ]
        );
        assert!(
            w.iter()
                .any(|m| m.contains("/shared") && m.contains("$ref"))
        );
        assert!(w.iter().any(|m| m.contains("OPTIONS /owners")));
        // Only the expected TODO (health summary) remains.
        let errs = lint_errors(&d);
        assert_eq!(errs, vec!["endpoint[0].summary: contains TODO".to_string()]);
        let mut v = spec();
        v["paths"].as_object_mut().unwrap().remove("/health");
        let (d, _) = conv(&v, None).unwrap();
        assert_eq!(lint_errors(&d), Vec::<String>::new());
    }

    #[test]
    fn auth_schemes() {
        let mut v = spec();
        for (s, want) in [
            (json!({"type":"http","scheme":"basic"}), "basic"),
            (json!({"type":"http","scheme":"Bearer"}), "bearer"),
            (
                json!({"type":"apiKey","in":"header","name":"X-Api-Key"}),
                "header:X-Api-Key",
            ),
        ] {
            v["components"]["securitySchemes"] = json!({ "k": s });
            let (d, _) = conv(&v, None).unwrap();
            assert_eq!(d.api.unwrap().auth, want);
        }
        // apiKey in query is unsupported: TODO + warning.
        v["components"]["securitySchemes"] = json!({"k":{"type":"apiKey","in":"query","name":"k"}});
        let (d, w) = conv(&v, None).unwrap();
        assert_eq!(d.api.unwrap().auth, "TODO");
        assert!(w.iter().any(|m| m.contains("security scheme")));
        v["components"] = json!({});
        let (d, _) = conv(&v, None).unwrap();
        assert_eq!(d.api.unwrap().auth, "TODO");
    }

    #[test]
    fn non_https_server_is_todo() {
        let mut v = spec();
        v["servers"] = json!([{ "url": "http://localhost:8080" }]);
        let (d, w) = conv(&v, None).unwrap();
        assert_eq!(d.api.unwrap().base_url, "TODO");
        assert!(!w.is_empty());
        v.as_object_mut().unwrap().remove("servers");
        assert_eq!(conv(&v, None).unwrap().0.api.unwrap().base_url, "TODO");
    }

    #[test]
    fn bad_server_urls_are_todo() {
        let long = format!("https://a.example/{}", "x".repeat(400));
        for u in [
            "https://a.example/\u{202E}x".to_string(),
            "https://a.example/\u{200B}x".to_string(),
            "https://a.example/{{x}}".to_string(),
            long,
        ] {
            let mut v = spec();
            v["servers"] = json!([{ "url": u }]);
            let (d, w) = conv(&v, None).unwrap();
            assert_eq!(d.api.unwrap().base_url, "TODO", "{u}");
            assert!(!w.is_empty());
        }
    }

    #[test]
    fn yaml_variants() {
        for t in [
            "# comment\nopenapi: 3.0.0\n",
            "---\nopenapi: 3.0.0\n",
            "\n# c\n\n---\ninfo: {}\n",
            "swagger: '2.0'\n",
        ] {
            assert_eq!(
                convert(t, "x", None).unwrap_err(),
                OpenapiError::Yaml,
                "{t}"
            );
        }
    }

    #[test]
    fn tag_filter() {
        let (d, _) = conv(&spec(), Some("owners")).unwrap();
        assert_eq!(d.endpoints.len(), 1);
        let (d, _) = conv(&spec(), Some("admin")).unwrap();
        assert_eq!(d.endpoints[0].method, "DELETE");
        assert!(matches!(
            conv(&spec(), Some("nope")),
            Err(OpenapiError::Invalid(_))
        ));
    }

    fn big(n: usize) -> Value {
        let mut v = spec();
        let mut paths = serde_json::Map::new();
        for i in 0..n {
            let tag = if i < 30 { "a" } else { "b" };
            paths.insert(
                format!("/p{i}"),
                json!({"get": {"summary": "s", "tags": [tag]}}),
            );
        }
        v["paths"] = Value::Object(paths);
        v
    }

    #[test]
    fn too_many_lists_tags_sorted() {
        assert_eq!(conv(&big(40), None).unwrap().0.endpoints.len(), 40);
        let e = conv(&big(41), None).unwrap_err();
        assert_eq!(
            e,
            OpenapiError::TooMany {
                total: 41,
                tags: vec![("a".into(), 30), ("b".into(), 11)]
            }
        );
        let msg = e.to_string();
        assert!(msg.contains("41 operations") && msg.contains("a (30), b (11)"));
        assert_eq!(conv(&big(41), Some("b")).unwrap().0.endpoints.len(), 11);
    }

    #[test]
    fn yaml_and_large_and_invalid() {
        assert_eq!(
            convert("openapi: 3.0.0\ninfo: {}\n", "x", None).unwrap_err(),
            OpenapiError::Yaml
        );
        assert_eq!(
            convert("\n  openapi: '3.0.0'", "x", None).unwrap_err(),
            OpenapiError::Yaml
        );
        assert!(OpenapiError::Yaml.to_string().contains("yq -o json"));
        let huge = format!("{{\"x\":\"{}\"}}", "a".repeat(MAX_BYTES));
        assert_eq!(
            convert(&huge, "x", None).unwrap_err(),
            OpenapiError::TooLarge
        );
        for bad in [
            "not json",
            "{}",
            r#"{"openapi":"2.0"}"#,
            r#"{"openapi":"3.0.0"}"#,
        ] {
            assert!(matches!(
                convert(bad, "x", None),
                Err(OpenapiError::Invalid(_))
            ));
        }
    }

    #[test]
    fn strings_are_cleaned() {
        let mut v = spec();
        v["info"]["title"] = json!("a\u{202E}b {{x}}\u{200B}\n");
        v["paths"]["/pets"]["get"]["summary"] = json!("é".repeat(400));
        let (d, _) = conv(&v, None).unwrap();
        assert!(d.summary.len() <= 300 && !d.summary.contains("{{"));
        assert_eq!(d.summary, "ab { {x}}");
        for e in &d.endpoints {
            assert_eq!(doc::string_problem(&e.summary), None);
        }
        assert!(d.endpoints.iter().any(|e| e.summary.len() == 300));
        v["info"]["title"] = json!("   ");
        assert_eq!(conv(&v, None).unwrap().0.summary, "TODO");
    }

    #[test]
    fn var_name_derivation() {
        assert_eq!(var_name("my-api"), "my_api_token");
        assert_eq!(var_name("9lives"), "token");
        assert!(doc::valid_var_name(&var_name(&"x".repeat(40))));
    }
}
