//! `kh share create|list|revoke|sync`: encrypted share links for issued PDFs. Owner: E2
//! (docs/plans/kh-cli-plan.md section 7). Logic in `palette_kaihuman::ops::share`.
//!
//! Service: `KH_SHARE_URL` (its https origin; plain http only for a loopback host), else
//! docs.kaihuman.com. The worker authenticates with the GitHub token. These commands talk to
//! the service, so `--dry-run` is refused instead of uploading or revoking for real.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::share::{self, DEFAULT_SHARE_URL, HttpShareApi};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Upload an issued document's PDF encrypted and record the link (prints the URL)
    Create {
        /// Document number, e.g. RE-2026-0001
        number: String,
        /// Last day the link works (YYYY-MM-DD, through its end in UTC)
        #[arg(long, value_name = "DAY")]
        expires: Option<String>,
    },
    /// Links recorded in links.jsonl; --remote: the service's files and quota
    List {
        #[arg(long)]
        remote: bool,
    },
    /// Revoke a link on the service and mark it revoked (one commit)
    Revoke {
        /// Link id (ULID) from `kh share list`
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        id: Option<String>,
        /// Every active link of the current service
        #[arg(long)]
        all: bool,
    },
    /// Append new download events from the service to events.jsonl (one commit)
    Sync,
}

/// The configured service origin.
fn service(cx: &Ctx) -> Result<String, KhError> {
    match cx.var("KH_SHARE_URL") {
        None => Ok(DEFAULT_SHARE_URL.into()),
        Some(u) => share::service_origin(&u).ok_or_else(|| {
            KhError::Usage(format!(
                "KH_SHARE_URL={u}: expected an https URL (http only for 127.0.0.1/localhost)"
            ))
        }),
    }
}

fn no_dry_run(cx: &Ctx, verb: &str) -> Result<(), KhError> {
    if cx.g.dry_run {
        return Err(KhError::Usage(format!(
            "kh share {verb} talks to the share service; --dry-run cannot preview it"
        )));
    }
    Ok(())
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Create { number, expires } => {
            no_dry_run(cx, "create")?;
            let base = service(cx)?;
            let api = HttpShareApi::new(&base, &cx.token()?);
            let o = share::create(&op, &api, &base, &number, expires.as_deref())?;
            cx.out.outcome(&o);
        }
        Verb::List { remote: false } => {
            let items = share::list(&op)?;
            cx.out
                .list(&items, &["id", "doc", "state", "created", "expires"]);
        }
        Verb::List { remote: true } => {
            let api = HttpShareApi::new(&service(cx)?, &cx.token()?);
            let list = share::remote(&api)?;
            let items: Vec<serde_json::Value> = list
                .files
                .iter()
                .map(|f| {
                    let mut v = serde_json::to_value(f).unwrap_or_default();
                    if let Some(m) = v.as_object_mut() {
                        // `kind` stays the file's (pdf/xml); the record type goes in `type`.
                        m.insert("type".into(), "shared-file".into());
                        m.insert("id".into(), f.token.clone().into());
                    }
                    v
                })
                .collect();
            cx.out.list(
                &items,
                &[
                    "token",
                    "label",
                    "kind",
                    "size",
                    "downloads",
                    "expires",
                    "revoked",
                ],
            );
            cx.out
                .note(&format!("{} of {} bytes used", list.used, list.quota));
        }
        Verb::Revoke { id, all } => {
            no_dry_run(cx, "revoke")?;
            let what = match &id {
                Some(id) => format!("revoke share link {id}"),
                None => "revoke every active share link".to_string(),
            };
            let base = service(cx)?;
            cx.confirm(&what)?;
            let api = HttpShareApi::new(&base, &cx.token()?);
            let ids: Vec<String> = if all {
                Vec::new()
            } else {
                id.into_iter().collect()
            };
            let o = share::revoke(&op, &api, &base, &ids)?;
            cx.out.outcome(&o);
        }
        Verb::Sync => {
            no_dry_run(cx, "sync")?;
            let api = HttpShareApi::new(&service(cx)?, &cx.token()?);
            let o = share::sync(&op, &api)?;
            cx.out.outcome(&o);
        }
    }
    Ok(())
}
