//! Client actions (REF formats/business/actions/clients.ts): `slugify_name`, `create_client`,
//! `create_project`, `add_client_todo`, `add_client_log`. All of clients.ts.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7). `now` is Unix milliseconds.

use serde_json::Value;

use crate::formats::business::ids::as_slug;
use crate::formats::business::records::{Client, Project, RecordKind, key_order};
use crate::formats::business::validate::{validate_client, validate_project};
use crate::formats::business::yaml::stringify_yaml;
use crate::formats::ideas::slugify_words;

use crate::formats::action_log::{append_action, parse_action_log};
use crate::formats::business::issue::{Action, ActionOutput, TextChanges, refuse};
use crate::formats::business::paths::client_dir;
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate_kit::{Issue, js_trim};
use crate::formats::entries::{
    ActionLogEntryInput, TodoEntry, add_action_log_entry, add_todo_entry, split_inline_tags,
};

/// The slug a client or project name suggests (the ideas rule), or `None` when the name has
/// fewer than two letters or digits: the form then asks for a slug instead of inventing one.
pub fn slugify_name(name: &str) -> Option<String> {
    as_slug(&slugify_words(name))
}

/// `client.slug` is the folder, so it is not part of the file.
fn without_slug<T: serde::Serialize>(record: &T) -> Value {
    let mut v = serde_json::to_value(record).expect("records serialize");
    if let Value::Object(m) = &mut v {
        m.remove("slug");
    }
    v
}

pub fn create_client(repo: &BusinessRepo, client: &Client) -> Action {
    if repo.clients.iter().any(|c| c.slug == client.slug) {
        return Err(refuse(
            "slug",
            format!("A client \"{}\" already exists.", client.slug),
        ));
    }
    let body = without_slug(client);
    validate_client(&body, &client.slug)?;
    Ok(ActionOutput {
        changes: TextChanges::from([(
            format!("{}/client.yaml", client_dir(&client.slug)),
            Some(stringify_yaml(&body, &key_order(RecordKind::Client))),
        )]),
        message: format!("business: new client {}", client.slug),
    })
}

pub fn create_project(repo: &BusinessRepo, project: &Project) -> Action {
    if !repo.clients.iter().any(|c| c.slug == project.client) {
        return Err(refuse(
            "client",
            format!("unknown client \"{}\"", project.client),
        ));
    }
    if repo
        .projects
        .iter()
        .any(|p| p.client == project.client && p.slug == project.slug)
    {
        return Err(refuse(
            "slug",
            format!(
                "A project \"{}\" already exists for {}.",
                project.slug, project.client
            ),
        ));
    }
    let body = without_slug(project);
    validate_project(&body, &project.slug, &project.client)?;
    Ok(ActionOutput {
        changes: TextChanges::from([(
            format!(
                "{}/projects/{}.yaml",
                client_dir(&project.client),
                project.slug
            ),
            Some(stringify_yaml(&body, &key_order(RecordKind::Project))),
        )]),
        message: format!(
            "business: new project {} for {}",
            project.slug, project.client
        ),
    })
}

/// An existing file is kept byte for byte: re-serialising would drop headings, prose and blank
/// lines.
fn append_to(existing: Option<&str>, block: &str) -> String {
    match existing {
        None => block.to_string(),
        Some(e) => {
            let sep = if e.is_empty() || e.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            format!("{e}{sep}{block}")
        }
    }
}

fn log_content(existing: Option<&str>, description: &str, now_ms: i64) -> Result<String, Issue> {
    let Some(existing) = existing else {
        let entry = ActionLogEntryInput {
            description: description.to_string(),
            tags: vec![],
        };
        return add_action_log_entry("", &entry, now_ms)
            .map_err(|e| Issue::new("text", e.to_string()));
    };
    let added = append_action(&parse_action_log(""), js_trim(description), &[], now_ms);
    let Some(entry) = added.entries.first() else {
        return Err(Issue::new("text", "Enter some text."));
    };
    Ok(append_to(
        Some(existing),
        &format!("- {} {}\n", entry.timestamp, entry.description),
    ))
}

fn refusal(repo: &BusinessRepo, client: &str, text: &str) -> Option<Vec<Issue>> {
    if !repo.clients.iter().any(|c| c.slug == client) {
        return Some(refuse("client", format!("unknown client \"{client}\"")));
    }
    js_trim(text)
        .is_empty()
        .then(|| refuse("text", "Enter some text."))
}

/// `todos_text` is the file's current text, or `None` when the client has no todo file yet.
pub fn add_client_todo(
    repo: &BusinessRepo,
    todos_text: Option<&str>,
    client: &str,
    text: &str,
    now_ms: i64,
) -> Action {
    if let Some(issues) = refusal(repo, client, text) {
        return Err(issues);
    }
    // `#tags` alone leave no text, which `add_todo_entry` refuses.
    if split_inline_tags(text).0.is_empty() {
        return Err(refuse("text", "Enter some text."));
    }
    let entry = TodoEntry {
        text: text.to_string(),
        ..TodoEntry::default()
    };
    // On an empty file the helper writes just the new item (two lines), no group tags.
    let block = add_todo_entry("", &entry, now_ms).map_err(|e| refuse("text", e.to_string()))?;
    Ok(ActionOutput {
        changes: TextChanges::from([(
            format!("{}/todos.todos.md", client_dir(client)),
            Some(append_to(todos_text, &block)),
        )]),
        message: format!("business: todo for {client}"),
    })
}

/// `log_text` is the file's current text, or `None` when the client has no log yet.
pub fn add_client_log(
    repo: &BusinessRepo,
    log_text: Option<&str>,
    client: &str,
    text: &str,
    now_ms: i64,
) -> Action {
    if let Some(issues) = refusal(repo, client, text) {
        return Err(issues);
    }
    let content = log_content(log_text, text, now_ms).map_err(|i| vec![i])?;
    Ok(ActionOutput {
        changes: TextChanges::from([(
            format!("{}/log.actionlog.md", client_dir(client)),
            Some(content),
        )]),
        message: format!("business: log for {client}"),
    })
}

#[cfg(test)]
mod tests {
    use crate::formats::action_log::parse_action_log;
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};
    use crate::formats::todos::parse_todos;

    use super::*;

    const DIR: &str = ".kh/business/clients";

    /// Local 2026-11-02 09:05:07 as Unix ms, like `new Date(2026, 10, 2, 9, 5, 7)`.
    fn now() -> i64 {
        jiff::civil::date(2026, 11, 2)
            .at(9, 5, 7, 0)
            .to_zoned(jiff::tz::TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn repo() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    fn nl(s: &str) -> String {
        if s.ends_with('\n') {
            s.to_string()
        } else {
            format!("{s}\n")
        }
    }

    fn change(a: Action, path: &str) -> (String, String) {
        let out = a.expect("expected ok");
        (out.changes[path].clone().unwrap_or_default(), out.message)
    }

    #[test]
    fn appends_one_log_line_and_keeps_the_old_text() {
        for old in [
            "# Acme log\n\nCalls go here.\n\n- 2026-10-01 08:00:00 Earlier\n",
            "# Acme log\n\nProse.\n- 2026-10-01 08:00:00 Earlier",
            "",
        ] {
            let a = add_client_log(
                &repo(),
                Some(old),
                "acme-gmbh",
                "Called about the offer",
                now(),
            );
            let (text, message) = change(a, &format!("{DIR}/acme-gmbh/log.actionlog.md"));
            let prefix = if old.is_empty() {
                String::new()
            } else {
                nl(old)
            };
            assert!(text.starts_with(&prefix), "{old:?}");
            assert_eq!(
                &text[prefix.len()..],
                "- 2026-11-02 09:05:07 Called about the offer\n",
                "{old:?}"
            );
            let entries = parse_action_log(&text).entries;
            assert_eq!(
                entries.last().map(|e| e.description.as_str()),
                Some("Called about the offer")
            );
            assert_eq!(message, "business: log for acme-gmbh");
        }
    }

    #[test]
    fn appends_one_todo_item_and_keeps_the_old_text() {
        for old in [
            "# Acme todos\n\nSome prose.\n\n- [ ] Earlier, no tags\n",
            "# Acme todos\n- [ ] Earlier, no tags",
            "",
        ] {
            let a = add_client_todo(
                &repo(),
                Some(old),
                "acme-gmbh",
                "Send invoice #billing",
                now(),
            );
            let (text, message) = change(a, &format!("{DIR}/acme-gmbh/todos.todos.md"));
            let prefix = if old.is_empty() {
                String::new()
            } else {
                nl(old)
            };
            assert!(text.starts_with(&prefix), "{old:?}");
            let added = &text[prefix.len()..];
            assert!(
                added.starts_with("- [ ] Send invoice #billing\n"),
                "{added:?}"
            );
            assert!(
                added.split('\n').filter(|l| !l.is_empty()).count() <= 2,
                "{added:?}"
            );
            let before = parse_todos(old).items.len();
            let after = parse_todos(&text).items;
            assert_eq!(after.len(), before + 1);
            // A `# heading` makes the parser add a group tag on read; the file itself is untouched.
            let last = after.last().unwrap();
            assert_eq!(last.text, "Send invoice");
            assert!(last.tags.contains(&"billing".to_string()));
            assert_eq!(message, "business: todo for acme-gmbh");
        }
    }

    #[test]
    fn creates_the_files_when_missing() {
        let t = add_client_todo(&repo(), None, "acme-gmbh", "First", now());
        let l = add_client_log(&repo(), None, "acme-gmbh", "First", now());
        assert!(t.is_ok());
        let (log, _) = change(l, &format!("{DIR}/acme-gmbh/log.actionlog.md"));
        assert!(log.contains("First"));
    }

    #[test]
    fn refuses_an_unknown_client_and_empty_text() {
        let path_of = |a: Action| a.unwrap_err()[0].path.clone();
        assert_eq!(
            path_of(add_client_todo(&repo(), None, "nobody", "x", now())),
            "client"
        );
        assert_eq!(
            path_of(add_client_log(&repo(), None, "acme-gmbh", "  ", now())),
            "text"
        );
        assert_eq!(
            path_of(add_client_todo(&repo(), None, "acme-gmbh", "#only", now())),
            "text"
        );
    }

    fn new_client() -> Client {
        use crate::formats::business::records::{Address, ClientContact};
        Client {
            slug: "neu-gmbh".into(),
            name: "Neu GmbH".into(),
            address: Address {
                street: "Weg 1".into(),
                postcode: "10115".into(),
                city: "Berlin".into(),
                country: "DE".into(),
            },
            vat_id: None,
            buyer_reference: None,
            leitweg_id: None,
            electronic_address: None,
            contacts: vec![ClientContact {
                name: "Max".into(),
                email: Some("max@neu.example".into()),
                phone: None,
                role: None,
            }],
            payment_terms_days: None,
            language: None,
            currency: None,
            stage: "lead".into(),
            tags: None,
        }
    }

    fn new_project() -> Project {
        use crate::formats::business::records::{Rate, Retainer};
        Project {
            slug: "relaunch".into(),
            client: "acme-gmbh".into(),
            name: "Relaunch".into(),
            status: "active".into(),
            rate: Some(Rate {
                per_: "hour".into(),
                amount: 9000,
            }),
            fixed_price: None,
            budget_minutes: None,
            budget_amount: None,
            retainer: Some(Retainer {
                amount: 50000,
                interval: "monthly".into(),
                next_date: "2026-12-01".into(),
                description: "Care".into(),
            }),
        }
    }

    fn first_path(a: &Action) -> &str {
        &a.as_ref().unwrap_err()[0].path
    }

    fn reloaded(out: &ActionOutput) -> BusinessRepo {
        let mut files = fixture_repo();
        for (k, v) in &out.changes {
            if let Some(v) = v {
                files.insert(k.clone(), v.clone());
            }
        }
        load_business_repo(&files, &[])
    }

    #[test]
    fn slugify_name_uses_the_ideas_rule() {
        assert_eq!(
            slugify_name("Müller & Söhne GmbH").as_deref(),
            Some("muller-sohne-gmbh")
        );
        assert_eq!(slugify_name("!"), None);
        assert_eq!(slugify_name(""), None);
    }

    #[test]
    fn create_client_refuses_an_existing_slug_and_an_invalid_record() {
        let existing = Client {
            slug: "acme-gmbh".into(),
            ..new_client()
        };
        assert_eq!(first_path(&create_client(&repo(), &existing)), "slug");
        let nameless = Client {
            name: String::new(),
            ..new_client()
        };
        assert_eq!(first_path(&create_client(&repo(), &nameless)), "name");
    }

    #[test]
    fn create_client_writes_yaml_that_loads_with_no_findings() {
        let out = create_client(&repo(), &new_client()).unwrap();
        assert_eq!(out.message, "business: new client neu-gmbh");
        assert_eq!(
            out.changes.keys().collect::<Vec<_>>(),
            [&format!("{DIR}/neu-gmbh/client.yaml")]
        );
        let loaded = reloaded(&out);
        let got = loaded.clients.iter().find(|c| c.slug == "neu-gmbh");
        assert_eq!(got, Some(&new_client()));
        assert_eq!(loaded.findings, repo().findings);
    }

    #[test]
    fn create_project_writes_the_file_and_it_loads_again() {
        let out = create_project(&repo(), &new_project()).unwrap();
        assert_eq!(out.message, "business: new project relaunch for acme-gmbh");
        assert_eq!(
            out.changes.keys().collect::<Vec<_>>(),
            [&format!("{DIR}/acme-gmbh/projects/relaunch.yaml")]
        );
        let loaded = reloaded(&out);
        let got = loaded.projects.iter().find(|p| p.slug == "relaunch");
        assert_eq!(got, Some(&new_project()));
        assert_eq!(loaded.findings, repo().findings);
    }

    #[test]
    fn create_project_refuses_existing_slug_unknown_client_and_invalid_record() {
        let r = repo();
        let existing = r.projects[0].clone();
        assert_eq!(first_path(&create_project(&r, &existing)), "slug");
        let nobody = Project {
            client: "nobody".into(),
            ..new_project()
        };
        assert_eq!(first_path(&create_project(&r, &nobody)), "client");
        let bad = Project {
            rate: Some(crate::formats::business::records::Rate {
                per_: "hour".into(),
                amount: -1,
            }),
            ..new_project()
        };
        assert!(create_project(&r, &bad).is_err());
    }
}
