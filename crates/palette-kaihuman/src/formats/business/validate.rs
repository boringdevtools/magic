//! Record validators (REF formats/business/validate.ts): raw YAML/JSON in, a typed record or the
//! issues out. All twelve validators are reached from `repo.rs`/`actions/time.rs`.
//!
//! A validator reads `serde_json::Value`s with the `validate_kit` readers (issue order follows
//! the TS evaluation order), builds the cleaned record as a map and deserializes it.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md). Deviations: unknown keys are reported in
//! alphabetical rather than document order; an absent key reads as `null` (so "got null"
//! where TS says "got undefined").

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::numbering::is_valid_pattern;
use super::paths::{CONTRACT_EXTENSIONS, RECEIPT_EXTENSIONS};
use super::records::{
    ADDRESS_KEYS, BusinessProfile, CLIENT_STAGES, Client, Contract, DOC_KINDS, DocEvent, Draft,
    EVENT_TYPES, Expense, Issued, LETTERHEADS, LINE_KEYS, LinkRecord, PAPERS, PARTY_KEYS,
    PRINT_FONTS, PRINT_KEYS, Payment, Project, RecordKind, RunningTimer, TimeEntry, VAT_CATEGORIES,
    key_order,
};
use super::validate_kit::{
    Issue, Reader, Res, arr, date, decimal_str, int, obj, one_of, opt_str, safe_int, slug, str_,
    ulid_field,
};

type Rec = Map<String, Value>;

static NULL: Value = Value::Null;

fn at(base: &str, key: &str) -> String {
    if base.is_empty() {
        key.to_string()
    } else {
        format!("{base}.{key}")
    }
}

/// Required key: absent counts as invalid.
fn req(
    r: &Rec,
    base: &str,
    key: &str,
    issues: &mut Vec<Issue>,
    read: impl Reader,
) -> Option<Value> {
    read(r.get(key).unwrap_or(&NULL), &at(base, key), issues)
}

/// Optional key: absent or null is fine; anything else must read.
fn opt(
    r: &Rec,
    base: &str,
    key: &str,
    issues: &mut Vec<Issue>,
    read: impl Reader,
) -> Option<Value> {
    match r.get(key) {
        None | Some(Value::Null) => None,
        Some(v) => read(v, &at(base, key), issues),
    }
}

fn note(issues: &mut Vec<Issue>, path: &str, message: &str) {
    issues.push(Issue::new(path, format!("{path}: {message}")));
}

fn put(m: &mut Rec, key: &str, v: Option<Value>) {
    if let Some(v) = v {
        m.insert(key.to_string(), v);
    }
}

fn finish<T: DeserializeOwned>(issues: Vec<Issue>, value: Rec) -> Res<T> {
    if !issues.is_empty() {
        return Err(issues);
    }
    serde_json::from_value(Value::Object(value))
        .map_err(|e| vec![Issue::new("", format!("internal: {e}"))])
}

fn non_neg_int(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let n = int(raw, path, issues)?;
    if safe_int(&n).is_some_and(|v| v < 0) {
        note(issues, path, "must not be negative");
    }
    Some(n)
}

fn pos_int(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let n = int(raw, path, issues)?;
    if safe_int(&n).is_some_and(|v| v < 1) {
        note(issues, path, "must be at least 1");
    }
    Some(n)
}

fn all_upper_ascii(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_uppercase())
}

fn currency(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let s = str_(raw, path, issues)?;
    if !all_upper_ascii(s.as_str().unwrap_or(""), 3) {
        note(issues, path, "expected an ISO 4217 code such as EUR");
        return None;
    }
    Some(s)
}

/// `^[A-Z]{2}\d{2}[A-Z0-9]{11,30}$`
fn is_iban(s: &str) -> bool {
    let b = s.as_bytes();
    (15..=34).contains(&b.len())
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..4].iter().all(u8::is_ascii_digit)
        && b[4..]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn iban(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let s = str_(raw, path, issues)?;
    if !is_iban(s.as_str().unwrap_or("")) {
        note(issues, path, "expected an IBAN without spaces");
        return None;
    }
    Some(s)
}

/// `^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})$` and a time JS can parse.
fn is_iso_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |from: usize, n: usize| -> Option<u32> {
        let part = b.get(from..from + n)?;
        part.iter().all(u8::is_ascii_digit).then(|| {
            part.iter()
                .fold(0u32, |acc, d| acc * 10 + u32::from(d - b'0'))
        })
    };
    let (Some(_), Some(mo), Some(d)) = (digits(0, 4), digits(5, 2), digits(8, 2)) else {
        return false;
    };
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || b.get(10) != Some(&b'T') {
        return false;
    }
    if !super::validate_kit::is_date(&format!("{}-{:02}-{:02}", &s[..4], mo.max(1), d.max(1)))
        || mo == 0
        || d == 0
    {
        return false;
    }
    let (Some(h), Some(mi)) = (digits(11, 2), digits(14, 2)) else {
        return false;
    };
    if b.get(13) != Some(&b':') {
        return false;
    }
    let mut pos = 16;
    let mut sec = 0;
    let mut frac_nonzero = false;
    if b.get(pos) == Some(&b':') {
        let Some(sv) = digits(pos + 1, 2) else {
            return false;
        };
        sec = sv;
        pos += 3;
        if b.get(pos) == Some(&b'.') {
            let n = b[pos + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if n == 0 {
                return false;
            }
            frac_nonzero = b[pos + 1..pos + 1 + n].iter().any(|c| *c != b'0');
            pos += 1 + n;
        }
    }
    if mi > 59 || sec > 59 || h > 24 || (h == 24 && (mi != 0 || sec != 0 || frac_nonzero)) {
        return false;
    }
    match &s[pos..] {
        "Z" => true,
        off if off.len() == 6 && matches!(off.as_bytes()[0], b'+' | b'-') => {
            let ob = off.as_bytes();
            ob[1].is_ascii_digit()
                && ob[2].is_ascii_digit()
                && ob[3] == b':'
                && ob[4].is_ascii_digit()
                && ob[5].is_ascii_digit()
                && off[1..3].parse::<u32>().is_ok_and(|h| h <= 23)
                && off[4..6].parse::<u32>().is_ok_and(|m| m <= 59)
        }
        _ => false,
    }
}

fn datetime(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let s = str_(raw, path, issues)?;
    if !is_iso_datetime(s.as_str().unwrap_or("")) {
        note(
            issues,
            path,
            "expected an ISO datetime such as 2026-10-26T09:30:00Z",
        );
        return None;
    }
    Some(s)
}

fn offset_datetime(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    if let Value::String(s) = raw
        && is_iso_datetime(s)
    {
        return Some(raw.clone());
    }
    note(
        issues,
        path,
        "expected an ISO datetime with offset, e.g. 2026-11-02T09:30:00+01:00",
    );
    None
}

fn language() -> impl Reader {
    one_of(&["de", "en"])
}

/// A list: items that do not read are left out (their issues are kept).
fn list(raw: &Value, path: &str, issues: &mut Vec<Issue>, read: impl Reader) -> Option<Value> {
    let items = arr(raw, path, issues)?;
    let out: Vec<Value> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| read(item, &format!("{path}[{i}]"), issues))
        .collect();
    Some(Value::Array(out))
}

fn address(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let r = obj(raw, path, &ADDRESS_KEYS, issues)?;
    let country = req(r, path, "country", issues, str_);
    if let Some(Value::String(c)) = &country
        && !all_upper_ascii(c, 2)
    {
        note(
            issues,
            &at(path, "country"),
            "expected an ISO 3166-1 alpha-2 code such as DE",
        );
    }
    let mut m = Rec::new();
    put(&mut m, "street", req(r, path, "street", issues, str_));
    put(&mut m, "postcode", req(r, path, "postcode", issues, str_));
    put(&mut m, "city", req(r, path, "city", issues, str_));
    put(&mut m, "country", country);
    Some(Value::Object(m))
}

fn contact_person(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let r = obj(raw, path, &["name", "email", "phone"], issues)?;
    let mut m = Rec::new();
    put(&mut m, "name", req(r, path, "name", issues, str_));
    put(&mut m, "email", opt(r, path, "email", issues, str_));
    put(&mut m, "phone", opt(r, path, "phone", issues, str_));
    Some(Value::Object(m))
}

/// `^#(?:[0-9a-f]{3}|[0-9a-f]{6})$`, case-insensitive.
fn is_accent(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|h| matches!(h.len(), 3 | 6) && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn print_settings(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(raw, path, &PRINT_KEYS, issues)?;
    let accent = opt(k, path, "accent", issues, str_);
    if let Some(Value::String(a)) = &accent
        && !is_accent(a)
    {
        note(
            issues,
            &at(path, "accent"),
            "expected a colour such as \"#0b6cf0\"",
        );
    }
    let logo = opt(k, path, "logo", issues, str_);
    if let Some(Value::String(l)) = &logo
        && (l.starts_with('/') || l.split('/').any(|p| p == ".."))
    {
        note(
            issues,
            &at(path, "logo"),
            "expected a path inside the business folder, e.g. assets/logo.svg",
        );
    }
    let mut m = Rec::new();
    put(
        &mut m,
        "letterhead",
        opt(k, path, "letterhead", issues, one_of(&LETTERHEADS)),
    );
    put(
        &mut m,
        "paper",
        opt(k, path, "paper", issues, one_of(&PAPERS)),
    );
    put(&mut m, "accent", accent);
    put(
        &mut m,
        "font",
        opt(k, path, "font", issues, one_of(&PRINT_FONTS)),
    );
    put(&mut m, "website", opt(k, path, "website", issues, str_));
    put(&mut m, "logo", logo);
    put(&mut m, "bank_name", opt(k, path, "bank_name", issues, str_));
    Some(Value::Object(m))
}

fn profile_contact(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(raw, path, &["name", "email", "phone"], issues)?;
    let mut m = Rec::new();
    put(&mut m, "name", req(k, path, "name", issues, str_));
    put(&mut m, "email", req(k, path, "email", issues, str_));
    put(&mut m, "phone", opt(k, path, "phone", issues, str_));
    Some(Value::Object(m))
}

fn bank(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(raw, path, &["iban", "bic", "account_holder"], issues)?;
    let mut m = Rec::new();
    put(&mut m, "iban", req(k, path, "iban", issues, iban));
    put(&mut m, "bic", opt(k, path, "bic", issues, str_));
    put(
        &mut m,
        "account_holder",
        opt(k, path, "account_holder", issues, str_),
    );
    Some(Value::Object(m))
}

fn pattern(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let v = str_(raw, path, issues)?;
    if !is_valid_pattern(v.as_str().unwrap_or("")) {
        note(
            issues,
            path,
            "must contain exactly one {yyyy} and one {nnnn}-style sequence, other text only letters, digits, - and _, starting with a letter or digit, e.g. \"RE-{yyyy}-{nnnn}\"",
        );
        return None;
    }
    Some(v)
}

fn numbering(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(raw, path, &["invoice", "offer"], issues)?;
    let mut m = Rec::new();
    put(&mut m, "invoice", opt(k, path, "invoice", issues, pattern));
    put(&mut m, "offer", opt(k, path, "offer", issues, pattern));
    Some(Value::Object(m))
}

pub fn validate_profile(raw: &Value) -> Res<BusinessProfile> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Profile);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let contact = req(r, "", "contact", &mut issues, profile_contact);
    let bank = req(r, "", "bank", &mut issues, bank);
    let numbering = opt(r, "", "numbering", &mut issues, numbering);
    let mut m = Rec::new();
    put(&mut m, "name", req(r, "", "name", &mut issues, str_));
    put(
        &mut m,
        "address",
        req(r, "", "address", &mut issues, address),
    );
    put(&mut m, "vat_id", opt(r, "", "vat_id", &mut issues, str_));
    put(
        &mut m,
        "tax_number",
        opt(r, "", "tax_number", &mut issues, str_),
    );
    put(&mut m, "contact", contact);
    put(&mut m, "bank", bank);
    put(
        &mut m,
        "jurisdiction",
        req(
            r,
            "",
            "jurisdiction",
            &mut issues,
            one_of(&["de", "generic"]),
        ),
    );
    put(
        &mut m,
        "vat_regime",
        req(
            r,
            "",
            "vat_regime",
            &mut issues,
            one_of(&["regular", "small-business"]),
        ),
    );
    put(
        &mut m,
        "vat_basis",
        opt(
            r,
            "",
            "vat_basis",
            &mut issues,
            one_of(&["accrual", "cash"]),
        ),
    );
    put(
        &mut m,
        "currency",
        req(r, "", "currency", &mut issues, currency),
    );
    put(
        &mut m,
        "language",
        req(r, "", "language", &mut issues, language()),
    );
    put(
        &mut m,
        "payment_terms_days",
        req(r, "", "payment_terms_days", &mut issues, non_neg_int),
    );
    put(
        &mut m,
        "default_vat_rate",
        req(r, "", "default_vat_rate", &mut issues, decimal_str),
    );
    put(
        &mut m,
        "electronic_address",
        opt(r, "", "electronic_address", &mut issues, str_),
    );
    put(&mut m, "numbering", numbering);
    put(
        &mut m,
        "print",
        opt(r, "", "print", &mut issues, print_settings),
    );
    finish(issues, m)
}

fn client_contact(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(raw, path, &["name", "email", "phone", "role"], issues)?;
    let mut m = Rec::new();
    put(&mut m, "name", req(k, path, "name", issues, str_));
    put(&mut m, "email", opt(k, path, "email", issues, str_));
    put(&mut m, "phone", opt(k, path, "phone", issues, str_));
    put(&mut m, "role", opt(k, path, "role", issues, str_));
    Some(Value::Object(m))
}

/// `client_slug` comes from the folder name; the file has no slug key.
pub fn validate_client(raw: &Value, client_slug: &str) -> Res<Client> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Client);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let mut m = Rec::new();
    put(
        &mut m,
        "slug",
        slug(&Value::from(client_slug), "slug", &mut issues),
    );
    put(&mut m, "name", req(r, "", "name", &mut issues, str_));
    put(
        &mut m,
        "address",
        req(r, "", "address", &mut issues, address),
    );
    put(&mut m, "vat_id", opt(r, "", "vat_id", &mut issues, str_));
    put(
        &mut m,
        "buyer_reference",
        opt(r, "", "buyer_reference", &mut issues, str_),
    );
    put(
        &mut m,
        "leitweg_id",
        opt(r, "", "leitweg_id", &mut issues, str_),
    );
    put(
        &mut m,
        "electronic_address",
        opt(r, "", "electronic_address", &mut issues, str_),
    );
    let contacts = match r.get("contacts") {
        None => Some(Value::Array(vec![])),
        Some(c) => list(c, "contacts", &mut issues, client_contact),
    };
    put(&mut m, "contacts", contacts);
    put(
        &mut m,
        "payment_terms_days",
        opt(r, "", "payment_terms_days", &mut issues, non_neg_int),
    );
    put(
        &mut m,
        "language",
        opt(r, "", "language", &mut issues, language()),
    );
    put(
        &mut m,
        "currency",
        opt(r, "", "currency", &mut issues, currency),
    );
    put(
        &mut m,
        "stage",
        req(r, "", "stage", &mut issues, one_of(&CLIENT_STAGES)),
    );
    put(
        &mut m,
        "tags",
        opt(
            r,
            "",
            "tags",
            &mut issues,
            |t: &Value, p: &str, i: &mut Vec<Issue>| list(t, p, i, str_),
        ),
    );
    finish(issues, m)
}

fn rate(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(raw, path, &["per", "amount"], issues)?;
    let mut m = Rec::new();
    put(
        &mut m,
        "per",
        req(k, path, "per", issues, one_of(&["hour", "day"])),
    );
    put(
        &mut m,
        "amount",
        req(k, path, "amount", issues, non_neg_int),
    );
    Some(Value::Object(m))
}

fn retainer(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(
        raw,
        path,
        &["amount", "interval", "next_date", "description"],
        issues,
    )?;
    let mut m = Rec::new();
    put(
        &mut m,
        "amount",
        req(k, path, "amount", issues, non_neg_int),
    );
    put(
        &mut m,
        "interval",
        req(
            k,
            path,
            "interval",
            issues,
            one_of(&["monthly", "quarterly"]),
        ),
    );
    put(&mut m, "next_date", req(k, path, "next_date", issues, date));
    put(
        &mut m,
        "description",
        req(k, path, "description", issues, str_),
    );
    Some(Value::Object(m))
}

/// `client_slug` is the owning folder; the file's `client` key must match it.
pub fn validate_project(raw: &Value, project_slug: &str, client_slug: &str) -> Res<Project> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Project);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let client = req(r, "", "client", &mut issues, slug);
    if let Some(Value::String(c)) = &client
        && c != client_slug
    {
        note(
            &mut issues,
            "client",
            &format!("must match the folder \"{client_slug}\""),
        );
    }
    let mut m = Rec::new();
    put(
        &mut m,
        "slug",
        slug(&Value::from(project_slug), "slug", &mut issues),
    );
    put(&mut m, "client", client);
    put(&mut m, "name", req(r, "", "name", &mut issues, str_));
    put(
        &mut m,
        "status",
        req(
            r,
            "",
            "status",
            &mut issues,
            one_of(&["active", "paused", "done"]),
        ),
    );
    put(&mut m, "rate", opt(r, "", "rate", &mut issues, rate));
    put(
        &mut m,
        "fixed_price",
        opt(r, "", "fixed_price", &mut issues, non_neg_int),
    );
    put(
        &mut m,
        "budget_minutes",
        opt(r, "", "budget_minutes", &mut issues, non_neg_int),
    );
    put(
        &mut m,
        "budget_amount",
        opt(r, "", "budget_amount", &mut issues, non_neg_int),
    );
    put(
        &mut m,
        "retainer",
        opt(r, "", "retainer", &mut issues, retainer),
    );
    finish(issues, m)
}

/// A receipt or contract file sits next to its record and is named by the record's id:
/// `<id>.<ext>`.
fn attachment_name(id: Value, exts: &'static [&'static str], record: &'static str) -> impl Reader {
    move |raw: &Value, path: &str, issues: &mut Vec<Issue>| {
        let name = str_(raw, path, issues)?;
        let name_str = name.as_str().unwrap_or("");
        // `name.slice(0, dot)` with dot = -1 drops the last character, as in JS.
        let chars: Vec<char> = name_str.chars().collect();
        let (stem, ext) = match name_str.rfind('.') {
            Some(dot) => (name_str[..dot].to_string(), &name_str[dot + 1..]),
            None => (
                chars[..chars.len().saturating_sub(1)].iter().collect(),
                name_str,
            ),
        };
        if id.as_str() == Some(stem.as_str()) && exts.contains(&ext) {
            return Some(name);
        }
        note(
            issues,
            path,
            &format!(
                "must be \"<id>.<ext>\", ext {} (rename the file to match the {record} id)",
                exts.join("/")
            ),
        );
        None
    }
}

pub fn validate_contract(raw: &Value) -> Res<Contract> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Contract);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let mut m = Rec::new();
    put(&mut m, "id", req(r, "", "id", &mut issues, ulid_field));
    put(&mut m, "client", req(r, "", "client", &mut issues, slug));
    put(&mut m, "kind", req(r, "", "kind", &mut issues, str_));
    put(&mut m, "title", req(r, "", "title", &mut issues, str_));
    put(&mut m, "start", req(r, "", "start", &mut issues, date));
    put(&mut m, "end", opt(r, "", "end", &mut issues, date));
    put(
        &mut m,
        "notice_period_days",
        opt(r, "", "notice_period_days", &mut issues, non_neg_int),
    );
    put(
        &mut m,
        "renewal_date",
        opt(r, "", "renewal_date", &mut issues, date),
    );
    let id = r.get("id").cloned().unwrap_or(Value::Null);
    put(
        &mut m,
        "file",
        opt(
            r,
            "",
            "file",
            &mut issues,
            attachment_name(id, &CONTRACT_EXTENSIONS, "contract"),
        ),
    );
    finish(issues, m)
}

fn line(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let r = obj(raw, path, &LINE_KEYS, issues)?;
    let mut m = Rec::new();
    put(
        &mut m,
        "description",
        req(r, path, "description", issues, str_),
    );
    put(
        &mut m,
        "quantity",
        req(r, path, "quantity", issues, decimal_str),
    );
    put(&mut m, "unit", req(r, path, "unit", issues, str_));
    put(
        &mut m,
        "unit_price",
        req(r, path, "unit_price", issues, int),
    );
    put(
        &mut m,
        "vat_category",
        req(r, path, "vat_category", issues, one_of(&VAT_CATEGORIES)),
    );
    put(
        &mut m,
        "vat_rate",
        req(r, path, "vat_rate", issues, decimal_str),
    );
    Some(Value::Object(m))
}

fn service_period(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(raw, path, &["start", "end"], issues)?;
    let mut m = Rec::new();
    put(&mut m, "start", req(k, path, "start", issues, date));
    put(&mut m, "end", req(k, path, "end", issues, date));
    Some(Value::Object(m))
}

/// Fields shared by drafts and issued documents, plus the cross-field rules on kind.
fn doc_body(r: &Rec, issues: &mut Vec<Issue>) -> Rec {
    let kind = req(r, "", "kind", issues, one_of(&DOC_KINDS));
    let lines = req(
        r,
        "",
        "lines",
        issues,
        |x: &Value, p: &str, i: &mut Vec<Issue>| list(x, p, i, line),
    );
    if let Some(Value::Array(l)) = &lines
        && l.is_empty()
    {
        note(issues, "lines", "must not be empty");
    }
    let corrects = opt(r, "", "corrects", issues, str_);
    let valid_until = opt(r, "", "valid_until", issues, date);
    let kind_str = kind.as_ref().and_then(Value::as_str);
    if kind_str == Some("credit-note") && corrects.is_none() {
        note(
            issues,
            "corrects",
            "a credit-note needs the number of the invoice it corrects",
        );
    }
    if kind_str == Some("offer") && valid_until.is_none() {
        note(issues, "valid_until", "an offer needs a valid_until date");
    }
    let mut m = Rec::new();
    put(&mut m, "kind", kind);
    put(&mut m, "client", req(r, "", "client", issues, slug));
    put(&mut m, "project", opt(r, "", "project", issues, slug));
    put(&mut m, "currency", opt(r, "", "currency", issues, currency));
    put(
        &mut m,
        "language",
        opt(r, "", "language", issues, language()),
    );
    put(
        &mut m,
        "service_period",
        opt(r, "", "service_period", issues, service_period),
    );
    put(
        &mut m,
        "service_date",
        opt(r, "", "service_date", issues, date),
    );
    put(&mut m, "lines", lines);
    put(&mut m, "notes", opt(r, "", "notes", issues, opt_str));
    put(
        &mut m,
        "payment_terms_days",
        opt(r, "", "payment_terms_days", issues, non_neg_int),
    );
    put(&mut m, "valid_until", valid_until);
    put(&mut m, "from_offer", opt(r, "", "from_offer", issues, str_));
    put(&mut m, "supersedes", opt(r, "", "supersedes", issues, str_));
    put(&mut m, "corrects", corrects);
    put(
        &mut m,
        "buyer_reference",
        opt(r, "", "buyer_reference", issues, str_),
    );
    put(
        &mut m,
        "time_entries",
        opt(
            r,
            "",
            "time_entries",
            issues,
            |t: &Value, p: &str, i: &mut Vec<Issue>| list(t, p, i, ulid_field),
        ),
    );
    m
}

pub fn validate_draft(raw: &Value) -> Res<Draft> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Draft);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let id = req(r, "", "id", &mut issues, ulid_field);
    let mut m = Rec::new();
    put(&mut m, "id", id);
    m.extend(doc_body(r, &mut issues));
    put(
        &mut m,
        "from_retainer",
        opt(r, "", "from_retainer", &mut issues, date),
    );
    finish(issues, m)
}

fn party(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let r = obj(raw, path, &PARTY_KEYS, issues)?;
    let mut m = Rec::new();
    put(&mut m, "name", req(r, path, "name", issues, str_));
    put(&mut m, "address", req(r, path, "address", issues, address));
    put(&mut m, "vat_id", opt(r, path, "vat_id", issues, str_));
    put(
        &mut m,
        "tax_number",
        opt(r, path, "tax_number", issues, str_),
    );
    put(
        &mut m,
        "contact",
        opt(r, path, "contact", issues, contact_person),
    );
    put(
        &mut m,
        "electronic_address",
        opt(r, path, "electronic_address", issues, str_),
    );
    put(
        &mut m,
        "buyer_reference",
        opt(r, path, "buyer_reference", issues, str_),
    );
    put(
        &mut m,
        "leitweg_id",
        opt(r, path, "leitweg_id", issues, str_),
    );
    Some(Value::Object(m))
}

fn breakdown_row(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(
        raw,
        path,
        &["category", "rate", "taxable", "tax", "exemption_reason"],
        issues,
    )?;
    let mut m = Rec::new();
    put(
        &mut m,
        "category",
        req(k, path, "category", issues, one_of(&VAT_CATEGORIES)),
    );
    put(&mut m, "rate", req(k, path, "rate", issues, decimal_str));
    put(&mut m, "taxable", req(k, path, "taxable", issues, int));
    put(&mut m, "tax", req(k, path, "tax", issues, int));
    put(
        &mut m,
        "exemption_reason",
        opt(k, path, "exemption_reason", issues, str_),
    );
    Some(Value::Object(m))
}

fn totals(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let r = obj(raw, path, &["net", "vat", "gross", "breakdown"], issues)?;
    let net = req(r, path, "net", issues, int);
    let vat = req(r, path, "vat", issues, int);
    let gross = req(r, path, "gross", issues, int);
    if let (Some(n), Some(v), Some(g)) = (
        net.as_ref().and_then(safe_int),
        vat.as_ref().and_then(safe_int),
        gross.as_ref().and_then(safe_int),
    ) && g != n + v
    {
        note(
            issues,
            &at(path, "gross"),
            &format!("must equal net + vat ({})", n + v),
        );
    }
    let mut m = Rec::new();
    put(&mut m, "net", net);
    put(&mut m, "vat", vat);
    put(&mut m, "gross", gross);
    put(
        &mut m,
        "breakdown",
        req(
            r,
            path,
            "breakdown",
            issues,
            |b: &Value, p: &str, i: &mut Vec<Issue>| list(b, p, i, breakdown_row),
        ),
    );
    Some(Value::Object(m))
}

fn payment_means(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    let k = obj(
        raw,
        path,
        &["means_code", "iban", "bic", "reference"],
        issues,
    )?;
    let mut m = Rec::new();
    put(
        &mut m,
        "means_code",
        req(k, path, "means_code", issues, one_of(&["58"])),
    );
    put(&mut m, "iban", req(k, path, "iban", issues, iban));
    put(&mut m, "bic", opt(k, path, "bic", issues, str_));
    put(&mut m, "reference", req(k, path, "reference", issues, str_));
    Some(Value::Object(m))
}

/// 380 for an invoice, 381 for a credit note, `null` for an offer.
fn expected_type_code(kind: &str) -> Value {
    match kind {
        "invoice" => Value::from(380),
        "credit-note" => Value::from(381),
        _ => Value::Null,
    }
}

/// Checks shape and `gross == net + vat`; recomputing totals from the lines is `compute_totals`'
/// job.
pub fn validate_issued(raw: &Value) -> Res<Issued> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Issued);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let body = doc_body(r, &mut issues);
    let type_code = r.get("type_code").cloned();
    let allowed = matches!(&type_code, Some(Value::Null))
        || type_code
            .as_ref()
            .and_then(safe_int)
            .is_some_and(|n| n == 380 || n == 381);
    if !allowed {
        note(&mut issues, "type_code", "expected 380, 381 or null");
    } else if let Some(kind) = body.get("kind").and_then(Value::as_str)
        && type_code
            .as_ref()
            .is_some_and(|t| *t != expected_type_code(kind))
    {
        note(
            &mut issues,
            "type_code",
            "must be 380 for an invoice, 381 for a credit-note, null for an offer",
        );
    }
    let mut m = Rec::new();
    put(&mut m, "number", req(r, "", "number", &mut issues, str_));
    put(
        &mut m,
        "draft_id",
        req(r, "", "draft_id", &mut issues, ulid_field),
    );
    put(&mut m, "type_code", type_code);
    put(
        &mut m,
        "issue_date",
        req(r, "", "issue_date", &mut issues, date),
    );
    put(
        &mut m,
        "due_date",
        opt(r, "", "due_date", &mut issues, date),
    );
    put(
        &mut m,
        "jurisdiction",
        req(
            r,
            "",
            "jurisdiction",
            &mut issues,
            one_of(&["de", "generic"]),
        ),
    );
    m.extend(body);
    put(&mut m, "seller", req(r, "", "seller", &mut issues, party));
    put(&mut m, "buyer", req(r, "", "buyer", &mut issues, party));
    put(
        &mut m,
        "payment",
        opt(r, "", "payment", &mut issues, payment_means),
    );
    put(&mut m, "totals", req(r, "", "totals", &mut issues, totals));
    put(
        &mut m,
        "legal_notes",
        req(
            r,
            "",
            "legal_notes",
            &mut issues,
            |x: &Value, p: &str, i: &mut Vec<Issue>| list(x, p, i, str_),
        ),
    );
    put(
        &mut m,
        "retain_until",
        req(r, "", "retain_until", &mut issues, date),
    );
    finish(issues, m)
}

pub fn validate_time_entry(raw: &Value) -> Res<TimeEntry> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Time);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let minutes = req(r, "", "minutes", &mut issues, int);
    if let Some(n) = minutes.as_ref().and_then(safe_int)
        && !(1..=1440).contains(&n)
    {
        note(&mut issues, "minutes", "must be between 1 and 1440");
    }
    let mut m = Rec::new();
    put(&mut m, "id", req(r, "", "id", &mut issues, ulid_field));
    put(&mut m, "date", req(r, "", "date", &mut issues, date));
    put(&mut m, "minutes", minutes);
    put(&mut m, "client", req(r, "", "client", &mut issues, slug));
    put(&mut m, "project", opt(r, "", "project", &mut issues, slug));
    put(&mut m, "note", req(r, "", "note", &mut issues, str_));
    put(&mut m, "invoice", opt(r, "", "invoice", &mut issues, str_));
    finish(issues, m)
}

pub fn validate_timer(raw: &Value) -> Res<RunningTimer> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Timer);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let mut m = Rec::new();
    put(&mut m, "client", req(r, "", "client", &mut issues, slug));
    put(&mut m, "project", opt(r, "", "project", &mut issues, slug));
    put(
        &mut m,
        "started_at",
        req(r, "", "started_at", &mut issues, offset_datetime),
    );
    put(&mut m, "note", opt(r, "", "note", &mut issues, str_));
    finish(issues, m)
}

pub fn validate_payment(raw: &Value) -> Res<Payment> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Payment);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let mut m = Rec::new();
    put(&mut m, "id", req(r, "", "id", &mut issues, ulid_field));
    put(&mut m, "date", req(r, "", "date", &mut issues, date));
    put(&mut m, "invoice", req(r, "", "invoice", &mut issues, str_));
    put(&mut m, "amount", req(r, "", "amount", &mut issues, pos_int));
    put(&mut m, "method", opt(r, "", "method", &mut issues, str_));
    put(&mut m, "ref", opt(r, "", "ref", &mut issues, str_));
    finish(issues, m)
}

pub fn validate_event(raw: &Value) -> Res<DocEvent> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Event);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let mut m = Rec::new();
    put(&mut m, "id", req(r, "", "id", &mut issues, ulid_field));
    put(&mut m, "at", req(r, "", "at", &mut issues, datetime));
    put(&mut m, "doc", req(r, "", "doc", &mut issues, str_));
    put(
        &mut m,
        "type",
        req(r, "", "type", &mut issues, one_of(&EVENT_TYPES)),
    );
    put(&mut m, "note", opt(r, "", "note", &mut issues, str_));
    finish(issues, m)
}

pub fn validate_link(raw: &Value) -> Res<LinkRecord> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Link);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let mut m = Rec::new();
    put(&mut m, "id", req(r, "", "id", &mut issues, ulid_field));
    put(&mut m, "doc", req(r, "", "doc", &mut issues, str_));
    put(&mut m, "url", req(r, "", "url", &mut issues, str_));
    put(
        &mut m,
        "created",
        req(r, "", "created", &mut issues, datetime),
    );
    put(
        &mut m,
        "expires",
        opt(r, "", "expires", &mut issues, datetime),
    );
    put(
        &mut m,
        "revoked",
        opt(r, "", "revoked", &mut issues, datetime),
    );
    finish(issues, m)
}

pub fn validate_expense(raw: &Value) -> Res<Expense> {
    let mut issues = Vec::new();
    let known = key_order(RecordKind::Expense);
    let Some(r) = obj(raw, "", &known, &mut issues) else {
        return Err(issues);
    };
    let net = req(r, "", "net", &mut issues, int);
    let vat = req(r, "", "vat", &mut issues, int);
    let gross = req(r, "", "gross", &mut issues, int);
    if let (Some(n), Some(v), Some(g)) = (
        net.as_ref().and_then(safe_int),
        vat.as_ref().and_then(safe_int),
        gross.as_ref().and_then(safe_int),
    ) && g != n + v
    {
        note(
            &mut issues,
            "gross",
            &format!("must equal net + vat ({})", n + v),
        );
    }
    let mut m = Rec::new();
    put(&mut m, "id", req(r, "", "id", &mut issues, ulid_field));
    put(&mut m, "date", req(r, "", "date", &mut issues, date));
    put(
        &mut m,
        "supplier",
        req(r, "", "supplier", &mut issues, str_),
    );
    put(
        &mut m,
        "description",
        req(r, "", "description", &mut issues, str_),
    );
    put(
        &mut m,
        "category",
        req(r, "", "category", &mut issues, str_),
    );
    put(&mut m, "net", net);
    put(&mut m, "vat", vat);
    put(&mut m, "gross", gross);
    put(
        &mut m,
        "vat_rate",
        req(r, "", "vat_rate", &mut issues, decimal_str),
    );
    put(&mut m, "client", opt(r, "", "client", &mut issues, slug));
    put(&mut m, "project", opt(r, "", "project", &mut issues, slug));
    let id = r.get("id").cloned().unwrap_or(Value::Null);
    put(
        &mut m,
        "receipt",
        opt(
            r,
            "",
            "receipt",
            &mut issues,
            attachment_name(id, &RECEIPT_EXTENSIONS, "expense"),
        ),
    );
    finish(issues, m)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::formats::business::jsonl::parse_jsonl;
    use crate::formats::business::paths::{BusinessPath, classify_business_path};
    use crate::formats::business::repo::fixture::fixture_repo;
    use crate::formats::business::yaml::parse_yaml;

    use super::*;

    const B: &str = ".kh/business";

    fn files() -> std::collections::BTreeMap<String, String> {
        fixture_repo()
    }

    fn yaml(rel: &str) -> Value {
        let text = files()
            .remove(&format!("{B}/{rel}"))
            .unwrap_or_else(|| panic!("{rel}"));
        parse_yaml(&text).unwrap_or_else(|e| panic!("{rel}: {}", e[0].message))
    }

    fn jsonl(rel: &str) -> Value {
        let text = files()
            .remove(&format!("{B}/{rel}"))
            .unwrap_or_else(|| panic!("{rel}"));
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    }

    /// `base` with `edits` set (a `null` edit removes the key).
    fn with(base: &Value, edits: &[(&str, Value)]) -> Value {
        let mut v = base.clone();
        for (k, e) in edits {
            if e.is_null() && *k != "type_code" {
                v.as_object_mut().unwrap().remove(*k);
            } else {
                v[*k] = e.clone();
            }
        }
        v
    }

    fn profile() -> Value {
        yaml("business.yaml")
    }
    fn client() -> Value {
        yaml("clients/acme-gmbh/client.yaml")
    }
    fn project() -> Value {
        yaml("clients/acme-gmbh/projects/website.yaml")
    }
    fn contract() -> Value {
        yaml("clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.yaml")
    }
    fn draft() -> Value {
        yaml("drafts/01M5KA3Q00W16BGNTZ49EKRX27.yaml")
    }
    fn invoice() -> Value {
        yaml("invoices/2026/RE-2026-0001.yaml")
    }
    fn offer() -> Value {
        yaml("offers/2026/AN-2026-001.yaml")
    }
    fn expense() -> Value {
        yaml("expenses/2026/01M55FJ500NTZ49EKRX27CHPV0.yaml")
    }
    fn time() -> Value {
        jsonl("time/2026-10.jsonl")
    }
    fn event() -> Value {
        jsonl("events.jsonl")
    }

    fn issues<T>(r: Res<T>) -> Vec<Issue> {
        r.err().unwrap_or_default()
    }

    fn paths<T>(r: Res<T>) -> Vec<String> {
        issues(r).into_iter().map(|i| i.path).collect()
    }

    #[test]
    fn the_fixture_records_validate() {
        assert_eq!(issues(validate_profile(&profile())), []);
        assert_eq!(issues(validate_client(&client(), "acme-gmbh")), []);
        assert_eq!(
            issues(validate_project(&project(), "website", "acme-gmbh")),
            []
        );
        assert_eq!(issues(validate_contract(&contract())), []);
        assert_eq!(issues(validate_draft(&draft())), []);
        assert_eq!(issues(validate_issued(&invoice())), []);
        assert_eq!(issues(validate_issued(&offer())), []);
        assert_eq!(issues(validate_time_entry(&time())), []);
        assert_eq!(issues(validate_payment(&jsonl("payments/2026.jsonl"))), []);
        assert_eq!(issues(validate_event(&event())), []);
        assert_eq!(issues(validate_link(&jsonl("links.jsonl"))), []);
        assert_eq!(issues(validate_expense(&expense())), []);
    }

    #[test]
    fn every_jsonl_line_in_the_fixture_validates_through_parse_jsonl() {
        let text = files().remove(&format!("{B}/time/2026-10.jsonl")).unwrap();
        let (entries, found) = parse_jsonl(&text, validate_time_entry);
        assert_eq!(found, []);
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn keeps_the_client_slug_from_the_folder_and_defaults_contacts() {
        let c =
            validate_client(&with(&client(), &[("contacts", Value::Null)]), "acme-gmbh").unwrap();
        assert_eq!(c.slug, "acme-gmbh");
        assert!(c.contacts.is_empty());
    }

    #[test]
    fn typed_records_carry_the_values() {
        let i = validate_issued(&invoice()).unwrap();
        assert_eq!(
            (i.number.as_str(), i.type_code, i.totals.gross),
            ("RE-2026-0001", Some(380), 84788)
        );
        assert_eq!(i.lines[0].quantity, "7.5");
        assert_eq!(validate_issued(&offer()).unwrap().type_code, None);
        let t = validate_time_entry(&time()).unwrap();
        assert_eq!((t.minutes, t.project.as_deref()), (450, Some("website")));
    }

    fn line() -> Value {
        draft()["lines"][0].clone()
    }

    #[test]
    fn asks_to_quote_an_unquoted_vat_rate_and_quantity() {
        for (key, value) in [("vat_rate", json!(19)), ("quantity", json!(7.5))] {
            let bad = with(
                &draft(),
                &[("lines", json!([with(&line(), &[(key, value)])]))],
            );
            let found = issues(validate_draft(&bad));
            assert_eq!(found.len(), 1, "{key}");
            assert_eq!(found[0].path, format!("lines[0].{key}"));
            assert!(
                found[0].message.contains("quote it"),
                "{}",
                found[0].message
            );
        }
    }

    #[test]
    fn requires_corrects_on_a_credit_note_and_valid_until_on_an_offer() {
        let credit = with(&draft(), &[("kind", json!("credit-note"))]);
        assert_eq!(paths(validate_draft(&credit)), ["corrects"]);
        let fixed = with(&credit, &[("corrects", json!("RE-2026-0001"))]);
        assert!(validate_draft(&fixed).is_ok());
        assert_eq!(
            paths(validate_draft(&with(&draft(), &[("kind", json!("offer"))]))),
            ["valid_until"]
        );
    }

    #[test]
    fn rejects_empty_lines_unknown_keys_and_a_bad_slug_from_the_folder() {
        assert_eq!(
            paths(validate_draft(&with(&draft(), &[("lines", json!([]))]))),
            ["lines"]
        );
        let c = validate_client(&with(&client(), &[("colour", json!("red"))]), "acme-gmbh");
        assert_eq!(issues(c)[0].message, "unknown key \"colour\"");
        let nested = with(
            &draft(),
            &[("lines", json!([with(&line(), &[("discount", json!(1))])]))],
        );
        assert_eq!(paths(validate_draft(&nested)), ["lines[0].discount"]);
        assert!(validate_client(&client(), "Acme").is_err());
    }

    #[test]
    fn rejects_a_project_whose_client_key_disagrees_with_its_folder() {
        assert_eq!(
            paths(validate_project(&project(), "website", "other-gmbh")),
            ["client"]
        );
    }

    #[test]
    fn bounds_minutes_to_1_to_1440() {
        let ok = |m: i64| validate_time_entry(&with(&time(), &[("minutes", json!(m))])).is_ok();
        assert!(!ok(0));
        assert!(!ok(1441));
        assert!(ok(1440));
        assert!(ok(1));
    }

    #[test]
    fn requires_gross_to_equal_net_plus_vat_on_expenses() {
        assert_eq!(
            paths(validate_expense(&with(
                &expense(),
                &[("gross", json!(1191))]
            ))),
            ["gross"]
        );
    }

    #[test]
    fn takes_a_receipt_only_as_id_ext_of_an_allowed_lower_case_type() {
        let e = expense();
        let id = e["id"].as_str().unwrap().to_string();
        for receipt in [
            format!("{id}.pdf"),
            format!("{id}.jpeg"),
            format!("{id}.heic"),
        ] {
            assert!(
                validate_expense(&with(&e, &[("receipt", json!(receipt))])).is_ok(),
                "{receipt}"
            );
        }
        for receipt in [
            "scan.pdf".to_string(),
            format!("{id}.PDF"),
            format!("{id}.exe"),
            id.clone(),
            format!("x/{id}.pdf"),
        ] {
            let found = issues(validate_expense(&with(&e, &[("receipt", json!(receipt))])));
            assert_eq!(found.len(), 1, "{receipt}");
            assert_eq!(found[0].path, "receipt");
            assert!(
                found[0]
                    .message
                    .contains("rename the file to match the expense id"),
                "{}",
                found[0].message
            );
        }
    }

    #[test]
    fn takes_a_contract_file_only_as_id_pdf() {
        let c = contract();
        let id = c["id"].as_str().unwrap().to_string();
        assert!(validate_contract(&with(&c, &[("file", json!(format!("{id}.pdf")))])).is_ok());
        for file in [
            "nda.pdf".to_string(),
            format!("{id}.docx"),
            format!("{id}.PDF"),
        ] {
            let found = issues(validate_contract(&with(&c, &[("file", json!(file))])));
            assert_eq!(found.len(), 1, "{file}");
            assert_eq!(found[0].path, "file");
            assert!(
                found[0]
                    .message
                    .contains("rename the file to match the contract id")
            );
        }
    }

    #[test]
    fn takes_from_retainer_on_a_draft_but_not_on_an_issued_document() {
        assert!(validate_draft(&with(&draft(), &[("from_retainer", json!("2026-12-01"))])).is_ok());
        assert!(validate_draft(&with(&draft(), &[("from_retainer", json!("soon"))])).is_err());
        let found = issues(validate_issued(&with(
            &invoice(),
            &[("from_retainer", json!("2026-12-01"))],
        )));
        assert_eq!(found[0].message, "unknown key \"from_retainer\"");
    }

    #[test]
    fn requires_gross_to_equal_net_plus_vat_in_issued_totals_but_does_not_recompute() {
        let totals = invoice()["totals"].clone();
        let bad = with(
            &invoice(),
            &[("totals", with(&totals, &[("gross", json!(1))]))],
        );
        assert_eq!(paths(validate_issued(&bad)), ["totals.gross"]);
        // Consistent but wrong for the lines: still shape-valid.
        let wrong = with(
            &totals,
            &[("net", json!(1)), ("vat", json!(1)), ("gross", json!(2))],
        );
        assert!(validate_issued(&with(&invoice(), &[("totals", wrong)])).is_ok());
    }

    #[test]
    fn ties_type_code_to_the_document_kind() {
        assert!(validate_issued(&with(&invoice(), &[("type_code", Value::Null)])).is_err());
        assert!(validate_issued(&with(&offer(), &[("type_code", json!(380))])).is_err());
        assert_eq!(
            paths(validate_issued(&with(
                &invoice(),
                &[("type_code", json!(381))]
            ))),
            ["type_code"]
        );
        let credit = with(
            &invoice(),
            &[
                ("kind", json!("credit-note")),
                ("corrects", json!("RE-2026-0001")),
            ],
        );
        assert_eq!(
            paths(validate_issued(&with(
                &credit,
                &[("type_code", json!(380))]
            ))),
            ["type_code"]
        );
        assert_eq!(
            paths(validate_issued(&with(
                &credit,
                &[("type_code", json!(381))]
            ))),
            Vec::<String>::new()
        );
    }

    #[test]
    fn rejects_a_non_ulid_id_a_bad_datetime_and_non_mappings() {
        assert!(validate_time_entry(&with(&time(), &[("id", json!("nope"))])).is_err());
        assert!(validate_event(&with(&event(), &[("at", json!("2026-10-26"))])).is_err());
        assert!(validate_profile(&json!("x")).is_err());
        assert!(validate_draft(&Value::Null).is_err());
    }

    #[test]
    fn timer_needs_an_offset_datetime() {
        let ok = |s: &str| validate_timer(&json!({"client": "acme-gmbh", "started_at": s})).is_ok();
        assert!(ok("2026-11-02T09:00:00+01:00"));
        assert!(ok("2026-11-02T08:00:00.000Z"));
        assert!(ok("2026-11-02T08:00Z"));
        for bad in [
            "2026-11-02T09:00:00",
            "2026-13-02T09:00:00Z",
            "2026-11-02T25:00:00Z",
            "2026-02-30T09:00:00Z",
            "soon",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    type Validator = fn(&Value) -> Vec<Issue>;

    fn validator(kind: RecordKind) -> Validator {
        match kind {
            RecordKind::Profile => |r| issues(validate_profile(r)),
            RecordKind::Client => |r| issues(validate_client(r, "acme-gmbh")),
            RecordKind::Project => |r| issues(validate_project(r, "website", "acme-gmbh")),
            RecordKind::Contract => |r| issues(validate_contract(r)),
            RecordKind::Draft => |r| issues(validate_draft(r)),
            RecordKind::Issued => |r| issues(validate_issued(r)),
            RecordKind::Time => |r| issues(validate_time_entry(r)),
            RecordKind::Timer => |r| issues(validate_timer(r)),
            RecordKind::Payment => |r| issues(validate_payment(r)),
            RecordKind::Event => |r| issues(validate_event(r)),
            RecordKind::Link => |r| issues(validate_link(r)),
            RecordKind::Expense => |r| issues(validate_expense(r)),
        }
    }

    fn unknown_keys(kind: RecordKind, keys: &[&str]) -> Vec<String> {
        let raw = Value::Object(keys.iter().map(|k| (k.to_string(), json!("x"))).collect());
        validator(kind)(&raw)
            .into_iter()
            .filter(|i| i.message.starts_with("unknown key"))
            .map(|i| i.message)
            .collect()
    }

    #[test]
    fn each_validator_accepts_exactly_its_key_order() {
        for kind in RecordKind::ALL {
            assert_eq!(
                unknown_keys(kind, &key_order(kind)),
                Vec::<String>::new(),
                "{kind:?}"
            );
            assert_eq!(
                unknown_keys(kind, &["zzz"]),
                ["unknown key \"zzz\""],
                "{kind:?}"
            );
        }
    }

    #[test]
    fn every_fixture_key_is_in_its_key_order() {
        let timer =
            json!({"client": "acme-gmbh", "started_at": "2026-11-02T09:00:00+01:00", "note": "x"});
        let records = [
            (RecordKind::Profile, vec![profile()]),
            (RecordKind::Client, vec![client()]),
            (RecordKind::Project, vec![project()]),
            (RecordKind::Contract, vec![contract()]),
            (RecordKind::Draft, vec![draft()]),
            (RecordKind::Issued, vec![invoice(), offer()]),
            (RecordKind::Time, vec![time()]),
            (RecordKind::Timer, vec![timer]),
            (RecordKind::Payment, vec![jsonl("payments/2026.jsonl")]),
            (RecordKind::Event, vec![event()]),
            (RecordKind::Link, vec![jsonl("links.jsonl")]),
            (RecordKind::Expense, vec![expense()]),
        ];
        for (kind, recs) in records {
            let order = key_order(kind);
            for rec in recs {
                for key in rec.as_object().unwrap().keys() {
                    assert!(order.contains(&key.as_str()), "{kind:?}: {key}");
                }
            }
        }
    }

    #[test]
    fn classifies_every_fixture_file_and_validates_each_by_kind() {
        let files = files();
        assert_eq!(files.len(), 12);
        for (path, text) in &files {
            let c = classify_business_path(path);
            assert_ne!(c, BusinessPath::Unknown, "{path}");
            let found: Vec<Issue> = match &c {
                BusinessPath::Profile => issues(validate_profile(&parse_yaml(text).unwrap())),
                BusinessPath::Client { client } => {
                    issues(validate_client(&parse_yaml(text).unwrap(), client))
                }
                BusinessPath::Project { client, project } => issues(validate_project(
                    &parse_yaml(text).unwrap(),
                    project,
                    client,
                )),
                BusinessPath::Contract { .. } => {
                    issues(validate_contract(&parse_yaml(text).unwrap()))
                }
                BusinessPath::Draft { .. } => issues(validate_draft(&parse_yaml(text).unwrap())),
                BusinessPath::Issued { .. } => issues(validate_issued(&parse_yaml(text).unwrap())),
                BusinessPath::Expense { .. } => {
                    issues(validate_expense(&parse_yaml(text).unwrap()))
                }
                BusinessPath::Time { .. } => parse_jsonl(text, validate_time_entry).1,
                BusinessPath::Payments { .. } => parse_jsonl(text, validate_payment).1,
                BusinessPath::Events => parse_jsonl(text, validate_event).1,
                BusinessPath::Links => parse_jsonl(text, validate_link).1,
                other => panic!("fixture file of unexpected kind: {path}: {other:?}"),
            };
            assert_eq!(found, [], "{path}");
        }
    }

    #[test]
    fn ties_the_invoice_to_a_draft_that_no_longer_exists_and_to_the_billed_time() {
        let draft_id = invoice()["draft_id"].as_str().unwrap().to_string();
        assert!(
            !files()
                .keys()
                .any(|p| p.ends_with(&format!("{draft_id}.yaml")))
        );
        assert_eq!(time()["minutes"], 450);
    }

    #[test]
    fn rejects_numbering_patterns_that_cannot_give_unique_numbers() {
        let make =
            |numbering: Value| validate_profile(&with(&profile(), &[("numbering", numbering)]));
        assert!(make(json!({"invoice": "RE-{yyyy}-{nnnn}", "offer": "AN-{yyyy}-{nnn}"})).is_ok());
        assert_eq!(
            paths(make(json!({"invoice": "RE-{nnnn}", "offer": "AN-{yyyy}"}))),
            ["numbering.invoice", "numbering.offer"]
        );
        for invoice in ["RE.{yyyy}.{nnnn}", "RE {yyyy} {nnnn}", "{yyyy}/{nnnn}"] {
            assert_eq!(
                paths(make(json!({ "invoice": invoice }))),
                ["numbering.invoice"],
                "{invoice}"
            );
        }
    }
}
