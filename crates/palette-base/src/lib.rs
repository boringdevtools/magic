//! magic palette built-in modes that are not engine plumbing (plan docs/plans/palette-7-plan.md,
//! lane 0): `register` adds them to a core [`Registry`] in help order. Linked by `magic-palette`
//! only; `magic` and `palette-kaihuman` never depend on this crate.

pub mod apps;
pub mod ask;
pub mod calc;
pub mod claude;
pub mod clipboard;
pub mod cospace;
pub mod emoji;
pub mod files;
pub mod find;
pub mod github;
pub mod network;
pub mod plugins;
pub mod shot;
pub mod system;
pub mod tools;
pub mod tools_magic;
pub mod translate;
pub mod translate_offline;
pub mod web;
pub mod wifi;
pub mod windows;
pub mod workspaces;

use palette_core::modes::{ModeMeta, Registry, meta};
use palette_core::paths::Paths;
use palette_core::settings::BaseCfg;

/// Every (mode id, prefix) this crate can register, on every OS (`wifi` only runs on Linux but
/// its prefix is reserved everywhere). Each prefix is in `palette_core::modes::RESERVED_PREFIXES`.
pub const PREFIXES: &[(&str, &str)] = &[
    ("ask", "a"),
    ("convert", "k"),
    ("symbols", "s"),
    ("files", "o"),
    ("translate", "t"),
    ("wifi", "w"),
    ("claude_code", "c"),
    ("usage", "u"),
    ("windows", "h"),
    ("system", "z"),
    ("clipboard", "v"),
    ("network", "y"),
    ("workspaces", "ws"),
    ("plugins", "pl"),
    ("find", "gr"),
    ("repos", "eee"),
    ("env", "ee"),
    ("github", "pr"),
    ("shot", "ss"),
    ("power", "pp"),
    ("transcribe", "dt"),
    ("cospace", "cs"),
    ("translate_offline", "dl"),
    ("web_search", "sr"),
];

/// Add every base mode (help order), skipping the ids in `[base] disable`. Lanes append their
/// line at the end.
pub fn register(reg: &mut Registry, paths: &Paths, cfg: &BaseCfg) {
    let _ = paths; // for modes that scan at registration time (none yet)
    let mut add = |m: ModeMeta, new| {
        if !cfg.disable.contains(&m.id) {
            reg.add(m, new);
        }
    };
    add(
        ModeMeta {
            multiline: true,
            ..meta("ask", "a", "Ask", "Ask an assistant")
        },
        ask::new,
    );
    add(
        ModeMeta {
            recents: false,
            // Owns TOOL_PREFIXES and contributed tools; the engine expands them (T1.1, T2.1).
            ..meta("tools", "", "Link tools", "")
        },
        tools::new,
    );
    add(
        ModeMeta {
            main: true,
            recents: false,
            ..meta(
                "convert",
                "k",
                "Convert",
                "A color, number, sum, date, quantity (5 km) or text: Enter copies",
            )
        },
        calc::new,
    );
    add(
        meta(
            "symbols",
            "s",
            "Symbols",
            "Search arrows, math, currency, emoji, kaomoji",
        ),
        emoji::new,
    );
    add(
        ModeMeta {
            submit: true,
            ..meta(
                "files",
                "o",
                "Local files",
                "A file name — c: contents too, a: the whole disk · ⏎ searches",
            )
        },
        files::new,
    );
    add(
        ModeMeta {
            submit: true,
            history: true,
            multiline: true,
            ..meta(
                "translate",
                "t",
                "Translate",
                "Text to translate (fr: for one language)",
            )
        },
        translate::new,
    );
    add(
        ModeMeta {
            submit: true,
            recents: false,
            multiline: true,
            ..meta(
                "translate_offline",
                "dl",
                "Translate offline",
                "Text to translate on this computer (es: from Spanish, es:en: into English)",
            )
        },
        translate_offline::new,
    );
    if cfg!(target_os = "linux") {
        // Fixed order (connected first, then signal): chosen networks never jump to "Recent".
        add(
            ModeMeta {
                recents: false,
                ..meta("wifi", "w", "Wi-Fi", "Search networks — ⏎ connects")
            },
            wifi::new,
        );
    }
    add(
        ModeMeta {
            // Own recents: `claude-sessions.json` rows lead the list.
            recents: false,
            // `[[preset]]` rows in the main search.
            main: true,
            // A prompt for Claude.
            multiline: true,
            ..meta(
                "claude_code",
                "c",
                "Claude Code",
                "Claude Code session: local or cloud",
            )
        },
        claude::code::new,
    );
    add(
        ModeMeta {
            recents: false,
            ..meta(
                "usage",
                "u",
                "Claude usage",
                "Rate-limit windows per account",
            )
        },
        claude::usage::new,
    );
    // Lane COSPACE: layouts and moving windows on the cospace desktop (`cs`). Before the apps:
    // the main search asks it only for its own words, and an app that contains one is no better.
    add(
        ModeMeta {
            main: true,
            recents: false,
            ..meta(
                "cospace",
                "cs",
                "cospace",
                "Change the layout or move windows, e.g. columns, move 3",
            )
        },
        cospace::new,
    );
    // Lane C (plan palette-7): apps (no prefix), windows `h`, system `z`.
    add(
        ModeMeta {
            main: true,
            recents: false,
            ..meta("apps", "", "Applications", "Launch an application")
        },
        apps::new,
    );
    add(
        meta("windows", "h", "Windows", "Focus or close a window"),
        windows::new,
    );
    add(
        meta(
            "workspaces",
            "ws",
            "Workspaces",
            "Switch workspace (busiest first)",
        ),
        workspaces::new,
    );
    add(
        meta(
            "plugins",
            "pl",
            "Plugins",
            "Enable or disable a plugin or built-in mode",
        ),
        plugins::new,
    );
    add(
        meta(
            "system",
            "z",
            "System",
            "Lock, suspend, reboot, power off, power profile",
        ),
        system::new,
    );
    // Lane D (plan palette-7): clipboard history `v` (emoji and calc are the old ids above).
    add(
        meta(
            "clipboard",
            "v",
            "Clipboard",
            "Search the clipboard history: Enter pastes",
        ),
        clipboard::new,
    );
    // Lane E (plan palette-7): network `y` (VPN up/down, Linux), web quicklinks (no prefix).
    if cfg!(target_os = "linux") {
        add(
            meta("network", "y", "Network", "Connect or disconnect a VPN"),
            network::new,
        );
    }
    add(
        ModeMeta {
            main: true,
            recents: false,
            ..meta("web", "", "Web quicklinks", "Quicklink alias and query")
        },
        web::new,
    );
    // Lane SEARCH: folder search `gr`, magic tools eee `eee` and ee `ee` (via the `magic` binary).
    add(
        meta(
            "find",
            "gr",
            "Search folders",
            "File name or text in the [search] folders",
        ),
        find::new,
    );
    add(
        meta("repos", "eee", "Repositories", "Repo in ~/github.com (eee)"),
        tools_magic::repos::new,
    );
    add(
        ModeMeta {
            recents: false,
            ..meta(
                "env",
                "ee",
                "Env files",
                "ee env file: Enter lists its variables",
            )
        },
        tools_magic::env::new,
    );
    // Lane GITHUB: open PRs of `github.toml` watches via `gh` (`pr`).
    add(
        ModeMeta {
            recents: false,
            preview: true,
            ..meta(
                "github",
                "pr",
                "GitHub PRs",
                "Pull requests of your github.toml watches",
            )
        },
        github::new,
    );
    // Lane SHOT: `magic shot` rows (`ss`).
    add(
        ModeMeta {
            main: true,
            recents: false,
            ..meta(
                "shot",
                "ss",
                "Screenshot",
                "Capture: Enter edits, Alt+Enter skips the editor",
            )
        },
        shot::new,
    );
    // Lane POWER: power profiles via `magic pp` (`pp`).
    add(
        ModeMeta {
            // Fixed order: saver, balanced, performance.
            recents: false,
            ..meta(
                "power",
                "pp",
                "Power profile",
                "Switch power saver, balanced, performance",
            )
        },
        tools_magic::power::new,
    );
    // Lane TRANSCRIBE: local whisper dictation via `magic transcribe` (`dt`, main search).
    add(
        ModeMeta {
            main: true,
            recents: false,
            ..meta(
                "transcribe",
                "dt",
                "Dictation",
                "Start/stop local speech-to-text, Alt+Enter on Stop = copy only",
            )
        },
        tools_magic::transcribe::new,
    );
    // Web search with old answers via `magic search` (`sr`).
    add(
        ModeMeta {
            recents: false,
            preview: true,
            multiline: true,
            ..meta(
                "web_search",
                "sr",
                "Search the web",
                "A question for the search engines and Claude, or words of an old one",
            )
        },
        tools_magic::search::new,
    );
}

/// `palette.toml: quicklink ...` lines for the invalid `[[quicklink]]` urls.
pub fn quicklink_problems(links: &[palette_core::settings::Quicklink]) -> Vec<String> {
    web::problems(links)
}

/// `palette.toml: base.disable: unknown mode "x"` for each id that is not a base mode.
pub fn problems(cfg: &BaseCfg) -> Vec<String> {
    let known: Vec<String> = all().metas().into_iter().map(|m| m.id).collect();
    cfg.disable
        .iter()
        .filter(|d| !known.contains(d))
        .map(|d| format!("palette.toml: base.disable: unknown mode {d:?}"))
        .collect()
}

/// Core and base built-ins with nothing disabled.
fn all() -> Registry {
    let mut r = Registry::new();
    register(
        &mut r,
        &Paths::from(&palette_core::paths::Env::default()),
        &BaseCfg::default(),
    );
    r
}

/// Metadata of every built-in, nothing disabled (tests of the modes look their own up here).
pub fn metas() -> Vec<ModeMeta> {
    all().metas()
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::modes::{Links, RESERVED_PREFIXES, TOOL_PREFIXES};
    use palette_core::paths::Env;

    #[test]
    fn registry_lists_every_builtin() {
        let ids: Vec<String> = metas().into_iter().map(|m| m.id).collect();
        let mut want = vec![
            "search",
            "ask",
            "tools",
            "convert",
            "symbols",
            "files",
            "translate",
            "translate_offline",
            "claude_code",
            "usage",
            "cospace",
            "apps",
            "windows",
            "workspaces",
            "plugins",
            "system",
            "clipboard",
            "web",
            "find",
            "repos",
            "env",
            "github",
            "shot",
            "power",
            "transcribe",
            "web_search",
            "runner",
        ];
        if cfg!(target_os = "linux") {
            want.insert(8, "wifi");
            want.insert(want.len() - 10, "network");
        }
        assert_eq!(ids, want);
        let paths = Paths::from(&Env::default());
        let modes = all().build(&paths, &Links::default());
        assert_eq!(modes.len(), want.len());
        for (m, id) in modes.iter().zip(&want) {
            assert_eq!(m.meta().id, *id);
        }
    }

    /// Parity G3: modes with a fixed order keep chosen rows out of "Recent".
    #[test]
    fn fixed_order_modes_have_no_recents() {
        for m in metas() {
            if [
                "wifi",
                "usage",
                "tools",
                "convert",
                "github",
                "power",
                "transcribe",
                "cospace",
            ]
            .contains(&m.id.as_str())
            {
                assert!(!m.recents, "{}", m.id);
            }
        }
    }

    #[test]
    fn prefixes_unique() {
        let builtin: Vec<String> = metas()
            .into_iter()
            .map(|m| m.prefix)
            .filter(|p| !p.is_empty())
            .collect();
        let mut uniq = builtin.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), builtin.len(), "{builtin:?}");
        for m in metas().into_iter().filter(|m| !m.prefix.is_empty()) {
            assert!(
                PREFIXES.contains(&(m.id.as_str(), m.prefix.as_str())),
                "{} >{} missing from PREFIXES",
                m.id,
                m.prefix
            );
        }
    }

    #[test]
    fn reserved_prefixes_match_base() {
        let mut want: Vec<&str> = PREFIXES
            .iter()
            .map(|(_, p)| *p)
            .chain(TOOL_PREFIXES.iter().copied())
            .collect();
        want.sort();
        want.dedup();
        assert_eq!(RESERVED_PREFIXES, want.as_slice());
        assert!(
            RESERVED_PREFIXES.contains(&"w"),
            "wifi reserved on every OS"
        );
    }

    #[test]
    fn base_disable_removes_mode_and_prefix() {
        let cfg = BaseCfg {
            disable: vec!["wifi".into(), "symbols".into(), "nope".into()],
        };
        let mut r = Registry::new();
        register(&mut r, &Paths::from(&Env::default()), &cfg);
        let metas = r.metas();
        assert!(metas.iter().all(|m| m.id != "symbols" && m.id != "wifi"));
        assert!(metas.iter().all(|m| m.prefix != "s" && m.prefix != "w"));
        assert!(metas.iter().any(|m| m.id == "ask"));
        assert_eq!(
            problems(&cfg),
            ["palette.toml: base.disable: unknown mode \"nope\""]
        );
        // The engine no longer enters `>s`.
        let paths = Paths::from(&Env::default());
        let mut e =
            palette_core::engine::state::Engine::new(r.build(&paths, &Links::default()), None);
        e.show();
        e.set_text(">s arrow");
        assert!(e.all_rows().iter().all(|row| !row.title.contains('→')));
    }

    /// Regression: base prefixes `e`/`l` shadowed kaihuman's contributed link tools (the engine
    /// drops a tool whose prefix a mode claims).
    #[test]
    fn link_tools_e_l_survive_base_modes() {
        use palette_core::proto::LinkEntry;
        let paths = Paths::from(&Env::default());
        let mut r = Registry::new();
        register(&mut r, &paths, &BaseCfg::default());
        let mut e =
            palette_core::engine::state::Engine::new(r.build(&paths, &Links::default()), None);
        let tool = |p: &str| LinkEntry {
            name: p.to_uppercase(),
            prefix: Some(p.into()),
            url: "https://x/{query}".into(),
            params: vec![],
            description: None,
        };
        e.set_links(&Links {
            engines: vec![],
            assistants: vec![],
            tools: vec![tool("e"), tool("l")],
        });
        e.show();
        for p in ["e", "l"] {
            e.hide();
            e.show();
            e.set_text(&format!(">{p} q"));
            assert_eq!(e.model().input.prefix, p, "tool >{p} dropped");
        }
        for p in ["ws", "pl"] {
            e.hide();
            e.show();
            e.set_text(&format!(">{p} "));
            assert_eq!(e.model().input.prefix, p, "mode >{p} not entered");
        }
    }
}
