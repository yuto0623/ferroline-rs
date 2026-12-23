//! 「すべてのブランチをプル」。一時フォルダに作った架空のリポジトリだけで確かめる。

use std::fs;
use std::path::{Path, PathBuf};

use ferroline::git::Repo;
use ferroline::git::pull_all::{BranchResult, Hold, Outcome, PullAllReport, Skip, hold_reason};

fn try_git(dir: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=tester@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = try_git(dir, args);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// 裸のリモート（origin.git）・ほかの人のクローン（other）・手元のクローン（mine）。
struct World {
    dir: tempfile::TempDir,
    repo: Repo,
}

impl World {
    /// `branches` を main と一緒に作り、手元でも追跡させる。手元は main を開いている。
    fn new(branches: &[&str]) -> World {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(root, &["clone", "-q", "origin.git", "other"]);
        let other = root.join("other");
        git(&other, &["switch", "-q", "-C", "main"]);
        commit(&other, "base.txt", "最初");
        git(&other, &["push", "-q", "-u", "origin", "main"]);
        for b in branches {
            git(&other, &["switch", "-q", "-c", b, "main"]);
            git(&other, &["push", "-q", "-u", "origin", b]);
        }
        git(root, &["clone", "-q", "origin.git", "mine"]);
        let mine = root.join("mine");
        // アプリの git は手元の設定で動くので、作者と改行はリポジトリに書いておく
        git(&mine, &["config", "user.name", "Tester"]);
        git(&mine, &["config", "user.email", "tester@example.invalid"]);
        git(&mine, &["config", "core.autocrlf", "false"]);
        for b in branches {
            git(
                &mine,
                &["branch", "-q", "--track", b, &format!("origin/{b}")],
            );
        }
        let repo = Repo::open(&mine).unwrap();
        World { dir, repo }
    }

    fn mine(&self) -> PathBuf {
        self.dir.path().join("mine")
    }

    /// ほかの人が `branch` に `n` 件コミットして送る。
    fn advance_remote(&self, branch: &str, n: usize) {
        let other = self.dir.path().join("other");
        git(&other, &["switch", "-q", branch]);
        for i in 0..n {
            let name = format!("remote-{}-{i}.txt", branch.replace('/', "-"));
            commit(&other, &name, &format!("{branch} {i}"));
        }
        git(&other, &["push", "-q", "origin", branch]);
    }

    fn hash(&self, rev: &str) -> String {
        git(&self.mine(), &["rev-parse", rev])
    }

    fn branch_names(&self) -> String {
        git(
            &self.mine(),
            &["for-each-ref", "--format=%(refname)", "refs/heads"],
        )
    }
}

fn commit(dir: &Path, name: &str, message: &str) {
    // 同じ名前で 2 度呼んでも変更になるよう、書き足す
    let path = dir.join(name);
    let old = fs::read_to_string(&path).unwrap_or_default();
    fs::write(&path, format!("{old}{message}\n")).unwrap();
    git(dir, &["add", name]);
    git(dir, &["commit", "-q", "-m", message]);
}

fn result<'a>(report: &'a PullAllReport, name: &str) -> &'a BranchResult {
    report
        .branches
        .iter()
        .find(|b| b.name == name)
        .unwrap_or_else(|| panic!("{name} がない: {report:?}"))
}

fn outcome<'a>(report: &'a PullAllReport, name: &str) -> &'a Outcome {
    &result(report, name).outcome
}

#[test]
fn fast_forwards_every_branch_without_touching_the_rest() {
    let names = [
        "develop",
        "feature/gift",
        "機能/日本語の名前",
        "feature/stock",
    ];
    let w = World::new(&names);
    w.advance_remote("main", 3);
    w.advance_remote("develop", 5);
    w.advance_remote("feature/gift", 2);
    w.advance_remote("機能/日本語の名前", 1);
    // 手元にないリモートのブランチ
    let other = w.dir.path().join("other");
    git(&other, &["switch", "-q", "-c", "remote-only", "main"]);
    git(&other, &["push", "-q", "-u", "origin", "remote-only"]);
    let before = w.branch_names();

    let r = w.repo.pull_all_branches().unwrap();
    assert!(r.fetch_failures.is_empty());
    for (name, behind) in [
        ("main", 3),
        ("develop", 5),
        ("feature/gift", 2),
        ("機能/日本語の名前", 1),
    ] {
        let b = result(&r, name);
        assert_eq!((b.ahead, b.behind), (0, behind), "{name}");
        assert_eq!(b.outcome, Outcome::Pulled, "{name}");
        assert_eq!(
            w.hash(&format!("refs/heads/{name}")),
            w.hash(&format!("refs/remotes/origin/{name}"))
        );
    }
    assert_eq!(*outcome(&r, "feature/stock"), Outcome::UpToDate);
    // 今開いているブランチが先頭
    assert_eq!(r.branches[0].name, "main");
    // 開いているブランチだけ、作業ファイルも新しくなる
    assert!(w.mine().join("remote-main-2.txt").exists());
    assert!(!w.mine().join("remote-develop-0.txt").exists());
    assert!(w.repo.status().unwrap().is_clean());
    // 新しいブランチ・マージコミット・スタッシュは作らない
    assert_eq!(w.branch_names(), before);
    assert_eq!(
        git(&w.mine(), &["rev-list", "--count", "--merges", "--all"]),
        "0"
    );
    assert_eq!(git(&w.mine(), &["stash", "list"]), "");
    // 元に戻せるよう、進める前の位置が記録（reflog）に残る
    let log = git(&w.mine(), &["reflog", "show", "feature/gift"]);
    assert!(log.contains("pull: Fast-forward"), "{log}");

    // もう 1 度実行しても何も起きない
    let r = w.repo.pull_all_branches().unwrap();
    assert!(r.branches.iter().all(|b| b.outcome == Outcome::UpToDate));
}

#[test]
fn diverged_gone_and_untracked_branches_are_left_alone() {
    let w = World::new(&["feature/coupon", "release/1.2", "ahead"]);
    let mine = w.mine();
    git(&mine, &["switch", "-q", "feature/coupon"]);
    commit(&mine, "local-1.txt", "手元 1");
    commit(&mine, "local-2.txt", "手元 2");
    git(&mine, &["switch", "-q", "ahead"]);
    commit(&mine, "ahead.txt", "まだ送っていない");
    git(&mine, &["branch", "-q", "--no-track", "memo/idea", "main"]);
    git(
        &mine,
        &["branch", "-q", "--track", "local-upstream", "main"],
    );
    git(
        &mine,
        &["symbolic-ref", "refs/heads/alias", "refs/heads/main"],
    );
    git(&mine, &["switch", "-q", "main"]);
    w.advance_remote("feature/coupon", 4);
    w.advance_remote("main", 1);
    let other = w.dir.path().join("other");
    git(&other, &["push", "-q", "origin", "--delete", "release/1.2"]);
    let names = ["feature/coupon", "release/1.2", "ahead", "memo/idea"];
    let before = names.map(|n| w.hash(n));

    let r = w.repo.pull_all_branches().unwrap();
    let coupon = result(&r, "feature/coupon");
    assert_eq!((coupon.ahead, coupon.behind), (2, 4));
    assert_eq!(coupon.outcome, Outcome::Hold(Hold::Diverged));
    assert_eq!(*outcome(&r, "release/1.2"), Outcome::Skip(Skip::Gone));
    assert_eq!(*outcome(&r, "memo/idea"), Outcome::Skip(Skip::NoUpstream));
    assert_eq!(
        *outcome(&r, "local-upstream"),
        Outcome::Skip(Skip::LocalUpstream)
    );
    assert_eq!(*outcome(&r, "alias"), Outcome::Skip(Skip::Alias));
    assert_eq!(*outcome(&r, "ahead"), Outcome::UpToDate);
    assert_eq!(*outcome(&r, "main"), Outcome::Pulled);
    assert_eq!(names.map(|n| w.hash(n)), before);
}

#[test]
fn current_diverged_branch_is_not_merged_even_if_configured() {
    let w = World::new(&[]);
    let mine = w.mine();
    commit(&mine, "local.txt", "手元");
    w.advance_remote("main", 1);
    git(&mine, &["config", "pull.rebase", "true"]);
    git(&mine, &["config", "merge.ff", "false"]);
    let before = w.hash("HEAD");
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Hold(Hold::Diverged));
    assert_eq!(w.hash("HEAD"), before);
}

#[test]
fn user_merge_settings_do_not_change_the_fast_forward() {
    for (key, value) in [
        ("merge.ff", "false"),
        ("branch.main.mergeOptions", "--squash"),
        ("branch.main.mergeOptions", "--no-commit --no-ff"),
        ("merge.autoStash", "true"),
    ] {
        let w = World::new(&[]);
        w.advance_remote("main", 2);
        git(&w.mine(), &["config", key, value]);
        let r = w.repo.pull_all_branches().unwrap();
        assert_eq!(*outcome(&r, "main"), Outcome::Pulled, "{key}={value}");
        assert_eq!(w.hash("HEAD"), w.hash("origin/main"), "{key}={value}");
        assert!(w.repo.status().unwrap().is_clean(), "{key}={value}");
    }
}

#[test]
fn uncommitted_changes_hold_only_the_current_branch() {
    // 追跡中のファイルの変更は、未追跡のファイルが混ざっていても触らない
    for kind in ["modified", "staged", "added", "deleted", "with-untracked"] {
        let w = World::new(&["develop"]);
        let mine = w.mine();
        w.advance_remote("main", 1);
        w.advance_remote("develop", 1);
        let file = mine.join(if kind == "added" {
            "new.txt"
        } else {
            "base.txt"
        });
        fs::write(&file, "書きかけ\n").unwrap();
        match kind {
            "staged" => drop(git(&mine, &["add", "base.txt"])),
            "added" => drop(git(&mine, &["add", "-N", "new.txt"])),
            "deleted" => fs::remove_file(&file).unwrap(),
            "with-untracked" => fs::write(mine.join("memo.txt"), "メモ\n").unwrap(),
            _ => {}
        }
        let before = (w.hash("main"), w.repo.status().unwrap());

        let r = w.repo.pull_all_branches().unwrap();
        assert_eq!(
            *outcome(&r, "main"),
            Outcome::Hold(Hold::Uncommitted),
            "{kind}"
        );
        assert_eq!(*outcome(&r, "develop"), Outcome::Pulled, "{kind}");
        assert_eq!((w.hash("main"), w.repo.status().unwrap()), before, "{kind}");
        if kind != "deleted" {
            assert_eq!(fs::read_to_string(&file).unwrap(), "書きかけ\n", "{kind}");
        }
        assert_eq!(git(&mine, &["stash", "list"]), "", "{kind}");
        assert_eq!(menu_hold(&w), Some(Hold::Uncommitted), "{kind}");
    }
}

/// ▼ のメニューが、今開いているブランチに出す理由。
fn menu_hold(w: &World) -> Option<Hold> {
    let refs = w.repo.refs().unwrap();
    let label = refs.find("refs/heads/main").unwrap();
    let blockers = w.repo.pull_blockers("HEAD", "@{upstream}").unwrap();
    hold_reason(
        label,
        true,
        &w.repo.status().unwrap(),
        &blockers,
        w.repo.in_progress(),
    )
}

/// ほかの人が main に、`path` を `content` の中身で送る。
fn push_file(w: &World, path: &str, content: &str) {
    let other = w.dir.path().join("other");
    git(&other, &["switch", "-q", "main"]);
    let full = other.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, content).unwrap();
    git(&other, &["add", "-f", "--", path]);
    git(&other, &["commit", "-q", "-m", path]);
    git(&other, &["push", "-q", "origin", "main"]);
}

/// `.git` を除く全ファイルのパスと中身。
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p == dir.join(".git") {
                continue;
            }
            if p.is_dir() {
                dirs.push(p);
            } else {
                let bytes = fs::read(&p).unwrap();
                files.push((p, bytes));
            }
        }
    }
    files.sort();
    files
}

/// 手元のファイルが 1 バイトも変わらずに止まり、`expected` を理由に出すことを確かめる。
fn assert_blocked(w: &World, expected: &[&str]) {
    let before = (w.hash("main"), snapshot(&w.mine()));
    let index = git(&w.mine(), &["ls-files", "-s"]);
    let hold = Hold::Untracked(expected.iter().map(|s| s.to_string()).collect());
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Hold(hold.clone()));
    assert_eq!(menu_hold(w), Some(hold));
    assert!((w.hash("main"), snapshot(&w.mine())) == before);
    assert_eq!(git(&w.mine(), &["ls-files", "-s"]), index);
    assert_eq!(git(&w.mine(), &["stash", "list"]), "");
}

#[test]
fn untracked_files_alone_do_not_stop_the_pull() {
    let w = World::new(&["develop"]);
    let mine = w.mine();
    push_file(&w, "docs/guide.txt", "届く\n");
    w.advance_remote("develop", 1);
    fs::write(mine.join("メモ.txt"), b"\x00\r\nmemo").unwrap();
    // 届くファイルと同じフォルダに、別の名前で置いてある
    fs::create_dir_all(mine.join("docs/sub")).unwrap();
    fs::write(mine.join("docs/sub/mine.txt"), "手元\n").unwrap();
    git(&mine, &["fetch", "-q"]);
    assert_eq!(menu_hold(&w), None);

    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Pulled);
    assert_eq!(*outcome(&r, "develop"), Outcome::Pulled);
    assert_eq!(w.hash("main"), w.hash("origin/main"));
    assert_eq!(fs::read(mine.join("メモ.txt")).unwrap(), b"\x00\r\nmemo");
    assert_eq!(
        fs::read(mine.join("docs/sub/mine.txt")).unwrap(),
        "手元\n".as_bytes()
    );
    assert_eq!(
        fs::read(mine.join("docs/guide.txt")).unwrap(),
        "届く\n".as_bytes()
    );
    let status = w.repo.status().unwrap();
    assert_eq!((status.staged.len(), status.unstaged.len()), (0, 2));
    assert_eq!(git(&mine, &["stash", "list"]), "");
}

#[test]
fn untracked_files_survive_when_their_folder_is_deleted_upstream() {
    let w = World::new(&[]);
    let mine = w.mine();
    push_file(&w, "docs/guide.txt", "届く\n");
    w.repo.pull_all_branches().unwrap();
    let other = w.dir.path().join("other");
    git(&other, &["rm", "-q", "-r", "docs"]);
    git(&other, &["commit", "-q", "-m", "消す"]);
    git(&other, &["push", "-q", "origin", "main"]);
    fs::write(mine.join("docs/mine.txt"), "手元\n").unwrap();
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Pulled);
    assert!(!mine.join("docs/guide.txt").exists());
    assert_eq!(
        fs::read(mine.join("docs/mine.txt")).unwrap(),
        "手元\n".as_bytes()
    );
}

#[test]
fn an_untracked_file_with_an_incoming_name_is_not_overwritten() {
    // 中身が同じでも違っても止まる
    for content in ["手元だけのメモ\r\n", "届く\n"] {
        let w = World::new(&["develop"]);
        push_file(&w, "docs/新しい メモ.txt", "届く\n");
        w.advance_remote("develop", 1);
        fs::create_dir_all(w.mine().join("docs")).unwrap();
        fs::write(w.mine().join("docs/新しい メモ.txt"), content).unwrap();
        assert_blocked(&w, &["docs/新しい メモ.txt"]);
        // ほかのブランチは進む
        assert_eq!(w.hash("develop"), w.hash("origin/develop"));
    }
}

#[test]
fn ignored_files_are_not_overwritten() {
    let w = World::new(&[]);
    let mine = w.mine();
    push_file(&w, ".gitignore", "*.env\nlocal/\n");
    w.repo.pull_all_branches().unwrap();
    push_file(&w, "app.env", "届く\n");
    // 無視しているフォルダの場所に、ファイルが届く
    push_file(&w, "local", "届く\n");
    fs::write(mine.join("app.env"), "手元の設定\n").unwrap();
    fs::create_dir_all(mine.join("local/deep")).unwrap();
    fs::write(mine.join("local/deep/data.bin"), b"\x00\xff").unwrap();
    assert!(w.repo.status().unwrap().is_clean());
    assert_blocked(&w, &["app.env", "local/deep/data.bin"]);
}

#[test]
fn folder_and_file_collisions_are_not_overwritten() {
    // フォルダが届く場所に、手元のファイルがある
    let w = World::new(&[]);
    push_file(&w, "data/one.txt", "届く\n");
    push_file(&w, "data/two.txt", "届く\n");
    fs::write(w.mine().join("data"), "手元\n").unwrap();
    assert_blocked(&w, &["data"]);

    // ファイルが届く場所に、手元のフォルダがある
    let w = World::new(&[]);
    push_file(&w, "data", "届く\n");
    fs::create_dir_all(w.mine().join("data/deep")).unwrap();
    fs::write(w.mine().join("data/deep/mine.txt"), "手元\n").unwrap();
    assert_blocked(&w, &["data/deep/mine.txt"]);
}

/// 追跡中のフォルダがファイルに置き換わるとき、中に手元のファイルがあれば止まり、なければ進む。
#[test]
fn a_tracked_folder_replaced_by_a_file_keeps_local_files() {
    let w = World::new(&[]);
    let mine = w.mine();
    push_file(&w, "data/one.txt", "届く\n");
    w.repo.pull_all_branches().unwrap();
    let other = w.dir.path().join("other");
    git(&other, &["rm", "-q", "-r", "data"]);
    push_file(&w, "data", "ファイルになった\n");
    fs::write(mine.join(".git/info/exclude"), "*.log\n").unwrap();
    for name in ["mine.txt", "mine.log"] {
        fs::write(mine.join("data").join(name), "手元\n").unwrap();
        assert_blocked(&w, &[&format!("data/{name}")]);
        fs::remove_file(mine.join("data").join(name)).unwrap();
    }
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Pulled);
    assert!(mine.join("data").is_file());

    // 逆に、追跡中のファイルがフォルダに置き換わるのは止めない
    git(&other, &["rm", "-q", "data"]);
    push_file(&w, "data/two.txt", "届く\n");
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Pulled);
    assert!(mine.join("data/two.txt").is_file());
}

#[test]
fn names_differing_only_in_case_are_not_overwritten() {
    let w = World::new(&[]);
    let mine = w.mine();
    fs::write(mine.join("CaseCheck"), "").unwrap();
    let insensitive = mine.join("casecheck").exists();
    fs::remove_file(mine.join("CaseCheck")).unwrap();
    if !insensitive {
        return;
    }
    // git の設定がどちらでも、手元のファイルは変わらない
    for ignore_case in ["true", "false"] {
        let w = World::new(&[]);
        let mine = w.mine();
        git(&mine, &["config", "core.ignorecase", ignore_case]);
        push_file(&w, "docs/readme.txt", "届く\n");
        push_file(&w, "memo.txt", "届く\n");
        fs::create_dir_all(mine.join("Docs")).unwrap();
        fs::write(mine.join("Docs/README.txt"), "手元\n").unwrap();
        fs::write(mine.join("Memo.TXT"), "手元\n").unwrap();
        assert_blocked(&w, &["docs/readme.txt", "memo.txt"]);
    }

    // 追跡中のファイルの大文字小文字が変わるだけなら進む
    let other = w.dir.path().join("other");
    git(&other, &["mv", "base.txt", "BASE.txt"]);
    git(&other, &["commit", "-q", "-m", "名前だけ変える"]);
    git(&other, &["push", "-q", "origin", "main"]);
    fs::write(mine.join("mine.txt"), "手元\n").unwrap();
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Pulled);
    assert_eq!(git(&mine, &["ls-files"]), "BASE.txt");
    assert_eq!(
        fs::read(mine.join("mine.txt")).unwrap(),
        "手元\n".as_bytes()
    );
}

#[test]
fn conflicts_without_a_merge_hold_the_current_branch() {
    let w = World::new(&[]);
    let mine = w.mine();
    // スタッシュを戻してコンフリクトした状態（マージの途中ではない）
    fs::write(mine.join("base.txt"), "スタッシュ\n").unwrap();
    git(&mine, &["stash", "-q"]);
    push_file(&w, "base.txt", "リモート\n");
    w.repo.pull_all_branches().unwrap();
    assert!(!try_git(&mine, &["stash", "pop"]).status.success());
    assert!(w.repo.status().unwrap().conflicted());
    assert_eq!(w.repo.in_progress(), None);
    w.advance_remote("main", 1);
    let before = (w.hash("main"), snapshot(&mine));
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Hold(Hold::Uncommitted));
    assert!((w.hash("main"), snapshot(&mine)) == before);
}

#[test]
fn merge_in_progress_holds_the_current_branch() {
    let w = World::new(&["develop"]);
    let mine = w.mine();
    git(&mine, &["switch", "-q", "-c", "topic", "--no-track"]);
    commit(&mine, "topic.txt", "topic");
    git(&mine, &["switch", "-q", "main"]);
    // 変更が残らないマージの途中（中身は main のまま）
    git(
        &mine,
        &[
            "merge",
            "-q",
            "--no-ff",
            "--no-commit",
            "-s",
            "ours",
            "topic",
        ],
    );
    assert!(w.repo.status().unwrap().is_clean());
    w.advance_remote("main", 1);
    w.advance_remote("develop", 1);
    let before = w.hash("main");
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Hold(Hold::InProgress));
    assert_eq!(*outcome(&r, "develop"), Outcome::Pulled);
    assert_eq!(w.hash("main"), before);
    assert!(mine.join(".git/MERGE_HEAD").exists());
}

#[test]
fn rebase_and_bisect_in_progress_hold_their_branch() {
    let w = World::new(&["develop"]);
    let mine = w.mine();
    // main をリベースの途中で止める。HEAD は main を離れるが、終わると main が動く
    let out = try_git(
        &mine,
        &[
            "rebase",
            "-q",
            "--force-rebase",
            "--exec",
            "false",
            "--root",
        ],
    );
    assert!(!out.status.success());
    assert!(mine.join(".git/rebase-merge").exists());
    // develop は別の worktree で二分探索の途中
    let tree = w.dir.path().join("bisect");
    git(&mine, &["worktree", "add", "-q", path(&tree), "develop"]);
    git(&tree, &["bisect", "start"]);
    git(
        &tree,
        &["switch", "-q", "--detach", "--ignore-other-worktrees"],
    );
    w.advance_remote("main", 1);
    w.advance_remote("develop", 1);
    let before = (w.hash("main"), w.hash("develop"));
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "main"), Outcome::Hold(Hold::InProgress));
    assert_eq!(*outcome(&r, "develop"), Outcome::Hold(Hold::InProgress));
    assert_eq!((w.hash("main"), w.hash("develop")), before);
}

#[test]
fn branch_open_in_another_worktree_is_left_alone() {
    let w = World::new(&["feature/search", "feature/stock", "develop"]);
    let mine = w.mine();
    let tree = w.dir.path().join("別の作業場所");
    git(
        &mine,
        &["worktree", "add", "-q", path(&tree), "feature/search"],
    );
    let latest = w.dir.path().join("latest");
    git(
        &mine,
        &["worktree", "add", "-q", path(&latest), "feature/stock"],
    );
    w.advance_remote("main", 1);
    w.advance_remote("feature/search", 1);
    w.advance_remote("develop", 1);
    let before = w.hash("feature/search");
    // 画面の ▼ のメニューも、遅れているブランチの理由にこの印を使う
    let refs = w.repo.refs().unwrap();
    assert!(
        refs.find("refs/heads/feature/search")
            .unwrap()
            .other_worktree
    );
    assert!(!refs.find("refs/heads/main").unwrap().other_worktree);
    assert!(!refs.find("refs/heads/develop").unwrap().other_worktree);

    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(
        *outcome(&r, "feature/search"),
        Outcome::Hold(Hold::OtherWorktree)
    );
    // 別の worktree で開いていても、遅れていなければ要確認にしない
    assert_eq!(*outcome(&r, "feature/stock"), Outcome::UpToDate);
    assert_eq!(*outcome(&r, "develop"), Outcome::Pulled);
    assert_eq!(w.hash("feature/search"), before);
    assert!(Repo::open(&tree).unwrap().status().unwrap().is_clean());

    // worktree の側から実行すると、開いているブランチが入れ替わる
    w.advance_remote("main", 1);
    let main = w.hash("main");
    let r = Repo::open(&tree).unwrap().pull_all_branches().unwrap();
    assert_eq!(*outcome(&r, "feature/search"), Outcome::Pulled);
    assert_eq!(*outcome(&r, "main"), Outcome::Hold(Hold::OtherWorktree));
    assert_eq!(w.hash("main"), main);
    assert!(tree.join("remote-feature-search-0.txt").exists());
}

#[test]
fn detached_head_still_pulls_the_other_branches() {
    let w = World::new(&["develop"]);
    git(&w.mine(), &["switch", "-q", "--detach"]);
    w.advance_remote("main", 1);
    w.advance_remote("develop", 1);
    let head = w.hash("HEAD");
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(r.pulled().count(), 2);
    assert_eq!(w.hash("HEAD"), head);
    assert!(w.repo.status().unwrap().is_clean());
}

#[test]
fn nothing_moves_when_fetch_fails() {
    let w = World::new(&["develop"]);
    let mine = w.mine();
    // 前のフェッチで遅れていることは分かっているが、今は届かない
    w.advance_remote("main", 1);
    w.advance_remote("develop", 1);
    git(&mine, &["fetch", "-q"]);
    git(&mine, &["branch", "-q", "--no-track", "memo", "main"]);
    let missing = w.dir.path().join("missing.git");
    git(&mine, &["remote", "set-url", "origin", path(&missing)]);
    let before = (w.hash("main"), w.hash("develop"));

    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(r.fetch_failures.len(), 1);
    assert_eq!(r.fetch_failures[0].remote, "origin");
    assert!(!r.fetch_failures[0].message.is_empty());
    for name in ["main", "develop"] {
        assert_eq!(*outcome(&r, name), Outcome::Unknown("origin".into()));
    }
    assert_eq!(*outcome(&r, "memo"), Outcome::Skip(Skip::NoUpstream));
    assert_eq!(r.pulled().count(), 0);
    assert_eq!((w.hash("main"), w.hash("develop")), before);
}

#[test]
fn one_failing_remote_does_not_stop_the_others() {
    let w = World::new(&["develop"]);
    let mine = w.mine();
    let root = w.dir.path();
    git(root, &["clone", "-q", "--bare", "origin.git", "fork.git"]);
    git(
        &mine,
        &["remote", "add", "チーム/fork", path(&root.join("fork.git"))],
    );
    git(&mine, &["fetch", "-q", "チーム/fork"]);
    git(
        &mine,
        &[
            "branch",
            "-q",
            "--track",
            "from-fork",
            "チーム/fork/develop",
        ],
    );
    w.advance_remote("main", 1);
    w.advance_remote("develop", 2);
    fs::rename(root.join("fork.git"), root.join("fork-gone.git")).unwrap();
    // 追跡していないリモートは、届かなくても関係がない
    git(&mine, &["remote", "add", "unused", "missing.git"]);
    let before = w.hash("from-fork");

    let r = w.repo.pull_all_branches().unwrap();
    let failed: Vec<_> = r.fetch_failures.iter().map(|f| &f.remote).collect();
    assert_eq!(failed, ["チーム/fork"]);
    assert_eq!(
        *outcome(&r, "from-fork"),
        Outcome::Unknown("チーム/fork".into())
    );
    assert_eq!(*outcome(&r, "main"), Outcome::Pulled);
    assert_eq!(*outcome(&r, "develop"), Outcome::Pulled);
    assert_eq!(w.hash("from-fork"), before);
}

#[test]
fn mirror_fetch_settings_never_overwrite_local_branches() {
    let w = World::new(&["develop"]);
    let mine = w.mine();
    git(&mine, &["switch", "-q", "develop"]);
    commit(&mine, "local.txt", "手元だけのコミット");
    git(&mine, &["switch", "-q", "main"]);
    git(
        &mine,
        &[
            "config",
            "--add",
            "remote.origin.fetch",
            "+refs/heads/*:refs/heads/*",
        ],
    );
    w.advance_remote("develop", 1);
    let before = w.hash("develop");
    let r = w.repo.pull_all_branches().unwrap();
    assert_eq!(r.fetch_failures.len(), 1);
    assert_eq!(w.hash("develop"), before);
}

#[test]
fn branch_moved_by_another_operation_is_not_overwritten() {
    let w = World::new(&["develop"]);
    let mine = w.mine();
    w.advance_remote("main", 1);
    w.advance_remote("develop", 2);
    git(&mine, &["fetch", "-q"]);
    let states = w.repo.branch_states().unwrap();
    let state = |name: &str| states.iter().find(|s| s.full_name == name).unwrap();

    // 状態を読んだあとで、ほかの操作がブランチを動かした
    git(&mine, &["branch", "-f", "develop", "origin/develop~1"]);
    let moved = w.hash("develop");
    assert_eq!(
        w.repo.advance_branch(state("refs/heads/develop")).unwrap(),
        Outcome::Hold(Hold::Moved)
    );
    assert_eq!(w.hash("develop"), moved);

    // 状態を読んだあとで、別のブランチへ切り替えた
    git(&mine, &["switch", "-q", "develop"]);
    let main = w.hash("main");
    assert_eq!(
        w.repo.advance_branch(state("refs/heads/main")).unwrap(),
        Outcome::Hold(Hold::Moved)
    );
    assert_eq!((w.hash("main"), w.hash("develop")), (main, moved));

    // 状態を読んだあとで、消した
    git(&mine, &["branch", "-q", "-D", "main"]);
    assert_eq!(
        w.repo.advance_branch(state("refs/heads/main")).unwrap(),
        Outcome::Hold(Hold::Moved)
    );
    assert!(!w.branch_names().contains("refs/heads/main"));
}

#[test]
fn a_locked_branch_reports_the_reason_and_the_rest_continue() {
    let w = World::new(&["develop", "fix/tax"]);
    w.advance_remote("develop", 1);
    w.advance_remote("fix/tax", 1);
    // ほかの git が develop を書き換えている最中
    fs::write(w.mine().join(".git/refs/heads/develop.lock"), "").unwrap();
    let before = w.hash("develop");
    let r = w.repo.pull_all_branches().unwrap();
    assert!(
        matches!(outcome(&r, "develop"), Outcome::Hold(Hold::Failed(m)) if m.contains("lock")),
        "{r:?}"
    );
    assert_eq!(*outcome(&r, "fix/tax"), Outcome::Pulled);
    assert_eq!(w.hash("develop"), before);
}

#[test]
fn empty_repository_has_nothing_to_pull() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let r = Repo::open(dir.path()).unwrap().pull_all_branches().unwrap();
    assert_eq!(r, PullAllReport::default());
}
