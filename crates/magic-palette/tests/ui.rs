//! magic-palette integration tests: ui (headless `InteractiveDocument`, no window).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md).

#[path = "ui/mock.rs"]
mod mock;

use magic_palette::ui::doc::PaletteDoc;
use magic_palette::ui::theme::Theme;
use palette_core::model::{DetailView, Input, PromptView, Row, Toast, UiModel, View};
use palette_core::proto::{Badge, Choice, DetailFormat, StepKind, Tone};

fn doc() -> PaletteDoc {
    PaletteDoc::new(&Theme::dark(), 1.0).expect("document builds")
}

fn row(t: &str) -> Row {
    Row {
        title: t.into(),
        ..Row::default()
    }
}

fn list(rows: Vec<Row>, selected: Option<usize>) -> UiModel {
    UiModel {
        rows,
        selected,
        ..UiModel::default()
    }
}

#[test]
fn ui_rows_text_and_selection() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha"), row("Beta"), row("Gamma")], Some(1));
    m.rows[0].subtitle = Some("first".into());
    m.rows[0].section = Some("Recent".into());
    m.rows[2].children = true;
    m.rows[1].hint = Some("↵ open".into());
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.view, "list");
    let titles: Vec<_> = s.rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Alpha", "Beta", "Gamma"]);
    let sel: Vec<_> = s.rows.iter().map(|r| r.selected).collect();
    assert_eq!(sel, [false, true, false]);
    assert_eq!(s.rows[0].subtitle, "first");
    assert_eq!(s.rows[0].section, "Recent");
    assert_eq!(s.rows[1].section, "");
    assert!(s.rows[2].children && !s.rows[0].children);
    assert_eq!(s.rows[1].hint, "Open ↵", "label + keycap");
    assert_eq!(s.rows[0].hint, "", "hint only on the selected row");
}

#[test]
fn ui_rows_shrink_and_move() {
    let mut d = doc();
    d.apply(&list(
        (0..5).map(|i| row(&format!("r{i}"))).collect(),
        Some(0),
    ));
    assert_eq!(d.snapshot().rows.len(), 5);
    d.apply(&list(vec![row("only")], Some(0)));
    let s = d.snapshot();
    assert_eq!(s.rows.len(), 1);
    assert_eq!(s.rows[0].title, "only");
    d.apply(&list(vec![], None));
    assert!(d.snapshot().rows.is_empty());
}

#[test]
fn ui_badge_tone_and_bad_row() {
    let mut d = doc();
    let mut m = list(vec![row("a"), row("b")], Some(0));
    m.rows[0].badge = Some(Badge {
        text: "3 d".into(),
        tone: Tone::Warn,
    });
    m.rows[1].tone = Some(Tone::Bad);
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.rows[0].badge, Some(("3 d".into(), "warn".into())));
    assert!(s.rows[1].bad && s.rows[1].badge.is_none());
    // Reused node: the badge goes away again.
    m.rows[0].badge = None;
    d.apply(&m);
    assert_eq!(d.snapshot().rows[0].badge, None);
}

#[test]
fn ui_highlight_keeps_text() {
    let mut d = doc();
    let mut m = list(vec![row("日本 <b>x")], Some(0));
    m.rows[0].matched = vec![0, 4];
    d.apply(&m);
    assert_eq!(d.snapshot().rows[0].title, "日本 <b>x");
}

#[test]
fn ui_input_chip_cursor_placeholder() {
    let mut d = doc();
    let mut m = UiModel {
        input: Input {
            text: String::new(),
            cursor: 0,
            placeholder: "Search bookmarks".into(),
            masked: false,
            prefix: "b".into(),
            multiline: false,
        },
        ..UiModel::default()
    };
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        (s.prefix.as_str(), s.placeholder.as_str()),
        ("b", "Search bookmarks")
    );
    m.input.text = "日本語x".into();
    m.input.cursor = 2;
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        (s.input_before.as_str(), s.input_after.as_str()),
        ("日本", "語x")
    );
    assert_eq!(s.placeholder, "");
    m.input.prefix.clear();
    d.apply(&m);
    assert_eq!(d.snapshot().prefix, "");
}

#[test]
fn ui_chip_shows_the_mode_title_and_the_footer_keeps_the_note() {
    let mut d = doc();
    let mut m = UiModel {
        input: Input {
            prefix: "t".into(),
            ..Input::default()
        },
        status: Some("Todos".into()),
        crumb: Some("Todos".into()),
        ..UiModel::default()
    };
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        (s.prefix.as_str(), s.crumb.as_str(), s.status.as_str()),
        ("t", "Todos", "")
    );
    // A parent title with ` · ` stays in the chip.
    m.status = Some("Todos › a · b".into());
    m.crumb = Some("Todos › a · b".into());
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!((s.crumb.as_str(), s.status.as_str()), ("Todos › a · b", ""));
    m.status = Some("Todos › done · Loading…".into());
    m.crumb = Some("Todos › done".into());
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        (s.crumb.as_str(), s.status.as_str()),
        ("Todos › done", "Loading…")
    );
    // No crumb from the engine: the prefix.
    m.status = None;
    m.crumb = None;
    d.apply(&m);
    assert_eq!(d.snapshot().crumb, "t");
    // Main search: no chip, the status as it is.
    m.input.prefix.clear();
    m.status = Some("3 of 120".into());
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!((s.crumb.as_str(), s.status.as_str()), ("", "3 of 120"));
}

#[test]
fn ui_prompt_status_does_not_repeat_title_and_label() {
    let mut d = doc();
    let mut m = UiModel {
        view: View::Prompt(PromptView {
            title: "Add todo".into(),
            label: "Text".into(),
            kind: StepKind::Text,
            step: 0,
            steps: 1,
            choices: vec![],
            error: None,
        }),
        status: Some("Add todo · Text (1/1)".into()),
        ..UiModel::default()
    };
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!((s.status.as_str(), s.count.as_str()), ("", ""));
    if let View::Prompt(p) = &mut m.view {
        p.step = 1;
        p.steps = 2;
    }
    m.status = Some("Add todo · Due (2/2) — buy milk".into());
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!((s.status.as_str(), s.count.as_str()), ("buy milk", "2 / 2"));
}

#[test]
fn ui_tone_dot_before_the_title() {
    let mut d = doc();
    let mut m = list(vec![row("a"), row("b")], Some(0));
    m.rows[0].tone = Some(Tone::Warn);
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        (s.rows[0].dot.as_str(), s.rows[1].dot.as_str()),
        ("warn", "")
    );
    m.rows[0].tone = None;
    d.apply(&m);
    assert_eq!(d.snapshot().rows[0].dot, "");
}

#[test]
fn ui_masked_input_shows_dots_only() {
    let mut d = doc();
    let mut m = UiModel::default();
    m.input.text = "hunter2".into();
    m.input.cursor = 7;
    m.input.masked = true;
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.input_before, "\u{2022}".repeat(7));
    assert!(!s.input_before.contains("hunter2") && s.input_after.is_empty());
}

#[test]
fn ui_prompt_step_and_choices() {
    let mut d = doc();
    let m = UiModel {
        view: View::Prompt(PromptView {
            title: "Connect".into(),
            label: "Pick a network".into(),
            kind: StepKind::Choice,
            step: 1,
            steps: 3,
            choices: vec![
                Choice {
                    id: "a".into(),
                    title: "Home".into(),
                },
                Choice {
                    id: "b".into(),
                    title: "Cafe".into(),
                },
            ],
            error: Some("wrong word".into()),
        }),
        selected: Some(1),
        ..UiModel::default()
    };
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.view, "prompt");
    assert_eq!(s.prompt_title, "Connect");
    assert_eq!(s.prompt_label, "Pick a network");
    assert_eq!(s.prompt_step, "2 / 3");
    assert_eq!(s.count, "2 / 3", "step counter in the bar's right slot");
    assert_eq!(s.foot_hints, ["Next ↵", "Back Esc"]);
    assert_eq!(s.prompt_error, "wrong word");
    assert_eq!(s.choices, [("Home".into(), false), ("Cafe".into(), true)]);
    // Back to the list: rows are intact.
    d.apply(&list(vec![row("x")], Some(0)));
    let s = d.snapshot();
    assert_eq!((s.view.as_str(), s.rows.len()), ("list", 1));
}

#[test]
fn ui_detail_plain_and_md() {
    let mut d = doc();
    let mk = |text: &str, format| UiModel {
        view: View::Detail(DetailView {
            title: "Notes".into(),
            text: text.into(),
            format,
        }),
        ..UiModel::default()
    };
    d.apply(&mk(
        "# Head\n- one\n- two\n\nsee `code` <i>",
        DetailFormat::Md,
    ));
    let s = d.snapshot();
    assert_eq!(
        (s.view.as_str(), s.detail_title.as_str()),
        ("detail", "Notes")
    );
    assert!(
        s.detail_text.contains("Head") && s.detail_text.contains("one"),
        "{s:?}"
    );
    assert!(
        s.detail_text.contains("<i>"),
        "html is escaped, shown as text"
    );
    assert!(!s.detail_text.contains('#') && !s.detail_text.contains('`'));
    d.apply(&mk("# raw", DetailFormat::Plain));
    assert_eq!(d.snapshot().detail_text, "# raw");
}

#[test]
fn ui_status_and_toast() {
    let mut d = doc();
    let mut m = UiModel {
        status: Some("3 of 120".into()),
        toast: Some(Toast {
            text: "Copied".into(),
            tone: Tone::Ok,
        }),
        ..UiModel::default()
    };
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        s.toast,
        Some(("✓ Copied".into(), "ok".into())),
        "tone glyph"
    );
    assert!(s.status.is_empty(), "a toast replaces the status");
    m.toast = None;
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.toast, None);
    assert_eq!(s.status, "3 of 120");
}

#[test]
fn ui_window_follows_selection() {
    let mut d = doc();
    let rows: Vec<_> = (0..50).map(|i| row(&format!("r{i}"))).collect();
    d.apply(&list(rows.clone(), Some(0)));
    assert_eq!(d.visible(), (0, 9));
    d.apply(&list(rows.clone(), Some(20)));
    let (a, b) = d.visible();
    assert!(a <= 20 && 20 < b);
    let s = d.snapshot();
    assert_eq!(s.rows.len(), b - a);
    assert_eq!(s.rows.iter().position(|r| r.selected), Some(20 - a));
    d.apply(&list(rows, Some(49)));
    assert_eq!(d.visible().1, 50);
}

#[test]
fn ui_layout_resolves_to_panel_size() {
    let mut d = doc();
    d.apply(&list(vec![row("a"), row("b")], Some(0)));
    let panel = d.document().query_selector("#panel").unwrap().unwrap();
    let l = d.document().get_node(panel).unwrap().final_layout().size;
    assert_eq!((l.width, l.height), (720.0, 460.0));
}

/// Regression (design plan F1): the section header of the selected first-of-section row is not
/// painted with the selection; the selected rect starts below it.
#[test]
fn ui_section_header_is_outside_the_selection() {
    use magic_palette::shell::buffers::Painter;
    for name in Theme::names() {
        let theme = Theme::named(name).unwrap();
        let mut d = PaletteDoc::new(&theme, 1.0).unwrap();
        let mut m = list(vec![row("Alpha"), row("Beta")], Some(0));
        m.rows[0].section = Some("Recent".into());
        d.apply(&m);
        let s = d.snapshot();
        assert!(s.rows[0].selected && !s.rows[0].section_selected, "{name}");
        let mut p = Painter::default();
        let px = p.paint(d.document(), 720, 460, 1.0).to_vec();
        let at = |x: u32, y: u32| {
            let i = ((y * 720 + x) * 4) as usize;
            [px[i], px[i + 1], px[i + 2]]
        };
        let mt = theme.metrics();
        let sel = theme.color("selection").unwrap();
        let sel = [sel[0], sel[1], sel[2]];
        // Bar + hairline + list padding; x right of the text, inside the panel.
        let top = (mt.bar_h + 1.0 + mt.list_pad) as u32;
        let header_y = top + (mt.sec_h / 2.0) as u32;
        let row_y = top + (mt.sec_h + mt.row_h / 2.0) as u32;
        assert_ne!(at(600, header_y), sel, "{name}: header painted as selected");
        assert_eq!(at(600, row_y), sel, "{name}: row not painted as selected");
    }
}

/// Regression: hidden parts (`.off`) take no space, so the title/badge column keeps its width as
/// the selection moves (a `.row .hint{display:flex}` rule used to beat `.off`).
#[test]
fn ui_hidden_hint_takes_no_space() {
    let mut d = doc();
    let mut m = list(vec![row("a"), row("b")], Some(0));
    m.rows[1].hint = Some("↵ copy".into());
    d.apply(&m);
    let doc = d.document();
    let hints = doc.query_selector_all(".row .hint").unwrap();
    let widths: Vec<f32> = hints
        .iter()
        .take(2)
        .map(|n| {
            let l = doc.get_node(*n).unwrap().final_layout();
            l.size.width + l.margin.left
        })
        .collect();
    assert_eq!(
        widths,
        [0.0, 0.0],
        "unselected rows: hint hidden, no margin"
    );
}

#[test]
fn ui_icon_tile_monogram_and_keycaps() {
    let mut d = doc();
    let mut m = list(vec![row("alpha"), row("beta")], Some(0));
    m.rows[0].section = Some("bookmarks".into());
    m.rows[1].icon = Some("★".into());
    m.rows[0].hint = Some("↵ copy".into());
    d.apply(&m);
    let s = d.snapshot();
    let icons: Vec<_> = s.rows.iter().map(|r| r.icon.as_str()).collect();
    assert_eq!(icons, ["A", "★"]);
    assert_eq!(s.rows[0].hint, "Copy ↵");
    m.input.prefix = "gw".into();
    m.rows[1].icon = None;
    d.apply(&m);
    let icons: Vec<_> = d.snapshot().rows.iter().map(|r| r.icon.clone()).collect();
    assert_eq!(icons, ["A", "B"]);
}

/// Rows that belong to no section are set apart by a gap, without a number that stands for nothing.
#[test]
fn ui_a_nameless_section_has_no_count() {
    let mut d = doc();
    let mut m = list(vec![row("a"), row("b"), row("c")], Some(0));
    m.rows[0].section = Some("bookmarks".into());
    m.rows[1].section = Some(String::new());
    d.apply(&m);
    let doc = d.document();
    let counts = doc.query_selector_all(".row .sc").unwrap();
    let text = |i: usize| doc.get_node(counts[i]).unwrap().text_content();
    assert_eq!((text(0), text(1)), ("1".to_owned(), String::new()));
}

#[test]
fn ui_footer_hints_per_view() {
    let mut d = doc();
    let mut m = list(vec![row("a"), row("b")], Some(0));
    m.rows[0].hint = Some("↵ copy".into());
    m.rows[0].children = true;
    d.apply(&m);
    assert_eq!(
        d.snapshot().foot_hints,
        ["Copy ↵", "More ⇥", "Close Esc", "Actions Ctrl K"]
    );
    m.input.prefix = "b".into();
    m.selected = Some(1);
    d.apply(&m);
    assert_eq!(d.snapshot().foot_hints, ["Back Esc", "Actions Ctrl K"]);
    m.selected = None; // inside a mode with nothing selected: no actions
    d.apply(&m);
    assert_eq!(d.snapshot().foot_hints, ["Back Esc"]);
    d.apply(&UiModel {
        view: View::Detail(DetailView {
            title: "t".into(),
            text: "x".into(),
            format: DetailFormat::Plain,
        }),
        ..UiModel::default()
    });
    assert_eq!(d.snapshot().foot_hints, ["Back Esc"]);
}

#[test]
fn ui_count_only_when_the_list_is_longer_than_the_window() {
    let mut d = doc();
    let rows: Vec<_> = (0..5).map(|i| row(&format!("r{i}"))).collect();
    d.apply(&UiModel {
        total: 5,
        ..list(rows, Some(1))
    });
    assert_eq!(d.snapshot().count, "");
    let rows: Vec<_> = (0..50).map(|i| row(&format!("r{i}"))).collect();
    d.apply(&UiModel {
        first: 100,
        total: 120,
        ..list(rows, Some(1))
    });
    assert_eq!(d.snapshot().count, "102 of 120");
}

#[test]
fn ui_empty_state_replaces_the_note_row() {
    let mut d = doc();
    let mut m = list(vec![row("No matches.")], Some(0));
    m.rows[0].note = true;
    m.input.text = "zzz".into();
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        (s.body.as_str(), s.empty_title.as_str()),
        ("empty", "No matches.")
    );
    assert!(s.rows.is_empty());
    // An error note stays a row (tone bad).
    m.rows[0].tone = Some(Tone::Bad);
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!((s.body.as_str(), s.rows.len()), ("rows", 1));
    assert!(s.rows[0].bad && s.rows[0].icon == "!");
}

#[test]
fn ui_loading_skeleton_only_after_the_delay() {
    use magic_palette::ui::doc::LOADING_DELAY;
    use std::time::{Duration, Instant};
    let mut d = doc();
    let t0 = Instant::now();
    let m = UiModel {
        status: Some("Ideas · Loading…".into()),
        ..UiModel::default()
    };
    d.apply_at(&m, t0);
    let s = d.snapshot();
    assert_eq!(
        (s.body.as_str(), s.count.as_str()),
        ("rows", ""),
        "no flash"
    );
    assert_eq!(d.deadline(t0), Some(t0 + LOADING_DELAY));
    assert!(
        !d.due(t0) && d.due(t0 + LOADING_DELAY),
        "the app re-applies at the deadline"
    );
    d.apply_at(&m, t0 + LOADING_DELAY);
    assert!(!d.due(t0 + LOADING_DELAY));
    let s = d.snapshot();
    assert_eq!((s.body.as_str(), s.count.as_str()), ("loading", "…"));
    assert_eq!(d.deadline(t0 + LOADING_DELAY), None);
    // Stale rows stay while loading; only the `…` shows.
    d.apply_at(
        &UiModel {
            rows: vec![row("old")],
            selected: Some(0),
            ..m.clone()
        },
        t0 + Duration::from_millis(400),
    );
    let s = d.snapshot();
    assert_eq!(
        (s.body.as_str(), s.count.as_str(), s.rows.len()),
        ("rows", "…", 1)
    );
    // Done: back to rows, no deadline.
    d.apply_at(
        &list(vec![row("new")], Some(0)),
        t0 + Duration::from_millis(500),
    );
    let s = d.snapshot();
    assert_eq!((s.body.as_str(), s.count.as_str()), ("rows", ""));
    assert_eq!(d.deadline(t0), None);
}

/// `cargo test --release -p magic-palette --test ui -- --ignored --nocapture`
#[test]
#[ignore]
fn ui_perf_apply_50_rows() {
    let mut d = doc();
    let mk = |off: usize| {
        let rows: Vec<_> = (0..50)
            .map(|i| {
                let mut r = row(&format!("Row title number {}", i + off));
                r.subtitle = Some(format!("subtitle {i}"));
                r
            })
            .collect();
        list(rows, Some(off % 8))
    };
    let (m1, m2) = (mk(0), mk(1));
    for i in 0..20 {
        d.apply(if i % 2 == 0 { &m1 } else { &m2 });
    }
    let n = 200;
    let t = std::time::Instant::now();
    for i in 0..n {
        d.apply(if i % 2 == 0 { &m1 } else { &m2 });
    }
    let per = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!("apply 50 rows + resolve: {per:.3} ms");
    let factor: f64 = std::env::var("MAGIC_PALETTE_PERF_FACTOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0);
    assert!(per <= 0.5 * factor, "{per} ms");
}

/// `magic-palette query` (what `magic palette query` runs): no window, built-in modes only.
mod query {
    use std::fs;
    use std::process::{Command, Output};

    fn run(tmp: &tempfile::TempDir, args: &[&str]) -> Output {
        let p = tmp.path();
        for d in ["home", "config", "data", "state", "cache"] {
            fs::create_dir_all(p.join(d)).unwrap();
        }
        Command::new(env!("CARGO_BIN_EXE_magic-palette"))
            .arg("query")
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", p.join("home"))
            .env("XDG_CONFIG_HOME", p.join("config"))
            .env("XDG_DATA_HOME", p.join("data"))
            .env("XDG_STATE_HOME", p.join("state"))
            .env("XDG_CACHE_HOME", p.join("cache"))
            .output()
            .unwrap()
    }

    fn out(o: &Output) -> String {
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn err(o: &Output) -> String {
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    #[test]
    fn json_is_a_row_array_and_plain_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let o = run(&tmp, &["--json", "hello world"]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
        for r in v.as_array().unwrap() {
            assert!(r["title"].is_string(), "{r}");
        }
        let o = run(&tmp, &["--mode", "search", "hello"]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        assert!(!out(&o).starts_with('['));
        // a computed row is kept even though it does not fuzzy-match the query
        let o = run(&tmp, &["--mode", "k", "--json", "5 km"]);
        assert!(out(&o).contains(" mi"), "{}", out(&o));
    }

    #[test]
    fn mode_errors_are_usage() {
        let tmp = tempfile::tempdir().unwrap();
        let o = run(&tmp, &["--mode", "nope", "x"]);
        assert_eq!(o.status.code(), Some(2));
        assert!(err(&o).contains("unknown mode \"nope\""), "{}", err(&o));
        let o = run(&tmp, &["--mode", "runner", "x"]);
        assert_eq!(o.status.code(), Some(2));
    }

    #[test]
    fn bad_settings_warn_and_use_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("config/magic/palette")).unwrap();
        fs::write(
            tmp.path().join("config/magic/palette/palette.toml"),
            "this is = = not toml",
        )
        .unwrap();
        let o = run(&tmp, &["--json", "x"]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        assert!(err(&o).contains("using defaults"), "{}", err(&o));
    }
}

#[test]
fn ui_row_at_hit_tests_the_drawn_rows() {
    let mut d = doc();
    let rows: Vec<_> = (0..30).map(|i| row(&format!("r{i}"))).collect();
    d.apply(&list(rows.clone(), Some(0)));
    let hits = |d: &mut PaletteDoc| {
        let mut seen: Vec<usize> = Vec::new();
        for y in (0..460).step_by(4) {
            if let Some(r) = d.row_at(360.0, y as f32)
                && seen.last() != Some(&r)
            {
                seen.push(r);
            }
        }
        seen
    };
    // kaihuman (13 px): 9 rows of 38 px
    assert_eq!(hits(&mut d), (0..9).collect::<Vec<_>>());
    assert_eq!(d.row_at(360.0, 2.0), None); // the input bar
    // scrolled: model rows of the shown window
    d.apply(&list(rows, Some(20)));
    let (a, b) = d.visible();
    assert_eq!(hits(&mut d), (a..b).collect::<Vec<_>>());
    // other views: none
    d.apply(&UiModel {
        view: View::Detail(DetailView {
            title: "t".into(),
            text: "x".into(),
            format: DetailFormat::Plain,
        }),
        ..UiModel::default()
    });
    assert_eq!(d.row_at(360.0, 100.0), None);
}

#[test]
fn ui_preedit_at_the_caret_hides_the_placeholder() {
    let mut d = doc();
    let m = UiModel {
        input: Input {
            text: "ab".into(),
            cursor: 1,
            ..Input::default()
        },
        ..UiModel::default()
    };
    d.set_preedit("にほ");
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        (
            s.input_before.as_str(),
            s.preedit.as_str(),
            s.input_after.as_str()
        ),
        ("a", "にほ", "b")
    );
    let empty = UiModel {
        input: Input {
            placeholder: "Search".into(),
            ..Input::default()
        },
        ..UiModel::default()
    };
    d.apply(&empty);
    assert_eq!(d.snapshot().placeholder, "");
    d.set_preedit("");
    d.apply(&empty);
    let s = d.snapshot();
    assert_eq!((s.preedit.as_str(), s.placeholder.as_str()), ("", "Search"));
}

/// Perf regression guard (warm show of the root with app rows): an unchanged document keeps its
/// pixels; any change (selection, text, preedit, size) paints again and matches a fresh paint.
fn typed(text: &str, cursor: usize) -> UiModel {
    let mut m = list((0..30).map(|i| row(&format!("r{i}"))).collect(), Some(0));
    m.total = 30;
    m.input.text = text.into();
    m.input.cursor = cursor;
    m.input.prefix = "f".into();
    m.input.multiline = true;
    m
}

/// The caret moves with every space, also at the end, and nothing else moves when it goes left.
#[test]
fn ui_spaces_move_the_caret() {
    let mut d = doc();
    let mut at = |t: &str, c: usize| {
        d.apply(&typed(t, c));
        d.caret_rect()
    };
    let (a, b, c) = (at("how", 3), at("how ", 4), at("how  ", 5));
    let space = b.0 - a.0;
    assert!(space > 2.0, "{a:?} {b:?}");
    assert!((c.0 - b.0 - space).abs() < 1.5, "{b:?} {c:?}");
    assert_eq!(at("how  do", 3), a, "the same place, whatever follows");
    assert!(a.2 > 0.0 && a.3 > 10.0, "drawn: {a:?}");
}

/// Text wider than the bar wraps: the caret is always inside the bar, the bar grows up to
/// `MAX_LINES` and the list gets shorter.
#[test]
fn ui_long_text_wraps_and_keeps_the_caret_in_view() {
    let mut d = doc();
    d.apply(&typed("one", 3));
    let rows = d.visible().1;
    d.apply(&typed("one", 0));
    let one = d.caret_rect();
    assert_eq!(d.input_lines(), 1);
    let long = "words that go on ".repeat(12);
    let n = long.chars().count();
    d.apply(&typed(&long, n));
    let lines = d.input_lines();
    assert!((2..=5).contains(&lines), "{lines}");
    assert!(d.visible().1 < rows, "the list gives the room");
    let end = d.caret_rect();
    assert!(end.1 > one.1 + 10.0, "{end:?}");
    d.apply(&typed(&long, 0));
    assert_eq!(d.caret_rect(), one, "home");
    // More lines than fit scroll, and one word without spaces breaks.
    for long in ["line\n".repeat(20), "x".repeat(900)] {
        for c in (0..=long.chars().count()).step_by(7).chain([long.len()]) {
            d.apply(&typed(&long, c));
            let r = d.caret_rect();
            assert_eq!(d.input_lines(), 5);
            assert!(r.0 > 0.0 && r.0 < 720.0, "{c}: {r:?}");
            assert!(r.1 >= one.1 && r.1 < one.1 + 5.0 * one.3, "{c}: {r:?}");
        }
    }
    let mut m = typed(&long, n);
    m.panel = Some(panel(3, 0));
    d.apply(&m);
    assert_eq!(d.input_lines(), 1, "the panel needs the room");
    d.apply(&typed("one", 0));
    assert_eq!((d.caret_rect(), d.visible().1), (one, rows));
}

#[test]
fn ui_up_and_down_between_lines() {
    let mut d = doc();
    d.apply(&typed("first line\nsé\n\nlast", 9));
    assert_eq!(d.input_lines(), 4);
    assert_eq!(d.caret_line(-1), None);
    assert_eq!(d.caret_line(1), Some(13), "the end of a shorter line");
    d.apply(&typed("first line\nsé\n\nlast", 13));
    assert_eq!(d.caret_line(-1), Some(2));
    assert_eq!(d.caret_line(1), Some(14), "the empty line");
    d.apply(&typed("first line\nsé\n\nlast", 14));
    assert_eq!(d.caret_line(1), Some(15));
    d.apply(&typed("first line\nsé\n\nlast", 17));
    assert_eq!(d.caret_line(1), None);
    // A new line at the end is a line already.
    d.apply(&typed("one", 3));
    let y = d.caret_rect().1;
    d.apply(&typed("one\n", 4));
    assert_eq!(d.input_lines(), 2);
    assert!(d.caret_rect().1 > y + 10.0);
    assert_eq!(d.caret_line(-1), Some(0));
    d.apply(&typed("", 0));
    assert_eq!((d.input_lines(), d.caret_line(-1)), (1, None));
}

#[test]
fn ui_paint_kept_until_the_document_changes() {
    use magic_palette::shell::buffers::Painter;
    let mut d = doc();
    let m = list(vec![row("Alpha"), row("Beta")], Some(0));
    d.apply(&m);
    let mut p = Painter::default();
    assert!(p.paint_kept(d.document(), 720, 460, 1.0).1, "first paint");
    d.apply(&m);
    assert!(!p.paint_kept(d.document(), 720, 460, 1.0).1, "same model");
    assert!(p.paint_kept(d.document(), 720, 400, 1.0).1, "size");
    assert!(p.paint_kept(d.document(), 720, 400, 2.0).1, "scale");
    let moved = list(vec![row("Alpha"), row("Beta")], Some(1));
    d.apply(&moved);
    let (px, painted) = p.paint_kept(d.document(), 720, 460, 1.0);
    let px = px.to_vec();
    assert!(painted, "selection moved");
    assert_eq!(
        px,
        Painter::default().paint(d.document(), 720, 460, 1.0),
        "fresh"
    );
    d.set_preedit("x");
    d.apply(&moved);
    assert!(p.paint_kept(d.document(), 720, 460, 1.0).1, "preedit");
    // a plain paint in between invalidates the kept pixels
    p.paint(d.document(), 720, 460, 1.0);
    assert!(p.paint_kept(d.document(), 720, 460, 1.0).1, "after paint");
}

// ----- plan palette-7 lane B2: actions panel, split preview, ellipsis, pointer -----------------

use palette_core::engine::panel::{PanelRow, PanelView};
use palette_core::engine::preview::PreviewView;
use palette_core::proto::PreviewFormat;

fn prow(id: &str, key: Option<&str>, destructive: bool) -> PanelRow {
    PanelRow {
        id: id.into(),
        title: format!("Do {id}"),
        key: key.map(str::to_string),
        destructive,
        host: false,
    }
}

fn panel(n: usize, selected: usize) -> PanelView {
    let mut rows: Vec<PanelRow> = (0..n)
        .map(|i| prow(&format!("a{i}"), None, false))
        .collect();
    rows[0].key = Some("ctrl+e".into());
    rows.push(prow("rm", Some("ctrl+d"), true));
    PanelView {
        title: "Alpha".into(),
        rows,
        selected,
        filter: String::new(),
    }
}

fn pv(item: &str, format: PreviewFormat, text: &str, stale: bool) -> PreviewView {
    PreviewView {
        item: item.into(),
        title: Some(item.to_uppercase()),
        format,
        text: text.into(),
        kv: Vec::new(),
        stale,
    }
}

#[test]
fn snapshot_has_panel_and_preview() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha"), row("Beta")], Some(0));
    m.panel = Some(panel(2, 0));
    m.split = true;
    m.preview = Some(pv("a", PreviewFormat::Plain, "hello", false));
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.actions_title, "Alpha");
    assert_eq!(s.actions.len(), 3);
    assert!(s.split);
    assert_eq!(
        (
            s.preview_title.as_str(),
            s.preview_text.as_str(),
            s.preview_stale
        ),
        ("A", "hello", false)
    );
    // closing both
    d.apply(&list(vec![row("Alpha")], Some(0)));
    let s = d.snapshot();
    assert!(s.actions.is_empty() && !s.split && s.preview_text.is_empty());
}

#[test]
fn actions_panel_nodes() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha")], Some(0));
    m.panel = Some(panel(2, 1));
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(
        s.actions,
        vec![
            ("Do a0".into(), false, false, "Ctrl E".into()),
            ("Do a1".into(), true, false, String::new()),
            ("Do rm".into(), false, true, "Ctrl D".into()),
        ]
    );
    // footer: Run / Close, no Actions hint while open
    assert_eq!(s.foot_hints, ["Run ↵", "Close Esc"]);
    // panel closed: `Actions Ctrl K` after the separator
    d.apply(&list(vec![row("Alpha")], Some(0)));
    assert_eq!(d.snapshot().foot_hints.last().unwrap(), "Actions Ctrl K");
    // the filter shows what was typed; no rows = the "no match" line
    let mut m = list(vec![row("Alpha")], Some(0));
    m.panel = Some(PanelView {
        title: "Alpha".into(),
        rows: Vec::new(),
        selected: 0,
        filter: "zz".into(),
    });
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!((s.actions_filter.as_str(), s.actions.len()), ("zz", 0));
}

#[test]
fn actions_panel_scrolls_after_8() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha")], Some(0));
    m.panel = Some(panel(12, 0)); // 13 rows
    d.apply(&m);
    assert_eq!(d.snapshot().actions.len(), 8);
    assert_eq!(d.snapshot().actions[0].0, "Do a0");
    m.panel = Some(panel(12, 12));
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.actions.len(), 8);
    assert_eq!(s.actions[7], ("Do rm".into(), true, true, "Ctrl D".into()));
    assert_eq!(s.actions[0].0, "Do a5");
}

#[test]
fn caret_moves_to_filter() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha")], Some(0));
    d.apply(&m);
    assert!(!d.snapshot().caret_in_filter);
    m.panel = Some(panel(1, 0));
    d.apply(&m);
    assert!(d.snapshot().caret_in_filter);
    m.panel = None;
    d.apply(&m);
    assert!(!d.snapshot().caret_in_filter);
}

#[test]
fn split_reserved_for_whole_mode() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha"), row("Beta")], Some(1));
    m.input.prefix = "f".into();
    m.split = true; // the engine keeps the column even without a preview yet
    d.apply(&m);
    let s = d.snapshot();
    assert!(s.split);
    assert!(s.preview_text.is_empty());
    // stale = dimmed, the old text stays
    m.preview = Some(pv("a", PreviewFormat::Md, "# Head\n\nbody", true));
    d.apply(&m);
    let s = d.snapshot();
    assert!(s.preview_stale);
    assert!(s.preview_text.contains("body"));
}

#[test]
fn split_rows_hide_hint_label() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha")], Some(0));
    m.rows[0].hint = Some("↵ open".into());
    d.apply(&m);
    assert_eq!(d.snapshot().rows[0].hint, "Open ↵");
    m.split = true;
    d.apply(&m);
    assert_eq!(d.snapshot().rows[0].hint, "↵");
}

#[test]
fn preview_kv_table() {
    let mut d = doc();
    let mut m = list(vec![row("Firefox")], Some(0));
    m.split = true;
    let mut p = pv("firefox.desktop", PreviewFormat::Kv, "", false);
    p.kv = vec![
        ("Exec".into(), "firefox %u".into()),
        (
            "File".into(),
            "/usr/share/applications/firefox.desktop".into(),
        ),
    ];
    m.preview = Some(p);
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.preview_keys, ["Exec", "File"]);
    assert!(s.preview_text.contains("firefox %u"));
    // same item, a changed value: redrawn
    m.preview.as_mut().unwrap().kv[0].1 = "firefox --new".into();
    d.apply(&m);
    assert!(d.snapshot().preview_text.contains("firefox --new"));
}

#[test]
fn ui_long_titles_get_an_ellipsis() {
    let mut d = doc();
    let (adv_t, adv_s) = d.advances();
    assert!(
        adv_t > 3.0 && adv_t < 15.0,
        "measured title advance {adv_t}"
    );
    assert!(
        adv_s > 3.0 && adv_s <= adv_t,
        "measured small advance {adv_s}"
    );
    let long = "word ".repeat(60);
    let mut m = list(vec![row(&long), row("short")], Some(1));
    m.rows[0].subtitle = Some(long.clone());
    d.apply(&m);
    let s = d.snapshot();
    assert!(s.rows[0].title.ends_with('…'), "{}", s.rows[0].title);
    assert!(s.rows[0].subtitle.ends_with('…'));
    assert!(
        s.rows[0].subtitle.len() > s.rows[0].title.len(),
        "smaller font: more text"
    );
    assert_eq!(s.rows[1].title, "short");
    let full = s.rows[0].title.chars().count();
    // split: narrower column, earlier cut
    m.split = true;
    d.apply(&m);
    let cut = d.snapshot().rows[0].title.chars().count();
    assert!(cut < full / 2 + 4, "split {cut} vs full {full}");
    // repaint with the same model: cache hits
    let before = d.fit_hits();
    d.apply(&m);
    assert!(d.fit_hits() > before);
}

#[test]
fn hover_never_moves_selection() {
    let mut d = doc();
    let rows: Vec<_> = (0..5).map(|i| row(&format!("r{i}"))).collect();
    d.apply(&list(rows, Some(0)));
    let y = (0..460)
        .map(|y| y as f32)
        .find(|y| d.row_at(360.0, *y) == Some(2))
        .unwrap();
    let mut p = magic_palette::shell::buffers::Painter::default();
    p.paint_kept(d.document(), 720, 460, 1.0);
    assert!(d.hover(360.0, y + 4.0));
    assert!(
        p.paint_kept(d.document(), 720, 460, 1.0).1,
        "hover repaints"
    );
    assert!(!d.hover(360.0, y + 5.0), "same row: no repaint");
    let s = d.snapshot();
    assert_eq!(s.hovered, [2]);
    assert!(s.rows[0].selected && !s.rows[2].selected);
    // a repaint of the list (typing, answers) keeps the fill under the resting pointer
    let mut m = list((0..5).map(|i| row(&format!("q{i}"))).collect(), Some(0));
    d.apply(&m);
    assert_eq!(d.snapshot().hovered, [2]);
    m.panel = Some(panel(3, 0));
    d.apply(&m);
    assert!(
        d.snapshot().hovered.is_empty(),
        "panel open: list hover dropped"
    );
    m.panel = None;
    d.apply(&m);
    assert!(d.hover(360.0, y + 4.0));
    assert!(d.hover(360.0, 2.0)); // the input bar: hover cleared
    assert!(d.snapshot().hovered.is_empty());
    assert!(d.hover(360.0, y + 4.0));
    assert!(d.clear_hover(), "hide / show drop the fill");
    assert!(d.snapshot().hovered.is_empty() && !d.clear_hover());
}

#[test]
fn panel_rows_hit_test() {
    let mut d = doc();
    let mut m = list(vec![row("Alpha")], Some(0));
    m.panel = Some(panel(3, 0));
    d.apply(&m);
    let hits: Vec<usize> = (0..460)
        .step_by(2)
        .filter_map(|y| d.action_at(600.0, y as f32))
        .fold(Vec::new(), |mut v, r| {
            if v.last() != Some(&r) {
                v.push(r);
            }
            v
        });
    assert_eq!(hits, [0, 1, 2, 3]);
    assert_eq!(
        d.row_at(360.0, 100.0),
        None,
        "list rows are behind the scrim"
    );
}

/// Design round 3: a section header shows its row count (only when the section is complete) and
/// a row's meter draws its fill in proportion (inline `width`, a DOM attribute write).
#[test]
fn ui_section_count_and_meter() {
    use magic_palette::shell::buffers::Painter;
    use palette_core::proto::Meter;
    let mut d = doc();
    let meter = |v: f64| Meter {
        value: v,
        mark: Some(0.5),
        tone: None,
    };
    let mut rows = vec![row("Weekly"), row("Session"), row("Other")];
    rows[0].section = Some("Usage".into());
    rows[2].section = Some("More".into());
    rows[0].meter = Some(meter(0.1));
    let mut m = list(rows, Some(1));
    m.total = 3;
    d.apply(&m);
    let s = d.snapshot();
    assert_eq!(s.rows[0].section, "Usage");
    assert_eq!(s.rows[0].section_count, "2");
    assert_eq!(s.rows[2].section_count, "1");
    assert_eq!(s.rows[0].meter, "width:10%");
    assert_eq!(s.rows[1].meter, "");
    // cut list: the last section's count is unknown
    m.total = 9;
    d.apply(&m);
    assert_eq!(d.snapshot().rows[2].section_count, "");

    // the paint of the first row's band (section header + row), as one RGBA buffer
    let mt = Theme::dark().metrics();
    let (y0, y1) = (
        0u32,
        (mt.bar_h + mt.list_pad + mt.sec_h + mt.row_h) as u32 + 8,
    );
    let band = |d: &mut PaletteDoc| {
        let mut p = Painter::default();
        let px = p.paint(d.document(), 720, 460, 1.0).to_vec();
        px[(y0 * 720 * 4) as usize..(y1 * 720 * 4) as usize].to_vec()
    };
    m.total = 3;
    d.apply(&m);
    let low = band(&mut d);
    m.rows[0].meter = Some(meter(0.9));
    d.apply(&m);
    let high = band(&mut d);
    // columns where anything changed
    let diff = (0..720usize)
        .filter(|x| {
            (0..(y1 - y0) as usize).any(|y| {
                let i = (y * 720 + x) * 4;
                low[i..i + 3] != high[i..i + 3]
            })
        })
        .count();
    assert!((44..=58).contains(&diff), "diff {diff}");
}
