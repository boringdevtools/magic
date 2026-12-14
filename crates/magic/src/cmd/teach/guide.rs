//! `magic teach guide`: the authoring page for agents, formatted from the constants `doc::lint`
//! and `overlay::parse` enforce (so numbers and key lists cannot drift). Pure.

use super::doc::{CAPS, MAX_BYTES, MAX_LIST_VARS, MAX_STRING, METHODS, SUB_KEYS, TOP_KEYS};
use super::overlay::{MAX_LIST, MAX_LIST_ENTRIES, MAX_NOTE, PLAIN_CHARSET, TOKEN_PREFIXES};
use super::types::RESERVED;

/// A minimal doc that lints clean as `mytool.toml`.
pub const EXAMPLE_DOC: &str = r#"schema = 1
name = "mytool"
kind = "cli"
summary = "One line: what the tool does"
doc_version = 1

[[var]]
name = "region"
description = "Cloud region"
example = "eu-west-1"

[auth]
steps = ["Run mytool login once; it opens a browser."]
check = "mytool whoami"

[[task]]
title = "List items"
run = "mytool list --region {{region}}"

[[gotcha]]
text = "Pass --json for machine output; the default table is for humans."
"#;

/// Required keys per table (everything else in `SUB_KEYS` / `TOP_KEYS` is optional).
const TOP_REQUIRED: [&str; 5] = ["schema", "name", "kind", "summary", "doc_version"];
const SUB_REQUIRED: [(&str, &[&str]); 8] = [
    ("auth", &[]),
    ("output", &[]),
    ("api", &["base_url", "auth", "token_var"]),
    ("var", &["name", "description"]),
    ("task", &["title", "run"]),
    ("gotcha", &["text"]),
    ("command", &["name", "summary"]),
    ("endpoint", &["method", "path", "summary"]),
];
/// Sub-keys that are `[[array]]` entries, not `[table]`.
const ARRAYS: [&str; 5] = ["var", "task", "gotcha", "command", "endpoint"];

fn keys(all: &[&str], required: &[&str]) -> String {
    all.iter()
        .map(|k| {
            if required.contains(k) {
                format!("{k}*")
            } else {
                (*k).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn render() -> String {
    let mut o = String::new();
    let mut p = |s: &str| {
        o.push_str(s);
        o.push('\n');
    };
    let cap = |what: &str| CAPS.iter().find(|c| c.0 == what).map_or(0, |c| c.1);
    let prefixes = TOKEN_PREFIXES.join(" ");
    let methods = METHODS.join(" ");
    let reserved = RESERVED.join(" ");

    p("# magic teach guide: writing a tool doc");
    p("");
    p("A doc is one TOML file (schema 1) that teaches an agent a CLI or HTTP API: auth, local");
    p(
        "values, tasks, gotchas. `magic teach <tool>` prints it. Docs hold no secrets, only var names.",
    );
    p("");
    p("## Files");
    p("- Local doc:       $XDG_CONFIG_HOME/magic/teach/docs/<tool>.toml");
    p("- User overlay:    $XDG_CONFIG_HOME/magic/teach/overlays/<tool>.toml");
    p("- Project overlay: .magic/teach/<tool>.toml (ignored until `magic teach trust`)");
    p("- Marketplace repo (git): docs/<tool>.toml, overlays/<tool>.toml, teach-index.toml");
    p("");
    p("## Doc schema (* = required)");
    p(&format!("top: {}", keys(&TOP_KEYS, &TOP_REQUIRED)));
    for (name, ks) in SUB_KEYS {
        let req = SUB_REQUIRED
            .iter()
            .find(|r| r.0 == name)
            .map_or(&[][..], |r| r.1);
        let head = if ARRAYS.contains(&name) {
            format!("[[{name}]]")
        } else {
            format!("[{name}]")
        };
        p(&format!("{head} {}", keys(ks, req)));
    }
    p("Unknown keys are lint warnings. `name` must equal the file stem; doc_version >= 1.");
    p(&format!("Reserved names (subcommands): {reserved}"));
    p("");
    p("## Caps and rules");
    p(&format!(
        "- File at most {} KiB. Entries: {}.",
        MAX_BYTES / 1024,
        CAPS.iter()
            .map(|(w, n)| format!("{w} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    p(&format!(
        "- Every string: one line, at most {MAX_STRING} bytes, no control, bidi or zero-width characters."
    ));
    p(
        "- No `TODO` in any string. No backtick in auth.steps, auth.check, output.json_flag, task run/parse.",
    );
    p("- doc name: [a-z0-9][a-z0-9-]{0,39}. var name: [a-z][a-z0-9_]{0,31}, unique.");
    p(&format!(
        "- var default / plain overlay value: {PLAIN_CHARSET} (no spaces)."
    ));
    p("");
    p("## kind = \"cli\" | \"api\"");
    p(&format!(
        "- cli: may have [[command]] (at most {}); no [api], no [[endpoint]].",
        cap("command")
    ));
    p(&format!(
        "- api: needs [api] and [[endpoint]] (at most {}); no [[command]].",
        cap("endpoint")
    ));
    p("  api.base_url starts with https:// (no whitespace, quotes, backtick, $ or \\).");
    p("  api.auth = bearer | basic | header:<Name> (Name: [A-Za-z0-9-]).");
    p("  api.token_var names a [[var]] with secret = true.");
    p(&format!(
        "  endpoint.method is one of {methods}; endpoint.path starts with /."
    ));
    p("");
    p("## Variables");
    p("- {{var}} is substituted only in: auth.steps, auth.check, api.base_url, task run/parse,");
    p("  gotcha text. Elsewhere it is a lint warning. Undeclared {{x}} is an error.");
    p(
        "- Local values come from overlays (market < user < project) or a var default; a secret shows as $ENV.",
    );
    p("- secret = true: no default; the overlay gives only a reference, never the value:");
    p("    token = { env = \"NAME\" }   or   token = { ee = \"file\", env = \"NAME\" }");
    p(&format!(
        "  env matches [A-Z_][A-Z0-9_]*. Plain values starting with {prefixes} are rejected."
    ));
    p(&format!(
        "- kind = \"list\" (default \"string\"): at most {MAX_LIST_VARS} per doc, not secret, no default,"
    ));
    p("  never substituted ({{list}} is an error). Overlay value replaces lower scopes whole:");
    p(
        "    tenants = [ { name = \"acme\", value = \"acme.eu.example.com\", note = \"read-only\", env = \"ACME_SECRET\" } ]",
    );
    p(&format!(
        "  at most {MAX_LIST_ENTRIES} entries ([] = none); name [a-z0-9][a-z0-9._-]{{0,39}}, unique;"
    ));
    p(&format!(
        "  value plain charset, no token prefix; note at most {MAX_NOTE} bytes; env a reference name."
    ));
    p("");
    p("## Overlays (local values, extra tasks and gotchas; same format everywhere)");
    p("[vars] sets declared vars only; [[task]] / [[gotcha]] add lines.");
    p(&format!(
        "At most {MAX_LIST} tasks and {MAX_LIST} gotchas per overlay."
    ));
    p("Scopes: market (from `install`) < user < project. For a var the highest scope wins; lists");
    p("append in order doc, market, user, project. Project overlays need `magic teach trust`.");
    p("Several marketplaces setting one var: the first in config order wins (`default` is last).");
    p("");
    p("## Minimal example (mytool.toml)");
    for l in EXAMPLE_DOC.lines() {
        p(format!("  {l}").trim_end());
    }
    p("");
    p("## Workflow");
    p(
        "1. magic teach new <tool> --from-help   (or --from-openapi <file|->) writes a draft; no TODO may stay",
    );
    p("2. edit the file; magic teach lint <file>   (errors exit 1; fix warnings too)");
    p("3. magic teach <tool>   check the page");
    p("Share: magic teach index (writes teach-index.toml) -> git push ->");
    p("magic teach marketplace add <git-url> -> magic teach install <tool>@<market>");
    p("");
    p("## Exit codes");
    p(
        "0 ok, 1 error or lint failure, 2 usage, 3 no such doc (or overlay without its doc), 4 integrity",
    );
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::teach::doc;

    #[test]
    fn golden() {
        let got = render();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/teach/guide.txt"
        );
        if std::env::var_os("UPDATE").is_some() {
            std::fs::write(path, &got).unwrap();
        }
        assert_eq!(got, include_str!("../../../tests/fixtures/teach/guide.txt"));
    }

    #[test]
    fn short_enough() {
        let n = render().lines().count();
        assert!(n <= 120, "{n} lines");
    }

    #[test]
    fn every_key_and_cap_appears() {
        let g = render();
        for k in TOP_KEYS {
            assert!(g.contains(k), "{k}");
        }
        for (t, ks) in SUB_KEYS {
            assert!(g.contains(t), "{t}");
            for k in ks {
                assert!(g.contains(k), "{t}.{k}");
            }
        }
        for (w, n) in CAPS {
            assert!(g.contains(w) && g.contains(&n.to_string()), "{w}");
        }
        for n in [MAX_STRING, MAX_LIST, MAX_LIST_ENTRIES, MAX_NOTE] {
            assert!(g.contains(&n.to_string()), "{n}");
        }
        for pre in TOKEN_PREFIXES {
            assert!(g.contains(pre), "{pre}");
        }
        for m in METHODS {
            assert!(g.contains(m), "{m}");
        }
        assert!(g.contains(PLAIN_CHARSET));
    }

    #[test]
    fn required_keys_are_known() {
        for k in TOP_REQUIRED {
            assert!(TOP_KEYS.contains(&k));
        }
        assert_eq!(SUB_REQUIRED.len(), SUB_KEYS.len());
        for (t, rs) in SUB_REQUIRED {
            let (_, ks) = SUB_KEYS.iter().find(|s| s.0 == t).unwrap();
            assert!(rs.iter().all(|r| ks.contains(r)), "{t}");
        }
        assert!(ARRAYS.iter().all(|a| SUB_KEYS.iter().any(|s| s.0 == *a)));
    }

    #[test]
    fn example_lints_clean() {
        assert_eq!(doc::lint(EXAMPLE_DOC, "mytool"), vec![]);
    }

    #[test]
    fn string_message_matches_cap() {
        assert_eq!(
            doc::string_problem(&"x".repeat(MAX_STRING + 1)),
            Some(std::borrow::Cow::Owned(format!(
                "longer than {MAX_STRING} bytes"
            )))
        );
    }
}
