//! Mock fixture: the seeded kaihuman repository and canned API bodies (owner: L2 mock).
//!
//! The repository is `demo/notes` on `main`; the files live under `fixtures/mock/repo/` and are
//! compiled in. API bodies live under `fixtures/mock/api/`. Bodies may hold relative-time tokens
//! such as `{{+2h40m}}` or `{{+3d4h}}`: pass them through [`expand_times`] when serving.

pub const REPO_NAME: &str = "demo/notes";

/// (repo path, content)
pub const REPO: &[(&str, &str)] = &[
    (
        ".kh/.dashboard.config.json",
        include_str!("../../fixtures/mock/repo/.kh/.dashboard.config.json"),
    ),
    (
        ".kh/braindumps/1795261500000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1795261500000.md"),
    ),
    (
        ".kh/braindumps/1795815000000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1795815000000.md"),
    ),
    (
        ".kh/braindumps/1796202000000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1796202000000.md"),
    ),
    (
        ".kh/braindumps/1796390100000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1796390100000.md"),
    ),
    (
        ".kh/braindumps/1796629800000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1796629800000.md"),
    ),
    (
        ".kh/braindumps/1796856000000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1796856000000.md"),
    ),
    (
        ".kh/braindumps/1796891820000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1796891820000.md"),
    ),
    (
        ".kh/braindumps/1797012300000.md",
        include_str!("../../fixtures/mock/repo/.kh/braindumps/1797012300000.md"),
    ),
    (
        ".kh/browser.bookmarks.json",
        include_str!("../../fixtures/mock/repo/.kh/browser.bookmarks.json"),
    ),
    (
        ".kh/business/business.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/business.yaml"),
    ),
    (
        ".kh/business/clients/acme-gmbh/client.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/acme-gmbh/client.yaml"),
    ),
    (
        ".kh/business/clients/acme-gmbh/contracts/01KEKJ4HM0EWWQHN2WRJ774N60.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/clients/acme-gmbh/contracts/01KEKJ4HM0EWWQHN2WRJ774N60.yaml"
        ),
    ),
    (
        ".kh/business/clients/acme-gmbh/log.actionlog.md",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/acme-gmbh/log.actionlog.md"),
    ),
    (
        ".kh/business/clients/acme-gmbh/projects/care.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/acme-gmbh/projects/care.yaml"),
    ),
    (
        ".kh/business/clients/acme-gmbh/projects/dashboard.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/clients/acme-gmbh/projects/dashboard.yaml"
        ),
    ),
    (
        ".kh/business/clients/acme-gmbh/todos.todos.md",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/acme-gmbh/todos.todos.md"),
    ),
    (
        ".kh/business/clients/bergwind/client.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/bergwind/client.yaml"),
    ),
    (
        ".kh/business/clients/bergwind/log.actionlog.md",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/bergwind/log.actionlog.md"),
    ),
    (
        ".kh/business/clients/bergwind/projects/web-shop.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/clients/bergwind/projects/web-shop.yaml"
        ),
    ),
    (
        ".kh/business/clients/nordlicht/client.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/nordlicht/client.yaml"),
    ),
    (
        ".kh/business/clients/nordlicht/log.actionlog.md",
        include_str!("../../fixtures/mock/repo/.kh/business/clients/nordlicht/log.actionlog.md"),
    ),
    (
        ".kh/business/clients/nordlicht/projects/catalogue.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/clients/nordlicht/projects/catalogue.yaml"
        ),
    ),
    (
        ".kh/business/drafts/01M9MQP1M046CZWSCPXMYE7DFN.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/drafts/01M9MQP1M046CZWSCPXMYE7DFN.yaml"
        ),
    ),
    (
        ".kh/business/events.jsonl",
        include_str!("../../fixtures/mock/repo/.kh/business/events.jsonl"),
    ),
    (
        ".kh/business/expenses/2026/01M9MQP1M059J1DM43Y2XPRQZY.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/expenses/2026/01M9MQP1M059J1DM43Y2XPRQZY.yaml"
        ),
    ),
    (
        ".kh/business/expenses/2026/01M9MQP1M09AHK8JRFZY6CQ99W.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/expenses/2026/01M9MQP1M09AHK8JRFZY6CQ99W.yaml"
        ),
    ),
    (
        ".kh/business/expenses/2026/01M9MQP1M0M5MKGA8A2A4ERD3J.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/expenses/2026/01M9MQP1M0M5MKGA8A2A4ERD3J.yaml"
        ),
    ),
    (
        ".kh/business/expenses/2026/01M9MQP1M0R8PJVVKKE1V8C0V7.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/expenses/2026/01M9MQP1M0R8PJVVKKE1V8C0V7.yaml"
        ),
    ),
    (
        ".kh/business/expenses/2026/01M9MQP1M0ZP2028JFG11EGC42.yaml",
        include_str!(
            "../../fixtures/mock/repo/.kh/business/expenses/2026/01M9MQP1M0ZP2028JFG11EGC42.yaml"
        ),
    ),
    (
        ".kh/business/invoices/2026/RE-2026-0001.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/invoices/2026/RE-2026-0001.yaml"),
    ),
    (
        ".kh/business/invoices/2026/RE-2026-0002.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/invoices/2026/RE-2026-0002.yaml"),
    ),
    (
        ".kh/business/invoices/2026/RE-2026-0003.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/invoices/2026/RE-2026-0003.yaml"),
    ),
    (
        ".kh/business/links.jsonl",
        include_str!("../../fixtures/mock/repo/.kh/business/links.jsonl"),
    ),
    (
        ".kh/business/offers/2026/AN-2026-001.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/offers/2026/AN-2026-001.yaml"),
    ),
    (
        ".kh/business/offers/2026/AN-2026-002.yaml",
        include_str!("../../fixtures/mock/repo/.kh/business/offers/2026/AN-2026-002.yaml"),
    ),
    (
        ".kh/business/payments/2026.jsonl",
        include_str!("../../fixtures/mock/repo/.kh/business/payments/2026.jsonl"),
    ),
    (
        ".kh/business/time/2026-10.jsonl",
        include_str!("../../fixtures/mock/repo/.kh/business/time/2026-10.jsonl"),
    ),
    (
        ".kh/business/time/2026-11.jsonl",
        include_str!("../../fixtures/mock/repo/.kh/business/time/2026-11.jsonl"),
    ),
    (
        ".kh/business/time/2026-12.jsonl",
        include_str!("../../fixtures/mock/repo/.kh/business/time/2026-12.jsonl"),
    ),
    (
        ".kh/command-palette.settings.json",
        include_str!("../../fixtures/mock/repo/.kh/command-palette.settings.json"),
    ),
    (
        ".kh/dump.md",
        include_str!("../../fixtures/mock/repo/.kh/dump.md"),
    ),
    (
        ".kh/events.events.csv",
        include_str!("../../fixtures/mock/repo/.kh/events.events.csv"),
    ),
    (
        ".kh/exercise.habit.csv",
        include_str!("../../fixtures/mock/repo/.kh/exercise.habit.csv"),
    ),
    (
        ".kh/home.todos.md",
        include_str!("../../fixtures/mock/repo/.kh/home.todos.md"),
    ),
    (
        ".kh/ideas/command-snippets-from-history.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/command-snippets-from-history.md"),
    ),
    (
        ".kh/ideas/ebook-build-pipeline.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/ebook-build-pipeline.md"),
    ),
    (
        ".kh/ideas/focus-mode-for-palette.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/focus-mode-for-palette.md"),
    ),
    (
        ".kh/ideas/invoice-numbers-audit.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/invoice-numbers-audit.md"),
    ),
    (
        ".kh/ideas/invoice-reminder-mails.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/invoice-reminder-mails.md"),
    ),
    (
        ".kh/ideas/kb-auto-linker.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/kb-auto-linker.md"),
    ),
    (
        ".kh/ideas/offline-sync-queue.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/offline-sync-queue.md"),
    ),
    (
        ".kh/ideas/palette-sticky-notes.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/palette-sticky-notes.md"),
    ),
    (
        ".kh/ideas/reading-queue-digest.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/reading-queue-digest.md"),
    ),
    (
        ".kh/ideas/receipt-ocr.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/receipt-ocr.md"),
    ),
    (
        ".kh/ideas/team-lunch-roulette.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/team-lunch-roulette.md"),
    ),
    (
        ".kh/ideas/tiny-crm-board.md",
        include_str!("../../fixtures/mock/repo/.kh/ideas/tiny-crm-board.md"),
    ),
    (
        ".kh/inbox.todos.md",
        include_str!("../../fixtures/mock/repo/.kh/inbox.todos.md"),
    ),
    (
        ".kh/journal/2026-11-24.md",
        include_str!("../../fixtures/mock/repo/.kh/journal/2026-11-24.md"),
    ),
    (
        ".kh/journal/2026-12-01.md",
        include_str!("../../fixtures/mock/repo/.kh/journal/2026-12-01.md"),
    ),
    (
        ".kh/journal/2026-12-08.md",
        include_str!("../../fixtures/mock/repo/.kh/journal/2026-12-08.md"),
    ),
    (
        ".kh/journal/2026-12-11.md",
        include_str!("../../fixtures/mock/repo/.kh/journal/2026-12-11.md"),
    ),
    (
        ".kh/learning.todos.md",
        include_str!("../../fixtures/mock/repo/.kh/learning.todos.md"),
    ),
    (
        ".kh/raw/1794500000000-pricing-thoughts.md",
        include_str!("../../fixtures/mock/repo/.kh/raw/1794500000000-pricing-thoughts.md"),
    ),
    (
        ".kh/raw/1795100000000-book-recommendations.md",
        include_str!("../../fixtures/mock/repo/.kh/raw/1795100000000-book-recommendations.md"),
    ),
    (
        ".kh/raw/1795700000000-window-rules-for-the-editor.md",
        include_str!(
            "../../fixtures/mock/repo/.kh/raw/1795700000000-window-rules-for-the-editor.md"
        ),
    ),
    (
        ".kh/raw/1796200000000-xrechnung-3-changes.md",
        include_str!("../../fixtures/mock/repo/.kh/raw/1796200000000-xrechnung-3-changes.md"),
    ),
    (
        ".kh/raw/1796718000000-notes-from-the-local-first-talk.md",
        include_str!(
            "../../fixtures/mock/repo/.kh/raw/1796718000000-notes-from-the-local-first-talk.md"
        ),
    ),
    (
        ".kh/raw/1796891880000-interesting-sqlite-wal-mode-tips.md",
        include_str!(
            "../../fixtures/mock/repo/.kh/raw/1796891880000-interesting-sqlite-wal-mode-tips.md"
        ),
    ),
    (
        ".kh/raw/processed/1791800000000-meeting-etiquette.md",
        include_str!(
            "../../fixtures/mock/repo/.kh/raw/processed/1791800000000-meeting-etiquette.md"
        ),
    ),
    (
        ".kh/raw/processed/1792400000000-ssh-config-tricks.md",
        include_str!(
            "../../fixtures/mock/repo/.kh/raw/processed/1792400000000-ssh-config-tricks.md"
        ),
    ),
    (
        ".kh/raw/processed/1793000000000-tax-calendar.md",
        include_str!("../../fixtures/mock/repo/.kh/raw/processed/1793000000000-tax-calendar.md"),
    ),
    (
        ".kh/wiki/acme-gmbh.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/acme-gmbh.md"),
    ),
    (
        ".kh/wiki/client-onboarding.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/client-onboarding.md"),
    ),
    (
        ".kh/wiki/conflict-resolution.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/conflict-resolution.md"),
    ),
    (
        ".kh/wiki/freelance-vat.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/freelance-vat.md"),
    ),
    (
        ".kh/wiki/hyprland-setup.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/hyprland-setup.md"),
    ),
    (
        ".kh/wiki/inbox-zero.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/inbox-zero.md"),
    ),
    (
        ".kh/wiki/invoice-numbering.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/invoice-numbering.md"),
    ),
    (
        ".kh/wiki/layer-shell.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/layer-shell.md"),
    ),
    (
        ".kh/wiki/local-first-software.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/local-first-software.md"),
    ),
    (
        ".kh/wiki/nordlicht.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/nordlicht.md"),
    ),
    (
        ".kh/wiki/sqlite-wal-mode.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/sqlite-wal-mode.md"),
    ),
    (
        ".kh/wiki/weekly-review.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/weekly-review.md"),
    ),
    (
        ".kh/wiki/xrechnung.md",
        include_str!("../../fixtures/mock/repo/.kh/wiki/xrechnung.md"),
    ),
    (
        ".kh/work.todos.md",
        include_str!("../../fixtures/mock/repo/.kh/work.todos.md"),
    ),
    (
        ".lifeos/.dashboard.config.json",
        include_str!("../../fixtures/mock/repo/.lifeos/.dashboard.config.json"),
    ),
    (
        ".lifeos/dump.md",
        include_str!("../../fixtures/mock/repo/.lifeos/dump.md"),
    ),
    (
        "README.md",
        include_str!("../../fixtures/mock/repo/README.md"),
    ),
    (
        "commands.commands.md",
        include_str!("../../fixtures/mock/repo/commands.commands.md"),
    ),
    (
        "data/budget.sheet.csv",
        include_str!("../../fixtures/mock/repo/data/budget.sheet.csv"),
    ),
    (
        "data/expenses-2025-summary.csv",
        include_str!("../../fixtures/mock/repo/data/expenses-2025-summary.csv"),
    ),
    (
        "docs/rates-2027.md",
        include_str!("../../fixtures/mock/repo/docs/rates-2027.md"),
    ),
    (
        "docs/style-guide.md",
        include_str!("../../fixtures/mock/repo/docs/style-guide.md"),
    ),
    (
        "docs/terms-and-conditions.md",
        include_str!("../../fixtures/mock/repo/docs/terms-and-conditions.md"),
    ),
    (
        "health.actionlog.md",
        include_str!("../../fixtures/mock/repo/health.actionlog.md"),
    ),
    (
        "log.actionlog.md",
        include_str!("../../fixtures/mock/repo/log.actionlog.md"),
    ),
    (
        "notes/meeting-2026-11-26.md",
        include_str!("../../fixtures/mock/repo/notes/meeting-2026-11-26.md"),
    ),
    (
        "notes/meeting-2026-12-03.md",
        include_str!("../../fixtures/mock/repo/notes/meeting-2026-12-03.md"),
    ),
    (
        "notes/reading-list.md",
        include_str!("../../fixtures/mock/repo/notes/reading-list.md"),
    ),
    (
        "notes/scratch.md",
        include_str!("../../fixtures/mock/repo/notes/scratch.md"),
    ),
    (
        "notes/travel-ideas.md",
        include_str!("../../fixtures/mock/repo/notes/travel-ideas.md"),
    ),
    (
        "projects/palette-roadmap.md",
        include_str!("../../fixtures/mock/repo/projects/palette-roadmap.md"),
    ),
    (
        "prompts.prompts.md",
        include_str!("../../fixtures/mock/repo/prompts.prompts.md"),
    ),
    (
        "reading.readitlater.json",
        include_str!("../../fixtures/mock/repo/reading.readitlater.json"),
    ),
    (
        "work/clients.prompts.md",
        include_str!("../../fixtures/mock/repo/work/clients.prompts.md"),
    ),
    (
        "work/deploy.commands.md",
        include_str!("../../fixtures/mock/repo/work/deploy.commands.md"),
    ),
];

/// (GET path without query, e.g. "/user/repos", or "claude:/api/oauth/usage" for the Claude usage
/// host, body)
pub const API: &[(&str, &str)] = &[
    ("/user", include_str!("../../fixtures/mock/api/user.json")),
    (
        "/user/repos",
        include_str!("../../fixtures/mock/api/user_repos.json"),
    ),
    (
        "/repos/demo/notes",
        include_str!("../../fixtures/mock/api/repo.json"),
    ),
    (
        "/search/code",
        include_str!("../../fixtures/mock/api/search_code.json"),
    ),
    (
        "/search/issues",
        include_str!("../../fixtures/mock/api/search_issues.json"),
    ),
    (
        "claude:/api/oauth/usage",
        include_str!("../../fixtures/mock/api/claude_usage.json"),
    ),
];

/// The canned body for a GET path (query already stripped).
pub fn api_body(path: &str) -> Option<&'static str> {
    API.iter().find(|(p, _)| *p == path).map(|(_, b)| *b)
}

/// `1970-01-01T00:00:00Z`-style UTC stamp of Unix seconds.
fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

/// Replaces every `{{+<n>d|h|m>...}}` token with `now_secs` plus that span, as RFC 3339 UTC.
pub fn expand_times(body: &str, now_secs: i64) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(start) = rest.find("{{+") {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 3..];
        let Some(end) = tail.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let (mut total, mut n) = (0_i64, 0_i64);
        for c in tail[..end].chars() {
            match c {
                '0'..='9' => n = n * 10 + i64::from(c as u8 - b'0'),
                'd' => (total, n) = (total + n * 86_400, 0),
                'h' => (total, n) = (total + n * 3_600, 0),
                'm' => (total, n) = (total + n * 60, 0),
                _ => {}
            }
        }
        out.push_str(&rfc3339(now_secs + total));
        rest = &tail[end + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_kaihuman::formats::{
        bookmarks::parse_bookmarks, ideas::parse_idea, prompts::parse_prompts,
        read_later::parse_read_it_later, todos::parse_todos,
    };
    use std::collections::BTreeSet;

    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut BTreeSet<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, root, out);
            } else {
                out.insert(
                    p.strip_prefix(root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .replace('\\', "/"),
                );
            }
        }
    }

    fn file(path: &str) -> &'static str {
        REPO.iter()
            .find(|(p, _)| *p == path)
            .unwrap_or_else(|| panic!("{path} missing"))
            .1
    }

    #[test]
    fn repo_matches_the_fixture_directory() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/mock/repo");
        let mut on_disk = BTreeSet::new();
        walk(&root, &root, &mut on_disk);
        let listed: BTreeSet<String> = REPO.iter().map(|(p, _)| p.to_string()).collect();
        assert_eq!(on_disk, listed);
        assert_eq!(listed.len(), REPO.len(), "duplicate paths");
    }

    #[test]
    fn key_fixtures_parse() {
        let todos = parse_todos(file(".kh/work.todos.md"));
        assert!(todos.items.len() >= 8 && !todos.milestones.is_empty());
        assert!(todos.items.iter().all(|i| i.todo_id.is_some()));
        let idea = parse_idea(file(".kh/ideas/offline-sync-queue.md"));
        assert_eq!(idea.log.len(), 3);
        assert_eq!(idea.challenges.len(), 3);
        assert!(
            parse_bookmarks(file(".kh/browser.bookmarks.json"))
                .bookmarks
                .len()
                >= 20
        );
        assert!(parse_prompts(file("prompts.prompts.md")).len() >= 10);
        assert!(
            parse_read_it_later(Some(file("reading.readitlater.json")))
                .items
                .len()
                >= 10
        );
    }

    #[test]
    fn api_bodies_are_json_and_times_expand() {
        for (path, body) in API {
            serde_json::from_str::<serde_json::Value>(&expand_times(body, 0))
                .unwrap_or_else(|e| panic!("{path}: {e}"));
        }
        assert_eq!(expand_times("a{{+1d2h3m}}b", 0), "a1970-01-02T02:03:00Zb");
        assert!(
            !expand_times(api_body("claude:/api/oauth/usage").unwrap(), 1_800_000_000)
                .contains("{{")
        );
    }
}
