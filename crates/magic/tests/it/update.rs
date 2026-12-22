//! `magic update` against a std-only fake release server (never GitHub).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;

use sha2::{Digest, Sha256};

const V: &str = env!("CARGO_PKG_VERSION");

fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut b = tar::Builder::new(gz);
    for (n, d) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(d.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        b.append_data(&mut h, format!("magic-{V}-x/{n}"), *d)
            .unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

/// Answers `/latest` with the current version and any `*.tar.gz` / `*.sha256` with `archive`.
fn serve(archive: Vec<u8>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let sum = format!("{:x}  a.tar.gz\n", Sha256::digest(&archive));
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = head
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let body: Vec<u8> = if path.ends_with("/latest") {
                format!("{{\"tag_name\":\"v{V}\"}}").into_bytes()
            } else if path.ends_with(".sha256") {
                sum.clone().into_bytes()
            } else if path.ends_with(".tar.gz") {
                archive.clone()
            } else {
                Vec::new()
            };
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(&body);
        }
    });
    url
}

fn run_update(dir: &std::path::Path, url: &str) -> std::process::Output {
    Command::new(dir.join("magic"))
        .args(["update", "--yes"])
        .env("MAGIC_API_URL", format!("{url}/latest"))
        .env("MAGIC_DOWNLOAD_BASE", format!("{url}/dl"))
        .env_remove("HTTPS_PROXY")
        .env_remove("HTTP_PROXY")
        .env_remove("https_proxy")
        .env_remove("http_proxy")
        .env_remove("ALL_PROXY")
        .output()
        .unwrap()
}

fn install_copy() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_magic"), d.path().join("magic")).unwrap();
    d
}

#[test]
fn up_to_date_without_palette_installs_it() {
    let d = install_copy();
    let url = serve(targz(&[("magic", b"MAGIC"), ("magic-palette", b"PAL")]));
    let o = run_update(d.path(), &url);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert_eq!(
        std::fs::read(d.path().join("magic-palette")).unwrap(),
        b"PAL"
    );
    assert_eq!(std::fs::read(d.path().join("magic")).unwrap(), b"MAGIC");
    assert!(err.contains("updated magic-palette"), "{err}");
}

#[test]
fn up_to_date_with_palette_does_nothing() {
    let d = install_copy();
    std::fs::write(d.path().join("magic-palette"), b"OLD").unwrap();
    let url = serve(targz(&[("magic", b"MAGIC"), ("magic-palette", b"PAL")]));
    let o = run_update(d.path(), &url);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(err.contains("up to date"), "{err}");
    assert_eq!(
        std::fs::read(d.path().join("magic-palette")).unwrap(),
        b"OLD"
    );
}

#[test]
fn update_links_with_the_new_binary() {
    // The old process knows only its own alias list, so the new binary must make the links.
    let d = install_copy();
    let new = b"#!/bin/sh\n[ \"$1 $2\" = \"update --link\" ] && touch \"$(dirname \"$0\")/linked-by-new\"\n";
    let url = serve(targz(&[("magic", new), ("magic-palette", b"PAL")]));
    let o = run_update(d.path(), &url);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(d.path().join("linked-by-new").exists(), "{err}");
}

#[test]
fn link_flag_creates_every_alias() {
    let d = install_copy();
    let o = Command::new(d.path().join("magic"))
        .args(["update", "--link"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    for a in ["ee", "shot", "cg", "vv"] {
        assert!(d.path().join(a).exists(), "{a}: {err}");
    }
    assert!(err.contains("cg"), "{err}");
}
