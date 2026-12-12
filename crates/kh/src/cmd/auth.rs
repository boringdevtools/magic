//! `kh auth login|logout|status`. Owner: T0. Same token as the palette: `KAIHUMAN_GITHUB_TOKEN`,
//! else the keyring entry `kaihuman-palette/github-token`.

use std::io::{BufRead, Write};
use std::sync::Arc;

use palette_kaihuman::auth::login::{Pending, TIMEOUT, store_login};
use palette_kaihuman::auth::token;
use palette_kaihuman::config::{Settings, is_repo_name};
use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::Outcome;
use palette_kaihuman::plugin::{self, Cx, Out};

use crate::ctx::{Backend, Ctx};

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Log in through the kaihuman console (or --paste a token from stdin)
    Login {
        /// Read a GitHub token from stdin instead of opening the console
        #[arg(long)]
        paste: bool,
    },
    /// Forget the stored token
    Logout,
    /// Token source and whether it can read the repository (exit 3 if not)
    Status,
}

/// `env`, `keyring` or none.
pub fn token_source(cx: &Ctx) -> Option<&'static str> {
    if cx.env.token.is_some() {
        return Some("env");
    }
    match token::stored_secret(cx.secrets().as_ref(), token::USER) {
        Ok(Some(t)) if !t.is_empty() => Some("keyring"),
        _ => None,
    }
}

fn plugin_cx(cx: &Ctx) -> Cx {
    Cx::new(
        cx.env.clone(),
        Arc::from(cx.secrets()),
        Arc::new(plugin::now_ms),
        Out::new(std::io::sink()),
    )
}

/// `--repo` / `KH_REPO` if given (validated), else none (login falls back to the console's).
fn requested_repo(cx: &Ctx) -> Result<Option<String>, KhError> {
    match cx.g.repo.clone().or_else(|| cx.var("KH_REPO")) {
        Some(r) if !is_repo_name(&r) => {
            Err(KhError::Usage(format!("{r}: not an owner/name repository")))
        }
        other => Ok(other),
    }
}

/// Maps the String errors of `auth::login` / `Client::can_read_repo` to exit codes.
pub fn login_error(e: String) -> KhError {
    if e.contains("rejected the token")
        || e.contains("cannot see it")
        || e.contains("answered 401")
        || e.contains("answered 403")
    {
        KhError::Auth(e)
    } else if e.starts_with("Could not reach GitHub") {
        KhError::Net(e)
    } else if e.starts_with("No repository") {
        KhError::Usage(e)
    } else {
        KhError::Other(e)
    }
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    if cx.g.dry_run && !matches!(args.cmd, Verb::Status) {
        return Err(KhError::Usage("auth login/logout have no --dry-run".into()));
    }
    match args.cmd {
        Verb::Login { paste } => {
            let pcx = plugin_cx(cx);
            let repo = requested_repo(cx)?;
            let message = if paste {
                if cx.stdin_is_tty() {
                    let _ = write!(std::io::stderr(), "GitHub token: ");
                    let _ = std::io::stderr().flush();
                }
                let mut line = String::new();
                std::io::stdin().lock().read_line(&mut line)?;
                let t = line.trim();
                if t.is_empty() {
                    return Err(KhError::Usage("no token on stdin".into()));
                }
                store_login(&pcx, t, repo, None).map_err(login_error)?
            } else {
                let pending = Pending::start().map_err(KhError::Other)?;
                let _ = writeln!(
                    std::io::stderr(),
                    "Open this page to log in (waiting up to 5 minutes):\n{}",
                    pending.url()
                );
                let grant = pending.wait(TIMEOUT).map_err(KhError::Auth)?;
                store_login(&pcx, &grant.token, repo, grant.repo).map_err(login_error)?
            };
            let current = Settings::load(&cx.env).repo();
            let mut o = Outcome::new("auth.login").with("message", message);
            if let Some(r) = current {
                o = o.with("repo", r);
            }
            cx.out.outcome(&o);
            Ok(())
        }
        Verb::Logout => {
            token::forget_token(cx.secrets().as_ref()).map_err(KhError::Other)?;
            let mut o = Outcome::new("auth.logout");
            if cx.env.token.is_some() {
                o = o.with("note", "KAIHUMAN_GITHUB_TOKEN is still set");
            }
            cx.out.outcome(&o);
            Ok(())
        }
        Verb::Status => {
            let source = token_source(cx);
            let repo = match cx.backend() {
                Ok(Backend::Github { repo, .. }) => Some(repo),
                _ => Settings::load(&cx.env).repo(),
            };
            let mut v = serde_json::json!({
                "logged_in": source.is_some(), "source": source, "repo": repo, "api": cx.env.api,
            });
            let check = match (&repo, source) {
                (Some(r), Some(_)) => Some(cx.client(r)?.can_read_repo()),
                _ => None,
            };
            if let Some(c) = &check {
                v["repo_access"] = c.is_ok().into();
            }
            cx.out.object(&v);
            match (source, check) {
                (None, _) => Err(KhError::Auth(token::NOT_LOGGED_IN.into())),
                (_, Some(Err(e))) => Err(login_error(e)),
                _ => Ok(()),
            }
        }
    }
}
