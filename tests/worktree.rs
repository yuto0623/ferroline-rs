//! worktree の作成と削除を、一時フォルダのリポジトリで確かめる。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use ferroline::git::Repo;
use ferroline::git::undo::Kind;
use ferroline::git::worktree::{Added, Removal, Removed, Stays};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output();
    let out = out.unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn set_up(p: &Path) {
    git(p, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "tester@example.invalid"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        git(p, &["config", k, v]);
    }
}

fn commit(p: &Path, name: &str, body: &str) -> String {
    fs::write(p.join(name), body).unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", name]);
    git(p, &["rev-parse", "HEAD"])
}

/// `site`（main）と、ブランチ hotfix・other。隣にフォルダを作れるよう、1 つ中に置く。
fn site() -> (tempfile::TempDir, PathBuf, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("site");
    fs::create_dir(&p).unwrap();
    set_up(&p);
    fs::write(p.join(".gitignore"), "secret/\n*.env\n").unwrap();
    commit(&p, "a.txt", "1\n");
    git(&p, &["branch", "hotfix"]);
    git(&p, &["branch", "other"]);
    let repo = Repo::open(&p).unwrap();
    (dir, p, repo)
}

fn go() -> AtomicBool {
    AtomicBool::new(false)
}

fn add(repo: &Repo, at: &Path, branch: &str) {
    let added = repo.add_worktree(at, branch, &go()).unwrap();
    assert!(matches!(added, Some(Added::Done)), "{added:?}");
}

fn look(repo: &Repo, at: &Path) -> Removal {
    repo.worktree_removal(at, &go()).unwrap().unwrap()
}

fn listed(p: &Path) -> usize {
    git(p, &["worktree", "list"]).lines().count()
}

#[test]
fn a_branch_opens_beside_and_goes_away() {
    let (dir, p, repo) = site();
    assert!(repo.worktrees().unwrap().is_empty());
    let at = dir.path().join("日本語 の場所");
    add(&repo, &at, "hotfix");
    assert_eq!(git(&at, &["branch", "--show-current"]), "hotfix");
    assert_eq!(git(&p, &["branch", "--show-current"]), "main");

    let all = repo.worktrees().unwrap();
    assert_eq!(all.len(), 2);
    assert!(all[0].main && all[1].branch.as_deref() == Some("hotfix"));
    // 一覧から来る場所でも、同じ worktree だと分かる
    let r = look(&repo, &all[1].path);
    assert_eq!((r.stays, r.ignored.len()), (None, 0));
    let done = repo.remove_worktree(&all[1].path, &[], &go()).unwrap();
    assert_eq!(done, Some(Removed::Done));
    assert!(!at.exists() && listed(&p) == 1);
    // ブランチは残る
    git(&p, &["rev-parse", "--verify", "hotfix"]);
}

#[test]
fn existing_folders_and_open_branches_are_left_alone() {
    let (dir, p, repo) = site();
    let at = dir.path().join("there");
    fs::create_dir(&at).unwrap();
    fs::write(at.join("mine.txt"), "x").unwrap();
    assert!(repo.add_worktree(&at, "hotfix", &go()).is_err());
    assert_eq!(fs::read_to_string(at.join("mine.txt")).unwrap(), "x");

    // もう開いているブランチでは失敗し、作ったフォルダも登録も残さない
    let again = dir.path().join("again");
    assert!(repo.add_worktree(&again, "main", &go()).is_err());
    assert!(!again.exists() && listed(&p) == 1);

    // 別の worktree で開いているブランチは、切り替えも削除もできない
    let side = dir.path().join("side");
    add(&repo, &side, "hotfix");
    assert!(repo.checkout_branch("hotfix").is_err());
    assert!(repo.delete_branch("hotfix", true).is_err());
    assert_eq!(git(&side, &["branch", "--show-current"]), "hotfix");
}

#[test]
fn cancelling_leaves_nothing_behind() {
    let (dir, p, repo) = site();
    let at = dir.path().join("side");
    let stop = AtomicBool::new(true);
    assert!(repo.add_worktree(&at, "hotfix", &stop).unwrap().is_none());
    assert!(!at.exists() && listed(&p) == 1);
    let admin = p.join(".git/worktrees");
    assert!(!admin.exists() || fs::read_dir(admin).unwrap().next().is_none());
    // もう一度作れる
    add(&repo, &at, "hotfix");
    assert!(repo.worktree_removal(&at, &stop).unwrap().is_none());
    assert!(repo.remove_worktree(&at, &[], &stop).unwrap().is_none());
    assert!(at.join("a.txt").exists());
}

#[test]
fn a_failing_hook_does_not_throw_the_folder_away() {
    let (dir, p, repo) = site();
    fs::create_dir_all(p.join(".git/hooks")).unwrap();
    let hook = "#!/bin/sh\necho hook-says-no >&2\nexit 1\n";
    fs::write(p.join(".git/hooks/post-checkout"), hook).unwrap();
    let at = dir.path().join("side");
    let Some(Added::Trouble(e)) = repo.add_worktree(&at, "hotfix", &go()).unwrap() else {
        panic!("フックの失敗が伝わらない");
    };
    assert!(e.message.contains("hook-says-no"), "{}", e.message);
    assert!(at.join("a.txt").exists() && listed(&p) == 2);
}

#[test]
fn work_that_is_not_in_git_is_never_removed() {
    let (dir, _p, repo) = site();
    let at = dir.path().join("side");
    add(&repo, &at, "hotfix");
    let refused = |want: &dyn Fn(&Stays) -> bool| {
        let r = look(&repo, &at);
        let why = r.stays.clone().unwrap();
        assert!(want(&why), "{why:?}");
        let end = repo.remove_worktree(&at, &[], &go()).unwrap();
        assert_eq!(end, Some(Removed::Changed(Box::new(r))));
        assert!(at.join("a.txt").exists());
    };
    let changed = |files: &'static [&'static str]| move |s: &Stays| matches!(s, Stays::Changed(f) if f == files);

    // 変更・ステージだけ・追加していないファイル
    fs::write(at.join("a.txt"), "2\n").unwrap();
    refused(&changed(&["a.txt"]));
    git(&at, &["add", "a.txt"]);
    fs::write(at.join("a.txt"), "1\n").unwrap();
    refused(&changed(&["a.txt"]));
    git(&at, &["reset", "-q", "--hard"]);
    fs::write(at.join("メモ.txt"), "x").unwrap();
    refused(&changed(&["メモ.txt"]));
    fs::remove_file(at.join("メモ.txt")).unwrap();

    // `git status` に出ない変更
    git(&at, &["update-index", "--skip-worktree", "a.txt"]);
    assert_eq!(look(&repo, &at).stays, None);
    fs::write(at.join("a.txt"), "hidden\n").unwrap();
    refused(&changed(&["a.txt"]));
    git(&at, &["update-index", "--no-skip-worktree", "a.txt"]);
    git(&at, &["update-index", "--assume-unchanged", "a.txt"]);
    refused(&changed(&["a.txt"]));
    git(&at, &["update-index", "--no-assume-unchanged", "a.txt"]);
    git(&at, &["checkout", "-q", "--", "a.txt"]);

    // どのブランチにもないコミット。ブランチを付ければ消せる
    git(&at, &["switch", "-q", "--detach"]);
    assert_eq!(look(&repo, &at).stays, None);
    commit(&at, "b.txt", "b");
    refused(&|s| *s == Stays::Commits(1));
    git(&at, &["branch", "kept"]);
    assert_eq!(look(&repo, &at).stays, None);

    // 途中のマージ（コンフリクトなし・コミット前）
    git(&at, &["switch", "-q", "hotfix"]);
    git(&at, &["merge", "-q", "--no-ff", "--no-commit", "kept"]);
    refused(&|s| *s == Stays::Busy);
    git(&at, &["merge", "--abort"]);
    // 不具合探しの途中
    git(&at, &["bisect", "start"]);
    refused(&|s| *s == Stays::Busy);
}

#[test]
fn ignored_files_need_an_agreement() {
    let (dir, p, repo) = site();
    let at = dir.path().join("side");
    add(&repo, &at, "hotfix");
    fs::create_dir(at.join("secret")).unwrap();
    fs::write(at.join("secret/key"), "k").unwrap();
    let r = look(&repo, &at);
    assert_eq!(
        (&r.stays, r.ignored.as_slice()),
        (&None, &["secret/".to_string()][..])
    );
    // 見ていないものは消さない
    let end = repo.remove_worktree(&at, &[], &go()).unwrap();
    assert!(matches!(end, Some(Removed::Changed(_))));
    fs::write(at.join("local.env"), "T=1").unwrap();
    let end = repo.remove_worktree(&at, &r.ignored, &go()).unwrap();
    assert!(matches!(end, Some(Removed::Changed(n)) if n.ignored.len() == 2));
    assert!(at.join("secret/key").exists() && at.join("local.env").exists());

    let agreed = look(&repo, &at).ignored;
    let end = repo.remove_worktree(&at, &agreed, &go()).unwrap();
    assert_eq!(end, Some(Removed::Done));
    assert!(!at.exists() && listed(&p) == 1);
}

#[test]
fn special_worktrees() {
    let (dir, p, repo) = site();
    let at = dir.path().join("side");
    add(&repo, &at, "hotfix");
    assert_eq!(look(&repo, &p).stays, Some(Stays::Main));
    let there = Repo::open(&at).unwrap();
    assert_eq!(look(&there, &at).stays, Some(Stays::Here));
    // ロック
    git(
        &p,
        &["worktree", "lock", "--reason", "持ち出し中", "../side"],
    );
    assert_eq!(
        look(&repo, &at).stays,
        Some(Stays::Locked("持ち出し中".into()))
    );
    git(&p, &["worktree", "unlock", "../side"]);
    // 同じ場所に別のリポジトリがある
    let aside = dir.path().join("aside");
    fs::rename(&at, &aside).unwrap();
    assert!(repo.worktrees().unwrap()[1].missing);
    fs::create_dir(&at).unwrap();
    set_up(&at);
    commit(&at, "mine", "x");
    assert_eq!(look(&repo, &at).stays, Some(Stays::Replaced));
    assert!(at.join("mine").exists());
    // フォルダがなくなったものは、登録だけを外す。ほかのものの登録には触らない
    let far = dir.path().join("far");
    add(&repo, &far, "other");
    let farther = dir.path().join("farther");
    fs::rename(&far, &farther).unwrap();
    fs::rename(&at, dir.path().join("mine")).unwrap();
    assert_eq!(look(&repo, &at).stays, None);
    assert_eq!(
        repo.remove_worktree(&at, &[], &go()).unwrap(),
        Some(Removed::Done)
    );
    let left = repo.worktrees().unwrap();
    assert!(left.len() == 2 && left[1].branch.as_deref() == Some("other"));
    // ドライブをつなぎ直したときのように、戻せばまた使える
    fs::rename(&farther, &far).unwrap();
    assert!(!repo.worktrees().unwrap()[1].missing);
}

/// 記録の番号は作業フォルダごとに数えるので、押さえておく参照が混ざらないこと。
#[test]
fn undo_is_kept_apart_per_worktree() {
    let (dir, p, repo) = site();
    let at = dir.path().join("side");
    add(&repo, &at, "hotfix");
    let there = Repo::open(&at).unwrap();
    for (r, at) in [(&repo, &p), (&there, &at)] {
        commit(at, "n.txt", &at.to_string_lossy());
        let what = Kind::Amend {
            subject: "n".into(),
        };
        r.recorded(what, |r| r.commit("n", true)).unwrap();
        assert_eq!(r.undo_log().records.len(), 1);
    }
    let own = |at: &Path, prefix: &str| git(at, &["for-each-ref", prefix]).lines().count();
    assert!(own(&p, "refs/ferroline/undo") > 0);
    assert_eq!(own(&p, "refs/worktree"), 0);
    assert!(own(&at, "refs/worktree/ferroline/undo") > 0);
}
