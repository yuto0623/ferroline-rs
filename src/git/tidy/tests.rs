//! 整理の結果と、やめたときに始める前とまったく同じになることを、一時リポジトリで確かめる。

use std::cell::Cell;
use std::fs;
use std::path::Path;

use super::super::undo::Settled;
use super::super::undo::tests::{everything, git};
use super::*;

thread_local! {
    /// 止める場所と、落ちた（後始末をしない）ことにするか
    static FAIL: Cell<Option<(&'static str, bool)>> = const { Cell::new(None) };
}

pub(super) fn fail_point(at: &str) -> GitResult<()> {
    match FAIL.get() {
        Some((want, crash)) if want == at => {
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

fn write(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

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

/// 古い順に base, m1, m2, m3, m4, m5。
///
/// - m1: a.txt の 1 行目（メッセージは複数行で、`#` と `-` で始まる行がある。作者は別の人）
/// - m2: b.txt を足す
/// - m3: a.txt の同じ 1 行目（m1 と入れ替えるとぶつかる）
/// - m4: 予約/一覧.txt を足す
/// - m5: b.txt を変える（m2 より前には置けない）
///
/// 手元には、ステージ済み・未ステージ・未追跡・無視のファイルを残しておく。
fn repo() -> (tempfile::TempDir, Repo) {
    static MADE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let made = MADE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        fill(dir.path());
        dir
    });
    let dir = tempfile::tempdir().unwrap();
    copy(made.path(), dir.path());
    let repo = Repo::open(dir.path()).unwrap();
    (dir, repo)
}

const M1: &str = "-- 件名 1\n\n# 見出し\n- 箇条書き\n\n本文";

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
    let commit = |message: &str, author: &str| {
        git(p, &["add", "-A"]);
        let m = format!("--message={message}");
        let a = format!("--author={author}");
        let mut args = vec!["commit", "-q", "--cleanup=verbatim", &m, &a];
        args.push("--date=2026-01-02T03:04:05+0530");
        git(p, &args);
    };
    let me = "Tester <tester@example.invalid>";
    write(p, ".gitignore", "*.log\n");
    write(p, "keep.txt", "1\n2\n3\n");
    write(p, "s.txt", "s\n");
    write(p, "a.txt", "0\n2\n3\n");
    commit("base", me);
    write(p, "a.txt", "1\n2\n3\n");
    commit(M1, "青木 みなと <aoki@example.invalid>");
    write(p, "b.txt", "b\n");
    commit("m2", me);
    write(p, "a.txt", "3\n2\n3\n");
    commit("m3\n\n本文 3", me);
    write(p, "予約/一覧.txt", "一覧\n");
    commit("m4", me);
    write(p, "b.txt", "b\nb5\n");
    commit("m5", "Lina Berg <berg@example.invalid>");
    write(p, "s.txt", "s\nステージ済み\n");
    write(p, "staged-new.txt", "新しい\n");
    git(p, &["add", "s.txt", "staged-new.txt"]);
    write(p, "s.txt", "s\nステージ済み\nさらに\n");
    write(p, "keep.txt", "1\n2\n3\n手元の変更\n");
    write(p, "memo.txt", "未追跡\n");
    write(p, "x.log", "無視\n");
}

/// 新しい順の並びに、しかたを付ける。`order` は「m の番号と、しかた」。
fn plan(p: &Path, order: &[(usize, Step)]) -> TidyPlan {
    let all = git(p, &["rev-list", "--reverse", "HEAD"]);
    let all: Vec<&str> = all.lines().collect();
    TidyPlan {
        head: all.last().unwrap().to_string(),
        items: order
            .iter()
            .map(|(m, step)| (all[*m].to_string(), step.clone()))
            .collect(),
        published_ok: false,
    }
}

/// 並べ替え・まとめ・書き直し・削除を全部含む。できあがりは古い順に
/// base, m2+m5, m1（書き直し）, m4。m3 は消す
fn mixed(p: &Path) -> TidyPlan {
    let new = Step::Reword("- 新しい件名\n\n本文 A\n# そのまま\n本文 B".into());
    plan(
        p,
        &[
            (4, Step::Keep),
            (3, Step::Drop),
            (1, new),
            (5, Step::Fold),
            (2, Step::Keep),
        ],
    )
}

/// m1 と m3 を入れ替える。1 件目の m3 と 2 件目の m1 で止まる
fn conflicting(p: &Path) -> TidyPlan {
    plan(
        p,
        &[
            (5, Step::Keep),
            (4, Step::Keep),
            (1, Step::Keep),
            (3, Step::Keep),
            (2, Step::Keep),
        ],
    )
}

fn log(p: &Path) -> Vec<String> {
    let out = git(p, &["log", "--format=%an|%ad|%B%x00", "--date=iso", "HEAD"]);
    let mut all: Vec<String> = out
        .split('\0')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    all.reverse();
    all
}
fn subjects(p: &Path) -> Vec<String> {
    let out = git(p, &["log", "--reverse", "--format=%s", "HEAD"]);
    out.lines().map(str::to_string).collect()
}
fn show(p: &Path, at: &str) -> String {
    git(p, &["show", at])
}

/// 後始末が済んでいるか。
fn no_leftovers(p: &Path) {
    assert!(!p.join(".git/ferroline/tidy.json").exists());
    assert!(!p.join(".git/ferroline/tidy").exists());
    assert_eq!(git(p, &["for-each-ref", "refs/ferroline/tidy"]), "");
    assert!(!p.join(".git/rebase-merge").exists());
}

fn done(r: GitResult<Result<TidyEnd, TidyRefusal>>) -> (usize, usize, bool) {
    match r.unwrap().unwrap() {
        TidyEnd::Done {
            from,
            to,
            left_in_stash,
            ..
        } => (from, to, left_in_stash),
        other => panic!("終わるはず: {other:?}"),
    }
}

fn stopped(r: GitResult<Result<TidyEnd, TidyRefusal>>) -> Option<GitError> {
    match r.unwrap().unwrap() {
        TidyEnd::Stopped(why) => why,
        other => panic!("止まるはず: {other:?}"),
    }
}

/// 手元の変更だけを比べる（コミットとブランチの行を除く）。
fn local(p: &Path) -> String {
    let all = everything(p);
    let (_, status) = all.split_once("== status\n").unwrap();
    let (status, _) = status.split_once("== files\n").unwrap();
    let mut s = status.to_string();
    for f in ["keep.txt", "s.txt", "staged-new.txt", "memo.txt", "x.log"] {
        s += &format!("{f}: {:?}\n", fs::read(p.join(f)).unwrap());
    }
    s
}

#[test]
fn tidies_and_undoes() {
    let (dir, repo) = repo();
    let p = dir.path();
    let (before, mine) = (everything(p), local(p));
    let old = log(p);
    assert_eq!(done(repo.tidy(&mixed(p))), (5, 3, false));
    let new = log(p);
    assert_eq!(new.len(), 4);
    assert_eq!(new[0], old[0]);
    assert_eq!(new[1], old[2], "まとめたら、下のメッセージが残る");
    assert_eq!(
        new[2],
        "青木 みなと|2026-01-02 03:04:05 +0530|- 新しい件名\n\n本文 A\n# そのまま\n本文 B"
    );
    assert_eq!(new[3], old[4]);
    assert_eq!(show(p, "HEAD:b.txt"), "b\nb5\n");
    assert_eq!(show(p, "HEAD~2:b.txt"), "b\nb5\n");
    assert_eq!(show(p, "HEAD:a.txt"), "1\n2\n3\n", "m3 の変更はなくなる");
    assert_eq!(local(p), mine, "手元の変更");
    assert_eq!(git(p, &["stash", "list"]), "");
    no_leftovers(p);

    let id = repo.undo_log().next().unwrap().id;
    repo.undo_plan(id).unwrap().unwrap();
    repo.undo(id).unwrap().unwrap();
    assert_eq!(everything(p), before, "元に戻したあと");
    git(p, &["fsck", "--no-dangling"]);
}

/// どの段階で失敗しても始める前に戻る。どこで落ちても、続けるか、やめるかを選べる。
#[test]
fn survives_failures_and_crashes() {
    let points = [
        "prepared", "stashing", "stashed", "rebasing", "rebased", "messages", "applied", "dropped",
        "restored", "recorded",
    ];
    let (want_log, want_local) = {
        let (dir, repo) = repo();
        done(repo.tidy(&mixed(dir.path())));
        (log(dir.path()), local(dir.path()))
    };
    let check = |at: &'static str| {
        let (dir, repo) = repo();
        let p = dir.path();
        let (before, plan) = (everything(p), mixed(p));
        let started = !matches!(at, "prepared");
        if matches!(at, "prepared" | "stashing" | "stashed" | "rebasing") {
            FAIL.set(Some((at, false)));
            assert!(repo.tidy(&plan).is_err(), "{at}");
            assert_eq!(everything(p), before, "{at} の失敗のあと");
            no_leftovers(p);
        }
        let crash = || {
            FAIL.set(Some((at, true)));
            assert!(repo.tidy(&plan).is_err(), "{at}");
            FAIL.set(None);
            let repo = Repo::open(p).unwrap();
            let now = repo.tidy_progress().map(|t| t.at);
            let broken = TidyAt::Broken { can_continue: true };
            assert_eq!(now, started.then_some(broken), "{at}");
            repo
        };
        let repo = crash();
        if started {
            let refused = repo.tidy(&plan);
            assert_eq!(refused.unwrap().unwrap_err(), TidyRefusal::Unfinished);
        }
        let back = TidyBack::Restored {
            left_in_stash: false,
        };
        assert_eq!(repo.tidy_abort().unwrap(), back, "{at}");
        assert_eq!(everything(p), before, "{at} で落ちて、やめたあと");
        assert!(repo.undo_log().records.is_empty(), "{at}: 記録が残った");
        no_leftovers(p);

        if !started {
            return;
        }
        let repo = crash();
        done(repo.tidy_continue());
        assert_eq!(log(p), want_log, "{at} で落ちて、続けたあと");
        assert_eq!(local(p), want_local, "{at} で落ちて、続けたあと");
        assert_eq!(repo.undo_log().records.len(), 1, "{at}");
        no_leftovers(p);
        let id = repo.undo_log().next().unwrap().id;
        repo.undo(id).unwrap().unwrap();
        assert_eq!(everything(p), before, "{at}: 元に戻したあと");
    };
    std::thread::scope(|s| {
        for at in points {
            s.spawn(move || check(at));
        }
    });
}

/// 途中の整理の印が読めないときに、「途中の整理はない」とみなして控えを消さない。
#[test]
fn unreadable_state_keeps_the_way_back() {
    let (dir, repo) = repo();
    let p = dir.path();
    let (before, plan, file) = (everything(p), mixed(p), repo.tidy_file());
    FAIL.set(Some(("stashed", true)));
    assert!(repo.tidy(&plan).is_err());
    FAIL.set(None);
    let kept = || git(p, &["for-each-ref", "refs/ferroline/tidy"]);
    let (refs, state) = (kept(), fs::read(&file).unwrap());
    assert!(!refs.is_empty());

    // 読めても、中身が分からないとき
    fs::write(&file, "{").unwrap();
    assert!(repo.tidy(&plan).is_err());
    assert_eq!(kept(), refs);
    fs::write(&file, state).unwrap();
    // ほかのソフトが開いているとき
    #[cfg(windows)]
    {
        let held = super::super::undo::tests::hold(&file);
        assert!(repo.tidy(&plan).is_err());
        drop(held);
        assert_eq!(kept(), refs);
    }

    let back = TidyBack::Restored {
        left_in_stash: false,
    };
    assert_eq!(repo.tidy_abort().unwrap(), back);
    assert_eq!(everything(p), before);
    no_leftovers(p);
}

fn resolve(repo: &Repo, name: &str, body: &str) {
    write(repo.root(), name, body);
    repo.mark_resolved(name).unwrap();
}

#[test]
fn conflicts_can_be_resolved() {
    let (dir, repo) = repo();
    let p = dir.path();
    let (before, mine, old) = (everything(p), local(p), log(p));
    assert!(stopped(repo.tidy(&conflicting(p))).is_none());
    let at = |repo: &Repo| match repo.tidy_progress().unwrap().at {
        TidyAt::Stopped {
            done,
            total,
            subject,
            fold,
        } => (done, total, subject, fold),
        other => panic!("{other:?}"),
    };
    assert_eq!(at(&repo), (2, 5, "m3".into(), false));
    let refused = repo.tidy_continue().unwrap().unwrap_err();
    assert_eq!(refused, TidyRefusal::Conflicted);
    // 開き直しても続けられる
    let repo = Repo::open(p).unwrap();
    resolve(&repo, "a.txt", "3\n2\n3\n");
    assert!(stopped(repo.tidy_continue()).is_none());
    assert_eq!(at(&repo), (3, 5, "-- 件名 1".into(), false));
    // もとと同じ中身にすると、変更のないコミットになる。それでも残す
    resolve(&repo, "a.txt", "3\n2\n3\n");
    assert_eq!(done(repo.tidy_continue()), (5, 5, false));
    let want = [&old[0], &old[2], &old[3], &old[1], &old[4], &old[5]];
    assert_eq!(log(p).iter().collect::<Vec<_>>(), want);
    assert_eq!(local(p), mine);
    let id = repo.undo_log().next().unwrap().id;
    repo.undo(id).unwrap().unwrap();
    assert_eq!(everything(p), before);
}

#[test]
fn stopped_tidy_can_be_aborted() {
    let (dir, repo) = repo();
    let p = dir.path();
    let before = everything(p);
    let back = TidyBack::Restored {
        left_in_stash: false,
    };
    stopped(repo.tidy(&conflicting(p)));
    resolve(&repo, "a.txt", "途中まで直した\n");
    assert_eq!(repo.tidy_abort().unwrap(), back);
    assert_eq!(everything(p), before);
    no_leftovers(p);
    // やめている途中で落ちても、もう 1 度やめられる
    for at in ["aborted", "applied", "dropped"] {
        stopped(repo.tidy(&conflicting(p)));
        FAIL.set(Some((at, true)));
        assert!(repo.tidy_abort().is_err());
        FAIL.set(None);
        let repo = Repo::open(p).unwrap();
        let now = repo.tidy_progress().unwrap().at;
        let broken = TidyAt::Broken {
            can_continue: false,
        };
        assert_eq!(now, broken, "{at}");
        assert_eq!(repo.tidy_abort().unwrap(), back, "{at}");
        assert_eq!(everything(p), before, "{at}");
        no_leftovers(p);
    }
}

#[test]
fn skipping_never_folds_into_another_commit() {
    let (dir, repo) = repo();
    let p = dir.path();
    let old = log(p);
    // m2 のあとに m3（ぶつかる）。m3 には m4 と m5 をまとめる
    let order = [
        (1, Step::Drop),
        (5, Step::Fold),
        (4, Step::Fold),
        (3, Step::Keep),
        (2, Step::Keep),
    ];
    stopped(repo.tidy(&plan(p, &order)));
    // m3 を飛ばすと、m4 が独り立ちして、m5 がそこにまとまる
    assert_eq!(done(repo.tidy_skip()), (5, 2, false));
    let want = [&old[0], &old[2], &old[4]];
    assert_eq!(log(p).iter().collect::<Vec<_>>(), want);
    assert_eq!(show(p, "HEAD:b.txt"), "b\nb5\n");
    assert_eq!(show(p, "HEAD:a.txt"), "0\n2\n3\n");
    no_leftovers(p);
}

#[test]
fn conflict_while_folding_keeps_the_message() {
    let (dir, repo) = repo();
    let p = dir.path();
    let old = log(p);
    let order = [
        (1, Step::Drop),
        (5, Step::Keep),
        (4, Step::Fold),
        (3, Step::Fold),
        (2, Step::Keep),
    ];
    stopped(repo.tidy(&plan(p, &order)));
    let at = repo.tidy_progress().unwrap().at;
    assert!(
        matches!(
            at,
            TidyAt::Stopped {
                fold: true,
                done: 2,
                total: 4,
                ..
            }
        ),
        "{at:?}"
    );
    resolve(&repo, "a.txt", "両方\n2\n3\n");
    assert_eq!(done(repo.tidy_continue()), (5, 2, false));
    let want = [&old[0], &old[2], &old[5]];
    assert_eq!(log(p).iter().collect::<Vec<_>>(), want);
    assert_eq!(show(p, "HEAD~1:a.txt"), "両方\n2\n3\n");
    assert_eq!(show(p, "HEAD~1:予約/一覧.txt"), "一覧\n");
}

/// 消したコミットのファイルに手元の変更があると、戻せない。スタッシュに残す。
#[test]
fn colliding_changes_stay_in_the_stash() {
    let (dir, repo) = repo();
    let p = dir.path();
    write(p, "予約/一覧.txt", "一覧\n書き足し\n");
    let before = everything(p);
    let order = [(5, Step::Keep), (4, Step::Drop)];
    assert_eq!(done(repo.tidy(&plan(p, &order))), (2, 1, true));
    assert_eq!(subjects(p).last().unwrap(), "m5");
    assert!(!p.join("予約").exists());
    let list = git(p, &["stash", "list"]);
    assert!(list.contains("コミットの整理の前の変更"), "{list}");
    assert_eq!(show(p, "stash@{0}:予約/一覧.txt"), "一覧\n書き足し\n");
    // 元に戻して、スタッシュを取り出せば、始める前と同じ
    let id = repo.undo_log().next().unwrap().id;
    repo.undo(id).unwrap().unwrap();
    git(p, &["stash", "pop", "-q", "--index"]);
    assert_eq!(everything(p), before);
}

/// 改行コードがそろっていないファイルも、バイト単位で元どおりにする。
#[test]
fn line_endings_come_back() {
    let (dir, repo) = repo();
    let p = dir.path();
    git(p, &["config", "core.autocrlf", "true"]);
    // どれも LF のまま置いてある
    let before = everything(p);
    stopped(repo.tidy(&conflicting(p)));
    repo.tidy_abort().unwrap();
    assert_eq!(everything(p), before, "やめたあと");
    let order = [(5, Step::Keep), (4, Step::Reword("新".into()))];
    done(repo.tidy(&plan(p, &order)));
    let id = repo.undo_log().next().unwrap().id;
    repo.undo(id).unwrap().unwrap();
    assert_eq!(everything(p), before, "元に戻したあと");
}

fn hook(p: &Path, name: &str, body: &str) {
    let path = format!(".git/hooks/{name}");
    write(p, &path, &format!("#!/bin/sh\n{body}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(p.join(path), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn hooks_can_stop_it() {
    let (dir, repo) = repo();
    let p = dir.path();
    let before = everything(p);
    // 直したメッセージを断る。何も変わらない
    hook(p, "commit-msg", "echo だめです >&2; exit 1");
    let why = repo.tidy(&mixed(p)).unwrap().unwrap_err();
    assert!(
        matches!(&why, TidyRefusal::Hook(m) if m.contains("だめです")),
        "{why:?}"
    );
    assert_eq!(everything(p), before);
    // フックが書き足したものは使う
    hook(p, "commit-msg", "echo 'Change-Id: x' >> \"$1\"");
    let order = [(5, Step::Reword("新\n\n本文".into()))];
    done(repo.tidy(&plan(p, &order)));
    assert!(
        log(p)
            .last()
            .unwrap()
            .ends_with("|新\n\n本文\nChange-Id: x")
    );
    let id = repo.undo_log().next().unwrap().id;
    repo.undo(id).unwrap().unwrap();
    fs::remove_file(p.join(".git/hooks/commit-msg")).unwrap();
}

#[test]
fn hooks_can_stop_the_rebase() {
    let (dir, repo) = repo();
    let p = dir.path();
    let before = everything(p);
    // 始めさせないフック
    hook(p, "pre-rebase", "echo 始めません >&2; exit 1");
    let why = repo.tidy(&mixed(p)).unwrap_err();
    assert!(why.message.contains("始めません"), "{why}");
    assert_eq!(everything(p), before);
    no_leftovers(p);
    fs::remove_file(p.join(".git/hooks/pre-rebase")).unwrap();

    // 積む途中で断るフック。直せば続けられ、やめれば元に戻る
    hook(p, "prepare-commit-msg", "echo 途中で失敗 >&2; exit 1");
    let why = stopped(repo.tidy(&mixed(p))).expect("理由がない");
    assert!(why.message.contains("途中で失敗"), "{why}");
    assert!(repo.tidy_continue().is_err());
    assert!(repo.tidy_progress().is_some());
    repo.tidy_abort().unwrap();
    assert_eq!(everything(p), before);
    stopped(repo.tidy(&mixed(p)));
    fs::remove_file(p.join(".git/hooks/prepare-commit-msg")).unwrap();
    assert_eq!(done(repo.tidy_continue()), (5, 3, false));
    assert_eq!(subjects(p), ["base", "m2", "- 新しい件名", "m4"]);
    assert_eq!(show(p, "HEAD:b.txt"), "b\nb5\n");
}

/// 外で動いていたら、上書きしない。
#[test]
fn outside_changes_are_never_overwritten() {
    // 外で中止した。よけた変更は、続けても、やめても戻る
    let (dir, repo) = self::repo();
    let p = dir.path();
    let before = everything(p);
    stopped(repo.tidy(&conflicting(p)));
    git(p, &["rebase", "--abort"]);
    assert_eq!(
        repo.tidy_progress().unwrap().at,
        TidyAt::Broken { can_continue: true }
    );
    repo.tidy_abort().unwrap();
    assert_eq!(everything(p), before);

    // 外で中止して、別のコミットをした。何も変えずに知らせる
    stopped(repo.tidy(&conflicting(p)));
    git(p, &["rebase", "--abort"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "外で足した"]);
    let now = everything(p);
    assert_eq!(
        repo.tidy_continue().unwrap().unwrap_err(),
        TidyRefusal::Moved
    );
    let left = TidyBack::LeftAsIs {
        left_in_stash: true,
    };
    assert_eq!(repo.tidy_abort().unwrap(), left);
    assert_eq!(everything(p), now);
    no_leftovers(p);
    git(p, &["reset", "-q", "--hard", "HEAD~1"]);
    git(p, &["stash", "pop", "-q", "--index"]);
    assert_eq!(everything(p), before);

    // 積み終わったところで落ちたあと、手元で書いたものは消さない
    FAIL.set(Some(("messages", true)));
    assert!(repo.tidy(&mixed(p)).is_err());
    FAIL.set(None);
    write(p, "a.txt", "落ちたあとに書いた\n");
    let kept = TidyBack::Restored {
        left_in_stash: true,
    };
    assert_eq!(repo.tidy_abort().unwrap(), kept);
    assert_eq!(show(p, "stash@{0}:a.txt"), "落ちたあとに書いた\n");
    git(p, &["stash", "drop", "-q"]);
    assert_eq!(everything(p), before);
}

#[test]
fn refuses_what_it_cannot_do() {
    let (dir, repo) = repo();
    let p = dir.path();
    let hash = |r: &str| git(p, &["rev-parse", r]).trim().to_string();
    let range = |r: &str| repo.tidy_range(&hash(r)).unwrap();
    let same = |what: &str, f: &dyn Fn() -> TidyRefusal| {
        let before = everything(p);
        let why = f();
        assert_eq!(everything(p), before, "{what}: 断ったのに変わった");
        no_leftovers(p);
        why
    };
    // 範囲
    let ok = range("HEAD~2").unwrap();
    assert_eq!((ok.commits.len(), ok.published), (3, 3));
    assert_eq!((ok.below, ok.uncommitted), (Below::More, 3));
    assert_eq!(ok.commits[0].author, "Lina Berg");
    assert_eq!(range("HEAD~4").unwrap().commits[4].message, M1);
    assert_eq!(range("HEAD~5"), Err(TidyRefusal::Root));
    // プッシュ済みは、鍵を付けて続けて見せる
    git(p, &["update-ref", "refs/remotes/origin/main", "HEAD~2"]);
    let sent = hash("HEAD~2");
    let r = range("HEAD~1").unwrap();
    assert_eq!((r.commits.len(), r.published, r.below), (5, 2, Below::Root));
    let order = [
        (5, Step::Keep),
        (4, Step::Keep),
        (3, Step::Reword("新".into())),
    ];
    let mut touch = plan(p, &order);
    let why = same("プッシュ済み", &|| {
        repo.tidy(&touch).unwrap().unwrap_err()
    });
    assert_eq!(why, TidyRefusal::Published);
    touch.published_ok = true;
    assert_eq!(done(repo.tidy(&touch)), (3, 3, false));
    assert_eq!(
        hash("refs/remotes/origin/main"),
        sent,
        "勝手にプッシュしない"
    );
    git(p, &["update-ref", "-d", "refs/remotes/origin/main"]);

    // 手順
    let bad = |order: &[(usize, Step)]| {
        let plan = plan(p, order);
        same("手順", &|| repo.tidy(&plan).unwrap().unwrap_err())
    };
    assert_eq!(
        bad(&[(5, Step::Keep), (4, Step::Keep)]),
        TidyRefusal::BadPlan
    );
    assert_eq!(
        bad(&[(5, Step::Drop), (4, Step::Drop)]),
        TidyRefusal::BadPlan
    );
    assert_eq!(bad(&[(5, Step::Fold)]), TidyRefusal::BadPlan);
    assert_eq!(
        bad(&[(5, Step::Fold), (4, Step::Drop)]),
        TidyRefusal::BadPlan
    );
    assert_eq!(
        bad(&[(5, Step::Reword(" \n".into()))]),
        TidyRefusal::EmptyMessage
    );
    assert_eq!(bad(&[(5, Step::Keep), (3, Step::Drop)]), TidyRefusal::Moved);
    let mut old = plan(p, &[(5, Step::Reword("x".into()))]);
    old.head = hash("HEAD~1");
    let why = same("動いた", &|| repo.tidy(&old).unwrap().unwrap_err());
    assert_eq!(why, TidyRefusal::Moved);

    // 手元のファイル
    let drop4 = plan(p, &[(5, Step::Keep), (4, Step::Drop)]);
    git(p, &["rm", "-q", "--cached", "予約/一覧.txt"]);
    let why = same("未追跡", &|| repo.tidy(&drop4).unwrap().unwrap_err());
    assert_eq!(why, TidyRefusal::InTheWay(vec!["予約/一覧.txt".into()]));
    git(p, &["add", "予約"]);
    write(p, "later.txt", "x\n");
    git(p, &["add", "-N", "later.txt"]);
    let why = same("add -N", &|| repo.tidy(&drop4).unwrap().unwrap_err());
    assert_eq!(why, TidyRefusal::IntentToAdd(vec!["later.txt".into()]));
    git(p, &["reset", "-q", "later.txt"]);

    // 署名
    let head = hash("HEAD");
    let raw = git(p, &["cat-file", "commit", "HEAD"]);
    let signed = raw.replacen(
        "\n\n",
        "\ngpgsig -----BEGIN PGP SIGNATURE-----\n x\n -----END PGP SIGNATURE-----\n\n",
        1,
    );
    let signed = repo.run_with_input(
        ["hash-object", "-t", "commit", "-w", "--stdin"],
        Some(&signed),
    );
    let signed = signed.unwrap().trim().to_string();
    git(p, &["update-ref", "refs/heads/main", &signed]);
    assert_eq!(range("HEAD"), Err(TidyRefusal::Signed));
    let why = same("署名", &|| {
        let plan = plan(p, &[(5, Step::Reword("x".into()))]);
        repo.tidy(&plan).unwrap().unwrap_err()
    });
    assert_eq!(why, TidyRefusal::Signed);
    git(p, &["update-ref", "refs/heads/main", &head]);
    git(p, &["config", "commit.gpgsign", "true"]);
    assert_eq!(range("HEAD"), Err(TidyRefusal::Signing));
    git(p, &["config", "commit.gpgsign", "false"]);
}

#[test]
fn refuses_during_other_work() {
    let (dir, repo) = repo();
    let p = dir.path();
    let head = git(p, &["rev-parse", "HEAD"]).trim().to_string();
    let range = |repo: &Repo| repo.tidy_range(&head).unwrap();
    let edit = || plan(p, &[(5, Step::Reword("x".into()))]);
    let refused = |want: TidyRefusal| {
        assert_eq!(range(&repo).unwrap_err(), want);
        assert_eq!(repo.tidy(&edit()).unwrap().unwrap_err(), want);
    };
    // 別の worktree で同じブランチ
    let other = tempfile::tempdir().unwrap();
    let path = other.path().join("w");
    let path = path.to_str().unwrap();
    git(p, &["worktree", "add", "-q", "-f", path, "main"]);
    refused(TidyRefusal::OtherWorktree("main".into()));
    git(p, &["worktree", "remove", "--force", path]);
    // bisect・マージの途中・detached
    git(p, &["bisect", "start"]);
    refused(TidyRefusal::Bisecting);
    git(p, &["bisect", "reset"]);
    fs::write(p.join(".git/MERGE_HEAD"), format!("{head}\n")).unwrap();
    refused(TidyRefusal::InProgress);
    fs::remove_file(p.join(".git/MERGE_HEAD")).unwrap();
    git(p, &["switch", "-q", "--detach"]);
    refused(TidyRefusal::Detached);
    git(p, &["switch", "-q", "main"]);
    // マージより下・別のブランチ
    let make = |args: &[&str]| {
        let args = [&["commit-tree", "-m", "x"], args].concat();
        git(p, &args).trim().to_string()
    };
    let side = make(&["-p", "HEAD~1", "HEAD~1^{tree}"]);
    let side_range = repo.tidy_range(&side).unwrap();
    assert_eq!(side_range.unwrap_err(), TidyRefusal::NotOnBranch);
    let merge = make(&["-p", "HEAD", "-p", &side, "HEAD^{tree}"]);
    git(p, &["update-ref", "refs/heads/main", &merge]);
    assert_eq!(range(&repo).unwrap_err(), TidyRefusal::Merge);
    let mut old = edit();
    old.items[0].1 = Step::Drop;
    let why = repo.tidy(&old).unwrap().unwrap_err();
    assert_eq!(why, TidyRefusal::Moved);
}

/// 整理の途中で「元に戻す」と、その逆はできない。
#[test]
fn does_not_mix_with_undo() {
    let (dir, repo) = repo();
    let p = dir.path();
    let order = [(5, Step::Reword("新".into()))];
    done(repo.tidy(&plan(p, &order)));
    let id = repo.undo_log().next().unwrap().id;
    stopped(repo.tidy(&conflicting(p)));
    assert!(repo.undo(id).unwrap().is_err());
    repo.tidy_abort().unwrap();
    repo.undo(id).unwrap().unwrap();
    assert_eq!(repo.undo_rollback().unwrap(), Settled::LeftAsIs);
    assert_eq!(subjects(p).last().unwrap(), "m5");
}
