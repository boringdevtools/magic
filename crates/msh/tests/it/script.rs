use std::process::Command;

fn msh(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_msh"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn version_and_help_exit_zero() {
    let o = msh(&["--version"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("msh "));
    let o = msh(&["-h"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("usage: msh"));
}

#[test]
fn bad_argv_is_usage_error() {
    for args in [&["--nope"][..], &["-c"][..]] {
        let o = msh(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("usage: msh"));
        assert!(o.stdout.is_empty());
    }
}
