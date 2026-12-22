use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Focus};

fn app(dir: &tempfile::TempDir, path: &str) -> App {
    let mut a = App::new(&dir.path().join(path)).unwrap();
    a.draw(&mut Terminal::new(TestBackend::new(80, 12)).unwrap().get_frame());
    a
}

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(
        d.path().join("src/main.rs"),
        "fn main() {\n\tlet x = 1;\n}\n",
    )
    .unwrap();
    fs::write(d.path().join("README.md"), "hello\n").unwrap();
    d
}

fn key(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}
fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}
fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}

fn screen(a: &mut App) -> String {
    let mut t = Terminal::new(TestBackend::new(80, 12)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..12)
        .map(|y| {
            (0..80)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn dir_shows_tree_rows() {
    let d = fixture();
    let mut a = app(&d, ".");
    let s = screen(&mut a);
    assert!(s.contains("▸ src"), "{s}");
    assert!(s.contains("README.md"), "{s}");
    assert!(s.contains("TREE"), "{s}");
}

#[test]
fn j_l_expands_and_enter_opens_file() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, 'l'); // expand src (first row)
    assert!(screen(&mut a).contains("main.rs"));
    key(&mut a, 'j');
    code(&mut a, KeyCode::Enter);
    assert_eq!(a.focus, Focus::Editor);
    let s = screen(&mut a);
    assert!(s.contains("  1  fn main() {"), "{s}");
    assert!(s.contains("  3  }"), "{s}");
    assert!(s.contains("src/main.rs"), "{s}");
}

#[test]
fn tab_switches_focus_and_space_e_hides_tree() {
    let d = fixture();
    let mut a = app(&d, "src/main.rs");
    assert_eq!(a.focus, Focus::Editor);
    code(&mut a, KeyCode::Tab);
    assert_eq!(a.focus, Focus::Tree);
    key(&mut a, ' ');
    key(&mut a, 'e');
    assert!(!a.tree_visible);
    assert_eq!(a.focus, Focus::Editor);
    assert!(!screen(&mut a).contains("README.md"));
}

#[test]
fn h_goes_to_parent_and_collapses() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, 'l');
    key(&mut a, 'j');
    assert_eq!(a.tree.rows().len(), 3);
    key(&mut a, 'h'); // file -> parent dir
    key(&mut a, 'h'); // collapse
    assert_eq!(a.tree.rows().len(), 2, "collapsed");
}

#[test]
fn ctrl_s_saves_edit() {
    let d = fixture();
    let mut a = app(&d, "README.md");
    a.current_mut()
        .unwrap()
        .editor
        .command(palette_edit::Cmd::Insert("X".into()), 0);
    assert!(screen(&mut a).contains("●"));
    ctrl(&mut a, 's');
    assert_eq!(
        fs::read_to_string(d.path().join("README.md")).unwrap(),
        "Xhello\n"
    );
    assert!(!screen(&mut a).contains("●"));
}

#[test]
fn quit_guard_needs_second_press() {
    let d = fixture();
    let mut a = app(&d, "README.md");
    a.current_mut()
        .unwrap()
        .editor
        .command(palette_edit::Cmd::Insert("X".into()), 0);
    ctrl(&mut a, 'q');
    assert!(!a.quit);
    assert!(screen(&mut a).contains("unsaved changes"));
    ctrl(&mut a, 'q');
    assert!(a.quit);
}

#[test]
fn q_quits_clean_tree() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, 'q');
    assert!(a.quit);
}

#[test]
fn binary_file_is_read_only() {
    let d = fixture();
    fs::write(d.path().join("b.bin"), [0u8, 1, 2]).unwrap();
    let mut a = app(&d, "b.bin");
    assert!(a.current().unwrap().read_only);
    ctrl(&mut a, 's');
    assert_eq!(fs::read(d.path().join("b.bin")).unwrap(), [0u8, 1, 2]);
    assert!(screen(&mut a).contains("[binary file]"));
}

#[test]
fn opening_a_file_roots_at_the_repo_and_reveals_it() {
    // `.git` as a directory, then as a file (worktree, submodule).
    for git_dir in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        if git_dir {
            std::fs::create_dir(root.join(".git")).unwrap();
        } else {
            std::fs::write(root.join(".git"), "gitdir: nowhere\n").unwrap();
        }
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        for i in 0..30 {
            std::fs::write(root.join(format!("a/b/f{i:02}")), "").unwrap();
        }
        let file = root.join("a/b/f29");
        let mut a = vv::app::App::new(&file).unwrap();
        assert_eq!(a.root, root);
        assert_eq!(a.tree.rows()[a.tree_sel].path, file);
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 12)).unwrap();
        t.draw(|f| a.draw(f)).unwrap();
        let screen: String = t
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(!screen.contains("f00") && screen.matches("f29").count() > 1);
        // A directory is opened as given.
        assert_eq!(
            vv::app::App::new(&root.join("a")).unwrap().root,
            root.join("a")
        );
    }
}

#[test]
fn file_under_a_hidden_dir_or_outside_a_repo() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    std::fs::create_dir(root.join(".h")).unwrap();
    std::fs::write(root.join(".h/x"), "").unwrap();
    let a = vv::app::App::new(&root.join(".h/x")).unwrap();
    assert_eq!(a.root, root.join(".h"));
    std::fs::create_dir(root.join(".git")).unwrap();
    let a = vv::app::App::new(&root.join(".h/x")).unwrap();
    assert_eq!((a.root.as_path(), a.bufs.len()), (root.as_path(), 1));
}
