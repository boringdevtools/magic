//! Pure `status` rows: jsonl, aligned tty line, hints, conflict filter.
use serde::Serialize;

use super::state::Status;

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub name: String,
    pub status: Status,
    pub last_run: u64,
    pub last_exit: i32,
    pub conflicts: usize,
    pub key_exported: bool,
    pub rclone: String,
}

pub fn line_json(row: &Row) -> String {
    serde_json::to_string(row).unwrap_or_default()
}

pub fn line_tty(row: &Row, name_width: usize) -> String {
    let run = if row.last_run == 0 {
        "never".to_string()
    } else {
        row.last_run.to_string()
    };
    format!(
        "{:<w$}  {:<12}  run {}  exit {}  conflicts {}  key {}",
        row.name,
        row.status.as_str(),
        run,
        row.last_exit,
        row.conflicts,
        if row.key_exported {
            "exported"
        } else {
            "not exported"
        },
        w = name_width
    )
}

pub fn hint(row: &Row) -> Option<String> {
    let n = &row.name;
    match row.status {
        Status::Ok => None,
        Status::Held => Some(format!(
            "hint: drive once {n} --dry-run, then drive once {n} --force"
        )),
        Status::Blocked | Status::NeedsResync => {
            Some(format!("hint: drive resync {n} --from local|remote|newer"))
        }
        Status::Error => Some(format!("hint: see the last run stderr (drive once {n})")),
        Status::New => Some(format!("hint: drive once {n}")),
    }
}

/// Paths of conflict copies (`conflict-<host>-` or `conflict-remote-` in the name).
pub fn conflicts(paths: &[String], host: &str) -> Vec<String> {
    let mine = format!("conflict-{host}-");
    paths
        .iter()
        .filter(|p| p.contains(&mine) || p.contains("conflict-remote-"))
        .cloned()
        .collect()
}

/// Names in `new` that are not in `old` (conflict copies to notify about).
pub fn new_conflicts(old: &[String], new: &[String]) -> Vec<String> {
    new.iter().filter(|n| !old.contains(n)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: Status) -> Row {
        Row {
            name: "docs".into(),
            status,
            last_run: 1700000000,
            last_exit: 0,
            conflicts: 2,
            key_exported: true,
            rclone: "1.76.1".into(),
        }
    }

    #[test]
    fn json_golden() {
        assert_eq!(
            line_json(&row(Status::NeedsResync)),
            r#"{"name":"docs","status":"needs resync","last_run":1700000000,"last_exit":0,"conflicts":2,"key_exported":true,"rclone":"1.76.1"}"#
        );
    }

    #[test]
    fn tty_golden() {
        assert_eq!(
            line_tty(&row(Status::Ok), 6),
            "docs    ok            run 1700000000  exit 0  conflicts 2  key exported"
        );
        let mut r = row(Status::New);
        r.last_run = 0;
        r.key_exported = false;
        assert_eq!(
            line_tty(&r, 4),
            "docs  new           run never  exit 0  conflicts 2  key not exported"
        );
    }

    #[test]
    fn hints() {
        assert_eq!(hint(&row(Status::Ok)), None);
        let h = |s| hint(&row(s)).unwrap();
        assert_eq!(
            h(Status::Held),
            "hint: drive once docs --dry-run, then drive once docs --force"
        );
        assert_eq!(
            h(Status::Blocked),
            "hint: drive resync docs --from local|remote|newer"
        );
        assert_eq!(h(Status::NeedsResync), h(Status::Blocked));
        assert!(h(Status::Error).contains("stderr"));
        assert_eq!(h(Status::New), "hint: drive once docs");
    }

    #[test]
    fn new_conflict_diff() {
        let o = vec!["a".to_string(), "b".to_string()];
        let n = vec!["b".to_string(), "c".to_string()];
        assert_eq!(new_conflicts(&o, &n), ["c"]);
        assert!(new_conflicts(&n, &n).is_empty());
        assert_eq!(new_conflicts(&[], &o), ["a", "b"]);
    }

    #[test]
    fn conflict_filter() {
        let p: Vec<String> = [
            "a.txt",
            "a.conflict-lap-1.txt",
            "b.conflict-other-1.txt",
            "c.conflict-remote-2",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            conflicts(&p, "lap"),
            vec![
                "a.conflict-lap-1.txt".to_string(),
                "c.conflict-remote-2".to_string()
            ]
        );
        assert!(conflicts(&[], "lap").is_empty());
    }
}
