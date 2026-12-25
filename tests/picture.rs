//! 画像の差分の、前と後の中身を確かめる。

use std::fs;
use std::path::Path;
use std::process::Command;

use ferroline::git::Repo;
use ferroline::git::ops::DiffTarget;
use ferroline::git::picture::Content;
use ferroline::picture::{MAX_BYTES, Unreadable};

fn git(dir: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    c.current_dir(dir).args(args);
    #[cfg(windows)]
    {
        // 子や孫まで窓を出さない（CREATE_NO_WINDOW）
        use std::os::windows::process::CommandExt as _;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn new_repo() -> (tempfile::TempDir, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Tester"),
        ("user.email", "tester@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "true"),
    ] {
        git(p, &["config", key, value]);
    }
    let repo = Repo::open(p).unwrap();
    (dir, repo)
}

/// 中身。ない側は「-」、読めない側は理由。
fn show(side: &Option<Content>) -> String {
    match side {
        None => "-".into(),
        Some(Content { bytes: Ok(b), size }) => {
            assert_eq!(*size, b.len() as u64);
            String::from_utf8_lossy(b).into_owned()
        }
        Some(Content { bytes: Err(e), .. }) => format!("{e:?}"),
    }
}

#[test]
fn both_sides_are_found() {
    let (d, repo) = new_repo();
    let p = d.path();
    let sides = |t: &DiffTarget, path: &str, old: Option<&str>| {
        let s = repo.picture_sides(t, path, old).unwrap();
        [show(&s[0]), show(&s[1])]
    };
    // 最初のコミットの前
    fs::write(p.join("a[1].png"), "one\0\n").unwrap();
    assert_eq!(
        sides(&DiffTarget::Untracked, "a[1].png", None),
        ["-", "one\0\n"]
    );
    git(p, &["add", "."]);
    assert_eq!(
        sides(&DiffTarget::Staged, "a[1].png", None),
        ["-", "one\0\n"]
    );
    git(p, &["commit", "-qm", "1"]);
    let first = git(p, &["rev-parse", "HEAD"]);
    let commit = |hash: &str, parent: Option<&str>| DiffTarget::Commit {
        hash: hash.into(),
        parent: parent.map(Into::into),
    };
    assert_eq!(
        sides(&commit(&first, None), "a[1].png", None),
        ["-", "one\0\n"]
    );

    // ステージと作業中で、中身が違う
    fs::write(p.join("a[1].png"), "two\0\n").unwrap();
    git(p, &["add", "."]);
    fs::write(p.join("a[1].png"), "three\0\n").unwrap();
    assert_eq!(
        sides(&DiffTarget::Staged, "a[1].png", None),
        ["one\0\n", "two\0\n"]
    );
    assert_eq!(
        sides(&DiffTarget::Unstaged, "a[1].png", None),
        ["two\0\n", "three\0\n"]
    );
    fs::remove_file(p.join("a[1].png")).unwrap();
    assert_eq!(
        sides(&DiffTarget::Unstaged, "a[1].png", None),
        ["two\0\n", "-"]
    );

    // 名前を変えたものと、消したもの
    git(p, &["checkout", "-q", "--", "."]);
    git(p, &["mv", "a[1].png", "絵 b.png"]);
    let renamed = sides(&DiffTarget::Staged, "絵 b.png", Some("a[1].png"));
    assert_eq!(renamed, ["one\0\n", "two\0\n"]);
    git(p, &["commit", "-qm", "2"]);
    let second = git(p, &["rev-parse", "HEAD"]);
    git(p, &["rm", "-q", "絵 b.png"]);
    git(p, &["commit", "-qm", "3"]);
    let third = git(p, &["rev-parse", "HEAD"]);
    let gone = sides(&commit(&third, Some(&second)), "絵 b.png", None);
    assert_eq!(gone, ["two\0\n", "-"]);
    let range = DiffTarget::Range {
        from: first,
        to: second,
    };
    let range = sides(&range, "絵 b.png", Some("a[1].png"));
    assert_eq!(range, ["one\0\n", "two\0\n"]);
}

#[test]
fn heavy_and_lfs_files_say_why() {
    let (d, repo) = new_repo();
    let p = d.path();
    let big = fs::File::create(p.join("big.png")).unwrap();
    big.set_len(MAX_BYTES + 1).unwrap();
    let read = |name: &str| {
        let s = repo.picture_sides(&DiffTarget::Untracked, name, None);
        s.unwrap()[1].clone().unwrap()
    };
    let big = read("big.png");
    assert_eq!(
        (big.size, big.bytes),
        (MAX_BYTES + 1, Err(Unreadable::TooHeavy))
    );

    let oid = "ab".repeat(32);
    let pointer = |oid: &str| {
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 5\n")
    };
    fs::write(p.join("l.png"), pointer(&oid)).unwrap();
    let lfs = read("l.png");
    assert_eq!((lfs.size, lfs.bytes), (5, Err(Unreadable::Lfs)));
    // 中身が手元にあれば、それを見せる
    let store = p.join(".git/lfs/objects/ab/ab");
    fs::create_dir_all(&store).unwrap();
    fs::write(store.join(&oid), "real!").unwrap();
    assert_eq!(read("l.png").bytes.unwrap().as_ref(), b"real!");
    // 決まった形でないものは、印とみなさない
    fs::write(p.join("x.png"), pointer("../../../secret")).unwrap();
    assert!(read("x.png").bytes.unwrap().starts_with(b"version"));
}
