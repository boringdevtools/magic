use super::*;
use crate::app::key;
use crate::ui::edit_doc::EditSnap;

struct T {
    dir: tempfile::TempDir,
    sh: NullShell,
    e: Edit,
}

fn text(s: &str) -> ShellEvent {
    ShellEvent::Text(s.into())
}

impl T {
    fn new() -> T {
        let dir = tempfile::tempdir().unwrap();
        for d in ["home/Documents", "work"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let mut sh = NullShell::default();
        let mut e = T::edit(dir.path(), &sh);
        e.open_window(&mut sh).unwrap();
        T { dir, sh, e }
    }

    fn edit(dir: &Path, sh: &NullShell) -> Edit {
        let place = files::Place {
            home: dir.join("home"),
            cwd: dir.join("home"),
        };
        let win = Win::new(store::Store::new(&dir.join("state")), place);
        Edit::new(win, &Theme::dark(), sh.waker()).unwrap()
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.dir.path().canonicalize().unwrap().join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn open(&mut self, p: &Path) {
        self.e.win.open(p, None).unwrap();
        self.e.render(&mut self.sh);
    }

    fn send(&mut self, ev: ShellEvent) -> Flow {
        self.e.toplevel_event(&mut self.sh, ev)
    }

    /// Keys by name; anything in quotes is typed.
    fn keys(&mut self, ks: &[&str]) -> Flow {
        let mut f = Flow::Continue;
        for k in ks {
            f = self.send(match k.strip_prefix('"') {
                Some(t) => text(t),
                None => key(k),
            });
        }
        f
    }

    fn close(&mut self) -> Flow {
        self.e.event(&mut self.sh, ShellEvent::ToplevelClosed)
    }

    fn snap(&mut self) -> EditSnap {
        self.e.doc.snapshot()
    }

    fn label(&mut self) -> String {
        self.snap().prompt.map(|p| p.0).unwrap_or_default()
    }

    fn text(&self) -> String {
        self.e.win.text()
    }

    /// Text on disk after a change by someone else, seen as the watcher would.
    fn others(&mut self, p: &Path, text: &str) {
        std::fs::write(p, text).unwrap();
        self.e.event(&mut self.sh, ShellEvent::Wake);
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn argv() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let here = |p: &Path| p == Path::new("a.rs") || p == Path::new("odd:3");
    let ok = |v: &[&str]| parse_args(&s(v), here).unwrap();
    let a = |f: &str, line| Args {
        file: Some(f.into()),
        line,
    };
    assert_eq!(ok(&[]), Args::default());
    assert_eq!(ok(&["a.rs"]), a("a.rs", None));
    assert_eq!(ok(&["a.rs:12"]), a("a.rs", Some(12)));
    assert_eq!(ok(&["a.rs:12:"]), a("a.rs", Some(12)));
    assert_eq!(ok(&["odd:3"]), a("odd:3", None));
    assert_eq!(ok(&["new:3"]), a("new:3", None));
    assert_eq!(ok(&["--line", "4", "a.rs"]), a("a.rs", Some(4)));
    assert_eq!(ok(&["--", "-x"]), a("-x", None));
    for bad in [&["--line"][..], &["--line", "x"], &["-x"], &["a", "b"]] {
        assert!(parse_args(&s(bad), here).is_err(), "{bad:?}");
    }
}

#[test]
fn a_note_is_named_by_its_first_line_and_saved() {
    let mut t = T::new();
    assert_eq!(t.sh.toplevel().unwrap().title, "Untitled");
    t.keys(&[
        "\"# Shopping: list!",
        "enter",
        "\"- milk",
        "enter",
        "\"tea",
        "enter",
        "enter",
    ]);
    assert_eq!(t.text(), "# Shopping: list!\n- milk\n- tea\n");
    assert_eq!(t.sh.toplevel().unwrap().title, "● Untitled");
    t.keys(&["ctrl+s"]);
    let p = t.snap().prompt.unwrap();
    assert_eq!(
        (p.0.as_str(), p.1.as_str()),
        ("Save as", "~/Documents/shopping-list.md")
    );
    // Keys go to the bar, not to the text.
    t.keys(&["ctrl+backspace", "\"new/a.md", "enter"]);
    let f = t.dir.path().join("home/Documents/new/a.md");
    assert_eq!(read(&f), "# Shopping: list!\n- milk\n- tea\n");
    let s = t.snap();
    assert_eq!(
        (s.prompt, s.save.as_str(), s.title.as_str()),
        (None, "Saved", "a.md")
    );
    assert_eq!(t.sh.toplevel().unwrap().title, "a.md (~/Documents/new)");
    use std::os::unix::fs::PermissionsExt;
    let probe = t.file("probe", "");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
    assert_eq!(
        mode(&f),
        mode(&probe),
        "a new file has the usual permissions"
    );
}

#[test]
fn closing_asks_only_with_unsaved_text() {
    let mut t = T::new();
    assert_eq!(t.close(), Flow::Exit, "nothing typed");

    let mut t = T::new();
    let f = t.file("work/a.txt", "one\r\ntwo\r\n");
    t.open(&f);
    assert_eq!(
        t.keys(&["\"x", "ctrl+z", "ctrl+w"]),
        Flow::Exit,
        "undone is not unsaved"
    );

    let mut t = T::new();
    t.open(&f);
    assert_eq!(t.keys(&["\"x", "ctrl+w"]), Flow::Continue);
    assert_eq!(t.label(), "Save a.txt?");
    assert_eq!(t.keys(&["esc"]), Flow::Continue);
    assert_eq!(t.label(), "");
    assert_eq!(t.close(), Flow::Continue);
    assert_eq!(t.keys(&["enter"]), Flow::Exit);
    assert_eq!(read(&f), "xone\r\ntwo\r\n", "line ends stay");

    let mut t = T::new();
    t.open(&f);
    t.keys(&["\"y"]);
    t.close();
    assert_eq!(t.keys(&["\"d"]), Flow::Exit);
    assert_eq!(read(&f), "xone\r\ntwo\r\n", "not saved");
}

#[test]
fn a_change_by_others_is_read_or_asked_about() {
    let mut t = T::new();
    let f = t.file("work/a.rs", "fn a() {}\n");
    t.open(&f);
    t.others(&f, "fn agent() {}\n");
    assert_eq!(t.text(), "fn agent() {}\n");
    assert!(!t.e.win.unsaved());
    assert!(t.snap().status.contains("changed on disk"));

    t.keys(&["\"// ", "ctrl+z", "\"/"]);
    t.others(&f, "fn again() {}\n");
    assert_eq!(t.text(), "/fn agent() {}\n", "unsaved text is not touched");
    t.keys(&["ctrl+s"]);
    assert_eq!(t.label(), "Changed on disk by something else");
    assert_eq!(read(&f), "fn again() {}\n");
    t.keys(&["esc", "ctrl+s", "enter"]);
    assert_eq!(read(&f), "/fn agent() {}\n");

    t.keys(&["\"/"]);
    t.others(&f, "theirs\n");
    t.keys(&["ctrl+s", "\"l"]);
    assert_eq!((t.text().as_str(), t.e.win.unsaved()), ("theirs\n", false));

    // Deleted: the text is all there is, and saving writes it again.
    std::fs::remove_file(&f).unwrap();
    t.e.event(&mut t.sh, ShellEvent::Wake);
    assert!(t.e.win.unsaved());
    t.keys(&["ctrl+s"]);
    assert_eq!(read(&f), "theirs\n");
}

#[test]
fn unsaved_text_survives_the_end_of_the_process() {
    let mut t = T::new();
    let f = t.file("work/a.txt", "old");
    t.open(&f);
    t.keys(&["\"new "]);
    t.e.win.poll(u64::MAX);
    let dir = t.dir.path().join("state/edit/unsaved");
    let kept: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(kept.len(), 1);
    // The process is gone: pids end well below this one.
    let name = kept[0].file_name().unwrap().to_str().unwrap().to_string();
    let (hash, _) = name.split_once('-').unwrap();
    std::fs::rename(&kept[0], dir.join(format!("{hash}-4000000000.json"))).unwrap();

    t.e = T::edit(t.dir.path(), &t.sh);
    t.open(&f);
    assert_eq!(t.label(), "Unsaved text, just now");
    assert_eq!(t.text(), "old");
    t.keys(&["enter"]);
    assert_eq!((t.text().as_str(), t.e.win.unsaved()), ("new old", true));
    t.keys(&["ctrl+s"]);
    assert_eq!(read(&f), "new old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn open_lists_files_and_uses_an_untouched_window() {
    let mut t = T::new();
    let f = t.file("home/Documents/plan.md", "# Plan\n");
    t.keys(&["ctrl+o", "\"~/Doc", "tab"]);
    assert_eq!(t.snap().prompt.unwrap().1, "~/Documents/");
    assert_eq!(t.snap().switcher.unwrap().titles, ["plan.md"]);
    t.keys(&["enter"]);
    assert_eq!((t.e.win.path(), t.text().as_str()), (Some(&*f), "# Plan\n"));
    // Now it is a recent file, but not offered in its own window.
    t.keys(&["ctrl+o"]);
    assert_eq!(t.snap().switcher, None);
    t.keys(&["esc"]);
    assert_eq!(t.text(), "# Plan\n");
    // A window with a file stays: the other one gets its own.
    let g = t.file("home/Documents/b.md", "b");
    let k = |k: &str| match key(k) {
        ShellEvent::Key(k) => ShellEvent::Key(k),
        e => e,
    };
    t.keys(&["ctrl+o", "\"b.md"]);
    assert_eq!(t.e.win.event(&k("enter"), 0), vec![Action::Window(Some(g))]);
}

#[test]
fn find_and_replace() {
    let mut t = T::new();
    let f = t.file("work/a.rs", "let a = 1;\nlet b = a;\nlet c = a;\n");
    t.open(&f);
    t.keys(&["ctrl+h", "\"let", "enter", "tab", "\"const"]);
    let find = t.snap().find.unwrap();
    assert_eq!(
        (find.counter.as_str(), find.replace.as_deref()),
        ("2/3", Some("const"))
    );
    t.keys(&["enter"]);
    assert_eq!(t.text(), "let a = 1;\nconst b = a;\nlet c = a;\n");
    t.keys(&["ctrl+enter"]);
    assert_eq!(t.text(), "const a = 1;\nconst b = a;\nconst c = a;\n");
    assert_eq!(t.snap().status, "2 replaced");
    t.keys(&["ctrl+z", "esc"]);
    assert_eq!(t.text(), "let a = 1;\nconst b = a;\nlet c = a;\n");
    assert_eq!(t.snap().find, None);
    // The replacement field is gone with the bar.
    t.keys(&["ctrl+f"]);
    assert_eq!(t.snap().find.unwrap().replace, None);
}

#[test]
fn code_has_numbers_colours_and_line_keys() {
    let mut t = T::new();
    let f = t.file("work/a.rs", "fn a() {\n\tb();\n}\n");
    t.open(&f);
    let s = t.snap();
    assert_eq!(s.numbers, ["1", "2", "3", "4"]);
    assert!(s.pos.starts_with("Rust · Ln 1, Col 1"), "{}", s.pos);
    let doc = t.e.doc.document();
    assert!(doc.dom().query("#rows .t.tk").is_some());
    t.keys(&["down", "ctrl+/", "ctrl+shift+d", "alt+up", "alt+up"]);
    assert_eq!(t.text(), "\t// b();\nfn a() {\n\t// b();\n}\n");
    t.keys(&["ctrl+g", "\"4", "enter", "ctrl+shift+k"]);
    assert_eq!(t.text(), "\t// b();\nfn a() {\n\t// b();\n");
    // Every command has a key that does something, and runs from the list.
    t.keys(&["ctrl+k", "\"dupl"]);
    assert_eq!(t.snap().switcher.unwrap().titles, ["Duplicate lines"]);
    t.keys(&["enter"]);
    assert_eq!(t.text().lines().count(), 4, "{:?}", t.text());
}

#[test]
fn zoom_is_kept_and_moves_the_pointer() {
    let mut t = T::new();
    let f = t.file("work/a.txt", &"word ".repeat(400));
    t.open(&f);
    let before = t.e.doc.text_area();
    for _ in 0..5 {
        t.keys(&["ctrl++"]);
    }
    assert_eq!(t.e.zoom(Surface::Toplevel), 1.5);
    let after = t.e.doc.text_area();
    assert!(
        after.0 < before.0 && after.1 < before.1,
        "{before:?} {after:?}"
    );
    // A click on what is drawn at row 2, cell 3.
    let (x, y, w, h) = t.e.doc.cell_rect(2, 3);
    let at = |v: f32| v * 1.5;
    t.send(ShellEvent::Pointer {
        x: at(x + w * 0.3),
        y: at(y + h / 2.0),
        pressed: Some(true),
    });
    let row = t.snap().rows.iter().position(|r| r.caret == Some(3));
    assert_eq!(row, Some(2));
    assert_eq!(T::edit(t.dir.path(), &t.sh).win.zoom, 1.5);
}

#[test]
fn large_and_foreign_files() {
    let mut t = T::new();
    let line = "0123456789 0123456789 0123456789 0123456789\n";
    let f = t.file("work/big.log", &line.repeat((2 << 20) / line.len()));
    t.open(&f);
    t.keys(&["ctrl+end", "\"end", "ctrl+s"]);
    assert!(read(&f).ends_with("end"));
    std::fs::write(&f, b"\xff\xfe").unwrap();
    let e = t.e.win.open(&f, None).unwrap_err();
    assert!(e.contains("not UTF-8"), "{e}");
}
