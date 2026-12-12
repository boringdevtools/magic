//! k8s/gcloud/node file parsers, mtime cache (T7). File access goes through [`Fs`] so tests count reads.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub trait Fs {
    fn read(&self, p: &Path) -> Option<String>;
    fn mtime(&self, p: &Path) -> Option<SystemTime>;
}

pub struct RealFs;
impl Fs for RealFs {
    fn read(&self, p: &Path) -> Option<String> {
        std::fs::read_to_string(p).ok()
    }
    fn mtime(&self, p: &Path) -> Option<SystemTime> {
        std::fs::metadata(p).and_then(|m| m.modified()).ok()
    }
}

fn unquote(s: &str) -> &str {
    s.trim().trim_matches(|c| c == '"' || c == '\'')
}

/// `current-context: x` (top-level key) of a kubeconfig.
pub fn kube_current(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix("current-context:"))
        .map(|v| unquote(v.split('#').next().unwrap_or("")).to_string())
        .filter(|v| !v.is_empty())
}

pub fn k8s_alias(ctx: &str, alias: &BTreeMap<String, String>) -> String {
    alias.get(ctx).cloned().unwrap_or_else(|| ctx.to_string())
}

/// Kubeconfig context with an mtime cache: unchanged mtimes of every file → no file is read.
#[derive(Default)]
pub struct K8sCache {
    key: Vec<(PathBuf, Option<SystemTime>)>,
    value: Option<String>,
}

impl K8sCache {
    /// `kubeconfig` = `$KUBECONFIG` (`:`-separated) or, when empty, `default` (`~/.kube/config`).
    /// The first file that sets `current-context` wins.
    pub fn get(&mut self, kubeconfig: Option<&str>, default: &Path, fs: &dyn Fs) -> Option<String> {
        let paths: Vec<PathBuf> = match kubeconfig.filter(|s| !s.is_empty()) {
            Some(k) => k
                .split(':')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect(),
            None => vec![default.to_path_buf()],
        };
        let key: Vec<_> = paths.iter().map(|p| (p.clone(), fs.mtime(p))).collect();
        if key == self.key {
            return self.value.clone();
        }
        self.value = paths.iter().find_map(|p| kube_current(&fs.read(p)?));
        self.key = key;
        self.value.clone()
    }
}

/// `[core] project = x` of an ini text.
pub fn ini_core_project(text: &str) -> Option<String> {
    let mut in_core = false;
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            in_core = l == "[core]";
        } else if in_core
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == "project"
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// gcloud project: `<dir>/active_config` (or `active_name` from `$CLOUDSDK_ACTIVE_CONFIG_NAME`,
/// default `default`) → `<dir>/configurations/config_<name>`.
pub fn gcloud_project(dir: &Path, active_env: Option<&str>, fs: &dyn Fs) -> Option<String> {
    let name = match active_env.filter(|s| !s.is_empty()) {
        Some(n) => n.to_string(),
        None => fs.read(&dir.join("active_config"))?.trim().to_string(),
    };
    if name.is_empty() || name.contains('/') {
        return None;
    }
    ini_core_project(&fs.read(&dir.join("configurations").join(format!("config_{name}")))?)
}

fn node_in(dir: &Path, fs: &dyn Fs) -> Option<String> {
    let clean = |s: &str| {
        let s = s.trim().trim_start_matches('v');
        (!s.is_empty()).then(|| s.to_string())
    };
    for f in [".nvmrc", ".node-version"] {
        if let Some(v) = fs.read(&dir.join(f)).and_then(|t| clean(t.lines().next()?)) {
            return Some(v);
        }
    }
    fs.read(&dir.join(".tool-versions"))?.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        matches!(w.next()?, "nodejs" | "node").then(|| clean(w.next()?))?
    })
}

/// Nearest `.nvmrc` / `.node-version` / `.tool-versions` walking up from `cwd`.
pub fn node_version(cwd: &Path, fs: &dyn Fs) -> Option<String> {
    cwd.ancestors().find_map(|d| node_in(d, fs))
}

/// Node version, recomputed only when the cwd changes.
#[derive(Default)]
pub struct NodeCache {
    cwd: Option<PathBuf>,
    value: Option<String>,
}

impl NodeCache {
    pub fn get(&mut self, cwd: &Path, fs: &dyn Fs) -> Option<String> {
        if self.cwd.as_deref() != Some(cwd) {
            self.value = node_version(cwd, fs);
            self.cwd = Some(cwd.to_path_buf());
        }
        self.value.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::time::Duration;

    struct Mem {
        files: HashMap<PathBuf, (String, u64)>,
        reads: Cell<u32>,
    }
    impl Mem {
        fn new(f: &[(&str, &str)]) -> Mem {
            Mem {
                files: f
                    .iter()
                    .map(|(p, t)| (PathBuf::from(p), (t.to_string(), 1)))
                    .collect(),
                reads: Cell::new(0),
            }
        }
    }
    impl Fs for Mem {
        fn read(&self, p: &Path) -> Option<String> {
            self.reads.set(self.reads.get() + 1);
            self.files.get(p).map(|f| f.0.clone())
        }
        fn mtime(&self, p: &Path) -> Option<SystemTime> {
            self.files
                .get(p)
                .map(|f| SystemTime::UNIX_EPOCH + Duration::from_secs(f.1))
        }
    }

    #[test]
    fn k8s_second_file_alias_and_cache() {
        let fs = Mem::new(&[
            ("/a", "apiVersion: v1\nkind: Config\n"),
            ("/b", "current-context: \"gke_p_z_prod\"\n"),
        ]);
        let mut c = K8sCache::default();
        let d = Path::new("/home/u/.kube/config");
        assert_eq!(
            c.get(Some("/a:/b"), d, &fs).as_deref(),
            Some("gke_p_z_prod")
        );
        let n = fs.reads.get();
        assert!(n >= 2);
        assert_eq!(
            c.get(Some("/a:/b"), d, &fs).as_deref(),
            Some("gke_p_z_prod")
        );
        assert_eq!(fs.reads.get(), n, "unchanged mtimes read nothing");
        let al = BTreeMap::from([("gke_p_z_prod".to_string(), "prod".to_string())]);
        assert_eq!(k8s_alias("gke_p_z_prod", &al), "prod");
        assert_eq!(k8s_alias("other", &al), "other");
        assert_eq!(
            K8sCache::default().get(None, d, &fs),
            None,
            "no file → hidden"
        );
    }

    #[test]
    fn gcloud() {
        let fs = Mem::new(&[
            ("/g/active_config", "work\n"),
            (
                "/g/configurations/config_work",
                "[compute]\nzone = z\n[core]\nproject = p1\n",
            ),
        ]);
        assert_eq!(
            gcloud_project(Path::new("/g"), None, &fs).as_deref(),
            Some("p1")
        );
        assert_eq!(gcloud_project(Path::new("/nope"), None, &fs), None);
    }

    #[test]
    fn node_sources_and_cache() {
        let fs = Mem::new(&[
            ("/w/.nvmrc", "v20.11.0\n"),
            ("/t/.tool-versions", "python 3.12\nnodejs 22.1.0\n"),
            ("/n/.node-version", "18.0.0"),
        ]);
        let p = Path::new;
        assert_eq!(node_version(p("/w/a/b"), &fs).as_deref(), Some("20.11.0"));
        assert_eq!(node_version(p("/t"), &fs).as_deref(), Some("22.1.0"));
        assert_eq!(node_version(p("/n/x"), &fs).as_deref(), Some("18.0.0"));
        assert_eq!(node_version(p("/z"), &fs), None);
        let mut c = NodeCache::default();
        c.get(p("/w/a"), &fs);
        let n = fs.reads.get();
        assert_eq!(c.get(p("/w/a"), &fs).as_deref(), Some("20.11.0"));
        assert_eq!(fs.reads.get(), n);
        assert_eq!(c.get(p("/z"), &fs), None);
    }
}
