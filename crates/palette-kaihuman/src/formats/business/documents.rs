//! Printable documents (REF formats/business/documents.ts): `documents/<slug>.md` = YAML
//! frontmatter + Markdown body, merged with the company data from `business.yaml`.
//! Ported: `DOCUMENT_TEMPLATES`, `parse_document_file`, `company_from_profile`,
//! `party_from_client`, `resolve_document`, `resolve_repo_path`, `set_profile_print`.
//!
//! Owner: kh D2. Deviations: `Data` is a `serde_json::Map` (key order is not JS insertion
//! order); `set_profile_print` edits the text of the top-level `print:` block directly (the TS
//! uses the `yaml` package's comment-preserving document), new content is written by
//! `stringify_yaml`; YAML error messages are yaml-rust2's.

use regex::Regex;
use serde_json::{Map, Value, json};

use super::paths::DOCUMENTS_DIR;
use super::records::{BusinessProfile, Client, PRINT_KEYS, PrintSettings};
use super::validate_kit::{Issue, Res};
use super::yaml::{parse_yaml, stringify_yaml};

/// Built-in templates; documents never name a file, so no user code runs.
pub const DOCUMENT_TEMPLATES: [&str; 3] = ["offer", "invoice", "offer-whole-product"];

pub type Data = Map<String, Value>;

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDocument {
    pub data: Data,
    pub body: String,
}

/// Splits `---` frontmatter from the body. Line numbers of YAML issues count from the file's top.
pub fn parse_document_file(text: &str) -> Res<ParsedDocument> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?s)^---[ \t]*\r?\n(.*?)\r?\n---[ \t]*(?:\r?\n|$)").expect("static regex")
    });
    let src = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(m) = re.captures(src) else {
        return Err(vec![Issue::new(
            "",
            "the file must start with --- frontmatter --- and a body",
        )]);
    };
    let whole = m.get(0).map_or(0, |w| w.end());
    let front = m.get(1).map_or("", |g| g.as_str());
    let data = parse_yaml(front).map_err(|issues| {
        issues
            .into_iter()
            .map(|mut i| {
                i.line = i.line.map(|l| l + 1);
                i
            })
            .collect::<Vec<_>>()
    })?;
    match data {
        Value::Object(data) => Ok(ParsedDocument {
            data,
            body: src[whole..].to_string(),
        }),
        _ => Err(vec![Issue::new("", "the frontmatter must be a mapping")]),
    }
}

fn nonempty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

fn address_lines(street: &str, postcode: &str, city: &str) -> Value {
    json!([street, format!("{postcode} {city}")])
}

/// IBAN in groups of four, as printed.
fn spaced_iban(iban: &str) -> String {
    let chars: Vec<char> = iban.chars().collect();
    chars
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The company part of every document (narro's `company.yaml`) from the business profile.
pub fn company_from_profile(p: &BusinessProfile) -> Data {
    let empty = PrintSettings {
        letterhead: None,
        paper: None,
        accent: None,
        font: None,
        website: None,
        logo: None,
        bank_name: None,
    };
    let print = p.print.as_ref().unwrap_or(&empty);
    let mut theme = Map::new();
    if let Some(a) = nonempty(&print.accent) {
        theme.insert("accent".into(), json!(a));
    }
    if let Some(f) = nonempty(&print.font) {
        theme.insert("font".into(), json!(f));
    }
    let mut out = Map::new();
    out.insert(
        "locale".into(),
        json!(format!("{}-{}", p.language, p.address.country)),
    );
    out.insert("currency".into(), json!(p.currency));
    if let Some(v) = nonempty(&print.paper) {
        out.insert("paper".into(), json!(v));
    }
    if let Some(v) = nonempty(&print.letterhead) {
        out.insert("letterhead".into(), json!(v));
    }
    if p.vat_regime == "small-business" {
        out.insert("smallBusiness".into(), json!(true));
    }
    let mut sender = Map::new();
    sender.insert("name".into(), json!(p.name));
    sender.insert(
        "address".into(),
        address_lines(&p.address.street, &p.address.postcode, &p.address.city),
    );
    sender.insert("country".into(), json!(p.address.country));
    sender.insert("email".into(), json!(p.contact.email));
    if let Some(v) = nonempty(&p.contact.phone) {
        sender.insert("phone".into(), json!(v));
    }
    if let Some(v) = nonempty(&print.website) {
        sender.insert("website".into(), json!(v));
    }
    if let Some(v) = nonempty(&p.vat_id) {
        sender.insert("vatId".into(), json!(v));
    }
    if let Some(v) = nonempty(&p.tax_number) {
        sender.insert("taxNumber".into(), json!(v));
    }
    out.insert("sender".into(), Value::Object(sender));
    let mut bank = Map::new();
    if let Some(v) = nonempty(&print.bank_name) {
        bank.insert("name".into(), json!(v));
    }
    bank.insert("iban".into(), json!(spaced_iban(&p.bank.iban)));
    if let Some(v) = nonempty(&p.bank.bic) {
        bank.insert("bic".into(), json!(v));
    }
    out.insert("bank".into(), Value::Object(bank));
    if !theme.is_empty() {
        out.insert("theme".into(), Value::Object(theme));
    }
    out
}

/// A client record as narro's recipient (`client:` mapping). The first contact is addressed.
pub fn party_from_client(c: &Client) -> Data {
    let mut out = Map::new();
    out.insert("name".into(), json!(c.name));
    if let Some(first) = c.contacts.first().filter(|k| !k.name.is_empty()) {
        out.insert("contact".into(), json!(first.name));
    }
    out.insert(
        "address".into(),
        address_lines(&c.address.street, &c.address.postcode, &c.address.city),
    );
    out.insert("country".into(), json!(c.address.country));
    if let Some(v) = nonempty(&c.vat_id) {
        out.insert("vatId".into(), json!(v));
    }
    out
}

/// Deep merge as narro's `extends:`: mappings merge, everything else (lists too) is replaced.
fn merge(base: &Data, over: &Data) -> Data {
    let mut out = base.clone();
    for (k, v) in over {
        let merged = match (out.get(k), v) {
            (Some(Value::Object(b)), Value::Object(o)) => Value::Object(merge(b, o)),
            _ => v.clone(),
        };
        out.insert(k.clone(), merged);
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedDocument {
    pub template: &'static str,
    /// Company merged under the document; `client` resolved. What the template validates.
    pub data: Data,
    pub body: String,
}

/// Resolves `template` and `client` (a slug from `clients/`, or an inline mapping) and merges
/// the document over the company.
pub fn resolve_document(
    doc: &ParsedDocument,
    profile: &BusinessProfile,
    clients: &[Client],
) -> Res<ResolvedDocument> {
    let mut issues = Vec::new();
    let mut rest = doc.data.clone();
    let raw_template = rest.remove("template");
    let raw_client = rest.remove("client");
    let template = match &raw_template {
        None => Some("offer"),
        Some(Value::String(s)) => DOCUMENT_TEMPLATES.iter().copied().find(|t| t == s),
        Some(_) => None,
    };
    if template.is_none() {
        issues.push(Issue::new(
            "template",
            format!(
                "template: expected one of {}",
                DOCUMENT_TEMPLATES.join(", ")
            ),
        ));
    }
    let mut client = raw_client.clone();
    match &raw_client {
        Some(Value::String(slug)) => match clients.iter().find(|c| c.slug == *slug) {
            Some(found) => client = Some(Value::Object(party_from_client(found))),
            None => issues.push(Issue::new(
                "client",
                format!(
                    "client: no client \"{slug}\" in clients/ (use its slug or an inline mapping)"
                ),
            )),
        },
        None => issues.push(Issue::new(
            "client",
            "client: required (a client slug or a mapping)",
        )),
        Some(_) => {}
    }
    let Some(template) = template.filter(|_| issues.is_empty()) else {
        return Err(issues);
    };
    if let Some(c) = client {
        rest.insert("client".into(), c);
    }
    Ok(ResolvedDocument {
        template,
        data: merge(&company_from_profile(profile), &rest),
        body: doc.body.clone(),
    })
}

/// `decodeURI`: `%XX` escapes except reserved characters; `None` when malformed (JS throws).
fn decode_uri(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'%' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let hex = s.get(i + 1..i + 3)?;
        let byte = u8::from_str_radix(hex, 16).ok()?;
        if byte < 0x80 && b";/?:@&=+$,#".contains(&byte) {
            out.extend_from_slice(&b[i..i + 3]);
        } else {
            out.push(byte);
        }
        i += 3;
    }
    String::from_utf8(out).ok()
}

/// The repo path a reference written in `documents/<slug>.md` points to, or `None` when it would
/// leave the repository. `from_dir` is `DOCUMENTS_DIR` in the usual case.
pub fn resolve_repo_path(reference: &str, from_dir: &str) -> Option<String> {
    let mut out: Vec<&str> = if reference.starts_with('/') {
        vec![]
    } else {
        from_dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    // A literal `%` (e.g. `100%.svg`) is a file name, not an escape.
    let decoded = decode_uri(reference).unwrap_or_else(|| reference.to_string());
    for part in decoded.split('/') {
        match part {
            ".." => {
                out.pop()?;
            }
            "" | "." => {}
            p => out.push(p),
        }
    }
    Some(out.join("/"))
}

/// `resolve_repo_path` from the documents folder.
pub fn resolve_doc_path(reference: &str) -> Option<String> {
    resolve_repo_path(reference, DOCUMENTS_DIR)
}

/// Sets or removes `print` in `business.yaml`, keeping its comments and other keys. An empty
/// setting is removed; no settings left removes the key.
pub fn set_profile_print(text: &str, print: &PrintSettings) -> Res<String> {
    parse_yaml(text)?;
    let value = serde_json::to_value(print).unwrap_or_default();
    let mut map = Map::new();
    if let Value::Object(o) = value {
        for (k, v) in o {
            if v.as_str().is_none_or(|s| !s.is_empty()) && !v.is_null() {
                map.insert(k, v);
            }
        }
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let is_print = |l: &str| {
        l.strip_prefix("print:")
            .is_some_and(|r| r.is_empty() || r.starts_with([' ', '\t', '\r', '\n']))
    };
    let at = lines.iter().position(|l| is_print(l));
    let (head, tail) = match at {
        Some(i) => {
            let mut end = i + 1;
            while end < lines.len()
                && (lines[end].starts_with([' ', '\t'])
                    || lines[end].trim().is_empty()
                        && lines[end..].iter().any(|l| l.starts_with([' ', '\t'])))
            {
                end += 1;
            }
            // Keep blank lines that trail the block.
            while end > i + 1 && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            (lines[..i].concat(), lines[end..].concat())
        }
        None => (text.to_string(), String::new()),
    };
    if map.is_empty() {
        return Ok(format!("{head}{tail}"));
    }
    let body: String = stringify_yaml(&Value::Object(map), &PRINT_KEYS)
        .lines()
        .map(|l| format!("  {l}\n"))
        .collect();
    let mut head = head;
    if at.is_none() && !head.is_empty() && !head.ends_with('\n') {
        head.push('\n');
    }
    Ok(format!("{head}print:\n{body}{tail}"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::formats::business::paths::{BUSINESS_ROOT, BusinessPath, classify_business_path};
    use crate::formats::business::records::{Address, ClientContact};
    use crate::formats::business::repo::{DocumentFile, load_business_repo};
    use crate::formats::business::validate::validate_profile;

    use super::*;

    fn profile() -> BusinessProfile {
        serde_json::from_value(json!({
            "name": "Erika Muster",
            "address": {"street": "Musterstraße 1", "postcode": "12345", "city": "Musterstadt", "country": "DE"},
            "vat_id": "DE123456789",
            "contact": {"name": "Erika Muster", "email": "erika@example.com", "phone": "+49 30 1234567"},
            "bank": {"iban": "DE02120300000000202051", "bic": "BYLADEM1001"},
            "jurisdiction": "de",
            "vat_regime": "regular",
            "currency": "EUR",
            "language": "de",
            "payment_terms_days": 14,
            "default_vat_rate": "19",
            "print": {"letterhead": "din5008-b", "paper": "A4", "accent": "#0b6cf0", "font": "Inter",
                      "website": "example.com", "bank_name": "Musterbank"}
        }))
        .unwrap()
    }

    fn client() -> Client {
        Client {
            slug: "muster-ag".into(),
            name: "Muster AG".into(),
            address: Address {
                street: "Hauptstraße 1".into(),
                postcode: "70173".into(),
                city: "Stuttgart".into(),
                country: "DE".into(),
            },
            vat_id: None,
            buyer_reference: None,
            leitweg_id: None,
            electronic_address: None,
            contacts: vec![ClientContact {
                name: "Herr Max Muster".into(),
                email: None,
                phone: None,
                role: None,
            }],
            payment_terms_days: None,
            language: None,
            currency: None,
            stage: "active".into(),
            tags: None,
        }
    }

    fn obj(v: Value) -> Data {
        match v {
            Value::Object(m) => m,
            _ => panic!("not an object"),
        }
    }

    #[test]
    fn company_maps_the_profile_to_what_the_reference_company_yaml_held() {
        assert_eq!(
            Value::Object(company_from_profile(&profile())),
            json!({
                "locale": "de-DE",
                "currency": "EUR",
                "paper": "A4",
                "letterhead": "din5008-b",
                "sender": {
                    "name": "Erika Muster",
                    "address": ["Musterstraße 1", "12345 Musterstadt"],
                    "country": "DE",
                    "email": "erika@example.com",
                    "phone": "+49 30 1234567",
                    "website": "example.com",
                    "vatId": "DE123456789",
                },
                "bank": {"name": "Musterbank", "iban": "DE02 1203 0000 0000 2020 51", "bic": "BYLADEM1001"},
                "theme": {"accent": "#0b6cf0", "font": "Inter"},
            })
        );
    }

    #[test]
    fn company_leaves_out_unset_print_settings_and_marks_small_business() {
        let p = BusinessProfile {
            print: None,
            vat_regime: "small-business".into(),
            ..profile()
        };
        let c = company_from_profile(&p);
        assert!(!c.contains_key("theme") && !c.contains_key("letterhead"));
        assert_eq!(c["smallBusiness"], json!(true));
        assert_eq!(
            c["bank"],
            json!({"iban": "DE02 1203 0000 0000 2020 51", "bic": "BYLADEM1001"})
        );
    }

    #[test]
    fn validates_print_settings_with_field_names() {
        let mut raw = serde_json::to_value(profile()).unwrap();
        raw["print"] = json!({"accent": "blue", "letterhead": "x", "logo": "../x"});
        let mut paths: Vec<String> = validate_profile(&raw)
            .unwrap_err()
            .into_iter()
            .map(|i| i.path)
            .collect();
        paths.sort();
        assert_eq!(paths, ["print.accent", "print.letterhead", "print.logo"]);
        let mut ok = serde_json::to_value(profile()).unwrap();
        ok["print"]["logo"] = json!("assets/logo.svg");
        assert!(validate_profile(&ok).is_ok());
    }

    #[test]
    fn set_profile_print_keeps_comments_and_removes_the_key_when_empty() {
        let text = "# mine\nname: X # keep\nprint:\n  font: Inter\n";
        let none = PrintSettings {
            letterhead: None,
            paper: None,
            accent: None,
            font: None,
            website: None,
            logo: None,
            bank_name: None,
        };
        let set = PrintSettings {
            accent: Some("#123456".into()),
            website: Some(String::new()),
            ..none.clone()
        };
        assert_eq!(
            set_profile_print(text, &set).unwrap(),
            "# mine\nname: X # keep\nprint:\n  accent: \"#123456\"\n"
        );
        assert_eq!(
            set_profile_print(text, &none).unwrap(),
            "# mine\nname: X # keep\n"
        );
        // Added at the end when absent; other keys after the block survive.
        assert_eq!(
            set_profile_print("name: X\n", &set).unwrap(),
            "name: X\nprint:\n  accent: \"#123456\"\n"
        );
        assert_eq!(
            set_profile_print("a: 1\nprint:\n  font: Inter\n\nz: 2\n", &set).unwrap(),
            "a: 1\nprint:\n  accent: \"#123456\"\n\nz: 2\n"
        );
        assert!(set_profile_print("a: 1\na: 2\n", &set).is_err());
    }

    #[test]
    fn parse_document_file_splits_frontmatter_and_body() {
        let r = parse_document_file("---\nsubject: Hi\n---\n\nBody\n---\nmore").unwrap();
        assert_eq!(r.data, obj(json!({"subject": "Hi"})));
        assert_eq!(r.body, "\nBody\n---\nmore");
    }

    #[test]
    fn parse_document_file_reports_a_missing_frontmatter_and_yaml_errors_with_file_lines() {
        assert!(parse_document_file("Body only").is_err());
        let e = parse_document_file("---\na: 1\na: 2\n---\n").unwrap_err();
        assert_eq!(e[0].line, Some(3));
        let e = parse_document_file("---\n- a\n---\n").unwrap_err();
        assert_eq!(e[0].message, "the frontmatter must be a mapping");
    }

    fn doc(v: Value) -> ParsedDocument {
        ParsedDocument {
            data: obj(v),
            body: "B".into(),
        }
    }

    #[test]
    fn resolves_a_client_slug_and_merges_over_the_company() {
        let r = resolve_document(
            &doc(
                json!({"template": "offer-whole-product", "client": "muster-ag", "theme": {"accent": "#000"}}),
            ),
            &profile(),
            &[client()],
        )
        .unwrap();
        assert_eq!(r.template, "offer-whole-product");
        assert_eq!(
            r.data["client"],
            json!({
                "name": "Muster AG",
                "contact": "Herr Max Muster",
                "address": ["Hauptstraße 1", "70173 Stuttgart"],
                "country": "DE",
            })
        );
        assert_eq!(r.data["theme"], json!({"accent": "#000", "font": "Inter"}));
        assert!(!r.data.contains_key("template"));
    }

    #[test]
    fn keeps_an_inline_client_and_defaults_the_template_to_offer() {
        let inline = json!({"name": "X", "address": ["a"]});
        let r = resolve_document(&doc(json!({"client": inline})), &profile(), &[]).unwrap();
        assert_eq!(r.template, "offer");
        assert_eq!(r.data["client"], inline);
    }

    #[test]
    fn names_the_fields_it_cannot_resolve() {
        let e = resolve_document(
            &doc(json!({"template": "./mine.mjs", "client": "nobody"})),
            &profile(),
            &[client()],
        )
        .unwrap_err();
        assert_eq!(
            e.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["template", "client"]
        );
        let missing = resolve_document(&doc(json!({})), &profile(), &[]).unwrap_err();
        assert_eq!(missing[0].path, "client");
    }

    #[test]
    fn party_from_client_omits_empty_optional_fields() {
        let c = Client {
            contacts: vec![],
            ..client()
        };
        assert!(!party_from_client(&c).contains_key("contact"));
    }

    #[test]
    fn resolves_relative_to_documents_and_refuses_to_leave_the_repository() {
        let r = resolve_doc_path;
        assert_eq!(
            r("../assets/diagram.svg").as_deref(),
            Some(".kh/business/assets/diagram.svg")
        );
        assert_eq!(
            r("img/a%20b.png").as_deref(),
            Some(".kh/business/documents/img/a b.png")
        );
        assert_eq!(r("../../../../x.png"), None);
        assert_eq!(
            r("100%.svg").as_deref(),
            Some(".kh/business/documents/100%.svg")
        );
        assert_eq!(
            resolve_repo_path("./assets/logo.svg", BUSINESS_ROOT).as_deref(),
            Some(".kh/business/assets/logo.svg")
        );
    }

    #[test]
    fn classifies_documents_and_assets_and_the_repo_lists_documents() {
        let b = |p: &str| classify_business_path(&format!("{BUSINESS_ROOT}/{p}"));
        assert_eq!(
            b("documents/offer-muster.md"),
            BusinessPath::Document {
                slug: "offer-muster".into()
            }
        );
        assert_eq!(b("assets/diagram.svg"), BusinessPath::Asset);
        assert_eq!(b("documents/img/a.PNG"), BusinessPath::Asset);
        assert_eq!(b("documents/Bad Name.md"), BusinessPath::Unknown);
        let files: BTreeMap<String, String> = [
            (
                format!("{BUSINESS_ROOT}/documents/b-doc.md"),
                "---\n---\n".to_string(),
            ),
            (
                format!("{BUSINESS_ROOT}/documents/a-doc.md"),
                "---\n---\n".to_string(),
            ),
        ]
        .into();
        let repo = load_business_repo(&files, &[format!("{BUSINESS_ROOT}/assets/logo.svg")]);
        assert_eq!(
            repo.documents,
            vec![
                DocumentFile {
                    slug: "a-doc".into(),
                    path: format!("{BUSINESS_ROOT}/documents/a-doc.md")
                },
                DocumentFile {
                    slug: "b-doc".into(),
                    path: format!("{BUSINESS_ROOT}/documents/b-doc.md")
                },
            ]
        );
        assert!(
            repo.findings
                .iter()
                .all(|f| f.file.ends_with("business.yaml")),
            "{:?}",
            repo.findings
        );
    }
}
