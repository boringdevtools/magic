//! Record shapes as they appear in files (REF formats/business/records.ts): snake_case keys,
//! money in integer minor units, decimals as strings. Closed-set fields (stage, status, kind,
//! VAT category, ...) are `String`s the validators already restrict; the typed form is read
//! from a validated `serde_json::Value`.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md). `Party`, `Totals`, `Issued` and friends are
//! ported because `repo.rs` loads and cross-checks issued documents.

use serde::{Deserialize, Serialize};

pub const LETTERHEADS: [&str; 3] = ["din5008-a", "din5008-b", "minimal"];
pub const PAPERS: [&str; 2] = ["A4", "Letter"];
pub const PRINT_FONTS: [&str; 3] = ["Inter", "Source Serif 4", "IBM Plex Sans"];
pub const PRINT_KEYS: [&str; 7] = [
    "letterhead",
    "paper",
    "accent",
    "font",
    "website",
    "logo",
    "bank_name",
];
pub const CLIENT_STAGES: [&str; 6] = ["lead", "contacted", "offer-sent", "active", "past", "lost"];
pub const VAT_CATEGORIES: [&str; 6] = ["S", "Z", "E", "AE", "K", "O"];
pub const DOC_KINDS: [&str; 3] = ["invoice", "credit-note", "offer"];
pub const EVENT_TYPES: [&str; 4] = ["sent", "accepted", "declined", "downloaded"];

pub const ADDRESS_KEYS: [&str; 4] = ["street", "postcode", "city", "country"];
pub const LINE_KEYS: [&str; 6] = [
    "description",
    "quantity",
    "unit",
    "unit_price",
    "vat_category",
    "vat_rate",
];
pub const DRAFT_BODY_KEYS: [&str; 16] = [
    "kind",
    "client",
    "project",
    "currency",
    "language",
    "service_period",
    "service_date",
    "lines",
    "notes",
    "payment_terms_days",
    "valid_until",
    "from_offer",
    "supersedes",
    "corrects",
    "buyer_reference",
    "time_entries",
];
pub const PARTY_KEYS: [&str; 8] = [
    "name",
    "address",
    "vat_id",
    "tax_number",
    "contact",
    "electronic_address",
    "buyer_reference",
    "leitweg_id",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    Profile,
    Client,
    Project,
    Contract,
    Draft,
    Issued,
    Time,
    Timer,
    Payment,
    Event,
    Link,
    Expense,
}

impl RecordKind {
    pub const ALL: [RecordKind; 12] = [
        Self::Profile,
        Self::Client,
        Self::Project,
        Self::Contract,
        Self::Draft,
        Self::Issued,
        Self::Time,
        Self::Timer,
        Self::Payment,
        Self::Event,
        Self::Link,
        Self::Expense,
    ];
}

/// Top-level key order for every writer (`KEY_ORDER` in TS). Nested key sets are the `*_KEYS`
/// lists.
pub fn key_order(kind: RecordKind) -> Vec<&'static str> {
    match kind {
        RecordKind::Profile => vec![
            "name",
            "address",
            "vat_id",
            "tax_number",
            "contact",
            "bank",
            "jurisdiction",
            "vat_regime",
            "vat_basis",
            "currency",
            "language",
            "payment_terms_days",
            "default_vat_rate",
            "electronic_address",
            "numbering",
            "print",
        ],
        RecordKind::Client => vec![
            "name",
            "address",
            "vat_id",
            "buyer_reference",
            "leitweg_id",
            "electronic_address",
            "contacts",
            "payment_terms_days",
            "language",
            "currency",
            "stage",
            "tags",
        ],
        RecordKind::Project => vec![
            "client",
            "name",
            "status",
            "rate",
            "fixed_price",
            "budget_minutes",
            "budget_amount",
            "retainer",
        ],
        RecordKind::Contract => vec![
            "id",
            "client",
            "kind",
            "title",
            "start",
            "end",
            "notice_period_days",
            "renewal_date",
            "file",
        ],
        RecordKind::Draft => ["id"]
            .into_iter()
            .chain(DRAFT_BODY_KEYS)
            .chain(["from_retainer"])
            .collect(),
        RecordKind::Issued => [
            "number",
            "draft_id",
            "type_code",
            "issue_date",
            "due_date",
            "jurisdiction",
        ]
        .into_iter()
        .chain(DRAFT_BODY_KEYS)
        .chain([
            "seller",
            "buyer",
            "payment",
            "totals",
            "legal_notes",
            "retain_until",
        ])
        .collect(),
        RecordKind::Time => vec![
            "id", "date", "minutes", "client", "project", "note", "invoice",
        ],
        RecordKind::Timer => vec!["client", "project", "started_at", "note"],
        RecordKind::Payment => vec!["id", "date", "invoice", "amount", "method", "ref"],
        RecordKind::Event => vec!["id", "at", "doc", "type", "note"],
        RecordKind::Link => vec!["id", "doc", "url", "created", "expires", "revoked"],
        RecordKind::Expense => vec![
            "id",
            "date",
            "supplier",
            "description",
            "category",
            "net",
            "vat",
            "gross",
            "vat_rate",
            "client",
            "project",
            "receipt",
        ],
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Address {
    pub street: String,
    pub postcode: String,
    pub city: String,
    pub country: String,
}

/// How printed documents look; everything else on the letterhead comes from the profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrintSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letterhead: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileContact {
    pub name: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bank {
    pub iban: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_holder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Numbering {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusinessProfile {
    pub name: String,
    pub address: Address,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_number: Option<String>,
    pub contact: ProfileContact,
    pub bank: Bank,
    pub jurisdiction: String,
    pub vat_regime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vat_basis: Option<String>,
    pub currency: String,
    pub language: String,
    pub payment_terms_days: i64,
    pub default_vat_rate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electronic_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numbering: Option<Numbering>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print: Option<PrintSettings>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientContact {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Client {
    pub slug: String,
    pub name: String,
    pub address: Address,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buyer_reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leitweg_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electronic_address: Option<String>,
    #[serde(default)]
    pub contacts: Vec<ClientContact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment_terms_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    pub stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rate {
    #[serde(rename = "per")]
    pub per_: String,
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Retainer {
    pub amount: i64,
    pub interval: String,
    pub next_date: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub slug: String,
    pub client: String,
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<Rate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_price: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_amount: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retainer: Option<Retainer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contract {
    pub id: String,
    pub client: String,
    pub kind: String,
    pub title: String,
    pub start: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_period_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewal_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub description: String,
    pub quantity: String,
    pub unit: String,
    pub unit_price: i64,
    pub vat_category: String,
    pub vat_rate: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServicePeriod {
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    pub kind: String,
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_period: Option<ServicePeriod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_date: Option<String>,
    pub lines: Vec<Line>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment_terms_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_offer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrects: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buyer_reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_entries: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_retainer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Party {
    pub name: String,
    pub address: Address,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<Person>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electronic_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buyer_reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leitweg_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BreakdownRow {
    pub category: String,
    pub rate: String,
    pub taxable: i64,
    pub tax: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exemption_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub net: i64,
    pub vat: i64,
    pub gross: i64,
    pub breakdown: Vec<BreakdownRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssuedPayment {
    pub means_code: String,
    pub iban: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bic: Option<String>,
    pub reference: String,
}

/// An issued invoice, credit note or offer: the draft body plus what freezing it added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issued {
    pub number: String,
    pub draft_id: String,
    /// 380, 381 or `null` (offers have no EN 16931 type code).
    pub type_code: Option<i64>,
    pub issue_date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    pub jurisdiction: String,
    pub kind: String,
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_period: Option<ServicePeriod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_date: Option<String>,
    pub lines: Vec<Line>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment_terms_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_offer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrects: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buyer_reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_entries: Option<Vec<String>>,
    pub seller: Party,
    pub buyer: Party,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment: Option<IssuedPayment>,
    pub totals: Totals,
    pub legal_notes: Vec<String>,
    pub retain_until: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeEntry {
    pub id: String,
    pub date: String,
    pub minutes: i64,
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice: Option<String>,
}

/// The one running timer (`time/running.yaml`); stopping turns it into a `TimeEntry`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunningTimer {
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Payment {
    pub id: String,
    pub date: String,
    pub invoice: String,
    pub amount: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "ref")]
    pub ref_: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocEvent {
    pub id: String,
    pub at: String,
    pub doc: String,
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkRecord {
    pub id: String,
    pub doc: String,
    pub url: String,
    pub created: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Expense {
    pub id: String,
    pub date: String,
    pub supplier: String,
    pub description: String,
    pub category: String,
    pub net: i64,
    pub vat: i64,
    pub gross: i64,
    pub vat_rate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_orders_have_no_duplicates() {
        for kind in RecordKind::ALL {
            let keys = key_order(kind);
            let mut sorted = keys.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), keys.len(), "{kind:?}");
        }
    }

    #[test]
    fn draft_and_issued_orders_wrap_the_body_keys() {
        let draft = key_order(RecordKind::Draft);
        assert_eq!(draft[0], "id");
        assert_eq!(draft[draft.len() - 1], "from_retainer");
        assert_eq!(&draft[1..17], DRAFT_BODY_KEYS);
        let issued = key_order(RecordKind::Issued);
        assert_eq!(&issued[..3], ["number", "draft_id", "type_code"]);
        assert_eq!(issued[issued.len() - 1], "retain_until");
        assert_eq!(issued.len(), 6 + 16 + 6);
    }

    #[test]
    fn closed_sets_match_the_ts_constants() {
        assert_eq!(VAT_CATEGORIES.len(), 6);
        assert_eq!(DOC_KINDS, ["invoice", "credit-note", "offer"]);
        assert_eq!(PRINT_KEYS.len(), 7);
    }
}
