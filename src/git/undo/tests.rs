//! 元に戻すと、操作する前とまったく同じになることを、一時リポジトリで確かめる。
//!
//! 途中の各段階で失敗したとき・アプリが落ちたときも、ここで確かめる。

use std::cell::Cell;
use std::fs;
use std::path::Path;

use super::*;
use crate::git::ops::{MergeOptions, PushOptions};

thread_local! {
    /// 止める場所と、落ちた（後始末をしない）ことにするか
    static FAIL: Cell<Option<(&'static str, bool)>> = const { Cell::new(None) };
}

pub(super) fn fail_point(at: &str) -> GitResult<()> {
    match FAIL.get() {
        Some((want, _)) if want == at => {
            // やり直しでは止めない。落ちたことの印は `crashed` が読むまで残す
            let crash = FAIL.get().is_some_and(|f| f.1);
            FAIL.set(crash.then_some(("", true)));
            Err(GitError {
                command: "test".into(),
                message: format!("止めた: {at}"),
            })
        }
        _ => Ok(()),
    }
}

pub(super) fn crashed() -> bool {
    FAIL.take().is_some_and(|f| f.1)
}

pub(in crate::git) fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn write(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// 比べるもの全部: HEAD・参照・ステージ・作業中のファイル（中身も）・スタッシュ・ブランチの設定。
pub(in crate::git) fn everything(dir: &Path) -> String {
    let mut s = fs::read_to_string(dir.join(".git/HEAD")).unwrap();
    // git の起動は遅いので、同時に読む。変わったファイルのステージの内容は status に出る
    let read = |args: &[&str]| {
        let mut cmd = std::process::Command::new("git");
        let out = cmd.current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let refs = [
        "for-each-ref",
        "--format=%(refname) %(objectname) %(upstream)",
        "refs/heads",
        "refs/tags",
    ];
    let status = [
        "-c",
        "core.quotepath=false",
        "status",
        "--porcelain=v2",
        "--untracked-files=all",
        "--ignored",
    ];
    s += &std::thread::scope(|t| {
        let refs = t.spawn(|| read(&refs));
        let status = read(&status);
        format!("{}== status\n{status}== files\n", refs.join().unwrap())
    });
    // スタッシュは、内容（ハッシュ）と説明を順番どおりに
    let stash = fs::read_to_string(dir.join(".git/logs/refs/stash")).unwrap_or_default();
    for l in stash.lines() {
        let (head, message) = l.split_once('\t').unwrap();
        s += &format!("stash {} {message}\n", head.split(' ').nth(1).unwrap());
    }
    // ブランチの設定。並び順は問わない
    let config = fs::read_to_string(dir.join(".git/config")).unwrap();
    let mut section = "";
    let mut branches: Vec<String> = Vec::new();
    for l in config.lines().map(str::trim) {
        if l.starts_with('[') {
            section = l;
        } else if section.starts_with("[branch") {
            branches.push(format!("{section} {l}\n"));
        }
    }
    branches.sort();
    s += &branches.concat();
    fn walk(root: &Path, dir: &Path, s: &mut String) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            if path.ends_with(".git") {
                continue;
            }
            let name = path.strip_prefix(root).unwrap().display().to_string();
            if path.is_dir() {
                *s += &format!("dir {name}\n");
                walk(root, &path, s);
            } else {
                *s += &format!("file {name} {:?}\n", fs::read(&path).unwrap());
            }
        }
    }
    walk(dir, dir, &mut s);
    s
}

/// main と、main から分かれた feature があるリポジトリ。
/// 手元には、どの操作も触らないファイルの変更（未ステージ・未追跡・無視）を残しておく。
fn repo() -> (tempfile::TempDir, Repo) {
    // 1 度だけ作り、あとは写す
    static MADE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let made = MADE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        fill(dir.path());
        dir
    });
    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap().flatten() {
            let (from, to) = (e.path(), to.join(e.file_name()));
            match from.is_dir() {
                true => copy(&from, &to),
                false => drop(fs::copy(from, to).unwrap()),
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    copy(made.path(), dir.path());
    let repo = Repo::open(dir.path()).unwrap();
    (dir, repo)
}

fn fill(p: &Path) {
    git(p, &["init", "-q", "--template=", "-b", "main"]);
    for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "tester@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(p, &["config", k, v]);
    }
    write(p, "a.txt", "1\n2\n3\n");
    write(p, "b.txt", "b\n");
    write(p, "keep.txt", "keep\n");
    write(p, "予約/一覧.txt", "一覧\n");
    write(p, ".gitignore", "*.log\n");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "base"]);
    git(p, &["branch", "feature"]);
    write(p, "a.txt", "1\n2\n3\nmain\n");
    git(p, &["commit", "-q", "-am", "main 1"]);
    git(p, &["switch", "-q", "feature"]);
    write(p, "b.txt", "b\nfeature\n");
    write(p, "new/深い/f.txt", "新しい\n");
    fs::remove_dir_all(p.join("予約")).unwrap();
    write(p, "予約", "フォルダからファイルへ\n");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "feature 1"]);
    git(p, &["switch", "-q", "main"]);
    write(p, "keep.txt", "keep\n手元の変更\n");
    write(p, "memo.txt", "未追跡\n");
    write(p, "x.log", "無視\n");
}

fn merge_kind() -> Kind {
    Kind::Merge {
        source: "feature".into(),
        target: "main".into(),
        squash: false,
    }
}
fn commit_kind(s: &str) -> Kind {
    Kind::Commit { subject: s.into() }
}
fn rev(p: &Path, r: &str) -> String {
    git(p, &["rev-parse", r]).trim().to_string()
}
fn undo_top(repo: &Repo) -> GitResult<Result<Undone, Refusal>> {
    let id = repo.undo_log().next().expect("戻せる記録がない").id;
    repo.undo(id)
}
fn refusal(repo: &Repo) -> Refusal {
    let id = repo.undo_log().next().expect("戻せる記録がない").id;
    let before = everything(repo.root());
    let plan = repo.undo_plan(id).unwrap().unwrap_err();
    assert_eq!(repo.undo(id).unwrap().unwrap_err(), plan);
    assert_eq!(everything(repo.root()), before, "断ったのに変わった");
    plan
}

/// 操作 → 元に戻す、で完全に同じになることを確かめる。
fn round_trip(
    prepare: impl Fn(&Path),
    kind: impl Fn(&Path) -> Kind,
    op: impl Fn(&Repo) -> GitResult<()>,
) {
    let (dir, repo) = repo();
    let p = dir.path();
    prepare(p);
    let what = kind(p);
    let before = everything(p);
    repo.recorded(what.clone(), &op).unwrap();
    let after = everything(p);
    assert_ne!(before, after, "{what:?}: 操作で何も変わっていない");
    let id = repo.undo_log().next().expect("記録がない").id;
    let plan = repo.undo_plan(id).unwrap();
    assert!(plan.is_ok(), "{what:?}: {plan:?}");
    assert_eq!(everything(p), after, "{what:?}: 調べただけで変わった");

    repo.undo(id).unwrap().unwrap();
    assert_eq!(everything(p), before, "{what:?}: 元に戻したあと");
    assert!(repo.undo_log().records.is_empty());
    // 押さえていたものも残さない
    assert_eq!(git(p, &["for-each-ref", "refs/ferroline"]), "");
    git(p, &["fsck", "--no-dangling"]);
}

/// 途中のどこで失敗しても、戻す前の状態になる。どこで落ちても、開き直して続けるかやめるかを
/// 選べる。段階ごとに別のリポジトリで、同時に確かめる。
fn interrupted(
    points: &'static [&'static str],
    prepare: impl Fn(&Path) + Sync,
    what: Kind,
    op: impl Fn(&Repo) -> GitResult<()> + Sync,
) {
    let check = |at: &'static str| {
        let (dir, repo) = repo();
        let p = dir.path();
        prepare(p);
        let before = everything(p);
        repo.recorded(what.clone(), &op).unwrap();
        let after = everything(p);
        let id = repo.undo_log().next().expect("記録がない").id;
        if at != "done" {
            FAIL.set(Some((at, false)));
            assert!(repo.undo(id).is_err(), "{what:?}: {at} で失敗するはず");
            assert_eq!(everything(p), after, "{what:?}: {at} の失敗のあと");
            assert!(repo.undo_log().interrupted().is_none());
        }
        let crash = || {
            FAIL.set(Some((at, true)));
            assert!(repo.undo(id).is_err());
            FAIL.set(None);
            let repo = Repo::open(p).unwrap();
            assert!(repo.undo_log().interrupted().is_some());
            assert_eq!(repo.undo_plan(id).unwrap(), Err(Refusal::Undoing));
            repo
        };
        assert_eq!(crash().undo_rollback().unwrap(), Settled::Restored);
        assert_eq!(everything(p), after, "{what:?}: {at} で落ちて、やめたあと");
        crash().undo_finish().unwrap().unwrap();
        assert_eq!(everything(p), before, "{what:?}: {at} で落ちて、続けたあと");
    };
    std::thread::scope(|s| {
        for at in points {
            s.spawn(move || check(at));
        }
    });
}

/// feature に、リモートの追跡先を付ける。
fn track_feature(p: &Path) {
    git(p, &["update-ref", "refs/remotes/origin/feature", "feature"]);
    git(
        p,
        &["config", "remote.origin.url", "https://example.invalid/x"],
    );
    git(
        p,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    git(p, &["branch", "-q", "-u", "origin/feature", "feature"]);
}

#[test]
fn interrupted_commit() {
    interrupted(
        &["refs", "done"],
        |p| {
            write(p, "a.txt", "ステージ\n");
            git(p, &["add", "a.txt"]);
            write(p, "a.txt", "ステージ\nさらに\n");
        },
        commit_kind("x"),
        |r| r.commit("x", false),
    );
}

#[test]
fn interrupted_merge_with_switch() {
    interrupted(
        &["start", "files", "refs", "head"],
        |_| {},
        merge_kind(),
        |r| {
            r.checkout_branch("feature")?;
            r.merge("main", MergeOptions::default()).map(drop)
        },
    );
}

#[test]
fn interrupted_new_branch() {
    interrupted(
        &["files", "head", "deleted", "config"],
        |p| {
            track_feature(p);
            git(p, &["branch", "-q", "-D", "feature"]);
            write(p, "staged.txt", "ステージ済み\n");
            git(p, &["add", "staged.txt"]);
        },
        Kind::Checkout {
            to: "feature".into(),
        },
        |r| r.checkout_remote("feature", "origin/feature"),
    );
}

#[test]
fn interrupted_deleted_branch() {
    interrupted(
        &["refs", "config"],
        track_feature,
        Kind::DeleteBranch {
            name: "feature".into(),
        },
        |r| r.delete_branch("feature", true),
    );
}

#[test]
fn interrupted_mixed_reset() {
    interrupted(
        &["files", "done"],
        |p| {
            write(p, "a.txt", "ステージ\n");
            git(p, &["add", "a.txt"]);
        },
        reset_kind(Reset::Mixed),
        |r| r.reset("feature", ResetMode::Mixed),
    );
}

#[test]
fn commit_and_amend() {
    let stage = |p: &Path| {
        write(p, "a.txt", "ステージ\n");
        write(p, "new.txt", "新規\n");
        git(p, &["rm", "-q", "b.txt"]);
        git(p, &["add", "a.txt", "new.txt"]);
        // 同じファイルに、ステージしていない変更も重ねる
        write(p, "a.txt", "ステージ\nさらに\n");
    };
    round_trip(
        stage,
        |_| commit_kind("-x"),
        |r| r.commit("-x から始まる件名\n\n本文 1\n本文 2", false),
    );
    round_trip(
        stage,
        |_| Kind::Amend {
            subject: "直した".into(),
        },
        |r| r.commit("直した", true),
    );
}

#[test]
fn first_commit() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "--template=", "-b", "main"]);
    git(p, &["config", "user.name", "Tester"]);
    git(p, &["config", "user.email", "tester@example.invalid"]);
    git(p, &["config", "core.autocrlf", "false"]);
    write(p, "a.txt", "1\n");
    git(p, &["add", "-A"]);
    let repo = Repo::open(p).unwrap();
    let before = everything(p);
    repo.recorded(commit_kind("最初"), |r| r.commit("最初", false))
        .unwrap();
    let id = repo.undo_log().records[0].id;
    let plan = repo.undo_plan(id).unwrap().unwrap();
    assert_eq!((plan.now.len(), plan.then.len()), (1, 0));
    assert_eq!(plan.staged, ["a.txt"]);
    let u = repo.undo(id).unwrap().unwrap();
    assert_eq!(u.message.as_deref(), Some("最初"));
    assert_eq!(everything(p), before);
}

#[test]
fn merges() {
    round_trip(
        |_| {},
        |_| merge_kind(),
        |r| r.merge("feature", MergeOptions::default()).map(drop),
    );
    // 早送り
    round_trip(
        |p| {
            git(p, &["branch", "-f", "ahead", "feature"]);
            git(p, &["switch", "-q", "-c", "old", "main~1"]);
            write(p, "staged.txt", "ステージ済み\n");
            git(p, &["add", "staged.txt"]);
        },
        |_| merge_kind(),
        |r| r.merge("ahead", MergeOptions::default()).map(drop),
    );
}

#[test]
fn squash_merge_and_switch_first() {
    round_trip(
        |_| {},
        |_| Kind::Merge {
            source: "feature".into(),
            target: "main".into(),
            squash: true,
        },
        |r| {
            let opts = MergeOptions {
                squash: true,
                ..Default::default()
            };
            r.merge("feature", opts).map(drop)
        },
    );
    // 別のブランチへ移ってからマージする
    round_trip(
        |_| {},
        |_| merge_kind(),
        |r| {
            r.checkout_branch("feature")?;
            r.merge("main", MergeOptions::default()).map(drop)
        },
    );
}

#[test]
fn rebase_and_picks() {
    round_trip(
        |p| {
            git(p, &["checkout", "-q", "--", "keep.txt"]);
        },
        |_| Kind::Rebase {
            branch: "main".into(),
            onto: "feature".into(),
        },
        |r| r.rebase("feature").map(drop),
    );
    round_trip(
        |_| {},
        |p| Kind::CherryPick {
            commit: rev(p, "feature"),
        },
        |r| r.cherry_pick("feature").map(drop),
    );
    round_trip(
        |_| {},
        |p| Kind::Revert {
            commit: rev(p, "HEAD"),
        },
        |r| r.revert("HEAD").map(drop),
    );
}

fn reset_kind(mode: Reset) -> Kind {
    Kind::Reset {
        branch: "main".into(),
        to: "feature".into(),
        mode,
    }
}

#[test]
fn resets() {
    let stage = |p: &Path| {
        write(p, "a.txt", "ステージ\n");
        write(p, "new.txt", "新規\n");
        git(p, &["add", "a.txt", "new.txt"]);
    };
    for mode in [ResetMode::Soft, ResetMode::Mixed] {
        round_trip(
            stage,
            |_| reset_kind(mode.into()),
            |r| r.reset("feature", mode),
        );
    }
    // hard で消えた変更のうち、ステージしていたものは戻る
    round_trip(
        |p| {
            git(p, &["checkout", "-q", "--", "keep.txt"]);
            stage(p);
        },
        |_| reset_kind(Reset::Hard),
        |r| r.reset("feature", ResetMode::Hard),
    );
}

#[test]
fn hard_reset_tells_what_is_gone() {
    let (dir, repo) = repo();
    let p = dir.path();
    repo.recorded(reset_kind(Reset::Hard), |r| {
        r.reset("feature", ResetMode::Hard)
    })
    .unwrap();
    assert_eq!(repo.undo_log().records[0].lost, ["keep.txt"]);
    undo_top(&repo).unwrap().unwrap();
    assert_eq!(fs::read_to_string(p.join("keep.txt")).unwrap(), "keep\n");
}

#[test]
fn branches() {
    round_trip(
        track_feature,
        |_| Kind::DeleteBranch {
            name: "feature".into(),
        },
        |r| r.delete_branch("feature", true),
    );
    round_trip(
        track_feature,
        |_| Kind::RenameBranch {
            old: "feature".into(),
            new: "機能/予約".into(),
        },
        |r| r.rename_branch("feature", "機能/予約"),
    );
}

#[test]
fn branches_that_are_open() {
    round_trip(
        |_| {},
        |_| Kind::RenameBranch {
            old: "main".into(),
            new: "trunk".into(),
        },
        |r| r.rename_branch("main", "trunk"),
    );
    round_trip(
        |p| {
            write(p, "staged.txt", "ステージ済み\n");
            git(p, &["add", "staged.txt"]);
        },
        |_| Kind::CreateBranch {
            name: "topic".into(),
        },
        |r| r.create_branch("topic", "feature", true),
    );
    round_trip(
        |_| {},
        |_| Kind::CreateBranch {
            name: "topic".into(),
        },
        |r| r.create_branch("topic", "feature", false),
    );
    // リモートのブランチを追跡するブランチを作って開く
    round_trip(
        |p| {
            track_feature(p);
            git(p, &["branch", "-q", "-D", "feature"]);
        },
        |_| Kind::Checkout {
            to: "feature".into(),
        },
        |r| r.checkout_remote("feature", "origin/feature"),
    );
}

#[test]
fn checkouts_and_tags() {
    round_trip(
        |_| {},
        |_| Kind::Checkout {
            to: "feature".into(),
        },
        |r| r.checkout_branch("feature"),
    );
    round_trip(
        |_| {},
        |_| Kind::Checkout {
            to: "feature".into(),
        },
        |r| r.checkout_detached("feature"),
    );
    round_trip(
        |p| {
            git(p, &["switch", "-q", "--detach", "main~1"]);
        },
        |_| Kind::Checkout { to: "x".into() },
        |r| r.checkout_detached("feature"),
    );
    round_trip(
        |_| {},
        |_| Kind::CreateTag {
            name: "版/1".into(),
        },
        |r| r.create_tag("版/1", "feature", Some("-m から\n2 行目")),
    );
    round_trip(
        |p| {
            git(p, &["tag", "-a", "v1", "-m", "注釈", "feature"]);
        },
        |_| Kind::DeleteTag { name: "v1".into() },
        |r| r.delete_tag("v1"),
    );
}

#[test]
fn stashes() {
    let mixed = |p: &Path| {
        write(p, "a.txt", "ステージ\n");
        write(p, "new.txt", "新規\n");
        git(p, &["rm", "-q", "b.txt"]);
        git(p, &["add", "a.txt", "new.txt"]);
        write(p, "a.txt", "ステージ\nさらに\n");
    };
    let kind = |_: &Path| Kind::Stash {
        message: "途中".into(),
    };
    round_trip(mixed, kind, |r| r.stash_push("途中", true));
    round_trip(mixed, kind, |r| r.stash_push("途中", false));
}

#[test]
fn dropped_stashes_return_to_their_place() {
    for n in 0..3 {
        round_trip(
            |p| {
                for i in 0..3 {
                    write(p, "keep.txt", &format!("{i}\n"));
                    git(p, &["stash", "push", "-q", "-m", &format!("-s {i}")]);
                }
            },
            |_| Kind::DropStash {
                message: "-s".into(),
            },
            |r| r.stash_drop(&format!("stash@{{{n}}}")),
        );
    }
}

/// `.git` の中に裸のリポジトリを作り、リモートにして main を送る。
fn with_remote(p: &Path) {
    git(p, &["init", "-q", "--bare", "-b", "main", ".git/there.git"]);
    let url = p.join(".git/there.git");
    git(p, &["remote", "add", "origin", url.to_str().unwrap()]);
    git(p, &["push", "-q", "-u", "origin", "main"]);
}

#[test]
fn pulls() {
    for rebase in [false, true] {
        round_trip(
            |p| {
                git(p, &["checkout", "-q", "--", "keep.txt"]);
                with_remote_merged(p);
            },
            |_| Kind::Pull {
                branch: "main".into(),
            },
            |r| r.pull(rebase).map(drop),
        );
    }
}

/// リモートの main に、feature をマージしたものを置く。
fn with_remote_merged(p: &Path) {
    with_remote(p);
    git(p, &["switch", "-q", "-c", "tmp"]);
    git(p, &["merge", "-q", "--no-edit", "feature"]);
    git(p, &["push", "-q", "origin", "tmp:main"]);
    git(p, &["switch", "-q", "main"]);
    git(p, &["branch", "-q", "-D", "tmp"]);
    git(p, &["update-ref", "refs/remotes/origin/main", "main"]);
    write(p, "local.txt", "手元のコミット\n");
    git(p, &["add", "local.txt"]);
    git(p, &["commit", "-q", "-m", "手元"]);
}

/// 書いている途中で落ちて、ファイルが一部だけ進んでいるとき。
#[test]
fn half_written_files() {
    let (dir, repo) = repo();
    let p = dir.path();
    let before = everything(p);
    repo.recorded(merge_kind(), |r| {
        r.merge("feature", MergeOptions::default()).map(drop)
    })
    .unwrap();
    let after = everything(p);
    let id = repo.undo_log().records[0].id;
    let half = |bad: bool| {
        FAIL.set(Some(("start", true)));
        assert!(repo.undo(id).is_err());
        FAIL.set(None);
        // b.txt は戻っていて、新しいファイルは消え、「予約」はフォルダに変わっている
        write(p, "b.txt", if bad { "b\n書きかけ" } else { "b\n" });
        fs::remove_dir_all(p.join("new")).unwrap();
        fs::remove_file(p.join("予約")).unwrap();
        write(p, "予約/一覧.txt", "一覧\n");
    };
    half(false);
    assert_eq!(repo.undo_rollback().unwrap(), Settled::Restored);
    assert_eq!(everything(p), after);
    half(false);
    repo.undo_finish().unwrap().unwrap();
    assert_eq!(everything(p), before);

    // どちらの内容でもないファイルは、そのあとに書かれたものなので上書きしない
    repo.recorded(merge_kind(), |r| {
        r.merge("feature", MergeOptions::default()).map(drop)
    })
    .unwrap();
    let id = repo.undo_log().records[0].id;
    FAIL.set(Some(("start", true)));
    assert!(repo.undo(id).is_err());
    FAIL.set(None);
    write(p, "b.txt", "あとから書いた\n");
    let now = everything(p);
    let e = repo.undo_rollback().unwrap_err();
    assert!(e.message.contains("b.txt"), "{e}");
    assert_eq!(everything(p), now);
    assert!(repo.undo_log().interrupted().is_some());
    git(p, &["checkout", "-q", "--", "b.txt"]);
    assert_eq!(repo.undo_rollback().unwrap(), Settled::Restored);
}

/// 落ちたあとに外で動いていたら、触らずに印だけを消す。
#[test]
fn interrupted_then_moved_outside() {
    let (dir, repo) = repo();
    let p = dir.path();
    repo.recorded(merge_kind(), |r| {
        r.merge("feature", MergeOptions::default()).map(drop)
    })
    .unwrap();
    let id = repo.undo_log().records[0].id;
    FAIL.set(Some(("refs", true)));
    assert!(repo.undo(id).is_err());
    FAIL.set(None);
    git(p, &["commit", "-q", "--allow-empty", "-m", "外で"]);
    let now = everything(p);
    assert_eq!(repo.undo_rollback().unwrap(), Settled::LeftAsIs);
    assert_eq!(everything(p), now);
    assert!(repo.undo_log().interrupted().is_none());
}

#[test]
fn stops_when_changes_would_be_lost() {
    let (dir, repo) = repo();
    let p = dir.path();
    let before = everything(p);
    repo.recorded(merge_kind(), |r| {
        r.merge("feature", MergeOptions::default()).map(drop)
    })
    .unwrap();
    let id = repo.undo_log().records[0].id;
    let loses = |files: &[&str], can_stash: bool| {
        let Refusal::WouldLose(l) = refusal(&repo) else {
            panic!("止まるはず");
        };
        assert_eq!(l.files, files);
        assert_eq!(l.can_stash, can_stash);
    };
    // 未ステージ・ステージ済み・手元で消したファイル
    write(p, "b.txt", "手元で直した\n");
    loses(&["b.txt"], true);
    git(p, &["add", "b.txt"]);
    loses(&["b.txt"], true);
    git(p, &["reset", "-q"]);
    fs::remove_file(p.join("b.txt")).unwrap();
    loses(&["b.txt"], true);
    git(p, &["checkout", "-q", "--", "b.txt"]);
    // 手元で消して、同じ名前で作り直した未追跡のファイル（戻すと現れる場所）
    fs::remove_file(p.join("予約")).unwrap();
    write(p, "予約/一覧.txt", "手元のもの\n");
    let Refusal::WouldLose(l) = refusal(&repo) else {
        panic!("止まるはず");
    };
    assert!(l.files.contains(&"予約/一覧.txt".to_string()), "{l:?}");
    fs::remove_dir_all(p.join("予約")).unwrap();
    git(p, &["checkout", "-q", "--", "予約"]);

    // しまってから戻すと、変更はスタッシュに残る。戻した先に関わらない変更も一緒にしまう
    write(p, "b.txt", "手元で直した\n");
    let u = repo.undo_with_stash(id, "元に戻す前").unwrap().unwrap();
    assert!(u.stashed);
    let list = git(p, &["stash", "list"]);
    assert!(list.contains("元に戻す前"), "{list}");
    assert_eq!(git(p, &["show", "stash@{0}:b.txt"]), "手元で直した\n");
    git(p, &["checkout", "-q", "stash@{0}", "--", "keep.txt"]);
    git(p, &["reset", "-q"]);
    git(p, &["stash", "drop", "-q"]);
    assert_eq!(everything(p), before);
}

/// しまったあとで戻せなかったら、しまった変更も元の場所に戻す。
#[test]
fn stash_comes_back_when_undo_fails() {
    let (dir, repo) = repo();
    let p = dir.path();
    repo.recorded(merge_kind(), |r| {
        r.merge("feature", MergeOptions::default()).map(drop)
    })
    .unwrap();
    let id = repo.undo_log().records[0].id;
    write(p, "b.txt", "ステージ\n");
    git(p, &["add", "b.txt"]);
    write(p, "b.txt", "ステージ\nさらに\n");
    let now = everything(p);
    FAIL.set(Some(("head", false)));
    assert!(repo.undo_with_stash(id, "x").is_err());
    assert_eq!(everything(p), now);
}

#[test]
fn ignored_files_are_never_overwritten() {
    let (dir, repo) = repo();
    let p = dir.path();
    write(p, "data.txt", "追跡中\n");
    git(p, &["add", "data.txt"]);
    git(p, &["commit", "-q", "-m", "data"]);
    git(p, &["rm", "-q", "--cached", "data.txt"]);
    write(p, ".gitignore", "*.log\ndata.txt\n");
    git(p, &["add", ".gitignore"]);
    git(p, &["commit", "-q", "-m", "無視にする"]);
    // 追跡しているブランチから、無視しているブランチへ移る
    git(p, &["branch", "ignored"]);
    git(p, &["checkout", "-q", "--", "keep.txt"]);
    fs::remove_file(p.join("data.txt")).unwrap();
    git(p, &["switch", "-q", "--detach", "HEAD~1"]);
    repo.recorded(
        Kind::Checkout {
            to: "ignored".into(),
        },
        |r| r.checkout_branch("ignored"),
    )
    .unwrap();
    write(p, "data.txt", "手元だけのデータ\n");
    let Refusal::WouldLose(l) = refusal(&repo) else {
        panic!("止まるはず");
    };
    assert_eq!(l.files, ["data.txt"]);
    assert!(!l.can_stash);
}

/// ステージし直しただけなら、内容は失われないので戻せる。ステージだけにある内容は守る。
#[test]
fn mixed_reset_keeps_staged_only_content() {
    let (dir, repo) = repo();
    let p = dir.path();
    let before = everything(p);
    repo.recorded(reset_kind(Reset::Mixed), |r| {
        r.reset("HEAD~1", ResetMode::Mixed)
    })
    .unwrap();
    git(p, &["add", "a.txt"]);
    undo_top(&repo).unwrap().unwrap();
    assert_eq!(everything(p), before);

    repo.recorded(reset_kind(Reset::Mixed), |r| {
        r.reset("HEAD~1", ResetMode::Mixed)
    })
    .unwrap();
    write(p, "a.txt", "ステージだけ\n");
    git(p, &["add", "a.txt"]);
    write(p, "a.txt", "別の内容\n");
    let Refusal::WouldLose(l) = refusal(&repo) else {
        panic!("止まるはず");
    };
    assert_eq!(l.files, ["a.txt"]);
}

#[test]
fn stops_when_moved_outside() {
    let (dir, repo) = repo();
    let p = dir.path();
    git(p, &["add", "keep.txt"]);
    repo.recorded(commit_kind("x"), |r| r.commit("x", false))
        .unwrap();
    let made = rev(p, "HEAD");
    git(p, &["commit", "-q", "--allow-empty", "-m", "外で"]);
    assert_eq!(refusal(&repo), Refusal::Moved("main".into()));
    git(p, &["switch", "-q", "--detach", &made]);
    git(p, &["branch", "-q", "-f", "main", &made]);
    // 同じコミットでも、開き方が違えば戻さない
    assert_eq!(refusal(&repo), Refusal::Moved("main".into()));
    git(p, &["switch", "-q", "main"]);
    // 途中の操作・コンフリクト
    fs::write(p.join(".git/MERGE_HEAD"), format!("{made}\n")).unwrap();
    assert_eq!(refusal(&repo), Refusal::InProgress);
    fs::remove_file(p.join(".git/MERGE_HEAD")).unwrap();
    undo_top(&repo).unwrap().unwrap();

    // 消したブランチと同じ名前が、外で作られていた
    repo.recorded(
        Kind::DeleteBranch {
            name: "feature".into(),
        },
        |r| r.delete_branch("feature", true),
    )
    .unwrap();
    git(p, &["branch", "feature", "main"]);
    assert_eq!(refusal(&repo), Refusal::Moved("feature".into()));
}

#[test]
fn stops_when_sent_or_used_elsewhere() {
    let (dir, repo) = repo();
    let p = dir.path();
    git(p, &["checkout", "-q", "--", "keep.txt"]);
    with_remote(p);
    git(p, &["commit", "-q", "--allow-empty", "-m", "前から"]);
    write(p, "a.txt", "x\n");
    git(p, &["add", "a.txt"]);
    repo.recorded(commit_kind("x"), |r| r.commit("x", false))
        .unwrap();
    assert!(!repo.undo_log().records[0].refs[0].published);
    // ferroline の外でプッシュした
    git(p, &["push", "-q", "origin", "main:topic"]);
    assert_eq!(refusal(&repo), Refusal::Published("main".into()));

    // ferroline でプッシュしたら、そこで止まる
    let opts = PushOptions {
        remote: "origin".into(),
        branch: "main:other".into(),
        ..Default::default()
    };
    let push = Kind::Push {
        branch: "main".into(),
        remote: "origin".into(),
    };
    repo.recorded(push, |r| r.push(&opts).map(drop)).unwrap();
    assert!(repo.undo_log().next().is_none());

    // 別の worktree で開いている
    repo.recorded(
        Kind::CreateBranch {
            name: "topic".into(),
        },
        |r| r.create_branch("topic", "feature", false),
    )
    .unwrap();
    let other = tempfile::tempdir().unwrap();
    let w = other.path().join("w");
    git(p, &["worktree", "add", "-q", w.to_str().unwrap(), "topic"]);
    assert_eq!(refusal(&repo), Refusal::OtherWorktree("topic".into()));
}

/// コンフリクトで止まった操作は、終わったときに 1 件になり、始める前まで戻る。
#[test]
fn stopped_operations_become_one_record() {
    let conflict = |p: &Path| {
        git(p, &["switch", "-q", "feature"]);
        write(p, "a.txt", "1\n2\n3\nfeature\n");
        git(p, &["commit", "-q", "-am", "ぶつかる"]);
        git(p, &["switch", "-q", "main"]);
    };
    let resolve = |p: &Path| {
        write(p, "a.txt", "1\n2\n3\n両方\n");
        git(p, &["add", "a.txt"]);
    };
    type Start = fn(&Repo) -> GitResult<()>;
    let starts: [(Kind, Start); 4] = [
        (merge_kind(), |r| {
            r.merge("feature", MergeOptions::default()).map(drop)
        }),
        (
            Kind::Rebase {
                branch: "main".into(),
                onto: "feature".into(),
            },
            |r| r.rebase("feature").map(drop),
        ),
        (
            Kind::CherryPick {
                commit: "feature".into(),
            },
            |r| r.cherry_pick("feature").map(drop),
        ),
        (
            Kind::Merge {
                source: "feature".into(),
                target: "main".into(),
                squash: true,
            },
            |r| {
                let opts = MergeOptions {
                    squash: true,
                    ..Default::default()
                };
                r.merge("feature", opts).map(drop)
            },
        ),
    ];
    for (kind, start) in starts {
        let (dir, repo) = repo();
        let p = dir.path();
        git(p, &["checkout", "-q", "--", "keep.txt"]);
        conflict(p);
        let before = everything(p);
        assert!(repo.recorded(kind.clone(), start).is_err());
        assert!(repo.undo_log().records.is_empty(), "{kind:?}");

        // 中止すると、何も残らない
        if let Some(ip) = repo.in_progress() {
            repo.recorded_abort(ip).unwrap();
            assert_eq!(everything(p), before);
            assert!(repo.undo_log().records.is_empty());
            assert!(repo.recorded(kind.clone(), start).is_err());
        }
        resolve(p);
        match repo.in_progress() {
            Some(ip @ InProgress::Rebase) => {
                repo.recorded_resume(|r| r.continue_in_progress(ip))
                    .unwrap();
            }
            // コミットの欄から終わらせてもよい
            _ => repo
                .recorded(commit_kind("まとめ"), |r| r.commit("まとめ", false))
                .unwrap(),
        }
        let log = repo.undo_log();
        assert_eq!(log.records.len(), 1, "{kind:?}");
        assert_eq!(log.records[0].what, kind);
        undo_top(&repo).unwrap().unwrap();
        assert_eq!(everything(p), before, "{kind:?}");
    }
}

/// 外で始めた操作を続けただけなら、始める前が分からないので記録しない。
#[test]
fn operations_started_outside_are_not_recorded() {
    let (dir, repo) = repo();
    let p = dir.path();
    git(p, &["commit", "-q", "--allow-empty", "-m", "x"]);
    git(p, &["merge", "-q", "--no-commit", "feature"]);
    repo.recorded_resume(|r| r.continue_in_progress(InProgress::Merge))
        .unwrap();
    assert!(repo.undo_log().records.is_empty());
}

#[test]
fn log_is_ordered_limited_and_survives_a_broken_file() {
    let (dir, repo) = repo();
    let p = dir.path();
    let start = everything(p);
    // 続けて操作して、上から順に全部戻す
    repo.recorded(
        Kind::CreateBranch {
            name: "topic".into(),
        },
        |r| r.create_branch("topic", "HEAD", true),
    )
    .unwrap();
    write(p, "a.txt", "x\n");
    git(p, &["add", "a.txt"]);
    let staged = everything(p);
    repo.recorded(commit_kind("x"), |r| r.commit("x", false))
        .unwrap();
    repo.recorded(
        Kind::Discard {
            first: "x".into(),
            count: 1,
        },
        |_| Ok(()),
    )
    .unwrap();
    repo.recorded(Kind::Checkout { to: "main".into() }, |r| {
        r.checkout_branch("main")
    })
    .unwrap();
    undo_top(&repo).unwrap().unwrap();
    // 破棄は戻せないが、その下は戻せる
    assert_eq!(repo.undo_log().records.len(), 3);
    undo_top(&repo).unwrap().unwrap();
    assert_eq!(everything(p), staged);
    git(p, &["restore", "--staged", "--worktree", "a.txt"]);
    undo_top(&repo).unwrap().unwrap();
    assert_eq!(everything(p), start);

    // 何も変わらない操作は記録しない
    let n = repo.undo_log().records.len();
    let main = Kind::Checkout { to: "main".into() };
    repo.recorded(main, |r| r.checkout_branch("main")).unwrap();
    assert_eq!(repo.undo_log().records.len(), n);

    let mut log = repo.undo_log();
    let one = blank_record(commit_kind("x"));
    log.records = vec![one.clone(); LIMIT];
    repo.save_undo_log(&log).unwrap();
    repo.add_record(blank_record(commit_kind("新しい")))
        .unwrap();
    let log = repo.undo_log();
    assert_eq!(log.records.len(), LIMIT);
    assert_eq!(log.records[0].what, commit_kind("新しい"));

    fs::write(repo.undo_file(), "{こわれた").unwrap();
    assert_eq!(repo.undo_log(), Log::default());
    // ferroline の置き場所は、作業中のファイルとして見えない
    assert!(!git(p, &["status", "-s"]).contains("ferroline"));
}

/// 消したブランチのコミットは、git の片づけのあとでも戻せる。
#[test]
fn survives_gc() {
    let (dir, repo) = repo();
    let p = dir.path();
    let before = everything(p);
    repo.recorded(
        Kind::DeleteBranch {
            name: "feature".into(),
        },
        |r| r.delete_branch("feature", true),
    )
    .unwrap();
    git(p, &["reflog", "expire", "--expire=now", "--all"]);
    git(p, &["gc", "-q", "--prune=now"]);
    undo_top(&repo).unwrap().unwrap();
    assert_eq!(everything(p), before);
}

/// ほかのソフトが開いている間のように、読めないが置き換えはできる状態にする。
#[cfg(windows)]
pub(in crate::git) fn hold(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_SHARE_DELETE: u32 = 4;
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_DELETE)
        .open(path)
        .unwrap();
    assert!(fs::read(path).is_err());
    file
}

/// 記録が一時的に読めないときに、「記録がない」とみなして上書きしない。
#[cfg(windows)]
#[test]
fn unreadable_log_is_never_overwritten() {
    let (dir, repo) = repo();
    let p = dir.path();
    let merge = |r: &Repo| r.merge("feature", MergeOptions::default()).map(drop);
    let create = Kind::CreateBranch { name: "x".into() };
    repo.recorded(merge_kind(), merge).unwrap();
    let merged = everything(p);

    // 操作はできて、前の記録は残る
    let held = hold(&repo.undo_file());
    repo.recorded(create, |r| r.create_branch("x", "HEAD", false))
        .unwrap();
    drop(held);
    let log = repo.undo_log();
    assert!(log.records.iter().any(|r| r.what == merge_kind()));
    git(p, &["branch", "-qD", "x"]);

    // 戻している途中で落ちたあとも、続けるかやめるかを選べる印が残る
    FAIL.set(Some(("files", true)));
    assert!(undo_top(&repo).is_err());
    FAIL.set(None);
    let held = hold(&repo.undo_file());
    assert!(repo.undo_rollback().is_err());
    assert!(repo.undo_finish().is_err());
    drop(held);
    assert!(repo.undo_log().interrupted().is_some());
    assert_eq!(repo.undo_rollback().unwrap(), Settled::Restored);
    assert_eq!(everything(p), merged);
}

/// 改行を変換する設定でも、中身が変わったとは見なさない。
#[test]
fn crlf_conversion() {
    let (dir, repo) = repo();
    let p = dir.path();
    git(p, &["config", "core.autocrlf", "true"]);
    // 残っているファイルを git が書き直すかは時刻しだいなので、消してから全部取り出す
    git(p, &["rm", "-r", "-q", "--cached", "."]);
    git(p, &["reset", "-q", "--hard"]);
    let lf = git(p, &["ls-files", "--eol"]);
    assert!(!lf.contains("w/lf"), "{lf}");
    let before = everything(p);
    repo.recorded(merge_kind(), |r| {
        r.merge("feature", MergeOptions::default()).map(drop)
    })
    .unwrap();
    undo_top(&repo).unwrap().unwrap();
    let status = |s: &str| s.split("== log").next().unwrap().to_string();
    assert_eq!(status(&everything(p)), status(&before));
}
