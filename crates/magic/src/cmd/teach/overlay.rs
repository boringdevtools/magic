//! Overlays (teach-2-eval.md 2.7): parse, value rules against the doc, merge. Pure.

use anyhow::{Result, bail};

use super::doc::string_problem;
use super::types::{Doc, Gotcha, Issue, Merged, MergedVar, Overlay, Scope, Task, VarValue};

const TOKEN_PREFIXES: [&str; 7] = [
    "xoxp-",
    "xoxb-",
    "ghp_",
    "github_pat_",
    "sk-",
    "eyJ",
    "AKIA",
];
const MAX_LIST: usize = 5;

/// The plain value charset of 2.7 (also used by `doc::lint` for `[[var]] default`).
pub fn plain_ok(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/@+=,-".contains(&b))
}

fn env_ok(s: &str) -> bool {
    let mut b = s.bytes();
    matches!(b.next(), Some(c) if c == b'_' || c.is_ascii_uppercase())
        && b.all(|c| c == b'_' || c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn warn_unknown(t: &toml::Table, known: &[&str], ctx: &str, out: &mut Vec<Issue>) {
    for k in t.keys() {
        if !known.contains(&k.as_str()) {
            out.push(Issue::warning(format!("unknown key `{ctx}{k}`")));
        }
    }
}

fn str_field(t: &toml::Table, key: &str, ctx: &str, required: bool) -> Result<Option<String>> {
    match t.get(key) {
        Some(toml::Value::String(s)) => {
            if let Some(why) = string_problem(s) {
                bail!("`{ctx}.{key}`: {why}");
            }
            Ok(Some(s.clone()))
        }
        Some(_) => bail!("`{ctx}.{key}`: must be a string"),
        None if required => bail!("`{ctx}.{key}`: missing"),
        None => Ok(None),
    }
}

fn list<'a>(t: &'a toml::Table, key: &str) -> Result<Vec<&'a toml::Table>> {
    let Some(v) = t.get(key) else {
        return Ok(vec![]);
    };
    let Some(arr) = v.as_array() else {
        bail!("`{key}`: must be an array of tables");
    };
    if arr.len() > MAX_LIST {
        bail!("`{key}`: more than {MAX_LIST} entries");
    }
    arr.iter()
        .enumerate()
        .map(|(i, e)| {
            e.as_table()
                .ok_or_else(|| anyhow::anyhow!("`{key}[{i}]`: must be a table"))
        })
        .collect()
}

fn parse_var(name: &str, v: &toml::Value, secret: bool) -> Result<VarValue> {
    let key = format!("vars.{name}");
    match v {
        toml::Value::String(s) => {
            if secret {
                bail!("`{key}`: a secret var takes only a reference ({{ env = \"NAME\" }})");
            }
            if !plain_ok(s) {
                bail!("`{key}`: value does not match [A-Za-z0-9._:/@+=,-]{{1,128}}");
            }
            if TOKEN_PREFIXES.iter().any(|p| s.starts_with(p)) {
                bail!("`{key}`: value looks like a token");
            }
            Ok(VarValue::Plain(s.clone()))
        }
        toml::Value::Table(t) => {
            if !secret {
                bail!("`{key}`: a reference is only allowed on a secret var");
            }
            for k in t.keys() {
                if k != "env" && k != "ee" {
                    bail!("`{key}`: unknown reference key `{k}`");
                }
            }
            let env = match t.get("env") {
                Some(toml::Value::String(s)) => s.clone(),
                Some(_) => bail!("`{key}.env`: must be a string"),
                None => bail!("`{key}.env`: missing"),
            };
            if !env_ok(&env) {
                bail!("`{key}.env`: does not match [A-Z_][A-Z0-9_]*");
            }
            let ee = match t.get("ee") {
                Some(toml::Value::String(s)) => {
                    if !plain_ok(s) {
                        bail!("`{key}.ee`: value does not match [A-Za-z0-9._:/@+=,-]{{1,128}}");
                    }
                    Some(s.clone())
                }
                Some(_) => bail!("`{key}.ee`: must be a string"),
                None => None,
            };
            Ok(VarValue::Ref { env, ee })
        }
        _ => bail!("`{key}`: must be a string or a reference table"),
    }
}

/// Deserialize an overlay and check it against `doc`; warnings (unknown keys) are returned,
/// rule violations are an error naming the key, never the value.
pub fn parse(text: &str, doc: &Doc) -> Result<(Overlay, Vec<Issue>)> {
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            // The toml message quotes source lines; report only the line.
            let line = e
                .span()
                .map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
            match line {
                Some(l) => bail!("invalid TOML at line {l}"),
                None => bail!("invalid TOML"),
            }
        }
    };
    let mut issues = Vec::new();
    warn_unknown(&table, &["vars", "task", "gotcha"], "", &mut issues);
    let mut o = Overlay::default();

    match table.get("vars") {
        None => {}
        Some(toml::Value::Table(vars)) => {
            for (name, v) in vars {
                let Some(var) = doc.vars.iter().find(|d| &d.name == name) else {
                    bail!("`vars.{name}`: not declared in the doc");
                };
                o.vars.insert(name.clone(), parse_var(name, v, var.secret)?);
            }
        }
        Some(_) => bail!("`vars`: must be a table"),
    }

    for (i, t) in list(&table, "task")?.into_iter().enumerate() {
        let ctx = format!("task[{i}]");
        warn_unknown(
            t,
            &["title", "run", "parse"],
            &format!("{ctx}."),
            &mut issues,
        );
        let title = str_field(t, "title", &ctx, true)?.unwrap_or_default();
        let run = str_field(t, "run", &ctx, true)?.unwrap_or_default();
        let parse = str_field(t, "parse", &ctx, false)?;
        if run.contains('`') {
            bail!("`{ctx}.run`: contains a backtick");
        }
        if parse.as_deref().is_some_and(|p| p.contains('`')) {
            bail!("`{ctx}.parse`: contains a backtick");
        }
        o.tasks.push(Task { title, run, parse });
    }
    for (i, t) in list(&table, "gotcha")?.into_iter().enumerate() {
        let ctx = format!("gotcha[{i}]");
        warn_unknown(t, &["text"], &format!("{ctx}."), &mut issues);
        let text = str_field(t, "text", &ctx, true)?.unwrap_or_default();
        o.gotchas.push(Gotcha { text });
    }
    Ok((o, issues))
}

/// doc `default` < user < project for vars; lists append doc, user, project.
pub fn merge(doc: &Doc, user: Option<&Overlay>, project: Option<&Overlay>) -> Merged {
    let vars = doc
        .vars
        .iter()
        .map(|v| {
            let value = project
                .and_then(|o| o.vars.get(&v.name))
                .map(|x| (x.clone(), Scope::Project))
                .or_else(|| {
                    user.and_then(|o| o.vars.get(&v.name))
                        .map(|x| (x.clone(), Scope::User))
                })
                .or_else(|| {
                    v.default
                        .as_ref()
                        .map(|d| (VarValue::Plain(d.clone()), Scope::Default))
                });
            MergedVar {
                var: v.clone(),
                value,
            }
        })
        .collect();
    let mut tasks: Vec<(Option<Scope>, Task)> =
        doc.tasks.iter().map(|t| (None, t.clone())).collect();
    let mut gotchas: Vec<(Option<Scope>, Gotcha)> =
        doc.gotchas.iter().map(|g| (None, g.clone())).collect();
    for (scope, o) in [(Scope::User, user), (Scope::Project, project)] {
        if let Some(o) = o {
            tasks.extend(o.tasks.iter().map(|t| (Some(scope), t.clone())));
            gotchas.extend(o.gotchas.iter().map(|g| (Some(scope), g.clone())));
        }
    }
    Merged {
        doc: doc.clone(),
        vars,
        tasks,
        gotchas,
        user_overlay: user.is_some(),
        project_overlay: project.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Doc {
        toml::from_str(include_str!(
            "../../../tests/fixtures/teach/docs/auth0.toml"
        ))
        .unwrap()
    }

    fn err(text: &str) -> String {
        parse(text, &doc()).unwrap_err().to_string()
    }

    #[test]
    fn fixture_parses_clean() {
        let (o, issues) = parse(
            include_str!("../../../tests/fixtures/teach/overlays/auth0.toml"),
            &doc(),
        )
        .unwrap();
        assert!(issues.is_empty());
        assert_eq!(o.vars.len(), 2);
        assert_eq!(o.gotchas.len(), 1);
        assert_eq!(
            o.vars["client_secret"],
            VarValue::Ref {
                env: "AUTH0_CLIENT_SECRET".into(),
                ee: Some("auth0-prod".into())
            }
        );
    }

    #[test]
    fn unknown_keys_warn() {
        let (_, issues) = parse(
            "extra = 1\n[[task]]\ntitle = \"t\"\nrun = \"r\"\nfoo = 1\n[[gotcha]]\ntext = \"x\"\nbar = 2\n",
            &doc(),
        )
        .unwrap();
        assert_eq!(issues.len(), 3);
        assert!(
            issues
                .iter()
                .all(|i| i.level == super::super::types::Level::Warning)
        );
        assert!(issues[0].msg.contains("extra"));
    }

    #[test]
    fn rejections_name_key_not_value() {
        let cases = [
            (
                "[vars]\ntenant = \"has space SECRETVAL\"\n",
                "vars.tenant",
                "SECRETVAL",
            ),
            (
                "[vars]\ntenant = \"a/SECRETVAL\\n\"\n",
                "vars.tenant",
                "SECRETVAL",
            ),
            ("[vars]\ntenant = \"\"\n", "vars.tenant", "\"\""),
            (
                "[vars]\nclient_secret = \"plainSECRETVAL\"\n",
                "vars.client_secret",
                "SECRETVAL",
            ),
            (
                "[vars]\ntenant = { env = \"SECRETVAL\" }\n",
                "vars.tenant",
                "SECRETVAL",
            ),
            (
                "[vars]\nclient_secret = { env = \"lowerSECRETVAL\" }\n",
                "vars.client_secret.env",
                "SECRETVAL",
            ),
            (
                "[vars]\nclient_secret = { env = \"A\", ee = \"b SECRETVAL\" }\n",
                "vars.client_secret.ee",
                "SECRETVAL",
            ),
            (
                "[vars]\nclient_secret = { ee = \"SECRETVAL\" }\n",
                "vars.client_secret",
                "SECRETVAL",
            ),
            ("[vars]\ntenant = 12345678\n", "vars.tenant", "12345678"),
            (
                "[vars]\nnope_SECRETVAL = \"x\"\n",
                "vars.nope_SECRETVAL",
                "\"x\"",
            ),
            (
                "[[task]]\ntitle = \"t\"\nrun = \"echo `SECRETVAL`\"\n",
                "task[0].run",
                "SECRETVAL",
            ),
            (
                "[[task]]\ntitle = \"t\"\nrun = \"r\"\nparse = \"`SECRETVAL`\"\n",
                "task[0].parse",
                "SECRETVAL",
            ),
            (
                "[[task]]\ntitle = \"SECRETVAL\\nx\"\nrun = \"r\"\n",
                "task[0].title",
                "SECRETVAL",
            ),
            (
                "[[gotcha]]\ntext = \"SECRETVAL\\u202e\"\n",
                "gotcha[0].text",
                "SECRETVAL",
            ),
            ("[vars]\ntenant = SECRETVAL\n", "line 2", "SECRETVAL"),
        ];
        for (text, key, value) in cases {
            let m = err(text);
            assert!(m.contains(key), "{m} lacks {key}");
            assert!(!m.contains(value), "{m} leaks {value}");
        }
    }

    #[test]
    fn token_prefixes_rejected() {
        for p in [
            "xoxp-",
            "xoxb-",
            "ghp_",
            "github_pat_",
            "sk-",
            "eyJ",
            "AKIA",
        ] {
            let m = err(&format!("[vars]\ntenant = \"{p}abcdef\"\n"));
            assert!(m.contains("vars.tenant"));
            assert!(!m.contains("abcdef") && !m.contains(p), "{m}");
        }
        assert!(parse("[vars]\ntenant = \"skip-this\"\n", &doc()).is_ok());
    }

    #[test]
    fn caps() {
        let t = "[[task]]\ntitle = \"t\"\nrun = \"r\"\n";
        let g = "[[gotcha]]\ntext = \"g\"\n";
        let (o, _) = parse(&format!("{}{}", t.repeat(5), g.repeat(5)), &doc()).unwrap();
        assert_eq!((o.tasks.len(), o.gotchas.len()), (5, 5));
        assert!(err(&t.repeat(6)).contains("task"));
        assert!(err(&g.repeat(6)).contains("gotcha"));
    }

    fn ov(vars: &[(&str, &str)], task: &str) -> Overlay {
        let mut o = Overlay::default();
        for (k, v) in vars {
            o.vars.insert((*k).into(), VarValue::Plain((*v).into()));
        }
        o.tasks.push(Task {
            title: task.into(),
            run: "r".into(),
            parse: None,
        });
        o.gotchas.push(Gotcha { text: task.into() });
        o
    }

    #[test]
    fn merge_precedence_and_order() {
        let mut d = doc();
        d.vars[0].default = Some("dflt".into());
        d.vars[1].default = Some("dflt".into());
        let user = ov(&[("tenant", "u"), ("client_id", "u")], "user");
        let project = ov(&[("tenant", "p")], "project");

        let m = merge(&d, Some(&user), Some(&project));
        let val = |i: usize| m.vars[i].value.clone();
        assert_eq!(val(0), Some((VarValue::Plain("p".into()), Scope::Project)));
        assert_eq!(val(1), Some((VarValue::Plain("u".into()), Scope::User)));
        assert_eq!(val(2), None);
        assert_eq!(m.vars[0].var.name, d.vars[0].name);
        let n = d.tasks.len();
        assert_eq!(m.tasks.len(), n + 2);
        assert_eq!(m.tasks[n].0, Some(Scope::User));
        assert_eq!(m.tasks[n + 1].0, Some(Scope::Project));
        assert!(m.tasks[..n].iter().all(|(s, _)| s.is_none()));
        let g = d.gotchas.len();
        assert_eq!(m.gotchas[g].0, Some(Scope::User));
        assert_eq!(m.gotchas[g + 1].0, Some(Scope::Project));
        assert!(m.user_overlay && m.project_overlay);

        let m = merge(&d, None, None);
        assert_eq!(
            m.vars[0].value,
            Some((VarValue::Plain("dflt".into()), Scope::Default))
        );
        assert!(!m.user_overlay && !m.project_overlay);
        assert_eq!(m.tasks.len(), n);
    }
}
