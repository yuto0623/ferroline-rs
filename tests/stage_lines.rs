//! 選んだ行だけのステージを、git が作る結果と比べる。

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use ferroline::git::ops::DiffTarget;
use ferroline::git::stage::{LinesStaged, Picked, is_change};
use ferroline::git::{DiffLineKind, FileDiff, Repo, diff::Locked};

use DiffTarget::{Staged, Unstaged, Untracked};

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir).args(args);
    #[cfg(windows)]
    {
        // 子や孫まで窓を出さない（CREATE_NO_WINDOW）
        use std::os::windows::process::CommandExt as _;
        c.creation_flags(0x0800_0000);
    }
    c
}

fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let out = command(dir, args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    out.stdout
}

fn git_with(dir: &Path, args: &[&str], input: &[u8]) {
    let mut child = command(dir, args)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

struct Case {
    dir: tempfile::TempDir,
    repo: Repo,
}

const FILE: &str = "f.txt";

impl Case {
    fn new(autocrlf: &str) -> Case {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        git(p, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Tester"),
            ("user.email", "tester@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", autocrlf),
            ("core.safecrlf", "false"),
        ] {
            git(p, &["config", key, value]);
        }
        let repo = Repo::open(p).unwrap();
        Case { dir, repo }
    }

    /// `old` をコミットしたあと、`new` に書き換える。
    fn edited(autocrlf: &str, old: &[u8], new: &[u8]) -> Case {
        let c = Case::new(autocrlf);
        c.write(FILE, old);
        c.git(&["add", "."]);
        c.git(&["commit", "-qm", "init"]);
        c.write(FILE, new);
        c
    }

    fn git(&self, args: &[&str]) -> Vec<u8> {
        git(self.dir.path(), args)
    }

    fn write(&self, name: &str, body: &[u8]) {
        fs::write(self.dir.path().join(name), body).unwrap();
    }

    fn worktree(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.dir.path().join(name)).ok()
    }

    /// ステージの中身。
    fn index(&self, name: &str) -> Vec<u8> {
        self.git(&["cat-file", "blob", &format!(":{name}")])
    }

    /// ステージにある全ファイルのモード・ハッシュ・名前。
    fn entries(&self) -> String {
        String::from_utf8(self.git(&["ls-files", "-s", "-z"])).unwrap()
    }

    fn diff(&self, target: &DiffTarget, name: &str) -> FileDiff {
        self.repo.diff_file(target, name, None).unwrap()
    }

    /// `want` を満たす行を、画面と同じ手順でステージする。作業中のファイルは変わらない。
    fn pick(&self, target: DiffTarget, name: &str, want: impl Fn(usize, &str) -> bool) {
        let shown = self.diff(&target, name);
        let picked = lines(&shown)
            .enumerate()
            .filter(|(n, (_, text))| want(*n, text))
            .map(|(_, (at, _))| at)
            .collect();
        self.stage(&target, name, &shown, &picked);
    }

    fn stage(&self, target: &DiffTarget, name: &str, shown: &FileDiff, picked: &Picked) {
        let before = self.worktree(name);
        let end = self.repo.stage_lines(target, name, None, shown, picked);
        assert_eq!(end.unwrap(), LinesStaged::Done);
        assert!(self.worktree(name) == before, "作業中のファイルが変わった");
    }

    /// 同じファイルを `git add` したときのステージ。
    fn added(&self) -> String {
        let keep = self.git(&["write-tree"]);
        self.git(&["add", "-A"]);
        let all = self.entries();
        let keep = String::from_utf8(keep).unwrap();
        self.git(&["read-tree", keep.trim()]);
        all
    }
}

/// 変わった行の番号と、頭に「+」か「-」を付けた文。
fn lines(diff: &FileDiff) -> impl Iterator<Item = ((usize, usize), String)> + '_ {
    diff.hunks.iter().enumerate().flat_map(|(h, hunk)| {
        let lines = hunk.lines.iter().enumerate();
        lines.filter(|(_, l)| is_change(l.kind)).map(move |(i, l)| {
            let sign = if l.kind == DiffLineKind::Added {
                "+"
            } else {
                "-"
            };
            ((h, i), format!("{sign}{}", l.text))
        })
    })
}

/// 結果が偏らず、いつも同じになる乱数。
struct Dice(u32);

impl Dice {
    fn roll(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 16) % n
    }
}

/// 確かめる書き換え方。名前・autocrlf・前・後。
fn edits() -> Vec<(&'static str, &'static str, Vec<u8>, Vec<u8>)> {
    let long: String = (1..=40).map(|i| format!("line {i}\n")).collect();
    let apart = long
        .replace("line 1\n", "first\n")
        .replace("line 20\n", "")
        .replace("line 21\n", "line 21\nadded a\nadded b\n")
        .replace("line 40\n", "last\n");
    let crlf = |s: &str| s.replace('\n', "\r\n").into_bytes();
    let sjis = |s: &str| encoding_rs::SHIFT_JIS.encode(s).0.into_owned();
    let euc = |s: &str| encoding_rs::EUC_JP.encode(s).0.into_owned();
    let (jp, jp2) = (
        "表示\n予約の一覧\nソート\n能力\n",
        "表示する\n予約の一覧\n並べ替え\n能力\n十分\n",
    );
    vec![
        (
            "離れた行",
            "false",
            long.clone().into(),
            apart.clone().into(),
        ),
        ("CRLF のまま", "false", crlf(&long), crlf(&apart)),
        ("autocrlf", "true", crlf(&long), crlf(&apart)),
        ("autocrlf=input", "input", crlf(&long), crlf(&apart)),
        ("改行だけ", "false", b"a\nb\n".into(), b"a\r\nb\r\n".into()),
        (
            "混ざった改行",
            "false",
            b"a\r\nb\nc\r\n".into(),
            b"a\r\nB\nC\n\r\nd".into(),
        ),
        (
            "末尾の改行を消す",
            "false",
            b"a\nb\n".into(),
            b"a\nb".into(),
        ),
        (
            "末尾の改行を足す",
            "false",
            b"a\nb".into(),
            b"a\nb\n".into(),
        ),
        (
            "末尾に改行がない",
            "false",
            b"a\nb".into(),
            b"x\na\nc\nd".into(),
        ),
        ("空にする", "false", b"a\nb\n".into(), b"".into()),
        ("空から", "false", b"".into(), b"a\nb".into()),
        ("Shift_JIS", "false", sjis(jp), sjis(jp2)),
        (
            "EUC-JP",
            "true",
            crlf_bytes(&euc(jp)),
            crlf_bytes(&euc(jp2)),
        ),
        ("UTF-8", "false", jp.into(), jp2.into()),
        (
            "差分に似た行",
            "false",
            b"-- a\n++ b\n@@ -1 +1 @@\n".into(),
            b"++ b\n-- c\ndiff --git a b\n\\ No newline\n".into(),
        ),
        (
            "空の行",
            "false",
            b"\n\n\na\n\n".into(),
            b"\na\n\n\n\nb\n".into(),
        ),
    ]
}

/// 書き換え方ごとに確かめる。git の起動を待つ時間が長いので、2 つずつ動かす。
fn each_edit(check: impl Fn(&str, &str, &[u8], &[u8]) + Sync) {
    let edits = edits();
    std::thread::scope(|s| {
        for half in edits.chunks(edits.len().div_ceil(2)) {
            let check = &check;
            s.spawn(move || {
                half.iter()
                    .for_each(|(name, crlf, a, b)| check(name, crlf, a, b))
            });
        }
    });
}

fn crlf_bytes(s: &[u8]) -> Vec<u8> {
    let lines = s.split_inclusive(|b| *b == b'\n');
    let lines = lines.flat_map(|l| [l.strip_suffix(b"\n").unwrap(), b"\r\n"]);
    lines.collect::<Vec<_>>().concat()
}

#[test]
fn every_line_makes_what_git_add_makes() {
    each_edit(|name, autocrlf, old, new| {
        let c = Case::edited(autocrlf, old, new);
        let head = c.entries();
        let added = c.added();
        c.pick(Unstaged, FILE, |_, _| true);
        assert_eq!(c.entries(), added, "{name}");
        assert!(c.diff(&Unstaged, FILE).is_empty(), "{name}");
        c.pick(Staged, FILE, |_, _| true);
        assert_eq!(c.entries(), head, "{name}: 外したとき");
    });
}

#[test]
fn a_hunk_makes_what_git_apply_makes() {
    for (name, autocrlf, old, new) in edits().into_iter().take(4) {
        let c = Case::edited(autocrlf, &old, &new);
        let shown = c.diff(&Unstaged, FILE);
        let full = c.git(&["diff", "--", FILE]);
        // 2 つ目の hunk だけのパッチを、git に当てさせる
        let marks: Vec<usize> = (0..full.len())
            .filter(|i| full[*i..].starts_with(b"\n@@ "))
            .map(|i| i + 1)
            .collect();
        assert_eq!(marks.len(), 3, "{name}");
        let patch = [&full[..marks[0]], &full[marks[1]..marks[2]]].concat();
        let start = c.entries();
        git_with(c.dir.path(), &["apply", "--cached", "-"], &patch);
        let want = c.entries();
        git_with(c.dir.path(), &["apply", "--cached", "-R", "-"], &patch);
        assert_eq!(c.entries(), start);

        let picked = lines(&shown).map(|l| l.0).filter(|at| at.0 == 1).collect();
        c.stage(&Unstaged, FILE, &shown, &picked);
        assert_eq!(c.entries(), want, "{name}");
        c.pick(Staged, FILE, |_, _| true);
        assert_eq!(c.entries(), start, "{name}: 外したとき");
    }
}

/// 選んだ行だけにしたパッチを、git に当てさせたものと比べる。
#[test]
fn some_lines_make_what_git_apply_makes() {
    let old: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    // 足すだけの所と消すだけの所。書き換えた所の並び順は、git は決めていない
    let new = format!("top a\ntop b\n{old}end a\nend b")
        .replace("line 5\nline 6\nline 7\n", "")
        .replace("line 15\n", "line 15\nmid a\nmid b\nmid c\n");
    for (seed, crlf) in [(1, false), (2, false), (3, true), (4, true)] {
        let to = |s: &str| {
            if crlf {
                s.replace('\n', "\r\n")
            } else {
                s.into()
            }
        };
        let c = Case::edited("false", to(&old).as_bytes(), to(&new).as_bytes());
        let shown = c.diff(&Unstaged, FILE);
        let full = String::from_utf8(c.git(&["diff", "--", FILE])).unwrap();
        let mut dice = Dice(seed);
        let mut picked = Picked::new();
        let mut patch = String::new();
        let mut hunk = None;
        let mut at = 0;
        // 直前の行を省いたら、それに付く「改行なし」の印も省く
        let mut kept = true;
        for line in full.split_inclusive('\n') {
            if line.starts_with("@@ ") {
                hunk = Some(hunk.map_or(0, |h| h + 1));
                at = 0;
                patch += line;
                continue;
            }
            let Some(h) = hunk else {
                patch += line;
                continue;
            };
            let take = dice.roll(2) == 0;
            match line.as_bytes()[0] {
                b'+' | b'-' if take => {
                    picked.insert((h, at));
                    patch += line;
                    kept = true;
                }
                b'+' => kept = false,
                b'-' => {
                    patch += &format!(" {}", &line[1..]);
                    kept = true;
                }
                b'\\' if !kept => {}
                _ => {
                    patch += line;
                    kept = true;
                }
            }
            at += 1;
        }
        assert!(!picked.is_empty());
        let head = c.entries();
        let apply = ["apply", "--cached", "--recount", "--unidiff-zero", "-"];
        git_with(c.dir.path(), &apply, patch.as_bytes());
        let want = c.index(FILE);
        c.git(&["reset", "-q"]);
        assert_eq!(c.entries(), head);
        c.stage(&Unstaged, FILE, &shown, &picked);
        assert_eq!(
            String::from_utf8(c.index(FILE)).unwrap(),
            String::from_utf8(want).unwrap(),
            "{seed}"
        );
    }
}

/// 何回かに分けて全部の行を入れれば、`git add` と同じになる。外すのも同じ。
#[test]
fn a_few_lines_at_a_time_end_up_where_git_add_does() {
    let mut dice = Dice(7);
    let edits = edits();
    let picks = [
        "離れた行",
        "autocrlf",
        "末尾に改行がない",
        "Shift_JIS",
        "差分に似た行",
        "空の行",
    ];
    for (name, autocrlf, old, new) in edits.iter().filter(|e| picks.contains(&e.0)) {
        let c = Case::edited(autocrlf, old, new);
        let head = c.entries();
        let added = c.added();
        for (target, goal) in [(Unstaged, &added), (Staged, &head)] {
            for round in 0.. {
                let shown = c.diff(&target, FILE);
                let left: Vec<_> = lines(&shown).map(|l| l.0).collect();
                if left.is_empty() {
                    break;
                }
                let mut some: Picked = left.iter().copied().filter(|_| dice.roll(2) == 0).collect();
                if round > 5 || some.is_empty() {
                    some = left.into_iter().collect();
                }
                c.stage(&target, FILE, &shown, &some);
            }
            assert_eq!(&c.entries(), goal, "{name}: {target:?}");
        }
    }
}

#[test]
fn first_and_last_lines() {
    let c = Case::edited("false", b"a\nb\nc", b"A\nb\nC");
    c.pick(Unstaged, FILE, |_, l| l == "-a" || l == "+A");
    assert_eq!(c.index(FILE), b"A\nb\nc");
    c.pick(Unstaged, FILE, |_, l| l == "+C");
    assert_eq!(c.index(FILE), b"A\nb\nc\nC");
    c.pick(Staged, FILE, |_, l| l.ends_with(['a', 'A']));
    assert_eq!(c.index(FILE), b"a\nb\nc\nC");
}

#[test]
fn japanese_text_is_shown_and_kept_byte_for_byte() {
    let sjis = |s: &str| encoding_rs::SHIFT_JIS.encode(s).0.into_owned();
    let c = Case::edited(
        "false",
        &sjis("予約\n能力\n"),
        &sjis("予約する\n能力\n表\n"),
    );
    let shown = c.diff(&Unstaged, FILE);
    let texts: Vec<String> = lines(&shown).map(|l| l.1).collect();
    assert_eq!(texts, ["-予約", "+予約する", "+表"]);
    c.pick(Unstaged, FILE, |_, l| l == "+表");
    assert_eq!(c.index(FILE), sjis("予約\n能力\n表\n"));
}

#[test]
fn new_files() {
    // 空白や記号の入った名前も、そのままの名前として扱う
    for (name, autocrlf) in [
        ("a [1]*.txt".replace('*', "x"), "false"),
        ("予約 表.txt".into(), "true"),
    ] {
        let c = Case::new(autocrlf);
        c.write(&name, b"1\r\n2\r\n3\r\n");
        let added = c.added();
        c.git(&["rm", "-rq", "--cached", "--ignore-unmatch", "."]);
        c.pick(Untracked, &name, |_, l| l.starts_with("+2"));
        let eol = if autocrlf == "true" { "\n" } else { "\r\n" };
        assert_eq!(c.index(&name), format!("2{eol}").as_bytes());
        c.pick(Unstaged, &name, |_, _| true);
        assert_eq!(c.entries(), added);
        // 一部を外すと残り、全部を外すと、追加していないファイルに戻る
        c.pick(Staged, &name, |_, l| l.starts_with("+1"));
        assert_eq!(c.index(&name), format!("2{eol}3{eol}").as_bytes());
        c.pick(Staged, &name, |_, _| true);
        assert_eq!(c.entries(), "");
    }
    // 名前だけ追加してあるファイル（git add -N）
    let c = Case::new("false");
    c.write(FILE, b"1\n2\n");
    c.git(&["add", "-N", FILE]);
    c.pick(Unstaged, FILE, |_, l| l == "+2");
    assert_eq!(c.index(FILE), b"2\n");
}

#[test]
fn deleted_files() {
    let c = Case::edited("false", b"1\n2\n3\n", b"");
    let head = c.entries();
    fs::remove_file(c.dir.path().join(FILE)).unwrap();
    c.pick(Unstaged, FILE, |_, l| l == "-2");
    assert_eq!(c.index(FILE), b"1\n3\n");
    c.pick(Unstaged, FILE, |_, _| true);
    assert_eq!(c.entries(), "", "git add と同じく、ステージからも消える");
    c.pick(Staged, FILE, |_, l| l == "-3");
    assert_eq!(c.index(FILE), b"3\n");
    c.pick(Staged, FILE, |_, _| true);
    assert_eq!(c.entries(), head);
}

#[test]
fn renamed_files() {
    let old: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    let c = Case::edited("false", old.as_bytes(), old.as_bytes());
    c.git(&["mv", FILE, "g.txt"]);
    let moved = c.entries();
    let new = old.replace("line 3\n", "three\n") + "more\n";
    c.write("g.txt", new.as_bytes());
    c.git(&["add", "."]);
    let status = c.repo.status().unwrap();
    assert_eq!(status.staged[0].change.old_path.as_deref(), Some(FILE));
    let shown = c.repo.diff_file(&Staged, "g.txt", Some(FILE)).unwrap();
    let texts: Vec<String> = lines(&shown).map(|l| l.1).collect();
    assert_eq!(texts, ["-line 3", "+three", "+more"]);
    let take = |want: &[&str]| -> Picked {
        let picked = lines(&shown).filter(|(_, t)| want.contains(&t.as_str()));
        picked.map(|l| l.0).collect()
    };
    let old_name = Some(FILE);
    let some = take(&["+more"]);
    let end = c
        .repo
        .stage_lines(&Staged, "g.txt", old_name, &shown, &some);
    assert_eq!(end.unwrap(), LinesStaged::Done);
    assert_eq!(
        c.index("g.txt"),
        old.replace("line 3\n", "three\n").as_bytes()
    );
    let shown = c.repo.diff_file(&Staged, "g.txt", old_name).unwrap();
    let all = lines(&shown).map(|l| l.0).collect();
    c.repo
        .stage_lines(&Staged, "g.txt", old_name, &shown, &all)
        .unwrap();
    // 名前の変更は、ステージに残る
    assert_eq!(c.entries(), moved);
    assert_eq!(c.worktree("g.txt").unwrap(), new.as_bytes());
}

#[test]
fn changes_made_after_showing_are_not_mixed_in() {
    let c = Case::edited("false", b"a\nb\n", b"a\nB\n");
    let start = c.entries();
    let try_all = |shown: &FileDiff, target: &DiffTarget| {
        let all = lines(shown).map(|l| l.0).collect();
        c.repo.stage_lines(target, FILE, None, shown, &all).unwrap()
    };
    // ファイルが書き換わった
    let shown = c.diff(&Unstaged, FILE);
    c.write(FILE, b"a\nX\n");
    assert_eq!(try_all(&shown, &Unstaged), LinesStaged::Stale);
    assert_eq!(c.entries(), start);
    // ステージが変わった
    let shown = c.diff(&Unstaged, FILE);
    c.git(&["add", "."]);
    let added = c.entries();
    assert_eq!(try_all(&shown, &Unstaged), LinesStaged::Stale);
    let shown = c.diff(&Staged, FILE);
    c.write(FILE, b"a\nY\n");
    c.git(&["add", "."]);
    assert_eq!(try_all(&shown, &Staged), LinesStaged::Stale);
    assert_ne!(c.entries(), added);
    // 追加していないファイルが、追加された
    c.write("n.txt", b"n\n");
    let shown = c.diff(&Untracked, "n.txt");
    c.git(&["add", "."]);
    let all = lines(&shown).map(|l| l.0).collect();
    let end = c
        .repo
        .stage_lines(&Untracked, "n.txt", None, &shown, &all)
        .unwrap();
    assert_eq!(end, LinesStaged::Stale);
}

#[test]
fn what_cannot_be_split_says_why() {
    let c = Case::edited("false", b"a\n", b"a\nb\n");
    c.write(".gitattributes", b"*.up diff=up\n*.bin -diff\n");
    c.git(&["config", "diff.up.textconv", "cat"]);
    c.git(&["config", "diff.up.binary", "true"]);
    let lfs = |n: u32| {
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{n:064}\nsize {n}\n")
    };
    c.write("big.psd", lfs(1).as_bytes());
    c.write("a.bin", b"a\n");
    c.write("doc.up", b"a\0\n");
    c.write("kind", b"text\n");
    let link = String::from_utf8(git_hash(&c, b"f.txt")).unwrap();
    c.git(&["add", "."]);
    let info = |path: &str| format!("120000,{},{path}", link.trim());
    c.git(&["update-index", "--add", "--cacheinfo", &info("link")]);
    c.git(&["commit", "-qm", "more"]);

    c.write("big.psd", lfs(2).as_bytes());
    c.write("a.bin", b"b\n");
    c.write("doc.up", b"b\0\n");
    let other = String::from_utf8(git_hash(&c, b"g.txt")).unwrap();
    let other = format!("120000,{},link", other.trim());
    c.git(&["update-index", "--cacheinfo", &other]);
    c.git(&["update-index", "--cacheinfo", &info("kind")]);

    let locked = |t: &DiffTarget, name: &str| c.diff(t, name).locked;
    assert_eq!(locked(&Unstaged, FILE), None);
    assert_eq!(locked(&Unstaged, "big.psd"), Some(Locked::Lfs));
    assert_eq!(locked(&Staged, "link"), Some(Locked::Symlink));
    assert_eq!(locked(&Staged, "kind"), Some(Locked::TypeChanged));
    let bin = c.diff(&Unstaged, "a.bin");
    assert!(bin.binary && bin.hunks.is_empty());
    let doc = c.diff(&Unstaged, "doc.up");
    assert_eq!(doc.locked, Some(Locked::Converted));

    // 断るべきものを渡しても、ステージは変わらない
    let start = c.entries();
    for (t, name) in [
        (&Unstaged, "big.psd"),
        (&Unstaged, "doc.up"),
        (&Staged, "link"),
    ] {
        let shown = c.diff(t, name);
        let all = lines(&shown).map(|l| l.0).collect();
        assert!(c.repo.stage_lines(t, name, None, &shown, &all).is_err());
    }
    let shown = c.diff(&Unstaged, FILE);
    for picked in [
        Picked::new(),
        Picked::from([(0, 0)]),
        Picked::from([(9, 9)]),
    ] {
        let end = c.repo.stage_lines(&Unstaged, FILE, None, &shown, &picked);
        assert!(end.is_err(), "変わっていない行と、ない行は断る");
    }
    assert_eq!(c.entries(), start);
}

fn git_hash(c: &Case, body: &[u8]) -> Vec<u8> {
    let mut child = command(c.dir.path(), &["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(body).unwrap();
    child.wait_with_output().unwrap().stdout
}

#[test]
fn a_submodule_says_why() {
    let c = Case::edited("false", b"a\n", b"a\nb\n");
    let head = String::from_utf8(c.git(&["rev-parse", "HEAD"])).unwrap();
    let head = head.trim();
    let info = format!("160000,{head},sub");
    c.git(&["update-index", "--add", "--cacheinfo", &info]);
    assert_eq!(c.diff(&Staged, "sub").locked, Some(Locked::Submodule));
}
