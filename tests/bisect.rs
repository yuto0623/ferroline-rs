//! 不具合探し（bisect）を、一時フォルダのリポジトリで確かめる。

use std::fs;
use std::path::Path;
use std::process::Command;

use ferroline::git::Repo;
use ferroline::git::bisect::{At, BisectRefusal as Why, Mark, steps};
use ferroline::git::ops::InProgress;
use ferroline::git::undo::Kind;

fn try_git(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("git").current_dir(dir).args(args).output();
    let out = out.unwrap();
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    (
        out.status.success(),
        if text.is_empty() { err } else { text },
    )
}

fn git(dir: &Path, args: &[&str]) -> String {
    let (ok, text) = try_git(dir, args);
    assert!(ok, "git {args:?}: {text}");
    text
}

fn commit(p: &Path, name: &str, body: &str) -> String {
    fs::write(p.join(name), body).unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", name]);
    git(p, &["rev-parse", "HEAD"])
}

/// `n` 個のコミットが 1 列に並ぶ main。`n.txt` に番号が入っている。古い順。
fn line(n: usize) -> (tempfile::TempDir, Repo, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "tester@example.invalid"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        git(p, &["config", k, v]);
    }
    let all = (0..n)
        .map(|i| commit(p, "n.txt", &format!("{i}\n")))
        .collect();
    let repo = Repo::open(p).unwrap();
    (dir, repo, all)
}

fn head(p: &Path) -> String {
    git(p, &["rev-parse", "HEAD"])
}
fn on(p: &Path) -> String {
    try_git(p, &["symbolic-ref", "-q", "--short", "HEAD"]).1
}
fn testing(repo: &Repo) -> (String, usize) {
    match repo.bisect().unwrap().unwrap().at {
        At::Testing {
            commit,
            suspects,
            away: false,
        } => (commit, suspects.len()),
        at => panic!("{at:?}"),
    }
}
fn all_state(p: &Path) -> [String; 4] {
    [
        head(p),
        on(p),
        git(p, &["status", "--porcelain"]),
        git(p, &["for-each-ref"]),
    ]
}

#[test]
fn halving_finds_the_culprit_and_returns() {
    let (d, repo, all) = line(19);
    let p = d.path();
    git(p, &["tag", "v1", &all[0]]);
    git(p, &["tag", "-a", "v2", "-m", "注釈", &all[3]]);
    let choices = repo.bisect_choices(&all[18]).unwrap().unwrap();
    assert_eq!(
        (choices.bad.hash.as_str(), choices.back.as_str()),
        (all[18].as_str(), "main")
    );
    let tags: Vec<_> = choices
        .good
        .iter()
        .filter_map(|c| c.tag.clone().zip(Some(c.hash.clone())))
        .collect();
    assert_eq!(tags.len(), 2);
    assert!(
        tags.contains(&("v2".into(), all[3].clone())),
        "注釈付きのタグはコミットを指す"
    );
    assert!(tags.contains(&("v1".into(), all[0].clone())));
    assert!(choices.good.iter().all(|c| c.hash != all[18]));
    assert_eq!(repo.bisect_count(&all[18], &all[0]).unwrap(), Ok(18));
    assert_eq!(steps(18), 5);

    let undo = repo.undo_log();
    repo.bisect_start(&all[18], &all[0]).unwrap().unwrap();
    // 7 番目のコミットで不具合が入ったことにする
    let mut n = 0;
    let found = loop {
        // 開き直しても同じように続けられる
        let repo = Repo::open(p).unwrap();
        let b = repo.bisect().unwrap().unwrap();
        assert_eq!((b.start.name.as_str(), b.start.is_branch), ("main", true));
        match b.at {
            At::Found(h) => break h,
            At::Testing { commit, away, .. } => {
                assert!(!away && commit == head(p));
                let i = all.iter().position(|h| *h == commit).unwrap();
                let mark = if i >= 7 { Mark::Bad } else { Mark::Good };
                repo.bisect_mark(&commit, mark).unwrap().unwrap();
                n += 1;
            }
            at => panic!("{at:?}"),
        }
    };
    assert_eq!(found, all[7]);
    assert!(n <= 5, "{n} 回かかった");
    // 見つかったあとに答えても、壊さない
    assert_eq!(
        repo.bisect_mark(&found, Mark::Good).unwrap(),
        Err(Why::Moved)
    );
    repo.bisect_end(false).unwrap().unwrap();
    assert_eq!((on(p).as_str(), head(p)), ("main", all[18].clone()));
    assert_eq!(repo.bisect().unwrap(), None);
    assert_eq!(git(p, &["for-each-ref", "refs/bisect"]), "");
    assert_eq!(repo.undo_log(), undo, "「元に戻す」に記録した");
    // もう終わっている
    assert_eq!(repo.bisect_end(false).unwrap(), Err(Why::Moved));
}

#[test]
fn it_never_starts_over_unfinished_work() {
    let (d, repo, all) = line(6);
    let p = d.path();
    let refuses = |why: Why| {
        let before = all_state(p);
        assert_eq!(repo.bisect_choices(&all[5]).unwrap(), Err(why.clone()));
        assert_eq!(repo.bisect_start(&all[5], &all[0]).unwrap(), Err(why));
        assert_eq!(all_state(p), before);
        assert!(!repo.is_bisecting());
    };
    // 書きかけの変更（ステージ済みも、していないものも）
    fs::write(p.join("n.txt"), "書きかけ\n").unwrap();
    refuses(Why::Changed(vec!["n.txt".into()]));
    git(p, &["add", "-A"]);
    refuses(Why::Changed(vec!["n.txt".into()]));
    git(p, &["reset", "-q", "--hard"]);
    // マージの途中
    git(p, &["switch", "-qc", "topic", "HEAD~1"]);
    commit(p, "n.txt", "topic\n");
    git(p, &["switch", "-q", "main"]);
    assert!(!try_git(p, &["merge", "topic"]).0);
    refuses(Why::InProgress);
    git(p, &["merge", "--abort"]);
    // `--squash` のコンフリクトは、途中の印が残らない
    assert!(!try_git(p, &["merge", "--squash", "topic"]).0);
    refuses(Why::Conflicted);
    git(p, &["reset", "-q", "--hard"]);
    // 順番が逆・同じ・別の枝
    for (bad, good) in [(0, 5), (3, 3)] {
        let end = repo.bisect_start(&all[bad], &all[good]).unwrap();
        assert_eq!(end, Err(Why::NotOlder));
    }
    assert_eq!(
        repo.bisect_choices(&all[0]).unwrap(),
        Err(Why::NothingOlder)
    );
    let other = git(p, &["rev-parse", "topic"]);
    assert_eq!(
        repo.bisect_count(&all[5], &other).unwrap(),
        Err(Why::NotOlder)
    );
    // 2 つ目は始めない
    repo.bisect_start(&all[5], &all[0]).unwrap().unwrap();
    let at = head(p);
    assert_eq!(
        repo.bisect_start(&all[4], &all[1]).unwrap(),
        Err(Why::Already)
    );
    assert_eq!(head(p), at);
}

#[test]
fn files_outside_git_are_never_overwritten() {
    let (d, repo, mut all) = line(3);
    let p = d.path();
    // 途中のコミットだけにあり、今は無視している設定ファイル
    commit(p, "secret.env", "昔の値\n");
    git(p, &["rm", "-q", "secret.env"]);
    fs::write(p.join(".gitignore"), "secret.env\nout/\n").unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "ignore"]);
    for i in 0..4 {
        all.push(commit(p, "n.txt", &format!("later {i}\n")));
    }
    let bad = head(p);
    fs::write(p.join("secret.env"), "今の値\n").unwrap();
    let why = Why::InTheWay(vec!["secret.env".into()]);
    assert_eq!(repo.bisect_start(&bad, &all[0]).unwrap(), Err(why.clone()));
    assert_eq!((on(p).as_str(), repo.is_bisecting()), ("main", false));
    assert_eq!(
        fs::read_to_string(p.join("secret.env")).unwrap(),
        "今の値\n"
    );
    // じゃまにならないファイルは、あってもよい
    fs::remove_file(p.join("secret.env")).unwrap();
    fs::create_dir(p.join("out")).unwrap();
    fs::write(p.join("out/a"), "x").unwrap();
    fs::write(p.join("memo"), "x").unwrap();
    repo.bisect_start(&bad, &all[0]).unwrap().unwrap();
    // 調べている間にできたファイルも守る
    if !p.join("secret.env").exists() {
        fs::write(p.join("secret.env"), "試した値\n").unwrap();
        let (now, _) = testing(&repo);
        let before = all_state(p);
        assert_eq!(repo.bisect_mark(&now, Mark::Bad).unwrap(), Err(why));
        assert_eq!(all_state(p), before, "答えを残したまま止まった");
        fs::remove_file(p.join("secret.env")).unwrap();
    }
    repo.bisect_end(false).unwrap().unwrap();
    assert_eq!(on(p), "main");
    assert!(p.join("out/a").exists() && p.join("memo").exists());
}

#[test]
fn edits_made_while_testing_are_kept() {
    let (d, repo, all) = line(9);
    let p = d.path();
    repo.bisect_start(&all[8], &all[0]).unwrap().unwrap();
    let (now, _) = testing(&repo);
    fs::write(p.join("n.txt"), "試し\n").unwrap();
    let before = all_state(p);
    let why = Why::Changed(vec!["n.txt".into()]);
    for mark in [Mark::Good, Mark::Bad, Mark::Skip] {
        assert_eq!(repo.bisect_mark(&now, mark).unwrap(), Err(why.clone()));
    }
    assert_eq!(repo.bisect_end(false).unwrap(), Err(why));
    assert_eq!(all_state(p), before);
    assert_eq!(fs::read_to_string(p.join("n.txt")).unwrap(), "試し\n");
    git(p, &["checkout", "--", "n.txt"]);
    // 移っても変わらないファイルなら、そのまま持っていける
    fs::write(p.join("memo"), "メモ\n").unwrap();
    git(p, &["add", "memo"]);
    repo.bisect_mark(&now, Mark::Good).unwrap().unwrap();
    repo.bisect_end(false).unwrap().unwrap();
    assert_eq!(git(p, &["status", "--porcelain"]), "A  memo");
}

#[test]
fn skipped_commits_are_told_apart() {
    let (d, repo, all) = line(5);
    let p = d.path();
    repo.bisect_start(&all[4], &all[0]).unwrap().unwrap();
    let mut skipped = 0;
    while let At::Testing { commit, .. } = repo.bisect().unwrap().unwrap().at {
        repo.bisect_mark(&commit, Mark::Skip).unwrap().unwrap();
        skipped += 1;
        assert!(skipped < 5, "同じコミットを何度も出す");
    }
    let b = repo.bisect().unwrap().unwrap();
    assert_eq!((skipped, b.skipped.len()), (3, 3));
    assert!(matches!(&b.at, At::Unsure(s) if s.len() == 4), "{:?}", b.at);
    repo.bisect_end(false).unwrap().unwrap();
    assert_eq!(on(p), "main");
}

#[test]
fn what_the_terminal_does_is_followed() {
    let (d, repo, all) = line(9);
    let p = d.path();
    // 呼び方を変えて始めた
    git(
        p,
        &["bisect", "start", "--term-new=slow", "--term-old=fast"],
    );
    let b = repo.bisect().unwrap().unwrap();
    assert_eq!(
        (b.terms, b.at),
        (("slow".into(), "fast".into()), At::Waiting)
    );
    git(p, &["bisect", "slow", &all[8]]);
    assert_eq!(repo.bisect().unwrap().unwrap().at, At::Waiting);
    git(p, &["bisect", "fast", &all[0]]);
    let (now, left) = testing(&repo);
    assert_eq!((now.clone(), left), (head(p), 8));
    // ターミナルで先に進んだあと、古い画面のまま答えた
    git(p, &["bisect", "fast"]);
    assert_eq!(repo.bisect_mark(&now, Mark::Bad).unwrap(), Err(Why::Moved));
    let (now, _) = testing(&repo);
    repo.bisect_mark(&now, Mark::Bad).unwrap().unwrap();
    // 別のブランチへ移っていた
    git(p, &["switch", "-q", "main"]);
    let b = repo.bisect().unwrap().unwrap();
    let At::Testing {
        commit, away: true, ..
    } = b.at
    else {
        panic!("{:?}", b.at)
    };
    assert_eq!(
        repo.bisect_mark(&commit, Mark::Bad).unwrap(),
        Err(Why::Moved)
    );
    repo.bisect_return().unwrap().unwrap();
    assert_eq!((head(p), testing(&repo).0), (commit.clone(), commit));
    // 外で終えた
    git(p, &["bisect", "reset"]);
    assert_eq!(repo.bisect().unwrap(), None);
    // コミットを直接開いて始めると、そこへ戻る。フォルダを絞った分だけを数える
    git(p, &["checkout", "-q", "--detach", &all[8]]);
    git(
        p,
        &["bisect", "start", &all[8], &all[0], "--", "n.txt", "な い"],
    );
    let b = repo.bisect().unwrap().unwrap();
    assert_eq!(
        (b.start.name.as_str(), b.start.is_branch),
        (all[8].as_str(), false)
    );
    assert_eq!(b.suspects().unwrap().len(), 8);
    repo.bisect_end(false).unwrap().unwrap();
    assert_eq!(head(p), all[8]);
}

#[test]
fn other_operations_wait_until_it_ends() {
    let (d, repo, all) = line(6);
    let p = d.path();
    git(p, &["branch", "topic", &all[2]]);
    repo.bisect_start(&all[5], &all[0]).unwrap().unwrap();
    let before = all_state(p);
    let to = || Kind::Checkout { to: "topic".into() };
    assert!(repo.recorded(to(), |r| r.checkout_branch("topic")).is_err());
    let c = Kind::Commit {
        subject: "x".into(),
    };
    assert!(repo.recorded(c, |r| r.commit("x", false)).is_err());
    assert!(repo.create_branch("new", "HEAD", true).is_err());
    // 名前が変わると、戻れなくなる
    assert!(repo.rename_branch("main", "x").is_err());
    assert!(repo.delete_branch("main", true).is_err());
    assert!(repo.tidy_range(&all[4]).unwrap().is_err());
    assert_eq!(all_state(p), before);
    // 移らないものは、いつもどおりできる
    repo.create_branch("keep", "HEAD", false).unwrap();
    repo.rename_branch("topic", "topic2").unwrap();
    repo.bisect_end(false).unwrap().unwrap();
    repo.recorded(to(), |r| r.checkout_branch("topic2"))
        .unwrap();
}

#[test]
fn ending_never_loses_the_way_back() {
    let (d, repo, all) = line(6);
    let p = d.path();
    repo.bisect_start(&all[5], &all[0]).unwrap().unwrap();
    // ターミナルで、調べているコミットの上にコミットした
    commit(p, "extra", "x");
    assert_eq!(repo.bisect_end(false).unwrap(), Err(Why::Loose(1)));
    assert_eq!(repo.bisect_return().unwrap(), Err(Why::Loose(1)));
    git(p, &["branch", "kept"]);
    // 外で、始めたブランチの名前が変わった
    git(p, &["update-ref", "refs/heads/trunk", "main"]);
    git(p, &["update-ref", "-d", "refs/heads/main"]);
    let at = head(p);
    assert_eq!(
        repo.bisect_end(false).unwrap(),
        Err(Why::StartGone("main".into()))
    );
    assert!(repo.is_bisecting());
    repo.bisect_end(true).unwrap().unwrap();
    assert_eq!((repo.is_bisecting(), head(p)), (false, at));
    git(p, &["switch", "-q", "trunk"]);
    // 途中でマージを始めていたら、終わらせてから
    repo.bisect_start(&all[5], &all[0]).unwrap().unwrap();
    assert!(
        !try_git(p, &["merge", "--no-commit", "--no-ff", "kept"])
            .1
            .is_empty()
    );
    if repo.in_progress() == Some(InProgress::Merge) {
        assert_eq!(repo.bisect_end(false).unwrap(), Err(Why::InProgress));
        git(p, &["merge", "--abort"]);
    }
    repo.bisect_end(false).unwrap().unwrap();
    assert_eq!(on(p), "trunk");
}

#[test]
fn submodules_do_not_get_in_the_way() {
    let (d, repo, all) = line(2);
    let p = d.path();
    let (sub, _, inner) = line(3);
    let url = sub.path().to_str().unwrap();
    let add = [
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        url,
        "lib",
    ];
    git(p, &add);
    git(p, &["commit", "-qm", "lib"]);
    for (i, h) in inner.iter().enumerate() {
        git(&p.join("lib"), &["checkout", "-q", h]);
        git(p, &["add", "lib"]);
        commit(p, "n.txt", &format!("with lib {i}\n"));
    }
    let bad = head(p);
    repo.bisect_start(&bad, &all[0]).unwrap().unwrap();
    // `lib` の位置が古いコミットと違っていても、書きかけとは見なさない
    while let At::Testing { commit, .. } = repo.bisect().unwrap().unwrap().at {
        repo.bisect_mark(&commit, Mark::Good).unwrap().unwrap();
    }
    repo.bisect_end(false).unwrap().unwrap();
    assert_eq!((on(p), head(p)), ("main".into(), bad));
    assert!(p.join("lib/n.txt").exists());
}
