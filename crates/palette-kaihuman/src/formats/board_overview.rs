//! Board overview widget config (`board-overview.json`). Port of REF formats `board_overview`
//! (`board-overview.ts`). Owner: A1 (docs/plans/kh-cli-plan.md section 7).
//!
//! Parsing is forgiving like REF: missing or wrongly typed fields keep their default, invalid
//! JSON or a non-object gives the defaults, an unknown `scope` is `all`.

use serde_json::{Map, Value};

/// Which todo files count; client files live under `.kh/business/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Business,
    Personal,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Business => "business",
            Self::Personal => "personal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardOverviewConfig {
    pub show_backlog: bool,
    pub show_in_progress: bool,
    pub show_done: bool,
    pub show_rejected: bool,
    pub show_overdue: bool,
    pub overdue_days: u32,
    pub min_age_days: u32,
    pub scope: Scope,
}

pub const DEFAULT_BOARD_OVERVIEW_CONFIG: BoardOverviewConfig = BoardOverviewConfig {
    show_backlog: true,
    show_in_progress: true,
    show_done: false,
    show_rejected: false,
    show_overdue: true,
    overdue_days: 7,
    min_age_days: 0,
    scope: Scope::All,
};

impl Default for BoardOverviewConfig {
    fn default() -> Self {
        DEFAULT_BOARD_OVERVIEW_CONFIG
    }
}

fn flag(obj: &Map<String, Value>, key: &str, default: bool) -> bool {
    obj.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn days(obj: &Map<String, Value>, key: &str, default: u32) -> u32 {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(default)
}

pub fn parse_board_overview_config(raw: &str) -> BoardOverviewConfig {
    let text = if raw.is_empty() { "{}" } else { raw };
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text) else {
        return DEFAULT_BOARD_OVERVIEW_CONFIG;
    };
    let d = DEFAULT_BOARD_OVERVIEW_CONFIG;
    BoardOverviewConfig {
        show_backlog: flag(&obj, "showBacklog", d.show_backlog),
        show_in_progress: flag(&obj, "showInProgress", d.show_in_progress),
        show_done: flag(&obj, "showDone", d.show_done),
        show_rejected: flag(&obj, "showRejected", d.show_rejected),
        show_overdue: flag(&obj, "showOverdue", d.show_overdue),
        overdue_days: days(&obj, "overdueDays", d.overdue_days),
        min_age_days: days(&obj, "minAgeDays", d.min_age_days),
        scope: match obj.get("scope").and_then(Value::as_str) {
            Some("business") => Scope::Business,
            Some("personal") => Scope::Personal,
            _ => Scope::All,
        },
    }
}

/// Two-space pretty JSON in REF field order (`JSON.stringify(cfg, null, 2)`).
pub fn serialize_board_overview_config(cfg: &BoardOverviewConfig) -> String {
    let fields: [(&str, String); 8] = [
        ("showBacklog", cfg.show_backlog.to_string()),
        ("showInProgress", cfg.show_in_progress.to_string()),
        ("showDone", cfg.show_done.to_string()),
        ("showRejected", cfg.show_rejected.to_string()),
        ("showOverdue", cfg.show_overdue.to_string()),
        ("overdueDays", cfg.overdue_days.to_string()),
        ("minAgeDays", cfg.min_age_days.to_string()),
        ("scope", format!("\"{}\"", cfg.scope.as_str())),
    ];
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("  \"{k}\": {v}"))
        .collect();
    format!("{{\n{}\n}}", body.join(",\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_scope_and_defaults_to_all() {
        let cfg = BoardOverviewConfig {
            scope: Scope::Business,
            ..DEFAULT_BOARD_OVERVIEW_CONFIG
        };
        let text = serialize_board_overview_config(&cfg);
        assert_eq!(parse_board_overview_config(&text).scope, Scope::Business);
        assert_eq!(parse_board_overview_config("{}").scope, Scope::All);
        assert_eq!(parse_board_overview_config("").scope, Scope::All);
        assert_eq!(
            parse_board_overview_config(r#"{"scope":"work"}"#).scope,
            Scope::All
        );
    }

    #[test]
    fn keeps_old_fields_and_survives_invalid_json() {
        let c = parse_board_overview_config(r#"{"showDone":true,"overdueDays":3}"#);
        assert!(c.show_done);
        assert_eq!(c.overdue_days, 3);
        assert!(c.show_backlog);
        assert_eq!(
            parse_board_overview_config("{x"),
            DEFAULT_BOARD_OVERVIEW_CONFIG
        );
        assert_eq!(
            parse_board_overview_config("[1]"),
            DEFAULT_BOARD_OVERVIEW_CONFIG
        );
        assert_eq!(
            parse_board_overview_config("null"),
            DEFAULT_BOARD_OVERVIEW_CONFIG
        );
    }

    #[test]
    fn serializes_two_space_json_in_ref_field_order() {
        assert_eq!(
            serialize_board_overview_config(&DEFAULT_BOARD_OVERVIEW_CONFIG),
            "{\n  \"showBacklog\": true,\n  \"showInProgress\": true,\n  \"showDone\": false,\n  \"showRejected\": false,\n  \"showOverdue\": true,\n  \"overdueDays\": 7,\n  \"minAgeDays\": 0,\n  \"scope\": \"all\"\n}"
        );
    }
}
