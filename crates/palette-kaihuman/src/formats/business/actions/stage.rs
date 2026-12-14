//! Client pipeline stage (REF formats/business/actions/stage.ts): `set_client_stage`. All of
//! stage.ts.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use crate::formats::business::issue::{Action, ActionOutput, TextChanges, refuse};
use crate::formats::business::paths::client_dir;
use crate::formats::business::repo::BusinessRepo;
use crate::formats::business::validate::validate_client;
use crate::formats::business::yaml::{YamlEdit, edit_yaml, parse_yaml};

/// Moves a client to another pipeline stage. `text` is the current `client.yaml`; only its
/// `stage` value changes, so comments and hand-made order survive.
pub fn set_client_stage(repo: &BusinessRepo, slug: &str, stage: &str, text: &str) -> Action {
    let Some(client) = repo.clients.iter().find(|c| c.slug == slug) else {
        return Err(refuse("client", format!("unknown client \"{slug}\"")));
    };
    if client.stage == stage {
        return Err(refuse("stage", format!("{slug} is already {stage}.")));
    }
    let edited = edit_yaml(
        text,
        &[YamlEdit {
            path: &["stage"],
            value: stage,
        }],
    )?;
    validate_client(&parse_yaml(&edited)?, slug)?;
    Ok(ActionOutput {
        changes: TextChanges::from([(format!("{}/client.yaml", client_dir(slug)), Some(edited))]),
        message: format!("business: {slug} → {stage}"),
    })
}

#[cfg(test)]
mod tests {
    use crate::formats::business::repo::{fixture::fixture_repo, load_business_repo};

    use super::*;

    const PATH: &str = ".kh/business/clients/acme-gmbh/client.yaml";

    #[test]
    fn changes_only_the_stage_line_of_a_hand_edited_file() {
        let files = fixture_repo();
        let repo = load_business_repo(&files, &[]);
        let text = &files[PATH];
        let edited = format!(
            "# Our biggest client\n{}",
            text.replace(
                "  street: Hauptstrasse 5\n  postcode: \"80331\"\n",
                "  postcode: \"80331\" # HQ\n  street: Hauptstrasse 5\n",
            )
            .replace("stage: active", "stage: active # since 2025")
        );
        let out = set_client_stage(&repo, "acme-gmbh", "past", &edited).unwrap();
        assert_eq!(
            out.changes,
            TextChanges::from([(
                PATH.to_string(),
                Some(edited.replace("stage: active # since 2025", "stage: past # since 2025"))
            )])
        );
        assert_eq!(out.message, "business: acme-gmbh → past");
    }

    #[test]
    fn refuses_same_stage_unknown_client_and_invalid_file() {
        let files = fixture_repo();
        let repo = load_business_repo(&files, &[]);
        let text = &files[PATH];
        assert_eq!(
            set_client_stage(&repo, "acme-gmbh", "active", text).unwrap_err(),
            refuse("stage", "acme-gmbh is already active.")
        );
        assert!(set_client_stage(&repo, "nobody", "past", text).is_err());
        assert!(set_client_stage(&repo, "acme-gmbh", "past", "name: [").is_err());
        assert!(
            set_client_stage(&repo, "acme-gmbh", "past", &format!("{text}bogus: 1\n")).is_err()
        );
    }
}
