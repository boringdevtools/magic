//! Expense actions (REF formats/business/actions/expenses.ts): `save_expense`, `delete_expense`.
//! `FileChanges` of the TS original (text or binary content) is `FileChanges` here, also used
//! by `contracts.rs`.
//!
//! Owner: kh D2.

use std::collections::BTreeMap;

use serde_json::to_value;

use crate::formats::business::issue::{ActionOutput, TextChanges, refuse};
use crate::formats::business::paths::{
    ATTACHMENT_MAX_BYTES, RECEIPT_EXTENSIONS, expense_path, receipt_path,
};
use crate::formats::business::records::{Expense, RecordKind, key_order};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate::validate_expense;
use crate::formats::business::validate_kit::Res;
use crate::formats::business::yaml::stringify_yaml;

/// A file to write: text or binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileContent {
    Text(String),
    Bytes(Vec<u8>),
}

/// Files to write by repo-relative path; `None` deletes the file.
pub type FileChanges = BTreeMap<String, Option<FileContent>>;

/// `{ changes: FileChanges, message }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOutput {
    pub changes: FileChanges,
    pub message: String,
}

fn year_of(date: &str) -> &str {
    date.get(..4).unwrap_or(date)
}

/// The validator guarantees `receipt` is `<id>.<ext>`.
fn receipt_file(e: &Expense, receipt: &str) -> String {
    let ext = receipt.get(e.id.len() + 1..).unwrap_or("");
    receipt_path(year_of(&e.date), &e.id, ext)
}

/// Creates or replaces an expense; with `receipt` (`ext`, bytes), its bytes go into the same
/// commit as `expenses/<yyyy>/<id>.<ext>`. A receipt the expense no longer names is deleted.
pub fn save_expense(
    repo: &BusinessRepo,
    expense: &Expense,
    receipt: Option<(&str, &[u8])>,
) -> Res<FileOutput> {
    let mut record = expense.clone();
    if let Some((ext, bytes)) = receipt {
        if bytes.len() > ATTACHMENT_MAX_BYTES {
            return Err(refuse("receipt", "Receipts can be up to 10 MB."));
        }
        let ext = ext.to_lowercase();
        if !RECEIPT_EXTENSIONS.contains(&ext.as_str()) {
            return Err(refuse(
                "receipt",
                "Receipts must be PDF, JPG, PNG, WEBP or HEIC.",
            ));
        }
        let named = expense.receipt.clone().unwrap_or_default();
        let (stem, got_ext) = match named.rfind('.') {
            Some(d) => (named[..d].to_string(), named[d + 1..].to_lowercase()),
            None => {
                // `slice(0, -1)` and `slice(0)` with dot = -1.
                let mut chars: Vec<char> = named.chars().collect();
                chars.pop();
                (chars.into_iter().collect(), named.to_lowercase())
            }
        };
        if stem != expense.id || got_ext != ext {
            return Err(refuse(
                "receipt",
                format!("The receipt must be named {}.{ext}.", expense.id),
            ));
        }
        record.receipt = Some(format!("{}.{ext}", expense.id));
    }
    if let Some(c) = &record.client
        && !repo.clients.iter().any(|x| x.slug == *c)
    {
        return Err(refuse("client", format!("unknown client \"{c}\"")));
    }
    let checked = validate_expense(&to_value(&record).unwrap_or_default())?;
    let year = year_of(&checked.date).to_string();

    let mut changes = FileChanges::new();
    let old = repo.expenses.iter().find(|e| e.id == checked.id);
    // A name with no bytes must be the file already stored.
    if receipt.is_none()
        && checked.receipt.is_some()
        && old.and_then(|o| o.receipt.as_ref()) != checked.receipt.as_ref()
    {
        return Err(refuse("receipt", "Upload the receipt file."));
    }
    if let Some(old) = old {
        let old_year = year_of(&old.date);
        if let Some(old_receipt) = &old.receipt {
            let kept = receipt.is_none() && Some(old_receipt) == checked.receipt.as_ref();
            if kept && old_year != year {
                return Err(refuse(
                    "date",
                    "Upload the receipt again to move the expense to another year.",
                ));
            }
            if !kept {
                changes.insert(receipt_file(old, old_receipt), None);
            }
        }
        if old_year != year {
            changes.insert(expense_path(old_year, &old.id), None);
        }
    }
    let yaml = stringify_yaml(
        &to_value(&checked).unwrap_or_default(),
        &key_order(RecordKind::Expense),
    );
    changes.insert(
        expense_path(&year, &checked.id),
        Some(FileContent::Text(yaml)),
    );
    if let (Some((_, bytes)), Some(name)) = (receipt, &checked.receipt) {
        changes.insert(
            receipt_file(&checked, name),
            Some(FileContent::Bytes(bytes.to_vec())),
        );
    }
    Ok(FileOutput {
        message: format!("business: expense {} {}", checked.supplier, checked.date),
        changes,
    })
}

/// Removes the expense and its receipt in one commit.
pub fn delete_expense(repo: &BusinessRepo, id: &str) -> Res<ActionOutput> {
    let Some(e) = repo.expenses.iter().find(|e| e.id == id) else {
        return Err(refuse("id", "This expense does not exist any more."));
    };
    let mut changes = TextChanges::new();
    changes.insert(expense_path(year_of(&e.date), id), None);
    if let Some(r) = &e.receipt {
        changes.insert(receipt_file(e, r), None);
    }
    Ok(ActionOutput {
        changes,
        message: format!("business: delete expense {} {}", e.supplier, e.date),
    })
}

#[cfg(test)]
mod tests {
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};
    use crate::formats::business::yaml::parse_yaml;

    use super::*;

    const DIR: &str = ".kh/business/expenses";
    const ID: &str = "01M5AMBK0038DJQW16BGNTZ49F";

    fn expense() -> Expense {
        Expense {
            id: ID.into(),
            date: "2026-10-20".into(),
            supplier: "Bahn".into(),
            description: "Ticket".into(),
            category: "travel".into(),
            net: 9346,
            vat: 654,
            gross: 10000,
            vat_rate: "7".into(),
            client: Some("acme-gmbh".into()),
            project: None,
            receipt: None,
        }
    }

    fn with_receipt(ext: &str) -> Expense {
        Expense {
            receipt: Some(format!("{ID}.{ext}")),
            ..expense()
        }
    }

    fn repo_with(stored: Option<&Expense>, tree: &[String]) -> BusinessRepo {
        let mut files = fixture_repo();
        if let Some(s) = stored {
            files.insert(
                format!("{DIR}/{}/{}.yaml", &s.date[..4], s.id),
                serde_json::to_string(s).unwrap(),
            );
        }
        load_business_repo(&files, tree)
    }

    fn issues(r: Res<FileOutput>) -> Vec<(String, String)> {
        r.unwrap_err()
            .into_iter()
            .map(|i| (i.path, i.message))
            .collect()
    }

    fn one(path: &str, msg: &str) -> Vec<(String, String)> {
        vec![(path.into(), msg.into())]
    }

    const BYTES: &[u8] = &[1, 2, 3];

    #[test]
    fn refuses_a_receipt_over_10_mb_before_anything_else() {
        let big = vec![0u8; 10485761];
        let r = save_expense(
            &repo_with(None, &[]),
            &with_receipt("pdf"),
            Some(("pdf", &big)),
        );
        assert_eq!(issues(r), one("receipt", "Receipts can be up to 10 MB."));
    }

    #[test]
    fn accepts_a_receipt_of_exactly_10_mb() {
        let big = vec![0u8; 10485760];
        assert!(
            save_expense(
                &repo_with(None, &[]),
                &with_receipt("pdf"),
                Some(("pdf", &big))
            )
            .is_ok()
        );
    }

    #[test]
    fn refuses_a_receipt_of_another_type() {
        let r = save_expense(
            &repo_with(None, &[]),
            &with_receipt("exe"),
            Some(("exe", BYTES)),
        );
        assert_eq!(
            issues(r),
            one("receipt", "Receipts must be PDF, JPG, PNG, WEBP or HEIC.")
        );
    }

    #[test]
    fn refuses_a_receipt_name_that_is_not_id_ext() {
        let e = Expense {
            receipt: Some("scan.pdf".into()),
            ..expense()
        };
        assert!(save_expense(&repo_with(None, &[]), &e, Some(("pdf", BYTES))).is_err());
    }

    #[test]
    fn writes_the_yaml_and_the_receipt_bytes_extension_lower_cased() {
        let v = save_expense(
            &repo_with(None, &[]),
            &with_receipt("PNG"),
            Some(("PNG", BYTES)),
        )
        .unwrap();
        let keys: Vec<_> = v.changes.keys().cloned().collect();
        assert_eq!(
            keys,
            vec![
                format!("{DIR}/2026/{ID}.png"),
                format!("{DIR}/2026/{ID}.yaml")
            ]
        );
        assert_eq!(
            v.changes[&format!("{DIR}/2026/{ID}.png")],
            Some(FileContent::Bytes(BYTES.to_vec()))
        );
        let Some(FileContent::Text(yaml)) = &v.changes[&format!("{DIR}/2026/{ID}.yaml")] else {
            panic!("yaml")
        };
        let parsed = parse_yaml(yaml).unwrap();
        assert_eq!(parsed, to_value(with_receipt("png")).unwrap());
        assert!(yaml.starts_with(&format!("id: {ID}\ndate:")));
        assert_eq!(v.message, "business: expense Bahn 2026-10-20");
    }

    #[test]
    fn writes_the_yaml_alone_without_a_receipt() {
        let v = save_expense(&repo_with(None, &[]), &expense(), None).unwrap();
        assert_eq!(
            v.changes.keys().collect::<Vec<_>>(),
            vec![&format!("{DIR}/2026/{ID}.yaml")]
        );
    }

    #[test]
    fn refuses_a_receipt_name_without_its_file_unless_the_expense_already_had_it() {
        let want = one("receipt", "Upload the receipt file.");
        assert_eq!(
            issues(save_expense(
                &repo_with(None, &[]),
                &with_receipt("pdf"),
                None
            )),
            want
        );
        let stored = with_receipt("png");
        assert_eq!(
            issues(save_expense(
                &repo_with(Some(&stored), &[]),
                &with_receipt("pdf"),
                None
            )),
            want
        );
    }

    #[test]
    fn refuses_a_receipt_file_without_the_receipt_field() {
        assert!(save_expense(&repo_with(None, &[]), &expense(), Some(("pdf", BYTES))).is_err());
    }

    #[test]
    fn refuses_an_invalid_expense_and_an_unknown_client() {
        let r = repo_with(None, &[]);
        let bad = Expense {
            gross: 1,
            ..expense()
        };
        assert!(save_expense(&r, &bad, None).is_err());
        let nobody = Expense {
            client: Some("nobody".into()),
            ..expense()
        };
        assert!(save_expense(&r, &nobody, None).is_err());
    }

    #[test]
    fn deletes_the_old_receipt_when_the_extension_changes() {
        let stored = with_receipt("png");
        let r = repo_with(Some(&stored), &[format!("{DIR}/2026/{ID}.png")]);
        let v = save_expense(&r, &with_receipt("pdf"), Some(("pdf", BYTES))).unwrap();
        assert_eq!(v.changes[&format!("{DIR}/2026/{ID}.png")], None);
        assert_eq!(
            v.changes[&format!("{DIR}/2026/{ID}.pdf")],
            Some(FileContent::Bytes(BYTES.to_vec()))
        );
    }

    #[test]
    fn keeps_the_receipt_when_only_the_yaml_changes() {
        let stored = with_receipt("png");
        let r = repo_with(Some(&stored), &[format!("{DIR}/2026/{ID}.png")]);
        let changed = Expense {
            description: "Ticket Berlin".into(),
            ..stored
        };
        let v = save_expense(&r, &changed, None).unwrap();
        assert_eq!(
            v.changes.keys().collect::<Vec<_>>(),
            vec![&format!("{DIR}/2026/{ID}.yaml")]
        );
    }

    #[test]
    fn deletes_the_receipt_when_the_field_is_removed() {
        let stored = with_receipt("png");
        let v = save_expense(&repo_with(Some(&stored), &[]), &expense(), None).unwrap();
        assert_eq!(v.changes[&format!("{DIR}/2026/{ID}.png")], None);
    }

    #[test]
    fn moves_the_yaml_when_the_year_changes_and_refuses_to_strand_a_receipt() {
        let moved = Expense {
            date: "2027-01-02".into(),
            ..expense()
        };
        let v = save_expense(&repo_with(Some(&expense()), &[]), &moved, None).unwrap();
        assert_eq!(v.changes[&format!("{DIR}/2026/{ID}.yaml")], None);
        assert!(matches!(
            v.changes[&format!("{DIR}/2027/{ID}.yaml")],
            Some(FileContent::Text(_))
        ));
        let stored = with_receipt("png");
        let moved = Expense {
            date: "2027-01-02".into(),
            ..stored.clone()
        };
        assert_eq!(
            issues(save_expense(&repo_with(Some(&stored), &[]), &moved, None)),
            one(
                "date",
                "Upload the receipt again to move the expense to another year."
            )
        );
    }

    #[test]
    fn delete_removes_the_yaml_and_the_receipt() {
        let stored = with_receipt("png");
        let v = delete_expense(&repo_with(Some(&stored), &[]), ID).unwrap();
        assert_eq!(
            v.changes,
            TextChanges::from([
                (format!("{DIR}/2026/{ID}.yaml"), None),
                (format!("{DIR}/2026/{ID}.png"), None)
            ])
        );
        assert_eq!(v.message, "business: delete expense Bahn 2026-10-20");
    }

    #[test]
    fn delete_removes_only_the_yaml_without_a_receipt_and_refuses_an_unknown_id() {
        let v = delete_expense(&repo_with(Some(&expense()), &[]), ID).unwrap();
        assert_eq!(
            v.changes,
            TextChanges::from([(format!("{DIR}/2026/{ID}.yaml"), None)])
        );
        assert!(delete_expense(&repo_with(None, &[]), ID).is_err());
    }
}
