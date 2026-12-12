//! `kh skills` tests. Owner: C2.

use crate::harness::Kh;

#[test]
fn install_writes_the_kh_skill_to_both_agent_folders() {
    let kh = Kh::bare();
    let home = kh.home.path().to_path_buf();
    let o = kh.run(&["skills", "install"]).ok().json();
    assert_eq!(o["action"], "skills.install");
    for dir in [".claude", ".agents"] {
        let f = std::fs::read_to_string(home.join(dir).join("skills/kh/SKILL.md")).unwrap();
        assert!(f.starts_with("---\nname: kh\n"), "{f}");
        assert!(f.contains("kb setup"));
    }
}

#[test]
fn install_target_and_never_overwrites_without_force_is_not_needed_it_is_idempotent() {
    let kh = Kh::bare();
    let out = kh.home.path().join("out");
    let o = kh
        .run(&["skills", "install", "--target", out.to_str().unwrap()])
        .ok()
        .json();
    assert_eq!(o["paths"].as_array().unwrap().len(), 1);
    assert!(out.join("kh/SKILL.md").is_file());
    kh.run(&["skills", "install", "--target", out.to_str().unwrap()])
        .ok();
}

#[test]
fn dry_run_writes_nothing_and_show_prints_the_skill() {
    let kh = Kh::bare();
    kh.run(&["--dry-run", "skills", "install"]).ok();
    assert!(!kh.home.path().join(".claude").exists());
    let s = kh.run(&["skills", "show"]).ok().json();
    assert!(s["content"].as_str().unwrap().contains("name: kh"));
}
