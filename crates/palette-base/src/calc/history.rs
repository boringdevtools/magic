//! Calculator history: the last 20 results copied from the convert mode, newest first
//! (`<state>/calc-history.json`, atomic).

use std::path::Path;

pub const CAP: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub value: String,
    pub what: String,
}

pub fn push(list: &mut Vec<Entry>, e: Entry) {
    list.retain(|x| x.value != e.value);
    list.insert(0, e);
    list.truncate(CAP);
}

pub fn load(path: &Path) -> Vec<Entry> {
    let Ok(s) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let v: serde_json::Value = serde_json::from_str(&s).unwrap_or_default();
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    Some(Entry {
                        value: e["v"].as_str()?.to_string(),
                        what: e["w"].as_str().unwrap_or("").to_string(),
                    })
                })
                .take(CAP)
                .collect()
        })
        .unwrap_or_default()
}

pub fn save(path: &Path, list: &[Entry]) {
    let v: Vec<_> = list
        .iter()
        .map(|e| serde_json::json!({"v": e.value, "w": e.what}))
        .collect();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::Value::Array(v).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_history_cap() {
        let mut l = Vec::new();
        for i in 0..30 {
            push(
                &mut l,
                Entry {
                    value: i.to_string(),
                    what: "= x".into(),
                },
            );
        }
        assert_eq!(l.len(), CAP);
        assert_eq!(l[0].value, "29");
        push(
            &mut l,
            Entry {
                value: "20".into(),
                what: "= y".into(),
            },
        );
        assert_eq!(
            (l.len(), l[0].value.as_str(), l[0].what.as_str()),
            (CAP, "20", "= y")
        );
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s/calc-history.json");
        save(&p, &l);
        assert_eq!(load(&p), l);
        assert!(load(&d.path().join("none")).is_empty());
    }
}
