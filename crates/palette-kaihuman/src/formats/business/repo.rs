//! The loaded business folder (REF formats/business/repo.ts): every file parsed and validated,
//! one broken file never stopping the others. Ported: `BusinessRepo`, `load_business_repo`.
//! `load_business_repo_detailed` (+ `RepoCrossData`, kh D2) adds the cross-file data for check.rs.
//! Not ported: the scope helpers `clientOfPath`/`inScope`/`isBusinessPath` (see paths.rs).
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::jsonl::parse_jsonl;
use super::jurisdiction::retention_years;
use super::numbering::{DEFAULT_INVOICE, DEFAULT_OFFER, parse_number};
use super::paths::{BUSINESS_ROOT, BusinessPath, PROFILE_PATH, Series, classify_business_path};
use super::records::{
    BusinessProfile, Client, Contract, DocEvent, Draft, Expense, Issued, LinkRecord, Payment,
    Project, RunningTimer, TimeEntry,
};
use super::totals::compute_totals;
use super::validate::{
    validate_client, validate_contract, validate_draft, validate_event, validate_expense,
    validate_issued, validate_link, validate_payment, validate_profile, validate_project,
    validate_time_entry, validate_timer,
};
use super::validate_kit::{Issue, Res};
use super::yaml::parse_yaml;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

/// An issue with the file it was found in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub message: String,
    pub line: Option<usize>,
    pub file: String,
    pub level: Level,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadedIssued {
    pub path: String,
    pub doc: Issued,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientFileKind {
    Notes,
    Todos,
    Log,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientFile {
    pub client: String,
    pub kind: ClientFileKind,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentFile {
    pub slug: String,
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BusinessRepo {
    pub profile: Option<BusinessProfile>,
    pub clients: Vec<Client>,
    pub projects: Vec<Project>,
    pub contracts: Vec<Contract>,
    pub drafts: Vec<Draft>,
    pub issued: Vec<LoadedIssued>,
    pub time: Vec<TimeEntry>,
    /// The running timer, or `None` when none runs (or its file is invalid; see `findings`).
    pub timer: Option<RunningTimer>,
    pub payments: Vec<Payment>,
    pub events: Vec<DocEvent>,
    pub links: Vec<LinkRecord>,
    pub expenses: Vec<Expense>,
    pub client_files: Vec<ClientFile>,
    /// `documents/<slug>.md`, sorted by path; their content is checked when rendered.
    pub documents: Vec<DocumentFile>,
    /// Pdf/xml/sha256 and receipt paths, known from the tree alone.
    pub artifacts: BTreeSet<String>,
    pub findings: Vec<Finding>,
}

fn read_yaml<T>(text: &str, validate: impl FnOnce(&Value) -> Res<T>) -> Res<T> {
    validate(&parse_yaml(text)?)
}

struct Sink<'a> {
    findings: &'a mut Vec<Finding>,
}

impl Sink<'_> {
    fn add(&mut self, file: &str, level: Level, issue: Issue) {
        self.findings.push(Finding {
            path: issue.path,
            message: issue.message,
            line: issue.line,
            file: file.to_string(),
            level,
        });
    }

    fn issues(&mut self, file: &str, issues: Vec<Issue>) {
        for i in issues {
            self.add(file, Level::Error, i);
        }
    }

    fn fail(&mut self, file: &str, path: &str, message: impl Into<String>) {
        self.add(file, Level::Error, Issue::new(path, message));
    }

    fn same_id(&mut self, file: &str, id: &str, expected: &str) {
        if id != expected {
            self.fail(
                file,
                "id",
                format!("\"{id}\" does not match the file name \"{expected}\""),
            );
        }
    }
}

/// Parses and validates every business file; one broken file never stops the others. `files`
/// holds fetched contents; `tree_paths` lists every path in the tree, so artifacts and receipts
/// are known without fetching them.
pub fn load_business_repo(files: &BTreeMap<String, String>, tree_paths: &[String]) -> BusinessRepo {
    load_business_repo_detailed(files, tree_paths).0
}

/// What the cross-file rules of `checkBusinessRepo` need beyond the records (REF `RepoCrossData`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RepoCrossData {
    pub invoice_pattern: String,
    pub offer_pattern: String,
    /// Client slugs by path, including those whose file is invalid.
    pub clients: BTreeSet<String>,
    /// `client/project` by path, including invalid files.
    pub projects: BTreeSet<String>,
    pub issued: Vec<CrossIssued>,
    pub drafts: Vec<CrossDraft>,
    pub refs: Vec<CrossRef>,
    pub payments: Vec<CrossPayment>,
    pub doc_refs: Vec<CrossDocRef>,
}

impl RepoCrossData {
    pub fn pattern(&self, series: Series) -> &str {
        match series {
            Series::Invoice => &self.invoice_pattern,
            Series::Offer => &self.offer_pattern,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrossIssued {
    pub file: String,
    pub series: Series,
    pub year: u32,
    pub doc: Issued,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrossDraft {
    pub file: String,
    pub doc: Draft,
}

/// A client (and maybe project) a file points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossRef {
    pub file: String,
    pub line: Option<usize>,
    pub client: Option<String>,
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossPayment {
    pub file: String,
    pub line: usize,
    pub invoice: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossDocRef {
    pub file: String,
    pub line: usize,
    pub doc: String,
    pub what: &'static str,
}

/// `load_business_repo` plus the cross-file data (`loadBusinessRepoDetailed`).
pub fn load_business_repo_detailed(
    files: &BTreeMap<String, String>,
    tree_paths: &[String],
) -> (BusinessRepo, RepoCrossData) {
    let mut repo = BusinessRepo::default();
    let mut findings: Vec<Finding> = Vec::new();
    let mut sink = Sink {
        findings: &mut findings,
    };
    let prefix = format!("{BUSINESS_ROOT}/");

    let paths: BTreeSet<&String> = files
        .keys()
        .chain(tree_paths.iter())
        .filter(|p| p.starts_with(&prefix))
        .collect();

    // A receipt or contract file sits beside its record (ruling S6: one absent is an error).
    let attachment_present = |sink: &mut Sink, file: &str, field: &str, name: Option<&String>| {
        if let Some(name) = name {
            let dir = &file[..file.rfind('/').unwrap_or(0)];
            let wanted = format!("{dir}/{name}");
            if !paths.iter().any(|p| **p == wanted) {
                sink.fail(
                    file,
                    field,
                    format!("{field}: {name} is not in the repository"),
                );
            }
        }
    };

    // Profile first: numbering patterns and exemption reasons depend on it.
    match files.get(PROFILE_PATH) {
        None => {
            // In the tree but not fetched: a load failure the caller reports, not a missing file.
            if !tree_paths.iter().any(|p| p == PROFILE_PATH) {
                sink.fail(
                    PROFILE_PATH,
                    "",
                    "business.yaml is missing; default numbering patterns are used",
                );
            }
        }
        Some(text) => match read_yaml(text, validate_profile) {
            Ok(p) => repo.profile = Some(p),
            Err(issues) => sink.issues(PROFILE_PATH, issues),
        },
    }
    let numbering = repo.profile.as_ref().and_then(|p| p.numbering.as_ref());
    let pattern = |series: Series| -> String {
        match series {
            Series::Invoice => numbering
                .and_then(|n| n.invoice.clone())
                .unwrap_or_else(|| DEFAULT_INVOICE.to_string()),
            Series::Offer => numbering
                .and_then(|n| n.offer.clone())
                .unwrap_or_else(|| DEFAULT_OFFER.to_string()),
        }
    };
    let invoice_pattern = pattern(Series::Invoice);
    let offer_pattern = pattern(Series::Offer);
    let mut cross = RepoCrossData {
        invoice_pattern: invoice_pattern.clone(),
        offer_pattern: offer_pattern.clone(),
        ..RepoCrossData::default()
    };
    let cref = |file: &str, line: Option<usize>, client: &str, project: &Option<String>| CrossRef {
        file: file.to_string(),
        line,
        client: Some(client.to_string()),
        project: project.clone().filter(|p| !p.is_empty()),
    };

    for file in paths.iter() {
        let file = file.as_str();
        let p = classify_business_path(file);
        // Tree-only paths (not fetched) are listed above; only fetched files are parsed.
        let text = files.get(file);
        match p {
            BusinessPath::Profile | BusinessPath::Meta | BusinessPath::Asset => {}
            BusinessPath::Document { slug } => {
                repo.documents.push(DocumentFile {
                    slug,
                    path: file.to_string(),
                });
            }
            BusinessPath::Receipt | BusinessPath::Artifact { .. } => {
                repo.artifacts.insert(file.to_string());
            }
            BusinessPath::Notes { client } => {
                repo.client_files.push(ClientFile {
                    client,
                    kind: ClientFileKind::Notes,
                    path: file.to_string(),
                });
            }
            BusinessPath::Todos { client } => {
                repo.client_files.push(ClientFile {
                    client,
                    kind: ClientFileKind::Todos,
                    path: file.to_string(),
                });
            }
            BusinessPath::Log { client } => {
                repo.client_files.push(ClientFile {
                    client,
                    kind: ClientFileKind::Log,
                    path: file.to_string(),
                });
            }
            BusinessPath::Unknown => sink.add(
                file,
                Level::Warning,
                Issue::new("", "unrecognised file in the business folder"),
            ),
            BusinessPath::Client { client } => {
                cross.clients.insert(client.clone());
                let Some(text) = text else { continue };
                match read_yaml(text, |raw| validate_client(raw, &client)) {
                    Ok(c) => repo.clients.push(c),
                    Err(issues) => sink.issues(file, issues),
                }
            }
            BusinessPath::Project { client, project } => {
                cross.projects.insert(format!("{client}/{project}"));
                let Some(text) = text else { continue };
                match read_yaml(text, |raw| validate_project(raw, &project, &client)) {
                    Ok(pr) => repo.projects.push(pr),
                    Err(issues) => sink.issues(file, issues),
                }
            }
            BusinessPath::Contract { client, id } => {
                let Some(text) = text else { continue };
                let c = match read_yaml(text, validate_contract) {
                    Ok(c) => c,
                    Err(issues) => {
                        sink.issues(file, issues);
                        continue;
                    }
                };
                // As for expenses: writers derive the paths from client and id, so a record
                // that disagrees with its path is reported and left out.
                let before = sink.findings.len();
                sink.same_id(file, &c.id, &id);
                if c.client != client {
                    sink.fail(
                        file,
                        "client",
                        format!(
                            "client: \"{}\" does not match the folder \"{client}\"",
                            c.client
                        ),
                    );
                }
                if repo.contracts.iter().any(|x| x.id == c.id) {
                    sink.fail(
                        file,
                        "id",
                        format!("another contract already has the id {}", c.id),
                    );
                }
                if sink.findings.len() > before {
                    continue;
                }
                attachment_present(&mut sink, file, "file", c.file.as_ref());
                cross.refs.push(cref(file, None, &c.client, &None));
                repo.contracts.push(c);
            }
            BusinessPath::Draft { id } => {
                let Some(text) = text else { continue };
                match read_yaml(text, validate_draft) {
                    Err(issues) => sink.issues(file, issues),
                    Ok(d) => {
                        sink.same_id(file, &d.id, &id);
                        cross.drafts.push(CrossDraft {
                            file: file.to_string(),
                            doc: d.clone(),
                        });
                        cross.refs.push(cref(file, None, &d.client, &d.project));
                        repo.drafts.push(d);
                    }
                }
            }
            BusinessPath::Issued {
                doc: series,
                year,
                number,
            } => {
                let Some(text) = text else { continue };
                let doc = match read_yaml(text, validate_issued) {
                    Ok(d) => d,
                    Err(issues) => {
                        sink.issues(file, issues);
                        continue;
                    }
                };
                check_issued(
                    &mut sink,
                    file,
                    series,
                    year,
                    &number,
                    &doc,
                    match series {
                        Series::Invoice => &invoice_pattern,
                        Series::Offer => &offer_pattern,
                    },
                );
                cross.issued.push(CrossIssued {
                    file: file.to_string(),
                    series,
                    year,
                    doc: doc.clone(),
                });
                cross.refs.push(cref(file, None, &doc.client, &doc.project));
                repo.issued.push(LoadedIssued {
                    path: file.to_string(),
                    doc,
                });
            }
            BusinessPath::Time { .. } => {
                let Some(text) = text else { continue };
                let (entries, issues) = parse_jsonl(text, validate_time_entry);
                sink.issues(file, issues);
                for (line, v) in entries {
                    cross
                        .refs
                        .push(cref(file, Some(line), &v.client, &v.project));
                    repo.time.push(v);
                }
            }
            BusinessPath::Timer => {
                let Some(text) = text else { continue };
                match read_yaml(text, validate_timer) {
                    Ok(t) => {
                        cross.refs.push(cref(file, None, &t.client, &t.project));
                        repo.timer = Some(t);
                    }
                    Err(issues) => sink.issues(file, issues),
                }
            }
            BusinessPath::Expense { year, id } => {
                let Some(text) = text else { continue };
                let e = match read_yaml(text, validate_expense) {
                    Ok(e) => e,
                    Err(issues) => {
                        sink.issues(file, issues);
                        continue;
                    }
                };
                // Writers derive the YAML and receipt paths from id and date, so a record that
                // disagrees with its path is reported and left out: saving or deleting it would
                // miss the real file.
                let before = sink.findings.len();
                sink.same_id(file, &e.id, &id);
                if !e.date.starts_with(&format!("{year}-")) {
                    sink.fail(
                        file,
                        "date",
                        format!("date: {} is not in the year folder {year}", e.date),
                    );
                }
                if repo.expenses.iter().any(|x| x.id == e.id) {
                    sink.fail(
                        file,
                        "id",
                        format!("another expense already has the id {}", e.id),
                    );
                }
                if sink.findings.len() > before {
                    continue;
                }
                attachment_present(&mut sink, file, "receipt", e.receipt.as_ref());
                if let Some(c) = e.client.as_deref().filter(|c| !c.is_empty()) {
                    cross.refs.push(cref(file, None, c, &e.project));
                }
                repo.expenses.push(e);
            }
            BusinessPath::Payments { .. } => {
                let Some(text) = text else { continue };
                let (entries, issues) = parse_jsonl(text, validate_payment);
                sink.issues(file, issues);
                for (line, v) in entries {
                    cross.payments.push(CrossPayment {
                        file: file.to_string(),
                        line,
                        invoice: v.invoice.clone(),
                    });
                    repo.payments.push(v);
                }
            }
            BusinessPath::Events => {
                let Some(text) = text else { continue };
                let (entries, issues) = parse_jsonl(text, validate_event);
                sink.issues(file, issues);
                for (line, v) in entries {
                    cross.doc_refs.push(CrossDocRef {
                        file: file.to_string(),
                        line,
                        doc: v.doc.clone(),
                        what: "doc",
                    });
                    repo.events.push(v);
                }
            }
            BusinessPath::Links => {
                let Some(text) = text else { continue };
                let (entries, issues) = parse_jsonl(text, validate_link);
                sink.issues(file, issues);
                for (line, v) in entries {
                    cross.doc_refs.push(CrossDocRef {
                        file: file.to_string(),
                        line,
                        doc: v.doc.clone(),
                        what: "doc",
                    });
                    repo.links.push(v);
                }
            }
        }
    }
    repo.findings = findings;
    (repo, cross)
}

/// The cross-checks of one issued file: name, number pattern, year folder, series, retention and
/// the totals recomputed from the lines.
fn check_issued(
    sink: &mut Sink,
    file: &str,
    series: Series,
    year: u32,
    number: &str,
    doc: &Issued,
    pattern: &str,
) {
    if doc.number != number {
        sink.fail(
            file,
            "number",
            format!(
                "\"{}\" does not match the file name \"{number}\"",
                doc.number
            ),
        );
    }
    if parse_number(pattern, number).is_none_or(|(y, _)| y != year) {
        sink.fail(
            file,
            "number",
            format!("\"{number}\" is not a {year} number of the pattern \"{pattern}\""),
        );
    }
    if !doc.issue_date.starts_with(&format!("{year}-")) {
        sink.fail(
            file,
            "issue_date",
            format!("{} is not in the year folder {year}", doc.issue_date),
        );
    }
    if (series == Series::Offer) != (doc.kind == "offer") {
        sink.fail(
            file,
            "kind",
            if series == Series::Offer {
                format!("a {} belongs under invoices/, not offers/", doc.kind)
            } else {
                "an offer belongs under offers/, not invoices/".to_string()
            },
        );
    }
    let issue_year: i32 = doc
        .issue_date
        .get(..4)
        .and_then(|y| y.parse().ok())
        .unwrap_or(0);
    let retain_until = format!("{}-12-31", issue_year + retention_years(&doc.jurisdiction));
    if doc.retain_until != retain_until {
        sink.fail(
            file,
            "retain_until",
            format!("must be {retain_until} for {}", doc.jurisdiction),
        );
    }
    // Reasons come from the document itself: the profile's vat_regime may change later, and that
    // must not turn frozen history red. Amounts, categories and rates are still verified.
    let reasons: BTreeMap<String, String> = doc
        .totals
        .breakdown
        .iter()
        .filter_map(|b| b.exemption_reason.clone().map(|r| (b.category.clone(), r)))
        .collect();
    // A hand-edited line can overflow the amount range; that is one bad file, not a failed load.
    match compute_totals(&doc.lines, &reasons) {
        Err(e) => sink.fail(file, "totals", format!("totals cannot be computed: {e}")),
        Ok(expected) => {
            if serde_json::to_value(&expected).ok() != serde_json::to_value(&doc.totals).ok() {
                sink.fail(
                    file,
                    "totals",
                    "stored totals differ from the totals computed from the lines",
                );
            }
        }
    }
}

/// A small business folder that satisfies every rule, for the tests of this directory (the REF
/// `fixture-repo.test-helper` is not part of the port source).
#[cfg(test)]
pub(crate) mod fixture {
    use std::collections::BTreeMap;

    pub const CLIENT_PATH: &str = ".kh/business/clients/acme-gmbh/client.yaml";
    pub const INVOICE_PATH: &str = ".kh/business/invoices/2026/RE-2026-0001.yaml";
    pub const CLIENT: &str = "name: Acme GmbH
address:
  street: Hauptstrasse 5
  postcode: \"80331\"
  city: Muenchen
  country: DE
payment_terms_days: 14
stage: active
";
    pub const PROJECT: &str = "client: acme-gmbh
name: Website relaunch
status: active
rate:
  per: hour
  amount: 9500
";
    const PROFILE: &str = "name: Jana Beispiel
address:
  street: Musterweg 1
  postcode: \"10115\"
  city: Berlin
  country: DE
vat_id: DE123456789
contact:
  name: Jana Beispiel
  email: jana@example.com
bank:
  iban: DE89370400440532013000
jurisdiction: de
vat_regime: regular
currency: EUR
language: de
payment_terms_days: 14
default_vat_rate: \"19\"
";
    const CONTRACT: &str = "id: 01M52X5E00EKRX27CHPV05AFMS
client: acme-gmbh
kind: retainer
title: Maintenance
start: 2026-01-01
";
    const DRAFT: &str = "id: 01M5KA3Q00W16BGNTZ49EKRX27
kind: invoice
client: acme-gmbh
project: website
service_period:
  start: 2026-10-01
  end: 2026-10-31
lines:
  - description: Development
    quantity: \"7.5\"
    unit: HUR
    unit_price: 9500
    vat_category: S
    vat_rate: \"19\"
";
    const PARTIES: &str = "seller:
  name: Jana Beispiel
  address:
    street: Musterweg 1
    postcode: \"10115\"
    city: Berlin
    country: DE
  vat_id: DE123456789
buyer:
  name: Acme GmbH
  address:
    street: Hauptstrasse 5
    postcode: \"80331\"
    city: Muenchen
    country: DE
";
    fn invoice() -> String {
        format!(
            "number: RE-2026-0001
draft_id: 01M5KA3Q00W16BGNTZ49EKRX00
type_code: 380
issue_date: 2026-10-26
due_date: 2026-11-09
jurisdiction: de
kind: invoice
client: acme-gmbh
project: website
lines:
  - description: Development
    quantity: \"7.5\"
    unit: HUR
    unit_price: 9500
    vat_category: S
    vat_rate: \"19\"
{PARTIES}payment:
  means_code: \"58\"
  iban: DE89370400440532013000
  reference: RE-2026-0001
totals:
  net: 71250
  vat: 13538
  gross: 84788
  breakdown:
    - category: S
      rate: \"19\"
      taxable: 71250
      tax: 13538
legal_notes: []
retain_until: 2034-12-31
"
        )
    }
    fn offer() -> String {
        format!(
            "number: AN-2026-001
draft_id: 01M5KA3Q00W16BGNTZ49EKRX01
type_code: null
issue_date: 2026-09-01
jurisdiction: de
kind: offer
client: acme-gmbh
valid_until: 2026-09-30
lines:
  - description: Concept
    quantity: \"2\"
    unit: C62
    unit_price: 50000
    vat_category: S
    vat_rate: \"19\"
{PARTIES}totals:
  net: 100000
  vat: 19000
  gross: 119000
  breakdown:
    - category: S
      rate: \"19\"
      taxable: 100000
      tax: 19000
legal_notes: []
retain_until: 2034-12-31
"
        )
    }
    const EXPENSE: &str = "id: 01M55FJ500NTZ49EKRX27CHPV0
date: 2026-10-03
supplier: Hosting AG
description: Server
category: software
net: 1000
vat: 190
gross: 1190
vat_rate: \"19\"
client: acme-gmbh
";

    /// The twelve files of a complete folder, by path.
    pub fn fixture_repo() -> BTreeMap<String, String> {
        let b = ".kh/business";
        [
            (format!("{b}/business.yaml"), PROFILE.to_string()),
            (CLIENT_PATH.to_string(), CLIENT.to_string()),
            (format!("{b}/clients/acme-gmbh/projects/website.yaml"), PROJECT.to_string()),
            (format!("{b}/clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.yaml"), CONTRACT.to_string()),
            (format!("{b}/drafts/01M5KA3Q00W16BGNTZ49EKRX27.yaml"), DRAFT.to_string()),
            (INVOICE_PATH.to_string(), invoice()),
            (format!("{b}/offers/2026/AN-2026-001.yaml"), offer()),
            (
                format!("{b}/time/2026-10.jsonl"),
                "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD01\",\"date\":\"2026-10-20\",\"minutes\":450,\"client\":\"acme-gmbh\",\"project\":\"website\",\"note\":\"Implementation\",\"invoice\":\"RE-2026-0001\"}\n".to_string(),
            ),
            (
                format!("{b}/payments/2026.jsonl"),
                "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD02\",\"date\":\"2026-11-05\",\"invoice\":\"RE-2026-0001\",\"amount\":84788,\"method\":\"bank\"}\n".to_string(),
            ),
            (
                format!("{b}/events.jsonl"),
                "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD03\",\"at\":\"2026-10-26T10:00:00Z\",\"doc\":\"RE-2026-0001\",\"type\":\"sent\"}\n".to_string(),
            ),
            (
                format!("{b}/links.jsonl"),
                "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD04\",\"doc\":\"RE-2026-0001\",\"url\":\"https://example.com/d/abc\",\"created\":\"2026-10-26T10:00:00Z\"}\n".to_string(),
            ),
            (format!("{b}/expenses/2026/01M55FJ500NTZ49EKRX27CHPV0.yaml"), EXPENSE.to_string()),
        ]
        .into_iter()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::*;
    use super::*;

    const PDF: &str = ".kh/business/invoices/2026/RE-2026-0001.pdf";

    fn load(files: &BTreeMap<String, String>) -> BusinessRepo {
        load_business_repo(files, &[])
    }

    fn summary(repo: &BusinessRepo) -> Vec<(String, String, Level, String)> {
        repo.findings
            .iter()
            .map(|f| (f.file.clone(), f.path.clone(), f.level, f.message.clone()))
            .collect()
    }

    #[test]
    fn loads_the_fixture_repo_into_typed_records_without_findings() {
        let files = fixture_repo();
        let mut tree: Vec<String> = files.keys().cloned().collect();
        tree.push(PDF.to_string());
        let repo = load_business_repo(&files, &tree);
        assert_eq!(repo.findings, []);
        assert!(repo.profile.as_ref().is_some_and(|p| !p.name.is_empty()));
        assert_eq!(
            repo.clients
                .iter()
                .map(|c| c.slug.as_str())
                .collect::<Vec<_>>(),
            ["acme-gmbh"]
        );
        let mut numbers: Vec<_> = repo.issued.iter().map(|i| i.doc.number.as_str()).collect();
        numbers.sort_unstable();
        assert_eq!(numbers, ["AN-2026-001", "RE-2026-0001"]);
        assert!(
            repo.issued
                .iter()
                .all(|i| i.path.starts_with(".kh/business/"))
        );
        assert!(repo.artifacts.contains(PDF));
        assert_eq!(
            (
                repo.projects.len(),
                repo.contracts.len(),
                repo.drafts.len(),
                repo.time.len()
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(
            (
                repo.payments.len(),
                repo.events.len(),
                repo.links.len(),
                repo.expenses.len()
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(repo.time[0].minutes, 450);
    }

    #[test]
    fn lists_client_notes_todos_and_log_files_without_parsing_them() {
        let mut files = fixture_repo();
        let notes = ".kh/business/clients/acme-gmbh/notes.md";
        files.insert(notes.into(), "# notes".into());
        let repo = load(&files);
        assert!(repo.client_files.contains(&ClientFile {
            client: "acme-gmbh".into(),
            kind: ClientFileKind::Notes,
            path: notes.into(),
        }));
        assert_eq!(repo.findings, []);
    }

    #[test]
    fn keeps_loading_the_rest_when_one_file_is_broken() {
        let mut files = fixture_repo();
        files.insert(CLIENT_PATH.into(), "name: [".into());
        let repo = load(&files);
        assert_eq!(repo.clients, []);
        assert_eq!(repo.issued.len(), 2);
        assert!(
            repo.findings
                .iter()
                .any(|f| f.file == CLIENT_PATH && f.level == Level::Error)
        );
    }

    #[test]
    fn reports_an_issued_file_whose_totals_cannot_be_computed_instead_of_failing_to_load() {
        let mut files = fixture_repo();
        let text =
            files[INVOICE_PATH].replace("quantity: \"7.5\"", "quantity: \"99999999999999999999\"");
        files.insert(INVOICE_PATH.into(), text);
        let repo = load(&files);
        assert_eq!(repo.clients.len(), 1);
        assert!(
            repo.findings
                .iter()
                .any(|f| f.file == INVOICE_PATH && f.path == "totals" && f.level == Level::Error)
        );
    }

    #[test]
    fn reports_totals_that_differ_from_the_lines() {
        let mut files = fixture_repo();
        let text = files[INVOICE_PATH]
            .replace("tax: 13538", "tax: 13537")
            .replace("vat: 13538", "vat: 13537")
            .replace("gross: 84788", "gross: 84787");
        files.insert(INVOICE_PATH.into(), text);
        let repo = load(&files);
        assert_eq!(
            summary(&repo),
            [(
                INVOICE_PATH.to_string(),
                "totals".to_string(),
                Level::Error,
                "stored totals differ from the totals computed from the lines".to_string()
            )]
        );
    }

    #[test]
    fn reports_a_missing_profile_only_when_it_is_not_in_the_tree() {
        let mut without = fixture_repo();
        without.remove(PROFILE_PATH);
        let missing = |tree: &[String]| {
            load_business_repo(&without, tree)
                .findings
                .iter()
                .any(|f| f.message.contains("is missing"))
        };
        assert!(missing(&[]));
        // In the tree but not fetched: a load failure the caller already lists.
        assert!(!missing(&[PROFILE_PATH.to_string()]));
    }

    #[test]
    fn warns_about_unrecognised_paths_also_from_the_tree() {
        let stray = ".kh/business/stray.txt".to_string();
        let repo = load_business_repo(&fixture_repo(), std::slice::from_ref(&stray));
        assert!(
            repo.findings
                .iter()
                .any(|f| f.file == stray && f.level == Level::Warning)
        );
    }

    #[test]
    fn reports_issued_files_in_the_wrong_place() {
        let mut files = fixture_repo();
        let text = files[INVOICE_PATH].clone();
        files.insert(".kh/business/offers/2026/RE-2026-0002.yaml".into(), text);
        let repo = load(&files);
        let messages: Vec<_> = repo.findings.iter().map(|f| f.message.as_str()).collect();
        assert!(
            messages.contains(&"\"RE-2026-0001\" does not match the file name \"RE-2026-0002\""),
            "{messages:?}"
        );
        assert!(
            messages.contains(
                &"\"RE-2026-0002\" is not a 2026 number of the pattern \"AN-{yyyy}-{nnn}\""
            ),
            "{messages:?}"
        );
        assert!(
            messages.contains(&"a invoice belongs under invoices/, not offers/"),
            "{messages:?}"
        );
    }

    #[test]
    fn reports_an_expense_outside_its_year_folder_under_another_id_or_duplicated_and_does_not_load_it()
     {
        let mut files = fixture_repo();
        let dir = ".kh/business/expenses";
        let id = "01M55FJ500NTZ49EKRX27CHPV0";
        let other = "01M55FJ500NTZ49EKRX27CHPV1";
        let text = files[&format!("{dir}/2026/{id}.yaml")].clone();
        files.insert(format!("{dir}/2027/{id}.yaml"), text.clone());
        files.insert(format!("{dir}/2026/{other}.yaml"), text);
        let repo = load(&files);
        assert_eq!(
            repo.expenses
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            [id]
        );
        let duplicate = format!("another expense already has the id {id}");
        let e = Level::Error;
        let row = |f: String, p: &str, m: String| (f, p.to_string(), e, m);
        assert_eq!(
            summary(&repo),
            [
                row(
                    format!("{dir}/2026/{other}.yaml"),
                    "id",
                    format!("\"{id}\" does not match the file name \"{other}\"")
                ),
                row(format!("{dir}/2026/{other}.yaml"), "id", duplicate.clone()),
                row(
                    format!("{dir}/2027/{id}.yaml"),
                    "date",
                    "date: 2026-10-03 is not in the year folder 2027".into()
                ),
                row(format!("{dir}/2027/{id}.yaml"), "id", duplicate),
            ]
        );
    }

    #[test]
    fn reports_a_contract_under_another_client_under_another_id_or_duplicated_and_does_not_load_it()
    {
        let mut files = fixture_repo();
        let dir = ".kh/business/clients";
        let id = "01M52X5E00EKRX27CHPV05AFMS";
        let other = "01M52X5E00EKRX27CHPV05AFMT";
        let text = files[&format!("{dir}/acme-gmbh/contracts/{id}.yaml")].clone();
        files.insert(
            format!("{dir}/acme-gmbh/contracts/{other}.yaml"),
            text.clone(),
        );
        files.insert(format!("{dir}/zeta-ag/contracts/{id}.yaml"), text);
        let repo = load(&files);
        assert_eq!(
            repo.contracts
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            [id]
        );
        let duplicate = format!("another contract already has the id {id}");
        let e = Level::Error;
        let row = |f: String, p: &str, m: String| (f, p.to_string(), e, m);
        assert_eq!(
            summary(&repo),
            [
                row(
                    format!("{dir}/acme-gmbh/contracts/{other}.yaml"),
                    "id",
                    format!("\"{id}\" does not match the file name \"{other}\"")
                ),
                row(
                    format!("{dir}/acme-gmbh/contracts/{other}.yaml"),
                    "id",
                    duplicate.clone()
                ),
                row(
                    format!("{dir}/zeta-ag/contracts/{id}.yaml"),
                    "client",
                    "client: \"acme-gmbh\" does not match the folder \"zeta-ag\"".into()
                ),
                row(
                    format!("{dir}/zeta-ag/contracts/{id}.yaml"),
                    "id",
                    duplicate
                ),
            ]
        );
    }

    mod attachments {
        use super::*;

        const EXPENSE: &str = ".kh/business/expenses/2026/01M55FJ500NTZ49EKRX27CHPV0.yaml";
        const RECEIPT: &str = ".kh/business/expenses/2026/01M55FJ500NTZ49EKRX27CHPV0.png";
        const CONTRACT: &str =
            ".kh/business/clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.yaml";
        const CONTRACT_PDF: &str =
            ".kh/business/clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.pdf";

        fn with_attachments() -> BTreeMap<String, String> {
            let mut files = fixture_repo();
            let e = format!(
                "{}receipt: 01M55FJ500NTZ49EKRX27CHPV0.png\n",
                files[EXPENSE]
            );
            let c = format!("{}file: 01M52X5E00EKRX27CHPV05AFMS.pdf\n", files[CONTRACT]);
            files.insert(EXPENSE.into(), e);
            files.insert(CONTRACT.into(), c);
            files
        }

        #[test]
        fn reports_a_receipt_or_contract_file_missing_from_the_tree_keeping_the_record() {
            let files = with_attachments();
            let tree: Vec<String> = files.keys().cloned().collect();
            let repo = load_business_repo(&files, &tree);
            let e = Level::Error;
            assert_eq!(
                summary(&repo),
                [
                    (
                        CONTRACT.to_string(),
                        "file".to_string(),
                        e,
                        "file: 01M52X5E00EKRX27CHPV05AFMS.pdf is not in the repository".to_string()
                    ),
                    (
                        EXPENSE.to_string(),
                        "receipt".to_string(),
                        e,
                        "receipt: 01M55FJ500NTZ49EKRX27CHPV0.png is not in the repository"
                            .to_string()
                    ),
                ]
            );
            assert_eq!(repo.expenses.len(), 1);
            assert_eq!(repo.contracts.len(), 1);
        }

        #[test]
        fn accepts_attachments_that_are_in_the_tree() {
            let files = with_attachments();
            let mut tree: Vec<String> = files.keys().cloned().collect();
            tree.extend([RECEIPT.to_string(), CONTRACT_PDF.to_string()]);
            assert_eq!(load_business_repo(&files, &tree).findings, []);
        }
    }
}
