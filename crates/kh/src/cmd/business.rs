//! `kh business`: dashboard, attention, reminders, profile, enable. Owner: D1 (D2 adds
//! `check`, `csv` and `export` as further `Verb`s).

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::business::check::is_zero_sha;
use palette_kaihuman::formats::business::paths::BUSINESS_ROOT;
use palette_kaihuman::ops::business_base as ops;
use palette_kaihuman::ops::business_docs as docs;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use crate::ctx::{Backend, Ctx};

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Dashboard: open and overdue money, unbilled time, VAT, retainers, contract dates
    Status,
    /// What wants action, most urgent first (with the command that resolves it)
    Attention,
    /// Retainers to bill and contract dates ahead
    Reminders {
        /// Look this many days ahead (default 14 retainers, 60 contracts)
        #[arg(long)]
        days: Option<i64>,
    },
    /// The business profile
    Profile {
        #[command(subcommand)]
        cmd: Profile,
    },
    /// Create the business folder from a profile file (private repository, needs --yes)
    Enable {
        /// profile.yaml (the content of business.yaml)
        #[arg(long)]
        from: String,
    },
    /// The CI rule set; exit 6 on errors. `--base` (a git revision or a folder of an earlier
    /// state; on GitHub a branch or commit) also refuses changed or deleted issued files
    Check {
        #[arg(long)]
        base: Option<String>,
        /// print GitHub workflow annotations instead of one object per finding
        #[arg(long)]
        annotate: bool,
    },
    /// Raw CSV on stdout (UTF-8 BOM, `;`, decimal comma) as the Steuerberater export holds it
    Csv {
        /// invoices, payments, expenses or vat
        which: String,
        /// default: the current year
        #[arg(long)]
        year: Option<String>,
    },
    /// Year export: store-only zip with SHA256SUMS
    Export {
        year: String,
        /// the zip file to write
        #[arg(long, short = 'o')]
        output: String,
    },
}

#[derive(Debug, clap::Subcommand)]
enum Profile {
    /// Print the profile
    Show,
    /// Set print settings: letterhead, paper, accent, font, website, logo, bank_name
    PrintSet {
        #[arg(required = true, value_name = "KEY=VALUE")]
        pairs: Vec<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    match args.cmd {
        Verb::Enable { from } => return enable(cx, &from),
        Verb::Check { base, annotate } => return check(cx, base.as_deref(), annotate),
        Verb::Csv { which, year } => {
            let store = cx.store()?;
            let csv = docs::business_csv(&cx.op(&*store)?, &which, year.as_deref())?;
            let _ = std::io::stdout().lock().write_all(csv.as_bytes());
            return Ok(());
        }
        Verb::Export { year, output } => {
            let store = cx.store()?;
            let (zip, entries) = docs::business_export(&cx.op(&*store)?, &year)?;
            let target = cx.cwd.join(&output);
            let dry = cx.g.dry_run;
            if !dry {
                if target.exists() && !cx.g.yes {
                    return Err(KhError::Usage(format!(
                        "{output} exists: pass --yes to overwrite"
                    )));
                }
                std::fs::write(&target, &zip)?;
            }
            cx.out.object(&serde_json::json!({
                "ok": true, "action": "business.export", "id": year,
                "file": output, "entries": entries, "bytes": zip.len(), "dry_run": dry,
            }));
            return Ok(());
        }
        Verb::Status | Verb::Attention | Verb::Reminders { .. } | Verb::Profile { .. } => {}
    }
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Status => cx.out.object(&ops::business_status(&op)?),
        Verb::Attention => cx.out.list(
            &ops::business_attention(&op)?,
            &["id", "tone", "title", "detail", "command"],
        ),
        Verb::Reminders { days } => cx.out.list(
            &ops::business_reminders(&op, days)?,
            &["kind", "id", "date", "what", "has_draft"],
        ),
        Verb::Profile { cmd: Profile::Show } => cx.out.object(&ops::profile_show(&op)?),
        Verb::Profile {
            cmd: Profile::PrintSet { pairs },
        } => {
            let pairs = pairs
                .iter()
                .map(|p| {
                    p.split_once('=')
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .ok_or_else(|| KhError::Usage(format!("{p}: expected key=value")))
                })
                .collect::<Result<Vec<_>, _>>()?;
            cx.out.outcome(&ops::profile_print_set(&op, &pairs)?);
        }
        Verb::Enable { .. } | Verb::Check { .. } | Verb::Csv { .. } | Verb::Export { .. } => {}
    }
    Ok(())
}

fn check(cx: &Ctx, base: Option<&str>, annotate: bool) -> Result<(), KhError> {
    let base = match base {
        Some(b) => read_base(cx, b)?,
        None => None,
    };
    let store = cx.store()?;
    let r = docs::business_check(&cx.op(&*store)?, base.as_ref())?;
    if annotate {
        let mut o = std::io::stdout().lock();
        if r.no_base {
            let _ = writeln!(o, "{}", docs::CheckReport::no_base_warning());
        }
        for a in &r.annotations {
            let _ = writeln!(o, "{a}");
        }
        let _ = writeln!(o, "{}", r.summary());
    } else {
        cx.out
            .list(&r.findings, &["level", "path", "field", "message"]);
        if r.no_base {
            cx.out.note(docs::CheckReport::no_base_warning());
        }
        if cx.out.is_json() {
            cx.out.object(&serde_json::json!({
                "kind": "summary", "errors": r.errors, "warnings": r.warnings,
                "no_base": r.no_base,
            }));
        } else {
            cx.out.note(&r.summary());
        }
    }
    if r.errors > 0 {
        return Err(KhError::Invalid(r.summary()));
    }
    Ok(())
}

/// The business files of `base`: a folder (its `.kh/business`), a git revision of the local
/// work tree, or on GitHub a branch or commit. `None` = no usable base (zeros, unknown
/// revision): the frozen-file rule is skipped with a warning.
fn read_base(cx: &Ctx, base: &str) -> Result<Option<BTreeMap<String, String>>, KhError> {
    if is_zero_sha(base) {
        return Ok(None);
    }
    match cx.backend()? {
        Backend::Local { dir, .. } => {
            let as_dir = cx.cwd.join(base);
            if as_dir.is_dir() {
                return read_dir_base(&as_dir).map(Some);
            }
            read_git_base(&dir, base)
        }
        Backend::Github { repo, .. } => {
            let client = cx.client(&repo)?;
            let prefix = format!("{BUSINESS_ROOT}/");
            if !valid_rev(base) {
                return Err(KhError::Usage(format!("{base}: not a revision")));
            }
            // an unknown ref (first push, deleted branch) is no base, as locally
            let tree = match client.tree_at(base) {
                Ok(t) => t,
                Err(KhError::NotFound(_)) => return Ok(None),
                Err(e) => return Err(e),
            };
            let mut files = BTreeMap::new();
            for e in tree
                .iter()
                .filter(|e| e.kind == "blob" && e.path.starts_with(&prefix))
            {
                files.insert(
                    e.path.clone(),
                    String::from_utf8_lossy(&client.blob(&e.sha)?).into_owned(),
                );
            }
            Ok(Some(files))
        }
    }
}

/// `[A-Za-z0-9._/-]+`, no `..`, not starting with `-`.
fn valid_rev(rev: &str) -> bool {
    !rev.is_empty()
        && !rev.starts_with('-')
        && !rev.contains("..")
        && rev
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

fn read_dir_base(root: &Path) -> Result<BTreeMap<String, String>, KhError> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> std::io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let p = e.path();
            let t = e.file_type()?;
            if t.is_dir() {
                walk(root, &p, out)?;
            } else if t.is_file() {
                let rel = p
                    .strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .into_owned();
                out.insert(
                    rel,
                    String::from_utf8_lossy(&std::fs::read(&p)?).into_owned(),
                );
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    let biz = root.join(BUSINESS_ROOT);
    if biz.is_dir() {
        walk(root, &biz, &mut out)
            .map_err(|e| KhError::Usage(format!("{}: {e}", root.display())))?;
    }
    Ok(out)
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = std::process::Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "-C"])
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if o.status.success() {
        Ok(o.stdout)
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

fn read_git_base(dir: &Path, rev: &str) -> Result<Option<BTreeMap<String, String>>, KhError> {
    if rev.starts_with('-') {
        return Err(KhError::Usage(format!("{rev}: not a revision")));
    }
    // an unknown revision (first push, shallow clone) is no base, as in CI
    if git(dir, &["cat-file", "-e", &format!("{rev}^{{commit}}")]).is_err() {
        return Ok(None);
    }
    let list = git(
        dir,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            rev,
            "--",
            BUSINESS_ROOT,
        ],
    )
    .map_err(KhError::Other)?;
    // `ls-tree` lists relative to `dir`, `rev:path` is relative to the work tree root
    let prefix = String::from_utf8_lossy(
        &git(dir, &["rev-parse", "--show-prefix"]).map_err(KhError::Other)?,
    )
    .trim()
    .to_string();
    let mut files = BTreeMap::new();
    for path in list.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let path = String::from_utf8_lossy(path).into_owned();
        let bytes =
            git(dir, &["show", &format!("{rev}:{prefix}{path}")]).map_err(KhError::Other)?;
        files.insert(path, String::from_utf8_lossy(&bytes).into_owned());
    }
    Ok(Some(files))
}

fn enable(cx: &Ctx, from: &str) -> Result<(), KhError> {
    let text = std::fs::read_to_string(cx.cwd.join(from))
        .map_err(|e| KhError::Usage(format!("{from}: {e}")))?;
    let profile = ops::profile_from_text(&text)?;
    // invoices and client data: never in a public repository
    if let Backend::Github { repo, .. } = cx.backend()? {
        let body = match cx.client(&repo)?.get(&format!("/repos/{repo}"), None) {
            Ok(palette_kaihuman::gh::client::Got::Found { body, .. }) => body,
            Ok(_) => return Err(KhError::NotFound(format!("{repo} does not exist"))),
            Err(e) => return Err(KhError::Other(e)),
        };
        let private = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["private"].as_bool());
        if private != Some(true) {
            return Err(KhError::Invalid(format!(
                "{repo} is public: business data needs a private repository"
            )));
        }
    }
    cx.confirm("Enable business here: invoices must be kept 8 to 10 years, protect the default branch and limit access")?;
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    cx.out.outcome(&ops::business_enable(&op, &profile)?);
    Ok(())
}
