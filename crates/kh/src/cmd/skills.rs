//! `kh skills`: install the `kh` agent skill. Owner: C2 (docs/plans/kh-cli-plan.md).
//! Not a repository command: it writes under the home folder (or `--target`), never the store.

use std::path::PathBuf;

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::Outcome;

use crate::ctx::Ctx;

const SKILL: &str = include_str!("../../assets/skills/kh/SKILL.md");

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Write the `kh` skill to ~/.claude/skills and ~/.agents/skills
    Install {
        /// Write <target>/kh/SKILL.md instead
        #[arg(long)]
        target: Option<String>,
    },
    /// Print the skill
    Show,
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    match args.cmd {
        Verb::Show => {
            cx.out
                .object(&serde_json::json!({"kind": "skill", "name": "kh", "content": SKILL}));
        }
        Verb::Install { target } => {
            let bases: Vec<PathBuf> = match target {
                Some(t) => vec![cx.cwd.join(t)],
                None => {
                    let home = cx.var("HOME").map(PathBuf::from).ok_or_else(|| {
                        KhError::Usage("HOME is not set: pass --target <dir>".into())
                    })?;
                    vec![home.join(".claude/skills"), home.join(".agents/skills")]
                }
            };
            let files: Vec<PathBuf> = bases.iter().map(|b| b.join("kh/SKILL.md")).collect();
            if !cx.g.dry_run {
                for f in &files {
                    if let Some(dir) = f.parent() {
                        std::fs::create_dir_all(dir)?;
                    }
                    std::fs::write(f, SKILL)?;
                }
            }
            let paths: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
            let mut o = Outcome::new("skills.install").with("paths", paths);
            if cx.g.dry_run {
                o = o.with("dry_run", true);
            }
            cx.out.outcome(&o);
        }
    }
    Ok(())
}
