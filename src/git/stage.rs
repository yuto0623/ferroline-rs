//! 選んだ行だけのステージと、その取り消し。
//!
//! パッチを作って `git apply` に渡すのではなく、選んだ行を入れたあとの中身をここで組み立てて、
//! ステージに直に置く。文字コードや改行を変えずに扱え、当てる場所がずれることもない。
//! 作業中のファイルには書き込まない。
//!
//! 差分はステージする直前に読み直し、画面で見ていたものと 1 バイトでも違えば何もしない。

use std::collections::BTreeSet;

use super::diff::{DiffLineKind, FileDiff, Locked, RawDiff, RawHunk, show, split_diff};
use super::ops::DiffTarget;
use super::{GitError, GitResult, Repo};

/// 選んだ行。hunk の番号と、その中の行の番号（`Hunk::lines`）。
pub type Picked = BTreeSet<(usize, usize)>;

/// 選んだ行をステージした結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinesStaged {
    Done,
    /// 差分を見せたあとにファイルかステージが変わっていたので、何もしなかった
    Stale,
}

const LINK: &[u8] = b"120000";
const SUBMODULE: &[u8] = b"160000";

impl Repo {
    /// ステージできる差分を読む。
    pub(super) fn diff_to_stage(
        &self,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
    ) -> GitResult<FileDiff> {
        let out = self.raw_diff(target, path, old_path, "--no-textconv")?;
        let raw = split_diff(&out);
        let mut diff = show(&raw);
        if raw.binary {
            // Word の文書など、文字にして見せる設定のあるものは、見せるだけにする
            let text = self.raw_diff(target, path, old_path, "--textconv")?;
            let text = split_diff(&text);
            if !text.binary && !text.hunks.is_empty() {
                diff = show(&text);
                diff.locked = Some(Locked::Converted);
            }
            return Ok(diff);
        }
        diff.locked = locked(&raw);
        diff.raw = out.into();
        Ok(diff)
    }

    fn raw_diff(
        &self,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
        textconv: &str,
    ) -> GitResult<Vec<u8>> {
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-color",
            textconv,
        ];
        match target {
            DiffTarget::Untracked => {
                args.extend(["--no-index", "--", "/dev/null", path]);
                // 差分があると終了コード 1 になる
                return self.run_exact(args, None, &[1]);
            }
            DiffTarget::Staged => {
                args.extend(["-M", "--cached", "--", path]);
                args.extend(old_path);
            }
            _ => args.extend(["--", path]),
        }
        self.run_exact(args, None, &[])
    }

    /// `picked` の行だけをステージする。ステージ済みの差分なら、その行だけをステージから外す。
    /// `shown` は画面に出していた差分。
    pub fn stage_lines(
        &self,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
        shown: &FileDiff,
        picked: &Picked,
    ) -> GitResult<LinesStaged> {
        let refuse = |message: &str| GitError {
            command: format!("stage {path}"),
            message: message.into(),
        };
        if shown.locked.is_some() || shown.raw.is_empty() {
            return Err(refuse("この差分は、行を選んでステージできません"));
        }
        let now = self.raw_diff(target, path, old_path, "--no-textconv")?;
        if now[..] != shown.raw[..] {
            return Ok(LinesStaged::Stale);
        }
        let raw = split_diff(&now);
        let changed = raw.hunks.iter().enumerate().flat_map(|(h, hunk)| {
            let lines = hunk.lines.iter().enumerate();
            lines
                .filter(|(_, l)| is_change(l.kind))
                .map(move |(i, _)| (h, i))
        });
        let changed: Picked = changed.collect();
        if picked.is_empty() || !picked.is_subset(&changed) {
            return Err(refuse("ステージする行がありません"));
        }
        let all = *picked == changed;

        let entry = self.index_entry(path)?;
        let staged = *target == DiffTarget::Staged;
        let base = match (&entry, target) {
            (Some((_, blob)), DiffTarget::Staged | DiffTarget::Unstaged) => self.blob(blob)?,
            // ファイルを消したことを、ステージから外す
            (None, DiffTarget::Staged) => Vec::new(),
            (None, DiffTarget::Untracked) => {
                // git add と同じ変換（改行など）をした中身から、選んだ行を取る
                if !self.adds_as_shown(path, &raw)? {
                    return Err(refuse(
                        "追加するときに中身を変換する設定があるため、行を選んでステージできません",
                    ));
                }
                Vec::new()
            }
            _ => return Ok(LinesStaged::Stale),
        };
        let Some(content) = compose(&base, &raw.hunks, picked, staged) else {
            return Ok(LinesStaged::Stale);
        };
        // すべての行を選んだら、ファイルごとステージする（外す）のと同じにする
        let vanishes = all
            && match target {
                DiffTarget::Unstaged => header_value(&raw, b"deleted file mode ").is_some(),
                DiffTarget::Staged => header_value(&raw, b"new file mode ").is_some(),
                _ => false,
            };
        let (mode, blob) = if vanishes {
            let zeros = "0".repeat(entry.as_ref().map_or(40, |(_, blob)| blob.len()));
            ("0".to_string(), zeros)
        } else {
            let mode = match &entry {
                Some((mode, _)) => mode.clone(),
                None => header_value(&raw, b"new file mode ")
                    .or_else(|| header_value(&raw, b"deleted file mode "))
                    .map(|m| String::from_utf8_lossy(m).into_owned())
                    .unwrap_or_else(|| "100644".into()),
            };
            let out = self.run_exact(["hash-object", "-w", "--stdin"], Some(&content), &[])?;
            (mode, String::from_utf8_lossy(&out).trim().to_string())
        };
        // 組み立てている間に、ほかでステージが動いていないか
        if self.index_entry(path)? != entry {
            return Ok(LinesStaged::Stale);
        }
        let info = format!("{mode} {blob}\t{path}\0");
        self.run_exact(
            ["update-index", "-z", "--index-info"],
            Some(info.as_bytes()),
            &[],
        )?;
        Ok(LinesStaged::Done)
    }

    /// ステージにあるファイルのモードと中身のハッシュ。
    pub(super) fn index_entry(&self, path: &str) -> GitResult<Option<(String, String)>> {
        let out = self.run(["--literal-pathspecs", "ls-files", "-s", "-z", "--", path])?;
        // 形式: <mode> <object> <stage>\t<path>
        Ok(out.split('\0').find_map(|e| {
            let (head, name) = e.split_once('\t')?;
            let mut f = head.split(' ');
            let (mode, blob, stage) = (f.next()?, f.next()?, f.next()?);
            (name == path && stage == "0").then(|| (mode.to_string(), blob.to_string()))
        }))
    }

    /// そのコミットの時点の、ファイルのモードと中身のハッシュ。
    pub(super) fn entry_at(&self, rev: &str, path: &str) -> GitResult<Option<(String, String)>> {
        let out = self.run(["--literal-pathspecs", "ls-tree", "-z", rev, "--", path])?;
        // 形式: <mode> <type> <object>\t<path>
        let entry = out.split('\0').next().and_then(|e| e.split_once('\t'));
        let mut fields = entry.map_or("", |(head, _)| head).split(' ');
        let (mode, _, blob) = (fields.next(), fields.next(), fields.next());
        Ok(mode.zip(blob).map(|(m, b)| (m.into(), b.into())))
    }

    pub(super) fn blob(&self, hash: &str) -> GitResult<Vec<u8>> {
        self.run_exact(["cat-file", "blob", hash], None, &[])
    }

    /// まだ追加していないファイルを `git add` した中身が、見せている差分の行と同じか。
    fn adds_as_shown(&self, path: &str, raw: &RawDiff<'_>) -> GitResult<bool> {
        let flag = format!("--path={path}");
        let out = self.run_exact(["hash-object", "-w", &flag, "--", path], None, &[])?;
        let content = self.blob(String::from_utf8_lossy(&out).trim())?;
        let every = raw.hunks.iter().enumerate().flat_map(|(h, hunk)| {
            let lines = hunk.lines.iter().enumerate();
            lines
                .filter(|(_, l)| is_change(l.kind))
                .map(move |(i, _)| (h, i))
        });
        let every: Picked = every.collect();
        Ok(compose(&[], &raw.hunks, &every, false).as_ref() == Some(&content))
    }
}

pub fn is_change(kind: DiffLineKind) -> bool {
    matches!(kind, DiffLineKind::Added | DiffLineKind::Removed)
}

/// 見出しのうち、`name` で始まる行の残り。
fn header_value<'a>(raw: &RawDiff<'a>, name: &[u8]) -> Option<&'a [u8]> {
    raw.header.iter().find_map(|l| l.strip_prefix(name))
}

/// 行を選んでステージできない理由。
fn locked(raw: &RawDiff<'_>) -> Option<Locked> {
    let modes = raw.header.iter().filter(|l| {
        let named = [&b"index "[..], b"old mode ", b"new mode "];
        named.iter().any(|n| l.starts_with(n))
            || l.starts_with(b"new file mode ")
            || l.starts_with(b"deleted file mode ")
    });
    let mut links = modes.clone().filter(|l| l.ends_with(LINK));
    let mut submodules = modes.clone().filter(|l| l.ends_with(SUBMODULE));
    if raw.more {
        // 種類が変わると、消した差分と足した差分の 2 つになる
        return Some(Locked::TypeChanged);
    }
    if submodules.next().is_some() {
        return Some(Locked::Submodule);
    }
    if links.next().is_some() {
        return Some(Locked::Symlink);
    }
    let first = raw.hunks.first()?;
    let lfs = |l: &super::diff::RawLine<'_>| {
        l.text
            .starts_with(b"version https://git-lfs.github.com/spec/")
    };
    first.lines.iter().take(2).any(lfs).then_some(Locked::Lfs)
}

/// 1 行と、終わりの改行があるか。
#[derive(Clone, Copy)]
struct Piece<'a> {
    text: &'a [u8],
    newline: bool,
    picked: bool,
}

/// `base` に、選んだ行の変更だけを入れた中身。`base` が差分と食い違っていれば None。
///
/// ふつうは `base` が変更の前の側で、選んだ「-」を除き、選んだ「+」を入れる。
/// `undo` なら `base` は変更の後の側で、選んだ「+」を除き、選んだ「-」を戻す。
fn compose(base: &[u8], hunks: &[RawHunk<'_>], picked: &Picked, undo: bool) -> Option<Vec<u8>> {
    let mut rest = base.split_inclusive(|b| *b == b'\n');
    let mut out = Lines::default();
    let mut at = 0;
    for (h, hunk) in hunks.iter().enumerate() {
        let (start, count) = if undo {
            (hunk.head.new_start, hunk.head.new_count)
        } else {
            (hunk.head.old_start, hunk.head.old_count)
        };
        // 行がない側の番号は、その前の行を指す
        let start = if count == 0 { start } else { start - 1 };
        while at < start {
            out.push_raw(rest.next()?);
            at += 1;
        }
        let mut old = Vec::new();
        let mut new = Vec::new();
        for (i, line) in hunk.lines.iter().enumerate() {
            let next = hunk.lines.get(i + 1).map(|l| l.kind);
            let piece = Piece {
                text: line.text,
                newline: next != Some(DiffLineKind::NoNewline),
                picked: picked.contains(&(h, i)),
            };
            let of_base = match line.kind {
                DiffLineKind::NoNewline => continue,
                DiffLineKind::Context => {
                    out.block(&mut old, &mut new, undo);
                    true
                }
                DiffLineKind::Removed => !undo,
                DiffLineKind::Added => undo,
            };
            if of_base {
                let there = rest.next()?;
                at += 1;
                let (text, newline) = match there.split_last() {
                    Some((b'\n', text)) => (text, true),
                    _ => (there, false),
                };
                if (text, newline) != (piece.text, piece.newline) {
                    return None;
                }
            }
            match line.kind {
                DiffLineKind::Context => out.push(piece),
                _ if of_base => old.push(piece),
                _ => new.push(piece),
            }
        }
        out.block(&mut old, &mut new, undo);
    }
    rest.for_each(|l| out.push_raw(l));
    Some(out.0)
}

#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn push(&mut self, p: Piece<'_>) {
        self.separate(p.text.ends_with(b"\r"));
        self.0.extend_from_slice(p.text);
        if p.newline {
            self.0.push(b'\n');
        }
    }

    fn push_raw(&mut self, line: &[u8]) {
        self.separate(line.ends_with(b"\r\n"));
        self.0.extend_from_slice(line);
    }

    /// 末尾に改行のない行の後ろに続けるときは、つながらないように改行を足す。
    fn separate(&mut self, crlf: bool) {
        if self.0.last().is_none_or(|b| *b == b'\n') {
            return;
        }
        let first = self.0.iter().position(|b| *b == b'\n');
        let crlf = crlf || first.is_some_and(|i| i > 0 && self.0[i - 1] == b'\r');
        self.0.extend_from_slice(if crlf { b"\r\n" } else { b"\n" });
    }

    /// 続いている「-」と「+」のひとかたまり。`old` は今ある行（選んだものを除く）、`new` は
    /// 入れる行（選んだものを入れる）。
    ///
    /// 書き換えた行は、除いた行のあった場所に入れる。2 行を書き換えて 1 行目だけを選んだとき、
    /// 残した 2 行目の後ろに回ってしまわないようにする。
    fn block(&mut self, old: &mut Vec<Piece<'_>>, new: &mut Vec<Piece<'_>>, undo: bool) {
        let place = |i: usize| {
            let taken = |n: &usize| old[*n].picked;
            let len = old.len();
            let before = (0..len.min(i + 1)).rev().find(taken);
            match before.or_else(|| (i.min(len)..len).find(taken)) {
                Some(n) => n + 1,
                // 何も除かないなら、差分で見えているとおり、「-」の行が先になるように入れる
                None if undo => 0,
                None => len,
            }
        };
        let mut done = 0;
        for (i, n) in new.iter().enumerate().filter(|(_, n)| n.picked) {
            let to = place(i).max(done);
            old[done..to]
                .iter()
                .filter(|o| !o.picked)
                .for_each(|o| self.push(*o));
            done = to;
            self.push(*n);
        }
        old[done..]
            .iter()
            .filter(|o| !o.picked)
            .for_each(|o| self.push(*o));
        old.clear();
        new.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `picks` は差分の行の番号。
    fn staged(diff: &str, base: &str, picks: &[usize], undo: bool) -> String {
        let raw = split_diff(diff.as_bytes());
        let picked = picks.iter().map(|i| (0, *i)).collect();
        let out = compose(base.as_bytes(), &raw.hunks, &picked, undo).unwrap();
        String::from_utf8(out).unwrap()
    }

    const REWRITE: &str = "diff --git a/a b/a\n@@ -1,4 +1,5 @@\n 0\n-a\n-b\n+A\n+B\n+C\n 9\n";

    #[test]
    fn rewritten_lines_take_the_place_of_the_old_ones() {
        let s = |picks: &[usize]| staged(REWRITE, "0\na\nb\n9\n", picks, false);
        assert_eq!(s(&[1, 3]), "0\nA\nb\n9\n");
        assert_eq!(s(&[2, 4]), "0\na\nB\n9\n");
        assert_eq!(s(&[1, 2, 3, 4, 5]), "0\nA\nB\nC\n9\n");
        // 消すだけ・足すだけ
        assert_eq!(s(&[1]), "0\nb\n9\n");
        assert_eq!(s(&[5]), "0\na\nb\nC\n9\n");
        assert_eq!(s(&[3, 4, 5]), "0\na\nb\nA\nB\nC\n9\n");
        assert_eq!(s(&[2, 3]), "0\na\nA\n9\n");
    }

    #[test]
    fn unstaging_puts_the_old_lines_back() {
        let s = |picks: &[usize]| staged(REWRITE, "0\nA\nB\nC\n9\n", picks, true);
        assert_eq!(s(&[1, 3]), "0\na\nB\nC\n9\n");
        assert_eq!(s(&[1, 2, 3, 4, 5]), "0\na\nb\n9\n");
        assert_eq!(s(&[5]), "0\nA\nB\n9\n");
        assert_eq!(s(&[1]), "0\na\nA\nB\nC\n9\n");
    }

    #[test]
    fn lines_never_join_at_a_missing_newline() {
        let diff = "diff --git a/a b/a\n@@ -1 +1,2 @@\n-a\n\\ No newline at end of file\n+a\n+b\n";
        assert_eq!(staged(diff, "a", &[3], false), "a\nb\n");
        assert_eq!(staged(diff, "a", &[0, 2], false), "a\n");
        assert_eq!(staged(diff, "a\nb\n", &[2, 3], true), "");
        assert_eq!(staged(diff, "a\nb\n", &[0, 2, 3], true), "a");
        let diff = "diff --git a/a b/a\n@@ -1,2 +1,2 @@\n x\r\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file\n";
        assert_eq!(staged(diff, "x\r\na", &[3], false), "x\r\na\r\nb");
    }

    #[test]
    fn a_base_that_does_not_match_is_refused() {
        let raw = split_diff(REWRITE.as_bytes());
        let picked = Picked::from([(0, 1)]);
        for base in ["0\na\nX\n9\n", "0\na\n", ""] {
            assert!(compose(base.as_bytes(), &raw.hunks, &picked, false).is_none());
        }
    }
}
