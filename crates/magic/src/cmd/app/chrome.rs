//! Chrome's side: the policy file with the list of apps, the launcher entries it writes for
//! installed ones, and the window ids (`app_id`, class) it gives them.

use super::config::App;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const KEY: &str = "WebAppInstallForceList";

/// Chrome reads every file in this folder.
pub fn policy_file() -> PathBuf {
    let dir = std::env::var_os("MAGIC_APP_POLICY_DIR").filter(|d| !d.is_empty());
    let dir = dir.map_or_else(
        || PathBuf::from("/etc/opt/chrome/policies/managed"),
        PathBuf::from,
    );
    dir.join("magic-apps.json")
}

/// The first app with an address names it: Chrome knows only one name for each.
fn listed(apps: &[App]) -> Vec<&App> {
    let mut v: Vec<&App> = Vec::new();
    for a in apps {
        if v.iter().all(|b| b.url != a.url) {
            v.push(a);
        }
    }
    v
}

pub fn policy(apps: &[App]) -> String {
    let list: Vec<Value> = listed(apps)
        .iter()
        .map(|a| {
            json!({
                "url": a.url,
                "custom_name": a.name,
                "default_launch_container": "window",
            })
        })
        .collect();
    let v = json!({ KEY: list });
    format!("{v:#}\n")
}

/// The names in a policy file.
pub fn names(policy: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(policy).unwrap_or_default();
    let list = v[KEY].as_array().cloned().unwrap_or_default();
    let name = |a: &Value| {
        a["custom_name"]
            .as_str()
            .or(a["url"].as_str())
            .map(Into::into)
    };
    list.iter().filter_map(name).collect()
}

/// Other policy files with a list of apps: Chrome does not merge them.
pub fn other_lists(ours: &Path) -> Vec<PathBuf> {
    let dir = ours.parent().and_then(|d| std::fs::read_dir(d).ok());
    let files = dir.into_iter().flatten().flatten().map(|e| e.path());
    let has = |f: &PathBuf| std::fs::read_to_string(f).is_ok_and(|t| t.contains(KEY));
    let mut v: Vec<PathBuf> = files.filter(|f| f != ours && has(f)).collect();
    v.sort();
    v
}

/// The folder of the profile called `wanted`, which may be one already.
pub fn profile_dir(known: &[(String, String)], wanted: &str) -> String {
    let dir = known.iter().find(|(d, _)| d == wanted);
    let hit = dir.or_else(|| known.iter().find(|(_, n)| n.eq_ignore_ascii_case(wanted)));
    hit.map_or_else(|| wanted.to_owned(), |(d, _)| d.clone())
}

/// Gmail, Docs, Drive, Sheets, Slides and YouTube: Chrome brings them itself and opens them as a
/// tab, also when the policy asks for a window.
const TABS: [&str; 6] = [
    "fmgjjmmmlfnkbppncabfkddbjimcfncm",
    "mpnpojknpmmopombnjdcgaaiekajbnjb",
    "aghbiahbpaijignceidepookljebhfak",
    "fhihpiojkbmbpdjeoajapmgkhlnakfjf",
    "kefjledonklijopmnomlcbpllchaibag",
    "agimnkijcaahngcdmfeangaknmldooml",
];

/// The flag that opens the app in a window of its own.
pub fn start_flag(app: &App, entry: Option<&Entry>) -> String {
    match entry.filter(|e| !TABS.contains(&e.id.as_str())) {
        Some(e) => format!("--app-id={}", e.id),
        None => format!("--app={}", app.url),
    }
}

/// An installed app, from its launcher entry `chrome-<id>-<profile>.desktop`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    /// What its windows are called.
    pub class: String,
    pub name: String,
}

pub fn installed() -> Vec<Entry> {
    let base = match std::env::var("XDG_DATA_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"),
    };
    let dir = std::fs::read_dir(base.join("applications"));
    let files = dir.into_iter().flatten().flatten();
    let read = |f: std::fs::DirEntry| {
        let file = f.file_name().into_string().ok()?;
        parse_entry(&file, &std::fs::read_to_string(f.path()).ok()?)
    };
    files.filter_map(read).collect()
}

fn parse_entry(file: &str, text: &str) -> Option<Entry> {
    let class = file.strip_suffix(".desktop")?;
    let (id, _) = class.strip_prefix("chrome-")?.split_once('-')?;
    if id.len() != 32 || !id.bytes().all(|b| (b'a'..=b'p').contains(&b)) {
        return None;
    }
    let name = text.lines().find_map(|l| l.strip_prefix("Name="))?;
    Some(Entry {
        id: id.into(),
        class: class.into(),
        name: name.into(),
    })
}

/// As Chrome writes a profile's folder into file names and window ids.
fn suffix(profile: &str) -> String {
    format!("-{}", profile.replace(' ', "_"))
}

pub fn entry<'a>(entries: &'a [Entry], apps: &[App], app: &App) -> Option<&'a Entry> {
    let all = listed(apps);
    let name = all.iter().find(|a| a.url == app.url).map(|a| &a.name);
    let name = name.unwrap_or(&app.name);
    let end = suffix(&app.profile);
    entries
        .iter()
        .find(|e| e.class.ends_with(&end) && e.name == *name)
}

/// The id of a window that `--app=<url>` opens, for an app that is not installed yet.
pub fn page_class(app: &App) -> String {
    let rest = app.url.split_once("://").map_or("", |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.split(':').next().unwrap_or_default().to_lowercase();
    let path = path.replace('/', "_");
    format!("chrome-{host}__{path}{}", suffix(&app.profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "hnpfjngllnobngcgfapefoaidbinmjnm";

    fn app(name: &str, url: &str, profile: &str) -> App {
        App {
            name: name.into(),
            url: url.into(),
            profile: profile.into(),
        }
    }

    #[test]
    fn one_policy_entry_per_address() {
        let apps = [
            app("Mail", "https://m.com/", "Default"),
            app("Work mail", "https://m.com/", "Profile 1"),
        ];
        let p = policy(&apps);
        assert_eq!(names(&p), ["Mail"]);
        assert!(p.contains("\"default_launch_container\": \"window\"") && p.ends_with("}\n"));
        assert!(names("").is_empty());
        // Both are found under the one name that Chrome has.
        let class = format!("chrome-{ID}-Profile_1");
        let e = parse_entry(&format!("{class}.desktop"), "[Desktop Entry]\nName=Mail\n");
        let e = [e.unwrap()];
        assert_eq!(entry(&e, &apps, &apps[1]).unwrap().class, class);
        assert_eq!(entry(&e, &apps, &apps[0]), None);
    }

    #[test]
    fn only_entries_of_installed_apps_count() {
        let t = "[Desktop Entry]\nName=X\n";
        for f in ["chrome-short-Default.desktop", "foot.desktop", "chrome-x"] {
            assert_eq!(parse_entry(f, t), None, "{f}");
        }
    }

    #[test]
    fn apps_that_chrome_would_open_as_a_tab() {
        let a = app("YouTube", "https://www.youtube.com/", "Default");
        let flag = |id: &str| {
            let e = parse_entry(&format!("chrome-{id}-Default.desktop"), "Name=YouTube\n");
            start_flag(&a, Some(&e.unwrap()))
        };
        assert_eq!(flag(TABS[5]), "--app=https://www.youtube.com/");
        assert_eq!(flag(ID), format!("--app-id={ID}"));
    }

    #[test]
    fn page_ids() {
        for (url, id) in [
            ("https://web.whatsapp.com/", "chrome-web.whatsapp.com__-P_1"),
            ("http://localhost:80", "chrome-localhost__-P_1"),
            ("https://a.com/web/x?y=1", "chrome-a.com__web_x-P_1"),
        ] {
            assert_eq!(page_class(&app("A", url, "P 1")), id);
        }
    }

    #[test]
    fn profiles_by_name_or_folder() {
        let known = [("Profile 1".to_owned(), "Work".to_owned())];
        assert_eq!(profile_dir(&known, "work"), "Profile 1");
        assert_eq!(profile_dir(&known, "Profile 1"), "Profile 1");
        assert_eq!(profile_dir(&known, "Default"), "Default");
    }
}
