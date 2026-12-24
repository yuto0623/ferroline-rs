//! クローンと新規作成を、この PC の中だけのリモートで確かめる。

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use ferroline::git::create::{self, CloneRequest, Cloned, Place, Stage};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output();
    let out = out.unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// 空白と日本語を含む場所に、ファイルが 1 つあるリポジトリを作る。
fn origin(root: &Path) -> PathBuf {
    let dir = root.join("元の 場所");
    fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "Tester"]);
    git(&dir, &["config", "user.email", "tester@example.invalid"]);
    fs::write(dir.join("メモ.txt"), "hello\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    dir
}

fn request(url: &str, parent: &Path, name: &str) -> CloneRequest {
    CloneRequest {
        url: url.into(),
        parent: parent.into(),
        name: name.into(),
        submodules: false,
    }
}

fn run(r: &CloneRequest) -> Result<Cloned, create::CloneError> {
    create::clone(r, &AtomicBool::new(false), |_| {})
}

#[test]
fn clone_into_a_new_folder() {
    let root = tempfile::tempdir().unwrap();
    let from = origin(root.path());
    let place = root.path().join("置き 場");
    fs::create_dir(&place).unwrap();
    let file = format!("file:///{}", from.to_str().unwrap().replace('\\', "/"));
    // `-` で始まるフォルダの名前も、オプションとして読まれない
    for (url, name) in [
        (from.to_str().unwrap(), "予約 サイト"),
        (file.as_str(), "--bare"),
    ] {
        let mut stages = Vec::new();
        let r = request(url, &place, name);
        let done = create::clone(&r, &AtomicBool::new(false), |p| stages.push(p.stage));
        let Ok(Cloned::Done(at)) = done else {
            panic!("{done:?}")
        };
        assert_eq!(at, place.join(name));
        assert!(at.join("メモ.txt").is_file());
        assert_eq!(git(&at, &["log", "-1", "--format=%s"]), "base");
    }
}

#[test]
fn existing_folders_are_never_touched() {
    let root = tempfile::tempdir().unwrap();
    let from = origin(root.path());
    let mine = root.path().join("大事");
    fs::create_dir(&mine).unwrap();
    // 中身があっても、空でも、ファイルでも断る
    for body in [Some("x"), None] {
        if let Some(body) = body {
            fs::write(mine.join("a.txt"), body).unwrap();
        } else {
            fs::remove_file(mine.join("a.txt")).unwrap();
        }
        let e = run(&request(from.to_str().unwrap(), root.path(), "大事")).unwrap_err();
        assert!(e.error.message.contains("すでにあります"), "{:?}", e.error);
        assert!(e.left.is_none());
        assert_eq!(mine.join("a.txt").exists(), body.is_some());
        assert!(mine.is_dir() && !mine.join(".git").exists());
    }
    fs::write(root.path().join("file"), "x").unwrap();
    assert!(run(&request(from.to_str().unwrap(), root.path(), "file")).is_err());
    assert_eq!(fs::read(root.path().join("file")).unwrap(), b"x");
}

#[test]
fn a_failed_clone_leaves_nothing_behind() {
    let root = tempfile::tempdir().unwrap();
    let neighbor = root.path().join("となり");
    fs::create_dir(&neighbor).unwrap();
    let none = root.path().join("ない.git").display().to_string();
    let e = run(&request(&none, root.path(), "a")).unwrap_err();
    assert!(e.error.message.contains("fatal:"), "{:?}", e.error);
    assert!(e.left.is_none());
    assert!(!root.path().join("a").exists());
    assert!(neighbor.is_dir());

    let secret = "http://me:s3cret@127.0.0.1:9/a.git";
    let e = run(&request(secret, root.path(), "a")).unwrap_err();
    let shown = format!("{:?}", e.error);
    assert!(!shown.contains("s3cret"), "{shown}");
}

#[test]
fn cancelling_removes_only_the_new_folder() {
    // つながるが、何も答えないサーバー
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = tempfile::tempdir().unwrap();
    let neighbor = root.path().join("となり");
    fs::create_dir(&neighbor).unwrap();
    fs::write(neighbor.join("a"), "x").unwrap();
    let r = request(
        &format!("http://127.0.0.1:{port}/a.git"),
        root.path(),
        "新 規",
    );
    let cancel = AtomicBool::new(false);
    let end = std::thread::scope(|s| {
        let clone = s.spawn(|| create::clone(&r, &cancel, |_| {}));
        let _held = listener.accept().unwrap();
        assert!(r.target().exists());
        cancel.store(true, Ordering::Relaxed);
        clone.join().unwrap()
    });
    assert!(
        matches!(end, Ok(Cloned::Cancelled { left: None })),
        "{end:?}"
    );
    assert!(!r.target().exists(), "途中のフォルダが残った");
    assert!(neighbor.join("a").exists());
}

/// 受け取り終えたファイル（git が読み取り専用にする）も、やめたら片づける。
#[test]
fn cancelling_after_the_download_leaves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let from = origin(root.path());
    let mut r = request(from.to_str().unwrap(), root.path(), "b");
    r.submodules = true;
    let cancel = AtomicBool::new(false);
    let mut packed = false;
    let end = create::clone(&r, &cancel, |p| {
        if p.stage == Stage::Submodules {
            packed = r.target().join(".git/objects").is_dir();
            cancel.store(true, Ordering::Relaxed);
        }
    });
    assert!(packed);
    assert!(
        matches!(end, Ok(Cloned::Cancelled { left: None })),
        "{end:?}"
    );
    assert!(!r.target().exists(), "途中のフォルダが残った");
}

#[test]
fn missing_submodules_keep_the_clone() {
    let root = tempfile::tempdir().unwrap();
    let from = origin(root.path());
    let head = git(&from, &["rev-parse", "HEAD"]);
    let entry = format!("160000,{head},lib");
    git(&from, &["update-index", "--add", "--cacheinfo", &entry]);
    let gone = root.path().join("ない").display().to_string();
    git(
        &from,
        &["config", "-f", ".gitmodules", "submodule.lib.path", "lib"],
    );
    git(
        &from,
        &["config", "-f", ".gitmodules", "submodule.lib.url", &gone],
    );
    git(&from, &["add", ".gitmodules"]);
    git(&from, &["commit", "-q", "-m", "sub"]);
    let mut r = request(from.to_str().unwrap(), root.path(), "b");
    assert!(matches!(run(&r), Ok(Cloned::Done(_))));
    r.name = "c".into();
    r.submodules = true;
    let end = run(&r);
    assert!(matches!(end, Ok(Cloned::Partial(..))), "{end:?}");
    assert!(root.path().join("c/メモ.txt").is_file());
}

#[test]
fn init_keeps_existing_files() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("献立 表");
    create::init(&dir, "main").unwrap();
    assert_eq!(git(&dir, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    // もう一度は作らない
    assert!(create::init(&dir, "other").is_err());
    assert_eq!(git(&dir, &["symbolic-ref", "HEAD"]), "refs/heads/main");

    let old = root.path().join("前からある");
    fs::create_dir_all(old.join("中")).unwrap();
    fs::write(old.join("a.txt"), "a").unwrap();
    fs::write(old.join("中/b.txt"), "b").unwrap();
    let folder = |files| Place::Folder {
        files,
        inside: None,
    };
    assert_eq!(create::look_at(&old, 10), folder(2));
    assert_eq!(create::look_at(&old, 1), folder(1));
    // 使えないブランチ名では失敗し、作ったものだけを片づける
    assert!(create::init(&old, "a..b").is_err());
    assert!(!old.join(".git").exists());
    create::init(&old, "機能/初め").unwrap();
    assert_eq!(fs::read(old.join("a.txt")).unwrap(), b"a");
    assert_eq!(fs::read(old.join("中/b.txt")).unwrap(), b"b");
    assert_eq!(create::look_at(&old, 10), Place::Repository);
    let inside = create::look_at(&old.join("中/新"), 10);
    let outer = Some(old.clone());
    assert_eq!(inside, Place::New { inside: outer });
    assert_eq!(create::look_at(&old.join("a.txt"), 10), Place::File);

    let bad = root.path().join("新しい");
    assert!(create::init(&bad, "a..b").is_err());
    assert!(!bad.exists());
    // 親のないところには作らない
    assert!(create::init(&root.path().join("x/y"), "main").is_err());
    assert!(!root.path().join("x").exists());
}
