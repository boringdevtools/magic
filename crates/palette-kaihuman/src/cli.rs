//! `plugin run kaihuman -- ...` commands: `login [--paste] [--repo o/n]`, `logout`,
//! `native-host install <extension id>`. Port of the CLI parts of REF `main.rs`.

use palette_core::proto::{PromptStep, StepKind, Stream};

use crate::auth::{login, token};
use crate::config::is_repo_name;
use crate::native_host;
use crate::plugin::{Act, CliReq, Cx, Req};

pub const USAGE: &str = "\
usage: magic palette plugin run kaihuman -- <command>
       login [--paste] [--repo owner/name]
       logout
       native-host install <extension id>

`login` opens the console in your browser and takes the token from there; `--paste` asks for one
instead. `native-host install` lets the browser extension keep the same repository as the
palette; the id is on chrome://extensions.";

/// The prompt `login --paste` sends; its answer comes back as an `action` of this name.
pub const PASTE_ACTION: &str = "cli-login-paste";

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Login { repo: Option<String>, paste: bool },
    Logout,
    InstallNativeHost { extension_id: String },
}

/// `Err` is a usage error.
pub fn parse(argv: &[String]) -> Result<Cmd, String> {
    let mut args = argv.iter().map(String::as_str);
    let cmd = match args.next() {
        Some("login") => {
            let (mut repo, mut paste) = (None, false);
            while let Some(arg) = args.next() {
                match arg {
                    "--repo" => {
                        repo = Some(args.next().ok_or("--repo needs owner/name")?.to_string())
                    }
                    "--paste" => paste = true,
                    other => return Err(format!("unexpected {other:?}\n\n{USAGE}")),
                }
            }
            if let Some(repo) = &repo
                && !is_repo_name(repo)
            {
                return Err(format!("{repo} is not an owner/name repository"));
            }
            return Ok(Cmd::Login { repo, paste });
        }
        Some("logout") => Cmd::Logout,
        Some("native-host") => match (args.next(), args.next()) {
            (Some("install"), Some(id)) => Cmd::InstallNativeHost {
                extension_id: id.to_string(),
            },
            _ => {
                return Err(format!(
                    "native-host needs: install <extension id>\n\n{USAGE}"
                ));
            }
        },
        Some(other) => return Err(format!("unknown command {other:?}\n\n{USAGE}")),
        None => return Err(USAGE.to_string()),
    };
    match args.next() {
        Some(extra) => Err(format!("unexpected {extra:?}\n\n{USAGE}")),
        None => Ok(cmd),
    }
}

/// Hosts registered under the old name get moved to this binary; best effort, one line each.
fn migrate_native_host(cx: &Cx, req: &Req) {
    match std::env::current_exe()
        .map_err(|e| e.to_string())
        .and_then(|bin| native_host::migrate(&cx.env.config_home, &bin))
    {
        Ok(files) => {
            for f in files {
                req.cli_out(
                    Stream::Err,
                    &format!("native messaging host moved to {}", f.display()),
                );
            }
        }
        Err(e) => req.cli_out(
            Stream::Err,
            &format!("could not move the native messaging host: {e}"),
        ),
    }
}

/// `cli` request handler.
pub fn run(cx: &Cx, req: &Req, cli: &CliReq) -> Result<(), String> {
    let cmd = match parse(&cli.argv) {
        Ok(c) => c,
        Err(usage) => {
            req.cli_out(Stream::Err, &usage);
            req.done_code(2);
            return Ok(());
        }
    };
    migrate_native_host(cx, req);
    match cmd {
        Cmd::Login { repo, paste: false } => {
            let msg = login::login(cx, repo, &|| req.is_cancelled(), &|url| {
                req.cli_out(
                    Stream::Err,
                    &format!("Waiting for the console in your browser… (or open {url})"),
                )
            })?;
            req.cli_out(Stream::Out, &msg);
            req.done(None);
            Ok(())
        }
        Cmd::Login { repo, paste: true } => {
            if !cli.tty {
                return Err("login --paste needs a terminal to ask for the token; \
                            without one, run `login` (console) or set KAIHUMAN_GITHUB_TOKEN"
                    .into());
            }
            let mut steps = vec![PromptStep {
                name: "token".into(),
                label: "GitHub token (needs contents read/write on the repo)".into(),
                kind: StepKind::Masked,
                placeholder: None,
                value: None,
                choices: vec![],
                word: None,
            }];
            if repo.is_none() && cx.settings().repo().is_none() {
                steps.push(PromptStep {
                    name: "repo".into(),
                    label: "Repository (owner/name)".into(),
                    kind: StepKind::Text,
                    placeholder: Some("owner/name".into()),
                    value: None,
                    choices: vec![],
                    word: None,
                });
            }
            req.prompt("Log in to kaihuman", PASTE_ACTION, repo, steps);
            Ok(())
        }
        Cmd::Logout => {
            token::forget_token(cx.secrets.as_ref())?;
            req.cli_out(Stream::Out, "Logged out.");
            req.done(None);
            Ok(())
        }
        Cmd::InstallNativeHost { extension_id } => {
            let bin = std::env::current_exe()
                .map_err(|e| format!("could not tell where this binary is: {e}"))?;
            for file in native_host::install(&cx.env.config_home, &bin, &extension_id)? {
                req.cli_out(Stream::Out, &format!("Installed {}", file.display()));
            }
            req.cli_out(Stream::Out, "Reload the extension to connect it.");
            req.done(None);
            Ok(())
        }
    }
}

/// Follow-up `action` named `cli-…` (a prompt sent while answering a `cli` request).
pub fn action(cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
    if act.action != PASTE_ACTION {
        return Err(format!("kaihuman: unknown action {}", act.action));
    }
    let token = act.inputs.get("token").map(|t| t.trim()).unwrap_or("");
    if token.is_empty() {
        return Err("no token given".into());
    }
    let repo = act.item.clone().filter(|r| !r.is_empty()).or_else(|| {
        act.inputs
            .get("repo")
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
    });
    if let Some(repo) = &repo
        && !is_repo_name(repo)
    {
        return Err(format!("{repo} is not an owner/name repository"));
    }
    let msg = login::store_login(cx, token, repo, None)?;
    req.done(Some(msg));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Cmd, String> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn reads_login_with_an_optional_repository() {
        assert_eq!(
            args(&["login"]),
            Ok(Cmd::Login {
                repo: None,
                paste: false
            })
        );
        assert_eq!(
            args(&["login", "--paste", "--repo", "o/r"]),
            Ok(Cmd::Login {
                repo: Some("o/r".into()),
                paste: true
            })
        );
        assert!(args(&["login", "--repo"]).is_err());
        assert!(args(&["login", "--repo", "../x"]).is_err());
        assert_eq!(args(&["logout"]), Ok(Cmd::Logout));
        assert!(args(&["logout", "x"]).is_err());
        assert!(args(&[]).is_err());
        assert!(args(&["nope"]).is_err());
    }

    #[test]
    fn reads_the_native_host_commands() {
        assert_eq!(
            args(&["native-host", "install", "abc"]),
            Ok(Cmd::InstallNativeHost {
                extension_id: "abc".into()
            })
        );
        assert!(args(&["native-host"]).is_err());
    }
}
