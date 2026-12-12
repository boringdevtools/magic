//! Contract actions (REF formats/business/actions/contracts.ts): `save_contract`,
//! `delete_contract`. Binary changes use `expenses::FileChanges`.
//!
//! Owner: kh D2.

use serde_json::to_value;

use super::expenses::{FileChanges, FileContent, FileOutput};
use crate::formats::business::issue::{ActionOutput, TextChanges, refuse};
use crate::formats::business::paths::{
    ATTACHMENT_MAX_BYTES, CONTRACT_EXTENSIONS, contract_file_path, contract_path,
};
use crate::formats::business::records::{Contract, RecordKind, key_order};
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate::validate_contract;
use crate::formats::business::validate_kit::Res;
use crate::formats::business::yaml::stringify_yaml;

/// Creates or replaces a contract; with `file`, the PDF goes into the same commit as
/// `clients/<slug>/contracts/<id>.pdf`. A file the contract no longer names is deleted.
pub fn save_contract(
    repo: &BusinessRepo,
    contract: &Contract,
    file: Option<&[u8]>,
) -> Res<FileOutput> {
    let mut record = contract.clone();
    if let Some(name) = &contract.file {
        let (stem, ext) = match name.rfind('.') {
            Some(d) => (name[..d].to_string(), name[d + 1..].to_lowercase()),
            None => {
                // `slice(0, -1)`; the extension is empty.
                let mut chars: Vec<char> = name.chars().collect();
                chars.pop();
                (chars.into_iter().collect(), String::new())
            }
        };
        if !CONTRACT_EXTENSIONS.contains(&ext.as_str()) {
            return Err(refuse("file", "Contract files must be PDF."));
        }
        record.file = Some(format!("{stem}.{ext}"));
    }
    if let Some(bytes) = file {
        if bytes.len() > ATTACHMENT_MAX_BYTES {
            return Err(refuse("file", "Contract files can be up to 10 MB."));
        }
        if record.file.as_deref() != Some(format!("{}.pdf", record.id).as_str()) {
            return Err(refuse(
                "file",
                format!("The contract file must be named {}.pdf.", record.id),
            ));
        }
    }
    if !repo.clients.iter().any(|c| c.slug == record.client) {
        return Err(refuse(
            "client",
            format!("unknown client \"{}\"", record.client),
        ));
    }
    let value = validate_contract(&to_value(&record).unwrap_or_default())?;

    let mut changes = FileChanges::new();
    let old = repo.contracts.iter().find(|c| c.id == value.id);
    if file.is_none()
        && value.file.is_some()
        && old.and_then(|o| o.file.as_ref()) != value.file.as_ref()
    {
        return Err(refuse("file", "Upload the contract file."));
    }
    if let Some(old) = old {
        if old.file.is_some() {
            let kept = file.is_none() && old.file == value.file;
            if kept && old.client != value.client {
                return Err(refuse(
                    "client",
                    "Upload the contract file again to move it to another client.",
                ));
            }
            if !kept {
                changes.insert(contract_file_path(&old.client, &old.id), None);
            }
        }
        if old.client != value.client {
            changes.insert(contract_path(&old.client, &old.id), None);
        }
    }
    let yaml = stringify_yaml(
        &to_value(&value).unwrap_or_default(),
        &key_order(RecordKind::Contract),
    );
    changes.insert(
        contract_path(&value.client, &value.id),
        Some(FileContent::Text(yaml)),
    );
    if let Some(bytes) = file {
        changes.insert(
            contract_file_path(&value.client, &value.id),
            Some(FileContent::Bytes(bytes.to_vec())),
        );
    }
    Ok(FileOutput {
        message: format!("business: contract {} for {}", value.title, value.client),
        changes,
    })
}

/// Removes the contract and its file in one commit.
pub fn delete_contract(repo: &BusinessRepo, client: &str, id: &str) -> Res<ActionOutput> {
    let Some(c) = repo
        .contracts
        .iter()
        .find(|c| c.client == client && c.id == id)
    else {
        return Err(refuse("id", "This contract does not exist any more."));
    };
    let mut changes = TextChanges::new();
    changes.insert(contract_path(client, id), None);
    if c.file.is_some() {
        changes.insert(contract_file_path(client, id), None);
    }
    Ok(ActionOutput {
        changes,
        message: format!("business: delete contract {} for {client}", c.title),
    })
}

#[cfg(test)]
mod tests {
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};
    use crate::formats::business::yaml::parse_yaml;

    use super::*;

    const DIR: &str = ".kh/business/clients/acme-gmbh/contracts";
    const ID: &str = "01M5AMBK0038DJQW16BGNTZ49F";
    const BYTES: &[u8] = &[37, 80, 68, 70];

    fn contract() -> Contract {
        Contract {
            id: ID.into(),
            client: "acme-gmbh".into(),
            kind: "nda".into(),
            title: "NDA".into(),
            start: "2026-11-01".into(),
            end: Some("2027-10-31".into()),
            notice_period_days: Some(30),
            renewal_date: None,
            file: None,
        }
    }

    fn with_file(name: &str) -> Contract {
        Contract {
            file: Some(name.into()),
            ..contract()
        }
    }

    fn repo_with(stored: Option<&Contract>) -> BusinessRepo {
        let mut files = fixture_repo();
        if let Some(s) = stored {
            files.insert(
                format!("{DIR}/{}.yaml", s.id),
                serde_json::to_string(s).unwrap(),
            );
        }
        load_business_repo(&files, &[])
    }

    fn issues(r: Res<FileOutput>) -> Vec<(String, String)> {
        r.unwrap_err()
            .into_iter()
            .map(|i| (i.path, i.message))
            .collect()
    }

    #[test]
    fn refuses_a_file_over_10_mb() {
        let big = vec![0u8; 10485761];
        let r = save_contract(
            &repo_with(None),
            &with_file(&format!("{ID}.pdf")),
            Some(&big),
        );
        assert_eq!(
            issues(r),
            vec![("file".into(), "Contract files can be up to 10 MB.".into())]
        );
    }

    #[test]
    fn refuses_a_file_that_is_not_a_pdf() {
        let r = save_contract(
            &repo_with(None),
            &with_file(&format!("{ID}.docx")),
            Some(BYTES),
        );
        assert_eq!(
            issues(r),
            vec![("file".into(), "Contract files must be PDF.".into())]
        );
    }

    #[test]
    fn writes_the_yaml_and_the_pdf() {
        let v = save_contract(
            &repo_with(None),
            &with_file(&format!("{ID}.PDF")),
            Some(BYTES),
        )
        .unwrap();
        assert_eq!(
            v.changes[&format!("{DIR}/{ID}.pdf")],
            Some(FileContent::Bytes(BYTES.to_vec()))
        );
        let Some(FileContent::Text(yaml)) = &v.changes[&format!("{DIR}/{ID}.yaml")] else {
            panic!("yaml")
        };
        assert_eq!(
            parse_yaml(yaml).unwrap(),
            to_value(with_file(&format!("{ID}.pdf"))).unwrap()
        );
        assert_eq!(v.message, "business: contract NDA for acme-gmbh");
    }

    #[test]
    fn refuses_a_wrong_name_a_file_without_the_field_and_an_unknown_client() {
        let r = repo_with(None);
        assert!(save_contract(&r, &with_file("nda.pdf"), Some(BYTES)).is_err());
        assert!(save_contract(&r, &contract(), Some(BYTES)).is_err());
        let nobody = Contract {
            client: "nobody".into(),
            ..contract()
        };
        assert!(save_contract(&r, &nobody, None).is_err());
    }

    #[test]
    fn refuses_a_file_name_without_its_file_unless_the_contract_already_had_it() {
        let name = format!("{ID}.pdf");
        assert_eq!(
            issues(save_contract(&repo_with(None), &with_file(&name), None)),
            vec![("file".into(), "Upload the contract file.".into())]
        );
        let stored = with_file(&name);
        let renamed = Contract {
            title: "NDA 2".into(),
            ..stored.clone()
        };
        assert!(save_contract(&repo_with(Some(&stored)), &renamed, None).is_ok());
    }

    #[test]
    fn deletes_the_file_when_the_field_is_removed() {
        let stored = with_file(&format!("{ID}.pdf"));
        let v = save_contract(&repo_with(Some(&stored)), &contract(), None).unwrap();
        assert_eq!(v.changes.len(), 2);
        assert!(matches!(
            v.changes[&format!("{DIR}/{ID}.yaml")],
            Some(FileContent::Text(_))
        ));
        assert_eq!(v.changes[&format!("{DIR}/{ID}.pdf")], None);
    }

    #[test]
    fn delete_removes_the_yaml_and_the_file() {
        let stored = with_file(&format!("{ID}.pdf"));
        let v = delete_contract(&repo_with(Some(&stored)), "acme-gmbh", ID).unwrap();
        assert_eq!(
            v.changes,
            TextChanges::from([
                (format!("{DIR}/{ID}.yaml"), None),
                (format!("{DIR}/{ID}.pdf"), None)
            ])
        );
        assert_eq!(v.message, "business: delete contract NDA for acme-gmbh");
    }

    #[test]
    fn delete_refuses_an_unknown_contract() {
        assert!(delete_contract(&repo_with(None), "acme-gmbh", ID).is_err());
    }
}
