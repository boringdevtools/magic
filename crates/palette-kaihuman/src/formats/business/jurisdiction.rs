//! Jurisdiction rules (REF formats/business/jurisdiction.ts): `Jurisdiction` (`de` / `generic`)
//! with `retention_years`, `check_issue`, `legal_notes`, `exemption_reasons`, the note constants
//! and `jurisdiction_for`. All of jurisdiction.ts. Deviation: the TS `JurisdictionRules` object
//! is the enum `Jurisdiction` with methods.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use std::collections::BTreeMap;

use super::money::parse_decimal;
use super::records::{BusinessProfile, Client, Draft};
use super::validate_kit::{Issue, js_trim};

pub const SMALL_BUSINESS_NOTE: &str = "Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.";
pub const REVERSE_CHARGE_NOTE: &str =
    "Steuerschuldnerschaft des Leistungsempfängers (Reverse Charge).";

/// Under the regular regime these need a note naming the exemption (§ 14 Abs. 4 Nr. 8 UStG), and
/// there is no field for that note yet, so issuing them is refused.
const NEEDS_EXEMPTION_NOTE: [&str; 4] = ["E", "K", "O", "Z"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Jurisdiction {
    De,
    Generic,
}

/// `de` gets the German rules; anything else is `generic`.
pub fn jurisdiction_for(code: &str) -> Jurisdiction {
    if code == "de" {
        Jurisdiction::De
    } else {
        Jurisdiction::Generic
    }
}

/// Years an issued document must be kept: 8 for `de`, 10 for `generic` (and anything else).
pub fn retention_years(code: &str) -> i32 {
    jurisdiction_for(code).retention_years()
}

fn issue(path: &str, message: &str) -> Issue {
    Issue::new(path, format!("{path}: {message}"))
}

fn blank(value: Option<&str>) -> bool {
    value.is_none_or(|v| js_trim(v).is_empty())
}

fn is_zero(rate: &str) -> bool {
    parse_decimal(rate).is_some_and(|d| d.units == 0)
}

impl Jurisdiction {
    pub fn code(self) -> &'static str {
        match self {
            Self::De => "de",
            Self::Generic => "generic",
        }
    }

    pub fn retention_years(self) -> i32 {
        match self {
            Self::De => 8,
            Self::Generic => 10,
        }
    }

    /// Problems that stop a draft from being issued; empty when it can be.
    pub fn check_issue(
        self,
        doc: &Draft,
        profile: &BusinessProfile,
        client: &Client,
    ) -> Vec<Issue> {
        if self == Self::Generic {
            return vec![];
        }
        let mut issues = Vec::new();
        if blank(Some(&client.name)) {
            issues.push(issue("client.name", "the buyer needs a name"));
        }
        let a = &client.address;
        if [&a.street, &a.postcode, &a.city, &a.country]
            .iter()
            .any(|s| blank(Some(s)))
        {
            issues.push(issue(
                "client.address",
                "the buyer needs a full address: street, postcode, city, country",
            ));
        }
        let offer = doc.kind == "offer";
        if !offer {
            if blank(profile.vat_id.as_deref()) && blank(profile.tax_number.as_deref()) {
                issues.push(issue(
                    "profile.vat_id",
                    "set vat_id or tax_number in business.yaml",
                ));
            }
            if doc.service_period.is_none() && doc.service_date.is_none() {
                issues.push(issue(
                    "service_period",
                    "set service_period or service_date",
                ));
            }
        }
        if profile.vat_regime == "small-business" {
            for (i, line) in doc.lines.iter().enumerate() {
                if line.vat_category != "E" || !is_zero(&line.vat_rate) {
                    issues.push(issue(
                        &format!("lines[{i}].vat_category"),
                        "small-business lines must be category E with rate \"0\"",
                    ));
                }
            }
        }
        if !offer && profile.vat_regime == "regular" {
            for (i, line) in doc.lines.iter().enumerate() {
                if NEEDS_EXEMPTION_NOTE.contains(&line.vat_category.as_str()) {
                    issues.push(issue(
                        &format!("lines[{i}].vat_category"),
                        &format!(
                            "category {} needs an exemption note (§ 14 Abs. 4 Nr. 8 UStG), which is not supported yet; use S, or AE for reverse charge",
                            line.vat_category
                        ),
                    ));
                }
            }
        }
        if doc.lines.iter().any(|l| l.vat_category == "AE") {
            if blank(client.vat_id.as_deref()) {
                issues.push(issue(
                    "client.vat_id",
                    "reverse charge (AE) needs the buyer VAT id",
                ));
            }
            if blank(profile.vat_id.as_deref()) {
                issues.push(issue(
                    "profile.vat_id",
                    "reverse charge (AE) needs your VAT id",
                ));
            }
        }
        for (i, line) in doc.lines.iter().enumerate() {
            let positive = parse_decimal(&line.vat_rate).is_some_and(|r| r.units > 0);
            if line.vat_category == "S" && !positive {
                issues.push(issue(
                    &format!("lines[{i}].vat_rate"),
                    "category S needs a rate above 0",
                ));
            }
        }
        issues
    }

    pub fn legal_notes(self, doc: &Draft, profile: &BusinessProfile) -> Vec<String> {
        if self == Self::Generic {
            return vec![];
        }
        let mut notes = Vec::new();
        if profile.vat_regime == "small-business" {
            notes.push(SMALL_BUSINESS_NOTE.to_string());
        }
        if doc.lines.iter().any(|l| l.vat_category == "AE") {
            notes.push(REVERSE_CHARGE_NOTE.to_string());
        }
        notes
    }

    /// Exemption reason text by VAT category.
    pub fn exemption_reasons(self, profile: &BusinessProfile) -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        if self == Self::De {
            m.insert(
                "AE".to_string(),
                "Steuerschuldnerschaft des Leistungsempfängers (Reverse Charge)".to_string(),
            );
            if profile.vat_regime == "small-business" {
                m.insert(
                    "E".to_string(),
                    "Kleinunternehmer gemäß § 19 UStG".to_string(),
                );
            }
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::business::records::{Issued, Line};
    use crate::formats::business::repo::fixture::fixture_repo;
    use crate::formats::business::totals::compute_totals;
    use crate::formats::business::validate::{
        validate_client, validate_draft, validate_issued, validate_profile,
    };
    use crate::formats::business::yaml::parse_yaml;

    const ROOT: &str = ".kh/business";

    fn raw(path: &str) -> serde_json::Value {
        parse_yaml(&fixture_repo()[path]).unwrap()
    }

    fn profile() -> BusinessProfile {
        validate_profile(&raw(&format!("{ROOT}/business.yaml"))).unwrap()
    }
    fn client() -> Client {
        validate_client(
            &raw(&format!("{ROOT}/clients/acme-gmbh/client.yaml")),
            "acme-gmbh",
        )
        .unwrap()
    }
    fn draft() -> Draft {
        validate_draft(&raw(&format!(
            "{ROOT}/drafts/01M5KA3Q00W16BGNTZ49EKRX27.yaml"
        )))
        .unwrap()
    }
    fn issued() -> Issued {
        validate_issued(&raw(&format!("{ROOT}/invoices/2026/RE-2026-0001.yaml"))).unwrap()
    }
    fn line() -> Line {
        draft().lines[0].clone()
    }
    fn paths(v: &[Issue]) -> Vec<&str> {
        v.iter().map(|i| i.path.as_str()).collect()
    }
    fn de() -> Jurisdiction {
        jurisdiction_for("de")
    }
    fn with_line(cat: &str, rate: &str) -> Line {
        Line {
            vat_category: cat.into(),
            vat_rate: rate.into(),
            ..line()
        }
    }
    fn small() -> BusinessProfile {
        BusinessProfile {
            vat_regime: "small-business".into(),
            ..profile()
        }
    }
    fn bare() -> BusinessProfile {
        BusinessProfile {
            vat_id: None,
            tax_number: None,
            ..profile()
        }
    }

    #[test]
    fn de_keeps_8_years_and_generic_10() {
        assert_eq!(retention_years("de"), 8);
        assert_eq!(retention_years("generic"), 10);
        assert_eq!(de().code(), "de");
    }

    #[test]
    fn de_accepts_the_fixture_draft_and_totals_match() {
        assert_eq!(de().check_issue(&draft(), &profile(), &client()), []);
        let i = issued();
        let got = compute_totals(&i.lines, &de().exemption_reasons(&profile())).unwrap();
        assert_eq!(got, i.totals);
    }

    #[test]
    fn needs_a_vat_id_or_tax_number() {
        let found = de().check_issue(&draft(), &bare(), &client());
        assert!(paths(&found).contains(&"profile.vat_id"));
        let tax = BusinessProfile {
            tax_number: Some("12/345/67890".into()),
            ..bare()
        };
        assert_eq!(de().check_issue(&draft(), &tax, &client()), []);
    }

    #[test]
    fn needs_buyer_name_and_full_address() {
        let mut bad = client();
        bad.name = String::new();
        bad.address.city = String::new();
        let found = de().check_issue(&draft(), &profile(), &bad);
        assert_eq!(paths(&found), ["client.name", "client.address"]);
    }

    #[test]
    fn refuses_e_k_o_z_on_regular_invoices_and_credit_notes_not_offers() {
        for cat in ["E", "K", "O", "Z"] {
            let lines = vec![line(), with_line(cat, "0")];
            for kind in ["invoice", "credit-note"] {
                let d = Draft {
                    kind: kind.into(),
                    lines: lines.clone(),
                    ..draft()
                };
                let found = de().check_issue(&d, &profile(), &client());
                assert_eq!(found.len(), 1, "{kind} {cat}");
                assert_eq!(found[0].path, "lines[1].vat_category");
                assert!(found[0].message.contains("§ 14 Abs. 4 Nr. 8 UStG"));
            }
            let offer = Draft {
                kind: "offer".into(),
                valid_until: Some("2026-12-01".into()),
                lines,
                ..draft()
            };
            assert_eq!(de().check_issue(&offer, &profile(), &client()), []);
        }
    }

    #[test]
    fn keeps_e_allowed_under_small_business() {
        let d = Draft {
            lines: vec![with_line("E", "0")],
            ..draft()
        };
        assert_eq!(de().check_issue(&d, &small(), &client()), []);
    }

    #[test]
    fn needs_a_service_period_or_date() {
        let doc = Draft {
            service_period: None,
            service_date: None,
            ..draft()
        };
        let found = de().check_issue(&doc, &profile(), &client());
        assert!(paths(&found).contains(&"service_period"));
        let dated = Draft {
            service_date: Some("2026-10-01".into()),
            ..doc
        };
        assert_eq!(de().check_issue(&dated, &profile(), &client()), []);
    }

    #[test]
    fn small_business_needs_e_lines_at_rate_0_and_adds_the_note() {
        let found = de().check_issue(&draft(), &small(), &client());
        assert!(paths(&found).contains(&"lines[0].vat_category"));
        let exempt = Draft {
            lines: vec![with_line("E", "0")],
            ..draft()
        };
        assert_eq!(de().check_issue(&exempt, &small(), &client()), []);
        assert!(
            de().legal_notes(&draft(), &small())
                .contains(&"Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.".to_string())
        );
        assert!(de().legal_notes(&draft(), &profile()).is_empty());
        assert_eq!(
            de().exemption_reasons(&small())
                .get("E")
                .map(String::as_str),
            Some("Kleinunternehmer gemäß § 19 UStG")
        );
        assert!(!de().exemption_reasons(&profile()).contains_key("E"));
    }

    #[test]
    fn reverse_charge_needs_both_vat_ids_and_adds_its_note() {
        let ae = Draft {
            lines: vec![with_line("AE", "0")],
            ..draft()
        };
        // The Rust fixture client has no VAT id (the TS one has); give it one here.
        let client = || Client {
            vat_id: Some("DE987654321".into()),
            ..client()
        };
        assert_eq!(de().check_issue(&ae, &profile(), &client()), []);
        let no_buyer = Client {
            vat_id: None,
            ..client()
        };
        let found = de().check_issue(&ae, &profile(), &no_buyer);
        assert!(paths(&found).contains(&"client.vat_id"));
        let me = BusinessProfile {
            vat_id: None,
            tax_number: Some("x".into()),
            ..profile()
        };
        assert_eq!(
            paths(&de().check_issue(&ae, &me, &client())),
            ["profile.vat_id"]
        );
        assert_eq!(
            de().legal_notes(&ae, &profile()),
            ["Steuerschuldnerschaft des Leistungsempfängers (Reverse Charge)."]
        );
        assert_eq!(
            de().exemption_reasons(&profile())["AE"],
            "Steuerschuldnerschaft des Leistungsempfängers (Reverse Charge)"
        );
    }

    #[test]
    fn s_lines_need_a_rate_above_0() {
        let zero = Draft {
            lines: vec![Line {
                vat_rate: "0".into(),
                ..line()
            }],
            ..draft()
        };
        assert_eq!(
            paths(&de().check_issue(&zero, &profile(), &client())),
            ["lines[0].vat_rate"]
        );
    }

    #[test]
    fn offers_only_check_lines_buyer_name_and_address() {
        let offer = Draft {
            kind: "offer".into(),
            service_period: None,
            ..draft()
        };
        assert_eq!(de().check_issue(&offer, &bare(), &client()), []);
        let nameless = Client {
            name: String::new(),
            ..client()
        };
        assert_eq!(
            paths(&de().check_issue(&offer, &bare(), &nameless)),
            ["client.name"]
        );
    }

    #[test]
    fn generic_checks_nothing_and_adds_no_notes() {
        let g = jurisdiction_for("generic");
        assert_eq!(g.check_issue(&draft(), &bare(), &client()), []);
        assert!(g.legal_notes(&draft(), &small()).is_empty());
        assert!(g.exemption_reasons(&profile()).is_empty());
        assert_eq!(g.retention_years(), 10);
    }
}
