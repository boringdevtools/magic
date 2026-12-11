//! Marketplace formats (teach-2-eval.md 2.5/2.6): `teach-index.toml`, `lock.toml`, `teach.toml`,
//! URL normalisation, market names, `tool[@market][#sha40]`. Pure: no I/O, no env.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use super::doc::{string_problem, valid_doc_name};
use super::types::Kind;

/// Names a user cannot give a marketplace.
pub const RESERVED_MARKETS: [&str; 4] = ["default", "local", "user", "project"];

fn check_schema(text: &str, what: &str) -> Result<()> {
    let table: toml::Table = toml::from_str(text).map_err(|e| anyhow!("invalid {what}: {e}"))?;
    match table.get("schema") {
        Some(toml::Value::Integer(1)) => Ok(()),
        Some(toml::Value::Integer(n)) if *n > 1 => {
            bail!("{what}: schema {n} is newer than this magic reads (1): update magic")
        }
        Some(_) => bail!("{what}: schema must be 1"),
        None => bail!("{what}: missing `schema`"),
    }
}

fn de<T: for<'a> Deserialize<'a>>(text: &str, what: &str) -> Result<T> {
    toml::from_str(text).map_err(|e| anyhow!("invalid {what}: {e}"))
}

fn ser<T: Serialize>(v: &T, what: &str) -> Result<String> {
    toml::to_string(v).map_err(|e| anyhow!("cannot write {what}: {e}"))
}

// ---------------------------------------------------------------- teach-index.toml

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDoc {
    pub name: String,
    pub path: String,
    #[serde(with = "kind_str")]
    pub kind: Kind,
    pub summary: String,
    pub doc_version: i64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexOverlay {
    pub name: String,
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub schema: i64,
    pub name: String,
    pub owner: String,
    #[serde(default, rename = "doc")]
    pub docs: Vec<IndexDoc>,
    #[serde(default, rename = "overlay", skip_serializing_if = "Vec::is_empty")]
    pub overlays: Vec<IndexOverlay>,
}

impl Index {
    pub fn new(name: &str, owner: &str, docs: Vec<IndexDoc>) -> Index {
        Index {
            schema: 1,
            name: name.into(),
            owner: owner.into(),
            docs,
            overlays: Vec::new(),
        }
    }
}

/// `Kind` only derives `Deserialize` (types.rs); write it as its lowercase string.
mod kind_str {
    use super::Kind;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(k: &Kind, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(k.as_str())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Kind, D::Error> {
        Kind::deserialize(d)
    }
}

/// A repo-relative doc path: non-empty, no `..`, not absolute, no backslash, no empty or `.` part.
pub fn valid_doc_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains(':')
        && string_problem(p).is_none()
        && p.split('/')
            .all(|c| !c.is_empty() && c != "." && c != ".." && !c.eq_ignore_ascii_case(".git"))
}

fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub const MAX_DOCS: usize = 1000;

/// Parse and validate an index (schema, names, paths, hashes, display strings).
pub fn parse_index(text: &str) -> Result<Index> {
    check_schema(text, "teach-index.toml")?;
    let idx: Index = de(text, "teach-index.toml")?;
    for (what, s) in [("name", &idx.name), ("owner", &idx.owner)] {
        if let Some(why) = string_problem(s) {
            bail!("teach-index.toml: {what}: {why}");
        }
    }
    if idx.docs.len() > MAX_DOCS {
        bail!("teach-index.toml: more than {MAX_DOCS} docs");
    }
    let mut seen = std::collections::BTreeSet::new();
    for d in &idx.docs {
        if !seen.insert(d.name.as_str()) {
            bail!("teach-index.toml: doc `{}` listed twice", d.name);
        }
        if !valid_doc_name(&d.name) {
            bail!("teach-index.toml: doc name `{}` is not valid", d.name);
        }
        if !valid_doc_path(&d.path) {
            bail!(
                "teach-index.toml: doc `{}`: path `{}` is not a safe relative path",
                d.name,
                d.path
            );
        }
        if let Some(why) = string_problem(&d.summary) {
            bail!("teach-index.toml: doc `{}`: summary: {why}", d.name);
        }
        if d.doc_version < 1 {
            bail!(
                "teach-index.toml: doc `{}`: doc_version must be >= 1",
                d.name
            );
        }
        if !valid_sha256(&d.sha256) {
            bail!(
                "teach-index.toml: doc `{}`: sha256 must be 64 lowercase hex",
                d.name
            );
        }
    }
    if idx.overlays.len() > MAX_DOCS {
        bail!("teach-index.toml: more than {MAX_DOCS} overlays");
    }
    let mut seen = std::collections::BTreeSet::new();
    for o in &idx.overlays {
        if !seen.insert(o.name.as_str()) {
            bail!("teach-index.toml: overlay `{}` listed twice", o.name);
        }
        if !valid_doc_name(&o.name) {
            bail!("teach-index.toml: overlay name `{}` is not valid", o.name);
        }
        if !valid_doc_path(&o.path) {
            bail!(
                "teach-index.toml: overlay `{}`: path `{}` is not a safe relative path",
                o.name,
                o.path
            );
        }
        if !valid_sha256(&o.sha256) {
            bail!(
                "teach-index.toml: overlay `{}`: sha256 must be 64 lowercase hex",
                o.name
            );
        }
    }
    Ok(idx)
}

pub fn index_to_string(idx: &Index) -> Result<String> {
    ser(idx, "teach-index.toml")
}

// ---------------------------------------------------------------- lock.toml

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub url: String,
    pub commit: String,
    pub sha256: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    pub schema: i64,
    /// Keys are `<tool>@<market>`.
    #[serde(default)]
    pub doc: BTreeMap<String, LockEntry>,
    /// Keys are `<tool>@<market>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overlay: BTreeMap<String, LockEntry>,
}

impl Default for Lock {
    fn default() -> Lock {
        Lock {
            schema: 1,
            doc: BTreeMap::new(),
            overlay: BTreeMap::new(),
        }
    }
}

pub fn lock_key(tool: &str, market: &str) -> String {
    format!("{tool}@{market}")
}

pub fn valid_sha40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn parse_lock(text: &str) -> Result<Lock> {
    check_schema(text, "lock.toml")?;
    let lock: Lock = de(text, "lock.toml")?;
    for (k, e) in lock.doc.iter().chain(lock.overlay.iter()) {
        if split_key(k).is_none() {
            bail!("lock.toml: key `{k}` is not <tool>@<market>");
        }
        if !valid_sha40(&e.commit) {
            bail!("lock.toml: `{k}`: commit must be 40 lowercase hex");
        }
        if !valid_sha256(&e.sha256) {
            bail!("lock.toml: `{k}`: sha256 must be 64 lowercase hex");
        }
    }
    Ok(lock)
}

fn split_key(k: &str) -> Option<(&str, &str)> {
    let (t, m) = k.split_once('@')?;
    (valid_doc_name(t) && valid_market_shape(m)).then_some((t, m))
}

pub fn lock_to_string(lock: &Lock) -> Result<String> {
    ser(lock, "lock.toml")
}

// ---------------------------------------------------------------- teach.toml

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marketplace {
    pub name: String,
    pub url: String,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "yes")]
    pub default: bool,
    #[serde(default, rename = "marketplace")]
    pub marketplaces: Vec<Marketplace>,
}

fn yes() -> bool {
    true
}

impl Default for Config {
    fn default() -> Config {
        Config {
            default: true,
            marketplaces: Vec::new(),
        }
    }
}

/// `teach.toml` has no schema key in the plan; one is tolerated only if it is 1.
pub fn parse_config(text: &str, allow_file: bool) -> Result<Config> {
    let table: toml::Table =
        toml::from_str(text).map_err(|e| anyhow!("invalid teach.toml: {e}"))?;
    if table.contains_key("schema") {
        check_schema(text, "teach.toml")?;
    }
    let cfg: Config = de(text, "teach.toml")?;
    let mut seen = std::collections::BTreeSet::new();
    for m in &cfg.marketplaces {
        check_market_name(&m.name)?;
        if !seen.insert(m.name.as_str()) {
            bail!("teach.toml: marketplace `{}` listed twice", m.name);
        }
        normalize_url(&m.url, allow_file).map_err(|e| anyhow!("teach.toml: `{}`: {e}", m.name))?;
        if let Some(r) = &m.git_ref {
            check_ref(r)?;
        }
    }
    Ok(cfg)
}

pub fn config_to_string(cfg: &Config) -> Result<String> {
    ser(cfg, "teach.toml")
}

/// A git ref as typed by the user: no leading `-`, no whitespace/control, no `..`.
pub fn check_ref(r: &str) -> Result<()> {
    let ok = !r.is_empty()
        && r.len() <= 200
        && !r.starts_with('-')
        && !r.contains("..")
        && r.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-+@".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(anyhow!("invalid ref `{r}`"))
    }
}

// ---------------------------------------------------------------- market names

fn valid_market_shape(s: &str) -> bool {
    valid_doc_name(s)
}

/// A name a user may give a marketplace: `[a-z0-9][a-z0-9-]{0,39}`, not `default` or `local`.
pub fn check_market_name(name: &str) -> Result<()> {
    if !valid_market_shape(name) {
        bail!("marketplace name `{name}` must match [a-z0-9][a-z0-9-]{{0,39}}");
    }
    if RESERVED_MARKETS.contains(&name) {
        bail!("marketplace name `{name}` is reserved");
    }
    Ok(())
}

// ---------------------------------------------------------------- URLs

fn repo_part(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Normalise a marketplace URL. `allow_file` (caller reads `MAGIC_TEACH_ALLOW_FILE=1`) admits local
/// paths and `file://`. Rejects `ext::`, `http://`, other transports, option-like and odd input.
pub fn normalize_url(input: &str, allow_file: bool) -> Result<String> {
    let u = input.trim();
    if u.is_empty() || u.starts_with('-') || u.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        bail!("invalid marketplace url");
    }
    if u.starts_with("ext::") || u.contains("::") {
        bail!("url transport not allowed: `{u}`");
    }
    if let Some(rest) = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("ssh://"))
    {
        let authority = rest.split('/').next().unwrap_or("");
        let (userinfo, hostport) = authority.rsplit_once('@').unwrap_or(("", authority));
        let host = hostport.split(':').next().unwrap_or("");
        if host.is_empty() || !rest.contains('/') {
            bail!("url needs a host and a path: `{u}`");
        }
        if host.starts_with('-') || userinfo.starts_with('-') {
            bail!("url host must not start with `-`: `{u}`");
        }
        if userinfo.contains(':') {
            bail!("url must not embed a password");
        }
        return Ok(u.to_string());
    }
    if u.starts_with("http://") {
        bail!("http:// is not allowed: use https://");
    }
    if let Some(rest) = u.strip_prefix("file://") {
        if !allow_file {
            bail!("file:// urls are not allowed");
        }
        if !rest.starts_with('/') {
            bail!("file:// url needs an absolute path");
        }
        return Ok(u.to_string());
    }
    if let Some(rest) = u.strip_prefix("git@") {
        let ok = rest.split_once(':').is_some_and(|(h, p)| {
            !h.is_empty()
                && h.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))
                && !p.is_empty()
                && !p.starts_with('/')
        });
        if !ok {
            bail!("invalid git@host:path url: `{u}`");
        }
        return Ok(u.to_string());
    }
    if u.contains("://") {
        bail!("url scheme not allowed: `{u}`");
    }
    if let Some((owner, repo)) = u.split_once('/')
        && repo_part(owner)
        && repo_part(repo.strip_suffix(".git").unwrap_or(repo))
        && !repo.contains('/')
        && !u.starts_with('.')
    {
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        return Ok(format!("https://github.com/{owner}/{repo}.git"));
    }
    if u.starts_with('/') || u.starts_with("./") || u.starts_with("../") {
        if !allow_file {
            bail!("local paths are not allowed as marketplace urls");
        }
        return Ok(u.to_string());
    }
    bail!("unrecognised marketplace url `{u}`: use https://…, ssh://…, git@host:path or owner/repo")
}

// ---------------------------------------------------------------- tool[@market][#sha40]

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub tool: String,
    pub market: Option<String>,
    pub sha: Option<String>,
}

/// Parse `tool[@market][#<sha40>]`. The market may be `default` or `local`.
pub fn parse_spec(s: &str) -> Result<Spec> {
    let (head, sha) = match s.split_once('#') {
        Some((h, sha)) => {
            if !valid_sha40(sha) {
                bail!("`#` must be followed by a 40-char lowercase hex commit");
            }
            (h, Some(sha.to_string()))
        }
        None => (s, None),
    };
    let (tool, market) = match head.split_once('@') {
        Some((t, m)) => {
            if !valid_market_shape(m) {
                bail!("invalid marketplace name `{m}`");
            }
            (t, Some(m.to_string()))
        }
        None => (head, None),
    };
    if !valid_doc_name(tool) {
        bail!("invalid tool name `{tool}`");
    }
    Ok(Spec {
        tool: tool.into(),
        market,
        sha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const C: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn index_round_trip() {
        let idx = Index::new(
            "acme",
            "Acme",
            vec![IndexDoc {
                name: "auth0".into(),
                path: "docs/auth0.toml".into(),
                kind: Kind::Cli,
                summary: "Auth0 CLI".into(),
                doc_version: 2,
                sha256: H.into(),
            }],
        );
        let text = index_to_string(&idx).unwrap();
        assert!(text.contains("[[doc]]"));
        assert_eq!(parse_index(&text).unwrap(), idx);
    }

    #[test]
    fn index_empty_docs_ok() {
        let idx = parse_index("schema = 1\nname = \"a\"\nowner = \"b\"\n").unwrap();
        assert!(idx.docs.is_empty());
    }

    #[test]
    fn schema_two_rejected_everywhere() {
        let e = parse_index("schema = 2\nname = \"a\"\nowner = \"b\"\n").unwrap_err();
        assert!(e.to_string().contains("update magic"));
        assert!(
            parse_lock("schema = 2\n")
                .unwrap_err()
                .to_string()
                .contains("update magic")
        );
        assert!(parse_config("schema = 2\n", false).is_err());
        assert!(parse_index("name = \"a\"\nowner = \"b\"\n").is_err());
    }

    fn index_with(path: &str) -> String {
        format!(
            "schema = 1\nname = \"a\"\nowner = \"b\"\n[[doc]]\nname = \"x\"\npath = '{path}'\nkind = \"cli\"\nsummary = \"s\"\ndoc_version = 1\nsha256 = \"{H}\"\n"
        )
    }

    #[test]
    fn index_paths() {
        assert!(parse_index(&index_with("docs/x.toml")).is_ok());
        for bad in [
            "../x.toml",
            "a/../x.toml",
            "/etc/x.toml",
            "a\\x.toml",
            "",
            "a//x.toml",
            "./x.toml",
            "C:x",
        ] {
            assert!(parse_index(&index_with(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn index_rejects_dupes_many_and_dotgit() {
        assert!(parse_index(&index_with(".git/x.toml")).is_err());
        assert!(parse_index(&index_with("a/.GIT/x.toml")).is_err());
        let one = index_with("x.toml");
        let doc = &one[one.find("[[doc]]").unwrap()..];
        assert!(parse_index(&format!("{one}{doc}")).is_err());
        let mut many = String::from("schema = 1\nname = \"a\"\nowner = \"b\"\n");
        for i in 0..1001 {
            many.push_str(&doc.replace("\"x\"", &format!("\"d{i}\"")));
        }
        assert!(parse_index(&many).unwrap_err().to_string().contains("1000"));
    }

    #[test]
    fn index_bad_fields() {
        let t = index_with("x.toml").replace(H, "abc");
        assert!(parse_index(&t).is_err());
        let t = index_with("x.toml").replace("doc_version = 1", "doc_version = 0");
        assert!(parse_index(&t).is_err());
        let t = index_with("x.toml").replace("name = \"x\"", "name = \"X!\"");
        assert!(parse_index(&t).is_err());
    }

    #[test]
    fn lock_round_trip() {
        let mut lock = Lock::default();
        lock.doc.insert(
            lock_key("auth0", "default"),
            LockEntry {
                url: "https://github.com/a/b.git".into(),
                commit: C.into(),
                sha256: H.into(),
                pinned: true,
            },
        );
        let text = lock_to_string(&lock).unwrap();
        assert!(text.contains("[doc.\"auth0@default\"]"));
        assert_eq!(parse_lock(&text).unwrap(), lock);
        assert_eq!(parse_lock("schema = 1\n").unwrap(), Lock::default());
    }

    #[test]
    fn lock_rejects_bad_values() {
        let ok = format!(
            "schema = 1\n[doc.\"a@m\"]\nurl = \"u\"\ncommit = \"{C}\"\nsha256 = \"{H}\"\npinned = false\n"
        );
        assert!(parse_lock(&ok).is_ok());
        assert!(parse_lock(&ok.replace(C, "abc")).is_err());
        assert!(parse_lock(&ok.replace("a@m", "nomarket")).is_err());
        assert!(parse_lock(&ok.replace(H, "zz")).is_err());
    }

    #[test]
    fn config_round_trip() {
        let cfg = Config {
            default: false,
            marketplaces: vec![
                Marketplace {
                    name: "acme".into(),
                    url: "https://example.com/a.git".into(),
                    git_ref: Some("main".into()),
                },
                Marketplace {
                    name: "b".into(),
                    url: "git@example.com:a/b.git".into(),
                    git_ref: None,
                },
            ],
        };
        let text = config_to_string(&cfg).unwrap();
        assert!(text.contains("ref = \"main\""));
        assert_eq!(parse_config(&text, false).unwrap(), cfg);
    }

    #[test]
    fn config_defaults_and_rules() {
        assert_eq!(parse_config("", false).unwrap(), Config::default());
        for name in ["default", "local", "Bad", ""] {
            let t = format!("[[marketplace]]\nname = \"{name}\"\nurl = \"https://e.com/a\"\n");
            assert!(parse_config(&t, false).is_err(), "{name}");
        }
        let dup = "[[marketplace]]\nname = \"a\"\nurl = \"https://e.com/a\"\n[[marketplace]]\nname = \"a\"\nurl = \"https://e.com/b\"\n";
        assert!(parse_config(dup, false).is_err());
        let http = "[[marketplace]]\nname = \"a\"\nurl = \"http://e.com/a\"\n";
        assert!(parse_config(http, false).is_err());
        let r =
            "[[marketplace]]\nname = \"a\"\nurl = \"https://e.com/a\"\nref = \"--upload-pack=x\"\n";
        assert!(parse_config(r, false).is_err());
    }

    #[test]
    fn market_names() {
        assert!(check_market_name("acme-docs").is_ok());
        assert!(check_market_name("default").is_err());
        assert!(check_market_name("local").is_err());
        assert!(check_market_name("A").is_err());
        assert!(check_market_name(&"a".repeat(41)).is_err());
    }

    #[test]
    fn url_table() {
        let n = |u: &str| normalize_url(u, false).unwrap();
        assert_eq!(n("owner/repo"), "https://github.com/owner/repo.git");
        assert_eq!(n("owner/repo.git"), "https://github.com/owner/repo.git");
        assert_eq!(
            n("https://example.com/a/b.git"),
            "https://example.com/a/b.git"
        );
        assert_eq!(
            n("ssh://git@example.com/a/b.git"),
            "ssh://git@example.com/a/b.git"
        );
        assert_eq!(n("git@github.com:a/b.git"), "git@github.com:a/b.git");
        for bad in [
            "ext::sh -c id",
            "ext::x",
            "http://example.com/a.git",
            "file:///tmp/x",
            "/tmp/x",
            "./x",
            "../x",
            "-oProxyCommand=x",
            "",
            "https://",
            "ftp://e.com/a",
            "git://e.com/a",
            "git@host",
            "a/b/c",
            "https://e.com/a b",
            "ssh://-oProxyCommand=x/a",
            "ssh://-x@host/a",
            "https://-host/a",
            "https://user:pw@example.com/a.git",
        ] {
            assert!(normalize_url(bad, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn url_allow_file() {
        let n = |u: &str| normalize_url(u, true).unwrap();
        assert_eq!(n("/tmp/x/repo.git"), "/tmp/x/repo.git");
        assert_eq!(n("./repo"), "./repo");
        assert_eq!(n("file:///tmp/x"), "file:///tmp/x");
        assert!(normalize_url("ext::x", true).is_err());
        assert!(normalize_url("http://e.com/a", true).is_err());
        assert_eq!(n("owner/repo"), "https://github.com/owner/repo.git");
    }

    #[test]
    fn spec_parser() {
        let s = parse_spec("auth0").unwrap();
        assert_eq!((s.tool.as_str(), s.market, s.sha), ("auth0", None, None));
        let s = parse_spec("auth0@acme").unwrap();
        assert_eq!(s.market.as_deref(), Some("acme"));
        let s = parse_spec(&format!("auth0@acme#{C}")).unwrap();
        assert_eq!(
            (s.market.as_deref(), s.sha.as_deref()),
            (Some("acme"), Some(C))
        );
        assert_eq!(parse_spec(&format!("auth0#{C}")).unwrap().market, None);
        assert_eq!(
            parse_spec("a@default").unwrap().market.as_deref(),
            Some("default")
        );
        for bad in [
            "",
            "@m",
            "a@",
            "A",
            "a@M",
            "a#abc",
            &format!("a#{}", C.to_uppercase()),
            "a@b@c",
            "a#",
        ] {
            assert!(parse_spec(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn overlays_in_index_and_lock() {
        let old = "schema = 1\nname = \"x\"\nowner = \"o\"\n";
        let idx = parse_index(old).unwrap();
        assert!(idx.overlays.is_empty());
        assert!(!index_to_string(&idx).unwrap().contains("overlay"));
        let old_lock = "schema = 1\n";
        assert!(
            !lock_to_string(&parse_lock(old_lock).unwrap())
                .unwrap()
                .contains("overlay")
        );

        let t = format!(
            "{old}[[overlay]]\nname = \"auth0\"\npath = \"overlays/auth0.toml\"\nsha256 = \"{H}\"\n"
        );
        let idx = parse_index(&t).unwrap();
        assert_eq!(idx.overlays[0].name, "auth0");
        assert_eq!(parse_index(&index_to_string(&idx).unwrap()).unwrap(), idx);
        let dup =
            format!("{t}[[overlay]]\nname = \"auth0\"\npath = \"o/b.toml\"\nsha256 = \"{H}\"\n");
        assert!(parse_index(&dup).is_err());
        assert!(parse_index(&t.replace("overlays/auth0.toml", "../x.toml")).is_err());
        assert!(parse_index(&t.replace(H, "abc")).is_err());
        assert!(parse_index(&t.replace("name = \"auth0\"", "name = \"Bad Name\"")).is_err());

        let l = format!(
            "schema = 1\n[overlay.\"auth0@acme\"]\nurl = \"u\"\ncommit = \"{}\"\nsha256 = \"{H}\"\n",
            "a".repeat(40)
        );
        let lock = parse_lock(&l).unwrap();
        assert!(lock.overlay.contains_key("auth0@acme"));
        assert_eq!(parse_lock(&lock_to_string(&lock).unwrap()).unwrap(), lock);
        assert!(parse_lock(&l.replace("auth0@acme", "auth0")).is_err());
        assert!(parse_lock(&l.replace(H, "zz")).is_err());
        assert!(check_market_name("user").is_err() && check_market_name("project").is_err());
    }
}
