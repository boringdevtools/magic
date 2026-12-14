//! File kinds by filename suffix and the New File templates (kh plan sections 5.1 and 9.4; REF
//! `ui/.../NewFileWizard.tsx` `TEMPLATES`). Owner: C1. Pure.

use super::settings::{default_repo_settings, serialize_palette_settings};

/// One creatable kind.
pub struct Kind {
    /// Stable id (`--kind`, the `kind` field of every list and hit).
    pub id: &'static str,
    /// Filename suffix, lower case, with the dot.
    pub suffix: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

/// The wizard's templates, in its order.
pub const KINDS: &[Kind] = &[
    Kind {
        id: "note",
        suffix: ".md",
        name: "Note",
        description: "Markdown note",
    },
    Kind {
        id: "actionlog",
        suffix: ".actionlog.md",
        name: "Action Log",
        description: "Log actions, events and notes with tags",
    },
    Kind {
        id: "prompts",
        suffix: ".prompts.md",
        name: "Prompts",
        description: "A searchable library of reusable prompts with tags",
    },
    Kind {
        id: "commands",
        suffix: ".commands.md",
        name: "Commands",
        description: "Shell commands with {{name}} parameters",
    },
    Kind {
        id: "todo",
        suffix: ".todos.md",
        name: "Todo List",
        description: "Track tasks and progress",
    },
    Kind {
        id: "data-collection",
        suffix: ".data-collection.csv",
        name: "Data Collection",
        description: "Track custom metrics and data",
    },
    Kind {
        id: "habit",
        suffix: ".habit.csv",
        name: "Habit Tracker",
        description: "Track daily habits and streaks",
    },
    Kind {
        id: "rss",
        suffix: ".rss.json",
        name: "RSS Reader",
        description: "Follow news feeds",
    },
    Kind {
        id: "events",
        suffix: ".events.csv",
        name: "Events",
        description: "Upcoming events and schedule",
    },
    Kind {
        id: "consumption",
        suffix: ".consumption.csv",
        name: "Consumption Tracker",
        description: "Meter readings with monthly and yearly reports",
    },
    Kind {
        id: "stocks",
        suffix: ".stocks.csv",
        name: "Stocks / Portfolio",
        description: "Portfolio value and investment over time",
    },
    Kind {
        id: "sheet",
        suffix: ".sheet.csv",
        name: "Spreadsheet",
        description: "Grid with formulas",
    },
    Kind {
        id: "timezone",
        suffix: ".timezones.json",
        name: "Timezones",
        description: "Track time across the world",
    },
    Kind {
        id: "readitlater",
        suffix: ".readitlater.json",
        name: "Read It Later",
        description: "Save articles for later",
    },
    Kind {
        id: "bookmarks",
        suffix: ".bookmarks.json",
        name: "Bookmarks",
        description: "Tagged, searchable bookmarks",
    },
    Kind {
        id: "travel",
        suffix: ".travel.json",
        name: "Travel",
        description: "One file per year: trips with steps and costs",
    },
    Kind {
        id: "vacation",
        suffix: ".vacation.json",
        name: "Vacation research",
        description: "Compare candidate destinations",
    },
    Kind {
        id: "settings",
        suffix: ".settings.json",
        name: "Command Palette Settings",
        description: "Search engines, assistants and link tools of the palettes",
    },
    Kind {
        id: "board-overview",
        suffix: ".board-overview.json",
        name: "Board Overview",
        description: "Dashboard widget with inbox, in-progress and overdue counts",
    },
];

pub fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

fn under(path: &str, folder: &str) -> bool {
    [".kh/", ".lifeos/"].iter().any(|app| {
        path.strip_prefix(app)
            .is_some_and(|r| r.starts_with(folder))
    })
}

/// The kind of a path, by suffix (longest first), then by folder, then by extension.
/// Creatable ids above, plus `idea`, `wiki`, `raw`, `business`, `enc`, `csv`, `json`, `jsonl`,
/// `yaml`, `text` and `file`.
pub fn kind_of(path: &str) -> &'static str {
    let lower = path.to_lowercase();
    if lower.ends_with(".enc") {
        return "enc";
    }
    if lower.ends_with(".sheet.json") {
        return "sheet";
    }
    if let Some(k) = KINDS
        .iter()
        .filter(|k| k.id != "note" && lower.ends_with(k.suffix))
        .max_by_key(|k| k.suffix.len())
    {
        return k.id;
    }
    if under(&lower, "business/") {
        return "business";
    }
    if lower.ends_with(".md") {
        for (folder, id) in [("ideas/", "idea"), ("wiki/", "wiki"), ("raw/", "raw")] {
            if under(&lower, folder) {
                return id;
            }
        }
        return "note";
    }
    match lower.rsplit_once('.').map(|(_, e)| e) {
        Some("csv") => "csv",
        Some("json") => "json",
        Some("jsonl") => "jsonl",
        Some("yaml" | "yml") => "yaml",
        Some("txt") => "text",
        _ => "file",
    }
}

/// The empty content of a new file of kind `id` (`None`: not a creatable kind).
pub fn template(id: &str) -> Option<String> {
    let t = match id {
        "note" | "stocks" | "sheet" => "",
        "actionlog" => "---\n---\n\n# Action Log\n\n",
        "prompts" => "# Prompts\n",
        "commands" => "# Commands\n",
        "todo" => "- [ ] New Task",
        "data-collection" => "name::created,type::auto:date;name::Value,type::number,unit::#\n",
        "habit" => "id,title,frequency,target,history\n",
        "rss" => "{\n  \"feeds\": [],\n  \"readItems\": []\n}",
        "events" => "id,title,date,type,description\n",
        "consumption" => "created\n",
        "timezone" => "[]",
        "readitlater" => "{\n  \"items\": []\n}",
        "bookmarks" => "{\n  \"bookmarks\": [],\n  \"updatedAt\": \"\"\n}",
        "travel" => "{\n  \"version\": 1,\n  \"currency\": \"EUR\",\n  \"trips\": []\n}\n",
        "vacation" => {
            "{\n  \"version\": 1,\n  \"title\": \"Vacation\",\n  \"currency\": \"EUR\",\n  \"custom\": [],\n  \"destinations\": []\n}"
        }
        "settings" => return Some(serialize_palette_settings(&default_repo_settings())),
        "board-overview" => "{}",
        _ => return None,
    };
    Some(t.to_string())
}

/// `path` with the kind's suffix appended unless it already ends with it (the wizard's
/// extension).
pub fn with_suffix(path: &str, k: &Kind) -> String {
    if path.to_lowercase().ends_with(k.suffix) {
        path.to_string()
    } else {
        format!("{path}{}", k.suffix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_suffix_wins() {
        for (p, k) in [
            ("a/work.todos.md", "todo"),
            ("x.Actionlog.md", "actionlog"),
            ("x.sheet.csv", "sheet"),
            ("x.sheet.json", "sheet"),
            ("run.habit.csv", "habit"),
            ("2026.travel.json", "travel"),
            (".kh/command-palette.settings.json", "settings"),
            (".kh/ideas/a-b.md", "idea"),
            (".lifeos/wiki/x.md", "wiki"),
            (".kh/raw/1-x.md", "raw"),
            (".kh/business/invoices/2026/RE-1.yaml", "business"),
            ("a.md", "note"),
            ("budget.csv", "csv"),
            ("a.json", "json"),
            ("secret.md.enc", "enc"),
            ("x.png", "file"),
            ("Makefile", "file"),
        ] {
            assert_eq!(kind_of(p), k, "{p}");
        }
    }

    #[test]
    fn every_kind_has_a_template_and_its_own_suffix() {
        for k in KINDS {
            assert!(template(k.id).is_some(), "{}", k.id);
            let p = with_suffix("name", k);
            assert_eq!(kind_of(&p), k.id, "{p}");
        }
        assert_eq!(template("todo").unwrap(), "- [ ] New Task");
        assert_eq!(template("nope"), None);
        assert!(template("settings").unwrap().contains("searchEngines"));
        for json in [
            "rss",
            "readitlater",
            "bookmarks",
            "travel",
            "vacation",
            "timezone",
            "board-overview",
            "settings",
        ] {
            serde_json::from_str::<serde_json::Value>(&template(json).unwrap()).unwrap();
        }
    }

    #[test]
    fn suffix_is_appended_once() {
        let todo = kind("todo").unwrap();
        assert_eq!(with_suffix("a", todo), "a.todos.md");
        assert_eq!(with_suffix("a.todos.md", todo), "a.todos.md");
    }
}
