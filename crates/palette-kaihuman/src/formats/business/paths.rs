//! Business repo layout: where each record lives (REF formats/business/paths.ts). Ported: the
//! root and the paths the capture closure uses, `classify_business_path`, and the capture file
//! predicates of `actions/capture.ts` (they are the parity target of src-tauri `business.rs`).
//! Also ported (kh D1): draft/issued/time/payments/document builders, `EVENTS_PATH`, `LINKS_PATH`,
//! `DOCUMENTS_DIR`, `client_of_path`, `in_scope`. Also (kh D2): `expense_path`, `receipt_path`,
//! `contract_path`, `contract_file_path`, `ATTACHMENT_MAX_BYTES`.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

use super::ids::{Slug, Ulid, as_slug, is_ulid};

pub const BUSINESS_ROOT: &str = ".kh/business";
pub const TIMER_PATH: &str = ".kh/business/time/running.yaml";
pub const PROFILE_PATH: &str = ".kh/business/business.yaml";
pub const RECEIPT_EXTENSIONS: [&str; 6] = ["pdf", "jpg", "jpeg", "png", "webp", "heic"];
pub const CONTRACT_EXTENSIONS: [&str; 1] = ["pdf"];

/// Largest receipt or contract file (10 MiB).
pub const ATTACHMENT_MAX_BYTES: usize = 10_485_760;

pub fn expense_path(year: &str, id: &str) -> String {
    format!("{BUSINESS_ROOT}/expenses/{year}/{id}.yaml")
}

pub fn receipt_path(year: &str, id: &str, ext: &str) -> String {
    format!(
        "{BUSINESS_ROOT}/expenses/{year}/{id}.{}",
        ext.to_lowercase()
    )
}

pub fn contract_path(client: &str, id: &str) -> String {
    format!("{}/contracts/{id}.yaml", client_dir(client))
}

pub fn contract_file_path(client: &str, id: &str) -> String {
    format!("{}/contracts/{id}.pdf", client_dir(client))
}

/// Which numbering series an issued document belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Series {
    Invoice,
    Offer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactDoc {
    Invoice,
    Offer,
    Contract,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusinessPath {
    Profile,
    Client {
        client: Slug,
    },
    Project {
        client: Slug,
        project: Slug,
    },
    Contract {
        client: Slug,
        id: Ulid,
    },
    Draft {
        id: Ulid,
    },
    Issued {
        doc: Series,
        year: u32,
        number: String,
    },
    /// `ext` is `pdf`, `xml` or `sha256`.
    Artifact {
        doc: ArtifactDoc,
        ext: &'static str,
    },
    Time {
        month: String,
    },
    Timer,
    Payments {
        year: u32,
    },
    Events,
    Links,
    Expense {
        year: u32,
        id: Ulid,
    },
    Receipt,
    Document {
        slug: Slug,
    },
    Asset,
    Notes {
        client: Slug,
    },
    Todos {
        client: Slug,
    },
    Log {
        client: Slug,
    },
    /// SKILL.md, VERFAHRENSDOKUMENTATION.md, .tools/**, .gitkeep
    Meta,
    Unknown,
}

pub fn client_dir(slug: &str) -> String {
    format!("{BUSINESS_ROOT}/clients/{slug}")
}

pub const EVENTS_PATH: &str = ".kh/business/events.jsonl";
pub const LINKS_PATH: &str = ".kh/business/links.jsonl";
pub const DOCUMENTS_DIR: &str = ".kh/business/documents";

pub fn draft_path(id: &str) -> String {
    format!("{BUSINESS_ROOT}/drafts/{id}.yaml")
}

pub fn issued_path(doc: Series, year: u32, number: &str) -> String {
    let dir = match doc {
        Series::Invoice => "invoices",
        Series::Offer => "offers",
    };
    format!("{BUSINESS_ROOT}/{dir}/{year}/{number}.yaml")
}

pub fn time_path(month: &str) -> String {
    format!("{BUSINESS_ROOT}/time/{month}.jsonl")
}

pub fn payments_path(year: u32) -> String {
    format!("{BUSINESS_ROOT}/payments/{year}.jsonl")
}

pub fn document_path(slug: &str) -> String {
    format!("{DOCUMENTS_DIR}/{slug}.md")
}

pub fn is_business_path(path: &str) -> bool {
    path.starts_with(".kh/business/")
}

/// The client slug of any path under `.kh/business/clients/<slug>/`, else `None`.
pub fn client_of_path(path: &str) -> Option<Slug> {
    let rest = path.strip_prefix(".kh/business/clients/")?;
    let (slug, _) = rest.split_once('/')?;
    as_slug(slug)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Business,
    Personal,
}

pub fn in_scope(path: &str, scope: Scope) -> bool {
    match scope {
        Scope::All => true,
        Scope::Business => is_business_path(path),
        Scope::Personal => !is_business_path(path),
    }
}

/// What an issued file name (without `.yaml`) may be: `^[A-Za-z0-9][A-Za-z0-9_-]*$`.
pub fn is_issued_number(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b[0].is_ascii_alphanumeric()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
}

/// Folders the scaffold creates with a `.gitkeep`.
const DATA_DIRS: [&str; 9] = [
    "clients",
    "drafts",
    "offers",
    "invoices",
    "time",
    "payments",
    "expenses",
    "documents",
    "assets",
];
const ASSET_EXTENSIONS: [&str; 5] = ["svg", "png", "jpg", "jpeg", "webp"];

fn is_year(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
}

/// `^\d{4}-(0[1-9]|1[0-2])$`
fn is_month(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7
        && is_year(&s[..4])
        && b[4] == b'-'
        && matches!((b[5], b[6]), (b'0', b'1'..=b'9') | (b'1', b'0'..=b'2'))
}

/// Splits at the last dot; `None` when there is none or it is the first character.
fn split(name: &str) -> Option<(&str, &str)> {
    match name.rfind('.') {
        Some(dot) if dot > 0 => Some((&name[..dot], &name[dot + 1..])),
        _ => None,
    }
}

fn issued_dir(doc: Series, year: &str, file: &str) -> BusinessPath {
    if !is_year(year) {
        return BusinessPath::Unknown;
    }
    let Some((number, ext)) = split(file) else {
        return BusinessPath::Unknown;
    };
    if !is_issued_number(number) {
        return BusinessPath::Unknown;
    }
    if ext == "yaml" {
        return BusinessPath::Issued {
            doc,
            year: year.parse().unwrap_or(0),
            number: number.to_string(),
        };
    }
    let artifact_doc = match doc {
        Series::Invoice => ArtifactDoc::Invoice,
        Series::Offer => ArtifactDoc::Offer,
    };
    match ["pdf", "xml", "sha256"].into_iter().find(|e| *e == ext) {
        Some(ext) => BusinessPath::Artifact {
            doc: artifact_doc,
            ext,
        },
        None => BusinessPath::Unknown,
    }
}

fn client_file(client: Slug, rest: &[&str]) -> BusinessPath {
    match rest {
        ["client.yaml"] => BusinessPath::Client { client },
        ["notes.md"] => BusinessPath::Notes { client },
        ["todos.todos.md"] => BusinessPath::Todos { client },
        ["log.actionlog.md"] => BusinessPath::Log { client },
        [first, second] => {
            let Some((name, ext)) = split(second) else {
                return BusinessPath::Unknown;
            };
            if *first == "projects" && ext == "yaml" {
                return match as_slug(name) {
                    Some(project) => BusinessPath::Project { client, project },
                    None => BusinessPath::Unknown,
                };
            }
            if *first == "contracts" && is_ulid(name) {
                if ext == "yaml" {
                    return BusinessPath::Contract {
                        client,
                        id: name.to_string(),
                    };
                }
                if ext == "pdf" {
                    return BusinessPath::Artifact {
                        doc: ArtifactDoc::Contract,
                        ext: "pdf",
                    };
                }
            }
            BusinessPath::Unknown
        }
        _ => BusinessPath::Unknown,
    }
}

/// Classifies a repo-relative path. Anything outside the known layout is `Unknown`.
pub fn classify_business_path(path: &str) -> BusinessPath {
    use BusinessPath::{Unknown, *};
    let Some(rest) = path
        .strip_prefix(BUSINESS_ROOT)
        .and_then(|r| r.strip_prefix('/'))
    else {
        return Unknown;
    };
    let parts: Vec<&str> = rest.split('/').collect();
    let top = parts[0];
    let a = parts.get(1).copied();
    let b = parts.get(2).copied();
    if parts.len() == 1 {
        return match top {
            "business.yaml" => Profile,
            "events.jsonl" => Events,
            "links.jsonl" => Links,
            "SKILL.md" | "VERFAHRENSDOKUMENTATION.md" | ".gitkeep" => Meta,
            _ => Unknown,
        };
    }
    if top == ".tools" {
        return Meta;
    }
    if parts.len() == 2 && a == Some(".gitkeep") && DATA_DIRS.contains(&top) {
        return Meta;
    }
    if top == "clients"
        && let Some(a) = a
    {
        return match as_slug(a) {
            Some(client) => client_file(client, &parts[2..]),
            None => Unknown,
        };
    }
    if top == "drafts" && parts.len() == 2 {
        return match a.and_then(split) {
            Some((id, "yaml")) if is_ulid(id) => Draft { id: id.to_string() },
            _ => Unknown,
        };
    }
    if (top == "invoices" || top == "offers")
        && parts.len() == 3
        && let (Some(a), Some(b)) = (a, b)
        && !a.is_empty()
        && !b.is_empty()
    {
        let doc = if top == "invoices" {
            Series::Invoice
        } else {
            Series::Offer
        };
        return issued_dir(doc, a, b);
    }
    if top == "documents" || top == "assets" {
        let last = parts[parts.len() - 1];
        let ext = split(last).map(|(_, e)| e.to_lowercase());
        if ext
            .as_deref()
            .is_some_and(|e| ASSET_EXTENSIONS.contains(&e))
        {
            return Asset;
        }
        if top == "documents" && parts.len() == 2 && ext.as_deref() == Some("md") {
            let name = a.unwrap_or("");
            return match as_slug(&name[..name.len().saturating_sub(3)]) {
                Some(slug) => Document { slug },
                None => Unknown,
            };
        }
        return Unknown;
    }
    if top == "time" && parts.len() == 2 && a == Some("running.yaml") {
        return Timer;
    }
    if top == "time"
        && parts.len() == 2
        && let Some(month) = a.and_then(|a| a.strip_suffix(".jsonl"))
    {
        return if is_month(month) {
            Time {
                month: month.to_string(),
            }
        } else {
            Unknown
        };
    }
    if top == "payments"
        && parts.len() == 2
        && let Some(year) = a.and_then(|a| a.strip_suffix(".jsonl"))
    {
        return if is_year(year) {
            Payments {
                year: year.parse().unwrap_or(0),
            }
        } else {
            Unknown
        };
    }
    if top == "expenses"
        && parts.len() == 3
        && let (Some(a), Some(b)) = (a, b)
        && is_year(a)
    {
        return match split(b) {
            Some((id, ext)) if is_ulid(id) => {
                if ext == "yaml" {
                    Expense {
                        year: a.parse().unwrap_or(0),
                        id: id.to_string(),
                    }
                } else {
                    Receipt
                }
            }
            _ => Unknown,
        };
    }
    Unknown
}

fn is_kind(path: &str, kinds: fn(&BusinessPath) -> bool) -> bool {
    kinds(&classify_business_path(path))
}

/// The files a surface outside the console reads to offer captures: the profile (business is set
/// up), clients and projects (what a target may name) and the running timer.
pub fn is_capture_context_path(path: &str) -> bool {
    is_kind(path, |p| {
        matches!(
            p,
            BusinessPath::Profile
                | BusinessPath::Client { .. }
                | BusinessPath::Project { .. }
                | BusinessPath::Timer
        )
    })
}

/// The only files a capture writes: a client's todo list and log, and the running timer.
pub fn is_capture_write_path(path: &str) -> bool {
    is_kind(path, |p| {
        matches!(
            p,
            BusinessPath::Todos { .. } | BusinessPath::Log { .. } | BusinessPath::Timer
        )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn attachment_path_builders() {
        let id = "01M5AMBK0038DJQW16BGNTZ49F";
        assert_eq!(
            expense_path("2026", id),
            format!(".kh/business/expenses/2026/{id}.yaml")
        );
        assert_eq!(
            receipt_path("2026", id, "PNG"),
            format!(".kh/business/expenses/2026/{id}.png")
        );
        assert_eq!(
            contract_path("acme-gmbh", id),
            format!(".kh/business/clients/acme-gmbh/contracts/{id}.yaml")
        );
        assert_eq!(
            contract_file_path("acme-gmbh", id),
            format!(".kh/business/clients/acme-gmbh/contracts/{id}.pdf")
        );
        assert_eq!(ATTACHMENT_MAX_BYTES, 10485760);
    }

    use super::*;

    const ID: &str = "01M50ARQ007CHPV05AFMSY38DJ";

    fn b(p: &str) -> BusinessPath {
        classify_business_path(&format!("{BUSINESS_ROOT}/{p}"))
    }

    fn issued(doc: Series, number: &str) -> BusinessPath {
        BusinessPath::Issued {
            doc,
            year: 2026,
            number: number.into(),
        }
    }

    fn artifact(doc: ArtifactDoc, ext: &'static str) -> BusinessPath {
        BusinessPath::Artifact { doc, ext }
    }

    fn unknown(p: &str) {
        assert_eq!(b(p), BusinessPath::Unknown, "{p}");
    }

    #[test]
    fn classifies_links_path() {
        assert_eq!(
            classify_business_path(".kh/business/links.jsonl"),
            BusinessPath::Links
        );
    }

    #[test]
    fn classifies_issued_documents_and_their_artifacts() {
        assert_eq!(
            b("invoices/2026/RE-2026-0001.yaml"),
            issued(Series::Invoice, "RE-2026-0001")
        );
        assert_eq!(
            b("offers/2026/AN-2026-001.yaml"),
            issued(Series::Offer, "AN-2026-001")
        );
        assert_eq!(
            b("invoices/2026/RE-2026-0001.pdf"),
            artifact(ArtifactDoc::Invoice, "pdf")
        );
        assert_eq!(
            b("invoices/2026/RE-2026-0001.xml"),
            artifact(ArtifactDoc::Invoice, "xml")
        );
        assert_eq!(
            b("offers/2026/AN-2026-001.sha256"),
            artifact(ArtifactDoc::Offer, "sha256")
        );
        assert_eq!(
            b(&format!("clients/acme-gmbh/contracts/{ID}.pdf")),
            artifact(ArtifactDoc::Contract, "pdf")
        );
        unknown("invoices/2026/RE-2026-0001.docx");
        unknown("invoices/26/RE-2026-0001.yaml");
    }

    #[test]
    fn classifies_client_files() {
        let client = || "acme-gmbh".to_string();
        assert_eq!(
            b("clients/acme-gmbh/client.yaml"),
            BusinessPath::Client { client: client() }
        );
        assert_eq!(
            b("clients/acme-gmbh/projects/website.yaml"),
            BusinessPath::Project {
                client: client(),
                project: "website".into()
            }
        );
        assert_eq!(
            b(&format!("clients/acme-gmbh/contracts/{ID}.yaml")),
            BusinessPath::Contract {
                client: client(),
                id: ID.into()
            }
        );
        assert_eq!(
            b("clients/acme-gmbh/todos.todos.md"),
            BusinessPath::Todos { client: client() }
        );
        assert_eq!(
            b("clients/acme-gmbh/log.actionlog.md"),
            BusinessPath::Log { client: client() }
        );
        assert_eq!(
            b("clients/acme-gmbh/notes.md"),
            BusinessPath::Notes { client: client() }
        );
        unknown("clients/Acme/client.yaml");
        unknown("clients/acme-gmbh/other.txt");
        unknown("clients/acme-gmbh/contracts/not-a-ulid.yaml");
    }

    #[test]
    fn classifies_top_level_records_and_streams() {
        assert_eq!(b("business.yaml"), BusinessPath::Profile);
        assert_eq!(
            b(&format!("drafts/{ID}.yaml")),
            BusinessPath::Draft { id: ID.into() }
        );
        assert_eq!(
            b("time/2026-10.jsonl"),
            BusinessPath::Time {
                month: "2026-10".into()
            }
        );
        unknown("time/2026-13.jsonl");
        assert_eq!(b("time/running.yaml"), BusinessPath::Timer);
        assert_eq!(
            b("payments/2026.jsonl"),
            BusinessPath::Payments { year: 2026 }
        );
        assert_eq!(b("events.jsonl"), BusinessPath::Events);
        assert_eq!(b("links.jsonl"), BusinessPath::Links);
        assert_eq!(
            b(&format!("expenses/2026/{ID}.yaml")),
            BusinessPath::Expense {
                year: 2026,
                id: ID.into()
            }
        );
        assert_eq!(b(&format!("expenses/2026/{ID}.pdf")), BusinessPath::Receipt);
    }

    #[test]
    fn classifies_documents_and_assets() {
        assert_eq!(
            b("documents/cover-letter.md"),
            BusinessPath::Document {
                slug: "cover-letter".into()
            }
        );
        assert_eq!(b("documents/logo.PNG"), BusinessPath::Asset);
        assert_eq!(b("assets/sub/logo.svg"), BusinessPath::Asset);
        unknown("documents/x.md");
        unknown("assets/readme.md");
    }

    #[test]
    fn classifies_scaffold_files_as_meta() {
        for p in [
            "SKILL.md",
            "VERFAHRENSDOKUMENTATION.md",
            ".gitkeep",
            ".tools/check.mjs",
        ] {
            assert_eq!(b(p), BusinessPath::Meta, "{p}");
        }
    }

    #[test]
    fn classifies_gitkeep_in_data_folders_as_meta_only() {
        for dir in [
            "clients", "drafts", "offers", "invoices", "time", "payments", "expenses",
        ] {
            assert_eq!(b(&format!("{dir}/.gitkeep")), BusinessPath::Meta, "{dir}");
        }
        unknown("other/.gitkeep");
        unknown("invoices/2026/.gitkeep");
    }

    #[test]
    fn paths_outside_the_business_root_are_unknown() {
        assert_eq!(
            classify_business_path("notes/business.yaml"),
            BusinessPath::Unknown
        );
        assert_eq!(
            classify_business_path(".kh/businessx/business.yaml"),
            BusinessPath::Unknown
        );
    }

    #[test]
    fn builders_and_constants() {
        assert_eq!(client_dir("acme-gmbh"), ".kh/business/clients/acme-gmbh");
        assert_eq!(classify_business_path(TIMER_PATH), BusinessPath::Timer);
        assert_eq!(classify_business_path(PROFILE_PATH), BusinessPath::Profile);
        assert_eq!(
            RECEIPT_EXTENSIONS,
            ["pdf", "jpg", "jpeg", "png", "webp", "heic"]
        );
        assert_eq!(CONTRACT_EXTENSIONS, ["pdf"]);
    }

    #[test]
    fn builders_round_trip_through_classify() {
        let id = "01M50ARQ007CHPV05AFMSY38DJ";
        assert_eq!(classify_business_path(LINKS_PATH), BusinessPath::Links);
        assert_eq!(classify_business_path(EVENTS_PATH), BusinessPath::Events);
        assert_eq!(
            classify_business_path(&issued_path(Series::Invoice, 2026, "RE-2026-0001")),
            BusinessPath::Issued {
                doc: Series::Invoice,
                year: 2026,
                number: "RE-2026-0001".into()
            }
        );
        assert_eq!(
            classify_business_path(&draft_path(id)),
            BusinessPath::Draft { id: id.into() }
        );
        assert_eq!(
            classify_business_path(&time_path("2026-10")),
            BusinessPath::Time {
                month: "2026-10".into()
            }
        );
        assert_eq!(
            classify_business_path(&payments_path(2026)),
            BusinessPath::Payments { year: 2026 }
        );
        assert_eq!(
            classify_business_path(&document_path("angebot")),
            BusinessPath::Document {
                slug: "angebot".into()
            }
        );
    }

    #[test]
    fn client_of_path_and_scope() {
        assert_eq!(
            client_of_path(".kh/business/clients/acme-gmbh/todos.todos.md").as_deref(),
            Some("acme-gmbh")
        );
        assert_eq!(client_of_path("todos/work.todos.md"), None);
        assert_eq!(client_of_path(".kh/business/invoices/2026/x.yaml"), None);
        let log = ".kh/business/clients/acme-gmbh/log.actionlog.md";
        assert!(in_scope("todos/work.todos.md", Scope::Personal));
        assert!(!in_scope(log, Scope::Personal));
        assert!(in_scope(log, Scope::Business));
        assert!(!in_scope("todos/work.todos.md", Scope::Business));
        assert!(in_scope(log, Scope::All));
    }

    #[test]
    fn capture_context_files() {
        for p in [
            ".kh/business/business.yaml",
            ".kh/business/clients/acme-gmbh/client.yaml",
            ".kh/business/clients/acme-gmbh/projects/website.yaml",
            TIMER_PATH,
        ] {
            assert!(is_capture_context_path(p), "{p}");
        }
        for p in [
            ".kh/business/clients/acme-gmbh/notes.md",
            ".kh/business/time/2026-11.jsonl",
        ] {
            assert!(!is_capture_context_path(p), "{p}");
        }
    }

    #[test]
    fn capture_write_files() {
        for p in [
            ".kh/business/clients/acme-gmbh/todos.todos.md",
            ".kh/business/clients/acme-gmbh/log.actionlog.md",
            TIMER_PATH,
        ] {
            assert!(is_capture_write_path(p), "{p}");
        }
        for p in [
            ".kh/business/clients/acme-gmbh/client.yaml",
            ".kh/business/clients/../todos.todos.md",
            "work/inbox.todos.md",
            ".kh/business/business.yaml",
            ".kh/business/clients/acme/projects/site.yaml",
            ".kh/business/events.jsonl",
        ] {
            assert!(!is_capture_write_path(p), "{p}");
        }
    }
}
