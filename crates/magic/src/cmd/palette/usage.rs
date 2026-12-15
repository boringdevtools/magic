//! `magic palette usage setup|status`: the Claude profiles behind `>u` (usage) and `>c`
//! (sessions). Detects the Claude config directories (`$CLAUDE_CONFIG_DIR`, `~/.claude`,
//! `$XDG_CONFIG_HOME/claude`), checks that each holds an OAuth token (`.credentials.json`), and
//! writes `$XDG_CONFIG_HOME/magic/claude.toml` (an existing `claude-usage.conf` is converted and
//! kept). Lists Chrome profile directory names for `chrome_profile`. Detection and the file
//! formats live in `palette_core::claude_conf` (shared with the modes). Never prints a token.
//! Exit codes: 0 ok, 1 error / nothing usable, 2 usage, 4 -.

use std::path::{Path, PathBuf};

use anyhow::Result;
use palette_core::claude_conf::{
    ClaudeToml, Creds, SETUP_COMMAND, account_names, candidate_dirs, chrome_local_states,
    chrome_profiles_in, conf_candidates, expand_home, find_conf, load_toml, parse_accounts, probe,
    render_toml, tilde, toml_path,
};
use palette_core::paths::Paths;

use super::consent;
use super::market::coded;
use crate::cmd::doctor::Status;
use crate::cmd::teach::store::{escape_controls, write_atomic};

/// What the commands read from the environment (injected for tests).
pub struct Env {
    pub home: PathBuf,
    pub claude_config_dir: Option<String>,
    pub xdg_config: Option<String>,
    pub omarchy: Option<PathBuf>,
    /// `Paths::config` (`<xdg config>/magic/palette`).
    pub config: PathBuf,
}

impl Env {
    pub fn from_env(paths: &Paths) -> Env {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Env {
            home: var("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from),
            claude_config_dir: var("CLAUDE_CONFIG_DIR"),
            xdg_config: var("XDG_CONFIG_HOME"),
            omarchy: var("OMARCHY_CLAUDE_USAGE_CONF").map(PathBuf::from),
            config: paths.config.clone(),
        }
    }

    fn candidates(&self) -> Vec<PathBuf> {
        conf_candidates(&self.config, self.omarchy.as_deref())
    }

    fn own_conf(&self) -> PathBuf {
        toml_path(&self.config)
    }

    /// Chrome profile lines (`chrome_profile = "<dir>"`  name) for setup/status, or none.
    fn chrome_lines(&self) -> Vec<String> {
        let files = chrome_local_states(self.xdg_config.as_deref(), &self.home);
        let Some((file, profiles)) = chrome_profiles_in(&files) else {
            return Vec::new();
        };
        let mut v = vec![format!("chrome profiles ({}):", file.display())];
        v.extend(profiles.iter().map(|(d, n)| {
            format!(
                "  chrome_profile = {:?}  {}",
                escape_controls(d),
                escape_controls(n)
            )
        }));
        v
    }
}

/// A Claude directory and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub dir: PathBuf,
    pub state: Creds,
}

pub fn detect(env: &Env) -> Vec<Detected> {
    candidate_dirs(
        env.claude_config_dir.as_deref(),
        env.xdg_config.as_deref(),
        &env.home,
    )
    .into_iter()
    .map(|dir| Detected {
        state: probe(&dir),
        dir,
    })
    .collect()
}

/// `NAME=PATH` from `--account`: name `[A-Za-z0-9_-]+`, path non-empty.
pub fn parse_account_flag(s: &str) -> Result<(String, String), String> {
    let (n, p) = s.split_once('=').ok_or("--account wants NAME=PATH")?;
    let (n, p) = (n.trim(), p.trim());
    if n.is_empty()
        || !n
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("--account: bad name {n:?} (letters, digits, - _)"));
    }
    if p.is_empty() {
        return Err("--account: empty path".into());
    }
    Ok((n.to_string(), p.to_string()))
}

/// The accounts to write: the explicit ones, else every signed-in detected directory (the
/// first is `default`). `~` is applied under `home`.
pub fn plan_accounts(
    detected: &[Detected],
    explicit: &[(String, String)],
    home: &Path,
) -> Vec<(String, String)> {
    if !explicit.is_empty() {
        return explicit.to_vec();
    }
    let usable: Vec<PathBuf> = detected
        .iter()
        .filter(|d| d.state.usable())
        .map(|d| d.dir.clone())
        .collect();
    account_names(&usable)
        .into_iter()
        .zip(usable)
        .map(|(n, d)| (n, tilde(&d, home)))
        .collect()
}

fn state_of(path: &str, env: &Env) -> Creds {
    probe(&expand_home(path, &env.home))
}

pub fn status(paths: &Paths) -> Result<()> {
    status_with(&Env::from_env(paths))
}

fn status_with(env: &Env) -> Result<()> {
    let found = find_conf(&env.candidates());
    let Some((file, text)) = found else {
        println!("claude usage (>u): not configured");
        println!("run: {SETUP_COMMAND}");
        for d in detect(env) {
            println!("  {}  {}", d.dir.display(), d.state.describe());
        }
        return Err(coded(1, ""));
    };
    println!("config: {}", file.display());
    if file != env.own_conf() {
        println!(
            "note: `{SETUP_COMMAND} --force` converts it to {}",
            env.own_conf().display()
        );
    }
    let mut usable = 0;
    for (name, path) in parse_accounts(&text) {
        let st = state_of(&path, env);
        usable += usize::from(st.usable());
        println!(
            "  {}  {}  {}",
            escape_controls(&name),
            escape_controls(&path),
            st.describe()
        );
    }
    for l in env.chrome_lines() {
        println!("{l}");
    }
    if usable == 0 {
        return Err(coded(
            1,
            "no account is signed in; run `claude` and sign in",
        ));
    }
    Ok(())
}

pub fn setup(accounts: &[String], force: bool, yes: bool, paths: &Paths) -> Result<()> {
    setup_with(&Env::from_env(paths), accounts, force, yes)
}

fn setup_with(env: &Env, flags: &[String], force: bool, yes: bool) -> Result<()> {
    let own = env.own_conf();
    let existing = match load_toml(&own) {
        Some(Err(e)) => return Err(coded(1, format!("{e} (fix or remove it)"))),
        Some(Ok(t)) => t,
        None => ClaudeToml::default(),
    };
    if !force && !existing.profiles.is_empty() {
        eprintln!(
            "already configured: {} (`--force` re-detects; other fields are kept)",
            own.display()
        );
        return status_with(env);
    }
    let explicit: Vec<(String, String)> = flags
        .iter()
        .map(|f| parse_account_flag(f).map_err(|e| coded(2, e)))
        .collect::<Result<_>>()?;
    // An older accounts file (not claude.toml itself) is converted unless --force or --account.
    let legacy = (!force && explicit.is_empty())
        .then(|| find_conf(&env.candidates()[1..]))
        .flatten();
    let plan = match &legacy {
        Some((file, text)) => {
            eprintln!("converting {} (kept as is)", file.display());
            parse_accounts(text)
        }
        None => {
            let detected = detect(env);
            let plan = plan_accounts(&detected, &explicit, &env.home);
            if plan.is_empty() {
                eprintln!("no signed-in Claude found:");
                for d in &detected {
                    eprintln!("  {}  {}", d.dir.display(), d.state.describe());
                }
                return Err(coded(
                    1,
                    "sign in with `claude`, then run `magic palette usage setup` again \
                     (another folder: --account NAME=PATH)",
                ));
            }
            plan
        }
    };
    for (name, path) in &plan {
        let st = state_of(path, env);
        eprintln!(
            "  {} = {}  ({})",
            escape_controls(name),
            escape_controls(path),
            st.describe()
        );
        if !st.usable() {
            eprintln!("note: {name} is not signed in; its row will show an error until it is");
        }
    }
    let out = existing.with_accounts(&plan);
    if let Err(e) = palette_core::claude_conf::parse_toml(&render_toml(&out)) {
        return Err(coded(
            1,
            format!("cannot write a valid {}: {e}", own.display()),
        ));
    }
    consent::confirm(yes, &format!("Write {}?", own.display()))?;
    write_atomic(&own, render_toml(&out).as_bytes(), Some(0o600))?;
    eprintln!(
        "wrote {}; open the palette and type `>u` or `>c` (the daemon needs no restart)",
        own.display()
    );
    let chrome = env.chrome_lines();
    if !chrome.is_empty() {
        eprintln!("for cloud sessions in a Chrome profile, add to a [[profile]]:");
        for l in chrome {
            eprintln!("{l}");
        }
    }
    Ok(())
}

/// The `magic doctor` line for the palette section: (status, message, fix).
pub fn doctor_line(paths: &Paths) -> (Status, String, String) {
    doctor_line_with(&Env::from_env(paths))
}

fn doctor_line_with(env: &Env) -> (Status, String, String) {
    if let Some((file, text)) = find_conf(&env.candidates()) {
        let accounts = parse_accounts(&text);
        let ok = accounts
            .iter()
            .filter(|(_, p)| state_of(p, env).usable())
            .count();
        return if ok > 0 {
            (
                Status::Ok,
                format!(
                    "claude usage (>u): {ok} of {} account(s) signed in ({})",
                    accounts.len(),
                    file.display()
                ),
                String::new(),
            )
        } else {
            (
                Status::Warn,
                format!(
                    "claude usage (>u): no account in {} is signed in",
                    file.display()
                ),
                "run `claude` and sign in, then `magic palette usage status`".into(),
            )
        };
    }
    if detect(env).iter().any(|d| d.state.usable()) {
        (
            Status::Warn,
            "claude usage (>u): off, a Claude sign-in was found".into(),
            SETUP_COMMAND.into(),
        )
    } else {
        (
            Status::Ok,
            "claude usage (>u): off (optional; no Claude sign-in found)".into(),
            String::new(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &Path) -> Env {
        Env {
            home: home.to_path_buf(),
            claude_config_dir: None,
            xdg_config: Some(home.join(".config").display().to_string()),
            omarchy: None,
            config: home.join(".config/magic/palette"),
        }
    }

    fn sign_in(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"t"}}"#,
        )
        .unwrap();
    }

    #[test]
    fn account_flag() {
        assert_eq!(
            parse_account_flag("work=~/.claude-work"),
            Ok(("work".into(), "~/.claude-work".into()))
        );
        for bad in ["x", "=p", "a b=p", "a="] {
            assert!(parse_account_flag(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plan_takes_signed_in_dirs_only_and_tildes_them() {
        let h = Path::new("/h");
        let d = |p: &str, s| Detected {
            dir: p.into(),
            state: s,
        };
        let det = [
            d("/h/.claude", Creds::NoFile),
            d("/h/.config/claude", Creds::Ok),
            d("/opt/c", Creds::Ok),
        ];
        assert_eq!(
            plan_accounts(&det, &[], h),
            [
                ("default".to_string(), "~/.config/claude".to_string()),
                ("c".to_string(), "/opt/c".to_string())
            ]
        );
        let ex = [("w".to_string(), "/x".to_string())];
        assert_eq!(plan_accounts(&det, &ex, h), ex);
        assert!(plan_accounts(&det[..1], &[], h).is_empty());
    }

    #[test]
    fn setup_writes_the_conf_and_status_reads_it() {
        let t = tempfile::tempdir().unwrap();
        let e = env(t.path());
        sign_in(&t.path().join(".claude"));
        setup_with(&e, &[], false, true).unwrap();
        assert!(e.own_conf().ends_with("magic/claude.toml"));
        let text = std::fs::read_to_string(e.own_conf()).unwrap();
        let t = palette_core::claude_conf::parse_toml(&text).unwrap();
        assert_eq!(
            t.accounts(),
            [("default".to_string(), "~/.claude".to_string())]
        );
        // a second run does not rewrite
        let mine = "[[profile]]\nname = \"mine\"\nconfig_dir = \"~/.claude\"\nchrome_profile = \"Default\"\n";
        std::fs::write(e.own_conf(), mine).unwrap();
        setup_with(&e, &[], false, true).unwrap();
        assert_eq!(std::fs::read_to_string(e.own_conf()).unwrap(), mine);
        // --force re-detects; a profile of the same name keeps its other fields
        setup_with(&e, &["mine=~/.claude".into()], true, true).unwrap();
        let t =
            palette_core::claude_conf::parse_toml(&std::fs::read_to_string(e.own_conf()).unwrap())
                .unwrap();
        assert_eq!(t.profiles[0].chrome_profile.as_deref(), Some("Default"));
        setup_with(&e, &[], true, true).unwrap();
        assert!(
            std::fs::read_to_string(e.own_conf())
                .unwrap()
                .contains("name = \"default\"")
        );
    }

    #[test]
    fn setup_converts_the_old_conf_and_keeps_it() {
        let t = tempfile::tempdir().unwrap();
        let e = env(t.path());
        std::fs::create_dir_all(&e.config).unwrap();
        let old = e.config.join(palette_core::claude_conf::CONF_NAME);
        std::fs::write(&old, "work = ~/.claude-work\nme = ~/.claude\n").unwrap();
        setup_with(&e, &[], false, true).unwrap();
        assert!(old.exists());
        let t =
            palette_core::claude_conf::parse_toml(&std::fs::read_to_string(e.own_conf()).unwrap())
                .unwrap();
        assert_eq!(
            t.accounts(),
            [
                ("work".to_string(), "~/.claude-work".to_string()),
                ("me".into(), "~/.claude".into())
            ]
        );
    }

    #[test]
    fn setup_without_a_sign_in_writes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let e = env(t.path());
        assert!(setup_with(&e, &[], false, true).is_err());
        assert!(!e.own_conf().exists());
        // an invalid claude.toml is reported, never overwritten
        std::fs::create_dir_all(e.own_conf().parent().unwrap()).unwrap();
        std::fs::write(e.own_conf(), "[[profile]]\nname = 1\n").unwrap();
        sign_in(&t.path().join(".claude"));
        assert!(setup_with(&e, &[], true, true).is_err());
        assert_eq!(
            std::fs::read_to_string(e.own_conf()).unwrap(),
            "[[profile]]\nname = 1\n"
        );
    }

    #[test]
    fn doctor_line_states() {
        let t = tempfile::tempdir().unwrap();
        let e = env(t.path());
        assert_eq!(doctor_line_with(&e).0, Status::Ok);
        sign_in(&t.path().join(".claude"));
        let (st, _, fix) = doctor_line_with(&e);
        assert_eq!((st, fix.as_str()), (Status::Warn, SETUP_COMMAND));
        setup_with(&e, &[], false, true).unwrap();
        assert_eq!(doctor_line_with(&e).0, Status::Ok);
    }
}
