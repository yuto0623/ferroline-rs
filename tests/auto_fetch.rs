//! 裏で動かすフェッチを、この PC の中だけのリモートで確かめる。

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ferroline::git::Repo;
use ferroline::git::watched::QuietFetch;

const LIMIT: Duration = Duration::from_secs(30);

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output();
    let out = out.unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn new_repo(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "Tester"]);
    git(&dir, &["config", "user.email", "tester@example.invalid"]);
    dir
}

fn commit(dir: &Path, subject: &str) {
    git(dir, &["commit", "-q", "--allow-empty", "-m", subject]);
}

#[test]
fn only_remote_branches_move() {
    let root = tempfile::tempdir().unwrap();
    let there = new_repo(root.path(), "置き場 1");
    commit(&there, "base");
    let dir = new_repo(root.path(), "手元 1");
    git(&dir, &["remote", "add", "origin", there.to_str().unwrap()]);
    git(&dir, &["pull", "-q", "origin", "main"]);
    git(&dir, &["fetch", "-q", "origin"]);
    let repo = Repo::open(&dir).unwrap();
    let go = |repo: &Repo| repo.fetch_quietly("origin", &AtomicBool::new(false), LIMIT);
    let fetch_head = fs::read(dir.join(".git/FETCH_HEAD")).unwrap();
    let head = git(&dir, &["rev-parse", "HEAD"]);

    assert_eq!(go(&repo).unwrap(), QuietFetch::Unchanged);
    commit(&there, "新しい変更");
    assert_eq!(go(&repo).unwrap(), QuietFetch::Changed);
    assert_eq!(
        git(&dir, &["log", "-1", "--format=%s", "origin/main"]),
        "新しい変更"
    );
    assert_eq!(git(&dir, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(dir.join(".git/FETCH_HEAD")).unwrap(), fetch_head);

    // 手元のブランチに直接書き込む設定では、何もしない
    commit(&there, "もう 1 つ");
    git(
        &dir,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/heads/*",
        ],
    );
    assert!(go(&repo).is_err());
    assert_eq!(git(&dir, &["rev-parse", "main"]), head);
}

#[test]
fn excluded_remotes_are_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let dir = new_repo(root.path(), "a");
    for name in ["origin", "本番", "old.one", "x"] {
        git(&dir, &["remote", "add", name, "../none"]);
    }
    git(&dir, &["config", "remote.old.one.skipFetchAll", "true"]);
    git(&dir, &["config", "remote.x.skipDefaultUpdate", "yes"]);
    git(&dir, &["config", "remote.本番.skipFetchAll", "false"]);
    let repo = Repo::open(&dir).unwrap();
    assert_eq!(repo.auto_fetch_remotes().unwrap(), ["origin", "本番"]);
}

/// ログインを求めるサーバー。求めた回数だけ答える。
fn login_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(n @ 1..) => request.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\n\
                  Content-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    port
}

#[test]
fn never_asks_for_a_login() {
    let root = tempfile::tempdir().unwrap();
    let dir = new_repo(root.path(), "a");
    let mark = root.path().join("asked");
    // 呼ばれたら印を残すログインの窓
    let ask = root.path().join("ask.sh");
    let line = format!("#!/bin/sh\necho x >> '{}'\necho x\n", mark.display());
    fs::write(&ask, line.replace('\\', "/")).unwrap();
    let ask = ask.to_str().unwrap().replace('\\', "/");
    git(&dir, &["config", "core.askPass", &format!("sh '{ask}'")]);
    git(&dir, &["config", "credential.helper", ""]);
    let url = format!("http://127.0.0.1:{}/a.git", login_server());
    git(&dir, &["remote", "add", "origin", &url]);
    let repo = Repo::open(&dir).unwrap();
    let e = repo.fetch_quietly("origin", &AtomicBool::new(false), LIMIT);
    let e = e.unwrap_err();
    assert!(e.message.contains("fatal:"), "{e}");
    assert!(!mark.exists(), "ログインを求めた");
}

#[test]
fn a_stuck_fetch_can_be_stopped() {
    // つながるが、何も答えないサーバー
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = tempfile::tempdir().unwrap();
    let dir = new_repo(root.path(), "a");
    let url = format!("http://127.0.0.1:{port}/a.git");
    git(&dir, &["remote", "add", "origin", &url]);
    let repo = Repo::open(&dir).unwrap();

    let started = Instant::now();
    let e = repo.fetch_quietly(
        "origin",
        &AtomicBool::new(false),
        Duration::from_millis(500),
    );
    assert!(e.unwrap_err().message.contains("時間がかかりすぎた"));

    // 混んでいると、つなぐ前に打ち切られることもある。前の接続を数に入れない
    listener.set_nonblocking(true).unwrap();
    while listener.accept().is_ok() {}
    listener.set_nonblocking(false).unwrap();

    let cancel = AtomicBool::new(false);
    let ended = std::thread::scope(|s| {
        let fetch = s.spawn(|| repo.fetch_quietly("origin", &cancel, LIMIT));
        // つないできたのを見てから止める
        let _came = listener.accept().unwrap();
        cancel.store(true, Ordering::Relaxed);
        fetch.join().unwrap()
    });
    assert_eq!(ended.unwrap(), QuietFetch::Stopped);
    assert!(started.elapsed() < Duration::from_secs(20), "止まらない");
    // やりかけの印が残っていない
    let left = fs::read_dir(dir.join(".git")).unwrap();
    let names = left.map(|e| e.unwrap().file_name().into_string().unwrap());
    assert!(names.into_iter().all(|n| !n.ends_with(".lock")));
}
