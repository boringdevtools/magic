//! `magic voice setup`: a pinned Python environment and model under `<data>`. A new environment
//! is built beside the old one and swapped in at the end, so a failed run changes nothing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use nix::fcntl::{Flock, FlockArg};

use super::store::{Paths, private_dir};
use crate::cmd::teach::store::{sha256_hex, write_atomic};

pub const MODEL_REPO: &str = "Zyphra/ZONOS3-Mini-hf";
/// Downloaded and recorded in `setup.json`; its Python code runs in the worker.
pub const MODEL_REVISION: &str = "e39d30df560125d9c434acd5cb0e83e4c2d64e0d";
/// The embedded worker; its hash is part of the chunk cache key.
pub const WORKER: &str = include_str!("worker.py");

const MIN_FREE: u64 = 6_000_000_000;
const MIN_RAM: u64 = 8_000_000_000;
const DOWNLOAD: &str = "import sys; from huggingface_hub import snapshot_download; \
                        snapshot_download(sys.argv[1], revision=sys.argv[2])";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    LinuxX64,
    LinuxArm64,
    MacArm64,
}

/// `os` and `arch` as in `std::env::consts`.
pub fn platform(os: &str, arch: &str) -> Result<Platform, String> {
    match (os, arch) {
        ("linux", "x86_64") => Ok(Platform::LinuxX64),
        ("linux", "aarch64") => Ok(Platform::LinuxArm64),
        ("macos", "aarch64") => Ok(Platform::MacArm64),
        ("macos", "x86_64") => {
            Err("Intel Macs are not supported: PyTorch 2.9 has no build for them".into())
        }
        _ => Err(format!("{os} on {arch} is not supported")),
    }
}

fn requirements(platform: Platform) -> &'static str {
    match platform {
        Platform::LinuxX64 => include_str!("requirements-linux-x64.txt"),
        Platform::LinuxArm64 => include_str!("requirements-linux-arm64.txt"),
        Platform::MacArm64 => include_str!("requirements-macos-arm64.txt"),
    }
}

/// `Err` = do not start; `Ok(Some)` = a warning.
fn preflight(free: u64, ram: u64) -> Result<Option<String>, String> {
    let gb = |n: u64| n as f64 / 1e9;
    if free < MIN_FREE {
        return Err(format!(
            "not enough disk space: {:.1} GB free, setup needs 6 GB",
            gb(free)
        ));
    }
    Ok((ram < MIN_RAM).then(|| {
        format!(
            "this machine has {:.1} GB RAM; less than 8 GB may not be enough (peak 6.5 GB)",
            gb(ram)
        )
    }))
}

/// The `worker_hash` of the chunk cache key: the worker and the packages it runs with.
pub fn code_hash() -> String {
    let pins = platform(std::env::consts::OS, std::env::consts::ARCH).map_or("", requirements);
    hash_of(WORKER, pins)
}

fn hash_of(worker: &str, requirements: &str) -> String {
    let parts = [worker, requirements].map(|p| sha256_hex(p.as_bytes()));
    sha256_hex(parts.concat().as_bytes())
}

/// What `setup.json` says for this version of magic.
fn wanted(platform: Platform) -> serde_json::Value {
    serde_json::json!({
        "v": 1,
        "model": MODEL_REPO,
        "revision": MODEL_REVISION,
        "worker": sha256_hex(WORKER.as_bytes()),
        "requirements": sha256_hex(requirements(platform).as_bytes()),
    })
}

fn snapshot(paths: &Paths) -> PathBuf {
    paths
        .data
        .join("hf/hub")
        .join(format!("models--{}", MODEL_REPO.replace('/', "--")))
        .join("snapshots")
        .join(MODEL_REVISION)
}

/// The model directory, when environment and model are there and match this version of magic.
pub fn installed(paths: &Paths) -> Option<PathBuf> {
    let here = platform(std::env::consts::OS, std::env::consts::ARCH).ok()?;
    let state = fs::read(paths.data.join("setup.json")).ok()?;
    let state: serde_json::Value = serde_json::from_slice(&state).ok()?;
    let model = snapshot(paths);
    // `is_file` follows links: a removed system Python counts as not installed.
    let there = paths.data.join("venv/bin/python").is_file() && model.join("config.json").is_file();
    (state == wanted(here) && there).then_some(model)
}

pub fn run(paths: &Paths, force: bool, yes: bool) -> Result<()> {
    let platform =
        platform(std::env::consts::OS, std::env::consts::ARCH).map_err(anyhow::Error::msg)?;
    if !force && installed(paths).is_some() {
        eprintln!("voice: already set up (--force installs again)");
        return Ok(());
    }
    if !crate::cmd::common::have("uv") {
        bail!(
            "uv is not installed: get it from https://docs.astral.sh/uv/ \
             (`brew install uv`, `sudo dnf install uv`, ...), then run magic voice setup again"
        );
    }
    if !crate::cmd::common::have("ffmpeg") {
        eprintln!("warning: ffmpeg is not installed; add and say need it");
    }
    private_dir(&paths.data)?;
    let disk = nix::sys::statvfs::statvfs(&paths.data).context("free disk space")?;
    #[allow(clippy::unnecessary_cast)] // the field types differ between platforms
    let free = disk.blocks_available() as u64 * disk.fragment_size() as u64;
    let mut system = sysinfo::System::new().map_err(|e| anyhow::anyhow!("sysinfo: {e:?}"))?;
    system.refresh_memory();
    if let Some(warning) = preflight(free, system.total_memory()).map_err(anyhow::Error::msg)? {
        eprintln!("warning: {warning}");
    }
    eprintln!(
        "Downloads about 1 GB of Python environment and the 2.4 GB model {MODEL_REPO} into {}.",
        paths.data.display()
    );
    super::confirm("Continue?", yes)?;

    let lock = fs::File::create(paths.data.join("setup.lock")).context("setup.lock")?;
    let _lock = Flock::lock(lock, FlockArg::LockExclusiveNonblock)
        .map_err(|(_, e)| anyhow::anyhow!("another magic voice setup is running ({e})"))?;
    let (venv, old) = (paths.data.join("venv"), paths.data.join("venv.old"));
    if !venv.exists() && old.exists() {
        // An earlier run died in the middle of the swap.
        fs::rename(&old, &venv).context("put the old environment back")?;
    }
    let new = paths.data.join("venv.new");
    remove(&new)?;
    let built = build(paths, platform, &new).and_then(|()| swap(paths, &new));
    if built.is_err() {
        let _ = remove(&new);
    }
    built?;
    write_atomic(
        &paths.data.join("setup.json"),
        wanted(platform).to_string().as_bytes(),
        Some(0o600),
    )?;
    if let Err(e) = remove(&old) {
        eprintln!("warning: {e:#}");
    }
    eprintln!("voice: ready. Next: magic voice add <name> --lang en");
    Ok(())
}

fn build(paths: &Paths, platform: Platform, new: &Path) -> Result<()> {
    // Relocatable, because it is renamed afterwards.
    step(
        Command::new("uv")
            .args(["venv", "--python", "3.12", "--relocatable"])
            .arg(new),
        "uv venv",
    )?;
    let pins = new.join("requirements.txt");
    fs::write(&pins, requirements(platform)).with_context(|| pins.display().to_string())?;
    let python = new.join("bin/python");
    step(
        Command::new("uv")
            .args(["pip", "sync", "--python"])
            .arg(&python)
            .args(["--torch-backend", "cpu", "--require-hashes"])
            .arg(&pins),
        "uv pip sync",
    )?;
    let worker = new.join("worker.py");
    fs::write(&worker, WORKER).with_context(|| worker.display().to_string())?;

    let hf = paths.data.join("hf");
    private_dir(&hf)?;
    eprintln!("voice: downloading {MODEL_REPO} ...");
    step(
        Command::new(&python)
            .args(["-I", "-c", DOWNLOAD, MODEL_REPO, MODEL_REVISION])
            .env("HF_HUB_CACHE", hf.join("hub"))
            .env("HF_HOME", &hf)
            .env("HF_HUB_DISABLE_TELEMETRY", "1")
            // The model is public: do not send the user's Hugging Face token.
            .env("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
            .env_remove("HF_HUB_OFFLINE"),
        "model download",
    )?;
    if !snapshot(paths).join("config.json").is_file() {
        bail!("the model is not in {}", snapshot(paths).display());
    }
    Ok(())
}

/// Run with the output going to the user.
fn step(command: &mut Command, what: &str) -> Result<()> {
    let status = command.status().with_context(|| what.to_string())?;
    if !status.success() {
        bail!("{what} failed ({status}): the previous setup is unchanged");
    }
    Ok(())
}

fn remove(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(e).with_context(|| dir.display().to_string())
        }
        _ => Ok(()),
    }
}

/// `venv.new` becomes `venv` and the old one `venv.old`; it is put back if that fails.
fn swap(paths: &Paths, new: &Path) -> Result<()> {
    let venv = paths.data.join("venv");
    let old = paths.data.join("venv.old");
    remove(&old)?;
    let replaced = venv.exists();
    if replaced {
        fs::rename(&venv, &old).context("move the old environment away")?;
    }
    if let Err(e) = fs::rename(new, &venv) {
        if replaced {
            fs::rename(&old, &venv).context("put the old environment back")?;
        }
        return Err(e).context("move the new environment into place");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel_mac_is_not_supported() {
        let why = platform("macos", "x86_64").unwrap_err();
        assert!(
            why.contains("Intel Mac") && why.contains("not supported"),
            "{why}"
        );
        assert!(platform("windows", "x86_64").is_err());
        assert!(platform("linux", "riscv64").is_err());
    }

    #[test]
    fn supported_platforms_have_pinned_hashed_requirements() {
        for (os, arch, torch) in [
            ("linux", "x86_64", "torch==2.9.1+cpu "),
            ("linux", "aarch64", "torch==2.9.1+cpu "),
            ("macos", "aarch64", "torch==2.9.1 "),
        ] {
            let text = requirements(platform(os, arch).unwrap());
            for pin in [
                torch,
                "transformers==5.27.1 ",
                "zyphra-textnorm==0.4.3 ",
                "soundfile==0.14.0 ",
            ] {
                assert!(text.contains(pin), "{os} {arch}: {pin}");
            }
            assert!(text.contains("--hash=sha256:"));
        }
    }

    #[test]
    fn cache_hash_covers_worker_and_requirements() {
        let base = hash_of("w", "r");
        assert_ne!(base, hash_of("w", "r2"));
        assert_ne!(base, hash_of("w2", "r"));
        assert_ne!(hash_of("ab", "c"), hash_of("a", "bc"));
    }

    #[test]
    fn needs_6_gb_free_and_warns_below_8_gb_ram() {
        assert!(preflight(5_900_000_000, 16_000_000_000).is_err());
        assert_eq!(preflight(6_000_000_000, 16_000_000_000), Ok(None));
        let warning = preflight(9_000_000_000, 4_000_000_000).unwrap().unwrap();
        assert!(warning.contains("8 GB"), "{warning}");
    }
}
