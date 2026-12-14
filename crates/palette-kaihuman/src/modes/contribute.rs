//! Mode: contribute.
//!
//! Owner: T4.6 (docs/plans/palette-3-plan.md). `ready.contribute` is built from the repo's
//! `.kh/command-palette.settings.json` (REF `palette_settings.rs` + `usable_palette_settings`):
//! the link tools (`l`, `e` by default, plus the file's) and any engines or assistants it lists.
//!
//! It runs inside `hello` and must answer well inside a second, so it never waits on the
//! network: it reads the cache (`palette-settings.json`, 5 min) and, when that is missing or
//! stale, refreshes it on a background thread. The first start of a new repo therefore
//! contributes the defaults; the fetched file shows from the next start.

use palette_core::proto::{Contribute, LinkEntry, LinkParam};

use crate::cache::{Stamped, cached, read_json};
use crate::formats::settings::{
    self, PALETTE_SETTINGS_PATH, PaletteToolSetting, RepoPaletteSettings, SearchEngineSetting,
    usable_palette_settings,
};
use crate::gh::client::{Client, Read};
use crate::plugin::Cx;

/// As the prompts cache: a change in the console shows on a later start.
pub const TTL_MS: u64 = 5 * 60 * 1000;
const CACHE_FILE: &str = "palette-settings.json";

fn params(p: &[settings::LinkParam]) -> Vec<LinkParam> {
    p.iter()
        .map(|p| LinkParam {
            key: p.key.clone(),
            value: p.value.clone(),
            empty: p.empty.clone(),
        })
        .collect()
}

fn engine(e: &SearchEngineSetting) -> LinkEntry {
    LinkEntry {
        name: e.name.clone(),
        prefix: None,
        url: e.url.clone(),
        params: params(&e.params),
        description: None,
    }
}

fn tool(t: &PaletteToolSetting) -> LinkEntry {
    LinkEntry {
        name: t.name.clone(),
        prefix: Some(t.prefix.clone()),
        url: t.url.clone(),
        params: params(&t.params),
        description: t.description.clone(),
    }
}

/// The settings file's content (`None` = no file or nothing cached yet) as a contribution.
pub fn from_content(content: Option<&str>) -> Contribute {
    let s: RepoPaletteSettings = usable_palette_settings(content);
    Contribute {
        engines: s.search_engines.iter().flatten().map(engine).collect(),
        assistants: s.assistants.iter().flatten().map(engine).collect(),
        tools: s.tools.iter().flatten().map(tool).collect(),
    }
}

fn fetch(gh: &Client, now: u64) -> Result<Stamped<Option<String>>, String> {
    let content = match gh.read(PALETTE_SETTINGS_PATH, None)? {
        Read::Found { content, .. } => Some(content),
        Read::Missing | Read::NotModified => None,
    };
    Ok(Stamped::new(gh.repo(), now, None, content))
}

/// `ready.contribute` (link tools from `.kh/command-palette.settings.json`). Cache only; a
/// missing or stale cache is refreshed behind the answer.
pub fn ready(cx: &Cx) -> Option<Contribute> {
    let file = cx.env.cache_file(CACHE_FILE);
    let now = cx.now_ms();
    let gh = cx.gh().ok();
    let Ok(repo) = cx.repo() else {
        return Some(from_content(None));
    };
    let known = read_json::<Stamped<Option<String>>>(&file).filter(|c| c.is_for(&repo));
    let content = known.as_ref().and_then(|c| c.value.clone());
    if let Some(gh) = gh {
        let refresh = move |_: Option<Stamped<Option<String>>>| fetch(&gh, now);
        if known.is_some() {
            // Answers from the cache; a stale one is refreshed on its own thread.
            let _ = cached(&file, &repo, now, TTL_MS, refresh);
        } else {
            std::thread::spawn(move || {
                if let Err(e) = cached(&file, &repo, now, TTL_MS, refresh) {
                    eprintln!("palette settings refresh failed: {e}");
                }
            });
        }
    }
    Some(from_content(content.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[LinkEntry]) -> Vec<String> {
        v.iter()
            .map(|e| format!("{}:{}", e.prefix.as_deref().unwrap_or("-"), e.name))
            .collect()
    }

    #[test]
    fn no_file_contributes_the_tools_l_and_e() {
        let c = from_content(None);
        assert_eq!(names(&c.tools), ["l:Tsuga logs", "e:LEO"]);
        assert!(c.engines.is_empty() && c.assistants.is_empty());
        assert_eq!(c.tools[1].params, vec![]);
        assert_eq!(c.tools[0].params[0].value, "{query}");
    }

    #[test]
    fn the_file_adds_tools_engines_and_assistants_and_drops_unusable_entries() {
        let json = r#"{
          "searchEngines": [{"name":"Kagi","url":"https://kagi.com/search","params":[{"key":"q","value":"{query}"}]}],
          "assistants": [{"name":"Claude","url":"https://claude.ai/new","params":[{"key":"q","value":"{query}","empty":""}]}],
          "tools": [
            {"prefix":"j","name":"Jira","url":"https://j.example/?q={query}","params":[],"description":"Issues"},
            {"prefix":"b","name":"Clash","url":"https://x.example/","params":[]},
            {"prefix":"z","name":"Bad","url":"javascript:alert(1)","params":[]}
          ]}"#;
        let c = from_content(Some(json));
        assert_eq!(names(&c.tools), ["j:Jira"]);
        assert_eq!(c.tools[0].description.as_deref(), Some("Issues"));
        assert_eq!(names(&c.engines), ["-:Kagi"]);
        assert_eq!(c.engines[0].params[0].key, "q");
        assert_eq!(names(&c.assistants), ["-:Claude"]);
        assert_eq!(c.assistants[0].params[0].empty.as_deref(), Some(""));
    }

    #[test]
    fn a_broken_file_falls_back_to_the_defaults() {
        assert_eq!(
            names(&from_content(Some("{nope")).tools),
            ["l:Tsuga logs", "e:LEO"]
        );
        assert_eq!(
            names(&from_content(Some("  ")).tools),
            ["l:Tsuga logs", "e:LEO"]
        );
    }
}
