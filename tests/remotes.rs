//! リモートの追加・変更・削除を、この PC の中だけのリモートで確かめる。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ferroline::git::Repo;
use ferroline::git::remote::RemoteRemoval;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output();
    let out = out.unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// 空白と日本語を含むフォルダに、main をプッシュ済みのリポジトリを作る。
fn setup() -> (tempfile::TempDir, Repo, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("予約 サイト");
    let there = root.path().join("置き場 1.git");
    fs::create_dir(&dir).unwrap();
    git(
        root.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            there.to_str().unwrap(),
        ],
    );
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "Tester"]);
    git(&dir, &["config", "user.email", "tester@example.invalid"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let repo = Repo::open(&dir).unwrap();
    repo.add_remote("origin", there.to_str().unwrap()).unwrap();
    git(&dir, &["push", "-q", "-u", "origin", "main"]);
    (root, repo, there)
}

#[test]
fn add_rename_and_remove() {
    let (_root, repo, there) = setup();
    let dir = repo.root().to_path_buf();
    repo.fetch_remote("origin", true).unwrap();
    git(&dir, &["branch", "機能/予約", "--track", "origin/main"]);
    git(&dir, &["branch", "手元だけ"]);
    // 消したブランチの設定が残っていても、数えない
    git(&dir, &["config", "branch.old.remote", "origin"]);
    // 似た名前のリモートのブランチは数えない
    git(&dir, &["update-ref", "refs/remotes/origin2/main", "HEAD"]);

    let lost = RemoteRemoval {
        tracking: 1,
        branches: vec!["main".into(), "機能/予約".into()],
    };
    assert_eq!(repo.remote_removal("origin").unwrap(), lost);

    repo.edit_remote("origin", "本番/A", Some(there.to_str().unwrap()))
        .unwrap();
    assert_eq!(repo.remotes().unwrap(), ["本番/A"]);
    assert_eq!(repo.remote_removal("本番/A").unwrap(), lost);
    assert_eq!(repo.remote_removal("origin").unwrap().tracking, 0);

    let head = git(&dir, &["rev-parse", "HEAD"]);
    repo.remove_remote("本番/A").unwrap();
    assert!(repo.remotes().unwrap().is_empty());
    // 手元のブランチと、リモートのリポジトリは残る
    for branch in ["main", "機能/予約", "手元だけ"] {
        assert_eq!(git(&dir, &["rev-parse", branch]), head);
    }
    assert_eq!(git(&there, &["rev-parse", "main"]), head);
    let refs = repo.refs().unwrap();
    assert!(refs.labels.iter().all(|l| l.upstream.is_none()));
}

#[test]
fn errors_never_show_passwords() {
    let (_root, repo, _) = setup();
    // 誰も待っていないポートなので、すぐに失敗する。この PC の外には出ない
    let url = "http://me:s3cret@127.0.0.1:9/a.git";
    repo.add_remote("secret", url).unwrap();
    let dir = repo.root().to_path_buf();
    git(&dir, &["config", "credential.helper", ""]);
    let errors = [
        repo.fetch_remote("secret", true).unwrap_err(),
        repo.fetch(true).unwrap_err(),
        repo.edit_remote("none", "none", Some(url)).unwrap_err(),
        repo.add_remote("secret", url).unwrap_err(),
    ];
    for e in errors {
        let shown = format!("{e} {e:?}");
        assert!(!shown.contains("s3cret"), "{shown}");
    }
    // 設定した URL そのものは変えない
    assert_eq!(repo.remote_url("secret").unwrap().as_deref(), Some(url));
}

#[test]
fn mirror_remotes_are_not_fetched() {
    let (_root, repo, _) = setup();
    let dir = repo.root().to_path_buf();
    git(
        &dir,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/heads/*",
        ],
    );
    let e = repo.fetch_remote("origin", true).unwrap_err();
    assert!(e.message.contains("直接書き換える"), "{e}");
}
