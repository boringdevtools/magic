//! rclone child processes for `magic drive`: captured stdout, stderr captured and forwarded
//! live to our stderr. The crypt env (obscured passwords, D3) goes into the child's env only.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

use crate::cmd::common;

pub struct Rclone {
    pub bin: PathBuf,
    pub env: Vec<(String, String)>,
}

pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
}

impl Rclone {
    /// `rclone` from `PATH`; `None` when missing.
    pub fn find() -> Option<Rclone> {
        common::which("rclone").map(|bin| Rclone { bin, env: vec![] })
    }

    /// Runs `rclone <args>`; stdin is null, stderr is forwarded line by line as it arrives.
    pub fn run(&self, args: &[String]) -> Result<Out> {
        self.run_inner(args, true)
    }

    /// As `run`, without forwarding stderr (probes such as `lsf`).
    pub fn run_quiet(&self, args: &[String]) -> Result<Out> {
        self.run_inner(args, false)
    }

    fn run_inner(&self, args: &[String], forward: bool) -> Result<Out> {
        let mut child = Command::new(&self.bin)
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot run {}", self.bin.display()))?;
        let err = child.stderr.take().context("rclone: no stderr")?;
        let tee = std::thread::spawn(move || {
            let mut all = String::new();
            let mut r = BufReader::new(err);
            let mut line = Vec::new();
            while let Ok(n) = r.read_until(b'\n', &mut line) {
                if n == 0 {
                    break;
                }
                if forward {
                    let _ = std::io::stderr().write_all(&line);
                }
                all.push_str(&String::from_utf8_lossy(&line));
                line.clear();
            }
            all
        });
        let mut stdout = Vec::new();
        if let Some(mut o) = child.stdout.take() {
            o.read_to_end(&mut stdout)
                .context("rclone: reading stdout")?;
        }
        let status = child.wait().context("rclone")?;
        let stderr = tee.join().unwrap_or_default();
        Ok(Out {
            code: status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr,
        })
    }

    pub fn version(&self) -> Result<Out> {
        self.run_quiet(&["version".to_string()])
    }

    pub fn lsf(&self, path: &str) -> Result<Out> {
        self.run_quiet(&["lsf".to_string(), path.to_string()])
    }

    pub fn touch(&self, path: &str) -> Result<Out> {
        self.run(&["touch".to_string(), path.to_string()])
    }

    /// One file (`rclone deletefile`).
    pub fn delete(&self, path: &str) -> Result<Out> {
        self.run(&["deletefile".to_string(), path.to_string()])
    }

    pub fn mkdir(&self, path: &str) -> Result<Out> {
        self.run(&["mkdir".to_string(), path.to_string()])
    }
}

/// `1.76.1` from `rclone v1.76.1[-suffix]` (first line), else empty.
pub fn version_number(stdout: &str) -> String {
    let line = stdout.lines().next().unwrap_or("").trim();
    line.strip_prefix("rclone v")
        .map(|r| {
            r.chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_number_table() {
        assert_eq!(version_number("rclone v1.76.1\n- os"), "1.76.1");
        assert_eq!(version_number("rclone v1.60.1-DEV"), "1.60.1");
        assert_eq!(version_number("garbage"), "");
        assert_eq!(version_number(""), "");
    }
}
