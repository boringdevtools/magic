//! Use cases `business_base` (kh D1): clients, projects, billable time and the timer, payments,
//! offers, the dashboard (status, attention, reminders), the profile and `enable`.
//!
//! Shared by D1 and D2: [`load`] (one tree, every business text file, the parsed repo),
//! [`apply`] (an action's changes as one commit, frozen-file guard, one retry on a conflict)
//! and [`new_ulid`]. The console's pure logic is ported here: `parseMoney`, `parseHours`,
//! `clientFromForm`, `projectFromForm`, `entryFromForm`, `paymentFromForm`, the overview rows,
//! the dashboard and the attention list.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json, to_value};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::action_log::parse_action_log;
use crate::formats::business::actions::clients::{
    add_client_log, add_client_todo, create_client, create_project,
};
use crate::formats::business::actions::offers::{convert_offer, decide_offer};
use crate::formats::business::actions::payments::{PaymentInput, record_payment};
use crate::formats::business::actions::stage::set_client_stage;
use crate::formats::business::actions::time::{
    TimeEntryInput, cancel_timer, log_time, start_timer, timer_to_entry,
};
use crate::formats::business::ids::as_slug;
use crate::formats::business::issue::{Action, ActionOutput, TextChanges};
use crate::formats::business::money::format_minor;
use crate::formats::business::paths::{
    ArtifactDoc, BUSINESS_ROOT, BusinessPath, EVENTS_PATH, PROFILE_PATH, TIMER_PATH,
    classify_business_path, client_dir, draft_path, payments_path, time_path,
};
use crate::formats::business::records::{
    BusinessProfile, CLIENT_STAGES, Client, Contract, Issued, LinkRecord, PRINT_KEYS, Project,
    Rate, RecordKind, Retainer, key_order,
};
use crate::formats::business::reminders::{
    ContractReminder, ContractWhat, RetainerDue, add_days, contract_dates, contract_reminders,
    retainers_due,
};
use crate::formats::business::repo::{
    BusinessRepo, ClientFileKind, LoadedIssued, load_business_repo,
};
use crate::formats::business::status::{
    InvoiceState, InvoiceStatus, OfferStatus, derive_invoice_status, derive_offer_status,
};
use crate::formats::business::validate::{validate_client, validate_profile, validate_project};
use crate::formats::business::validate_kit::{Issue, js_trim};
use crate::formats::business::vat::{VatBasis, VatSummary, vat_summary};
use crate::formats::business::yaml::{YamlEdit, edit_yaml, parse_yaml, stringify_yaml};
use crate::store::{Base, Change, Entry};

const WINDOW_RETAINER_DAYS: i64 = 14;
const WINDOW_CONTRACT_DAYS: i64 = 60;
const TIMELINE_CAP: usize = 100;
const MAX_SAFE: i128 = 9_007_199_254_740_991;

// ---- load and apply --------------------------------------------------------------------------

/// The business folder as read: the parsed repo, the text files by path, the tree it came from.
pub struct Loaded {
    pub repo: BusinessRepo,
    /// Every yaml / jsonl file under `.kh/business/` (not `.tools/`), by path.
    pub files: BTreeMap<String, String>,
    pub tree: Vec<Entry>,
}

impl Loaded {
    /// The version of `path` in the tree this was loaded from.
    pub fn sha(&self, path: &str) -> Option<&str> {
        self.tree
            .binary_search_by(|e| e.path.as_str().cmp(path))
            .ok()
            .map(|i| self.tree[i].sha.as_str())
    }

    pub fn exists(&self, path: &str) -> bool {
        self.sha(path).is_some()
    }

    /// A text file of the folder: the loaded one, else read now (client notes, todos, logs).
    pub fn text(&self, cx: &Ctx, path: &str) -> Result<Option<String>, KhError> {
        if let Some(t) = self.files.get(path) {
            return Ok(Some(t.clone()));
        }
        if !self.exists(path) {
            return Ok(None);
        }
        match cx.store.read(path)? {
            Some(f) => Ok(Some(f.text()?.to_string())),
            None => Ok(None),
        }
    }
}

fn is_loaded_text(path: &str) -> bool {
    let prefix = format!("{BUSINESS_ROOT}/");
    path.starts_with(&prefix)
        && !path.contains("/.tools/")
        && [".yaml", ".yml", ".jsonl"]
            .iter()
            .any(|e| path.ends_with(e))
}

/// One `tree()`, every business text file, the repo parsed. No profile: `NotFound`.
pub fn load(cx: &Ctx) -> Result<Loaded, KhError> {
    let tree = cx.store.tree()?;
    let paths: Vec<String> = tree.iter().map(|e| e.path.clone()).collect();
    if !paths.iter().any(|p| p == PROFILE_PATH) {
        return Err(KhError::NotFound(
            "business not enabled: kh business enable --from profile.yaml".into(),
        ));
    }
    let mut files = BTreeMap::new();
    for p in paths.iter().filter(|p| is_loaded_text(p)) {
        if let Some(f) = cx.store.read(p)?
            && let Ok(t) = f.text()
        {
            files.insert(p.clone(), t.to_string());
        }
    }
    let repo = load_business_repo(&files, &paths);
    Ok(Loaded { repo, files, tree })
}

/// The issues as one `Invalid` (`path: message`, joined by `; `).
pub fn issues_err(issues: Vec<Issue>) -> KhError {
    let texts: Vec<String> = issues
        .into_iter()
        .map(|i| {
            if i.path.is_empty() {
                i.message
            } else {
                format!("{}: {}", i.path, i.message)
            }
        })
        .collect();
    KhError::Invalid(texts.join("; "))
}

/// A pure action's result as an op result.
pub fn act(a: Action) -> Result<ActionOutput, KhError> {
    a.map_err(issues_err)
}

/// Why a change to `path` is refused, or `None`: issued documents and their artifacts are
/// frozen. `allow_create` (the issue flow) permits creating a path that is not there yet.
pub fn frozen_clash(
    path: &str,
    exists: bool,
    deleting: bool,
    allow_create: bool,
) -> Option<String> {
    let frozen = match classify_business_path(path) {
        BusinessPath::Issued { .. } => true,
        // a contract's pdf belongs to the (editable) contract
        BusinessPath::Artifact { doc, .. } => doc != ArtifactDoc::Contract,
        _ => false,
    };
    if !frozen || (allow_create && !exists && !deleting) {
        return None;
    }
    Some(format!("{path} is issued and frozen: it cannot be changed"))
}

/// Commits an action as one commit. `build` runs on the freshly loaded folder; a conflict
/// re-loads and re-runs it once, then gives up. Validation issues are `Invalid`, a change to a
/// frozen file `Usage`. The result carries `commit` and `paths`; callers add `path` / `id`.
pub fn apply(
    cx: &Ctx,
    op: &str,
    allow_issue_create: bool,
    build: &dyn Fn(&Loaded) -> Result<ActionOutput, KhError>,
) -> Result<Outcome, KhError> {
    let mut last = String::new();
    for _ in 0..2 {
        let loaded = load(cx)?;
        let out = build(&loaded)?;
        let mut changes = Vec::new();
        for (path, text) in &out.changes {
            let exists = loaded.exists(path);
            if let Some(why) = frozen_clash(path, exists, text.is_none(), allow_issue_create) {
                return Err(KhError::Usage(why));
            }
            let base = match loaded.sha(path) {
                Some(sha) => Base::Sha(sha.to_string()),
                None => Base::Absent,
            };
            changes.push(match text {
                Some(t) => Change::put(path.clone(), t.clone().into_bytes(), base),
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

/// A ULID (`ABCDEFGHJKMNPQRSTVWXYZ` Crockford alphabet): 48 bits of `now_ms`, 80 random bits.
pub fn new_ulid(now_ms: i64) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut r = [0u8; 10];
    if getrandom::fill(&mut r).is_err() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        r.copy_from_slice(&n.to_le_bytes()[..10]);
    }
    let random = r.iter().fold(0u128, |a, b| (a << 8) | u128::from(*b));
    let n = ((now_ms.max(0) as u128 & 0xFFFF_FFFF_FFFF) << 80) | random;
    (0..26)
        .rev()
        .map(|i| ALPHABET[((n >> (5 * i)) & 31) as usize] as char)
        .collect()
}

fn now_ms(cx: &Ctx) -> i64 {
    cx.now.timestamp().as_millisecond()
}

fn today(cx: &Ctx) -> String {
    cx.today().to_string()
}

// ---- console forms (client-form, time-form, payment-form) ------------------------------------

static MONEY: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        r"^([0-9]+)(?:[.,]([0-9]{1,2}))?$",
        r"^([0-9]{1,3}(?:\.[0-9]{3})+)(?:,([0-9]{1,2}))?$",
        r"^([0-9]{1,3}(?:,[0-9]{3})+)\.([0-9]{1,2})$",
    ]
    .map(|p| Regex::new(p).expect("static pattern"))
});

pub const MONEY_HINT: &str = "Use 1200, 1200.50 or 1.200,50. Note that 12.345 reads as 12345.";
pub const HOURS_HINT: &str = "Use 1.5, 1:30 or 90m.";

/// Minor units for a money input (`1200`, `1200.50`, `1.200,50`, `1,200.50`), or `None`.
/// Worked on as text: amounts are tax records, no float sees them.
pub fn parse_money(input: &str) -> Option<i64> {
    let s: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let caps = MONEY.iter().find_map(|re| re.captures(&s))?;
    let whole: String = caps
        .get(1)?
        .as_str()
        .chars()
        .filter(|c| *c != '.' && *c != ',')
        .collect();
    let cents = format!("{:0<2}", caps.get(2).map_or("", |m| m.as_str()));
    let value: i128 = format!("{whole}{cents}").parse().ok()?;
    (value <= MAX_SAFE).then_some(value as i64)
}

static CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]+):([0-5]?[0-9])$").expect("static pattern"));
static MINUTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]+(?:[.,][0-9]+)?)\s*m(?:in)?$").expect("static pattern"));
static HOURS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]+(?:[.,][0-9]+)?)\s*h?$").expect("static pattern"));

/// Minutes for `1.5`, `1,5`, `1:30` or `90m`, or `None`.
pub fn parse_hours(input: &str) -> Option<i64> {
    let s = js_trim(input).to_lowercase();
    let num = |t: &str| t.replace(',', ".").parse::<f64>().ok();
    if let Some(c) = CLOCK.captures(&s) {
        let h: i64 = c[1].parse().ok()?;
        let m: i64 = c[2].parse().ok()?;
        return h.checked_mul(60)?.checked_add(m);
    }
    if let Some(c) = MINUTES.captures(&s) {
        return Some((num(&c[1])? + 0.5).floor() as i64);
    }
    let c = HOURS.captures(&s)?;
    Some((num(&c[1])? * 60.0 + 0.5).floor() as i64)
}

/// `^\d{4}-\d{2}-\d{2}$` and a day that exists.
pub fn is_real_date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
        && text.parse::<jiff::civil::Date>().is_ok()
}

fn text_of(v: &str) -> Option<String> {
    let t = js_trim(v);
    (!t.is_empty()).then(|| t.to_string())
}

fn put(m: &mut serde_json::Map<String, Value>, key: &str, v: Option<impl Into<Value>>) {
    if let Some(v) = v {
        m.insert(key.into(), v.into());
    }
}

/// The slug field: valid, and not the reserved `new`.
fn slug_of(raw: &str, issues: &mut Vec<Issue>) -> Option<String> {
    let t = js_trim(raw);
    let slug = as_slug(t);
    if slug.as_deref() == Some("new") {
        issues.push(Issue::new(
            "slug",
            "\"new\" is reserved. Choose another slug.",
        ));
        return None;
    }
    if slug.is_none() {
        let m = "Use 2 to 40 lowercase letters, digits or -.";
        issues.push(Issue::new(
            "slug",
            if t.is_empty() {
                format!("Enter a slug. {m}")
            } else {
                m.to_string()
            },
        ));
    }
    slug
}

/// The new-client form of the console, one string per field.
#[derive(Debug, Clone, Default)]
pub struct ClientForm {
    pub slug: String,
    pub name: String,
    pub street: String,
    pub postcode: String,
    pub city: String,
    pub country: String,
    pub vat_id: String,
    pub buyer_reference: String,
    pub leitweg_id: String,
    pub contact_name: String,
    pub email: String,
    pub phone: String,
    pub payment_terms_days: String,
    pub stage: String,
}

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[^\s@]+@[^\s@.]+(\.[^\s@.]+)+$").expect("static pattern"));

/// `clientFromForm`: the client, or every problem at once.
pub fn client_from_form(form: &ClientForm) -> Result<Client, Vec<Issue>> {
    let mut issues = Vec::new();
    let slug = slug_of(&form.slug, &mut issues);
    let email = text_of(&form.email);
    if email.as_deref().is_some_and(|e| !EMAIL.is_match(e)) {
        issues.push(Issue::new(
            "email",
            "Enter an email address like name@example.com.",
        ));
    }
    let contact = text_of(&form.contact_name);
    if contact.is_none() && (email.is_some() || text_of(&form.phone).is_some()) {
        issues.push(Issue::new(
            "contactName",
            "Add the contact name for this email or phone.",
        ));
    }
    let terms = text_of(&form.payment_terms_days);
    let terms_ok = terms
        .as_deref()
        .is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()));
    if terms.is_some() && !terms_ok {
        issues.push(Issue::new(
            "paymentTermsDays",
            "Use a whole number of days.",
        ));
    }
    let mut body = serde_json::Map::new();
    body.insert("name".into(), js_trim(&form.name).into());
    body.insert(
        "address".into(),
        json!({
            "street": js_trim(&form.street),
            "postcode": js_trim(&form.postcode),
            "city": js_trim(&form.city),
            "country": js_trim(&form.country).to_uppercase(),
        }),
    );
    put(&mut body, "vat_id", text_of(&form.vat_id));
    put(&mut body, "buyer_reference", text_of(&form.buyer_reference));
    put(&mut body, "leitweg_id", text_of(&form.leitweg_id));
    if let Some(name) = contact {
        let mut c = serde_json::Map::new();
        c.insert("name".into(), name.into());
        put(&mut c, "email", email);
        put(&mut c, "phone", text_of(&form.phone));
        body.insert("contacts".into(), Value::Array(vec![Value::Object(c)]));
    }
    if let (true, Some(t)) = (terms_ok, &terms)
        && let Ok(n) = t.parse::<i64>()
    {
        body.insert("payment_terms_days".into(), n.into());
    }
    body.insert("stage".into(), form.stage.clone().into());
    // Validated even with a slug problem, so every field error shows at once.
    let checked = validate_client(
        &Value::Object(body),
        slug.as_deref().unwrap_or("placeholder"),
    );
    let value = match checked {
        Ok(c) => Some(c),
        Err(i) => {
            issues.extend(i);
            None
        }
    };
    match (issues.is_empty(), value, slug) {
        (true, Some(c), Some(slug)) => Ok(Client { slug, ..c }),
        _ => Err(issues),
    }
}

/// The new-project form of the console, one string per field.
#[derive(Debug, Clone, Default)]
pub struct ProjectForm {
    pub slug: String,
    pub name: String,
    pub status: String,
    pub rate_amount: String,
    pub rate_per: String,
    pub fixed_price: String,
    pub budget_hours: String,
    pub budget_amount: String,
    pub retainer_amount: String,
    pub retainer_interval: String,
    pub retainer_next_date: String,
    pub retainer_description: String,
}

/// `projectFromForm`.
pub fn project_from_form(form: &ProjectForm, client: &str) -> Result<Project, Vec<Issue>> {
    let mut issues = Vec::new();
    let slug = slug_of(&form.slug, &mut issues);
    let mut money = |field: &str, raw: &str| -> Option<i64> {
        text_of(raw)?;
        let v = parse_money(raw);
        if v.is_none() {
            issues.push(Issue::new(field, format!("Not an amount. {MONEY_HINT}")));
        }
        v
    };
    let rate = money("rateAmount", &form.rate_amount);
    let fixed = money("fixedPrice", &form.fixed_price);
    let budget_amount = money("budgetAmount", &form.budget_amount);
    let retainer_amount = money("retainerAmount", &form.retainer_amount);
    let mut budget_minutes = None;
    if text_of(&form.budget_hours).is_some() {
        match parse_hours(&form.budget_hours) {
            Some(m) => budget_minutes = Some(m),
            None => issues.push(Issue::new(
                "budgetHours",
                format!("Not a duration. {HOURS_HINT}"),
            )),
        }
    }
    let next = text_of(&form.retainer_next_date);
    let description = text_of(&form.retainer_description);
    let has_retainer = retainer_amount.is_some()
        || text_of(&form.retainer_amount).is_some()
        || next.is_some()
        || description.is_some();
    if has_retainer {
        if text_of(&form.retainer_amount).is_none() {
            issues.push(Issue::new("retainerAmount", "Enter the retainer amount."));
        }
        if next.is_none() {
            issues.push(Issue::new(
                "retainerNextDate",
                "Enter the next billing date.",
            ));
        }
        if description.is_none() {
            issues.push(Issue::new(
                "retainerDescription",
                "Describe what the retainer covers.",
            ));
        }
    }
    let mut body = serde_json::Map::new();
    body.insert("client".into(), client.into());
    body.insert("name".into(), js_trim(&form.name).into());
    body.insert("status".into(), form.status.clone().into());
    if let Some(amount) = rate {
        body.insert(
            "rate".into(),
            json!({"per": form.rate_per, "amount": amount}),
        );
    }
    put(&mut body, "fixed_price", fixed);
    put(&mut body, "budget_minutes", budget_minutes);
    put(&mut body, "budget_amount", budget_amount);
    if let (Some(amount), Some(next), Some(description)) = (retainer_amount, next, description) {
        body.insert(
            "retainer".into(),
            json!({
                "amount": amount,
                "interval": form.retainer_interval,
                "next_date": next,
                "description": description,
            }),
        );
    }
    let checked = validate_project(
        &Value::Object(body),
        slug.as_deref().unwrap_or("placeholder"),
        client,
    );
    let value = match checked {
        Ok(p) => Some(p),
        Err(i) => {
            issues.extend(i);
            None
        }
    };
    match (issues.is_empty(), value, slug) {
        (true, Some(p), Some(slug)) => Ok(Project { slug, ..p }),
        _ => Err(issues),
    }
}

/// The time form of the console.
#[derive(Debug, Clone, Default)]
pub struct TimeForm {
    pub client: String,
    pub project: String,
    pub date: String,
    /// `1.5`, `1,5`, `1:30` or `90m`.
    pub hours: String,
    pub note: String,
}

/// `entryFromForm`.
pub fn entry_from_form(form: &TimeForm) -> Result<TimeEntryInput, Vec<Issue>> {
    let mut issues = Vec::new();
    let client = as_slug(js_trim(&form.client));
    if client.is_none() {
        issues.push(Issue::new("client", "Choose a client."));
    }
    let project_text = js_trim(&form.project);
    let project = (!project_text.is_empty())
        .then(|| as_slug(project_text))
        .flatten();
    if !project_text.is_empty() && project.is_none() {
        issues.push(Issue::new("project", "Choose a valid project."));
    }
    if !is_real_date(&form.date) {
        issues.push(Issue::new("date", "Enter a date as YYYY-MM-DD."));
    }
    let minutes = parse_hours(&form.hours);
    match minutes {
        None => issues.push(Issue::new("hours", format!("Not a duration. {HOURS_HINT}"))),
        Some(m) if m < 1 => issues.push(Issue::new("hours", "Time must be at least 1 minute.")),
        Some(m) if m > 1440 => issues.push(Issue::new("hours", "At most 24 hours per entry.")),
        _ => {}
    }
    let note = js_trim(&form.note);
    if note.is_empty() {
        issues.push(Issue::new("note", "Add a short note on what you did."));
    }
    match (issues.is_empty(), client, minutes) {
        (true, Some(client), Some(minutes)) => Ok(TimeEntryInput {
            date: form.date.clone(),
            minutes,
            client,
            project,
            note: note.to_string(),
            invoice: None,
        }),
        _ => Err(issues),
    }
}

/// The payment form of the console. An empty amount (or `open`) means what is still open.
#[derive(Debug, Clone, Default)]
pub struct PaymentForm {
    pub amount: String,
    pub date: String,
    pub method: String,
    pub reference: String,
}

/// A validated payment form: amount, date, method, ref.
pub type PaymentFields = (i64, String, Option<String>, Option<String>);

/// `paymentFromForm`.
pub fn payment_from_form(form: &PaymentForm, open: i64) -> Result<PaymentFields, Vec<Issue>> {
    let mut issues = Vec::new();
    let text = js_trim(&form.amount);
    let amount = if text.is_empty() || text.eq_ignore_ascii_case("open") {
        Some(open)
    } else {
        parse_money(text)
    };
    match amount {
        None => issues.push(Issue::new("amount", "Enter an amount like 500 or 500.00.")),
        Some(a) if a < 1 => issues.push(Issue::new("amount", "The amount must be more than 0.")),
        _ => {}
    }
    if !is_real_date(&form.date) {
        issues.push(Issue::new("date", "Enter a date as YYYY-MM-DD."));
    }
    match (issues.is_empty(), amount) {
        (true, Some(a)) => Ok((
            a,
            form.date.clone(),
            text_of(&form.method),
            text_of(&form.reference),
        )),
        _ => Err(issues),
    }
}

// ---- console overview (overview.ts, attention.ts) --------------------------------------------

fn currency_of(repo: &BusinessRepo) -> String {
    repo.profile
        .as_ref()
        .map_or_else(|| "EUR".to_string(), |p| p.currency.clone())
}

fn money_text(minor: i64, currency: &str) -> String {
    format!("{} {currency}", format_minor(minor, currency))
}

fn artifact(repo: &BusinessRepo, path: &str, ext: &str) -> bool {
    let swapped = path
        .strip_suffix(".yaml")
        .or_else(|| path.strip_suffix(".yml"))
        .map_or_else(|| path.to_string(), |p| format!("{p}.{ext}"));
    repo.artifacts.contains(&swapped)
}

/// The newest link of a document (a later one wins a tie).
fn latest_link<'a>(links: &'a [LinkRecord], doc: &str) -> Option<&'a LinkRecord> {
    let ts = |l: &LinkRecord| l.created.parse::<jiff::Timestamp>().ok();
    links
        .iter()
        .filter(|l| l.doc == doc)
        .fold(None, |best, l| match best {
            Some(b) if matches!((ts(b), ts(l)), (Some(x), Some(y)) if x > y) => Some(b),
            _ => Some(l),
        })
}

fn link_state(links: &[LinkRecord], doc: &str, today: &str) -> Option<&'static str> {
    let l = latest_link(links, doc)?;
    if l.revoked.is_some() {
        return Some("revoked");
    }
    if l.expires
        .as_deref()
        .is_some_and(|e| e.get(..10).unwrap_or(e) < today)
    {
        return Some("expired");
    }
    Some("active")
}

/// One invoice or credit note of the list.
#[derive(Debug, Clone)]
pub struct InvoiceRow {
    pub path: String,
    pub number: String,
    /// `invoice` or `credit-note`.
    pub kind: String,
    pub client: String,
    pub issue_date: String,
    pub due_date: Option<String>,
    pub gross: i64,
    pub currency: String,
    pub status: InvoiceStatus,
    pub pdf: bool,
    pub xml: bool,
    pub link: Option<&'static str>,
}

impl InvoiceRow {
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind, "id": self.number, "path": self.path,
            "number": self.number, "client": self.client,
            "issue_date": self.issue_date, "due_date": self.due_date,
            "gross": self.gross, "currency": self.currency,
            "state": self.status.state.as_str(), "open": self.status.open,
            "paid": self.status.paid, "credited": self.status.credited,
            "overpaid": self.status.overpaid,
            "pdf": self.pdf, "xml": self.xml, "link": self.link,
        })
    }
}

fn newest_first<T>(rows: &mut [T], key: impl Fn(&T) -> (&str, &str)) {
    rows.sort_by(|a, b| {
        let (ad, an) = key(a);
        let (bd, bn) = key(b);
        if ad == bd { bn.cmp(an) } else { bd.cmp(ad) }
    });
}

/// `invoiceRows`: invoices and credit notes, newest first.
pub fn invoice_rows(repo: &BusinessRepo, today: &str) -> Vec<InvoiceRow> {
    let docs: Vec<&LoadedIssued> = repo
        .issued
        .iter()
        .filter(|i| i.doc.kind == "invoice" || i.doc.kind == "credit-note")
        .collect();
    let credits: Vec<Issued> = docs
        .iter()
        .filter(|i| i.doc.kind == "credit-note")
        .map(|i| i.doc.clone())
        .collect();
    let currency = currency_of(repo);
    let mut rows: Vec<InvoiceRow> = docs
        .iter()
        .map(|LoadedIssued { path, doc }| InvoiceRow {
            path: path.clone(),
            number: doc.number.clone(),
            kind: doc.kind.clone(),
            client: doc.client.clone(),
            issue_date: doc.issue_date.clone(),
            due_date: doc.due_date.clone(),
            gross: doc.totals.gross,
            currency: doc.currency.clone().unwrap_or_else(|| currency.clone()),
            status: derive_invoice_status(doc, &repo.payments, &credits, &repo.events, today),
            pdf: artifact(repo, path, "pdf"),
            xml: artifact(repo, path, "xml"),
            link: link_state(&repo.links, &doc.number, today),
        })
        .collect();
    newest_first(&mut rows, |r| (&r.issue_date, &r.number));
    rows
}

pub fn offer_state(s: OfferStatus) -> &'static str {
    match s {
        OfferStatus::Issued => "issued",
        OfferStatus::Sent => "sent",
        OfferStatus::Accepted => "accepted",
        OfferStatus::Declined => "declined",
        OfferStatus::Expired => "expired",
        OfferStatus::Superseded => "superseded",
    }
}

/// One offer of the list.
#[derive(Debug, Clone)]
pub struct OfferRow {
    pub path: String,
    pub number: String,
    pub client: String,
    pub issue_date: String,
    pub valid_until: String,
    pub gross: i64,
    pub currency: String,
    pub status: OfferStatus,
    pub pdf: bool,
    pub link: Option<&'static str>,
}

impl OfferRow {
    pub fn to_json(&self) -> Value {
        json!({
            "kind": "offer", "id": self.number, "path": self.path, "number": self.number,
            "client": self.client, "issue_date": self.issue_date,
            "valid_until": self.valid_until, "gross": self.gross, "currency": self.currency,
            "status": offer_state(self.status), "pdf": self.pdf, "link": self.link,
        })
    }
}

/// `offerRows`, newest first.
pub fn offer_rows(repo: &BusinessRepo, today: &str) -> Vec<OfferRow> {
    let offers: Vec<&LoadedIssued> = repo
        .issued
        .iter()
        .filter(|i| i.doc.kind == "offer")
        .collect();
    let all: Vec<Issued> = offers.iter().map(|o| o.doc.clone()).collect();
    let currency = currency_of(repo);
    let mut rows: Vec<OfferRow> = offers
        .iter()
        .map(|LoadedIssued { path, doc }| OfferRow {
            path: path.clone(),
            number: doc.number.clone(),
            client: doc.client.clone(),
            issue_date: doc.issue_date.clone(),
            valid_until: doc.valid_until.clone().unwrap_or_default(),
            gross: doc.totals.gross,
            currency: doc.currency.clone().unwrap_or_else(|| currency.clone()),
            status: derive_offer_status(doc, &repo.events, &all, today),
            pdf: artifact(repo, path, "pdf"),
            link: link_state(&repo.links, &doc.number, today),
        })
        .collect();
    newest_first(&mut rows, |r| (&r.issue_date, &r.number));
    rows
}

fn signed_gross(d: &Issued) -> i64 {
    match d.kind.as_str() {
        "invoice" => d.totals.gross,
        "credit-note" => -d.totals.gross,
        _ => 0,
    }
}

fn contract_title(w: ContractWhat) -> &'static str {
    match w {
        ContractWhat::Renewal => "Renewal due",
        ContractWhat::Notice => "Notice deadline",
        ContractWhat::End => "Contract ends",
    }
}

fn contract_what(w: ContractWhat) -> &'static str {
    match w {
        ContractWhat::Renewal => "renewal",
        ContractWhat::Notice => "notice",
        ContractWhat::End => "end",
    }
}

fn timeline(
    repo: &BusinessRepo,
    today: &str,
    offers: &[OfferRow],
    invoices: &[InvoiceRow],
    contracts: &[&Contract],
    log: Option<&str>,
) -> Vec<Value> {
    let mine: BTreeSet<&str> = offers
        .iter()
        .map(|o| o.number.as_str())
        .chain(invoices.iter().map(|i| i.number.as_str()))
        .collect();
    let item = |date: &str, kind: &str, title: String, r: Option<&str>| json!({"date": date, "kind": kind, "title": title, "ref": r});
    let mut out = Vec::new();
    for o in offers {
        out.push(item(
            &o.issue_date,
            "offer",
            format!("Offer {}", o.number),
            Some(&o.number),
        ));
    }
    for i in invoices {
        let label = if i.kind == "invoice" {
            "Invoice"
        } else {
            "Credit note"
        };
        out.push(item(
            &i.issue_date,
            &i.kind,
            format!("{label} {}", i.number),
            Some(&i.number),
        ));
    }
    for p in repo
        .payments
        .iter()
        .filter(|p| mine.contains(p.invoice.as_str()))
    {
        out.push(item(
            &p.date,
            "payment",
            format!("Payment for {}", p.invoice),
            Some(&p.invoice),
        ));
    }
    for e in repo.events.iter().filter(|e| mine.contains(e.doc.as_str())) {
        out.push(item(
            e.at.get(..10).unwrap_or(&e.at),
            "event",
            format!("{} {}", e.doc, e.type_),
            Some(&e.doc),
        ));
    }
    if let Some(log) = log {
        for e in parse_action_log(log).entries {
            out.push(item(
                e.timestamp.get(..10).unwrap_or(&e.timestamp),
                "log",
                e.description,
                None,
            ));
        }
    }
    for c in contracts {
        out.push(item(&c.start, "contract", c.title.clone(), Some(&c.id)));
        for d in contract_dates(c)
            .into_iter()
            .filter(|d| d.date.as_str() >= today)
        {
            out.push(item(
                &d.date,
                "contract",
                contract_title(d.what).to_string(),
                Some(&c.id),
            ));
        }
    }
    out.sort_by(|a, b| b["date"].as_str().cmp(&a["date"].as_str()));
    out.truncate(TIMELINE_CAP);
    out
}

/// One client of the pipeline (`ClientSummary`).
#[derive(Debug, Clone)]
pub struct ClientSummary {
    pub slug: String,
    pub name: String,
    pub stage: String,
    pub billed_this_year: i64,
    pub open: i64,
    pub unbilled_minutes: i64,
    pub minutes_this_month: i64,
    pub currency: String,
    pub last_activity: Option<String>,
}

fn summarize(
    repo: &BusinessRepo,
    client: &Client,
    today: &str,
    invoices: &[InvoiceRow],
    offers: &[OfferRow],
) -> ClientSummary {
    let month = today.get(..7).unwrap_or(today);
    let year = today.get(..4).unwrap_or(today);
    let time: Vec<_> = repo
        .time
        .iter()
        .filter(|t| t.client == client.slug)
        .collect();
    let mine: Vec<InvoiceRow> = invoices
        .iter()
        .filter(|r| r.client == client.slug)
        .cloned()
        .collect();
    let offers: Vec<OfferRow> = offers
        .iter()
        .filter(|r| r.client == client.slug)
        .cloned()
        .collect();
    let contracts: Vec<&Contract> = repo
        .contracts
        .iter()
        .filter(|c| c.client == client.slug)
        .collect();
    let last_activity = timeline(repo, today, &offers, &mine, &contracts, None)
        .iter()
        .find_map(|t| {
            t["date"]
                .as_str()
                .filter(|d| *d <= today)
                .map(str::to_string)
        });
    ClientSummary {
        slug: client.slug.clone(),
        name: client.name.clone(),
        stage: client.stage.clone(),
        billed_this_year: repo
            .issued
            .iter()
            .filter(|i| i.doc.client == client.slug && i.doc.issue_date.starts_with(year))
            .map(|i| signed_gross(&i.doc))
            .sum(),
        open: mine
            .iter()
            .filter(|r| r.kind == "invoice")
            .map(|r| r.status.open)
            .sum(),
        unbilled_minutes: time
            .iter()
            .filter(|t| t.invoice.is_none())
            .map(|t| t.minutes)
            .sum(),
        minutes_this_month: time
            .iter()
            .filter(|t| t.date.starts_with(month))
            .map(|t| t.minutes)
            .sum(),
        currency: currency_of(repo),
        last_activity,
    }
}

impl ClientSummary {
    pub fn to_json(&self) -> Value {
        json!({
            "kind": "client", "id": self.slug, "path": format!("{}/client.yaml", client_dir(&self.slug)),
            "slug": self.slug, "name": self.name, "stage": self.stage,
            "billed_this_year": self.billed_this_year, "open": self.open,
            "unbilled_minutes": self.unbilled_minutes,
            "minutes_this_month": self.minutes_this_month,
            "currency": self.currency, "last_activity": self.last_activity,
        })
    }
}

/// `clientSummaries`, by name.
pub fn client_summaries(repo: &BusinessRepo, today: &str) -> Vec<ClientSummary> {
    let invoices = invoice_rows(repo, today);
    let offers = offer_rows(repo, today);
    let mut out: Vec<ClientSummary> = repo
        .clients
        .iter()
        .map(|c| summarize(repo, c, today, &invoices, &offers))
        .collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

fn iso_week(date: &str) -> String {
    date.parse::<jiff::civil::Date>().map_or_else(
        |_| date.to_string(),
        |d| {
            let w = d.iso_week_date();
            format!("{}-W{:02}", w.year(), w.week())
        },
    )
}

/// `clientOverview` as JSON, or `None` for an unknown client.
pub fn client_overview(
    repo: &BusinessRepo,
    slug: &str,
    today: &str,
    log: Option<&str>,
) -> Option<Value> {
    let client = repo.clients.iter().find(|c| c.slug == slug)?;
    let all_invoices = invoice_rows(repo, today);
    let all_offers = offer_rows(repo, today);
    let invoices: Vec<InvoiceRow> = all_invoices
        .iter()
        .filter(|r| r.client == slug)
        .cloned()
        .collect();
    let offers: Vec<OfferRow> = all_offers
        .iter()
        .filter(|r| r.client == slug)
        .cloned()
        .collect();
    let time: Vec<_> = repo.time.iter().filter(|t| t.client == slug).collect();
    let contracts: Vec<&Contract> = repo.contracts.iter().filter(|c| c.client == slug).collect();

    let projects: Vec<Value> = repo
        .projects
        .iter()
        .filter(|p| p.client == slug)
        .map(|p| {
            let used: i64 = time
                .iter()
                .filter(|t| t.project.as_deref() == Some(&p.slug))
                .map(|t| t.minutes)
                .sum();
            let billed: i64 = repo
                .issued
                .iter()
                .filter(|i| i.doc.client == slug && i.doc.project.as_deref() == Some(&p.slug))
                .map(|i| signed_gross(&i.doc))
                .sum();
            json!({"project": p, "minutes_used": used, "amount_billed": billed})
        })
        .collect();

    let mut weeks: BTreeMap<(String, String), i64> = BTreeMap::new();
    for t in &time {
        *weeks
            .entry((iso_week(&t.date), t.project.clone().unwrap_or_default()))
            .or_default() += t.minutes;
    }
    let time_by_week: Vec<Value> = weeks
        .into_iter()
        .map(|((week, project), minutes)| {
            json!({"week": week, "project": (!project.is_empty()).then_some(project), "minutes": minutes})
        })
        .collect();

    let mut files = serde_json::Map::new();
    for f in repo.client_files.iter().filter(|f| f.client == slug) {
        let key = match f.kind {
            ClientFileKind::Notes => "notes",
            ClientFileKind::Todos => "todos",
            ClientFileKind::Log => "log",
        };
        files.insert(key.into(), f.path.clone().into());
    }
    let summary = summarize(repo, client, today, &all_invoices, &all_offers);
    Some(json!({
        "kind": "client", "id": slug, "path": format!("{}/client.yaml", client_dir(slug)),
        "client": client,
        "summary": summary.to_json(),
        "offers": offers.iter().map(OfferRow::to_json).collect::<Vec<_>>(),
        "invoices": invoices.iter().map(InvoiceRow::to_json).collect::<Vec<_>>(),
        "projects": projects,
        "time_by_week": time_by_week,
        "contracts": contracts,
        "timeline": timeline(repo, today, &offers, &invoices, &contracts, log),
        "files": files,
    }))
}

fn vat_json(repo: &BusinessRepo, period: &str) -> Value {
    match vat_summary(repo, period) {
        Ok(VatSummary::Applicable { basis, payable, .. }) => json!({
            "period": period, "applicable": true, "payable": payable,
            "basis": match basis { VatBasis::Accrual => "accrual", VatBasis::Cash => "cash" },
        }),
        _ => json!({"period": period, "applicable": false}),
    }
}

/// `{year}-Q{q}` of a date.
fn quarter_of(date: &str) -> String {
    let year = date.get(..4).unwrap_or("0000");
    let month: u32 = date.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    format!("{year}-Q{}", (month.max(1) - 1) / 3 + 1)
}

fn retainer_json(r: &RetainerDue) -> Value {
    json!({
        "kind": "retainer", "id": format!("{}/{}", r.project.client, r.project.slug),
        "client": r.project.client, "project": r.project.slug, "name": r.project.name,
        "date": r.date, "amount": r.project.retainer.as_ref().map(|x| x.amount),
        "has_draft": r.has_draft, "draft_id": r.draft_id,
    })
}

fn contract_json(c: &ContractReminder) -> Value {
    json!({
        "kind": "contract", "id": c.contract.id, "client": c.contract.client,
        "title": c.contract.title, "date": c.date, "what": contract_what(c.what),
    })
}

/// `businessDashboard` as JSON.
pub fn dashboard(repo: &BusinessRepo, today: &str) -> Value {
    let rows: Vec<InvoiceRow> = invoice_rows(repo, today)
        .into_iter()
        .filter(|r| r.kind == "invoice")
        .collect();
    let mut receivables: Vec<&InvoiceRow> = rows.iter().filter(|r| r.status.open > 0).collect();
    receivables.sort_by(|a, b| {
        let rank = |r: &InvoiceRow| u8::from(r.status.state != InvoiceState::Overdue);
        rank(a).cmp(&rank(b)).then_with(|| {
            a.due_date
                .as_deref()
                .unwrap_or("9999")
                .cmp(b.due_date.as_deref().unwrap_or("9999"))
        })
    });
    let mut minutes: BTreeMap<&str, i64> = BTreeMap::new();
    for t in repo.time.iter().filter(|t| t.invoice.is_none()) {
        *minutes.entry(&t.client).or_default() += t.minutes;
    }
    let mut unbilled: Vec<(&str, i64)> = minutes.into_iter().filter(|(_, m)| *m > 0).collect();
    unbilled.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut pipeline = serde_json::Map::new();
    for s in CLIENT_STAGES {
        pipeline.insert(s.into(), 0.into());
    }
    for c in &repo.clients {
        if let Some(n) = pipeline.get_mut(&c.stage) {
            *n = (n.as_i64().unwrap_or(0) + 1).into();
        }
    }
    let weekday = today
        .parse::<jiff::civil::Date>()
        .map_or(0, |d| i64::from(d.weekday().to_monday_zero_offset()));
    let monday = add_days(today, -weekday);
    let hours = |f: &dyn Fn(&str) -> bool| -> i64 {
        repo.time
            .iter()
            .filter(|t| f(&t.date))
            .map(|t| t.minutes)
            .sum()
    };
    json!({
        "currency": currency_of(repo),
        "open_total": receivables.iter().map(|r| r.status.open).sum::<i64>(),
        "overdue_total": receivables.iter().filter(|r| r.status.state == InvoiceState::Overdue).map(|r| r.status.open).sum::<i64>(),
        "receivables": receivables.iter().map(|r| r.to_json()).collect::<Vec<_>>(),
        "unbilled": unbilled.iter().map(|(c, m)| json!({"client": c, "minutes": m})).collect::<Vec<_>>(),
        "vat": {
            "month": vat_json(repo, today.get(..7).unwrap_or(today)),
            "quarter": vat_json(repo, &quarter_of(today)),
        },
        "retainers_due": retainers_due(repo, today, WINDOW_RETAINER_DAYS).iter().map(retainer_json).collect::<Vec<_>>(),
        "contracts_due": contract_reminders(repo, today, WINDOW_CONTRACT_DAYS).iter().map(contract_json).collect::<Vec<_>>(),
        "drafts": repo.drafts.iter().map(|d| json!({"kind": "draft", "id": d.id, "client": d.client, "doc_kind": d.kind, "lines": d.lines.len()})).collect::<Vec<_>>(),
        "pipeline": pipeline,
        "hours": {
            "today_minutes": hours(&|d| d == today),
            "week_minutes": hours(&|d| d >= monday.as_str() && d <= today),
        },
    })
}

/// `attentionItems`: most urgent first. `command` is the `kh` command that resolves the item.
pub fn attention_items(repo: &BusinessRepo, today: &str) -> Vec<Value> {
    let name_of = |slug: &str| {
        repo.clients
            .iter()
            .find(|c| c.slug == slug)
            .map_or_else(|| slug.to_string(), |c| c.name.clone())
    };
    let item = |key: String, tone: &str, title: String, detail: String, command: String| json!({"kind": "attention", "id": key, "tone": tone, "title": title, "detail": detail, "command": command});
    let at = |mut v: Value, path: String| {
        v["path"] = Value::String(path);
        v
    };
    let mut items = Vec::new();
    let rows: Vec<InvoiceRow> = invoice_rows(repo, today)
        .into_iter()
        .filter(|r| r.kind == "invoice" && r.status.open > 0)
        .collect();
    let mut overdue: Vec<&InvoiceRow> = rows
        .iter()
        .filter(|r| r.status.state == InvoiceState::Overdue)
        .collect();
    overdue.sort_by(|a, b| a.due_date.cmp(&b.due_date));
    for r in overdue {
        let due = r
            .due_date
            .as_deref()
            .map(|d| format!(", due {d}"))
            .unwrap_or_default();
        items.push(at(
            item(
                format!("overdue:{}", r.number),
                "warning",
                format!("{} from {} is overdue", r.number, name_of(&r.client)),
                format!("{} open{due}", money_text(r.status.open, &r.currency)),
                format!("kh payment add {} open", r.number),
            ),
            r.path.clone(),
        ));
    }
    for r in retainers_due(repo, today, WINDOW_RETAINER_DAYS) {
        let (client, slug) = (&r.project.client, &r.project.slug);
        items.push(at(
            item(
                format!("retainer:{client}/{slug}"),
                if r.date.as_str() < today {
                    "warning"
                } else {
                    "todo"
                },
                format!("Retainer {} for {}", r.project.name, name_of(client)),
                format!("Bill by {}", r.date),
                match &r.draft_id {
                    Some(id) => format!("kh draft show {id}"),
                    None => format!("kh draft from-retainer {client}/{slug}"),
                },
            ),
            format!("{}/projects/{slug}.yaml", client_dir(client)),
        ));
    }
    for c in contract_reminders(repo, today, WINDOW_CONTRACT_DAYS) {
        items.push(at(
            item(
                format!("contract:{}:{}", c.contract.id, contract_what(c.what)),
                if c.what == ContractWhat::Notice {
                    "warning"
                } else {
                    "todo"
                },
                format!("{}: {}", contract_title(c.what), c.contract.title),
                format!("{}, {}", name_of(&c.contract.client), c.date),
                format!("kh contract show {}", c.contract.id),
            ),
            crate::formats::business::paths::contract_path(&c.contract.client, &c.contract.id),
        ));
    }
    let mut drafted = BTreeSet::new();
    for d in &repo.drafts {
        drafted.insert(d.client.as_str());
        let n = d.lines.len();
        items.push(at(
            item(
                format!("draft:{}", d.id),
                "todo",
                format!("Draft {} for {}", d.kind, name_of(&d.client)),
                format!(
                    "{n} {}, not issued yet",
                    if n == 1 { "line" } else { "lines" }
                ),
                format!("kh draft issue {}", d.id),
            ),
            crate::formats::business::paths::draft_path(&d.id),
        ));
    }
    let mut minutes: BTreeMap<&str, i64> = BTreeMap::new();
    for t in repo.time.iter().filter(|t| t.invoice.is_none()) {
        *minutes.entry(&t.client).or_default() += t.minutes;
    }
    let mut unbilled: Vec<(&str, i64)> = minutes.into_iter().filter(|(_, m)| *m > 0).collect();
    unbilled.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (client, m) in unbilled {
        if drafted.contains(client) {
            continue;
        }
        items.push(item(
            format!("unbilled:{client}"),
            "todo",
            format!("{:.1} h unbilled for {}", m as f64 / 60.0, name_of(client)),
            "Tracked time that is not on an invoice yet".into(),
            format!("kh draft from-time {client}"),
        ));
    }
    items
}

// ---- D1 use cases ----------------------------------------------------------------------------

fn check_stage(stage: &str) -> Result<(), KhError> {
    if CLIENT_STAGES.contains(&stage) {
        Ok(())
    } else {
        Err(KhError::Usage(format!(
            "unknown stage {stage:?}: one of {}",
            CLIENT_STAGES.join(", ")
        )))
    }
}

fn known_client(repo: &BusinessRepo, slug: &str) -> Result<(), KhError> {
    if repo.clients.iter().any(|c| c.slug == slug) {
        Ok(())
    } else {
        Err(KhError::NotFound(format!("unknown client \"{slug}\"")))
    }
}

/// `kh client list [--stage]`.
pub fn client_list(cx: &Ctx, stage: Option<&str>) -> Result<Vec<Value>, KhError> {
    if let Some(s) = stage {
        check_stage(s)?;
    }
    let l = load(cx)?;
    Ok(client_summaries(&l.repo, &today(cx))
        .iter()
        .filter(|s| stage.is_none_or(|st| s.stage == st))
        .map(ClientSummary::to_json)
        .collect())
}

/// `kh client show <slug>`: the overview (invoices, offers, projects, timeline, files).
pub fn client_show(cx: &Ctx, slug: &str) -> Result<Value, KhError> {
    let l = load(cx)?;
    known_client(&l.repo, slug)?;
    let log = l
        .repo
        .client_files
        .iter()
        .find(|f| f.client == slug && f.kind == ClientFileKind::Log)
        .map(|f| f.path.clone());
    let log = match log {
        Some(p) => l.text(cx, &p)?,
        None => None,
    };
    client_overview(&l.repo, slug, &today(cx), log.as_deref())
        .ok_or_else(|| KhError::NotFound(format!("unknown client \"{slug}\"")))
}

/// `kh client new`.
pub fn client_new(cx: &Ctx, form: &ClientForm) -> Result<Outcome, KhError> {
    let client = client_from_form(form).map_err(issues_err)?;
    let slug = client.slug.clone();
    let path = format!("{}/client.yaml", client_dir(&slug));
    Ok(apply(cx, "client.new", false, &|l| {
        act(create_client(&l.repo, &client))
    })?
    .path(path)
    .id(slug))
}

/// `kh client stage <slug> <stage>`: only the `stage` line changes.
pub fn client_stage(cx: &Ctx, slug: &str, stage: &str) -> Result<Outcome, KhError> {
    let path = format!("{}/client.yaml", client_dir(slug));
    let o = apply(cx, "client.stage", false, &|l| {
        known_client(&l.repo, slug)?;
        let text = l.files.get(&path).cloned().unwrap_or_default();
        act(set_client_stage(&l.repo, slug, stage, &text))
    })?;
    Ok(o.path(path).id(slug).with("stage", stage))
}

/// `kh client todo <slug> <text>`.
pub fn client_todo(cx: &Ctx, slug: &str, text: &str) -> Result<Outcome, KhError> {
    let path = format!("{}/todos.todos.md", client_dir(slug));
    let ms = now_ms(cx);
    let o = apply(cx, "client.todo", false, &|l| {
        known_client(&l.repo, slug)?;
        let current = l.text(cx, &path)?;
        act(add_client_todo(&l.repo, current.as_deref(), slug, text, ms))
    })?;
    Ok(o.path(path).id(slug))
}

/// `kh client log <slug> <text>`.
pub fn client_log(cx: &Ctx, slug: &str, text: &str) -> Result<Outcome, KhError> {
    let path = format!("{}/log.actionlog.md", client_dir(slug));
    let ms = now_ms(cx);
    let o = apply(cx, "client.log", false, &|l| {
        known_client(&l.repo, slug)?;
        let current = l.text(cx, &path)?;
        act(add_client_log(&l.repo, current.as_deref(), slug, text, ms))
    })?;
    Ok(o.path(path).id(slug))
}

/// `kh project list [--client]`.
pub fn project_list(cx: &Ctx, client: Option<&str>) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    Ok(l.repo
        .projects
        .iter()
        .filter(|p| client.is_none_or(|c| p.client == c))
        .map(|p| {
            let used: i64 = l
                .repo
                .time
                .iter()
                .filter(|t| t.client == p.client && t.project.as_deref() == Some(&p.slug))
                .map(|t| t.minutes)
                .sum();
            json!({
                "kind": "project", "id": format!("{}/{}", p.client, p.slug),
                "path": format!("{}/projects/{}.yaml", client_dir(&p.client), p.slug),
                "client": p.client, "slug": p.slug, "name": p.name, "status": p.status,
                "rate": p.rate.as_ref().map(|r: &Rate| r.amount),
                "rate_per": p.rate.as_ref().map(|r| r.per_.clone()),
                "fixed_price": p.fixed_price, "budget_minutes": p.budget_minutes,
                "budget_amount": p.budget_amount,
                "retainer": p.retainer.as_ref().map(|r: &Retainer| json!({
                    "amount": r.amount, "interval": r.interval, "next_date": r.next_date,
                })),
                "minutes_used": used,
            })
        })
        .collect())
}

/// `kh project new <client> <slug>`.
pub fn project_new(cx: &Ctx, client: &str, form: &ProjectForm) -> Result<Outcome, KhError> {
    let project = project_from_form(form, client).map_err(issues_err)?;
    let id = format!("{client}/{}", project.slug);
    let path = format!("{}/projects/{}.yaml", client_dir(client), project.slug);
    Ok(apply(cx, "project.new", false, &|l| {
        known_client(&l.repo, client)?;
        act(create_project(&l.repo, &project))
    })?
    .path(path)
    .id(id))
}

/// Filters of `kh btime list`.
#[derive(Debug, Clone, Default)]
pub struct TimeFilter {
    pub client: Option<String>,
    pub unbilled: bool,
    /// `YYYY-MM`.
    pub month: Option<String>,
}

/// `kh btime list`: entries by date.
pub fn btime_list(cx: &Ctx, f: &TimeFilter) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    let mut rows: Vec<_> = l
        .repo
        .time
        .iter()
        .filter(|t| f.client.as_deref().is_none_or(|c| t.client == c))
        .filter(|t| !f.unbilled || t.invoice.is_none())
        .filter(|t| f.month.as_deref().is_none_or(|m| t.date.starts_with(m)))
        .collect();
    rows.sort_by(|a, b| (&a.date, &a.id).cmp(&(&b.date, &b.id)));
    Ok(rows
        .into_iter()
        .map(|t| {
            json!({
                "kind": "time", "id": t.id, "path": time_path(t.date.get(..7).unwrap_or(&t.date)),
                "date": t.date, "minutes": t.minutes, "client": t.client,
                "project": t.project, "note": t.note, "invoice": t.invoice,
            })
        })
        .collect())
}

/// `kh btime add`.
pub fn btime_add(cx: &Ctx, form: &TimeForm) -> Result<Outcome, KhError> {
    let entry = entry_from_form(form).map_err(issues_err)?;
    let id = new_ulid(now_ms(cx));
    let path = time_path(entry.date.get(..7).unwrap_or(&entry.date));
    Ok(apply(cx, "btime.add", false, &|l| {
        known_client(&l.repo, &entry.client)?;
        act(log_time(&l.repo, &l.files, &entry, &id, false))
    })?
    .path(path)
    .id(id.clone())
    .with("minutes", entry.minutes))
}

/// `kh btime timer start`.
pub fn timer_start(
    cx: &Ctx,
    client: &str,
    project: Option<&str>,
    note: Option<&str>,
) -> Result<Outcome, KhError> {
    let ms = now_ms(cx);
    Ok(apply(cx, "btime.timer.start", false, &|l| {
        if l.repo.timer.is_none() {
            known_client(&l.repo, client)?;
        }
        act(start_timer(&l.repo, client, project, note, ms))
    })?
    .path(TIMER_PATH))
}

/// `kh btime timer status`.
pub fn timer_status(cx: &Ctx) -> Result<Value, KhError> {
    let l = load(cx)?;
    Ok(match &l.repo.timer {
        None => json!({"running": false}),
        Some(t) => json!({
            "running": true, "client": t.client, "project": t.project,
            "started_at": t.started_at, "note": t.note,
            "minutes": timer_to_entry(t, now_ms(cx), cx.now.time_zone()).minutes,
        }),
    })
}

/// `kh btime timer stop`: the entry is appended and `running.yaml` deleted in one commit. A
/// stopped timer without a note needs `note`.
pub fn timer_stop(cx: &Ctx, note: Option<&str>) -> Result<Outcome, KhError> {
    let ms = now_ms(cx);
    let id = new_ulid(ms);
    let minutes = std::cell::Cell::new(0);
    let path = std::cell::RefCell::new(String::new());
    let o = apply(cx, "btime.timer.stop", false, &|l| {
        let Some(timer) = &l.repo.timer else {
            return Err(KhError::NotFound("no timer is running".into()));
        };
        let mut entry = timer_to_entry(timer, ms, cx.now.time_zone());
        if let Some(n) = note.and_then(text_of) {
            entry.note = n;
        }
        if js_trim(&entry.note).is_empty() {
            return Err(KhError::Invalid(
                "note: Add a short note on what you did: kh btime timer stop --note <text>".into(),
            ));
        }
        minutes.set(entry.minutes);
        *path.borrow_mut() = time_path(entry.date.get(..7).unwrap_or(&entry.date));
        act(log_time(&l.repo, &l.files, &entry, &id, true))
    })?;
    let path = path.into_inner();
    Ok(o.path(path).id(id).with("minutes", minutes.get()))
}

/// `kh btime timer cancel`.
pub fn timer_cancel(cx: &Ctx) -> Result<Outcome, KhError> {
    Ok(apply(cx, "btime.timer.cancel", false, &|l| {
        if l.repo.timer.is_none() {
            return Err(KhError::NotFound("no timer is running".into()));
        }
        act(cancel_timer(&l.repo))
    })?
    .path(TIMER_PATH))
}

/// `kh payment list [--invoice]`: by date.
pub fn payment_list(cx: &Ctx, invoice: Option<&str>) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    let mut rows: Vec<_> = l
        .repo
        .payments
        .iter()
        .filter(|p| invoice.is_none_or(|i| p.invoice == i))
        .collect();
    rows.sort_by(|a, b| (&a.date, &a.id).cmp(&(&b.date, &b.id)));
    Ok(rows
        .into_iter()
        .map(|p| {
            let year: u32 = p.date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
            json!({
                "kind": "payment", "id": p.id, "path": payments_path(year),
                "date": p.date, "invoice": p.invoice, "amount": p.amount,
                "method": p.method, "ref": p.ref_,
            })
        })
        .collect())
}

/// `kh payment add <invoice> <amount>`. A payment above the open amount asks `confirm` first.
pub fn payment_add(
    cx: &Ctx,
    invoice: &str,
    form: &PaymentForm,
    confirm: &dyn Fn(&str) -> Result<(), KhError>,
) -> Result<Outcome, KhError> {
    let id = new_ulid(now_ms(cx));
    let paid = std::cell::RefCell::new((0i64, String::new()));
    let o = apply(cx, "payment.add", false, &|l| {
        let Some(doc) = l
            .repo
            .issued
            .iter()
            .map(|i| &i.doc)
            .find(|d| d.number == invoice && d.kind == "invoice")
        else {
            return Err(KhError::NotFound(format!("unknown invoice \"{invoice}\"")));
        };
        let credits: Vec<Issued> = l
            .repo
            .issued
            .iter()
            .filter(|i| i.doc.kind == "credit-note")
            .map(|i| i.doc.clone())
            .collect();
        let open =
            derive_invoice_status(doc, &l.repo.payments, &credits, &l.repo.events, &today(cx)).open;
        let (amount, date, method, reference) =
            payment_from_form(form, open).map_err(issues_err)?;
        let currency = doc.currency.clone().unwrap_or_else(|| currency_of(&l.repo));
        if amount > open {
            confirm(&format!(
                "This is {} more than the open amount. Record anyway",
                money_text(amount - open, &currency)
            ))?;
        }
        *paid.borrow_mut() = (amount, date.clone());
        let year: u32 = date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
        let input = PaymentInput {
            date,
            invoice: invoice.to_string(),
            amount,
            method,
            ref_: reference,
        };
        let text = l.files.get(&payments_path(year)).cloned();
        act(record_payment(&l.repo, text.as_deref(), &input, &id))
    })?;
    let (amount, date) = paid.into_inner();
    let year: u32 = date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
    Ok(o.path(payments_path(year))
        .id(id)
        .with("amount", amount)
        .with("invoice", invoice))
}

/// `kh offer list [--status]`.
pub fn offer_list(cx: &Ctx, status: Option<&str>) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    Ok(offer_rows(&l.repo, &today(cx))
        .iter()
        .filter(|o| status.is_none_or(|s| offer_state(o.status) == s))
        .map(OfferRow::to_json)
        .collect())
}

/// `kh offer show <no>`: the offer, its status and events.
pub fn offer_show(cx: &Ctx, number: &str) -> Result<Value, KhError> {
    let l = load(cx)?;
    let day = today(cx);
    let row = offer_rows(&l.repo, &day)
        .into_iter()
        .find(|o| o.number == number)
        .ok_or_else(|| KhError::NotFound(format!("unknown offer \"{number}\"")))?;
    let doc = l
        .repo
        .issued
        .iter()
        .find(|i| i.path == row.path)
        .map(|i| &i.doc);
    let events: Vec<_> = l.repo.events.iter().filter(|e| e.doc == number).collect();
    let mut v = row.to_json();
    if let Value::Object(m) = &mut v {
        m.insert("offer".into(), to_value(doc).unwrap_or_default());
        m.insert("events".into(), to_value(events).unwrap_or_default());
    }
    Ok(v)
}

fn offer_known(repo: &BusinessRepo, number: &str) -> Result<(), KhError> {
    if repo
        .issued
        .iter()
        .any(|i| i.doc.number == number && i.doc.kind == "offer")
    {
        Ok(())
    } else {
        Err(KhError::NotFound(format!("unknown offer \"{number}\"")))
    }
}

/// `kh offer decide <no> accepted|declined`: an `events.jsonl` line; accepting makes a lead
/// active.
pub fn offer_decide(cx: &Ctx, number: &str, decision: &str) -> Result<Outcome, KhError> {
    if decision != "accepted" && decision != "declined" {
        return Err(KhError::Usage(format!(
            "{decision:?}: decide accepted or declined"
        )));
    }
    let ms = now_ms(cx);
    let id = new_ulid(ms);
    Ok(apply(cx, "offer.decide", false, &|l| {
        offer_known(&l.repo, number)?;
        let events = l.files.get(EVENTS_PATH).map(String::as_str);
        act(decide_offer(
            &l.repo,
            events,
            number,
            decision,
            ms,
            &id,
            cx.now.time_zone(),
        ))
    })?
    .path(EVENTS_PATH)
    .id(number)
    .with("decision", decision))
}

/// `kh offer convert <no>`: an invoice draft from the offer.
pub fn offer_convert(cx: &Ctx, number: &str) -> Result<Outcome, KhError> {
    let id = new_ulid(now_ms(cx));
    Ok(apply(cx, "offer.convert", false, &|l| {
        offer_known(&l.repo, number)?;
        act(convert_offer(&l.repo, number, &id))
    })?
    .path(draft_path(&id))
    .id(id.clone())
    .with("offer", number))
}

/// `kh business status`: the dashboard.
pub fn business_status(cx: &Ctx) -> Result<Value, KhError> {
    let l = load(cx)?;
    let mut v = dashboard(&l.repo, &today(cx));
    if let Value::Object(m) = &mut v {
        m.insert("findings".into(), l.repo.findings.len().into());
    }
    Ok(v)
}

/// `kh business attention`.
pub fn business_attention(cx: &Ctx) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    Ok(attention_items(&l.repo, &today(cx)))
}

/// `kh business reminders [--days N]`: retainers to bill and contract dates.
pub fn business_reminders(cx: &Ctx, days: Option<i64>) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    let day = today(cx);
    let mut out: Vec<Value> = retainers_due(&l.repo, &day, days.unwrap_or(WINDOW_RETAINER_DAYS))
        .iter()
        .map(retainer_json)
        .collect();
    out.extend(
        contract_reminders(&l.repo, &day, days.unwrap_or(WINDOW_CONTRACT_DAYS))
            .iter()
            .map(contract_json),
    );
    out.sort_by(|a, b| a["date"].as_str().cmp(&b["date"].as_str()));
    Ok(out)
}

/// `kh business profile show`.
pub fn profile_show(cx: &Ctx) -> Result<Value, KhError> {
    let l = load(cx)?;
    let profile =
        l.repo.profile.as_ref().ok_or_else(|| {
            KhError::Invalid("business.yaml is invalid: kh business check".into())
        })?;
    Ok(json!({"kind": "profile", "path": PROFILE_PATH, "profile": profile}))
}

/// `kh business profile print-set key=value…`: scalar edits in `print:`, comments kept.
pub fn profile_print_set(cx: &Ctx, pairs: &[(String, String)]) -> Result<Outcome, KhError> {
    if pairs.is_empty() {
        return Err(KhError::Usage("give at least one key=value".into()));
    }
    for (k, v) in pairs {
        if !PRINT_KEYS.contains(&k.as_str()) {
            return Err(KhError::Usage(format!(
                "unknown print setting {k:?}: one of {}",
                PRINT_KEYS.join(", ")
            )));
        }
        if js_trim(v).is_empty() || v.contains('\n') {
            return Err(KhError::Usage(format!("{k}: needs a one-line value")));
        }
    }
    let paths: Vec<[&str; 2]> = pairs.iter().map(|(k, _)| ["print", k.as_str()]).collect();
    let o = apply(cx, "business.profile.print-set", false, &|l| {
        let text = l.files.get(PROFILE_PATH).cloned().unwrap_or_default();
        let edits: Vec<YamlEdit> = pairs
            .iter()
            .zip(&paths)
            .map(|((_, v), p)| YamlEdit {
                path: p,
                value: js_trim(v),
            })
            .collect();
        let edited = edit_yaml(&text, &edits).map_err(issues_err)?;
        validate_profile(&parse_yaml(&edited).map_err(issues_err)?).map_err(issues_err)?;
        Ok(ActionOutput {
            changes: TextChanges::from([(PROFILE_PATH.to_string(), Some(edited))]),
            message: "business: print settings".into(),
        })
    })?;
    Ok(o.path(PROFILE_PATH))
}

/// The folders `enable` creates (with a `.gitkeep`).
const DATA_DIRS: [&str; 7] = [
    "clients", "drafts", "offers", "invoices", "time", "payments", "expenses",
];

/// The profile of `kh business enable`: the file's text validated.
pub fn profile_from_text(text: &str) -> Result<BusinessProfile, KhError> {
    validate_profile(&parse_yaml(text).map_err(issues_err)?).map_err(issues_err)
}

/// `kh business enable`: the profile and the empty skeleton in one commit. Refuses a repo that
/// already has a profile. (The check workflow, skill and procedure document of the console are
/// not written: `kh business check` replaces the workflow.)
pub fn business_enable(cx: &Ctx, profile: &BusinessProfile) -> Result<Outcome, KhError> {
    let tree = cx.store.tree()?;
    let have: BTreeSet<&str> = tree.iter().map(|e| e.path.as_str()).collect();
    if have.contains(PROFILE_PATH) {
        return Err(KhError::Invalid(format!(
            "business is already enabled in {}",
            cx.store.name()
        )));
    }
    let yaml = stringify_yaml(
        &to_value(profile).map_err(|e| KhError::Other(e.to_string()))?,
        &key_order(RecordKind::Profile),
    );
    let mut files = vec![(PROFILE_PATH.to_string(), yaml)];
    files.extend(
        DATA_DIRS
            .iter()
            .map(|d| (format!("{BUSINESS_ROOT}/{d}/.gitkeep"), String::new())),
    );
    files.push((EVENTS_PATH.to_string(), String::new()));
    files.push((format!("{BUSINESS_ROOT}/links.jsonl"), String::new()));
    let changes: Vec<Change> = files
        .into_iter()
        .filter(|(p, _)| p == PROFILE_PATH || !have.contains(p.as_str()))
        .map(|(p, t)| Change::put(p, t.into_bytes(), Base::Absent))
        .collect();
    let c = cx
        .store
        .commit(&changes, &cx.message("chore: enable kaihuman business"))?;
    Ok(Outcome::new("business.enable")
        .committed(&c)
        .path(PROFILE_PATH))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::store::mem::MemStore;

    fn cx(store: &dyn Store) -> Ctx<'_> {
        let now: jiff::Zoned = "2026-11-10T09:00:00+00:00[UTC]".parse().unwrap();
        Ctx::new(store, now)
    }

    #[test]
    fn money_cases_of_the_console() {
        for (i, v) in [
            ("1200", 120000),
            ("1200.50", 120050),
            ("1.200,50", 120050),
            ("1,200.50", 120050),
            ("1.200", 120000),
            ("12,5", 1250),
            ("0,05", 5),
            (" 1 200,00 ", 120000),
        ] {
            assert_eq!(parse_money(i), Some(v), "{i}");
        }
        for i in [
            "x",
            "",
            "12,345",
            "1.2.3",
            "-5",
            "1e3",
            "12,5€",
            "1,20,0",
            "90071992547409.93",
            "99999999999999999",
        ] {
            assert_eq!(parse_money(i), None, "{i:?}");
        }
    }

    #[test]
    fn hours_cases_of_the_console() {
        for (i, v) in [
            ("1:30", 90),
            ("1,5", 90),
            ("1.5", 90),
            ("90m", 90),
            ("0:45", 45),
            ("2", 120),
            ("0.01", 1),
            ("1 h", 60),
            ("45 min", 45),
        ] {
            assert_eq!(parse_hours(i), Some(v), "{i}");
        }
        for i in ["abc", "", "1:75", "-1", "1:2:3"] {
            assert_eq!(parse_hours(i), None, "{i:?}");
        }
    }

    #[test]
    fn time_form_refuses_the_console_cases() {
        let valid = TimeForm {
            client: "acme-gmbh".into(),
            project: String::new(),
            date: "2026-11-02".into(),
            hours: "1.5".into(),
            note: " Work ".into(),
        };
        let e = entry_from_form(&valid).unwrap();
        assert_eq!((e.minutes, e.note.as_str(), e.project), (90, "Work", None));
        let bad = |f: TimeForm| entry_from_form(&f).unwrap_err()[0].message.clone();
        assert!(
            bad(TimeForm {
                hours: "abc".into(),
                ..valid.clone()
            })
            .contains("Not a duration")
        );
        assert!(
            bad(TimeForm {
                hours: "0".into(),
                ..valid.clone()
            })
            .contains("at least 1 minute")
        );
        assert!(
            bad(TimeForm {
                hours: "25".into(),
                ..valid.clone()
            })
            .contains("24 hours")
        );
        assert!(
            bad(TimeForm {
                note: "  ".into(),
                ..valid.clone()
            })
            .contains("note")
        );
        assert!(
            bad(TimeForm {
                date: "2026-02-31".into(),
                ..valid
            })
            .contains("YYYY-MM-DD")
        );
    }

    #[test]
    fn payment_form_defaults_to_the_open_amount() {
        let f = PaymentForm {
            date: "2026-11-02".into(),
            ..PaymentForm::default()
        };
        assert_eq!(payment_from_form(&f, 500).unwrap().0, 500);
        let zero = PaymentForm {
            amount: "0".into(),
            ..f.clone()
        };
        assert!(
            payment_from_form(&zero, 500).unwrap_err()[0]
                .message
                .contains("more than 0")
        );
        let bad = PaymentForm {
            amount: "x".into(),
            ..f
        };
        assert!(payment_from_form(&bad, 500).is_err());
    }

    #[test]
    fn client_form_builds_with_the_slug_and_reports_every_field() {
        let form = ClientForm {
            slug: "muller".into(),
            name: "Müller".into(),
            street: "Weg 1".into(),
            postcode: "10115".into(),
            city: "Berlin".into(),
            country: "de".into(),
            stage: "lead".into(),
            ..ClientForm::default()
        };
        let c = client_from_form(&form).unwrap();
        assert_eq!(
            (c.slug.as_str(), c.address.country.as_str()),
            ("muller", "DE")
        );
        let bad = ClientForm {
            slug: "new".into(),
            email: "nope".into(),
            payment_terms_days: "x".into(),
            ..form
        };
        let paths: Vec<_> = client_from_form(&bad)
            .unwrap_err()
            .into_iter()
            .map(|i| i.path)
            .collect();
        for p in ["slug", "email", "contactName", "paymentTermsDays"] {
            assert!(paths.contains(&p.to_string()), "{p}: {paths:?}");
        }
    }

    #[test]
    fn project_form_needs_the_whole_retainer() {
        let form = ProjectForm {
            slug: "care".into(),
            name: "Care".into(),
            status: "active".into(),
            rate_per: "hour".into(),
            retainer_interval: "monthly".into(),
            retainer_amount: "500".into(),
            ..ProjectForm::default()
        };
        let paths: Vec<_> = project_from_form(&form, "acme-gmbh")
            .unwrap_err()
            .into_iter()
            .map(|i| i.path)
            .collect();
        assert_eq!(paths, ["retainerNextDate", "retainerDescription"]);
        let full = ProjectForm {
            retainer_next_date: "2026-12-01".into(),
            retainer_description: "Care".into(),
            ..form
        };
        let p = project_from_form(&full, "acme-gmbh").unwrap();
        assert_eq!(p.retainer.unwrap().amount, 50000);
    }

    #[test]
    fn ulids_are_valid_and_ordered_by_time() {
        let a = new_ulid(1_700_000_000_000);
        let b = new_ulid(1_700_000_001_000);
        assert!(crate::formats::business::ids::is_ulid(&a), "{a}");
        assert!(a < b);
    }

    #[test]
    fn frozen_files_refuse_changes_but_issue_may_create() {
        let inv = ".kh/business/invoices/2026/RE-2026-0001.yaml";
        let pdf = ".kh/business/invoices/2026/RE-2026-0001.pdf";
        assert!(frozen_clash(inv, true, false, false).is_some());
        assert!(frozen_clash(inv, true, true, false).is_some());
        assert!(frozen_clash(pdf, true, false, true).is_some());
        assert!(frozen_clash(inv, false, false, false).is_some());
        assert!(frozen_clash(inv, false, false, true).is_none());
        assert!(frozen_clash(inv, false, true, true).is_some());
        let client = ".kh/business/clients/acme-gmbh/client.yaml";
        assert!(frozen_clash(client, true, false, false).is_none());
    }

    fn fixture_mem() -> MemStore {
        let m = MemStore::new();
        for (p, c) in crate::formats::business::repo::fixture::fixture_repo() {
            m.set(&p, c.as_bytes());
        }
        m
    }

    #[test]
    fn apply_refuses_to_touch_an_issued_file_and_writes_nothing() {
        let mem = fixture_mem();
        let c = cx(&mem);
        let path = ".kh/business/invoices/2026/RE-2026-0001.yaml";
        let r = apply(&c, "x", false, &|_| {
            Ok(ActionOutput {
                changes: TextChanges::from([(path.to_string(), Some("x: 1\n".into()))]),
                message: "m".into(),
            })
        });
        assert_eq!(r.unwrap_err().code(), "usage");
        assert!(mem.text(path).unwrap().starts_with("number: RE-2026-0001"));
        assert!(mem.commits().is_empty());
    }

    #[test]
    fn apply_retries_once_on_a_conflict_with_the_new_content() {
        let mem = fixture_mem();
        let c = cx(&mem);
        let path = ".kh/business/events.jsonl";
        let calls = std::cell::Cell::new(0);
        let r = apply(&c, "x", false, &|l| {
            if calls.replace(calls.get() + 1) == 0 {
                mem.interfere(path, b"{}\n");
            }
            let old = l.files.get(path).cloned().unwrap_or_default();
            Ok(ActionOutput {
                changes: TextChanges::from([(path.to_string(), Some(format!("{old}added\n")))]),
                message: "m".into(),
            })
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        assert!(r.commit.is_some() || !r.paths.is_empty());
        assert!(mem.text(path).unwrap().ends_with("{}\nadded\n"));

        // a second conflict ends in exit 4
        let always = apply(&c, "x", false, &|_| {
            mem.interfere(path, format!("{}\n", calls.get()).as_bytes());
            calls.set(calls.get() + 1);
            Ok(ActionOutput {
                changes: TextChanges::from([(path.to_string(), Some("z\n".into()))]),
                message: "m".into(),
            })
        });
        assert_eq!(always.unwrap_err().code(), "conflict");
    }

    #[test]
    fn apply_commits_the_message_override_and_missing_profile_is_not_found() {
        let mem = fixture_mem();
        let mut c = cx(&mem);
        c.message = Some("custom".into());
        client_stage(&c, "acme-gmbh", "past").unwrap();
        assert_eq!(mem.commits()[0].0, "custom");
        let empty = MemStore::new();
        assert_eq!(load(&cx(&empty)).err().unwrap().code(), "not_found");
    }

    #[test]
    fn timer_stop_is_one_commit_with_the_delete() {
        let mem = fixture_mem();
        let c = cx(&mem);
        let started = "2026-11-10T08:00:00.000Z";
        mem.set(
            TIMER_PATH,
            format!("client: acme-gmbh\nstarted_at: {started}\nnote: Pairing\n").as_bytes(),
        );
        let o = timer_stop(&c, None).unwrap();
        assert_eq!(o.data["minutes"], 60);
        assert_eq!(mem.commits().len(), 1);
        assert!(mem.get(TIMER_PATH).is_none());
        assert!(
            mem.text(".kh/business/time/2026-11.jsonl")
                .unwrap()
                .contains("Pairing")
        );
    }

    #[test]
    fn dashboard_and_attention_of_the_fixture() {
        let repo = load_business_repo(
            &crate::formats::business::repo::fixture::fixture_repo(),
            &[],
        );
        let d = dashboard(&repo, "2026-11-10");
        assert_eq!(d["open_total"], 0);
        assert_eq!(d["drafts"].as_array().unwrap().len(), 1);
        let a = attention_items(&repo, "2026-11-10");
        assert!(
            a.iter()
                .any(|i| i["id"] == "draft:01M5KA3Q00W16BGNTZ49EKRX27")
        );
        // no payment: the invoice is overdue and comes first
        let mut files = crate::formats::business::repo::fixture::fixture_repo();
        files.remove(".kh/business/payments/2026.jsonl");
        let repo = load_business_repo(&files, &[]);
        let a = attention_items(&repo, "2026-11-10");
        assert_eq!(a[0]["id"], "overdue:RE-2026-0001");
        assert_eq!(a[0]["detail"], "847.88 EUR open, due 2026-11-09");
        assert_eq!(iso_week("2026-11-02"), "2026-W45");
        assert_eq!(quarter_of("2026-11-10"), "2026-Q4");
    }
}
