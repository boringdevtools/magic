//! Braindumps through the plugin loop against the fake GitHub (T4.10): `d` mode, editor view
//! events, sync, delete, promote, save-as, start sync.

use palette_core::proto::{Effect, PluginMsg};
use serde_json::json;

use crate::harness::{Kit, Plugin};

fn start(kit: &Kit) -> Plugin {
    let p = Plugin::start(kit.setup());
    p.hello(&["editor", "save_as"]);
    p
}

/// Reads messages until `pred` matches one; returns it.
fn wait_for(p: &Plugin, what: &str, pred: impl Fn(&PluginMsg) -> bool) -> PluginMsg {
    for _ in 0..50 {
        let m = p.next();
        if pred(&m) {
            return m;
        }
    }
    panic!("no {what}");
}

fn editor_status(m: &PluginMsg) -> Option<&str> {
    match m {
        PluginMsg::Editor { status, .. } => status.as_deref(),
        _ => None,
    }
}

fn items(m: &[PluginMsg]) -> Vec<(String, String)> {
    m.iter()
        .flat_map(|m| match m {
            PluginMsg::Items { items, .. } => items.clone(),
            _ => vec![],
        })
        .map(|i| (i.id, i.title))
        .collect()
}

fn toast(m: &[PluginMsg]) -> String {
    match m.last().unwrap() {
        PluginMsg::Done { toast, .. } => toast.clone().unwrap_or_default(),
        m => panic!("{m:?}"),
    }
}

fn editor(p: &Plugin, event: &str, text: Option<&str>) {
    let mut v = json!({"type": "editor", "view": "braindump", "event": event});
    if let Some(t) = text {
        v["text"] = t.into();
    }
    p.send(v);
}

#[test]
fn new_braindump_saves_here_and_syncs_on_hide() {
    let kit = Kit::new();
    let p = start(&kit);
    let m = p.ask(json!({"type":"query","id":1,"mode":"braindumps","text":""}));
    assert_eq!(
        items(&m),
        [("braindumps:new".into(), "New braindump".into())]
    );

    p.send(json!({"type":"action","id":2,"action":"default","item":"braindumps:new"}));
    let m = wait_for(&p, "open_view", |m| {
        matches!(
            m,
            PluginMsg::Effect {
                effect: Effect::OpenView { .. },
                ..
            }
        )
    });
    assert!(
        matches!(m, PluginMsg::Effect { effect: Effect::OpenView { ref view }, .. } if view == "braindump")
    );

    editor(&p, "open", None);
    let m = wait_for(&p, "editor text", |m| {
        matches!(m, PluginMsg::Editor { text: Some(_), .. })
    });
    assert!(
        matches!(m, PluginMsg::Editor { text: Some(ref t), title: Some(ref h), .. } if t.is_empty() && h == "New braindump")
    );

    editor(&p, "changed", Some("# Plan\n- a"));
    wait_for(&p, "saved here", |m| editor_status(m) == Some("saved here"));
    let dir = kit.env.braindumps_dir().join("o/r");
    let files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let id = files[0].strip_suffix(".md").unwrap().to_string();
    assert!(
        kit.gh.file(&format!(".kh/braindumps/{id}.md")).is_none(),
        "not synced yet"
    );

    editor(&p, "hidden", Some("# Plan\n- a\n- b"));
    wait_for(&p, "synced", |m| {
        editor_status(m).is_some_and(|s| s.starts_with("synced "))
    });
    assert_eq!(
        kit.gh.file(&format!(".kh/braindumps/{id}.md")).as_deref(),
        Some("# Plan\n- a\n- b")
    );
    assert!(dir.join(format!("{id}.json")).is_file());

    // `d` lists it, synced; Tab shows what can be done.
    let m = p.ask(json!({"type":"query","id":3,"mode":"braindumps","text":"plan"}));
    assert_eq!(items(&m)[1], (format!("braindumps:b:{id}"), "Plan".into()));
    let m = p.ask(json!({"type":"children","id":4,"item":format!("braindumps:b:{id}")}));
    assert_eq!(items(&m).len(), 5);
    assert_eq!(p.shutdown(), 0);
}

#[test]
fn delete_asks_for_the_word_then_deletes_here_and_in_the_repo() {
    let kit = Kit::new();
    kit.gh
        .put_file(".kh/braindumps/1700000000001.md", "# Old\ntext");
    let p = start(&kit);
    // Start sync (first tick) pulls it in.
    p.send(json!({"type":"event","name":"tick"}));
    wait_for(&p, "synced", |m| {
        editor_status(m).is_some_and(|s| s.starts_with("synced "))
    });
    let item = "braindumps:delete:1700000000001";
    let m = p.ask(json!({"type":"action","id":1,"action":"default","item":item}));
    let PluginMsg::Prompt {
        action,
        item: it,
        steps,
        ..
    } = &m[0]
    else {
        panic!("{m:?}")
    };
    assert_eq!((action.as_str(), it.as_deref()), ("delete", Some(item)));
    assert_eq!(steps[0].word.as_deref(), Some("DELETE"));
    let m = p.ask(
        json!({"type":"action","id":2,"action":"delete","item":item,"inputs":{"confirm":"nope"}}),
    );
    assert_eq!(toast(&m), "Left alone");
    let m = p.ask(
        json!({"type":"action","id":3,"action":"delete","item":item,"inputs":{"confirm":"DELETE"}}),
    );
    assert_eq!(toast(&m), "Deleted Old");
    assert!(kit.gh.file(".kh/braindumps/1700000000001.md").is_none());
    let m = p.ask(json!({"type":"query","id":4,"mode":"braindumps","text":""}));
    assert_eq!(items(&m).len(), 1);
    p.close();
}

#[test]
fn make_an_idea_writes_the_idea_and_deletes_the_braindump() {
    let kit = Kit::new();
    kit.gh.put_file(
        ".kh/braindumps/1700000000002.md",
        "# Offline palette\nOn a plane.",
    );
    let p = start(&kit);
    p.send(json!({"type":"event","name":"show"}));
    wait_for(&p, "synced", |m| {
        editor_status(m).is_some_and(|s| s.starts_with("synced "))
    });
    let m = p.ask(
        json!({"type":"action","id":1,"action":"default","item":"braindumps:idea:1700000000002"}),
    );
    assert_eq!(toast(&m), "idea offline-palette made, braindump deleted");
    let idea = kit.gh.file(".kh/ideas/offline-palette.md").unwrap();
    assert!(idea.contains("### Offline palette\nOn a plane."), "{idea}");
    assert!(kit.gh.file(".kh/braindumps/1700000000002.md").is_none());
    // An idea with that slug already there: refused, the braindump stays.
    let dir = kit.env.braindumps_dir().join("o/r");
    std::fs::write(dir.join("1700000000003.md"), "Offline palette").unwrap();
    let m = p.ask(
        json!({"type":"action","id":2,"action":"default","item":"braindumps:idea:1700000000003"}),
    );
    assert!(
        matches!(&m[0], PluginMsg::Error { message, .. } if message.contains("the braindump is kept")),
        "{m:?}"
    );
    assert!(dir.join("1700000000003.md").is_file());
    p.close();
}

#[test]
fn save_as_goes_through_the_host_and_copy_is_an_effect() {
    let kit = Kit::new();
    let dir = kit.env.braindumps_dir().join("o/r");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("5.md"), "# Release Plan\nbody").unwrap();
    let p = start(&kit);
    p.send(json!({"type":"action","id":1,"action":"default","item":"braindumps:saveas:5"}));
    let PluginMsg::Effect { rid, effect } = p.next() else {
        panic!()
    };
    assert_eq!(
        effect,
        Effect::SaveAs {
            suggested: "release-plan.md".into(),
            text: "# Release Plan\nbody".into()
        }
    );
    p.send(json!({"type":"effect_result","rid":rid.unwrap(),"ok":true,"value":"/home/me/release-plan.md"}));
    assert_eq!(toast(&p.until_terminal(1)), "Saved to release-plan.md");
    let m = p.ask(json!({"type":"action","id":2,"action":"default","item":"braindumps:copy:5"}));
    assert!(
        matches!(&m[0], PluginMsg::Effect { effect: Effect::Copy { text, keep: true , secret: false}, .. } if text.starts_with("# Release"))
    );
    assert_eq!(toast(&m), "Copied");
    p.close();
}

#[test]
fn editor_keys_switcher_and_pick() {
    let kit = Kit::new();
    let dir = kit.env.braindumps_dir().join("o/r");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("1.md"), "groceries\nmilk").unwrap();
    std::fs::write(dir.join("2.md"), "release plan").unwrap();
    let p = start(&kit);
    // Open an existing one from `d`, before the editor is up: shown on `editor.open`.
    p.ask(json!({"type":"action","id":1,"action":"default","item":"braindumps:b:2"}));
    editor(&p, "open", None);
    wait_for(
        &p,
        "text",
        |m| matches!(m, PluginMsg::Editor { text: Some(t), .. } if t == "release plan"),
    );
    p.send(json!({"type":"editor","view":"braindump","event":"key","key":"ctrl+o"}));
    let m = wait_for(&p, "list", |m| {
        matches!(m, PluginMsg::Editor { list: Some(_), .. })
    });
    let PluginMsg::Editor {
        list: Some(list), ..
    } = m
    else {
        unreachable!()
    };
    assert_eq!(list.len(), 2);
    p.send(json!({"type":"editor","view":"braindump","event":"pick","item":"1"}));
    wait_for(
        &p,
        "picked",
        |m| matches!(m, PluginMsg::Editor { text: Some(t), .. } if t == "groceries\nmilk"),
    );
    // Old local dumps are listed under their own section.
    std::fs::create_dir_all(kit.env.dumps_dir()).unwrap();
    std::fs::write(kit.env.dumps_dir().join("9.txt"), "old note").unwrap();
    let m = p.ask(json!({"type":"query","id":2,"mode":"braindumps","text":"old"}));
    assert_eq!(
        items(&m)[1],
        ("braindumps:dump:9".into(), "old note".into())
    );
    p.close();
}

#[test]
fn keys_use_their_text_and_save_as_never_blocks_the_editor() {
    let kit = Kit::new();
    let p = start(&kit);
    editor(&p, "open", None);
    wait_for(&p, "text", |m| {
        matches!(m, PluginMsg::Editor { text: Some(_), .. })
    });
    // Ctrl+S with text not yet seen in a `changed`: the dialog gets that text.
    p.send(json!({"type":"editor","view":"braindump","event":"key","key":"ctrl+s","text":"# Fresh\nnew"}));
    let m = wait_for(&p, "save_as", |m| {
        matches!(
            m,
            PluginMsg::Effect {
                effect: Effect::SaveAs { .. },
                ..
            }
        )
    });
    let PluginMsg::Effect {
        rid,
        effect: Effect::SaveAs { suggested, text },
    } = m
    else {
        unreachable!()
    };
    assert_eq!(
        (suggested.as_str(), text.as_str()),
        ("fresh.md", "# Fresh\nnew")
    );
    // The dialog is still open: typing is saved meanwhile.
    editor(&p, "changed", Some("# Fresh\nnew\nmore"));
    wait_for(&p, "saved here", |m| editor_status(m) == Some("saved here"));
    p.send(
        json!({"type":"effect_result","rid":rid.unwrap(),"ok":true,"value":"/home/me/fresh.md"}),
    );
    wait_for(&p, "saved to", |m| {
        editor_status(m) == Some("saved to fresh.md")
    });
    // Ctrl+Enter copies the text the key carries.
    p.send(json!({"type":"editor","view":"braindump","event":"key","key":"ctrl+enter","text":"latest"}));
    let m = wait_for(&p, "copy", |m| {
        matches!(
            m,
            PluginMsg::Effect {
                effect: Effect::Copy { .. },
                ..
            }
        )
    });
    assert!(
        matches!(m, PluginMsg::Effect { effect: Effect::Copy { ref text, .. }, .. } if text == "latest")
    );
    p.close();
}

/// `editor` event with the built-in editor's `rev`.
fn editor_rev(p: &Plugin, event: &str, text: Option<&str>, rev: u64) {
    let mut v = json!({"type": "editor", "view": "braindump", "event": event, "rev": rev});
    if let Some(t) = text {
        v["text"] = t.into();
    }
    p.send(v);
}

fn base_rev(m: &PluginMsg) -> Option<u64> {
    match m {
        PluginMsg::Editor { ext, .. } => ext.base_rev,
        _ => None,
    }
}

/// E6 (palette-editor-plan): with cap `editor_builtin`, `save` (Ctrl+S) saves and syncs now,
/// and pushed text names the buffer revision it was made for.
#[test]
fn builtin_editor_save_syncs_now_and_text_carries_base_rev() {
    let kit = Kit::new();
    let p = Plugin::start(kit.setup());
    p.hello(&["editor", "save_as", "editor_builtin"]);
    editor_rev(&p, "open", Some(""), 5);
    let m = wait_for(&p, "editor text", |m| {
        matches!(m, PluginMsg::Editor { text: Some(_), .. })
    });
    assert_eq!(base_rev(&m), Some(5), "{m:?}");

    editor_rev(&p, "save", Some("# Saved\nnow"), 7);
    wait_for(&p, "synced", |m| {
        editor_status(m).is_some_and(|s| s.starts_with("synced "))
    });
    let dir = kit.env.braindumps_dir().join("o/r");
    let id = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .find_map(|n| n.strip_suffix(".md").map(String::from))
        .expect("saved here");
    assert_eq!(
        kit.gh.file(&format!(".kh/braindumps/{id}.md")).as_deref(),
        Some("# Saved\nnow"),
        "synced at once, not after the idle delay"
    );
    assert_eq!(p.shutdown(), 0);
}

/// Without `editor_builtin` the messages stay as the external editor knows them.
#[test]
fn braindump_without_builtin_cap_sends_no_base_rev() {
    let kit = Kit::new();
    let p = start(&kit);
    editor_rev(&p, "open", None, 5);
    let m = wait_for(&p, "editor text", |m| {
        matches!(m, PluginMsg::Editor { text: Some(_), .. })
    });
    assert!(
        matches!(&m, PluginMsg::Editor { ext, .. } if *ext == Default::default()),
        "{m:?}"
    );
    assert_eq!(p.shutdown(), 0);
}

/// The manifest routes Ctrl+S to the built-in editor's `save` and keeps Ctrl+Shift+S (save as)
/// for the plugin; braindumps are markdown.
#[test]
fn braindump_view_manifest_keys_and_syntax() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/kaihuman/plugin.toml");
    let m = palette_core::manifest::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let v = m.views.iter().find(|v| v.id == "braindump").unwrap();
    assert_eq!(
        v.keys,
        ["ctrl+n", "ctrl+o", "ctrl+enter", "ctrl+i", "ctrl+shift+s"]
    );
    assert_eq!(v.syntax, palette_core::proto::Syntax::Markdown);
    assert_eq!(v.window.title, "kaihuman-braindump");
}

/// Regression: the built-in editor revision is per plugin instance, so a builtin-cap plugin in
/// the same process never leaks its `rev` into another plugin's messages.
#[test]
fn editor_rev_does_not_leak_between_plugins_in_one_process() {
    let kit_a = Kit::new();
    let a = Plugin::start(kit_a.setup());
    a.hello(&["editor", "save_as", "editor_builtin"]);
    editor_rev(&a, "open", Some(""), 9);
    let m = wait_for(&a, "editor text a", |m| {
        matches!(m, PluginMsg::Editor { text: Some(_), .. })
    });
    assert_eq!(base_rev(&m), Some(9), "{m:?}");

    let kit_b = Kit::new();
    let b = start(&kit_b);
    editor_rev(&b, "open", None, 5);
    let m = wait_for(&b, "editor text b", |m| {
        matches!(m, PluginMsg::Editor { text: Some(_), .. })
    });
    assert_eq!(base_rev(&m), None, "{m:?}");
    assert_eq!(b.shutdown(), 0);
    assert_eq!(a.shutdown(), 0);
}
