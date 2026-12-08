//! Pure builders: backend command lines, inotify handling, systemd unit text.

use super::config::{Backend, Job, Mode};
use std::time::Duration;

/// `(program, args)` for one sync of `job`.
pub fn sync_command(j: &Job) -> (String, Vec<String>) {
    let mut a: Vec<String> = Vec::new();
    match j.backend {
        Backend::Rclone => {
            a.push("-v".into());
            a.push(
                match j.mode {
                    Mode::Sync => "sync",
                    Mode::Copy => "copy",
                    Mode::Bisync => "bisync",
                }
                .into(),
            );
            a.push(j.source.clone());
            a.push(j.dest.clone());
            if j.dry_run {
                a.push("--dry-run".into());
            }
            a.extend(j.args.iter().cloned());
            ("rclone".into(), a)
        }
        Backend::Rsync => {
            a.push("-a".into());
            a.push("--delete".into());
            if j.dry_run {
                a.push("-n".into());
                a.push("-v".into());
            }
            a.extend(j.args.iter().cloned());
            // Trailing slash: mirror the directory's contents.
            a.push(format!("{}/", j.source.trim_end_matches('/')));
            a.push(j.dest.clone());
            ("rsync".into(), a)
        }
    }
}

/// `inotifywait` arguments: wait for one event or the interval timeout.
pub fn watch_args(j: &Job) -> Vec<String> {
    vec![
        "-q".into(),
        "-r".into(),
        "--timeout".into(),
        j.interval.as_secs().to_string(),
        "-e".into(),
        j.events.join(","),
        j.source.clone(),
    ]
}

/// What to do after `inotifywait` exits.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Event seen: wait `delay` (more changes coalesce), then sync.
    Debounce,
    /// Timeout: sync now.
    SyncNow,
    /// inotifywait failed: report, back off, retry.
    Backoff,
}

pub fn on_inotify_exit(code: Option<i32>) -> Step {
    match code {
        Some(0) => Step::Debounce,
        Some(2) => Step::SyncNow,
        _ => Step::Backoff,
    }
}

pub const BACKOFF: Duration = Duration::from_secs(10);

pub fn unit_name(job: &str) -> String {
    format!("magic-sync@{job}.service")
}

/// Template unit; `%i` is the job name.
pub fn unit_text(exe: &str) -> String {
    format!(
        "[Unit]\nDescription=magic sync job %i\nAfter=network-online.target\n\n[Service]\nExecStart=\"{exe}\" sync run %i\nRestart=on-failure\nRestartSec=30\n\n[Install]\nWantedBy=default.target\n"
    )
}

/// True if `loginctl show-user -p Linger` output says lingering is on.
pub fn linger_enabled(out: &str) -> bool {
    out.lines().any(|l| l.trim() == "Linger=yes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::sync::config::parse;

    fn job(extra: &str) -> Job {
        let t = format!("[[job]]\nname=\"a\"\nsource=\"/s/\"\ndest=\"h:/d\"\n{extra}");
        parse(&t, "/h").unwrap().remove(0)
    }

    #[test]
    fn rclone_cmds() {
        let (p, a) = sync_command(&job(""));
        assert_eq!(
            (p.as_str(), a),
            (
                "rclone",
                ["-v", "sync", "/s/", "h:/d"].map(String::from).to_vec()
            )
        );
        let (_, a) = sync_command(&job("mode=\"bisync\"\ndry_run=true\nargs=[\"--x\"]"));
        assert_eq!(
            a,
            ["-v", "bisync", "/s/", "h:/d", "--dry-run", "--x"].map(String::from)
        );
    }

    #[test]
    fn rsync_cmd() {
        let (p, a) = sync_command(&job("backend=\"rsync\"\ndry_run=true\nargs=[\"-z\"]"));
        assert_eq!(p, "rsync");
        assert_eq!(
            a,
            ["-a", "--delete", "-n", "-v", "-z", "/s/", "h:/d"].map(String::from)
        );
    }

    #[test]
    fn inotify() {
        let a = watch_args(&job("interval=60"));
        assert_eq!(
            a,
            [
                "-q",
                "-r",
                "--timeout",
                "60",
                "-e",
                "modify,delete,create,move",
                "/s/"
            ]
            .map(String::from)
        );
        assert_eq!(on_inotify_exit(Some(0)), Step::Debounce);
        assert_eq!(on_inotify_exit(Some(2)), Step::SyncNow);
        assert_eq!(on_inotify_exit(Some(1)), Step::Backoff);
        assert_eq!(on_inotify_exit(None), Step::Backoff);
    }

    #[test]
    fn unit() {
        let u = unit_text("/bin/magic");
        assert!(u.contains("ExecStart=\"/bin/magic\" sync run %i"));
        assert!(u.contains("WantedBy=default.target"));
        assert_eq!(unit_name("x"), "magic-sync@x.service");
        assert!(linger_enabled("Linger=yes\n"));
        assert!(!linger_enabled("Linger=no\n"));
    }
}
