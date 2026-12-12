//! What a year's export for the Steuerberater contains (REF formats/business/year-export.ts:
//! `contract_active_in`, `year_export_paths`, `year_export_summaries`) and the pure part of the
//! console's `lib/business/year-export.ts`: the zip entries and `SHA256SUMS` from the files
//! already read (`year_export_entries`, `build_year_export_zip`). Fetching the files from
//! GitHub (head commit, tree, blobs, progress) is not ported; it becomes an op.
//!
//! Owner: kh D2. Deviation: summaries are an ordered `Vec<(path, text)>`; sorting compares
//! bytes where TS uses `localeCompare`/UTF-16 order (same for these ASCII paths).

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::DateTime;
use sha2::{Digest, Sha256};

use super::csv::{expenses_csv, invoice_csv_rows, invoices_csv, payments_csv, vat_csv};
use super::paths::{
    BUSINESS_ROOT, BusinessPath, classify_business_path, client_dir, contract_file_path,
    contract_path,
};
use super::records::Contract;
use super::repo::BusinessRepo;
use super::vat::vat_summary;
use super::zip::{ZipEntry, zip_store};

/// Message when GitHub truncated the tree (the fetching op raises it).
pub const TOO_LARGE: &str = "The repository is too large to export in one go.";

/// Overlaps the year: starts by its last day and has no end or ends on or after its first.
pub fn contract_active_in(contract: &Contract, year: &str) -> bool {
    contract.start.as_str() <= format!("{year}-12-31").as_str()
        && contract
            .end
            .as_deref()
            .is_none_or(|e| e.is_empty() || e >= format!("{year}-01-01").as_str())
}

fn issued_folder(path: &str) -> Option<&str> {
    let rest = path.get(BUSINESS_ROOT.len() + 1..)?;
    let parts: Vec<&str> = rest.split('/').collect();
    (parts.len() == 3 && (parts[0] == "invoices" || parts[0] == "offers")).then(|| parts[1])
}

/// Repo-relative paths of everything the year's export holds, sorted and without duplicates.
pub fn year_export_paths(repo: &BusinessRepo, tree: &[String], year: &str) -> Vec<String> {
    let in_tree: BTreeSet<&str> = tree.iter().map(String::as_str).collect();
    let mut out: BTreeSet<String> = BTreeSet::new();
    let year_dash = format!("{year}-");

    for path in &in_tree {
        match classify_business_path(path) {
            BusinessPath::Profile => {
                out.insert((*path).to_string());
            }
            BusinessPath::Meta => {
                if *path == format!("{BUSINESS_ROOT}/VERFAHRENSDOKUMENTATION.md") {
                    out.insert((*path).to_string());
                }
            }
            // Contract PDFs are artifacts too; they come in below with their contract.
            BusinessPath::Issued { .. } | BusinessPath::Artifact { .. } => {
                if issued_folder(path) == Some(year) {
                    out.insert((*path).to_string());
                }
            }
            BusinessPath::Expense { .. } | BusinessPath::Receipt => {
                if path.starts_with(&format!("{BUSINESS_ROOT}/expenses/{year}/")) {
                    out.insert((*path).to_string());
                }
            }
            BusinessPath::Payments { year: y } => {
                if y.to_string() == year {
                    out.insert((*path).to_string());
                }
            }
            BusinessPath::Time { month } if month.starts_with(&year_dash) => {
                out.insert((*path).to_string());
            }
            _ => {}
        }
    }

    let mut clients: BTreeSet<&str> = BTreeSet::new();
    for l in &repo.issued {
        if issued_folder(&l.path) == Some(year) {
            clients.insert(&l.doc.client);
        }
    }
    for e in &repo.expenses {
        if let Some(c) = e.client.as_deref().filter(|c| !c.is_empty())
            && e.date.starts_with(&year_dash)
        {
            clients.insert(c);
        }
    }
    for t in &repo.time {
        if t.date.starts_with(&year_dash) {
            clients.insert(&t.client);
        }
    }

    let mut add_if_present = |path: String| {
        if in_tree.contains(path.as_str()) {
            out.insert(path);
        }
    };
    for slug in &clients {
        add_if_present(format!("{}/client.yaml", client_dir(slug)));
    }
    for c in &repo.contracts {
        if !clients.contains(c.client.as_str()) || !contract_active_in(c, year) {
            continue;
        }
        add_if_present(contract_path(&c.client, &c.id));
        add_if_present(contract_file_path(&c.client, &c.id));
    }
    out.into_iter().collect()
}

/// Today as `yyyy-mm-dd` in the local time zone.
pub fn local_today() -> String {
    jiff::Zoned::now().date().strftime("%Y-%m-%d").to_string()
}

/// The CSVs and README under `summary/`, in this order; paid and open amounts are those known
/// on `generated`.
pub fn year_export_summaries(
    repo: &BusinessRepo,
    year: &str,
    generated: &str,
) -> Result<Vec<(String, String)>, String> {
    let year_dash = format!("{year}-");
    let in_year = |d: &str| d.starts_with(&year_dash);
    let mut periods: Vec<String> = (1..=12).map(|i| format!("{year}-{i:02}")).collect();
    periods.extend((1..=4).map(|q| format!("{year}-Q{q}")));
    periods.push(year.to_string());
    let summaries = periods
        .iter()
        .map(|p| vat_summary(repo, p))
        .collect::<Result<Vec<_>, _>>()?;
    let small = repo
        .profile
        .as_ref()
        .is_some_and(|p| p.vat_regime == "small-business");
    let vat = if small {
        "No VAT: small-business regime (§19 UStG).".to_string()
    } else {
        let basis = match repo.profile.as_ref().and_then(|p| p.vat_basis.as_deref()) {
            Some("cash") => "Ist (cash)",
            _ => "Soll (accrual)",
        };
        format!("VAT basis: {basis}")
    };
    let readme = [
        format!(
            "Business: {}",
            repo.profile
                .as_ref()
                .map_or("(no business.yaml)", |p| p.name.as_str())
        ),
        format!("Year: {year}"),
        format!("Generated: {generated}"),
        vat,
        String::new(),
        "Included:".to_string(),
        "- business.yaml and VERFAHRENSDOKUMENTATION.md".to_string(),
        format!("- offers/{year}/ and invoices/{year}/: issued documents (YAML, PDF, XML, SHA-256)"),
        format!("- expenses/{year}/: expenses and their receipts"),
        format!("- payments/{year}.jsonl and time/{year}-*.jsonl"),
        format!(
            "- clients/: the client.yaml of every client named in {year}, and their contracts active in {year}"
        ),
        "- summary/invoices.csv, payments.csv, expenses.csv, vat.csv (months, quarters, year)"
            .to_string(),
        "- SHA256SUMS: the SHA-256 of every other file in this archive".to_string(),
        String::new(),
        format!("Paid and open amounts as of {generated}, not as of the end of {year}."),
        "CSV files: UTF-8 with BOM, \";\" separator, decimal comma.".to_string(),
        String::new(),
    ]
    .join("\n");

    let mut payments: Vec<_> = repo
        .payments
        .iter()
        .filter(|p| in_year(&p.date))
        .cloned()
        .collect();
    payments.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.id.cmp(&b.id)));
    let mut expenses: Vec<_> = repo
        .expenses
        .iter()
        .filter(|e| in_year(&e.date))
        .cloned()
        .collect();
    expenses.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.id.cmp(&b.id)));
    let year_num: i64 = year.parse().map_err(|_| format!("Invalid year: {year}"))?;
    Ok(vec![
        (
            "summary/invoices.csv".into(),
            invoices_csv(&invoice_csv_rows(repo, year_num)),
        ),
        ("summary/payments.csv".into(), payments_csv(&payments)),
        ("summary/expenses.csv".into(), expenses_csv(&expenses)),
        ("summary/vat.csv".into(), vat_csv(&summaries)),
        ("summary/README.txt".into(), readme),
    ])
}

/// Paths in the zip drop the `.kh/business/` prefix, so it opens on `invoices/`, `expenses/`...
fn zip_path(path: &str) -> &str {
    path.get(BUSINESS_ROOT.len() + 1..).unwrap_or(path)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The zip entries of an export: `paths` (as `year_export_paths` lists them) read from `files`,
/// then the summaries, then `SHA256SUMS` (the SHA-256 of every other entry, sorted by path).
/// A path with no file is `Err("Could not read <path>.")`, so there is never a partial zip.
pub fn year_export_entries(
    paths: &[String],
    files: &BTreeMap<String, Vec<u8>>,
    summaries: &[(String, String)],
    modified: Option<DateTime>,
) -> Result<Vec<ZipEntry>, String> {
    let mut entries = Vec::with_capacity(paths.len() + summaries.len() + 1);
    for path in paths {
        let bytes = files
            .get(path)
            .ok_or_else(|| format!("Could not read {path}."))?;
        entries.push(ZipEntry {
            path: zip_path(path).to_string(),
            bytes: bytes.clone(),
            modified,
        });
    }
    for (path, text) in summaries {
        entries.push(ZipEntry {
            path: path.clone(),
            bytes: text.as_bytes().to_vec(),
            modified,
        });
    }
    let mut sums: Vec<(String, String)> = entries
        .iter()
        .map(|e| (e.path.clone(), sha256_hex(&e.bytes)))
        .collect();
    sums.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    entries.push(ZipEntry {
        path: "SHA256SUMS".into(),
        bytes: sums
            .iter()
            .map(|(p, s)| format!("{s}  {p}\n"))
            .collect::<String>()
            .into_bytes(),
        modified,
    });
    Ok(entries)
}

/// `year_export_entries` as a store-only zip.
pub fn build_year_export_zip(
    paths: &[String],
    files: &BTreeMap<String, Vec<u8>>,
    summaries: &[(String, String)],
    modified: Option<DateTime>,
) -> Result<Vec<u8>, String> {
    zip_store(&year_export_entries(paths, files, summaries, modified)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};
    use crate::formats::business::zip::unzip_stored;

    const R: &str = ".kh/business";
    const OLD_CONTRACT: &str = "01M52X5E00EKRX27CHPV05AFMT";
    const NEXT_CONTRACT: &str = "01M52X5E00EKRX27CHPV05AFMV";
    const BETA_EXPENSE: &str = "01M55FJ500NTZ49EKRX27CHPV1";
    const GAMMA_EXPENSE: &str = "01JZZZZZZZZZZZZZZZZZZZZZZZ";

    fn contract(id: &str, start: &str, end: Option<&str>) -> String {
        let end = end.map_or(String::new(), |e| format!("end: \"{e}\"\n"));
        format!(
            "id: {id}\nclient: acme-gmbh\nkind: nda\ntitle: Old\nstart: \"{start}\"\n{end}file: {id}.pdf\n"
        )
    }

    fn expense(id: &str, date: &str, client: &str) -> String {
        format!(
            "id: {id}\ndate: \"{date}\"\nsupplier: S\ndescription: D\ncategory: travel\nnet: 100\nvat: 19\ngross: 119\nvat_rate: \"19\"\nclient: {client}\nreceipt: {id}.pdf\n"
        )
    }

    fn client(slug: &str) -> String {
        format!(
            "slug: {slug}\nname: {slug}\naddress:\n  street: S 1\n  postcode: \"10115\"\n  city: Berlin\n  country: DE\ncontacts: []\nstage: active\n"
        )
    }

    fn files_and_tree() -> (BTreeMap<String, String>, Vec<String>) {
        let mut files = fixture_repo();
        let mut put = |p: String, c: String| {
            files.insert(p, c);
        };
        put(
            format!("{R}/clients/acme-gmbh/contracts/{OLD_CONTRACT}.yaml"),
            contract(OLD_CONTRACT, "2024-01-01", Some("2025-12-31")),
        );
        put(
            format!("{R}/clients/acme-gmbh/contracts/{NEXT_CONTRACT}.yaml"),
            contract(NEXT_CONTRACT, "2027-01-01", None),
        );
        put(
            format!("{R}/expenses/2026/{BETA_EXPENSE}.yaml"),
            expense(BETA_EXPENSE, "2026-03-01", "beta-ag"),
        );
        put(
            format!("{R}/expenses/2025/{GAMMA_EXPENSE}.yaml"),
            expense(GAMMA_EXPENSE, "2025-03-01", "gamma"),
        );
        put(
            format!("{R}/clients/beta-ag/client.yaml"),
            client("beta-ag"),
        );
        put(format!("{R}/clients/gamma/client.yaml"), client("gamma"));
        let mut tree: Vec<String> = files.keys().cloned().collect();
        for extra in [
            "VERFAHRENSDOKUMENTATION.md".to_string(),
            "SKILL.md".to_string(),
            ".tools/check.mjs".to_string(),
            "invoices/2026/RE-2026-0001.pdf".to_string(),
            "invoices/2026/RE-2026-0001.xml".to_string(),
            "invoices/2026/RE-2026-0001.sha256".to_string(),
            "invoices/2025/RE-2025-0009.yaml".to_string(),
            "invoices/2025/RE-2025-0009.pdf".to_string(),
            "invoices/.gitkeep".to_string(),
            format!("expenses/2026/{BETA_EXPENSE}.pdf"),
            format!("expenses/2025/{GAMMA_EXPENSE}.pdf"),
            "payments/2025.jsonl".to_string(),
            "time/2025-12.jsonl".to_string(),
            "time/running.yaml".to_string(),
            "clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.pdf".to_string(),
            format!("clients/acme-gmbh/contracts/{OLD_CONTRACT}.pdf"),
            "clients/acme-gmbh/notes.md".to_string(),
        ] {
            tree.push(format!("{R}/{extra}"));
        }
        tree.push("README.md".into());
        (files, tree)
    }

    fn repo_and_tree() -> (BusinessRepo, Vec<String>, BTreeMap<String, String>) {
        let (files, tree) = files_and_tree();
        (load_business_repo(&files, &tree), tree, files)
    }

    #[test]
    fn picks_the_years_records_attachments_named_clients_and_their_active_contracts() {
        let (repo, mut tree, _) = repo_and_tree();
        tree.reverse();
        let want: Vec<String> = [
            "VERFAHRENSDOKUMENTATION.md",
            "business.yaml",
            "clients/acme-gmbh/client.yaml",
            "clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.pdf",
            "clients/acme-gmbh/contracts/01M52X5E00EKRX27CHPV05AFMS.yaml",
            "clients/beta-ag/client.yaml",
            "expenses/2026/01M55FJ500NTZ49EKRX27CHPV0.yaml",
            &format!("expenses/2026/{BETA_EXPENSE}.pdf"),
            &format!("expenses/2026/{BETA_EXPENSE}.yaml"),
            "invoices/2026/RE-2026-0001.pdf",
            "invoices/2026/RE-2026-0001.sha256",
            "invoices/2026/RE-2026-0001.xml",
            "invoices/2026/RE-2026-0001.yaml",
            "offers/2026/AN-2026-001.yaml",
            "payments/2026.jsonl",
            "time/2026-10.jsonl",
        ]
        .iter()
        .map(|p| format!("{R}/{p}"))
        .collect();
        assert_eq!(year_export_paths(&repo, &tree, "2026"), want);
    }

    #[test]
    fn includes_a_contract_that_ended_inside_the_year_with_its_file() {
        let (repo, tree, _) = repo_and_tree();
        let paths = year_export_paths(&repo, &tree, "2025");
        assert!(paths.contains(&format!("{R}/clients/gamma/client.yaml")));
        // acme is not named by any 2025 record, so none of its contracts are included.
        assert!(!paths.iter().any(|p| p.contains("acme-gmbh")));
        assert!(paths.contains(&format!("{R}/invoices/2025/RE-2025-0009.pdf")));
        assert!(paths.contains(&format!("{R}/time/2025-12.jsonl")));
    }

    #[test]
    fn contract_active_in_when_the_contract_overlaps_the_year() {
        let c = |start: &str, end: Option<&str>| Contract {
            id: String::new(),
            client: String::new(),
            kind: String::new(),
            title: String::new(),
            start: start.into(),
            end: end.map(Into::into),
            notice_period_days: None,
            renewal_date: None,
            file: None,
        };
        assert!(contract_active_in(&c("2026-12-31", None), "2026"));
        assert!(contract_active_in(
            &c("2020-01-01", Some("2026-01-01")),
            "2026"
        ));
        assert!(contract_active_in(&c("2020-01-01", None), "2026"));
        assert!(!contract_active_in(&c("2027-01-01", None), "2026"));
        assert!(!contract_active_in(
            &c("2020-01-01", Some("2025-12-31")),
            "2026"
        ));
    }

    #[test]
    fn summaries_write_the_four_csvs_and_a_readme() {
        let (repo, _, _) = repo_and_tree();
        let s: BTreeMap<_, _> = year_export_summaries(&repo, "2026", "2026-11-02")
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(
            s.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "summary/README.txt",
                "summary/expenses.csv",
                "summary/invoices.csv",
                "summary/payments.csv",
                "summary/vat.csv"
            ]
        );
        assert!(s["summary/invoices.csv"].contains("RE-2026-0001;Rechnung;2026-10-26"));
        // The Rust fixture's payment is 847,88 (the TS fixture's 1001,38).
        assert!(s["summary/payments.csv"].contains("2026-11-05;RE-2026-0001;847,88"));
        let expenses: Vec<&str> = s["summary/expenses.csv"]
            .trim_start_matches('\u{feff}')
            .split("\r\n")
            .collect();
        assert!(expenses[1].starts_with("2026-03-01;"));
        assert!(expenses[2].starts_with("2026-10-03;"));
        // 12 months, 4 quarters and the year, plus the header and the final empty line.
        assert_eq!(s["summary/vat.csv"].split("\r\n").count(), 19);
    }

    #[test]
    fn readme_names_the_business_year_generation_date_and_vat_basis() {
        let (repo, _, _) = repo_and_tree();
        let s = year_export_summaries(&repo, "2026", "2026-11-02").unwrap();
        let readme = &s.iter().find(|(p, _)| p == "summary/README.txt").unwrap().1;
        for want in [
            "Jana Beispiel",
            "2026",
            "Generated: 2026-11-02",
            "Paid and open amounts as of 2026-11-02",
            "VAT basis: Soll (accrual)",
            "SHA256SUMS",
        ] {
            assert!(readme.contains(want), "{want}");
        }
    }

    #[test]
    fn readme_says_when_the_small_business_regime_applies() {
        let (mut files, tree) = files_and_tree();
        let p = format!("{R}/business.yaml");
        let text = files[&p].replace("vat_regime: regular", "vat_regime: small-business");
        files.insert(p, text);
        let small = load_business_repo(&files, &tree);
        let s = year_export_summaries(&small, "2026", "2026-11-02").unwrap();
        assert!(
            s.iter()
                .any(|(_, t)| t.contains("No VAT: small-business regime (§19 UStG)."))
        );
    }

    type Export = (
        Vec<String>,
        BTreeMap<String, Vec<u8>>,
        Vec<(String, String)>,
    );

    fn export() -> Export {
        let (repo, tree, _) = repo_and_tree();
        let paths: Vec<String> = year_export_paths(&repo, &tree, "2026")
            .into_iter()
            .collect();
        let files = paths
            .iter()
            .map(|p| (p.clone(), format!("content of {p}").into_bytes()))
            .collect();
        let summaries = year_export_summaries(&repo, "2026", "2026-11-02").unwrap();
        (paths, files, summaries)
    }

    #[test]
    fn zip_holds_every_path_without_the_root_and_the_summaries() {
        let (paths, files, summaries) = export();
        let zip = build_year_export_zip(&paths, &files, &summaries, None).unwrap();
        let got: BTreeMap<_, _> = unzip_stored(&zip).into_iter().collect();
        assert_eq!(
            String::from_utf8(got["invoices/2026/RE-2026-0001.pdf"].clone()).unwrap(),
            format!("content of {R}/invoices/2026/RE-2026-0001.pdf")
        );
        assert!(got.contains_key("summary/vat.csv"));
        assert!(
            !got.keys()
                .any(|k| k.contains("drafts") || k.contains("2025"))
        );
        // 16 files + 5 summaries + SHA256SUMS.
        assert_eq!(got.len(), 22);
    }

    #[test]
    fn sha256sums_lists_every_other_entry_sorted_by_path() {
        let (paths, files, summaries) = export();
        let zip = build_year_export_zip(&paths, &files, &summaries, None).unwrap();
        let entries = unzip_stored(&zip);
        let sums = String::from_utf8(
            entries
                .iter()
                .find(|(n, _)| n == "SHA256SUMS")
                .unwrap()
                .1
                .clone(),
        )
        .unwrap();
        let mut expected: Vec<String> = entries
            .iter()
            .filter(|(n, _)| n != "SHA256SUMS")
            .map(|(n, b)| format!("{}  {n}", sha256_hex(b)))
            .collect();
        expected.sort_by(|a, b| a[66..].cmp(&b[66..]));
        assert_eq!(expected.len(), 21);
        assert_eq!(sums, format!("{}\n", expected.join("\n")));
        // Known answer: sha256("abc").
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_missing_file_names_the_path_and_builds_nothing() {
        let (paths, mut files, summaries) = export();
        let failing = format!("{R}/invoices/2026/RE-2026-0001.pdf");
        files.remove(&failing);
        assert_eq!(
            build_year_export_zip(&paths, &files, &summaries, None),
            Err(format!("Could not read {failing}."))
        );
    }
}
