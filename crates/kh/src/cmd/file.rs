//! `kh file`: list, kinds, cat, url, new, put, edit, mv, mvdir, rm. Owner: C1 (docs/plans/kh-cli-plan.md).

use std::io::Read;

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::kinds;
use palette_kaihuman::gh::paths::console_file_url;
use palette_kaihuman::ops::files;

use crate::ctx::{Backend, Ctx};

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Files under a path prefix, with their kind
    List {
        /// Path prefix (plain string prefix)
        prefix: Option<String>,
        /// Only this kind (see `kh file kinds`)
        #[arg(long)]
        kind: Option<String>,
    },
    /// The kinds, their filename suffix and what `new` writes
    Kinds,
    /// Print a file (`--json`: path, sha, content)
    Cat {
        path: String,
        /// `.enc` files: print the stored ciphertext instead of decrypting (`KH_PASSPHRASE`)
        #[arg(long)]
        raw: bool,
    },
    /// The console link of a file
    Url { path: String },
    /// Create a file with its kind's empty template (never overwrites)
    New {
        path: String,
        /// Kind to create (appends its suffix when the path lacks it)
        #[arg(long)]
        kind: Option<String>,
    },
    /// Write a whole file from stdin or a local file
    Put {
        path: String,
        /// Read the content from stdin
        #[arg(long, conflicts_with = "from")]
        stdin: bool,
        /// Read the content from this local file
        #[arg(long, value_name = "FILE")]
        from: Option<String>,
        /// The sha `cat --json` showed: a changed file is a conflict (exit 4)
        #[arg(long)]
        sha: Option<String>,
        /// Local file holding the version your content was edited from: a changed stored file
        /// is merged three-way (structural for todos/read-later/actionlog/sheets, else lines);
        /// a clash is a conflict (exit 4)
        #[arg(long, value_name = "FILE", conflicts_with = "sha")]
        base: Option<String>,
        /// `.enc` files: write the content as given (already ciphertext)
        #[arg(long)]
        raw: bool,
    },
    /// Edit a file in $EDITOR (terminal only)
    Edit { path: String },
    /// Rename or move a file (one commit, fixes the dashboard config)
    Mv { from: String, to: String },
    /// Rename or move a folder
    Mvdir { from: String, to: String },
    /// Delete a file (asks, or --yes)
    Rm { path: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    match args.cmd {
        Verb::Kinds => {
            let items: Vec<_> = kinds::KINDS
                .iter()
                .map(|k| {
                    serde_json::json!({
                        "kind": k.id, "suffix": k.suffix, "name": k.name, "description": k.description,
                    })
                })
                .collect();
            cx.out.list(&items, &["kind", "suffix", "description"]);
            Ok(())
        }
        Verb::List { prefix, kind } => {
            let store = cx.store()?;
            let items: Vec<_> = files::list(&*store, prefix.as_deref().unwrap_or(""), kind.as_deref())?
                .into_iter()
                .map(|(e, k)| serde_json::json!({"kind": k, "path": e.path, "size": e.size, "sha": e.sha}))
                .collect();
            cx.out.list(&items, &["kind", "path", "size"]);
            Ok(())
        }
        Verb::Cat { path, raw } => {
            let store = cx.store()?;
            let f = files::cat(&*store, &path)?;
            let bytes = match pass_for(cx, &path, raw)? {
                Some(p) => files::decrypt_file(&f.bytes, &p)?.into_bytes(),
                None => f.bytes.clone(),
            };
            if cx.g.json {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))?;
                cx.out.object(&serde_json::json!({
                    "kind": kinds::kind_of(&path), "path": path, "sha": f.sha, "content": text,
                }));
            } else {
                use std::io::Write;
                let mut o = std::io::stdout().lock();
                o.write_all(&bytes)?;
            }
            Ok(())
        }
        Verb::Url { path } => {
            let Backend::Github { repo, .. } = cx.backend()? else {
                return Err(KhError::Usage(
                    "file url needs a GitHub repository (--repo)".into(),
                ));
            };
            cx.out.object(&serde_json::json!({
                "path": path, "url": console_file_url(&path, &repo),
            }));
            Ok(())
        }
        Verb::New { path, kind } => {
            let store = cx.store()?;
            let o = files::new_file(&cx.op(&*store)?, &path, kind.as_deref())?;
            cx.out.outcome(&o);
            Ok(())
        }
        Verb::Put {
            path,
            stdin,
            from,
            sha,
            base,
            raw,
        } => {
            let bytes = match from {
                Some(f) => std::fs::read(cx.cwd.join(&f))
                    .map_err(|e| KhError::Usage(format!("{f}: {e}")))?,
                None if stdin => {
                    let mut b = Vec::new();
                    std::io::stdin().lock().read_to_end(&mut b)?;
                    b
                }
                None => return Err(KhError::Usage("put needs --stdin or --from <file>".into())),
            };
            if base.is_some() && raw && files::is_enc(&path) {
                return Err(KhError::Usage(
                    "--base cannot be combined with --raw on an .enc path".into(),
                ));
            }
            let pass = pass_for(cx, &path, raw)?;
            let store = cx.store()?;
            let o = if let Some(b) = base {
                let base = std::fs::read(cx.cwd.join(&b))
                    .map_err(|e| KhError::Usage(format!("{b}: {e}")))?;
                files::put_merged(&cx.op(&*store)?, &path, bytes, base, pass.as_deref())?
            } else {
                let bytes = match &pass {
                    Some(p) => {
                        let text = String::from_utf8(bytes)
                            .map_err(|_| KhError::Invalid("content is not UTF-8 text".into()))?;
                        palette_kaihuman::formats::enc::encrypt(&text, p).into_bytes()
                    }
                    None => bytes,
                };
                files::put(&cx.op(&*store)?, &path, bytes, sha.as_deref())?
            };
            cx.out.outcome(&o);
            Ok(())
        }
        Verb::Edit { path } => edit(cx, &path),
        Verb::Mv { from, to } => {
            let store = cx.store()?;
            cx.out.outcome(&files::mv(&cx.op(&*store)?, &from, &to)?);
            Ok(())
        }
        Verb::Mvdir { from, to } => {
            let store = cx.store()?;
            cx.out.outcome(&files::mvdir(&cx.op(&*store)?, &from, &to)?);
            Ok(())
        }
        Verb::Rm { path } => {
            let store = cx.store()?;
            // existence and the frozen guard come first: no question for a file that cannot go
            let tree = store.tree()?;
            if !tree.iter().any(|e| e.path == path.trim_end_matches('/')) {
                return Err(KhError::NotFound(format!("{path}: no such file")));
            }
            if files::touches_frozen(&path, &tree) {
                return Err(KhError::Invalid(format!(
                    "{path}: {}",
                    files::FROZEN_MESSAGE
                )));
            }
            cx.confirm(&format!("delete {path}"))?;
            cx.out.outcome(&files::rm(&cx.op(&*store)?, &path)?);
            Ok(())
        }
    }
}

/// `$EDITOR` on a temp copy, then a put on the sha that was read.
fn edit(cx: &Ctx, path: &str) -> Result<(), KhError> {
    if !cx.stdin_is_tty() {
        return Err(KhError::Usage(
            "file edit needs a terminal; use `file put`".into(),
        ));
    }
    let editor = cx
        .var("VISUAL")
        .or_else(|| cx.var("EDITOR"))
        .ok_or_else(|| KhError::Usage("set $EDITOR".into()))?;
    let store = cx.store()?;
    let old = files::cat(&*store, path)?;
    let pass = pass_for(cx, path, false)?;
    let plain = match &pass {
        Some(p) => files::decrypt_file(&old.bytes, p)?.into_bytes(),
        None => old.bytes.clone(),
    };
    let name = path.rsplit('/').next().unwrap_or("file");
    // private folder (0700, fresh) and a 0600 `create_new` file inside it
    let dir = PrivateDir::create()?;
    let tmp = dir.0.join(name);
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new();
        f.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut f, 0o600);
        f.open(&tmp)?.write_all(&plain)?;
    }
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("kh-edit")
        .arg(&tmp)
        .status();
    let edited = std::fs::read(&tmp);
    drop(dir);
    if !status.map(|s| s.success()).unwrap_or(false) {
        return Err(KhError::Other(format!("{editor} did not finish")));
    }
    let bytes = edited?;
    if bytes == plain {
        cx.out.note("unchanged");
        return Ok(());
    }
    let bytes = match &pass {
        Some(p) => {
            let text = String::from_utf8(bytes)
                .map_err(|_| KhError::Invalid("content is not UTF-8 text".into()))?;
            palette_kaihuman::formats::enc::encrypt(&text, p).into_bytes()
        }
        None => bytes,
    };
    cx.out
        .outcome(&files::put(&cx.op(&*store)?, path, bytes, Some(&old.sha))?);
    Ok(())
}

/// A fresh folder under the temp dir, mode 0700, removed on drop.
struct PrivateDir(std::path::PathBuf);

impl PrivateDir {
    fn create() -> Result<Self, KhError> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        for i in 0..100u32 {
            let p = std::env::temp_dir().join(format!("kh-{}-{nanos}-{i}", std::process::id()));
            let mut b = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            match b.create(&p) {
                Ok(()) => return Ok(PrivateDir(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(KhError::Other(
            "could not create a private temp folder".into(),
        ))
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The passphrase for an `.enc` path (`KH_PASSPHRASE`; missing = auth error, exit 3); `None`
/// for other paths or `--raw`.
fn pass_for(cx: &Ctx, path: &str, raw: bool) -> Result<Option<String>, KhError> {
    if raw || !files::is_enc(path) {
        return Ok(None);
    }
    cx.var("KH_PASSPHRASE")
        .filter(|p| !p.is_empty())
        .map(Some)
        .ok_or_else(|| KhError::Auth(format!("{path}: set KH_PASSPHRASE (or use --raw)")))
}
