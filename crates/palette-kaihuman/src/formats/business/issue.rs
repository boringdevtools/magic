//! Issuing documents (REF formats/business/issue.ts, plus the pure parts of the console's
//! lib/business/issue-flow.ts).
//!
//! `issue` freezes a draft into an invoice, credit note or offer and returns one change set:
//! - the number is the next of its series for the issue date's year; numbers are never reused and
//!   gaps are never filled, and a number some existing document already holds is refused;
//! - totals are recomputed from the lines (the draft's are never trusted);
//! - the issued file is created and the draft deleted in the same change set, with the billed
//!   time entries, the advanced retainer `next_date` and one client action-log line.
//!
//! The flow part reads what `issue` needs from a loaded repo: an `IssueSource` is the parsed
//! `BusinessRepo`, the file texts by path and the tree's blob paths (fetching them from GitHub is
//! the caller's op). Numbers come from tree paths, so an invalid issued file or a PDF without its
//! yaml still holds its number; `frozen_clashes` refuses any change that would delete, overwrite
//! or re-use a frozen file under `invoices/` or `offers/`.
//!
//! Every action also shares `TextChanges`, the `Action` result and `refuse` from here.
//!
//! Owner: T4.5 (shared types, docs/plans/palette-3-plan.md); kh D2 (issue and issue flow).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::jsonl::{parse_jsonl, replace_jsonl_lines};
use super::jurisdiction::jurisdiction_for;
use super::money::format_minor;
use super::numbering::{DEFAULT_NUMBERING, next_number, parse_number, series_of};
use super::paths::{
    ArtifactDoc, BusinessPath, Series, classify_business_path, client_dir, draft_path, issued_path,
    time_path,
};
use super::records::{
    BusinessProfile, Client, ClientContact, Draft, Issued, IssuedPayment, Line, Party, Person,
    Project, RecordKind, Totals, key_order,
};
use super::reminders::{add_days, next_retainer_date};
use super::repo::BusinessRepo;
use super::totals::compute_totals;
use super::validate::{validate_draft, validate_project, validate_time_entry};
use super::validate_kit::{Issue, Res, date, is_date};
use super::yaml::{YamlEdit, edit_yaml, parse_yaml, stringify_yaml};
use crate::formats::action_log::{append_action_zoned, parse_action_log, serialize_action_log};

/// Files to write by repo-relative path; `None` deletes the file.
pub type TextChanges = BTreeMap<String, Option<String>>;

/// What an action wants committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutput {
    pub changes: TextChanges,
    pub message: String,
}

/// `Result<{ changes, message }>` of the TS actions.
pub type Action = Res<ActionOutput>;

/// A single-issue refusal.
pub fn refuse(path: &str, message: impl Into<String>) -> Vec<Issue> {
    vec![Issue::new(path, message)]
}

/// The draft's project as it is now, record and file text. A retainer invoice (`from_retainer`)
/// advances its `next_date` in the same change set, but only while it still equals
/// `from_retainer`: a stale second draft for the same period must not skip a period.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSource {
    pub value: Project,
    pub text: String,
}

/// Everything `issue` reads (`IssueContext` in TS).
#[derive(Debug, Clone, PartialEq)]
pub struct IssueContext {
    pub draft: Draft,
    pub profile: BusinessProfile,
    pub client: Client,
    /// Numbers already issued in this document's series, any year.
    pub existing_numbers: Vec<String>,
    /// Which of `existing_numbers` are credit notes; `corrects` naming one is refused.
    pub credit_note_numbers: Vec<String>,
    pub issue_date: String,
    /// Path → content for the months of `draft.time_entries`.
    pub time_files: BTreeMap<String, String>,
    /// Current `log.actionlog.md` of the client, `None` when there is none yet.
    pub client_log: Option<String>,
    /// Unix ms; the action-log line is stamped with its local time.
    pub now_ms: i64,
    /// The zone of the run: the action-log stamp is its wall clock.
    pub tz: jiff::tz::TimeZone,
    pub project: Option<ProjectSource>,
}

/// What `issue` produces: the frozen document, the change set and the commit message.
#[derive(Debug, Clone, PartialEq)]
pub struct Issuance {
    pub document: Issued,
    pub changes: TextChanges,
    pub commit_message: String,
}

fn today_in(now_ms: i64, tz: &jiff::tz::TimeZone) -> String {
    crate::formats::dates::local_date(
        jiff::Timestamp::from_millisecond(now_ms)
            .unwrap_or_default()
            .to_zoned(tz.clone())
            .date(),
    )
}

/// What issuing would produce, for display (`IssuePreview` in TS).
#[derive(Debug, Clone, PartialEq)]
pub struct IssuePreview {
    pub number: String,
    pub kind: String,
    /// The buyer's name.
    pub client: String,
    pub corrects: Option<String>,
    pub issue_date: String,
    pub due_date: Option<String>,
    pub currency: String,
    pub lines: Vec<Line>,
    pub totals: Totals,
    pub legal_notes: Vec<String>,
    /// Reasons to ask "Issue anyway?" before committing; empty when nothing is odd.
    pub warnings: Vec<String>,
}

/// The loaded business files (`IssueSource` in TS): repo, file texts and the tree's blob paths.
#[derive(Debug, Clone, PartialEq)]
pub struct IssueSource {
    pub tree: Vec<String>,
    pub repo: BusinessRepo,
    pub files: BTreeMap<String, String>,
}

impl IssueSource {
    fn read(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }
}

/// The commit for issuing (`issueFromFresh` in TS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueCommit {
    pub changes: TextChanges,
    pub message: String,
    pub number: String,
}

fn problem(path: &str, message: &str) -> Issue {
    Issue::new(path, format!("{path}: {message}"))
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("records serialize")
}

/// `Some(s)` unless `s` is empty (a JS truthy string).
fn truthy(s: &Option<String>) -> Option<String> {
    s.clone().filter(|s| !s.is_empty())
}

/// The project file with the retainer moved to its next period, or nothing when the draft is not
/// an invoice for the period the project is at now. Only `next_date` changes in the file's text.
fn advance_retainer(draft: &Draft, project: Option<&ProjectSource>) -> Res<TextChanges> {
    let Some(project) = project else {
        return Ok(TextChanges::new());
    };
    let Some(retainer) = &project.value.retainer else {
        return Ok(TextChanges::new());
    };
    let Project { client, slug, .. } = &project.value;
    if draft.kind != "invoice"
        || draft.from_retainer.as_deref() != Some(retainer.next_date.as_str())
        || *client != draft.client
        || draft.project.as_deref() != Some(slug.as_str())
    {
        return Ok(TextChanges::new());
    }
    let next = next_retainer_date(retainer);
    let edited = edit_yaml(
        &project.text,
        &[YamlEdit {
            path: &["retainer", "next_date"],
            value: &next,
        }],
    )?;
    validate_project(&parse_yaml(&edited)?, slug, client)?;
    Ok(TextChanges::from([(
        format!("{}/projects/{slug}.yaml", client_dir(client)),
        Some(edited),
    )]))
}

fn seller(p: &BusinessProfile) -> Party {
    Party {
        name: p.name.clone(),
        address: p.address.clone(),
        vat_id: truthy(&p.vat_id),
        tax_number: truthy(&p.tax_number),
        contact: Some(Person {
            name: p.contact.name.clone(),
            email: Some(p.contact.email.clone()),
            phone: p.contact.phone.clone(),
        }),
        electronic_address: truthy(&p.electronic_address),
        buyer_reference: None,
        leitweg_id: None,
    }
}

/// A party's contact has no `role`; that stays on the client.
fn party_contact(c: &ClientContact) -> Person {
    Person {
        name: c.name.clone(),
        email: truthy(&c.email),
        phone: truthy(&c.phone),
    }
}

fn buyer(c: &Client, draft: &Draft) -> Party {
    let reference = draft
        .buyer_reference
        .clone()
        .or_else(|| c.buyer_reference.clone());
    Party {
        name: c.name.clone(),
        address: c.address.clone(),
        vat_id: truthy(&c.vat_id),
        tax_number: None,
        contact: c.contacts.first().map(party_contact),
        electronic_address: truthy(&c.electronic_address),
        buyer_reference: truthy(&reference),
        leitweg_id: truthy(&c.leitweg_id),
    }
}

/// Marks the listed time entries as billed; reports entries that are missing, of another client
/// or already billed.
fn bill_time_entries(
    draft: &Draft,
    number: &str,
    time_files: &BTreeMap<String, String>,
) -> (TextChanges, Vec<Issue>) {
    let ids: &[String] = draft.time_entries.as_deref().unwrap_or(&[]);
    // id -> (file, invoice, client)
    let mut found: BTreeMap<String, (&str, Option<String>, String)> = BTreeMap::new();
    for (file, text) in time_files {
        for (_, e) in parse_jsonl(text, validate_time_entry).0 {
            found.insert(e.id, (file.as_str(), e.invoice, e.client));
        }
    }
    let mut issues = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let path = format!("time_entries[{i}]");
        match found.get(id) {
            None => issues.push(problem(&path, &format!("time entry {id} was not found"))),
            Some((_, _, client)) if *client != draft.client => issues.push(problem(
                &path,
                &format!("time entry {id} belongs to {client}, not {}", draft.client),
            )),
            Some((_, Some(invoice), _)) => issues.push(problem(
                &path,
                &format!("time entry {id} is already billed on {invoice}"),
            )),
            Some(_) => {}
        }
    }
    let files: BTreeSet<&str> = found.values().map(|(f, _, _)| *f).collect();
    let order = key_order(RecordKind::Time);
    let mut changes = TextChanges::new();
    for file in files {
        let text = &time_files[file];
        let next = replace_jsonl_lines(
            text,
            |raw, _| match raw.get("id") {
                Some(Value::String(id)) if ids.contains(id) => {
                    let mut m = raw.clone();
                    m.insert("invoice".into(), Value::from(number));
                    Some(m)
                }
                _ => None,
            },
            &order,
        );
        if next != *text {
            changes.insert(file.to_string(), Some(next));
        }
    }
    (changes, issues)
}

fn log_text(draft: &Draft, number: &str, gross: i64, currency: &str) -> String {
    match draft.kind.as_str() {
        "offer" => format!("Issued offer {number}"),
        "credit-note" => format!(
            "Issued credit note {number} for {}",
            draft.corrects.as_deref().unwrap_or("")
        ),
        _ => format!(
            "Issued {number} ({} {currency})",
            format_minor(gross, currency)
        ),
    }
}

fn pattern_for(profile: &BusinessProfile, series: Series) -> String {
    let n = profile.numbering.as_ref();
    match series {
        Series::Invoice => n
            .and_then(|n| n.invoice.clone())
            .unwrap_or_else(|| DEFAULT_NUMBERING.invoice.to_string()),
        Series::Offer => n
            .and_then(|n| n.offer.clone())
            .unwrap_or_else(|| DEFAULT_NUMBERING.offer.to_string()),
    }
}

/// Pure: everything it needs is in `ctx`; the caller writes `changes` in one commit. Refuses
/// (all problems at once) an invalid draft, the jurisdiction's issue errors, an impossible issue
/// date, time entries on an offer or not billable, a client mismatch, a bad `corrects`, and a
/// next number some existing document already holds.
pub fn issue(ctx: &IssueContext) -> Res<Issuance> {
    let IssueContext {
        draft,
        profile,
        client,
        issue_date,
        ..
    } = ctx;
    let rules = jurisdiction_for(&profile.jurisdiction);
    let mut issues = Vec::new();

    if let Err(e) = validate_draft(&to_value(draft)) {
        issues.extend(e);
    }
    issues.extend(rules.check_issue(draft, profile, client));
    date(&Value::from(issue_date.as_str()), "issue_date", &mut issues);
    if draft.kind == "offer" && draft.time_entries.as_ref().is_some_and(|t| !t.is_empty()) {
        issues.push(problem("time_entries", "an offer cannot bill time entries"));
    }
    if draft.client != client.slug {
        issues.push(problem(
            "client",
            &format!("draft is for {}, not {}", draft.client, client.slug),
        ));
    }
    if draft.kind == "credit-note" {
        match &draft.corrects {
            Some(c) if ctx.existing_numbers.contains(c) => {
                if ctx.credit_note_numbers.contains(c) {
                    issues.push(problem(
                        "corrects",
                        &format!("{c} is a credit note; correct the invoice"),
                    ));
                }
            }
            c => issues.push(problem(
                "corrects",
                &format!("{} is not an issued invoice", c.as_deref().unwrap_or("")),
            )),
        }
    }

    let series = series_of(&draft.kind);
    let pattern = pattern_for(profile, series);
    let year: u32 = issue_date
        .get(..4)
        .and_then(|y| y.parse().ok())
        .unwrap_or(0);
    let existing: Vec<&str> = ctx.existing_numbers.iter().map(String::as_str).collect();
    let number = next_number(&pattern, year, &existing);
    let taken = parse_number(&pattern, &number);
    let clash = existing
        .iter()
        .any(|n| *n == number || (taken.is_some() && parse_number(&pattern, n) == taken));
    if clash {
        issues.push(problem(
            "number",
            &format!("{number} already exists; check numbering in business.yaml"),
        ));
    }
    let (billed, billed_issues) = bill_time_entries(draft, &number, &ctx.time_files);
    issues.extend(billed_issues);
    let advanced = advance_retainer(draft, ctx.project.as_ref()).unwrap_or_else(|e| {
        issues.extend(e.into_iter().map(|i| problem("project", &i.message)));
        TextChanges::new()
    });
    if !issues.is_empty() {
        return Err(issues);
    }

    let currency = draft
        .currency
        .clone()
        .or_else(|| client.currency.clone())
        .unwrap_or_else(|| profile.currency.clone());
    let is_invoice = draft.kind == "invoice";
    let terms = draft
        .payment_terms_days
        .or(client.payment_terms_days)
        .unwrap_or(profile.payment_terms_days);
    // Recomputed from the lines; a draft's totals are never trusted.
    let totals = compute_totals(&draft.lines, &rules.exemption_reasons(profile))
        .map_err(|e| vec![problem("lines", &e)])?;
    let d = draft.clone();
    let document = Issued {
        number: number.clone(),
        draft_id: d.id,
        type_code: match d.kind.as_str() {
            "offer" => None,
            "invoice" => Some(380),
            _ => Some(381),
        },
        issue_date: issue_date.clone(),
        due_date: is_invoice.then(|| add_days(issue_date, terms)),
        jurisdiction: profile.jurisdiction.clone(),
        kind: d.kind,
        client: d.client,
        project: d.project,
        currency: Some(currency.clone()),
        language: Some(
            d.language
                .or_else(|| client.language.clone())
                .unwrap_or_else(|| profile.language.clone()),
        ),
        service_period: d.service_period,
        service_date: d.service_date,
        lines: d.lines,
        notes: d.notes,
        payment_terms_days: d.payment_terms_days,
        valid_until: d.valid_until,
        from_offer: d.from_offer,
        supersedes: d.supersedes,
        corrects: d.corrects,
        buyer_reference: d.buyer_reference,
        time_entries: d.time_entries,
        seller: seller(profile),
        buyer: buyer(client, draft),
        payment: is_invoice.then(|| IssuedPayment {
            means_code: "58".into(),
            iban: profile.bank.iban.clone(),
            bic: truthy(&profile.bank.bic),
            reference: number.clone(),
        }),
        totals,
        legal_notes: rules.legal_notes(draft, profile),
        retain_until: format!("{}-12-31", year as i32 + rules.retention_years()),
    };

    let log_path = format!("{}/log.actionlog.md", client_dir(&client.slug));
    let now = jiff::Timestamp::from_millisecond(ctx.now_ms)
        .unwrap_or_default()
        .to_zoned(ctx.tz.clone());
    let added = append_action_zoned(
        &parse_action_log(""),
        &log_text(draft, &number, document.totals.gross, &currency),
        &["business".to_string()],
        &now,
    );
    let line = added
        .entries
        .first()
        .map(|e| format!("- {} {}\n", e.timestamp, e.description))
        .unwrap_or_default();
    // An existing log is kept byte-for-byte; re-serializing would drop prose and custom headings.
    let log = match &ctx.client_log {
        None => format!("{}\n", serialize_action_log(&added)),
        Some(l) if l.is_empty() || l.ends_with('\n') => format!("{l}{line}"),
        Some(l) => format!("{l}\n{line}"),
    };
    let mut changes = TextChanges::new();
    changes.insert(
        issued_path(series, year, &number),
        Some(stringify_yaml(
            &to_value(&document),
            &key_order(RecordKind::Issued),
        )),
    );
    changes.insert(draft_path(&draft.id), None);
    changes.extend(billed);
    changes.extend(advanced);
    changes.insert(log_path, Some(log));
    Ok(Issuance {
        commit_message: format!("business: issue {number} for {}", client.slug),
        document,
        changes,
    })
}

/// Further ahead than this, an issue date is probably a typo.
const FUTURE_DAYS: i64 = 7;

pub fn issued_notice(number: &str) -> String {
    format!(
        "Issued {number}. Generate the PDF with your generator; kaihuman shows \"PDF missing\" until it is in the repo."
    )
}

/// The page's loaded business files as an `IssueSource`; failed fetches still count as paths.
pub fn loaded_source(
    repo: BusinessRepo,
    contents: BTreeMap<String, String>,
    failed_paths: &[String],
) -> IssueSource {
    IssueSource {
        tree: contents
            .keys()
            .cloned()
            .chain(failed_paths.iter().cloned())
            .collect(),
        repo,
        files: contents,
    }
}

/// The series and number a frozen file (`invoices/` or `offers/`: the yaml or its pdf, xml,
/// sha256) holds, from its file stem; `None` for anything else. An artifact alone still takes
/// its number.
fn frozen_number(path: &str) -> Option<(Series, String)> {
    match classify_business_path(path) {
        BusinessPath::Issued { doc, number, .. } => Some((doc, number)),
        BusinessPath::Artifact { doc, .. } => {
            let series = match doc {
                ArtifactDoc::Invoice => Series::Invoice,
                ArtifactDoc::Offer => Series::Offer,
                ArtifactDoc::Contract => return None,
            };
            let file = &path[path.rfind('/').map_or(0, |i| i + 1)..];
            let stem = file.rfind('.').map_or(file, |i| &file[..i]);
            Some((series, stem.to_string()))
        }
        _ => None,
    }
}

/// Every number of `series` held by a frozen file, any year, first occurrence order.
fn taken_numbers(paths: &[String], series: Series) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        if let Some((s, n)) = frozen_number(p)
            && s == series
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    out
}

/// Everything `issue` needs, read from `source`. Numbers come from the tree's paths, not from the
/// parsed documents, so an invalid issued file, or a PDF without its yaml, still blocks its
/// number.
pub fn build_issue_context(
    source: &IssueSource,
    draft_id: &str,
    issue_date: &str,
    now_ms: i64,
    tz: &jiff::tz::TimeZone,
) -> Res<IssueContext> {
    let repo = &source.repo;
    let Some(draft) = repo.drafts.iter().find(|d| d.id == draft_id) else {
        return Err(if repo.issued.iter().any(|i| i.doc.draft_id == draft_id) {
            refuse("draft", "This draft was already issued.")
        } else {
            refuse("draft", format!("No draft {draft_id}."))
        });
    };
    if !is_date(issue_date) {
        return Err(refuse("issue_date", "Enter the issue date as YYYY-MM-DD."));
    }
    let Some(profile) = &repo.profile else {
        return Err(refuse("profile", "Set up the business profile first."));
    };
    let Some(client) = repo.clients.iter().find(|c| c.slug == draft.client) else {
        return Err(refuse(
            "client",
            format!("unknown client \"{}\"", draft.client),
        ));
    };

    let series = series_of(&draft.kind);
    let existing_numbers = taken_numbers(&source.tree, series);
    let credit_note_numbers = repo
        .issued
        .iter()
        .filter(|i| i.doc.kind == "credit-note")
        .map(|i| i.doc.number.clone())
        .collect();

    let ids: &[String] = draft.time_entries.as_deref().unwrap_or(&[]);
    let months: BTreeSet<&str> = repo
        .time
        .iter()
        .filter(|t| ids.contains(&t.id))
        .filter_map(|t| t.date.get(..7))
        .collect();
    let time_files = months
        .into_iter()
        .filter_map(|m| {
            let path = time_path(m);
            source.read(&path).map(|t| (path, t))
        })
        .collect();
    let client_log = source.read(&format!("{}/log.actionlog.md", client_dir(&client.slug)));
    // The file text too: advancing a retainer edits only `next_date`, keeping the comments.
    let project = repo
        .projects
        .iter()
        .find(|p| p.client == draft.client && draft.project.as_deref() == Some(p.slug.as_str()))
        .and_then(|p| {
            let text = source.read(&format!(
                "{}/projects/{}.yaml",
                client_dir(&client.slug),
                p.slug
            ))?;
            Some(ProjectSource {
                value: p.clone(),
                text,
            })
        });
    Ok(IssueContext {
        draft: draft.clone(),
        profile: profile.clone(),
        client: client.clone(),
        existing_numbers,
        credit_note_numbers,
        issue_date: issue_date.to_string(),
        time_files,
        client_log,
        now_ms,
        tz: tz.clone(),
        project,
    })
}

/// What issuing would produce, for display; nothing is written.
pub fn preview_issue(
    source: &IssueSource,
    draft_id: &str,
    issue_date: &str,
    now_ms: i64,
    tz: &jiff::tz::TimeZone,
) -> Res<IssuePreview> {
    let ctx = build_issue_context(source, draft_id, issue_date, now_ms, tz)?;
    let d = issue(&ctx)?.document;
    let warnings = issue_warnings(&source.repo, &d, &today_in(now_ms, tz));
    Ok(IssuePreview {
        number: d.number,
        kind: d.kind,
        client: d.buyer.name,
        corrects: truthy(&d.corrects),
        issue_date: d.issue_date,
        due_date: truthy(&d.due_date),
        currency: d.currency.unwrap_or(ctx.profile.currency),
        lines: d.lines,
        totals: d.totals,
        legal_notes: d.legal_notes,
        warnings,
    })
}

/// Not refusals, but worth a second look (ruling Q12 and over-crediting): an issue date before
/// the latest one of the series in that year, one far in the future, and a credit note larger
/// than the part of the invoice not yet credited.
fn issue_warnings(repo: &BusinessRepo, d: &Issued, today: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    let series = series_of(&d.kind);
    let year = d.issue_date.get(..4);
    let mut latest: Option<&Issued> = None;
    for o in repo.issued.iter().map(|i| &i.doc) {
        if series_of(&o.kind) == series
            && o.issue_date.get(..4) == year
            && latest.is_none_or(|a| a.issue_date < o.issue_date)
        {
            latest = Some(o);
        }
    }
    if let Some(latest) = latest
        && latest.issue_date > d.issue_date
    {
        warnings.push(format!(
            "The issue date is out of order with {} ({}). Issue anyway?",
            latest.number, latest.issue_date
        ));
    }
    if d.issue_date > add_days(today, FUTURE_DAYS) {
        warnings.push("The issue date is in the future. Issue anyway?".to_string());
    }
    if d.kind == "credit-note"
        && let Some(invoice) = repo
            .issued
            .iter()
            .map(|i| &i.doc)
            .find(|i| Some(&i.number) == d.corrects.as_ref())
    {
        let credited: i64 = repo
            .issued
            .iter()
            .filter(|i| {
                i.doc.kind == "credit-note" && i.doc.corrects.as_ref() == Some(&invoice.number)
            })
            .map(|i| i.doc.totals.gross)
            .sum();
        let over = d.totals.gross - (invoice.totals.gross - credited);
        if over > 0 {
            let currency = d
                .currency
                .clone()
                .or_else(|| invoice.currency.clone())
                .unwrap_or_else(|| "EUR".to_string());
            warnings.push(format!(
                "This credit note is {} {currency} more than the amount still open on {}.",
                format_minor(over, &currency),
                invoice.number
            ));
        }
    }
    warnings
}

/// Paths under `offers/` or `invoices/` that `changes` would delete, overwrite, or write under a
/// number some frozen file (yaml, pdf, xml or sha256) already holds. Issued files are frozen, so
/// any hit means the change must not be committed. `tree` lists blob paths only.
pub fn frozen_clashes(tree: &[String], changes: &TextChanges) -> Vec<String> {
    let existing: BTreeSet<&str> = tree.iter().map(String::as_str).collect();
    let invoices = taken_numbers(tree, Series::Invoice);
    let offers = taken_numbers(tree, Series::Offer);
    changes
        .iter()
        .filter(|(path, content)| {
            let Some((series, number)) = frozen_number(path) else {
                return false;
            };
            if content.is_none() || existing.contains(path.as_str()) {
                return true;
            }
            let taken = match series {
                Series::Invoice => &invoices,
                Series::Offer => &offers,
            };
            matches!(classify_business_path(path), BusinessPath::Issued { .. })
                && taken.contains(&number)
        })
        .map(|(path, _)| path.clone())
        .collect()
}

/// The commit for issuing, built from fresh state: a number taken since the preview yields the
/// next one, and a frozen file is never overwritten (a clash refuses the whole change set).
pub fn issue_from_fresh(
    fresh: &IssueSource,
    draft_id: &str,
    issue_date: &str,
    now_ms: i64,
    tz: &jiff::tz::TimeZone,
) -> Res<IssueCommit> {
    let ctx = build_issue_context(fresh, draft_id, issue_date, now_ms, tz)?;
    let r = issue(&ctx)?;
    let clashes = frozen_clashes(&fresh.tree, &r.changes);
    if !clashes.is_empty() {
        return Err(refuse(
            "number",
            format!(
                "{} already exists; nothing was written.",
                clashes.join(", ")
            ),
        ));
    }
    Ok(IssueCommit {
        changes: r.changes,
        message: r.commit_message,
        number: r.document.number,
    })
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;
    use serde_json::json;

    use super::*;
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};
    use crate::formats::business::validate::validate_issued;

    const ROOT: &str = ".kh/business";
    const DRAFT_ID: &str = "01M5KA3Q00W16BGNTZ49EKRX27";
    const LOG: &str = ".kh/business/clients/acme-gmbh/log.actionlog.md";

    /// Unix ms of a local date-time, like `new Date(y, m - 1, d, h, mi, s)`.
    fn local_ms(y: i16, mo: i8, d: i8, h: i8, mi: i8, s: i8) -> i64 {
        jiff::civil::date(y, mo, d)
            .at(h, mi, s, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn paths_of<T: std::fmt::Debug>(r: Res<T>) -> Vec<String> {
        r.unwrap_err().into_iter().map(|i| i.path).collect()
    }

    // --- issue.test.ts ---------------------------------------------------------------------

    const ENTRY_ID: &str = "01M581YW00W16BGNTZ49EKRX27";
    const TIME_FILE: &str = ".kh/business/time/2026-12.jsonl";

    fn fixture() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    fn profile() -> BusinessProfile {
        fixture().profile.unwrap()
    }

    fn client() -> Client {
        fixture()
            .clients
            .into_iter()
            .find(|c| c.slug == "acme-gmbh")
            .unwrap()
    }

    fn fixture_draft() -> Draft {
        fixture()
            .drafts
            .into_iter()
            .find(|d| d.id == DRAFT_ID)
            .unwrap()
    }

    fn draft() -> Draft {
        Draft {
            time_entries: Some(vec![ENTRY_ID.into()]),
            ..fixture_draft()
        }
    }

    fn entry() -> String {
        format!(
            "{{\"id\":\"{ENTRY_ID}\",\"date\":\"2026-12-12\",\"minutes\":450,\"client\":\"acme-gmbh\",\"note\":\"Work\"}}"
        )
    }

    fn credit_draft() -> Draft {
        Draft {
            kind: "credit-note".into(),
            corrects: Some("RE-2026-0042".into()),
            time_entries: None,
            ..fixture_draft()
        }
    }

    fn ctx() -> IssueContext {
        IssueContext {
            draft: draft(),
            profile: profile(),
            client: client(),
            existing_numbers: vec!["RE-2026-0041".into(), "RE-2026-0042".into()],
            credit_note_numbers: vec![],
            issue_date: "2027-01-02".into(),
            time_files: BTreeMap::from([(TIME_FILE.into(), format!("{}\n", entry()))]),
            client_log: None,
            now_ms: local_ms(2027, 1, 2, 9, 5, 7),
            tz: TimeZone::system(),
            project: None,
        }
    }

    fn ok(c: &IssueContext) -> Issuance {
        issue(c).unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn first_invoice() -> Issuance {
        ok(&IssueContext {
            existing_numbers: vec!["RE-2026-0042".into()],
            ..ctx()
        })
    }

    #[test]
    fn invoice_rolls_the_number_over_with_the_year_of_the_issue_date() {
        let Issuance {
            document,
            commit_message,
            ..
        } = first_invoice();
        assert_eq!(document.number, "RE-2027-0001");
        assert_eq!(document.retain_until, "2035-12-31");
        assert_eq!(document.type_code, Some(380));
        assert_eq!(document.due_date.as_deref(), Some("2027-01-16"));
        assert_eq!(document.draft_id, DRAFT_ID);
        assert_eq!(document.jurisdiction, "de");
        let payment = document.payment.unwrap();
        assert_eq!(
            (payment.means_code.as_str(), payment.reference.as_str()),
            ("58", "RE-2027-0001")
        );
        assert_eq!(commit_message, "business: issue RE-2027-0001 for acme-gmbh");
    }

    #[test]
    fn invoice_copies_seller_and_buyer() {
        let d = first_invoice().document;
        assert_eq!(d.seller.name, profile().name);
        assert_eq!(d.buyer.name, client().name);
        assert_eq!(d.buyer.vat_id, client().vat_id);
    }

    #[test]
    fn invoice_deletes_the_draft_writes_the_document_bills_the_time_and_logs() {
        let changes = first_invoice().changes;
        assert_eq!(changes[&format!("{ROOT}/drafts/{DRAFT_ID}.yaml")], None);
        assert!(changes.contains_key(&format!("{ROOT}/invoices/2027/RE-2027-0001.yaml")));
        assert!(
            changes[TIME_FILE]
                .as_deref()
                .unwrap()
                .contains("\"invoice\":\"RE-2027-0001\"")
        );
        let log = changes[LOG].as_deref().unwrap();
        // The Rust fixture draft grosses 847.88 EUR (TS fixture: 1001.38 EUR).
        assert!(log.contains("- 2027-01-02 09:05:07 Issued RE-2027-0001 (847.88 EUR) #business"));
        assert!(log.ends_with('\n'));
    }

    #[test]
    fn invoice_appends_to_an_existing_log() {
        let first = ok(&ctx()).changes[LOG].clone().unwrap();
        let second = ok(&IssueContext {
            client_log: Some(first),
            now_ms: local_ms(2027, 1, 3, 10, 0, 0),
            ..ctx()
        });
        let log = second.changes[LOG].clone().unwrap();
        assert_eq!(log.lines().filter(|l| l.starts_with("- ")).count(), 2);
    }

    #[test]
    fn invoice_round_trips_through_yaml_and_validation_with_matching_totals() {
        let changes = first_invoice().changes;
        let text = changes[&format!("{ROOT}/invoices/2027/RE-2027-0001.yaml")]
            .clone()
            .unwrap();
        let valid = validate_issued(&parse_yaml(&text).unwrap()).unwrap();
        assert_eq!(
            valid.totals,
            compute_totals(
                &valid.lines,
                &jurisdiction_for("de").exemption_reasons(&profile())
            )
            .unwrap()
        );
        assert_eq!(
            stringify_yaml(
                &serde_json::to_value(&valid).unwrap(),
                &key_order(RecordKind::Issued)
            ),
            text
        );
    }

    #[test]
    fn invoice_is_pure() {
        assert_eq!(issue(&ctx()), issue(&ctx()));
    }

    #[test]
    fn invoice_prefers_the_draft_payment_terms_over_client_and_profile() {
        let c = IssueContext {
            draft: Draft {
                payment_terms_days: Some(30),
                ..draft()
            },
            ..ctx()
        };
        assert_eq!(ok(&c).document.due_date.as_deref(), Some("2027-02-01"));
    }

    #[test]
    fn invoice_recomputes_totals_and_ignores_none_from_the_draft() {
        // The draft has no totals field at all; the document's come from the lines.
        let d = first_invoice().document;
        assert_eq!(
            (d.totals.net, d.totals.vat, d.totals.gross),
            (71250, 13538, 84788)
        );
    }

    #[test]
    fn errors_reject_a_billed_or_missing_time_entry_at_its_index() {
        let billed = entry().replace("\"note\"", "\"invoice\":\"RE-2026-0040\",\"note\"");
        let c = IssueContext {
            time_files: BTreeMap::from([(TIME_FILE.into(), billed)]),
            ..ctx()
        };
        assert_eq!(paths_of(issue(&c)), ["time_entries[0]"]);
        let c = IssueContext {
            time_files: BTreeMap::new(),
            ..ctx()
        };
        assert_eq!(paths_of(issue(&c)), ["time_entries[0]"]);
    }

    #[test]
    fn errors_reject_a_credit_note_that_corrects_another_credit_note() {
        let c = IssueContext {
            draft: credit_draft(),
            time_files: BTreeMap::new(),
            credit_note_numbers: vec!["RE-2026-0042".into()],
            ..ctx()
        };
        assert_eq!(paths_of(issue(&c)), ["corrects"]);
        let c = IssueContext {
            credit_note_numbers: vec!["RE-2026-0041".into()],
            ..c
        };
        assert_eq!(ok(&c).document.corrects.as_deref(), Some("RE-2026-0042"));
    }

    #[test]
    fn errors_reject_a_credit_note_that_corrects_an_unknown_invoice() {
        let c = IssueContext {
            draft: Draft {
                corrects: Some("RE-2026-0099".into()),
                ..credit_draft()
            },
            ..ctx()
        };
        assert_eq!(paths_of(issue(&c)), ["corrects"]);
    }

    #[test]
    fn errors_return_draft_validation_and_jurisdiction_issues_together() {
        let c = IssueContext {
            draft: Draft {
                lines: vec![],
                ..draft()
            },
            profile: BusinessProfile {
                vat_id: None,
                ..profile()
            },
            ..ctx()
        };
        let paths = paths_of(issue(&c));
        assert!(paths.contains(&"lines".to_string()), "{paths:?}");
        assert!(paths.contains(&"profile.vat_id".to_string()), "{paths:?}");
    }

    #[test]
    fn errors_reject_a_client_that_is_not_the_draft_client() {
        let c = IssueContext {
            client: Client {
                slug: "other-gmbh".into(),
                ..client()
            },
            ..ctx()
        };
        assert_eq!(paths_of(issue(&c)), ["client"]);
    }

    #[test]
    fn numbers_a_credit_note_in_the_invoice_series_with_no_due_date() {
        let c = IssueContext {
            draft: credit_draft(),
            time_files: BTreeMap::new(),
            ..ctx()
        };
        let Issuance {
            document, changes, ..
        } = ok(&c);
        assert_eq!(document.number, "RE-2027-0001");
        let same = ok(&IssueContext {
            issue_date: "2026-12-01".into(),
            existing_numbers: vec!["RE-2026-0042".into(), "RE-2026-0041".into()],
            ..c
        });
        assert_eq!(same.document.number, "RE-2026-0043");
        assert_eq!(same.document.type_code, Some(381));
        assert_eq!(same.document.due_date, None);
        assert_eq!(same.document.payment, None);
        assert_eq!(same.document.corrects.as_deref(), Some("RE-2026-0042"));
        assert!(changes.contains_key(&format!("{ROOT}/invoices/2027/RE-2027-0001.yaml")));
        assert!(
            same.changes[LOG]
                .as_deref()
                .unwrap()
                .contains("Issued credit note RE-2026-0043 for RE-2026-0042")
        );
    }

    #[test]
    fn numbers_an_offer_in_its_own_series_without_type_code_due_date_or_payment() {
        let offer = Draft {
            kind: "offer".into(),
            valid_until: Some("2027-02-01".into()),
            time_entries: None,
            ..fixture_draft()
        };
        let r = ok(&IssueContext {
            draft: offer,
            existing_numbers: vec!["AN-2027-001".into()],
            time_files: BTreeMap::new(),
            ..ctx()
        });
        assert_eq!(r.document.number, "AN-2027-002");
        assert_eq!(r.document.type_code, None);
        assert_eq!(r.document.due_date, None);
        let path = format!("{ROOT}/offers/2027/AN-2027-002.yaml");
        let text = r.changes[&path].clone().unwrap();
        assert_eq!(validate_issued(&parse_yaml(&text).unwrap()).err(), None);
        assert!(text.contains("type_code: null"));
    }

    #[test]
    fn rejects_time_entries_of_another_client() {
        let other = entry().replace("\"acme-gmbh\"", "\"other-gmbh\"");
        let c = IssueContext {
            time_files: BTreeMap::from([(TIME_FILE.into(), other)]),
            ..ctx()
        };
        assert_eq!(paths_of(issue(&c)), ["time_entries[0]"]);
    }

    #[test]
    fn rejects_time_entries_on_an_offer() {
        let c = IssueContext {
            draft: Draft {
                kind: "offer".into(),
                valid_until: Some("2027-02-01".into()),
                ..draft()
            },
            ..ctx()
        };
        assert!(paths_of(issue(&c)).contains(&"time_entries".to_string()));
    }

    #[test]
    fn rejects_an_impossible_issue_date() {
        let c = IssueContext {
            issue_date: "2027-02-31".into(),
            ..ctx()
        };
        assert!(paths_of(issue(&c)).contains(&"issue_date".to_string()));
    }

    #[test]
    fn refuses_to_reuse_a_number_even_if_the_pattern_is_broken() {
        let mut broken = profile();
        broken.numbering = Some(super::super::records::Numbering {
            invoice: Some("RE-{nnnn}".into()),
            offer: None,
        });
        let c = IssueContext {
            profile: broken,
            existing_numbers: vec!["RE-0001".into()],
            ..ctx()
        };
        assert_eq!(paths_of(issue(&c)), ["number"]);
    }

    #[test]
    fn never_fills_a_gap_in_the_series() {
        let c = IssueContext {
            issue_date: "2026-12-01".into(),
            existing_numbers: vec!["RE-2026-0001".into(), "RE-2026-0003".into()],
            ..ctx()
        };
        assert_eq!(ok(&c).document.number, "RE-2026-0004");
    }

    #[test]
    fn keeps_an_existing_log_byte_for_byte_and_adds_one_line() {
        let log = "---\ntags:\n  - a\n---\n\n# Kunde Acme\n\nSome prose.\n\n- a bullet without timestamp\n- 2026-12-01 10:00:00 Called #call";
        let out = ok(&IssueContext {
            client_log: Some(log.into()),
            ..ctx()
        })
        .changes[LOG]
            .clone()
            .unwrap();
        assert_eq!(
            out,
            format!("{log}\n- 2027-01-02 09:05:07 Issued RE-2027-0001 (847.88 EUR) #business\n")
        );
    }

    const HOSTING: &str = ".kh/business/clients/acme-gmbh/projects/hosting.yaml";
    // Hand-edited: a comment, a custom nested order and a quoted date must all survive.
    const HOSTING_TEXT: &str = "client: acme-gmbh\nname: Hosting\nstatus: active\n# billed on the last day\nretainer:\n  description: Care\n  next_date: \"2027-01-31\" # moves on issue\n  interval: monthly\n  amount: 1000\n";

    fn hosting(next_date: &str) -> Project {
        Project {
            slug: "hosting".into(),
            client: "acme-gmbh".into(),
            name: "Hosting".into(),
            status: "active".into(),
            rate: None,
            fixed_price: None,
            budget_minutes: None,
            budget_amount: None,
            retainer: Some(super::super::records::Retainer {
                amount: 1000,
                interval: "monthly".into(),
                next_date: next_date.into(),
                description: "Care".into(),
            }),
        }
    }

    fn retainer_ctx() -> IssueContext {
        IssueContext {
            draft: Draft {
                project: Some("hosting".into()),
                from_retainer: Some("2027-01-31".into()),
                time_entries: None,
                ..fixture_draft()
            },
            time_files: BTreeMap::new(),
            project: Some(ProjectSource {
                value: hosting("2027-01-31"),
                text: HOSTING_TEXT.into(),
            }),
            ..ctx()
        }
    }

    #[test]
    fn retainer_advances_next_date_in_the_same_change_set_and_drops_from_retainer() {
        let Issuance {
            document, changes, ..
        } = ok(&retainer_ctx());
        let text = serde_json::to_value(&document).unwrap();
        assert!(text.get("from_retainer").is_none());
        let issued = changes
            .iter()
            .find(|(p, _)| p.contains("/invoices/"))
            .and_then(|(_, t)| t.clone())
            .unwrap();
        assert!(!issued.contains("from_retainer"));
        assert_eq!(
            changes[HOSTING].as_deref(),
            Some(
                &HOSTING_TEXT.replace("next_date: \"2027-01-31\"", "next_date: \"2027-02-28\"")[..]
            )
        );
    }

    #[test]
    fn retainer_leaves_the_project_alone_for_a_stale_draft() {
        let c = IssueContext {
            project: Some(ProjectSource {
                value: hosting("2027-02-28"),
                text: HOSTING_TEXT.into(),
            }),
            ..retainer_ctx()
        };
        assert!(!ok(&c).changes.contains_key(HOSTING));
    }

    #[test]
    fn retainer_leaves_the_project_alone_without_a_project_in_the_context() {
        let c = IssueContext {
            project: None,
            ..retainer_ctx()
        };
        assert!(!ok(&c).changes.contains_key(HOSTING));
    }

    #[test]
    fn retainer_advances_only_for_an_invoice() {
        let base = retainer_ctx();
        let c = IssueContext {
            draft: Draft {
                project: Some("hosting".into()),
                from_retainer: Some("2027-01-31".into()),
                ..credit_draft()
            },
            ..base
        };
        assert!(!ok(&c).changes.contains_key(HOSTING));
    }

    // --- issue-flow.test.ts (pure parts) ----------------------------------------------------

    const FLOW_ENTRY: &str = "01M5B0000038DJQW16BGNTZ49E";
    const FLOW_TIME: &str = ".kh/business/time/2026-10.jsonl";
    const OLD_LOG: &str = "# Log\n\n- 2026-10-26 10:00:00 Sent RE-2026-0001 #business\n";
    const PROJECT_PATH: &str = ".kh/business/clients/acme-gmbh/projects/website.yaml";

    fn draft_file() -> String {
        draft_path(DRAFT_ID)
    }

    fn issued_at(n: &str) -> String {
        format!("{ROOT}/invoices/2026/{n}.yaml")
    }

    fn flow_now() -> i64 {
        local_ms(2026, 11, 2, 9, 30, 0)
    }

    fn edit_issued(text: &str, f: impl FnOnce(&mut Value)) -> String {
        let mut v = parse_yaml(text).unwrap();
        f(&mut v);
        stringify_yaml(&v, &key_order(RecordKind::Issued))
    }

    /// The fixture invoice under another number and draft id.
    fn other_invoice(template: &str, number: &str) -> String {
        edit_issued(template, |v| {
            v["number"] = json!(number);
            v["payment"]["reference"] = json!(number);
            v["draft_id"] = json!(format!(
                "01M50ARQ007CHPV05AFMSY38D{}",
                &number[number.len() - 1..]
            ));
        })
    }

    /// Fixture repo with RE-2026-0042 issued and the draft billing one unbilled entry.
    fn base_files() -> BTreeMap<String, String> {
        let mut m = fixture_repo();
        let entry = format!(
            "{{\"id\":\"{FLOW_ENTRY}\",\"date\":\"2026-10-20\",\"minutes\":120,\"client\":\"acme-gmbh\",\"project\":\"website\",\"note\":\"Fixes\"}}\n"
        );
        m.get_mut(FLOW_TIME).unwrap().push_str(&entry);
        m.get_mut(&draft_file())
            .unwrap()
            .push_str(&format!("time_entries:\n  - {FLOW_ENTRY}\n"));
        let invoice = m[&issued_at("RE-2026-0001")].clone();
        m.insert(
            issued_at("RE-2026-0042"),
            other_invoice(&invoice, "RE-2026-0042"),
        );
        m.insert(LOG.into(), OLD_LOG.into());
        m
    }

    fn source_of(files: &BTreeMap<String, String>) -> IssueSource {
        loaded_source(load_business_repo(files, &[]), files.clone(), &[])
    }

    fn context_of(files: &BTreeMap<String, String>) -> IssueContext {
        build_issue_context(
            &source_of(files),
            DRAFT_ID,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        )
        .unwrap_or_else(|e| panic!("{e:?}"))
    }

    /// Applies a change set the way a commit would.
    fn apply(files: &mut BTreeMap<String, String>, changes: &TextChanges) {
        for (p, c) in changes {
            match c {
                Some(c) => files.insert(p.clone(), c.clone()),
                None => files.remove(p),
            };
        }
    }

    fn commit(files: &BTreeMap<String, String>) -> Res<IssueCommit> {
        issue_from_fresh(
            &source_of(files),
            DRAFT_ID,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        )
    }

    #[test]
    fn context_collects_the_series_numbers_of_every_year_from_the_tree() {
        let mut f = base_files();
        // Invalid content still blocks its number: only the path counts.
        f.insert(
            format!("{ROOT}/invoices/2025/RE-2025-0007.yaml"),
            "not: [valid".into(),
        );
        let ctx = context_of(&f);
        let mut numbers = ctx.existing_numbers.clone();
        numbers.sort();
        assert_eq!(numbers, ["RE-2025-0007", "RE-2026-0001", "RE-2026-0042"]);
        assert!(ctx.credit_note_numbers.is_empty());
        assert_eq!(ctx.time_files.keys().collect::<Vec<_>>(), [FLOW_TIME]);
        assert_eq!(ctx.client_log.as_deref(), Some(OLD_LOG));
        assert_eq!(ctx.draft.id, DRAFT_ID);
    }

    #[test]
    fn context_lists_issued_credit_notes() {
        let mut f = base_files();
        let text = edit_issued(&f[&issued_at("RE-2026-0042")], |v| {
            v["type_code"] = json!(381);
            v["kind"] = json!("credit-note");
            v["corrects"] = json!("RE-2026-0001");
        });
        f.insert(issued_at("RE-2026-0042"), text);
        assert_eq!(context_of(&f).credit_note_numbers, ["RE-2026-0042"]);
    }

    #[test]
    fn context_gives_no_log_when_the_client_has_none() {
        let mut f = base_files();
        f.remove(LOG);
        assert_eq!(context_of(&f).client_log, None);
    }

    #[test]
    fn context_refuses_an_unknown_draft_an_issued_draft_and_an_impossible_date() {
        let other = "01M5KA3Q00W16BGNTZ49EKRX28";
        let err = |f: &BTreeMap<String, String>, id: &str, date: &str| {
            build_issue_context(&source_of(f), id, date, flow_now(), &TimeZone::system())
                .unwrap_err()
        };
        assert_eq!(
            err(&base_files(), other, "2026-11-02"),
            refuse("draft", format!("No draft {other}."))
        );
        let mut issued = base_files();
        issued.remove(&draft_file());
        let text = edit_issued(&issued[&issued_at("RE-2026-0042")], |v| {
            v["draft_id"] = json!(DRAFT_ID);
        });
        issued.insert(issued_at("RE-2026-0042"), text);
        assert_eq!(
            err(&issued, DRAFT_ID, "2026-11-02"),
            refuse("draft", "This draft was already issued.")
        );
        assert_eq!(
            err(&base_files(), DRAFT_ID, "2026-02-30"),
            refuse("issue_date", "Enter the issue date as YYYY-MM-DD.")
        );
    }

    #[test]
    fn preview_shows_the_next_number_totals_due_date_and_legal_notes() {
        let p = preview_issue(
            &source_of(&base_files()),
            DRAFT_ID,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        )
        .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(p.number, "RE-2026-0043");
        assert_eq!(p.kind, "invoice");
        assert_eq!(p.client, "Acme GmbH");
        assert_eq!(p.issue_date, "2026-11-02");
        assert_eq!(p.due_date.as_deref(), Some("2026-11-16"));
        assert_eq!(p.currency, "EUR");
        // Rust fixture: one line, 71250 net (TS fixture: three lines, 84250 net).
        assert_eq!(
            (p.totals.net, p.totals.vat, p.totals.gross),
            (71250, 13538, 84788)
        );
        assert_eq!(p.lines.len(), 1);
        assert!(p.legal_notes.is_empty());
        assert!(p.warnings.is_empty());
    }

    #[test]
    fn preview_takes_the_year_of_the_issue_date() {
        let p = preview_issue(
            &source_of(&base_files()),
            DRAFT_ID,
            "2027-01-04",
            flow_now(),
            &TimeZone::system(),
        );
        assert_eq!(p.unwrap().number, "RE-2027-0001");
    }

    #[test]
    fn preview_passes_issue_refusals_through() {
        let mut f = base_files();
        let d = f[&draft_file()].replace("vat_category: S", "vat_category: Z");
        f.insert(draft_file(), d);
        let p = preview_issue(
            &source_of(&f),
            DRAFT_ID,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        );
        let paths = paths_of(p);
        assert!(paths.iter().any(|p| p.starts_with("lines")), "{paths:?}");
    }

    #[test]
    fn preview_refuses_a_draft_whose_time_entries_are_already_billed() {
        let mut f = base_files();
        let t = f[FLOW_TIME].replace(
            "\"note\":\"Fixes\"",
            "\"invoice\":\"RE-2026-0042\",\"note\":\"Fixes\"",
        );
        f.insert(FLOW_TIME.into(), t);
        let e = preview_issue(
            &source_of(&f),
            DRAFT_ID,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        )
        .unwrap_err();
        assert_eq!(
            e[0].message,
            format!("time_entries[0]: time entry {FLOW_ENTRY} is already billed on RE-2026-0042")
        );
    }

    fn warnings_for(f: &BTreeMap<String, String>, date: &str) -> Vec<String> {
        preview_issue(
            &source_of(f),
            DRAFT_ID,
            date,
            flow_now(),
            &TimeZone::system(),
        )
        .unwrap_or_else(|e| panic!("{e:?}"))
        .warnings
    }

    #[test]
    fn warns_for_an_issue_date_out_of_order_or_in_the_future() {
        assert!(warnings_for(&base_files(), "2026-11-02").is_empty());
        let mut f = base_files();
        let text = edit_issued(&f[&issued_at("RE-2026-0042")], |v| {
            v["issue_date"] = json!("2026-10-30");
            v["due_date"] = json!("2026-11-13");
        });
        f.insert(issued_at("RE-2026-0042"), text);
        assert_eq!(
            warnings_for(&f, "2026-10-28"),
            ["The issue date is out of order with RE-2026-0042 (2026-10-30). Issue anyway?"]
        );
        assert!(warnings_for(&f, "2026-10-30").is_empty());
        assert!(warnings_for(&base_files(), "2026-11-09").is_empty());
        assert_eq!(
            warnings_for(&base_files(), "2026-11-10"),
            ["The issue date is in the future. Issue anyway?"]
        );
    }

    fn credit_files(already_credited: Option<i64>) -> BTreeMap<String, String> {
        let mut f = base_files();
        let d = fixture_repo()[&draft_file()]
            .replace("kind: invoice", "kind: credit-note\ncorrects: RE-2026-0001");
        f.insert(draft_file(), d);
        match already_credited {
            None => {
                f.remove(&issued_at("RE-2026-0042"));
            }
            Some(n) => {
                let text = edit_issued(&f[&issued_at("RE-2026-0042")], |v| {
                    let m = v.as_object_mut().unwrap();
                    m.remove("due_date");
                    m.insert("type_code".into(), json!(381));
                    m.insert("kind".into(), json!("credit-note"));
                    m.insert("corrects".into(), json!("RE-2026-0001"));
                    m.insert(
                        "lines".into(),
                        json!([{ "description": "Part", "quantity": "1", "unit": "C62",
                            "unit_price": n, "vat_category": "S", "vat_rate": "0" }]),
                    );
                    m.insert(
                        "totals".into(),
                        json!({ "net": n, "vat": 0, "gross": n, "breakdown": [
                            { "category": "S", "rate": "0", "taxable": n, "tax": 0 }] }),
                    );
                });
                f.insert(issued_at("RE-2026-0042"), text);
            }
        }
        f
    }

    #[test]
    fn warns_for_a_credit_note_larger_than_the_uncredited_rest() {
        assert!(warnings_for(&credit_files(None), "2026-11-02").is_empty());
        assert_eq!(
            warnings_for(&credit_files(Some(100)), "2026-11-02"),
            ["This credit note is 1.00 EUR more than the amount still open on RE-2026-0001."]
        );
    }

    #[test]
    fn from_fresh_writes_document_deletes_draft_bills_time_and_logs() {
        let c = commit(&base_files()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(c.number, "RE-2026-0043");
        assert_eq!(c.message, "business: issue RE-2026-0043 for acme-gmbh");
        let mut keys: Vec<&str> = c.changes.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut want = [
            issued_at("RE-2026-0043"),
            draft_file(),
            FLOW_TIME.to_string(),
            LOG.to_string(),
        ];
        want.sort();
        assert_eq!(keys, want);
        assert_eq!(c.changes[&draft_file()], None);
        assert!(
            c.changes[&issued_at("RE-2026-0043")]
                .as_deref()
                .unwrap()
                .contains("number: RE-2026-0043")
        );
        let time = c.changes[FLOW_TIME].as_deref().unwrap();
        let line = time.lines().find(|l| l.contains(FLOW_ENTRY)).unwrap();
        assert!(line.contains("\"invoice\":\"RE-2026-0043\""));
        let log = c.changes[LOG].as_deref().unwrap();
        assert_eq!(
            log.strip_prefix(OLD_LOG),
            Some("- 2026-11-02 09:30:00 Issued RE-2026-0043 (847.88 EUR) #business\n")
        );
    }

    #[test]
    fn from_fresh_advances_a_retainer_once() {
        let mut files = base_files();
        let project = format!(
            "# hand-edited\n{}retainer:\n  amount: 1000\n  interval: monthly\n  next_date: \"2026-11-01\"\n  description: Care\n",
            files[PROJECT_PATH]
        );
        files.insert(PROJECT_PATH.into(), project.clone());
        files
            .get_mut(&draft_file())
            .unwrap()
            .push_str("from_retainer: \"2026-11-01\"\n");
        let one = commit(&files).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(
            one.changes[PROJECT_PATH].as_deref(),
            Some(&project.replace("next_date: \"2026-11-01\"", "next_date: \"2026-12-01\"")[..])
        );
        assert!(
            !one.changes[&issued_at("RE-2026-0043")]
                .as_deref()
                .unwrap()
                .contains("from_retainer")
        );

        // A stale second draft for the same period: the project has moved on, so it stays.
        apply(&mut files, &one.changes);
        let second = "01M5KA3Q00W16BGNTZ49EKRX29";
        files.insert(
            draft_path(second),
            format!(
                "{}from_retainer: \"2026-11-01\"\n",
                fixture_repo()[&draft_file()].replace(DRAFT_ID, second)
            ),
        );
        let again = issue_from_fresh(
            &source_of(&files),
            second,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        )
        .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(again.number, "RE-2026-0044");
        assert!(!again.changes.contains_key(PROJECT_PATH));
    }

    #[test]
    fn from_fresh_takes_the_next_number_never_an_overwrite() {
        let mut files = base_files();
        let preview = preview_issue(
            &source_of(&files),
            DRAFT_ID,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        );
        assert_eq!(preview.unwrap().number, "RE-2026-0043");
        let theirs = other_invoice(&files[&issued_at("RE-2026-0001")], "RE-2026-0043");
        files.insert(issued_at("RE-2026-0043"), theirs);
        let c = commit(&files).unwrap();
        assert_eq!(c.number, "RE-2026-0044");
        assert!(!c.changes.contains_key(&issued_at("RE-2026-0043")));
        assert!(
            c.changes[&issued_at("RE-2026-0044")]
                .as_deref()
                .unwrap()
                .contains("number: RE-2026-0044")
        );
    }

    #[test]
    fn from_fresh_refuses_when_issue_refuses_or_the_draft_was_issued_meanwhile() {
        let mut files = base_files();
        let d = files[&draft_file()].replace("vat_category: S", "vat_category: Z");
        files.insert(draft_file(), d);
        assert!(commit(&files).is_err());

        let mut files = base_files();
        let theirs = edit_issued(&files[&issued_at("RE-2026-0001")], |v| {
            v["number"] = json!("RE-2026-0043");
            v["payment"]["reference"] = json!("RE-2026-0043");
            v["draft_id"] = json!(DRAFT_ID);
        });
        files.remove(&draft_file());
        files.insert(issued_at("RE-2026-0043"), theirs);
        assert_eq!(
            commit(&files).unwrap_err(),
            refuse("draft", "This draft was already issued.")
        );
    }

    #[test]
    fn numbers_held_only_by_an_artifact_count_as_taken() {
        let pdf = format!("{ROOT}/invoices/2026/RE-2026-0043.pdf");
        let mut files = base_files();
        files.insert(pdf.clone(), "%PDF".into());
        assert!(
            context_of(&files)
                .existing_numbers
                .contains(&"RE-2026-0043".to_string())
        );
        let c = commit(&files).unwrap();
        assert_eq!(c.number, "RE-2026-0044");
        assert!(!c.changes.keys().any(|p| p.contains("RE-2026-0043")));
    }

    #[test]
    fn failed_paths_still_count_as_tree_paths() {
        let files = base_files();
        let failed = [issued_at("RE-2026-0043")];
        let source = loaded_source(load_business_repo(&files, &[]), files, &failed);
        let c = issue_from_fresh(
            &source,
            DRAFT_ID,
            "2026-11-02",
            flow_now(),
            &TimeZone::system(),
        )
        .unwrap();
        assert_eq!(c.number, "RE-2026-0044");
    }

    #[test]
    fn frozen_clashes_refuse_an_issued_document_whose_number_exists_as_any_frozen_file() {
        let tree = [
            format!("{ROOT}/invoices/2026/RE-2026-0043.xml"),
            format!("{ROOT}/offers/2026/AN-2026-002.sha256"),
        ];
        let one = |p: &str| TextChanges::from([(p.to_string(), Some("new".to_string()))]);
        assert_eq!(
            frozen_clashes(&tree, &one(&issued_at("RE-2026-0043"))),
            [issued_at("RE-2026-0043")]
        );
        let offer = format!("{ROOT}/offers/2026/AN-2026-002.yaml");
        assert_eq!(frozen_clashes(&tree, &one(&offer)), [offer]);
        assert!(frozen_clashes(&tree, &one(&issued_at("RE-2026-0044"))).is_empty());
    }

    #[test]
    fn frozen_clashes_report_an_existing_issued_file_and_any_deletion() {
        let tree = [issued_at("RE-2026-0042")];
        let changes = TextChanges::from([
            (issued_at("RE-2026-0042"), Some("x".into())),
            (issued_at("RE-2026-0043"), Some("new".into())),
            (format!("{ROOT}/offers/2026/AN-2026-001.yaml"), None),
            (format!("{ROOT}/invoices/2026/RE-2026-0042.pdf"), None),
            (draft_file(), None),
        ]);
        let mut got = frozen_clashes(&tree, &changes);
        got.sort();
        let mut want = vec![
            issued_at("RE-2026-0042"),
            format!("{ROOT}/offers/2026/AN-2026-001.yaml"),
            format!("{ROOT}/invoices/2026/RE-2026-0042.pdf"),
        ];
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn issued_notice_uses_the_exact_copy() {
        assert_eq!(
            issued_notice("RE-2026-0043"),
            "Issued RE-2026-0043. Generate the PDF with your generator; kaihuman shows \"PDF missing\" until it is in the repo."
        );
    }
}
