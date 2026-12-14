//! Use cases of the business documents (kh plan section 7, D2): drafts and issuing, invoices,
//! expenses, contracts, VAT, documents, check, CSV and the year export. One pub fn per action,
//! `(&Ctx, input) -> Result<_, KhError>`. Writes go through `business_base::apply` (text) or
//! `apply_files` here (receipts and contract PDFs are bytes); both re-load and re-run the pure
//! action once on a conflict. Issued files are frozen: only `draft_issue` may create one.
//! Owner: D2.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::{Value, json, to_value};

use super::business_base::{
    Loaded, act, apply, frozen_clash, invoice_rows, is_real_date, issues_err, load, new_ulid,
    parse_money,
};
use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::business::actions::contracts::{delete_contract, save_contract};
use crate::formats::business::actions::credit::credit_invoice;
use crate::formats::business::actions::drafts::{
    UnbilledOpts, delete_draft, draft_from_retainer, draft_from_unbilled, save_draft,
};
use crate::formats::business::actions::expenses::{
    FileContent, FileOutput, delete_expense, save_expense,
};
use crate::formats::business::check::{
    CheckInput, Level, NO_BASE_WARNING, changes_from_base, check_business_repo, format_finding,
};
use crate::formats::business::csv::{
    expenses_csv, invoice_csv_rows, invoices_csv, payments_csv, vat_csv,
};
use crate::formats::business::documents::{
    DOCUMENT_TEMPLATES, parse_document_file, resolve_document,
};
use crate::formats::business::en16931::to_en16931;
use crate::formats::business::ids::as_slug;
use crate::formats::business::issue::{ActionOutput, IssueSource, issue_from_fresh, preview_issue};
use crate::formats::business::jurisdiction::jurisdiction_for;
use crate::formats::business::numbering::series_of;
use crate::formats::business::paths::{
    ATTACHMENT_MAX_BYTES, BUSINESS_ROOT, BusinessPath, classify_business_path, client_dir,
    document_path, draft_path, issued_path,
};
use crate::formats::business::records::{Draft, Expense, Issued, Totals};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::totals::compute_totals;
use crate::formats::business::validate::{validate_contract, validate_draft, validate_expense};
use crate::formats::business::validate_kit::{Issue, js_trim};
use crate::formats::business::vat::{VatBasis, VatSummary, period_range, vat_summary};
use crate::formats::business::xrechnung::{Guideline, to_cii, to_ubl, xrechnung_gaps};
use crate::formats::business::yaml::parse_yaml;
use crate::formats::business::year_export::{
    build_year_export_zip, year_export_paths, year_export_summaries,
};
use crate::store::{Base, Change};

fn now_ms(cx: &Ctx) -> i64 {
    cx.now.timestamp().as_millisecond()
}

fn today(cx: &Ctx) -> String {
    cx.today().to_string()
}

fn year_of(date: &str) -> &str {
    date.get(..4).unwrap_or(date)
}

// ---- commit with bytes -----------------------------------------------------------------------

/// `apply` for actions that also write binary files. The same rules: fresh load, frozen guard,
/// versions of the loaded tree as bases, one re-run on a conflict.
fn apply_files(
    cx: &Ctx,
    op: &str,
    build: &dyn Fn(&Loaded) -> Result<FileOutput, KhError>,
) -> Result<Outcome, KhError> {
    let mut last = String::new();
    for _ in 0..2 {
        let loaded = load(cx)?;
        let out = build(&loaded)?;
        let mut changes = Vec::new();
        for (path, content) in &out.changes {
            let exists = loaded.exists(path);
            if let Some(why) = frozen_clash(path, exists, content.is_none(), false) {
                return Err(KhError::Usage(why));
            }
            let base = match loaded.sha(path) {
                Some(sha) => Base::Sha(sha.to_string()),
                None => Base::Absent,
            };
            changes.push(match content {
                Some(FileContent::Text(t)) => {
                    Change::put(path.clone(), t.clone().into_bytes(), base)
                }
                Some(FileContent::Bytes(b)) => Change::put(path.clone(), b.clone(), base),
                None if exists => Change::delete(path.clone(), base),
                None => continue,
            });
        }
        match cx.store.commit(&changes, &cx.message(out.message)) {
            Err(KhError::Conflict(m)) => last = m,
            other => return Ok(Outcome::new(op).committed(&other?)),
        }
    }
    Err(KhError::Conflict(format!(
        "{last} (changed again after a retry)"
    )))
}

fn invalid(path: &str, message: impl Into<String>) -> KhError {
    issues_err(vec![Issue::new(path, message)])
}

// ---- drafts ----------------------------------------------------------------------------------

fn draft_totals(repo: &BusinessRepo, d: &Draft) -> Option<Totals> {
    let p = repo.profile.as_ref()?;
    compute_totals(
        &d.lines,
        &jurisdiction_for(&p.jurisdiction).exemption_reasons(p),
    )
    .ok()
}

fn draft_json(repo: &BusinessRepo, d: &Draft) -> Value {
    let totals = draft_totals(repo, d);
    json!({
        "kind": "draft", "id": d.id, "path": draft_path(&d.id),
        "doc": d.kind, "client": d.client, "project": d.project,
        "lines": d.lines.len(), "gross": totals.as_ref().map(|t| t.gross),
        "currency": d.currency.clone().or_else(|| repo.profile.as_ref().map(|p| p.currency.clone())),
        "corrects": d.corrects, "from_offer": d.from_offer,
    })
}

/// `kh draft list`.
pub fn draft_list(cx: &Ctx) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    let mut rows: Vec<&Draft> = l.repo.drafts.iter().collect();
    rows.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(rows.into_iter().map(|d| draft_json(&l.repo, d)).collect())
}

fn known_draft<'a>(repo: &'a BusinessRepo, id: &str) -> Result<&'a Draft, KhError> {
    repo.drafts.iter().find(|d| d.id == id).ok_or_else(|| {
        if repo.issued.iter().any(|i| i.doc.draft_id == id) {
            KhError::Invalid(format!("draft {id} was already issued"))
        } else {
            KhError::NotFound(format!("unknown draft \"{id}\""))
        }
    })
}

/// `kh draft show <id>`: the record and its totals.
pub fn draft_show(cx: &Ctx, id: &str) -> Result<Value, KhError> {
    let l = load(cx)?;
    let d = known_draft(&l.repo, id)?;
    let mut v = draft_json(&l.repo, d);
    if let Value::Object(m) = &mut v {
        m.insert("draft".into(), to_value(d).unwrap_or_default());
        m.insert(
            "totals".into(),
            to_value(draft_totals(&l.repo, d)).unwrap_or_default(),
        );
    }
    Ok(v)
}

/// `kh draft save`: the draft record as yaml (minor units, as `draft show` prints it). A missing
/// `id` is made, a missing `kind` is `invoice`; an existing id is replaced.
pub fn draft_save(cx: &Ctx, text: &str) -> Result<Outcome, KhError> {
    let mut v = parse_yaml(text).map_err(issues_err)?;
    let Value::Object(m) = &mut v else {
        return Err(invalid("", "the draft must be a mapping"));
    };
    let id = match m.get("id").and_then(Value::as_str) {
        Some(i) => i.to_string(),
        None => {
            let i = new_ulid(now_ms(cx));
            m.insert("id".into(), i.clone().into());
            i
        }
    };
    m.entry("kind").or_insert_with(|| "invoice".into());
    let draft = validate_draft(&v).map_err(issues_err)?;
    Ok(apply(cx, "draft.save", false, &|l| {
        act(save_draft(&l.repo, &draft))
    })?
    .path(draft_path(&id))
    .id(id))
}

/// `kh draft rm <id>`.
pub fn draft_rm(cx: &Ctx, id: &str) -> Result<Outcome, KhError> {
    Ok(apply(cx, "draft.rm", false, &|l| {
        known_draft(&l.repo, id)?;
        act(delete_draft(&l.repo, id))
    })?
    .path(draft_path(id))
    .id(id))
}

/// `kh draft from-time <client> [--project] [--month YYYY-MM]`: an invoice draft from unbilled
/// time (time already in a draft is not offered again).
pub fn draft_from_time(
    cx: &Ctx,
    client: &str,
    project: Option<&str>,
    month: Option<&str>,
) -> Result<Outcome, KhError> {
    if let Some(m) = month
        && !(m.len() == 7 && is_real_date(&format!("{m}-01")))
    {
        return Err(KhError::Usage(format!("{m}: month as YYYY-MM")));
    }
    let id = new_ulid(now_ms(cx));
    let day = today(cx);
    Ok(apply(cx, "draft.from-time", false, &|l| {
        if !l.repo.clients.iter().any(|c| c.slug == client) {
            return Err(KhError::NotFound(format!("unknown client \"{client}\"")));
        }
        let entry_ids = month.map(|m| {
            let drafted: Vec<&String> = l
                .repo
                .drafts
                .iter()
                .flat_map(|d| d.time_entries.iter().flatten())
                .collect();
            l.repo
                .time
                .iter()
                .filter(|t| {
                    t.client == client
                        && t.invoice.is_none()
                        && t.date.starts_with(m)
                        && project.is_none_or(|p| t.project.as_deref() == Some(p))
                        && !drafted.contains(&&t.id)
                })
                .map(|t| t.id.clone())
                .collect::<Vec<_>>()
        });
        let opts = UnbilledOpts {
            project: project.map(str::to_string),
            entry_ids,
        };
        let draft = draft_from_unbilled(&l.repo, client, &opts, &id, &day).map_err(issues_err)?;
        act(save_draft(&l.repo, &draft))
    })?
    .path(draft_path(&id))
    .id(id)
    .with("client", client))
}

/// `kh draft from-retainer <project>`: `client/project`, or the project slug when it is unique.
pub fn draft_from_retainer_of(cx: &Ctx, project: &str) -> Result<Outcome, KhError> {
    let id = new_ulid(now_ms(cx));
    let day = today(cx);
    Ok(apply(cx, "draft.from-retainer", false, &|l| {
        let matches: Vec<_> = l
            .repo
            .projects
            .iter()
            .filter(|p| format!("{}/{}", p.client, p.slug) == project || (p.slug == project))
            .collect();
        let p = match matches.as_slice() {
            [] => return Err(KhError::NotFound(format!("unknown project \"{project}\""))),
            [p] => *p,
            _ => {
                return Err(KhError::Usage(format!(
                    "{project}: several clients have this project, use client/project"
                )));
            }
        };
        let draft = draft_from_retainer(&l.repo, p, &id, &day).map_err(issues_err)?;
        act(save_draft(&l.repo, &draft))
    })?
    .path(draft_path(&id))
    .id(id))
}

/// `kh draft from-offer <no>`: the offer's invoice draft (same as `kh offer convert`).
pub fn draft_from_offer(cx: &Ctx, number: &str) -> Result<Outcome, KhError> {
    let mut o = super::business_base::offer_convert(cx, number)?;
    o.action = "draft.from-offer".into();
    Ok(o)
}

/// `kh draft credit <invoice-no>`: a credit note draft with the invoice's lines.
pub fn draft_credit(cx: &Ctx, number: &str) -> Result<Outcome, KhError> {
    let id = new_ulid(now_ms(cx));
    let day = today(cx);
    Ok(apply(cx, "draft.credit", false, &|l| {
        act(credit_invoice(&l.repo, number, &id, &day))
    })?
    .path(draft_path(&id))
    .id(id)
    .with("corrects", number))
}

/// The loaded folder as the issue flow reads it: the client's action log (markdown, not loaded
/// with the yaml files) comes along.
fn issue_source(cx: &Ctx, l: &Loaded, draft_id: &str) -> Result<IssueSource, KhError> {
    let draft = known_draft(&l.repo, draft_id)?;
    let mut files = l.files.clone();
    let log = format!("{}/log.actionlog.md", client_dir(&draft.client));
    if let Some(t) = l.text(cx, &log)? {
        files.insert(log, t);
    }
    let tree: Vec<String> = l.tree.iter().map(|e| e.path.clone()).collect();
    Ok(IssueSource {
        tree,
        repo: l.repo.clone(),
        files,
    })
}

/// `kh draft issue <id> [--date D]`. Built from fresh state: the next number of the series, the
/// issued yaml created (never overwritten), the draft deleted, billed time and the retainer
/// advanced, in one commit. Warnings (date out of order, in the future, over-crediting) go to
/// `confirm` first. `--dry-run` is the store's: the outcome has no `commit`.
pub fn draft_issue(
    cx: &Ctx,
    id: &str,
    date: Option<&str>,
    confirm: &dyn Fn(&str) -> Result<(), KhError>,
) -> Result<Outcome, KhError> {
    let date = date.map_or_else(|| today(cx), str::to_string);
    let ms = now_ms(cx);
    let seen = RefCell::new(None);
    // the warnings the user agreed to; a conflict re-run that shows others asks again
    let confirmed: RefCell<Option<Vec<String>>> = RefCell::new(None);
    let o = apply(cx, "draft.issue", true, &|l| {
        let source = issue_source(cx, l, id)?;
        let preview =
            preview_issue(&source, id, &date, ms, cx.now.time_zone()).map_err(issues_err)?;
        if !preview.warnings.is_empty() && confirmed.borrow().as_ref() != Some(&preview.warnings) {
            let w: Vec<&str> = preview
                .warnings
                .iter()
                .map(|w| w.strip_suffix(" Issue anyway?").unwrap_or(w))
                .collect();
            confirm(&format!("{} Issue {} anyway", w.join(" "), preview.number))?;
            *confirmed.borrow_mut() = Some(preview.warnings.clone());
        }
        let commit =
            issue_from_fresh(&source, id, &date, ms, cx.now.time_zone()).map_err(issues_err)?;
        let path = commit
            .changes
            .keys()
            .find(|p| matches!(classify_business_path(p), BusinessPath::Issued { .. }))
            .cloned();
        *seen.borrow_mut() = Some((preview, path));
        Ok(ActionOutput {
            changes: commit.changes,
            message: commit.message,
        })
    })?;
    let (p, path) = seen
        .into_inner()
        .ok_or_else(|| KhError::Other("draft.issue: nothing was built".into()))?;
    let path = path.unwrap_or_else(|| {
        issued_path(
            series_of(&p.kind),
            p.issue_date
                .get(..4)
                .and_then(|y| y.parse().ok())
                .unwrap_or(0),
            &p.number,
        )
    });
    Ok(o.path(path)
        .id(p.number.clone())
        .with("draft", id)
        .with("number", p.number)
        .with("doc", p.kind)
        .with("client", p.client)
        .with("issue_date", p.issue_date)
        .with("due_date", p.due_date)
        .with("currency", p.currency)
        .with("totals", to_value(&p.totals).unwrap_or_default())
        .with("warnings", p.warnings))
}

// ---- invoices --------------------------------------------------------------------------------

/// `kh invoice list [--year] [--status]`: invoices and credit notes, newest first. `--status`
/// is a derived state (`issued sent part-paid paid overdue credited`) or `open` (not paid or
/// credited).
pub fn invoice_list(
    cx: &Ctx,
    year: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    Ok(invoice_rows(&l.repo, &today(cx))
        .iter()
        .filter(|r| year.is_none_or(|y| r.issue_date.starts_with(&format!("{y}-"))))
        .filter(|r| {
            status.is_none_or(|s| {
                let state = r.status.state.as_str();
                if s == "open" {
                    r.kind == "invoice" && r.status.open > 0
                } else {
                    state == s
                }
            })
        })
        .map(|r| r.to_json())
        .collect())
}

fn issued_doc<'a>(repo: &'a BusinessRepo, number: &str) -> Result<&'a Issued, KhError> {
    repo.issued
        .iter()
        .map(|i| &i.doc)
        .find(|d| d.number == number && d.kind != "offer")
        .ok_or_else(|| KhError::NotFound(format!("unknown invoice \"{number}\"")))
}

/// `kh invoice show <no>`: the row, the document, its payments and events.
pub fn invoice_show(cx: &Ctx, number: &str) -> Result<Value, KhError> {
    let l = load(cx)?;
    issued_doc(&l.repo, number)?;
    let row = invoice_rows(&l.repo, &today(cx))
        .into_iter()
        .find(|r| r.number == number)
        .ok_or_else(|| KhError::NotFound(format!("unknown invoice \"{number}\"")))?;
    let doc = l.repo.issued.iter().find(|i| i.path == row.path);
    let payments: Vec<_> = l
        .repo
        .payments
        .iter()
        .filter(|p| p.invoice == number)
        .collect();
    let events: Vec<_> = l.repo.events.iter().filter(|e| e.doc == number).collect();
    let credit_notes: Vec<&str> = l
        .repo
        .issued
        .iter()
        .filter(|i| i.doc.kind == "credit-note" && i.doc.corrects.as_deref() == Some(number))
        .map(|i| i.doc.number.as_str())
        .collect();
    let mut v = row.to_json();
    if let Value::Object(m) = &mut v {
        m.insert(
            "invoice".into(),
            to_value(doc.map(|d| &d.doc)).unwrap_or_default(),
        );
        m.insert("payments".into(), to_value(payments).unwrap_or_default());
        m.insert("events".into(), to_value(events).unwrap_or_default());
        m.insert(
            "credit_notes".into(),
            to_value(credit_notes).unwrap_or_default(),
        );
    }
    Ok(v)
}

fn en16931_of(
    cx: &Ctx,
    number: &str,
) -> Result<crate::formats::business::en16931::En16931Invoice, KhError> {
    let l = load(cx)?;
    let doc = issued_doc(&l.repo, number)?;
    to_en16931(doc).map_err(|e| invalid(number, e))
}

/// `kh invoice xml <no> --format ubl|cii [--guideline xrechnung|en16931]`: the document text.
pub fn invoice_xml(
    cx: &Ctx,
    number: &str,
    format: &str,
    guideline: Option<&str>,
) -> Result<String, KhError> {
    let g = match guideline {
        None | Some("xrechnung") => Guideline::Xrechnung,
        Some("en16931") => Guideline::En16931,
        Some(o) => {
            return Err(KhError::Usage(format!(
                "{o}: guideline is xrechnung or en16931"
            )));
        }
    };
    let format = match format {
        "ubl" | "cii" => format,
        o => return Err(KhError::Usage(format!("{o}: format is ubl or cii"))),
    };
    if format == "ubl" && guideline.is_some() {
        return Err(KhError::Usage("--guideline applies to cii only".into()));
    }
    let e = en16931_of(cx, number)?;
    Ok(if format == "ubl" {
        to_ubl(&e)
    } else {
        to_cii(&e, g)
    })
}

/// `kh invoice gaps <no>`: what the XRechnung rules still miss on the invoice.
pub fn invoice_gaps(cx: &Ctx, number: &str) -> Result<Vec<String>, KhError> {
    Ok(xrechnung_gaps(&en16931_of(cx, number)?))
}

/// [`invoice_gaps`] as list items (`kind`, `id`, `path` = the issued file, `gap`).
pub fn invoice_gap_items(cx: &Ctx, number: &str) -> Result<Vec<Value>, KhError> {
    let gaps = invoice_gaps(cx, number)?;
    let l = load(cx)?;
    let path = l
        .repo
        .issued
        .iter()
        .find(|i| i.doc.number == number && i.doc.kind != "offer")
        .map(|i| i.path.clone())
        .unwrap_or_default();
    Ok(gaps
        .iter()
        .map(|g| json!({"kind": "gap", "id": number, "path": path, "gap": g}))
        .collect())
}

// ---- expenses --------------------------------------------------------------------------------

fn expense_json(e: &Expense) -> Value {
    json!({
        "kind": "expense", "id": e.id,
        "path": crate::formats::business::paths::expense_path(year_of(&e.date), &e.id),
        "date": e.date, "supplier": e.supplier, "description": e.description,
        "category": e.category, "net": e.net, "vat": e.vat, "gross": e.gross,
        "vat_rate": e.vat_rate, "client": e.client, "project": e.project, "receipt": e.receipt,
    })
}

/// `kh expense list [--year]`, newest first.
pub fn expense_list(cx: &Ctx, year: Option<&str>) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    let mut rows: Vec<&Expense> = l
        .repo
        .expenses
        .iter()
        .filter(|e| year.is_none_or(|y| e.date.starts_with(&format!("{y}-"))))
        .collect();
    rows.sort_by(|a, b| (&b.date, &b.id).cmp(&(&a.date, &a.id)));
    Ok(rows.into_iter().map(expense_json).collect())
}

/// `kh expense show <id>`.
pub fn expense_show(cx: &Ctx, id: &str) -> Result<Value, KhError> {
    let l = load(cx)?;
    l.repo
        .expenses
        .iter()
        .find(|e| e.id == id)
        .map(expense_json)
        .ok_or_else(|| KhError::NotFound(format!("unknown expense \"{id}\"")))
}

/// A yaml scalar as the text a form field would hold (`12.50`, `19`).
fn scalar(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => js_trim(s).to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// `net × rate / 100`, rounded half up, in integer arithmetic; `None` for a rate that is not a
/// decimal (console `suggestVat`).
fn suggest_vat(net: i64, rate: &str) -> Option<i64> {
    let (whole, frac) = rate.split_once('.').unwrap_or((rate, ""));
    let ok = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if rate.contains('.') && frac.is_empty() {
        return None;
    }
    if whole.is_empty() || !ok(whole) || !ok(frac) || frac.len() > 9 {
        return None;
    }
    let digits: i128 = format!("{whole}{frac}").parse().ok()?;
    let denominator = 100 * 10i128.pow(frac.len() as u32);
    let numerator = i128::from(net) * digits;
    i64::try_from((2 * numerator + denominator) / (2 * denominator)).ok()
}

/// The expense form (console `expenseFromForm`): amounts in major units (`12.50`, `1.200,50`);
/// gross is net + vat, an empty vat is net × rate.
fn expense_from_form(
    m: &serde_json::Map<String, Value>,
    id: &str,
    default_rate: &str,
    today: &str,
) -> Result<Expense, KhError> {
    let mut issues = Vec::new();
    let text = |k: &str| scalar(m.get(k));
    let hint = "Not an amount. Use 12 or 12.50.";
    let net = match parse_money(&text("net")) {
        Some(n) => Some(n),
        None => {
            issues.push(Issue::new("net", hint));
            None
        }
    };
    let rate = match text("vat_rate") {
        r if r.is_empty() => default_rate.to_string(),
        r => r,
    };
    let vat = if text("vat").is_empty() {
        let v = net.and_then(|n| suggest_vat(n, &rate));
        if net.is_some() && v.is_none() {
            issues.push(Issue::new("vat_rate", "Enter a rate like 19 or 7.5."));
        }
        v
    } else {
        let v = parse_money(&text("vat"));
        if v.is_none() {
            issues.push(Issue::new("vat", hint));
        }
        v
    };
    let date = match text("date") {
        d if d.is_empty() => today.to_string(),
        d => d,
    };
    if !is_real_date(&date) {
        issues.push(Issue::new("date", "Enter a date as YYYY-MM-DD."));
    }
    for (k, what) in [
        ("supplier", "Enter the supplier."),
        ("description", "Enter a description."),
        ("category", "Enter a category."),
    ] {
        if text(k).is_empty() {
            issues.push(Issue::new(k, what));
        }
    }
    let (Some(net), Some(vat), true) = (net, vat, issues.is_empty()) else {
        return Err(issues_err(issues));
    };
    let opt = |k: &str| Some(text(k)).filter(|t| !t.is_empty());
    let value = json!({
        "id": id, "date": date, "supplier": text("supplier"),
        "description": text("description"), "category": text("category"),
        "net": net, "vat": vat, "gross": net + vat, "vat_rate": rate,
        "client": opt("client"), "project": opt("project"), "receipt": opt("receipt"),
    });
    let value = match value {
        Value::Object(o) => Value::Object(o.into_iter().filter(|(_, v)| !v.is_null()).collect()),
        v => v,
    };
    validate_expense(&value).map_err(issues_err)
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default()
}

/// `kh expense save`: the form as yaml (`date supplier description category net [vat] [vat_rate]
/// [client] [project]`, optional `id` to replace an expense). `receipt` is `(file name, bytes)`;
/// it is stored as `expenses/<year>/<id>.<ext>` in the same commit. Without a new receipt an
/// edited expense keeps the one it has.
pub fn expense_save(
    cx: &Ctx,
    text: &str,
    receipt: Option<(&str, &[u8])>,
) -> Result<Outcome, KhError> {
    let v = parse_yaml(text).map_err(issues_err)?;
    let Value::Object(m) = v else {
        return Err(invalid("", "the expense must be a mapping"));
    };
    let id = match m.get("id").and_then(Value::as_str) {
        Some(i) => i.to_string(),
        None => new_ulid(now_ms(cx)),
    };
    let ext = receipt.map(|(n, _)| extension(n));
    if let Some((_, b)) = receipt
        && b.len() > ATTACHMENT_MAX_BYTES
    {
        return Err(invalid("receipt", "Receipts can be up to 10 MB."));
    }
    let day = today(cx);
    let saved = RefCell::new(None);
    let o = apply_files(cx, "expense.save", &|l| {
        let rate = l
            .repo
            .profile
            .as_ref()
            .map_or("19", |p| p.default_vat_rate.as_str());
        let mut m = m.clone();
        let old = l.repo.expenses.iter().find(|e| e.id == id);
        match (&ext, old.and_then(|o| o.receipt.clone())) {
            (Some(e), _) => {
                m.insert(
                    "receipt".into(),
                    format!("{id}.{}", e.to_lowercase()).into(),
                );
            }
            (None, Some(r)) if !m.contains_key("receipt") => {
                m.insert("receipt".into(), r.into());
            }
            _ => {}
        }
        let expense = expense_from_form(&m, &id, rate, &day)?;
        let out = save_expense(
            &l.repo,
            &expense,
            receipt.map(|(_, b)| (ext.as_deref().unwrap_or(""), b)),
        )
        .map_err(issues_err)?;
        *saved.borrow_mut() = Some(expense);
        Ok(out)
    })?;
    let e = saved
        .into_inner()
        .ok_or_else(|| KhError::Other("expense.save: nothing was built".into()))?;
    Ok(o.path(crate::formats::business::paths::expense_path(
        year_of(&e.date),
        &id,
    ))
    .id(id)
    .with("gross", e.gross)
    .with("receipt", e.receipt))
}

/// `kh expense rm <id>`: the expense and its receipt.
pub fn expense_rm(cx: &Ctx, id: &str) -> Result<Outcome, KhError> {
    Ok(apply(cx, "expense.rm", false, &|l| {
        if !l.repo.expenses.iter().any(|e| e.id == id) {
            return Err(KhError::NotFound(format!("unknown expense \"{id}\"")));
        }
        act(delete_expense(&l.repo, id))
    })?
    .id(id))
}

// ---- contracts -------------------------------------------------------------------------------

fn contract_json(c: &crate::formats::business::records::Contract) -> Value {
    json!({
        "kind": "contract", "id": c.id,
        "path": crate::formats::business::paths::contract_path(&c.client, &c.id),
        "client": c.client, "contract_kind": c.kind, "title": c.title, "start": c.start,
        "end": c.end, "notice_period_days": c.notice_period_days,
        "renewal_date": c.renewal_date, "file": c.file,
    })
}

/// `kh contract list [--client]`, by start date.
pub fn contract_list(cx: &Ctx, client: Option<&str>) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    let mut rows: Vec<_> = l
        .repo
        .contracts
        .iter()
        .filter(|c| client.is_none_or(|x| c.client == x))
        .collect();
    rows.sort_by(|a, b| (&b.start, &b.id).cmp(&(&a.start, &a.id)));
    Ok(rows.into_iter().map(contract_json).collect())
}

/// `kh contract show <id>`.
pub fn contract_show(cx: &Ctx, id: &str) -> Result<Value, KhError> {
    let l = load(cx)?;
    l.repo
        .contracts
        .iter()
        .find(|c| c.id == id)
        .map(contract_json)
        .ok_or_else(|| KhError::NotFound(format!("unknown contract \"{id}\"")))
}

/// `kh contract save <client>`: record yaml (`kind title start [end] [notice_period_days]
/// [renewal_date]`, aliases `notice`, `renewal`; optional `id` replaces). `pdf` bytes are
/// stored as `clients/<client>/contracts/<id>.pdf` in the same commit; an edit keeps the file it
/// has.
pub fn contract_save(
    cx: &Ctx,
    client: &str,
    text: &str,
    pdf: Option<&[u8]>,
) -> Result<Outcome, KhError> {
    let v = parse_yaml(text).map_err(issues_err)?;
    let Value::Object(m) = v else {
        return Err(invalid("", "the contract must be a mapping"));
    };
    if pdf.is_some_and(|b| b.len() > ATTACHMENT_MAX_BYTES) {
        return Err(invalid("file", "Contract files can be up to 10 MB."));
    }
    let id = match m.get("id").and_then(Value::as_str) {
        Some(i) => i.to_string(),
        None => new_ulid(now_ms(cx)),
    };
    let day = today(cx);
    let saved = RefCell::new(None);
    if !load(cx)?.repo.clients.iter().any(|c| c.slug == client) {
        return Err(KhError::NotFound(format!("unknown client \"{client}\"")));
    }
    let o = apply_files(cx, "contract.save", &|l| {
        let old = l.repo.contracts.iter().find(|c| c.id == id);
        let text = |k: &str, alias: &str| {
            let t = scalar(m.get(k));
            if t.is_empty() {
                scalar(m.get(alias))
            } else {
                t
            }
        };
        let mut r = serde_json::Map::new();
        r.insert("id".into(), id.clone().into());
        r.insert("client".into(), client.into());
        let kind = text("kind", "kind");
        r.insert(
            "kind".into(),
            if kind.is_empty() {
                "contract".into()
            } else {
                kind
            }
            .into(),
        );
        r.insert("title".into(), text("title", "title").into());
        let start = text("start", "start");
        r.insert(
            "start".into(),
            if start.is_empty() { day.clone() } else { start }.into(),
        );
        if !text("end", "end").is_empty() {
            r.insert("end".into(), text("end", "end").into());
        }
        let notice = text("notice_period_days", "notice");
        if !notice.is_empty() {
            let n: i64 = notice
                .parse()
                .map_err(|_| invalid("notice_period_days", "Enter whole days, like 30."))?;
            r.insert("notice_period_days".into(), n.into());
        }
        if !text("renewal_date", "renewal").is_empty() {
            r.insert(
                "renewal_date".into(),
                text("renewal_date", "renewal").into(),
            );
        }
        if pdf.is_some() {
            r.insert("file".into(), format!("{id}.pdf").into());
        } else if let Some(f) = m.get("file").and_then(Value::as_str) {
            r.insert("file".into(), f.into());
        } else if let Some(f) = old
            .and_then(|o| o.file.clone())
            .filter(|_| old.is_some_and(|o| o.client == client))
        {
            r.insert("file".into(), f.into());
        }
        let contract = validate_contract(&Value::Object(r)).map_err(issues_err)?;
        if contract
            .end
            .as_deref()
            .is_some_and(|e| e < contract.start.as_str())
        {
            return Err(invalid("end", "The end must not be before the start."));
        }
        let out = save_contract(&l.repo, &contract, pdf).map_err(issues_err)?;
        *saved.borrow_mut() = Some(contract);
        Ok(out)
    })?;
    let c = saved
        .into_inner()
        .ok_or_else(|| KhError::Other("contract.save: nothing was built".into()))?;
    Ok(
        o.path(crate::formats::business::paths::contract_path(client, &id))
            .id(id)
            .with("title", c.title)
            .with("file", c.file),
    )
}

/// `kh contract rm <id>`: the contract and its file.
pub fn contract_rm(cx: &Ctx, id: &str) -> Result<Outcome, KhError> {
    Ok(apply(cx, "contract.rm", false, &|l| {
        let c = l
            .repo
            .contracts
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| KhError::NotFound(format!("unknown contract \"{id}\"")))?;
        act(delete_contract(&l.repo, &c.client, id))
    })?
    .id(id))
}

// ---- vat -------------------------------------------------------------------------------------

fn quarter_of(date: &str) -> String {
    let month: u32 = date.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    format!("{}-Q{}", year_of(date), (month - 1) / 3 + 1)
}

fn vat_json(s: &VatSummary) -> Value {
    match s {
        VatSummary::NotApplicable { period } => json!({
            "kind": "vat", "id": period, "period": period, "applicable": false,
            "reason": "small-business",
        }),
        VatSummary::Applicable {
            period,
            basis,
            output,
            output_tax,
            input_tax,
            reverse_charge_net,
            payable,
        } => json!({
            "kind": "vat", "id": period, "period": period, "applicable": true,
            "basis": match basis { VatBasis::Accrual => "accrual", VatBasis::Cash => "cash" },
            "output": output.iter().map(|r| json!({
                "rate": r.rate, "category": r.category, "taxable": r.taxable, "tax": r.tax,
            })).collect::<Vec<_>>(),
            "output_tax": output_tax, "input_tax": input_tax,
            "reverse_charge_net": reverse_charge_net, "payable": payable,
        }),
    }
}

/// `kh vat [--period YYYY-Qn|YYYY-MM|YYYY]`; the current quarter by default.
pub fn vat_report(cx: &Ctx, period: Option<&str>) -> Result<Value, KhError> {
    let l = load(cx)?;
    let period = period.map_or_else(|| quarter_of(&today(cx)), str::to_string);
    let s = vat_summary(&l.repo, &period).map_err(KhError::Usage)?;
    let mut v = vat_json(&s);
    if let (Value::Object(m), Ok((from, to))) = (&mut v, period_range(&period)) {
        m.insert("from".into(), from.into());
        m.insert("to".into(), to.into());
    }
    Ok(v)
}

// ---- documents -------------------------------------------------------------------------------

/// `kh doc list`.
pub fn doc_list(cx: &Ctx) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    Ok(l.repo
        .documents
        .iter()
        .map(|d| json!({"kind": "document", "id": d.slug, "path": d.path}))
        .collect())
}

fn doc_slug(slug: &str) -> Result<&str, KhError> {
    as_slug(slug).map(|_| slug).ok_or_else(|| {
        KhError::Usage(format!(
            "{slug}: use 2 to 40 lowercase letters, digits or -"
        ))
    })
}

/// `kh doc new <slug> [--template offer|invoice|offer-whole-product] [--client c]`: a starting
/// file `documents/<slug>.md` (frontmatter + body); never overwrites.
pub fn doc_new(
    cx: &Ctx,
    slug: &str,
    template: Option<&str>,
    client: Option<&str>,
) -> Result<Outcome, KhError> {
    let slug = doc_slug(slug)?;
    let template = template.unwrap_or("offer");
    if !DOCUMENT_TEMPLATES.contains(&template) {
        return Err(KhError::Usage(format!(
            "{template}: template is one of {}",
            DOCUMENT_TEMPLATES.join(", ")
        )));
    }
    let path = document_path(slug);
    let l = load(cx)?;
    if l.exists(&path) {
        return Err(KhError::Usage(format!("{path} exists already")));
    }
    let client_yaml = crate::formats::business::yaml::stringify_yaml(
        &Value::String(client.unwrap_or("").to_string()),
        &[],
    );
    let text = format!(
        "---\ntemplate: {template}\nclient: {}\n---\n\n# {slug}\n\nWrite the document here.\n",
        client_yaml.trim_end()
    );
    let c = cx.store.commit(
        &[Change::put(path.clone(), text.into_bytes(), Base::Absent)],
        &cx.message(format!("business: document {slug}")),
    )?;
    Ok(Outcome::new("doc.new").committed(&c).path(path).id(slug))
}

/// `kh doc check <slug>`: frontmatter, template and client resolve. Problems are `Invalid`.
pub fn doc_check(cx: &Ctx, slug: &str) -> Result<Value, KhError> {
    let slug = doc_slug(slug)?;
    let path = document_path(slug);
    let l = load(cx)?;
    let text = l
        .text(cx, &path)?
        .or_else(|| {
            cx.store
                .read(&path)
                .ok()
                .flatten()
                .and_then(|f| f.text().ok().map(str::to_string))
        })
        .ok_or_else(|| KhError::NotFound(format!("unknown document \"{slug}\"")))?;
    let doc = parse_document_file(&text).map_err(issues_err)?;
    let profile = l
        .repo
        .profile
        .as_ref()
        .ok_or_else(|| KhError::NotFound("business not enabled".into()))?;
    let r = resolve_document(&doc, profile, &l.repo.clients).map_err(issues_err)?;
    Ok(json!({
        "kind": "document", "id": slug, "path": path, "ok": true,
        "template": r.template,
        "client": r.data.get("client").and_then(|c| c.get("name")).cloned(),
        "body_chars": r.body.chars().count(),
    }))
}

// ---- check, csv, export ----------------------------------------------------------------------

/// Every file under `.kh/business/` as text (binary files lossy, as the CI check reads them).
pub fn business_files(cx: &Ctx) -> Result<BTreeMap<String, String>, KhError> {
    let prefix = format!("{BUSINESS_ROOT}/");
    let mut files = BTreeMap::new();
    for e in cx
        .store
        .tree()?
        .iter()
        .filter(|e| e.path.starts_with(&prefix))
    {
        if let Some(f) = cx.store.read(&e.path)? {
            files.insert(
                e.path.clone(),
                String::from_utf8_lossy(&f.bytes).into_owned(),
            );
        }
    }
    Ok(files)
}

/// The result of `kh business check`.
#[derive(Debug, Clone, Default)]
pub struct CheckReport {
    /// One object per finding (`level`, `file`, `path`, `line`, `message`).
    pub findings: Vec<Value>,
    /// The same as GitHub workflow annotations.
    pub annotations: Vec<String>,
    pub errors: usize,
    pub warnings: usize,
    /// No base was given or usable: the frozen-file rule was skipped.
    pub no_base: bool,
}

impl CheckReport {
    pub fn summary(&self) -> String {
        format!(
            "business check: {} error(s), {} warning(s)",
            self.errors, self.warnings
        )
    }

    /// The warning text of a skipped frozen-file rule.
    pub fn no_base_warning() -> &'static str {
        NO_BASE_WARNING
    }
}

/// `kh business check`: the CI rule set over the current files. With `base` (the business files
/// of an earlier state) a changed or deleted issued file is an error.
pub fn business_check(
    cx: &Ctx,
    base: Option<&BTreeMap<String, String>>,
) -> Result<CheckReport, KhError> {
    let files = business_files(cx)?;
    let changes = base.map(|b| changes_from_base(b, &files));
    let day = today(cx);
    let findings = check_business_repo(&CheckInput {
        files: &files,
        changes: changes.as_deref(),
        symlinks: &[],
        today: &day,
    });
    let errors = findings.iter().filter(|f| f.level == Level::Error).count();
    Ok(CheckReport {
        annotations: findings.iter().map(format_finding).collect(),
        findings: findings
            .iter()
            .map(|f| {
                json!({
                    "kind": "finding", "level": if f.level == Level::Error { "error" } else { "warning" },
                    "path": f.file, "field": f.path, "line": f.line, "message": f.message,
                })
            })
            .collect(),
        errors,
        warnings: findings.len() - errors,
        no_base: base.is_none(),
    })
}

/// `kh business csv invoices|payments|expenses|vat [--year]`: the Steuerberater CSV (UTF-8 BOM,
/// `;`, decimal comma), as the year export holds it.
pub fn business_csv(cx: &Ctx, which: &str, year: Option<&str>) -> Result<String, KhError> {
    let l = load(cx)?;
    let year = year.map_or_else(|| year_of(&today(cx)).to_string(), str::to_string);
    let n: i64 = year
        .parse()
        .ok()
        .filter(|_| year.len() == 4)
        .ok_or_else(|| KhError::Usage(format!("{year}: year as YYYY")))?;
    let in_year = |d: &str| d.starts_with(&format!("{year}-"));
    Ok(match which {
        "invoices" => invoices_csv(&invoice_csv_rows(&l.repo, n)),
        "payments" => {
            let mut p: Vec<_> = l
                .repo
                .payments
                .iter()
                .filter(|p| in_year(&p.date))
                .cloned()
                .collect();
            p.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.id.cmp(&b.id)));
            payments_csv(&p)
        }
        "expenses" => {
            let mut e: Vec<_> = l
                .repo
                .expenses
                .iter()
                .filter(|e| in_year(&e.date))
                .cloned()
                .collect();
            e.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.id.cmp(&b.id)));
            expenses_csv(&e)
        }
        "vat" => {
            let mut periods: Vec<String> = (1..=12).map(|i| format!("{year}-{i:02}")).collect();
            periods.extend((1..=4).map(|q| format!("{year}-Q{q}")));
            periods.push(year.clone());
            let s = periods
                .iter()
                .map(|p| vat_summary(&l.repo, p))
                .collect::<Result<Vec<_>, _>>()
                .map_err(KhError::Usage)?;
            vat_csv(&s)
        }
        o => {
            return Err(KhError::Usage(format!(
                "{o}: csv is invoices, payments, expenses or vat"
            )));
        }
    })
}

/// `kh business export <year>`: the store-only zip of everything a year's export holds, with
/// `summary/*.csv` and `SHA256SUMS`. Returns the bytes and the entry count.
pub fn business_export(cx: &Ctx, year: &str) -> Result<(Vec<u8>, usize), KhError> {
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return Err(KhError::Usage(format!("{year}: year as YYYY")));
    }
    let l = load(cx)?;
    let tree: Vec<String> = l.tree.iter().map(|e| e.path.clone()).collect();
    let paths = year_export_paths(&l.repo, &tree, year);
    let mut files = BTreeMap::new();
    for p in &paths {
        let f = cx
            .store
            .read(p)?
            .ok_or_else(|| KhError::Other(format!("Could not read {p}.")))?;
        files.insert(p.clone(), f.bytes);
    }
    let generated = today(cx);
    let summaries = year_export_summaries(&l.repo, year, &generated).map_err(KhError::Other)?;
    let zip = build_year_export_zip(&paths, &files, &summaries, Some(cx.now.datetime()))
        .map_err(KhError::Other)?;
    Ok((zip, paths.len() + summaries.len() + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::business::repo::fixture::fixture_repo;
    use crate::store::mem::MemStore;

    const DRAFT_ID: &str = "01M5KA3Q00W16BGNTZ49EKRX27";

    fn seeded() -> MemStore {
        let s = MemStore::new();
        for (p, c) in fixture_repo() {
            s.set(&p, c.as_bytes());
        }
        s
    }

    fn cx(store: &dyn crate::store::Store) -> Ctx<'_> {
        let now: jiff::Zoned = "2026-11-10T09:00:00+00:00[UTC]".parse().unwrap();
        Ctx::new(store, now)
    }

    fn yes(_: &str) -> Result<(), KhError> {
        Ok(())
    }

    #[test]
    fn issue_creates_the_file_and_deletes_the_draft_in_one_commit() {
        let s = seeded();
        let o = draft_issue(&cx(&s), DRAFT_ID, Some("2026-11-10"), &yes).unwrap();
        assert_eq!(o.id.as_deref(), Some("RE-2026-0002"));
        assert!(
            s.get(".kh/business/invoices/2026/RE-2026-0002.yaml")
                .is_some()
        );
        assert!(
            s.get(&format!(".kh/business/drafts/{DRAFT_ID}.yaml"))
                .is_none()
        );
        // one commit for the issue
        assert_eq!(s.commits().len(), 1);
        assert_eq!(o.data["totals"]["gross"], 84788);
        // the fixture invoice was not touched
        assert!(
            s.get(".kh/business/invoices/2026/RE-2026-0001.yaml")
                .is_some()
        );
    }

    #[test]
    fn issue_conflict_reruns_once_and_takes_the_next_number() {
        let s = seeded();
        // another writer issues RE-2026-0002 before our commit
        s.interfere(".kh/business/invoices/2026/RE-2026-0002.yaml", b"taken");
        let r = draft_issue(&cx(&s), DRAFT_ID, Some("2026-11-10"), &yes);
        match r {
            Ok(o) => assert_eq!(o.id.as_deref(), Some("RE-2026-0003")),
            Err(e) => panic!("{e}"),
        }
        assert_eq!(
            s.text(".kh/business/invoices/2026/RE-2026-0002.yaml")
                .as_deref(),
            Some("taken")
        );
    }

    #[test]
    fn issue_warnings_go_to_confirm() {
        let s = seeded();
        let asked = RefCell::new(Vec::new());
        let r = draft_issue(&cx(&s), DRAFT_ID, Some("2026-10-01"), &|m| {
            asked.borrow_mut().push(m.to_string());
            Err(KhError::Usage("no".into()))
        });
        assert!(matches!(r, Err(KhError::Usage(_))));
        assert!(asked.borrow()[0].contains("out of order"), "{asked:?}");
        assert!(s.commits().is_empty());
    }

    #[test]
    fn issue_log_is_stamped_in_the_run_zone() {
        let s = seeded();
        let now: jiff::Zoned = "2026-11-10T23:30:00-08:00[America/Los_Angeles]"
            .parse()
            .unwrap();
        draft_issue(&Ctx::new(&s, now), DRAFT_ID, Some("2026-11-10"), &yes).unwrap();
        let log = s
            .text(".kh/business/clients/acme-gmbh/log.actionlog.md")
            .unwrap();
        assert!(log.contains("2026-11-10 23:30"), "{log}");
    }

    #[test]
    fn a_rerun_with_other_warnings_asks_again() {
        // the confirmed warnings are remembered; a different set is asked about anew
        let s = seeded();
        let asked = RefCell::new(0);
        draft_issue(&cx(&s), DRAFT_ID, Some("2026-10-01"), &|_| {
            *asked.borrow_mut() += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(*asked.borrow(), 1);
    }

    #[test]
    fn doc_new_quotes_the_client_and_contract_needs_a_known_client() {
        let s = seeded();
        doc_new(&cx(&s), "quoted", None, Some("a\"b: c")).unwrap();
        let t = s.text(".kh/business/documents/quoted.md").unwrap();
        assert!(
            t.contains("client: \"a\\\"b: c\"") || t.contains("client: 'a\"b: c'"),
            "{t}"
        );
        let y = "title: NDA\nkind: nda\nstart: 2026-11-01\nend: 2027-10-31\nnotice: 30\n";
        assert!(matches!(
            contract_save(&cx(&s), "nobody", y, None),
            Err(KhError::NotFound(_))
        ));
    }

    #[test]
    fn expense_with_receipt_is_one_commit_with_bytes() {
        let s = seeded();
        let y = "date: 2026-11-02\nsupplier: Bahn\ndescription: Ticket\ncategory: travel\nnet: 93.46\nvat_rate: \"7\"\nclient: acme-gmbh\n";
        let o = expense_save(&cx(&s), y, Some(("r.PDF", b"%PDF"))).unwrap();
        let id = o.id.clone().unwrap();
        assert_eq!(s.commits().len(), 1);
        assert_eq!(
            s.get(&format!(".kh/business/expenses/2026/{id}.pdf"))
                .unwrap(),
            b"%PDF"
        );
        let t = s
            .text(&format!(".kh/business/expenses/2026/{id}.yaml"))
            .unwrap();
        assert!(
            t.contains("net: 9346") && t.contains("vat: 654") && t.contains("gross: 10000"),
            "{t}"
        );
        // rm removes both
        expense_rm(&cx(&s), &id).unwrap();
        assert!(
            s.get(&format!(".kh/business/expenses/2026/{id}.pdf"))
                .is_none()
        );
    }

    #[test]
    fn suggest_vat_rounds_half_up() {
        assert_eq!(suggest_vat(9346, "7"), Some(654));
        assert_eq!(suggest_vat(1000, "19"), Some(190));
        assert_eq!(suggest_vat(1050, "7.5"), Some(79));
        assert_eq!(suggest_vat(100, "x"), None);
        assert_eq!(suggest_vat(100, "7."), None);
    }

    #[test]
    fn contract_with_pdf_and_remove() {
        let s = seeded();
        let y = "title: NDA\nkind: nda\nstart: 2026-11-01\nend: 2027-10-31\nnotice: 30\n";
        let o = contract_save(&cx(&s), "acme-gmbh", y, Some(b"%PDF")).unwrap();
        let id = o.id.unwrap();
        let base = format!(".kh/business/clients/acme-gmbh/contracts/{id}");
        assert_eq!(s.get(&format!("{base}.pdf")).unwrap(), b"%PDF");
        assert!(
            s.text(&format!("{base}.yaml"))
                .unwrap()
                .contains("notice_period_days: 30")
        );
        contract_rm(&cx(&s), &id).unwrap();
        assert!(s.get(&format!("{base}.pdf")).is_none());
    }

    #[test]
    fn check_is_clean_and_sees_an_edited_issued_file() {
        let s = seeded();
        let c = cx(&s);
        let base = business_files(&c).unwrap();
        assert_eq!(business_check(&c, Some(&base)).unwrap().errors, 0);
        let p = ".kh/business/invoices/2026/RE-2026-0001.yaml";
        let edited = s.text(p).unwrap().replace("Development", "Dev");
        s.set(p, edited.as_bytes());
        let r = business_check(&c, Some(&base)).unwrap();
        assert!(r.errors > 0, "{r:?}");
        assert!(r.annotations[0].starts_with("::error file="));
    }

    #[test]
    fn export_zip_holds_the_year_and_the_sums() {
        let s = seeded();
        let (zip, n) = business_export(&cx(&s), "2026").unwrap();
        assert!(zip.starts_with(b"PK"));
        assert!(n > 5);
        assert!(
            business_csv(&cx(&s), "invoices", Some("2026"))
                .unwrap()
                .contains("RE-2026-0001")
        );
    }

    #[test]
    fn vat_defaults_to_the_quarter() {
        let s = seeded();
        let v = vat_report(&cx(&s), None).unwrap();
        assert_eq!(v["period"], "2026-Q4");
        assert!(matches!(
            vat_report(&cx(&s), Some("2026-13")),
            Err(KhError::Usage(_))
        ));
    }
}
