//! `apps.toml`: parsing, validation and finding an app by name (pure).

use anyhow::{Result, bail};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub name: String,
    pub url: String,
    /// Folder of a Chrome profile, or the name that Chrome shows. Empty: the one in use.
    #[serde(default)]
    pub profile: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    app: Vec<App>,
}

/// Letters and digits only, so that `google-messages` finds "Google Messages".
pub fn slug(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn parse(text: &str) -> Result<Vec<App>> {
    let apps = toml::from_str::<Raw>(text)?.app;
    let mut seen = Vec::new();
    for a in &apps {
        let name = slug(&a.name);
        if name.is_empty() || a.name.chars().any(char::is_control) {
            bail!("app name {:?} needs a letter or a digit", a.name);
        }
        if seen.contains(&name) {
            bail!("two apps are called {:?}", a.name);
        }
        seen.push(name);
        let rest = a
            .url
            .strip_prefix("https://")
            .or_else(|| a.url.strip_prefix("http://"));
        let odd = |c: char| c.is_whitespace() || c.is_control();
        if rest.is_none_or(|r| r.is_empty() || r.starts_with('/')) || a.url.contains(odd) {
            bail!("{}: url {:?} must be a https address", a.name, a.url);
        }
        if a.profile.contains('/') || a.profile.contains(char::is_control) {
            bail!("{}: {:?} is no Chrome profile", a.name, a.profile);
        }
    }
    Ok(apps)
}

/// By name, else by a part of it that fits only one.
pub fn find<'a>(apps: &'a [App], q: &str) -> Result<&'a App, String> {
    let want = slug(q);
    if let Some(a) = apps.iter().find(|a| slug(&a.name) == want) {
        return Ok(a);
    }
    let part = |a: &&App| !want.is_empty() && slug(&a.name).contains(&want);
    let hits: Vec<&App> = apps.iter().filter(part).collect();
    let names = |v: &[&App]| {
        let l: Vec<&str> = v.iter().map(|a| a.name.as_str()).collect();
        l.join(", ")
    };
    match hits[..] {
        [a] => Ok(a),
        [] => Err(format!(
            "no app {q:?} in apps.toml; there are: {}",
            names(&apps.iter().collect::<Vec<_>>())
        )),
        _ => Err(format!("{q:?} fits several apps: {}", names(&hits))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, url: &str) -> String {
        format!("[[app]]\nname = {name:?}\nurl = {url:?}\n")
    }

    #[test]
    fn parses_without_a_profile() {
        let a = parse(&app("WhatsApp", "https://web.whatsapp.com/")).unwrap();
        assert_eq!(a[0].profile, "");
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn refuses_what_chrome_could_not_use() {
        for bad in [
            app("", "https://x.com/"),
            app("X", "x.com"),
            app("X", "https:///a"),
            app("X", "file:///etc/passwd"),
            app("X", "https://x.com/ --flag"),
            app("X", "https://x.com/") + "profile = \"../x\"\n",
            app("X", "https://x.com/") + "colour = \"red\"\n",
            app("X y", "https://x.com/") + &app("x-Y", "https://y.com/"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn finds_by_name_or_part() {
        let t = app("Google Messages", "https://a.com/")
            + &app("Google Chat", "https://b.com/")
            + &app("Chat", "https://c.com/");
        let v = parse(&t).unwrap();
        assert_eq!(find(&v, "google-messages").unwrap().url, "https://a.com/");
        assert_eq!(find(&v, "mess").unwrap().url, "https://a.com/");
        assert_eq!(find(&v, "chat").unwrap().url, "https://c.com/");
        assert!(find(&v, "google").unwrap_err().contains("several"));
        assert!(find(&v, "").unwrap_err().contains("Google Chat"));
    }
}
