//! `kh repo list|use|current`: palette.json's repository, shared with the palette. Owner: T0.

use palette_kaihuman::config::{Settings, is_repo_name};
use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::Outcome;
use palette_kaihuman::plugin::now_ms;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Known repositories (palette.json), plus the token's with --remote
    List {
        /// Also ask GitHub for the repositories the token can see
        #[arg(long)]
        remote: bool,
    },
    /// Make owner/name the current repository (checked against GitHub when logged in)
    Use { repo: String },
    /// The current repository (exit 5 when none)
    Current,
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let mut settings = Settings::load(&cx.env);
    match args.cmd {
        Verb::List { remote } => {
            let current = settings.repo();
            let mut names = settings.known_repos();
            if remote {
                let any = names.first().cloned().unwrap_or_else(|| "x/x".into());
                for r in cx.client(&any)?.user_repos().map_err(KhError::Other)? {
                    if !names.contains(&r.full_name) {
                        names.push(r.full_name);
                    }
                }
            }
            let items: Vec<_> = names
                .into_iter()
                .map(|r| {
                    serde_json::json!({
                        "kind": "repo", "repo": r, "current": current.as_deref() == Some(&r),
                    })
                })
                .collect();
            cx.out.list(&items, &["repo", "current"]);
            Ok(())
        }
        Verb::Use { repo } => {
            if !is_repo_name(&repo) {
                return Err(KhError::Usage(format!(
                    "{repo}: not an owner/name repository"
                )));
            }
            if let Ok(client) = cx.client(&repo) {
                client
                    .can_read_repo()
                    .map_err(|e| match super::auth::login_error(e) {
                        // the token works but cannot see this repository
                        KhError::Auth(m) if m.contains("cannot see it") => KhError::NotFound(m),
                        other => other,
                    })?;
            }
            settings.use_repo(&repo, now_ms());
            if !cx.g.dry_run {
                settings.save(&cx.env).map_err(KhError::Other)?;
            }
            cx.out.outcome(&Outcome::new("repo.use").with("repo", repo));
            Ok(())
        }
        Verb::Current => match settings.repo() {
            Some(r) => {
                cx.out.object(&serde_json::json!({"repo": r}));
                Ok(())
            }
            None => Err(KhError::NotFound(
                "no current repository: kh repo use owner/name".into(),
            )),
        },
    }
}
