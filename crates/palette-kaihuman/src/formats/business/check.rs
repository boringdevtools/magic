//! The business repo check (REF formats/business/check.ts + check-cli.ts): cross-file rules on
//! top of the loader's findings. Ported: `check_business_repo`, `format_finding`, and the pure
//! part of the CLI: `changes_from_base` (the frozen-file rule from a base file map instead of
//! `git diff`), `run_check` (annotations + summary line + exit code), `base_arg`.
//! Not ported: reading the working tree, `git` calls, `isMain`.
//!
//! Owner: kh D2. Deviations: `today` is accepted but unused, as in TS; path order is by bytes
//! (TS sorts UTF-16 code units; the same for ASCII).

use std::collections::{BTreeMap, BTreeSet};

use super::numbering::{find_gaps_limited, format_number};
use super::paths::{ArtifactDoc, BUSINESS_ROOT, BusinessPath, Series, classify_business_path};
use super::repo::load_business_repo_detailed;
pub use super::repo::{Finding, Level};

const FROZEN_MESSAGE: &str = "issued documents never change; issue a credit note";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub status: ChangeStatus,
    pub path: String,
}

pub struct CheckInput<'a> {
    pub files: &'a BTreeMap<String, String>,
    /// `None` = no usable base commit, so the frozen-file rule cannot be checked.
    pub changes: Option<&'a [Change]>,
    /// Symlinks found on disk; one under invoices/ or offers/ could hide a changed issued document.
    pub symlinks: &'a [String],
    pub today: &'a str,
}

fn finding(
    file: &str,
    level: Level,
    path: &str,
    message: impl Into<String>,
    line: Option<usize>,
) -> Finding {
    Finding {
        path: path.to_string(),
        message: message.into(),
        line,
        file: file.to_string(),
        level,
    }
}

fn fail(findings: &mut Vec<Finding>, file: &str, path: &str, message: String) {
    findings.push(finding(file, Level::Error, path, message, None));
}

pub fn check_business_repo(input: &CheckInput) -> Vec<Finding> {
    let (repo, cross) = load_business_repo_detailed(input.files, &[]);
    let mut findings: Vec<Finding> = repo.findings.clone();
    for r in &cross.refs {
        let Some(client) = &r.client else { continue };
        if !cross.clients.contains(client) {
            findings.push(finding(
                &r.file,
                Level::Error,
                "client",
                format!("unknown client \"{client}\""),
                r.line,
            ));
        } else if let Some(project) = &r.project
            && !cross.projects.contains(&format!("{client}/{project}"))
        {
            findings.push(finding(
                &r.file,
                Level::Error,
                "project",
                format!("unknown project \"{project}\" of client \"{client}\""),
                r.line,
            ));
        }
    }

    let invoices: BTreeMap<&str, &super::repo::CrossIssued> = cross
        .issued
        .iter()
        .filter(|i| i.series == Series::Invoice)
        .map(|i| (i.doc.number.as_str(), i))
        .collect();
    let offers: BTreeSet<&str> = cross
        .issued
        .iter()
        .filter(|i| i.series == Series::Offer)
        .map(|i| i.doc.number.as_str())
        .collect();
    let all_numbers: BTreeSet<&str> = invoices
        .keys()
        .copied()
        .chain(offers.iter().copied())
        .collect();

    for pay in &cross.payments {
        if invoices
            .get(pay.invoice.as_str())
            .is_none_or(|t| t.doc.kind != "invoice")
        {
            findings.push(finding(
                &pay.file,
                Level::Error,
                "invoice",
                format!(
                    "payment is for \"{}\", which is not an issued invoice",
                    pay.invoice
                ),
                Some(pay.line),
            ));
        }
    }
    let docs = cross
        .issued
        .iter()
        .map(|i| {
            (
                i.file.as_str(),
                i.doc.corrects.as_deref(),
                i.doc.from_offer.as_deref(),
            )
        })
        .chain(cross.drafts.iter().map(|d| {
            (
                d.file.as_str(),
                d.doc.corrects.as_deref(),
                d.doc.from_offer.as_deref(),
            )
        }));
    for (file, corrects, from_offer) in docs {
        if let Some(c) = corrects
            && invoices.get(c).is_none_or(|t| t.doc.kind != "invoice")
        {
            findings.push(finding(
                file,
                Level::Error,
                "corrects",
                format!("\"{c}\" is not an issued invoice"),
                None,
            ));
        }
        if let Some(o) = from_offer
            && !offers.contains(o)
        {
            findings.push(finding(
                file,
                Level::Error,
                "from_offer",
                format!("\"{o}\" is not an issued offer"),
                None,
            ));
        }
    }
    for r in &cross.doc_refs {
        if !all_numbers.contains(r.doc.as_str()) {
            findings.push(finding(
                &r.file,
                Level::Warning,
                r.what,
                format!("\"{}\" is not an issued document", r.doc),
                Some(r.line),
            ));
        }
    }

    // Gaps: credit notes live in the invoice series, so grouping by folder is grouping by series.
    for (series, name, folder) in [
        (Series::Invoice, "invoice", "invoices"),
        (Series::Offer, "offer", "offers"),
    ] {
        let in_series: Vec<_> = cross.issued.iter().filter(|i| i.series == series).collect();
        let numbers: Vec<&str> = in_series.iter().map(|i| i.doc.number.as_str()).collect();
        let mut years: Vec<u32> = Vec::new();
        for i in &in_series {
            if !years.contains(&i.year) {
                years.push(i.year);
            }
        }
        for year in years {
            let (gaps, total) = find_gaps_limited(cross.pattern(series), year, &numbers, 20);
            if gaps.is_empty() {
                continue;
            }
            let file = in_series.iter().find(|i| i.year == year).map_or_else(
                || format!("{BUSINESS_ROOT}/{folder}/{year}"),
                |i| i.file.clone(),
            );
            let missing = gaps
                .iter()
                .map(|g| format_number(cross.pattern(series), year, *g))
                .collect::<Vec<_>>()
                .join(", ");
            let more = total - gaps.len() as u64;
            let missing = if more > 0 {
                format!("{missing} and {more} more")
            } else {
                missing
            };
            fail(
                &mut findings,
                &file,
                "number",
                format!("gap in {name} numbers for {year}: missing {missing}"),
            );
        }
    }

    for link in input.symlinks {
        let p = link.get(BUSINESS_ROOT.len() + 1..).unwrap_or("");
        if p.starts_with("invoices/") || p.starts_with("offers/") {
            fail(
                &mut findings,
                link,
                "",
                "symbolic links are not allowed among issued documents".into(),
            );
        }
    }

    if let Some(changes) = input.changes {
        for c in changes {
            if c.status == ChangeStatus::Added {
                continue;
            }
            match classify_business_path(&c.path) {
                BusinessPath::Issued { .. } => {
                    fail(&mut findings, &c.path, "", FROZEN_MESSAGE.into())
                }
                BusinessPath::Artifact { doc, .. } if doc != ArtifactDoc::Contract => fail(
                    &mut findings,
                    &c.path,
                    "",
                    "issued documents never change; their pdf, xml and sha256 are frozen".into(),
                ),
                _ => {}
            }
        }
    }
    findings
}

fn prefixed(f: &Finding) -> String {
    if f.message.starts_with(&format!("{}:", f.path)) || f.path.is_empty() {
        f.message.clone()
    } else {
        format!("{}: {}", f.path, f.message)
    }
}

/// GitHub Actions workflow annotation.
pub fn format_finding(f: &Finding) -> String {
    let level = match f.level {
        Level::Error => "error",
        Level::Warning => "warning",
    };
    let line = f.line.map_or(String::new(), |l| format!(",line={l}"));
    format!("::{level} file={}{line}::{}", f.file, prefixed(f))
}

/// What changed under the business folder between a base tree and the current one. A path in
/// both with other content is `Modified` (the git `T` type change fails closed the same way).
pub fn changes_from_base(
    base: &BTreeMap<String, String>,
    current: &BTreeMap<String, String>,
) -> Vec<Change> {
    let prefix = format!("{BUSINESS_ROOT}/");
    let mut paths: BTreeSet<&String> = BTreeSet::new();
    paths.extend(base.keys().filter(|p| p.starts_with(&prefix)));
    paths.extend(current.keys().filter(|p| p.starts_with(&prefix)));
    paths
        .into_iter()
        .filter_map(|p| {
            let status = match (base.get(p), current.get(p)) {
                (None, Some(_)) => ChangeStatus::Added,
                (Some(_), None) => ChangeStatus::Deleted,
                (Some(a), Some(b)) if a != b => ChangeStatus::Modified,
                _ => return None,
            };
            Some(Change {
                status,
                path: p.clone(),
            })
        })
        .collect()
}

/// The value after `--base`, as `check-cli` reads it.
pub fn base_arg(argv: &[String]) -> Option<&str> {
    let at = argv.iter().position(|a| a == "--base")?;
    argv.get(at + 1).map(String::as_str)
}

/// A base that is absent or all zeros (a first push) cannot be compared against.
pub fn is_zero_sha(base: &str) -> bool {
    !base.is_empty() && base.bytes().all(|b| b == b'0')
}

pub const NO_BASE_WARNING: &str =
    "::warning::No usable base commit; frozen-file rule skipped, checking the current tree only.";

/// The CLI run without git or disk: `base` is the base tree's business files (`None` = no usable
/// base). Returns the output lines and the exit code (1 if any error, else 0).
pub fn run_check(
    files: &BTreeMap<String, String>,
    symlinks: &[String],
    base: Option<&BTreeMap<String, String>>,
    today: &str,
) -> (Vec<String>, i32) {
    let mut out = Vec::new();
    let changes = match base {
        Some(b) => Some(changes_from_base(b, files)),
        None => {
            out.push(NO_BASE_WARNING.to_string());
            None
        }
    };
    let findings = check_business_repo(&CheckInput {
        files,
        changes: changes.as_deref(),
        symlinks,
        today,
    });
    out.extend(findings.iter().map(format_finding));
    let errors = findings.iter().filter(|f| f.level == Level::Error).count();
    out.push(format!(
        "business check: {errors} error(s), {} warning(s)",
        findings.len() - errors
    ));
    (out, i32::from(errors > 0))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::formats::business::records::RecordKind;
    use crate::formats::business::repo::fixture::{INVOICE_PATH, fixture_repo};
    use crate::formats::business::yaml::{parse_yaml, stringify_yaml};

    use super::*;

    const TODAY: &str = "2026-10-26";
    const INVOICE: &str = INVOICE_PATH;
    const PAYMENTS: &str = ".kh/business/payments/2026.jsonl";
    const DRAFT: &str = ".kh/business/drafts/01M5KA3Q00W16BGNTZ49EKRX27.yaml";
    const EXPENSE: &str = ".kh/business/expenses/2026/01M55FJ500NTZ49EKRX27CHPV0.yaml";
    const CONTRACT: &str =
        ".kh/business/clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.yaml";

    fn base() -> BTreeMap<String, String> {
        fixture_repo()
    }

    fn with_file(path: &str, text: &str) -> BTreeMap<String, String> {
        let mut f = base();
        f.insert(path.to_string(), text.to_string());
        f
    }

    fn run(files: &BTreeMap<String, String>, changes: Option<&[Change]>) -> Vec<Finding> {
        check_business_repo(&CheckInput {
            files,
            changes,
            symlinks: &[],
            today: TODAY,
        })
    }

    fn errors(files: &BTreeMap<String, String>, changes: Option<&[Change]>) -> Vec<Finding> {
        run(files, changes)
            .into_iter()
            .filter(|f| f.level == Level::Error)
            .collect()
    }

    fn invoice_text() -> String {
        base()[INVOICE].clone()
    }

    fn change(status: ChangeStatus, path: &str) -> Change {
        Change {
            status,
            path: path.to_string(),
        }
    }

    fn fp(errs: &[Finding]) -> Vec<(&str, &str)> {
        errs.iter()
            .map(|f| (f.file.as_str(), f.path.as_str()))
            .collect()
    }

    fn has(errs: &[Finding], path: &str) -> bool {
        errs.iter().any(|f| f.path == path)
    }

    fn msg_has(errs: &[Finding], needle: &str) -> bool {
        errs.iter().any(|f| f.message.contains(needle))
    }

    #[test]
    fn finds_no_errors_in_the_fixture_repo() {
        assert_eq!(errors(&base(), None), []);
    }

    #[test]
    fn warns_about_unknown_files_and_ignores_paths_outside_the_business_folder() {
        assert!(
            run(&with_file(".kh/business/stray.txt", "x"), None)
                .iter()
                .any(|f| f.level == Level::Warning && f.file == ".kh/business/stray.txt")
        );
        assert_eq!(
            run(&with_file("notes/x.md", "anything"), None),
            run(&base(), None)
        );
    }

    #[test]
    fn rejects_changes_and_deletions_of_issued_documents_allows_additions_of_artifacts() {
        for status in [ChangeStatus::Modified, ChangeStatus::Deleted] {
            let e = errors(&base(), Some(&[change(status, INVOICE)]));
            assert!(
                e.iter()
                    .any(|f| f.file == INVOICE && f.message.contains("never change")),
                "{status:?}"
            );
        }
        let pdf = INVOICE.replace(".yaml", ".pdf");
        assert_eq!(
            errors(&base(), Some(&[change(ChangeStatus::Modified, &pdf)])).len(),
            1
        );
        assert_eq!(
            errors(
                &base(),
                Some(&[change(
                    ChangeStatus::Deleted,
                    ".kh/business/offers/2026/AN-2026-001.sha256"
                )])
            )
            .len(),
            1
        );
        assert_eq!(
            errors(&base(), Some(&[change(ChangeStatus::Added, &pdf)])),
            []
        );
    }

    #[test]
    fn allows_drafts_to_be_deleted_and_issued_documents_to_be_added() {
        let changes = [
            change(ChangeStatus::Deleted, DRAFT),
            change(ChangeStatus::Added, INVOICE),
        ];
        assert_eq!(errors(&base(), Some(&changes)), []);
    }

    #[test]
    fn reports_a_gap_in_the_series_naming_the_missing_number() {
        let files = with_file(
            ".kh/business/invoices/2026/RE-2026-0003.yaml",
            &invoice_text().replace("number: RE-2026-0001", "number: RE-2026-0003"),
        );
        assert!(msg_has(&errors(&files, None), "RE-2026-0002"));
    }

    #[test]
    fn reports_a_number_that_differs_from_the_file_name_and_a_wrong_year_folder() {
        let wrong_number = with_file(
            INVOICE,
            &invoice_text().replace("number: RE-2026-0001", "number: RE-2026-0002"),
        );
        assert!(has(&errors(&wrong_number, None), "number"));
        let wrong_year = with_file(
            INVOICE,
            &invoice_text().replace("issue_date: 2026-10-26", "issue_date: 2027-01-02"),
        );
        assert!(has(&errors(&wrong_year, None), "issue_date"));
    }

    #[test]
    fn reports_a_payment_for_an_unknown_invoice() {
        let text = format!(
            "{}{{\"id\":\"01M5AMBK0038DJQW16BGNTZ49F\",\"date\":\"2026-10-20\",\"invoice\":\"RE-2026-0099\",\"amount\":100}}\n",
            base()[PAYMENTS]
        );
        let e = errors(&with_file(PAYMENTS, &text), None);
        assert!(e.iter().any(|f| f.path == "invoice" && f.line == Some(2)));
    }

    #[test]
    fn reports_stored_totals_that_differ_from_the_lines() {
        let files = with_file(
            INVOICE,
            &invoice_text().replace("unit_price: 9500", "unit_price: 9600"),
        );
        assert!(has(&errors(&files, None), "totals"));
    }

    #[test]
    fn reports_unknown_clients_and_projects_on_drafts() {
        let text = base()[DRAFT].clone();
        let nobody = with_file(DRAFT, &text.replace("client: acme-gmbh", "client: nobody"));
        assert!(has(&errors(&nobody, None), "client"));
        let nope = with_file(DRAFT, &text.replace("project: website", "project: nope"));
        assert!(has(&errors(&nope, None), "project"));
    }

    #[test]
    fn reports_unresolved_corrects_and_from_offer_and_warns_for_events_and_links() {
        let text = base()[DRAFT].clone();
        let files = with_file(
            DRAFT,
            &format!("{text}corrects: RE-2026-0042\nfrom_offer: AN-2026-009\n"),
        );
        let e = errors(&files, None);
        assert!(has(&e, "corrects") && has(&e, "from_offer"));
        let ev = with_file(
            ".kh/business/events.jsonl",
            "{\"id\":\"01M5D6RA00AFMSY38DJQW16BGN\",\"at\":\"2026-10-26T09:30:00Z\",\"doc\":\"RE-2026-0077\",\"type\":\"sent\"}\n",
        );
        assert!(
            run(&ev, None)
                .iter()
                .any(|f| f.level == Level::Warning && f.path == "doc" && f.line == Some(1))
        );
        assert_eq!(errors(&ev, None), []);
    }

    #[test]
    fn without_business_yaml_still_validates_other_files_and_uses_default_numbering() {
        let mut files = base();
        files.remove(".kh/business/business.yaml");
        assert!(
            run(&files, None)
                .iter()
                .any(|f| f.file == ".kh/business/business.yaml")
        );
        files.insert(
            INVOICE.into(),
            invoice_text().replacen("vat_rate: \"19\"", "vat_rate: 19", 1),
        );
        files.insert(
            ".kh/business/invoices/2026/RE-2026-0003.yaml".into(),
            invoice_text().replace("number: RE-2026-0001", "number: RE-2026-0003"),
        );
        let found = errors(&files, None);
        assert!(
            found
                .iter()
                .any(|f| f.file == INVOICE && f.message.contains("quote")),
            "{found:?}"
        );
        assert!(msg_has(&found, "RE-2026-0002"));
    }

    fn credit_note(number: &str, corrects: &str) -> String {
        invoice_text()
            .replace("number: RE-2026-0001", &format!("number: {number}"))
            .replace(
                "kind: invoice",
                &format!("kind: credit-note\ncorrects: {corrects}"),
            )
            .replace("type_code: 380", "type_code: 381")
    }

    #[test]
    fn counts_credit_notes_in_the_invoice_series_when_looking_for_gaps() {
        let path3 = ".kh/business/invoices/2026/RE-2026-0003.yaml";
        let files = with_file(path3, &credit_note("RE-2026-0003", "RE-2026-0001"));
        let e = errors(&files, None);
        assert_eq!(e.len(), 1, "{e:?}");
        assert!(e[0].message.contains("RE-2026-0002"));
        let mut fixed = with_file(
            ".kh/business/invoices/2026/RE-2026-0002.yaml",
            &credit_note("RE-2026-0002", "RE-2026-0001"),
        );
        fixed.insert(path3.into(), credit_note("RE-2026-0003", "RE-2026-0001"));
        assert!(
            !errors(&fixed, None)
                .iter()
                .any(|f| f.message.contains("gap"))
        );
    }

    #[test]
    fn verifies_totals_against_the_stored_exemption_reasons_not_the_current_profile() {
        let Ok(mut doc) = parse_yaml(&invoice_text()) else {
            panic!("fixture")
        };
        doc["lines"] = json!([{
            "description": "Dev", "quantity": "1", "unit": "C62", "unit_price": 10000,
            "vat_category": "E", "vat_rate": "0",
        }]);
        doc["totals"] = json!({
            "net": 10000, "vat": 0, "gross": 10000,
            "breakdown": [{
                "category": "E", "rate": "0", "taxable": 10000, "tax": 0,
                "exemption_reason": "Kleinunternehmer gemäß § 19 UStG",
            }],
        });
        let text = stringify_yaml(
            &doc,
            &crate::formats::business::records::key_order(RecordKind::Issued),
        );
        // The fixture profile is `regular`: the invoice was issued under small-business rules.
        assert_eq!(errors(&with_file(INVOICE, &text), None), []);
        let bad = text.replace("unit_price: 10000", "unit_price: 10001");
        assert!(has(&errors(&with_file(INVOICE, &bad), None), "totals"));
    }

    #[test]
    fn reports_a_record_id_that_differs_from_the_file_name() {
        for file in [DRAFT, EXPENSE, CONTRACT] {
            let name = file.rsplit('/').next().unwrap().trim_end_matches(".yaml");
            let other = with_file(
                file,
                &base()[file].replace(&format!("id: {name}"), "id: 01M5KA3Q00W16BGNTZ49EKRX99"),
            );
            let e = errors(&other, None);
            assert_eq!(fp(&e), [(file, "id")], "{file}");
        }
    }

    #[test]
    fn reports_a_receipt_or_contract_file_that_is_not_in_the_tree() {
        let mut files = base();
        files.insert(
            EXPENSE.into(),
            format!(
                "{}receipt: 01M55FJ500NTZ49EKRX27CHPV0.pdf\n",
                base()[EXPENSE]
            ),
        );
        files.insert(
            CONTRACT.into(),
            format!("{}file: 01M52X5E00EKRX27CHPV05AFMS.pdf\n", base()[CONTRACT]),
        );
        assert_eq!(
            fp(&errors(&files, None)),
            [(CONTRACT, "file"), (EXPENSE, "receipt")]
        );
        files.insert(EXPENSE.replace(".yaml", ".pdf"), "%PDF".into());
        files.insert(CONTRACT.replace(".yaml", ".pdf"), "%PDF".into());
        assert_eq!(errors(&files, None), []);
    }

    #[test]
    fn reports_a_contract_in_another_client_folder_or_with_a_duplicate_id() {
        let moved = CONTRACT.replace("acme-gmbh", "zeta-ag");
        let e = errors(&with_file(&moved, &base()[CONTRACT]), None);
        assert_eq!(fp(&e), [(moved.as_str(), "client"), (moved.as_str(), "id")]);
        assert!(e[1].message.contains("already"));
    }

    #[test]
    fn reports_a_retain_until_that_does_not_follow_the_jurisdiction() {
        let files = with_file(
            INVOICE,
            &invoice_text().replace("retain_until: 2034-12-31", "retain_until: 2036-12-31"),
        );
        let e = errors(&files, None);
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!(e[0].path, "retain_until");
        assert!(e[0].message.contains("2034-12-31"));
        let generic = with_file(
            INVOICE,
            &invoice_text().replace("jurisdiction: de", "jurisdiction: generic"),
        );
        let e = errors(&generic, None);
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!(e[0].path, "retain_until");
        assert!(e[0].message.contains("2036-12-31"));
    }

    #[test]
    fn reports_an_issued_number_outside_the_series_pattern_or_year() {
        let foo = ".kh/business/invoices/2026/FOO-1.yaml";
        let files = with_file(
            foo,
            &invoice_text().replace("number: RE-2026-0001", "number: FOO-1"),
        );
        assert!(fp(&errors(&files, None)).contains(&(foo, "number")));
        let wrong = ".kh/business/invoices/2026/RE-2025-0001.yaml";
        let other = with_file(
            wrong,
            &invoice_text().replace("number: RE-2026-0001", "number: RE-2025-0001"),
        );
        assert!(fp(&errors(&other, None)).contains(&(wrong, "number")));
    }

    #[test]
    fn reports_a_document_kind_in_the_wrong_folder() {
        let offer_path = ".kh/business/offers/2026/AN-2026-001.yaml";
        let as_invoice = ".kh/business/invoices/2026/RE-2026-0002.yaml";
        let moved = with_file(
            as_invoice,
            &base()[offer_path].replace("number: AN-2026-001", "number: RE-2026-0002"),
        );
        assert!(fp(&errors(&moved, None)).contains(&(as_invoice, "kind")));
        let as_offer = ".kh/business/offers/2026/AN-2026-002.yaml";
        let misplaced = with_file(
            as_offer,
            &invoice_text().replace("number: RE-2026-0001", "number: AN-2026-002"),
        );
        assert!(fp(&errors(&misplaced, None)).contains(&(as_offer, "kind")));
    }

    #[test]
    fn reports_corrects_that_names_a_credit_note() {
        let mut files = with_file(
            ".kh/business/invoices/2026/RE-2026-0002.yaml",
            &credit_note("RE-2026-0002", "RE-2026-0001"),
        );
        assert_eq!(errors(&files, None), []);
        let p3 = ".kh/business/invoices/2026/RE-2026-0003.yaml";
        files.insert(p3.into(), credit_note("RE-2026-0003", "RE-2026-0002"));
        assert_eq!(fp(&errors(&files, None)), [(p3, "corrects")]);
    }

    #[test]
    fn rejects_symbolic_links_among_issued_documents_but_not_elsewhere() {
        let count = |symlinks: &[String]| {
            check_business_repo(&CheckInput {
                files: &base(),
                changes: None,
                symlinks,
                today: TODAY,
            })
            .iter()
            .filter(|f| f.level == Level::Error)
            .count()
        };
        assert_eq!(
            count(&[
                INVOICE.to_string(),
                ".kh/business/offers/2026/AN-2026-001.pdf".to_string()
            ]),
            2
        );
        assert_eq!(count(&[".kh/business/notes.md".to_string()]), 0);
    }

    #[test]
    fn format_finding_prints_a_github_annotation_without_repeating_the_path() {
        let f =
            |level, path: &str, message: &str, line| finding("a.yaml", level, path, message, line);
        assert_eq!(
            format_finding(&f(Level::Error, "totals", "bad", Some(3))),
            "::error file=a.yaml,line=3::totals: bad"
        );
        assert_eq!(
            format_finding(&f(Level::Warning, "doc", "doc: x", None)),
            "::warning file=a.yaml::doc: x"
        );
    }

    // ---- check-cli (pure part) -------------------------------------------------------------

    #[test]
    fn cli_passes_on_a_clean_repo_without_a_base() {
        let (lines, code) = run_check(&base(), &[], None, TODAY);
        assert_eq!(code, 0);
        assert_eq!(lines[0], NO_BASE_WARNING);
        assert_eq!(
            lines.last().unwrap(),
            "business check: 0 error(s), 0 warning(s)"
        );
    }

    #[test]
    fn cli_fails_when_an_issued_document_changed_since_the_base() {
        let mut now = base();
        now.get_mut(INVOICE).unwrap().push_str("# edited\n");
        let (lines, code) = run_check(&now, &[], Some(&base()), TODAY);
        assert_eq!(code, 1);
        assert!(
            lines
                .join("\n")
                .contains(&format!("::error file={INVOICE}"))
        );
    }

    #[test]
    fn cli_skips_the_frozen_file_rule_without_a_base_and_warns() {
        let mut now = base();
        now.get_mut(INVOICE).unwrap().push_str("# edited\n");
        let (lines, code) = run_check(&now, &[], None, TODAY);
        assert_eq!(code, 0);
        assert!(lines.join("\n").contains("::warning::"));
        assert!(is_zero_sha(&"0".repeat(40)) && is_zero_sha("0"));
        assert!(!is_zero_sha(&"f".repeat(40)) && !is_zero_sha(""));
    }

    #[test]
    fn cli_fails_on_a_tree_error() {
        let mut now = base();
        now.retain(|p, _| !p.starts_with(".kh/business/clients"));
        assert_eq!(run_check(&now, &[], None, TODAY).1, 1);
    }

    #[test]
    fn cli_treats_a_symlink_swap_of_an_issued_file_as_a_failure() {
        let mut now = base();
        now.remove(INVOICE);
        let (_, code) = run_check(&now, &[INVOICE.to_string()], Some(&base()), TODAY);
        assert_eq!(code, 1);
        assert_eq!(run_check(&base(), &[INVOICE.to_string()], None, TODAY).1, 1);
    }

    #[test]
    fn cli_reads_the_base_argument() {
        let argv: Vec<String> = ["--base", "abc"].iter().map(|s| s.to_string()).collect();
        assert_eq!(base_arg(&argv), Some("abc"));
        assert_eq!(base_arg(&[]), None);
        assert_eq!(base_arg(&["--base".to_string()]), None);
    }

    #[test]
    fn changes_from_base_lists_added_modified_and_deleted_business_files_only() {
        let mut now = base();
        now.insert(".kh/business/new.yaml".into(), "x".into());
        now.insert("README.md".into(), "x".into());
        now.remove(DRAFT);
        now.get_mut(INVOICE).unwrap().push('\n');
        assert_eq!(
            changes_from_base(&base(), &now),
            [
                change(ChangeStatus::Deleted, DRAFT),
                change(ChangeStatus::Modified, INVOICE),
                change(ChangeStatus::Added, ".kh/business/new.yaml"),
            ]
        );
    }

    #[test]
    #[ignore = "needs the SKILL.md and business-templates of the TS package, which are not in this repo"]
    fn scaffold_layout_passes_the_check_with_no_errors_and_no_warnings() {
        // check-seam.test.ts: the scaffold files (SKILL.md, business-check.yml,
        // VERFAHRENSDOKUMENTATION.md, .gitkeep files) checked with no findings at all.
        unimplemented!("scaffold templates are not part of the port");
    }

    mod issue_seam {
        use serde_json::to_value;

        use crate::formats::business::issue::{IssueContext, TextChanges, issue};
        use crate::formats::business::paths::draft_path;
        use crate::formats::business::records::{Draft, RecordKind, key_order};
        use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};

        use super::*;

        const ROOT: &str = ".kh/business";
        const TODAY: &str = "2026-10-27";
        const FIXTURE_DRAFT: &str = "01M5KA3Q00W16BGNTZ49EKRX27";
        const ENTRY: &str = "01M5KA3Q00W16BGNTZ49EKRX30";
        const TIME: &str = ".kh/business/time/2026-10.jsonl";

        fn check(files: &BTreeMap<String, String>, changes: Option<&[Change]>) -> Vec<Finding> {
            check_business_repo(&CheckInput {
                files,
                changes,
                symlinks: &[],
                today: TODAY,
            })
        }

        /// Applies the change set the way a commit would and lists it as git name-status.
        fn commit(
            files: &BTreeMap<String, String>,
            changes: &TextChanges,
        ) -> (BTreeMap<String, String>, Vec<Change>) {
            let mut next = files.clone();
            let mut list = Vec::new();
            for (path, content) in changes {
                let status = match content {
                    None => {
                        next.remove(path);
                        ChangeStatus::Deleted
                    }
                    Some(c) => {
                        let s = if files.contains_key(path) {
                            ChangeStatus::Modified
                        } else {
                            ChangeStatus::Added
                        };
                        next.insert(path.clone(), c.clone());
                        s
                    }
                };
                list.push(Change {
                    status,
                    path: path.clone(),
                });
            }
            (next, list)
        }

        fn numbers_in(files: &BTreeMap<String, String>, folder: &str) -> Vec<String> {
            let prefix = format!("{ROOT}/{folder}/");
            files
                .keys()
                .filter(|p| p.starts_with(&prefix) && p.ends_with(".yaml"))
                .map(|p| p[p.rfind('/').unwrap() + 1..p.len() - ".yaml".len()].to_string())
                .collect()
        }

        /// Writes the draft into the repo, issues it, commits the result and checks the commit.
        fn issue_and_check(
            mut files: BTreeMap<String, String>,
            draft: Draft,
        ) -> (String, BTreeMap<String, String>) {
            files.insert(
                draft_path(&draft.id),
                stringify_yaml(&to_value(&draft).unwrap(), &key_order(RecordKind::Draft)),
            );
            assert_eq!(check(&files, None), []);
            let repo = load_business_repo(&fixture_repo(), &[]);
            let folder = if draft.kind == "offer" {
                "offers"
            } else {
                "invoices"
            };
            let ctx = IssueContext {
                existing_numbers: numbers_in(&files, folder),
                profile: repo.profile.clone().unwrap(),
                client: repo.clients[0].clone(),
                credit_note_numbers: vec![],
                issue_date: TODAY.into(),
                time_files: files
                    .iter()
                    .filter(|(p, _)| p.starts_with(&format!("{ROOT}/time/")))
                    .map(|(p, t)| (p.clone(), t.clone()))
                    .collect(),
                client_log: files
                    .get(&format!("{ROOT}/clients/acme-gmbh/log.actionlog.md"))
                    .cloned(),
                tz: jiff::tz::TimeZone::system(),
                now_ms: jiff::civil::date(2026, 10, 27)
                    .at(10, 0, 0, 0)
                    .to_zoned(jiff::tz::TimeZone::system())
                    .unwrap()
                    .timestamp()
                    .as_millisecond(),
                project: None,
                draft,
            };
            let r = issue(&ctx).unwrap_or_else(|e| panic!("{e:?}"));
            let (next, list) = commit(&files, &r.changes);
            assert_eq!(check(&next, Some(&list)), []);
            (r.document.number, next)
        }

        fn fixture_draft() -> Draft {
            load_business_repo(&fixture_repo(), &[])
                .drafts
                .into_iter()
                .find(|d| d.id == FIXTURE_DRAFT)
                .unwrap()
        }

        fn start() -> BTreeMap<String, String> {
            let mut files = fixture_repo();
            files.remove(&draft_path(FIXTURE_DRAFT));
            files.get_mut(TIME).unwrap().push_str(&format!(
                "{{\"id\":\"{ENTRY}\",\"date\":\"2026-10-26\",\"minutes\":120,\"client\":\"acme-gmbh\",\"project\":\"website\",\"note\":\"Review\"}}\n"
            ));
            files
        }

        #[test]
        fn issue_output_passes_the_repo_check_for_an_invoice_then_its_credit_note() {
            let invoice = Draft {
                id: "01M5KA3Q00W16BGNTZ49EKRX31".into(),
                time_entries: Some(vec![ENTRY.into()]),
                ..fixture_draft()
            };
            let (number, files) = issue_and_check(start(), invoice.clone());
            assert_eq!(number, "RE-2026-0002");
            assert!(files[TIME].contains("\"invoice\":\"RE-2026-0002\""));
            let credit = Draft {
                id: "01M5KA3Q00W16BGNTZ49EKRX32".into(),
                kind: "credit-note".into(),
                corrects: Some(number),
                time_entries: None,
                ..invoice
            };
            assert_eq!(issue_and_check(files, credit).0, "RE-2026-0003");
        }

        #[test]
        fn issue_output_passes_the_repo_check_for_an_offer() {
            let offer = Draft {
                id: "01M5KA3Q00W16BGNTZ49EKRX33".into(),
                kind: "offer".into(),
                valid_until: Some("2026-11-30".into()),
                time_entries: None,
                service_period: None,
                ..fixture_draft()
            };
            assert_eq!(issue_and_check(start(), offer).0, "AN-2026-002");
        }
    }
}
