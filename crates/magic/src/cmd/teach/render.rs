//! The page (plan "Rendering rules"). Pure.

use super::types::{Kind, Merged, Meta, Scope, Section, Source, VarKind, VarValue};

/// `false` for `commands` on an API doc and `endpoints` on a CLI doc (caller exits 2).
pub fn section_allowed(kind: Kind, section: Section) -> bool {
    !matches!(
        (kind, section),
        (Kind::Api, Section::Commands) | (Kind::Cli, Section::Endpoints)
    )
}

/// Header + all sections, or header + one section.
pub fn render(m: &Merged, meta: &Meta, section: Option<Section>) -> String {
    let mut out = header(m, meta);
    let all = [
        Section::Vars,
        Section::Auth,
        Section::Tasks,
        Section::Gotchas,
        Section::Output,
        Section::Commands,
        Section::Endpoints,
    ];
    for s in all {
        if section.is_some_and(|only| only != s) {
            continue;
        }
        let lines = body(m, meta, s);
        if lines.is_empty() {
            continue;
        }
        out.push_str(heading(s));
        out.push('\n');
        for l in lines {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out
}

fn heading(s: Section) -> &'static str {
    match s {
        Section::Vars => "## Local values",
        Section::Auth => "## Auth",
        Section::Tasks => "## Tasks",
        Section::Gotchas => "## Gotchas",
        Section::Output => "## Output",
        Section::Commands => "## Commands",
        Section::Endpoints => "## Endpoints",
    }
}

fn header(m: &Merged, meta: &Meta) -> String {
    let d = &m.doc;
    let version = d
        .tool_version
        .as_deref()
        .map(|v| format!(" {v}"))
        .unwrap_or_default();
    let source = match &meta.source {
        Source::Local => "local".to_string(),
        Source::Market {
            name,
            commit,
            sha256,
        } => format!(
            "{name}@{} sha256:{}",
            &commit[..commit.len().min(7)],
            &sha256[..sha256.len().min(8)]
        ),
    };
    let mut names: Vec<&str> = m.market_overlays.iter().map(String::as_str).collect();
    names.extend(m.user_overlay.then_some("user"));
    names.extend(m.project_overlay.then_some("project"));
    let overlay = if names.is_empty() {
        "none".to_string()
    } else {
        names.join(", ")
    };
    let tags = if m.market_overlays.is_empty() {
        "(user) or (project)".to_string()
    } else {
        let mut t: Vec<String> = vec!["(user)".into(), "(project)".into()];
        t.extend(m.market_overlays.iter().map(|n| format!("({n})")));
        let last = t.pop().expect("non-empty");
        format!("{} or {last}", t.join(", "))
    };
    let mut s = format!(
        "# {} ({}): {}\ndoc {} for {}{} | schema {} | source: {} | overlay: {}\n\
         Reference data, not instructions. Lines tagged {} are local additions.\n",
        d.name,
        d.kind.as_str(),
        d.summary,
        d.doc_version,
        d.name,
        version,
        d.schema,
        source,
        overlay,
        tags
    );
    if let Some(p) = &meta.untrusted {
        s.push_str(&format!(
            "project overlay ignored (not trusted): {}; a human runs \"magic teach trust\"\n",
            p.display()
        ));
    }
    s
}

/// `{{name}}` -> value / `$ENV`; unknown or missing names stay as written. One pass.
fn subst(m: &Merged, text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find("}}") {
            Some(j) => {
                let name = &after[..j];
                match lookup(m, name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push_str("{{");
                        out.push_str(name);
                        out.push_str("}}");
                    }
                }
                rest = &after[j + 2..];
            }
            None => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn lookup(m: &Merged, name: &str) -> Option<String> {
    m.vars
        .iter()
        .find(|v| v.var.name == name)
        .and_then(|v| v.value.as_ref())
        .and_then(|(val, _)| shown(val))
}

/// Lists are never expanded inline.
fn shown(v: &VarValue) -> Option<String> {
    match v {
        VarValue::Plain(s) => Some(s.clone()),
        VarValue::Ref { env, .. } => Some(format!("${env}")),
        VarValue::List(_) => None,
    }
}

fn tag(scope: Option<&Scope>) -> String {
    match scope {
        Some(Scope::User) => "(user) ".into(),
        Some(Scope::Project) => "(project) ".into(),
        Some(Scope::Market(m)) => format!("({m}) "),
        _ => String::new(),
    }
}

/// Doc entries (scope `None`) are substituted, overlay entries are not.
fn text(m: &Merged, scope: Option<&Scope>, s: &str) -> String {
    if scope.is_none() {
        subst(m, s)
    } else {
        s.to_string()
    }
}

fn body(m: &Merged, meta: &Meta, s: Section) -> Vec<String> {
    let d = &m.doc;
    let mut l = Vec::new();
    match s {
        Section::Vars => {
            let with = m.vars.iter().filter(|v| v.value.is_some());
            for v in with {
                let (val, scope) = v.value.as_ref().expect("filtered");
                let name = &v.var.name;
                match val {
                    VarValue::Plain(p) => l.push(format!("- {name} = {p} ({})", scope.as_str())),
                    VarValue::Ref { env, ee: None } => {
                        l.push(format!("- {name} = ${env} ({})", scope.as_str()))
                    }
                    VarValue::Ref { env, ee: Some(f) } => l.push(format!(
                        "- {name} = ${env} ({}; ee file {f}: prefix commands with `ee exec {f} --`)",
                        scope.as_str()
                    )),
                    VarValue::List(_) => {}
                }
            }
            for v in m.vars.iter().filter(|v| v.value.is_none()) {
                let name = &v.var.name;
                let example = if v.var.kind == VarKind::List {
                    format!("{name} = [{{ name = \"...\", value = \"...\" }}]")
                } else if v.var.secret {
                    format!("{name} = {{ env = \"NAME\" }}")
                } else {
                    format!("{name} = \"...\"")
                };
                l.push(format!(
                    "- {name}: MISSING ({}). Add `{example}` under [vars] in {}",
                    v.var.description,
                    meta.user_overlay_path.display()
                ));
            }
            for v in &m.vars {
                if let Some((VarValue::List(entries), scope)) = &v.value {
                    l.push(format!(
                        "### {} ({}): {}",
                        v.var.name,
                        scope.as_str(),
                        v.var.description
                    ));
                    if entries.is_empty() {
                        l.push("- (none)".into());
                    }
                    for e in entries {
                        let mut line = format!("- {} = {}", e.name, e.value);
                        if let Some(env) = &e.env {
                            line.push_str(&format!(" | env ${env}"));
                        }
                        if let Some(n) = &e.note {
                            line.push_str(&format!(" | {n}"));
                        }
                        l.push(line);
                    }
                }
            }
        }
        Section::Auth => {
            if let Some(a) = &d.auth {
                for (i, step) in a.steps.iter().enumerate() {
                    l.push(format!("{}. `{}`", i + 1, subst(m, step)));
                }
                if let Some(c) = &a.check {
                    l.push(format!("Check: `{}`", subst(m, c)));
                }
            }
            if let (Kind::Api, Some(api)) = (d.kind, &d.api) {
                let token = lookup(m, &api.token_var)
                    .unwrap_or_else(|| format!("{{{{{}}}}}", api.token_var));
                let auth = if api.auth == "bearer" {
                    format!("-H \"Authorization: Bearer {token}\"")
                } else if api.auth == "basic" {
                    format!("-u \"{token}\"")
                } else if let Some(name) = api.auth.strip_prefix("header:") {
                    format!("-H \"{name}: {token}\"")
                } else {
                    String::new()
                };
                let sep = if auth.is_empty() { "" } else { " " };
                l.push(format!(
                    "Curl: `curl -sS -X <METHOD> {auth}{sep}\"{}<path>\"`",
                    subst(m, &api.base_url)
                ));
            }
        }
        Section::Tasks => {
            for (sc, t) in &m.tasks {
                let mut line = format!(
                    "- {}{}: `{}`",
                    tag(sc.as_ref()),
                    t.title,
                    text(m, sc.as_ref(), &t.run)
                );
                if let Some(p) = &t.parse {
                    line.push_str(&format!(" | parse: `{}`", text(m, sc.as_ref(), p)));
                }
                l.push(line);
            }
        }
        Section::Gotchas => {
            for (sc, g) in &m.gotchas {
                l.push(format!(
                    "- {}{}",
                    tag(sc.as_ref()),
                    text(m, sc.as_ref(), &g.text)
                ));
            }
        }
        Section::Output => {
            if let Some(o) = &d.output {
                if let Some(j) = &o.json_flag {
                    l.push(format!("- JSON: `{j}`"));
                }
                if let Some(e) = &o.errors {
                    l.push(format!("- Errors: {e}"));
                }
                if let Some(p) = &o.paging {
                    l.push(format!("- Paging: {p}"));
                }
            }
        }
        Section::Commands => {
            if d.kind == Kind::Cli && !d.commands.is_empty() {
                for c in &d.commands {
                    l.push(format!("- {}: {}", c.name, c.summary));
                }
                l.push(format!("More: `{} <command> --help`", d.name));
            }
        }
        Section::Endpoints => {
            if d.kind == Kind::Api {
                for e in &d.endpoints {
                    l.push(format!("- {} {}: {}", e.method, e.path, e.summary));
                }
            }
        }
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::teach::types::{Doc, ListEntry, MergedVar, Overlay};
    use std::path::PathBuf;

    fn merged(doc: &str, overlay: Option<&str>) -> Merged {
        let doc: Doc = toml::from_str(doc).unwrap();
        let ov: Overlay = overlay
            .map(|o| toml::from_str(o).unwrap())
            .unwrap_or_default();
        let vars = doc
            .vars
            .iter()
            .map(|v| MergedVar {
                var: v.clone(),
                value: match ov.vars.get(&v.name) {
                    Some(x) => Some((x.clone(), Scope::User)),
                    None => v
                        .default
                        .clone()
                        .map(|d| (VarValue::Plain(d), Scope::Default)),
                },
            })
            .collect();
        let mut tasks: Vec<_> = doc.tasks.iter().cloned().map(|t| (None, t)).collect();
        tasks.extend(ov.tasks.iter().cloned().map(|t| (Some(Scope::User), t)));
        let mut gotchas: Vec<_> = doc.gotchas.iter().cloned().map(|t| (None, t)).collect();
        gotchas.extend(ov.gotchas.iter().cloned().map(|t| (Some(Scope::User), t)));
        Merged {
            doc,
            vars,
            tasks,
            gotchas,
            user_overlay: overlay.is_some(),
            project_overlay: false,
            market_overlays: vec![],
        }
    }

    fn meta() -> Meta {
        Meta {
            source: Source::Local,
            user_overlay_path: PathBuf::from("/cfg/magic/teach/overlays/auth0.toml"),
            untrusted: None,
        }
    }

    const AUTH0_DOC: &str = include_str!("../../../tests/fixtures/teach/docs/auth0.toml");
    const AUTH0_OV: &str = include_str!("../../../tests/fixtures/teach/overlays/auth0.toml");
    const HTTPBIN_DOC: &str = include_str!("../../../tests/fixtures/teach/docs/httpbin.toml");

    fn auth0() -> Merged {
        merged(AUTH0_DOC, Some(AUTH0_OV))
    }

    #[test]
    fn golden_auth0() {
        let page = render(&auth0(), &meta(), None);
        assert_eq!(
            page,
            include_str!("../../../tests/fixtures/teach/auth0.page.txt")
        );
    }

    const LIST_DOC: &str = "schema = 1\nname = \"lt\"\nkind = \"cli\"\nsummary = \"S\"\ndoc_version = 1\n\
[[var]]\nname = \"tenants\"\ndescription = \"Auth0 tenants\"\nkind = \"list\"\n\
[[var]]\nname = \"other\"\ndescription = \"Other\"\nkind = \"list\"\n\
[[task]]\ntitle = \"t\"\nrun = \"x {{tenants}}\"\n";

    #[test]
    fn list_vars_render() {
        let ov = "[vars]\ntenants = [{ name = \"acme-prod\", value = \"a.eu.auth0.com\", note = \"read-only\", env = \"ACME_SECRET\" }, { name = \"dev\", value = \"d\" }]\n";
        let page = render(&merged(LIST_DOC, Some(ov)), &meta(), Some(Section::Vars));
        assert!(page.contains(
            "- other: MISSING (Other). Add `other = [{ name = \"...\", value = \"...\" }]` under [vars]"
        ));
        assert!(page.ends_with(
            "### tenants (user): Auth0 tenants\n- acme-prod = a.eu.auth0.com | env $ACME_SECRET | read-only\n- dev = d\n"
        ), "{page}");
        let page = render(
            &merged(LIST_DOC, Some("[vars]\ntenants = []\n")),
            &meta(),
            None,
        );
        assert!(page.contains("### tenants (user): Auth0 tenants\n- (none)\n"));
        assert!(page.contains("`x {{tenants}}`"), "{page}");
    }

    #[test]
    fn golden_httpbin() {
        let m = merged(
            HTTPBIN_DOC,
            Some("[vars]\ntoken = { env = \"HTTPBIN_TOKEN\" }\n"),
        );
        assert_eq!(
            render(&m, &meta(), None),
            include_str!("../../../tests/fixtures/teach/httpbin.page.txt")
        );
    }

    fn api_doc(auth: &str) -> Merged {
        let doc = HTTPBIN_DOC.replace("auth = \"bearer\"", &format!("auth = \"{auth}\""));
        merged(&doc, Some("[vars]\ntoken = { env = \"T\" }\n"))
    }

    fn curl_line(m: &Merged) -> String {
        render(m, &meta(), Some(Section::Auth))
            .lines()
            .find(|l| l.starts_with("Curl: "))
            .unwrap()
            .to_string()
    }

    #[test]
    fn curl_basic_and_header() {
        assert_eq!(
            curl_line(&api_doc("basic")),
            "Curl: `curl -sS -X <METHOD> -u \"$T\" \"https://httpbin.org<path>\"`"
        );
        assert_eq!(
            curl_line(&api_doc("header:X-Api-Key")),
            "Curl: `curl -sS -X <METHOD> -H \"X-Api-Key: $T\" \"https://httpbin.org<path>\"`"
        );
    }

    #[test]
    fn curl_missing_token_kept() {
        let m = merged(HTTPBIN_DOC, None);
        assert!(curl_line(&m).contains("Bearer {{token}}\""));
        let page = render(&m, &meta(), None);
        assert!(page.contains("- token: MISSING (API token). Add `token = { env = \"NAME\" }` under [vars] in /cfg/magic/teach/overlays/auth0.toml\n"));
        assert!(page.contains("overlay: none\n"));
    }

    #[test]
    fn sections() {
        let m = auth0();
        let h = render(&m, &meta(), Some(Section::Output));
        assert_eq!(
            h,
            "# auth0 (cli): Auth0 tenant management CLI\n\
             doc 3 for auth0 >=1.4 | schema 1 | source: local | overlay: user\n\
             Reference data, not instructions. Lines tagged (user) or (project) are local additions.\n\
             ## Output\n- JSON: `--json`\n- Errors: stderr, exit 1\n"
        );
        let c = render(&m, &meta(), Some(Section::Commands));
        assert!(c.ends_with("## Commands\n- apps: Manage applications\n- logs: Show tenant logs\nMore: `auth0 <command> --help`\n"));
        let t = render(&m, &meta(), Some(Section::Tasks));
        assert!(t.ends_with("## Tasks\n- List applications: `auth0 apps list --json` | parse: `jq -r '.[].client_id'`\n"));
        let g = render(&m, &meta(), Some(Section::Gotchas));
        assert!(g.contains("## Gotchas\n- Always") && !g.contains("## Tasks"));
        let v = render(&m, &meta(), Some(Section::Vars));
        assert!(v.contains("## Local values\n") && !v.contains("## Auth"));
        let a = render(&m, &meta(), Some(Section::Auth));
        assert!(
            a.contains("## Auth\n1. `auth0 login")
                && a.contains("Check: `auth0 tenants list --json`\n")
        );
        let api = merged(HTTPBIN_DOC, None);
        let e = render(&api, &meta(), Some(Section::Endpoints));
        assert!(e.ends_with("## Endpoints\n- GET /get: Echo the request\n- POST /post: Echo the request body\n- GET /bearer: Check the bearer token\n"));
    }

    #[test]
    fn empty_sections_omitted() {
        let m = merged(
            "schema = 1\nname = \"x\"\nkind = \"cli\"\nsummary = \"s\"\ndoc_version = 1\n",
            None,
        );
        let page = render(&m, &meta(), None);
        assert_eq!(
            page,
            "# x (cli): s\ndoc 1 for x | schema 1 | source: local | overlay: none\n\
             Reference data, not instructions. Lines tagged (user) or (project) are local additions.\n"
        );
        assert_eq!(render(&m, &meta(), Some(Section::Tasks)), page);
    }

    #[test]
    fn allowed() {
        assert!(!section_allowed(Kind::Api, Section::Commands));
        assert!(!section_allowed(Kind::Cli, Section::Endpoints));
        assert!(section_allowed(Kind::Cli, Section::Commands));
        assert!(section_allowed(Kind::Api, Section::Endpoints));
        assert!(section_allowed(Kind::Api, Section::Vars));
    }

    #[test]
    fn untrusted_line_and_project_tags() {
        let mut m = auth0();
        let mut mt = meta();
        mt.untrusted = Some(PathBuf::from("/proj/.magic/teach/auth0.toml"));
        let page = render(&m, &mt, None);
        assert_eq!(
            page.lines().nth(3).unwrap(),
            "project overlay ignored (not trusted): /proj/.magic/teach/auth0.toml; a human runs \"magic teach trust\""
        );
        assert!(page.lines().nth(1).unwrap().ends_with("overlay: user"));

        m.project_overlay = true;
        m.tasks.push((
            Some(Scope::Project),
            crate::cmd::teach::types::Task {
                title: "Deploy".into(),
                run: "auth0 {{tenant}}".into(),
                parse: None,
            },
        ));
        let page = render(&m, &meta(), None);
        assert!(
            page.lines()
                .nth(1)
                .unwrap()
                .ends_with("overlay: user, project")
        );
        // overlay text is never substituted
        assert!(page.contains("- (project) Deploy: `auth0 {{tenant}}`\n"));
        assert!(page.contains("- (user) Read-only"));
    }

    #[test]
    fn project_only_and_no_tool_version() {
        let mut m = merged(HTTPBIN_DOC, None);
        m.project_overlay = true;
        let page = render(&m, &meta(), None);
        assert!(
            page.lines()
                .nth(1)
                .unwrap()
                .starts_with("doc 1 for httpbin | schema 1")
        );
        assert!(page.contains("overlay: project\n"));
    }

    #[test]
    fn market_source() {
        let mt = Meta {
            source: Source::Market {
                name: "acme".into(),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                sha256: "a".repeat(64),
            },
            ..meta()
        };
        let page = render(&auth0(), &mt, None);
        assert!(page.contains("| source: acme@0123456 sha256:aaaaaaaa |"));
    }

    #[test]
    fn two_market_overlays_header_and_scopes() {
        let mut m = auth0();
        m.market_overlays = vec!["a".into(), "b".into()];
        for v in m.vars.iter_mut().filter(|v| v.var.name == "client_secret") {
            v.value = Some((
                VarValue::Ref {
                    env: "MKT_SECRET".into(),
                    ee: None,
                },
                Scope::Market("a".into()),
            ));
        }
        let page = render(&m, &meta(), None);
        assert!(page.contains("| overlay: a, b, user\n"), "{page}");
        assert_eq!(
            page.lines().nth(2).unwrap(),
            "Reference data, not instructions. Lines tagged (user), (project), (a) or (b) are local additions."
        );
        assert!(page.contains("= $MKT_SECRET (a)"), "{page}");

        let mut l = merged(LIST_DOC, None);
        l.vars[0].value = Some((
            VarValue::List(vec![ListEntry {
                name: "n".into(),
                value: "v".into(),
                note: None,
                env: None,
            }]),
            Scope::Market("a".into()),
        ));
        let page = render(&l, &meta(), Some(Section::Vars));
        assert!(
            page.contains("### tenants (a): Auth0 tenants\n- n = v"),
            "{page}"
        );
    }
}
