//! 行ごとの作者を、`git blame` の出力と比べる。

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use ferroline::git::Repo;
use ferroline::git::blame::{At, Cannot, Part, Text};
use ferroline::git::watched::Ended;

fn try_git(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut c = Command::new("git");
    c.current_dir(dir).args(args);
    #[cfg(windows)]
    {
        // 子や孫まで窓を出さない（CREATE_NO_WINDOW）
        use std::os::windows::process::CommandExt as _;
        c.creation_flags(0x0800_0000);
    }
    c.output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = try_git(dir, args);
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn new_repo() -> (tempfile::TempDir, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "青木 みなと"),
        ("user.email", "aoki@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.safecrlf", "false"),
    ] {
        git(p, &["config", key, value]);
    }
    let repo = Repo::open(p).unwrap();
    (dir, repo)
}

fn commit(dir: &Path, name: &str, body: impl AsRef<[u8]>, message: &str) -> String {
    fs::write(dir.join(name), body).unwrap();
    commit_all(dir, message)
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

fn at(hash: &str) -> At {
    At::Commit {
        hash: hash.into(),
        before: None,
    }
}

fn read(repo: &Repo, path: &str, at: &At) -> Text {
    repo.blame_text(path, at).unwrap().unwrap()
}

/// 行ごとの「ハッシュ 元の行」。まだコミットしていない行は「-」。どの行も 1 回だけ決まる。
fn marks(repo: &Repo, text: &Text) -> (Vec<String>, Vec<Part>) {
    let mut lines = vec![None; text.lines.len()];
    let mut parts = Vec::new();
    let end = repo.blame(text, &AtomicBool::new(false), &mut |part| {
        for i in 0..part.count {
            let mark = match &part.origin {
                Some(o) => format!("{} {}", o.hash, part.from + i + 1),
                None => "-".into(),
            };
            assert_eq!(lines[part.start + i].replace(mark), None);
        }
        parts.push(part);
    });
    assert_eq!(end.unwrap(), Ended::Done);
    (lines.into_iter().map(Option::unwrap).collect(), parts)
}

/// `git blame --porcelain` の答え。
fn answer(dir: &Path, args: &[&str]) -> Vec<String> {
    let out = git(dir, &[&["blame", "--line-porcelain"], args].concat());
    let heads = out.lines().filter_map(|l| {
        let mut f = l.split(' ');
        let (hash, from) = (f.next()?, f.next()?);
        let is_hash = hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        is_hash.then(|| match hash.trim_matches('0') {
            "" => "-".to_string(),
            _ => format!("{hash} {from}"),
        })
    });
    heads.collect()
}

#[test]
fn every_line_matches_git_blame() {
    let (d, repo) = new_repo();
    let p = d.path();
    let body = |f: fn(usize) -> bool, word: &str| -> String {
        (0..400)
            .map(|i| match f(i) {
                true => format!("{word} {i}\n"),
                false => format!("line {i}\n"),
            })
            .collect()
    };
    commit(p, "a.txt", body(|_| false, ""), "1");
    commit(p, "a.txt", body(|i| i % 7 == 0, "seven"), "2");
    let third = commit(p, "a.txt", body(|i| i % 5 == 0, "five"), "3");
    // 名前を変えたあとも、前の名前の履歴をたどる
    git(p, &["mv", "a.txt", "日本 語.txt"]);
    let moved = commit_all(p, "4");
    let name = "日本 語.txt";
    let last = commit(p, name, body(|i| i % 5 == 0 || i % 11 == 0, "five"), "5");

    for hash in [&moved, &last] {
        let text = read(&repo, name, &at(hash));
        let (lines, parts) = marks(&repo, &text);
        assert_eq!(lines, answer(p, &[hash, "--", name]));
        assert_eq!(text.lines[0].as_ref(), "five 0");
        let origins = parts.iter().filter_map(|p| p.origin.as_ref());
        let mut seen = std::collections::HashSet::new();
        for o in origins.filter(|o| seen.insert((o.hash.clone(), o.previous.clone()))) {
            assert_eq!(o.author, "青木 みなと");
            assert_eq!(o.email, "aoki@example.invalid");
            assert!(o.time > 1_700_000_000);
            // 前の版は、そのまま開ける
            match &o.previous {
                Some((hash, path)) => assert_eq!(read(&repo, path, &at(hash)).lines.len(), 400),
                None => assert_eq!(o.subject, "1"),
            }
            if o.subject == "5" {
                assert_eq!(o.previous, Some((moved.clone(), name.into())));
            }
            if o.subject == "3" {
                assert_eq!(o.previous.as_ref().unwrap().1, "a.txt");
            }
        }
    }

    // 作業中のファイル・ステージの、まだコミットしていない行
    fs::write(
        p.join(name),
        format!("new\n{}", body(|i| i % 9 == 0, "nine")),
    )
    .unwrap();
    git(p, &["add", "-A"]);
    fs::write(
        p.join(name),
        format!("new\nnew 2\n{}", body(|i| i % 8 == 0, "x")),
    )
    .unwrap();
    let text = read(&repo, name, &At::Worktree);
    assert_eq!(marks(&repo, &text).0, answer(p, &["--", name]));
    let text = read(&repo, name, &At::Index);
    let staged = git(p, &["show", &format!(":{name}")]);
    fs::write(p.join(name), staged).unwrap();
    assert_eq!(text.lines[0].as_ref(), "new");
    assert_eq!(marks(&repo, &text).0, answer(p, &["--", name]));
    git(p, &["reset", "-q", "--hard"]);

    // 名前の変更をステージしただけのとき
    git(p, &["mv", name, "b.txt"]);
    let text = read(&repo, "b.txt", &At::Worktree);
    assert_eq!(marks(&repo, &text).0, answer(p, &["HEAD", "--", name]));
    // 消したファイルは、消す前の版
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["rm", "-q", name]);
    let gone = commit_all(p, "6");
    let text = read(
        &repo,
        name,
        &At::Commit {
            hash: gone.clone(),
            before: Some(last.clone()),
        },
    );
    assert_eq!(text.at, at(&last));
    assert_eq!(
        repo.blame_text(name, &at(&gone)).unwrap(),
        Err(Cannot::Missing)
    );
    assert_eq!(read(&repo, "a.txt", &at(&third)).lines.len(), 400);
}

#[test]
fn files_not_committed_yet() {
    let (d, repo) = new_repo();
    let p = d.path();
    // コミットが 1 つもないとき
    fs::write(p.join("n.txt"), "1\n2").unwrap();
    let text = read(&repo, "n.txt", &At::Worktree);
    assert_eq!(marks(&repo, &text).0, ["-", "-"]);
    commit(p, "a.txt", "a\n", "a");
    fs::write(p.join("m.txt"), "1\n2\n").unwrap();
    let text = read(&repo, "m.txt", &At::Worktree);
    assert_eq!(marks(&repo, &text).0, ["-", "-"]);
    git(p, &["add", "m.txt"]);
    let text = read(&repo, "m.txt", &At::Index);
    assert_eq!(marks(&repo, &text).0, ["-", "-"]);
    // 作業フォルダから消しただけなら、ステージの版。ステージからも消したら、最後のコミット
    fs::remove_file(p.join("a.txt")).unwrap();
    assert_eq!(read(&repo, "a.txt", &At::Worktree).at, At::Index);
    git(p, &["rm", "-q", "--cached", "a.txt"]);
    let text = read(&repo, "a.txt", &At::Index);
    assert!(matches!(text.at, At::Commit { .. }));
    assert_eq!(marks(&repo, &text).0.len(), 1);
    // 空のファイル
    fs::write(p.join("e.txt"), "").unwrap();
    let text = read(&repo, "e.txt", &At::Worktree);
    assert!(marks(&repo, &text).0.is_empty());
}

#[test]
fn line_endings_and_japanese() {
    let (d, repo) = new_repo();
    let p = d.path();
    let sjis = |s: &str| encoding_rs::SHIFT_JIS.encode(s).0.into_owned();
    commit(p, "s.txt", sjis("予約\r\n能力\r\n"), "s");
    git(p, &["config", "core.autocrlf", "true"]);
    let c = commit(p, "c.txt", "a\r\nb\r\n", "c");
    // 改行の変換だけでは、変えたことにならない
    let text = read(&repo, "c.txt", &At::Worktree);
    assert_eq!(text.lines[0].as_ref(), "a");
    assert_eq!(marks(&repo, &text).0, [format!("{c} 1"), format!("{c} 2")]);
    git(p, &["config", "core.autocrlf", "false"]);
    fs::write(p.join("s.txt"), sjis("予約\r\n能力\r\n表\r\n")).unwrap();
    let text = read(&repo, "s.txt", &At::Worktree);
    let lines: Vec<&str> = text.lines.iter().map(|l| l.as_ref()).collect();
    assert_eq!(lines, ["予約", "能力", "表"]);
    assert_eq!(marks(&repo, &text).0[2], "-");
    assert_ne!(marks(&repo, &text).0[0], "-");
}

#[test]
fn what_cannot_be_read_says_why() {
    let (d, repo) = new_repo();
    let p = d.path();
    fs::write(p.join("b.bin"), b"a\0b").unwrap();
    fs::write(p.join("big.txt"), vec![b'\n'; (20 << 20) + 1]).unwrap();
    // 1 行が長すぎるときは、途中までにする
    fs::write(p.join("wide.txt"), "あ".repeat(5000)).unwrap();
    let head = commit_all(p, "1");
    let link = git(p, &["rev-parse", "HEAD:b.bin"]);
    let info = format!("120000,{},link", link.trim());
    git(p, &["update-index", "--add", "--cacheinfo", &info]);
    let info = format!("160000,{head},sub");
    git(p, &["update-index", "--add", "--cacheinfo", &info]);
    for (name, places, why) in [
        (
            "b.bin",
            vec![At::Worktree, At::Index, at(&head)],
            Cannot::Binary,
        ),
        (
            "big.txt",
            vec![At::Worktree, At::Index, at(&head)],
            Cannot::TooBig,
        ),
        ("link", vec![At::Index], Cannot::Symlink),
        ("sub", vec![At::Index], Cannot::Submodule),
        (
            "none",
            vec![At::Worktree, At::Index, at(&head)],
            Cannot::Missing,
        ),
    ] {
        for place in places {
            assert_eq!(repo.blame_text(name, &place).unwrap(), Err(why), "{name}");
        }
    }
    let text = read(&repo, "wide.txt", &at(&head));
    assert_eq!(text.lines[0].chars().count(), 2001);
}

#[test]
fn cancelling_stops_git() {
    let (d, repo) = new_repo();
    let p = d.path();
    let body: String = (0..2000).map(|i| format!("line {i}\n")).collect();
    let hash = commit(p, "a.txt", body, "1");
    let text = read(&repo, "a.txt", &at(&hash));
    let cancel = AtomicBool::new(true);
    let mut parts = 0;
    let end = repo.blame(&text, &cancel, &mut |_| parts += 1).unwrap();
    assert_eq!((end, parts), (Ended::Cancelled, 0));
    cancel.store(false, Ordering::Relaxed);
    let end = repo.blame(&text, &cancel, &mut |_| parts += 1).unwrap();
    assert_eq!((end, parts), (Ended::Done, 1));
}
