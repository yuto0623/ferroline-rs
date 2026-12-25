//! unified diff（`git diff` の出力）を読み、表示しやすい形にする。

use std::ops::Range;
use std::sync::Arc;

use super::encoding::Reader;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
    /// `\ No newline at end of file`
    NoNewline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// `@@ -1,3 +1,4 @@ fn main()` の行そのもの
    pub header: String,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub hunks: Vec<Hunk>,
    pub binary: bool,
    /// git の出力そのもの。ステージできる差分だけが持ち、選んだ行をステージするときに、
    /// 見ていたものから変わっていないかを確かめるのに使う
    pub(super) raw: Arc<[u8]>,
    /// 行を選んでステージできない理由
    pub locked: Option<Locked>,
}

/// 差分は見せられるが、行を選んでステージすることはできない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locked {
    Symlink,
    Submodule,
    /// ファイルとリンクが入れ替わったなど
    TypeChanged,
    /// Git LFS の印だけがある
    Lfs,
    /// 設定（textconv）で文字にしたものを見せている
    Converted,
}

impl FileDiff {
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty() && !self.binary
    }

    /// ステージできる差分どうしが、まったく同じか。
    pub fn same_as(&self, other: &FileDiff) -> bool {
        !self.raw.is_empty() && self.raw == other.raw
    }
}

/// `git diff` の出力を、文字にせずに分けたもの。
#[derive(Debug, Default)]
pub(super) struct RawDiff<'a> {
    /// `diff --git` から `+++` までの行
    pub header: Vec<&'a [u8]>,
    pub hunks: Vec<RawHunk<'a>>,
    pub binary: bool,
    /// 2 つ目のファイルの差分が続いていた（最初の 1 つだけを読む）
    pub more: bool,
}

#[derive(Debug)]
pub(super) struct RawHunk<'a> {
    /// 行のほかは読み終えたもの
    pub head: Hunk,
    pub lines: Vec<RawLine<'a>>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct RawLine<'a> {
    pub kind: DiffLineKind,
    /// 行の中身。終わりの `\n` は含まず、`\r` は含む
    pub text: &'a [u8],
}

/// 1 ファイル分の `git diff` の出力を分ける（複数ファイル分が来たら最初の 1 つだけ）。
pub(super) fn split_diff(out: &[u8]) -> RawDiff<'_> {
    let mut diff = RawDiff::default();
    let mut in_header = true;
    // 今の hunk の、まだ読んでいない行の数
    let (mut old_left, mut new_left) = (0u32, 0u32);
    for line in out.split(|b| *b == b'\n') {
        let in_hunk = old_left > 0 || new_left > 0;
        if !in_hunk && line.starts_with(b"diff --git ") {
            if !diff.header.is_empty() {
                diff.more = true;
                break;
            }
            diff.header.push(line);
            continue;
        }
        if !in_hunk && line.starts_with(b"@@") {
            in_header = false;
            // 見出しの後ろには、ファイルの中の行が付く。UTF-8 とは限らない
            if let Some(head) = parse_hunk_header(&String::from_utf8_lossy(line)) {
                (old_left, new_left) = (head.old_count, head.new_count);
                diff.hunks.push(RawHunk {
                    head,
                    lines: Vec::new(),
                });
            }
            continue;
        }
        if in_header {
            if line.starts_with(b"Binary files ") || line.starts_with(b"GIT binary patch") {
                diff.binary = true;
            }
            if !line.is_empty() {
                diff.header.push(line);
            }
            continue;
        }
        let Some(hunk) = diff.hunks.last_mut() else {
            continue;
        };
        let (kind, text) = match line.split_first() {
            Some((b'+', text)) => (DiffLineKind::Added, text),
            Some((b'-', text)) => (DiffLineKind::Removed, text),
            Some((b' ', text)) => (DiffLineKind::Context, text),
            Some((b'\\', text)) => (DiffLineKind::NoNewline, text),
            // 設定によっては、変わっていない空の行の頭の空白が省かれる
            None if in_hunk => (DiffLineKind::Context, line),
            _ => continue,
        };
        if matches!(kind, DiffLineKind::Context | DiffLineKind::Removed) {
            old_left = old_left.saturating_sub(1);
        }
        if matches!(kind, DiffLineKind::Context | DiffLineKind::Added) {
            new_left = new_left.saturating_sub(1);
        }
        hunk.lines.push(RawLine { kind, text });
    }
    diff
}

pub(super) fn parse_diff_bytes(out: &[u8]) -> FileDiff {
    show(&split_diff(out))
}

/// 1 ファイル分の `git diff` の出力を読む。
pub fn parse_diff(out: &str) -> FileDiff {
    parse_diff_bytes(out.as_bytes())
}

/// 画面に出せる形にする。
pub(super) fn show(raw: &RawDiff<'_>) -> FileDiff {
    let reader = Reader::of(raw.hunks.iter().flat_map(|h| &h.lines).map(|l| l.text));
    let hunks = raw.hunks.iter().map(|h| {
        let (mut old_no, mut new_no) = (h.head.old_start, h.head.new_start);
        let take = |no: &mut u32| {
            *no += 1;
            Some(*no - 1)
        };
        let lines = h.lines.iter().map(|l| {
            let (old, new) = match l.kind {
                DiffLineKind::Context => (take(&mut old_no), take(&mut new_no)),
                DiffLineKind::Added => (None, take(&mut new_no)),
                DiffLineKind::Removed => (take(&mut old_no), None),
                DiffLineKind::NoNewline => (None, None),
            };
            DiffLine {
                kind: l.kind,
                old_no: old,
                new_no: new,
                text: reader
                    .read(l.text.strip_suffix(b"\r").unwrap_or(l.text))
                    .into_owned(),
            }
        });
        Hunk {
            lines: lines.collect(),
            ..h.head.clone()
        }
    });
    FileDiff {
        hunks: hunks.collect(),
        binary: raw.binary,
        ..Default::default()
    }
}

fn parse_hunk_header(line: &str) -> Option<Hunk> {
    // @@ -a,b +c,d @@ ...
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@")?;
    let ranges = &rest[..end];
    let mut it = ranges.split(' ');
    let old = it.next()?.strip_prefix('-')?;
    let new = it.next()?.strip_prefix('+')?;
    let (os, oc) = parse_range(old)?;
    let (ns, nc) = parse_range(new)?;
    Some(Hunk {
        header: line.to_string(),
        old_start: os,
        old_count: oc,
        new_start: ns,
        new_count: nc,
        lines: Vec::new(),
    })
}

fn parse_range(s: &str) -> Option<(u32, u32)> {
    match s.split_once(',') {
        Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    }
}

/// 書き換えた行の、変わった部分（それぞれのバイト範囲）。前と後ろの同じ部分を除いた残り。
///
/// 同じ部分が少ない行（ほとんど書き直した行）は、全体が変わったとみて None を返す。
pub fn changed_ranges(old: &str, new: &str) -> Option<(Range<usize>, Range<usize>)> {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let common = old[..prefix].trim_start().len() + old[old.len() - suffix..].trim_end().len();
    let longer = old.trim().len().max(new.trim().len());
    if common * 3 < longer {
        return None;
    }
    Some((prefix..old.len() - suffix, prefix..new.len() - suffix))
}

/// 左右に並べる表示用の 1 行。どちらも `Hunk::lines` の中の番号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideBySideRow {
    pub left: Option<usize>,
    pub right: Option<usize>,
}

/// hunk の行を左右に並べる。削除と追加が続く部分は横に並べて対応させる。
pub fn side_by_side(hunk: &Hunk) -> Vec<SideBySideRow> {
    let mut rows = Vec::new();
    let mut removed: Vec<usize> = Vec::new();
    let mut added: Vec<usize> = Vec::new();
    let flush =
        |rows: &mut Vec<SideBySideRow>, removed: &mut Vec<usize>, added: &mut Vec<usize>| {
            let n = removed.len().max(added.len());
            rows.extend((0..n).map(|i| SideBySideRow {
                left: removed.get(i).copied(),
                right: added.get(i).copied(),
            }));
            removed.clear();
            added.clear();
        };
    for (i, l) in hunk.lines.iter().enumerate() {
        match l.kind {
            DiffLineKind::Removed => {
                if !added.is_empty() {
                    flush(&mut rows, &mut removed, &mut added);
                }
                removed.push(i);
            }
            DiffLineKind::Added => added.push(i),
            DiffLineKind::Context => {
                flush(&mut rows, &mut removed, &mut added);
                rows.push(SideBySideRow {
                    left: Some(i),
                    right: Some(i),
                });
            }
            DiffLineKind::NoNewline => {}
        }
    }
    flush(&mut rows, &mut removed, &mut added);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_part_of_a_rewritten_line() {
        let (a, b) = ("  summary += tax;", "  summary += price * qty;");
        let (o, n) = changed_ranges(a, b).unwrap();
        assert_eq!((&a[o], &b[n]), ("tax", "price * qty"));
        // 文字の途中では切らない
        let (a, b) = ("税率は八パーセント", "税率は十パーセント");
        let (o, n) = changed_ranges(a, b).unwrap();
        assert_eq!((&a[o], &b[n]), ("八", "十"));
        // 追加だけのとき、前の行の範囲は空
        let (o, n) = changed_ranges("foo(a)", "foo(a, b)").unwrap();
        assert!(o.is_empty() && !n.is_empty());
        // 重なる部分を二重に数えない
        let (o, n) = changed_ranges("aa", "aaa").unwrap();
        assert_eq!((o.len(), n.len()), (0, 1));
        assert_eq!(changed_ranges("let a = 1;", "return foo(bar)"), None);
    }

    const SAMPLE: &str = "diff --git a/a.txt b/a.txt
index 1111111..2222222 100644
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,4 @@ head
 one
-two
+TWO
+two and a half
 three
\\ No newline at end of file
";

    #[test]
    fn parses_hunks_and_line_numbers() {
        let d = parse_diff(SAMPLE);
        assert_eq!(d.hunks.len(), 1);
        let h = &d.hunks[0];
        assert_eq!(
            (h.old_start, h.old_count, h.new_start, h.new_count),
            (1, 3, 1, 4)
        );
        let nos: Vec<_> = h.lines.iter().map(|l| (l.old_no, l.new_no)).collect();
        assert_eq!(
            nos,
            vec![
                (Some(1), Some(1)),
                (Some(2), None),
                (None, Some(2)),
                (None, Some(3)),
                (Some(3), Some(4)),
                (None, None)
            ]
        );
    }

    #[test]
    fn side_by_side_pairs_changes() {
        let d = parse_diff(SAMPLE);
        let h = &d.hunks[0];
        let text = |i: Option<usize>| i.map(|i| h.lines[i].text.as_str());
        let rows: Vec<_> = side_by_side(h)
            .iter()
            .map(|r| (text(r.left), text(r.right)))
            .collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1], (Some("two"), Some("TWO")));
        assert_eq!(rows[2], (None, Some("two and a half")));
    }

    #[test]
    fn lines_that_look_like_headers_stay_in_their_hunk() {
        // 空白を省いた空の行と、`-- ` や `++ ` で始まる行
        let d = parse_diff(
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,3 +1,3 @@\n\n--- x\n+++ y\n z\ndiff --git a/b b/b\n@@ -1 +1 @@\n-1\n+2\n",
        );
        let lines: Vec<_> = d.hunks[0]
            .lines
            .iter()
            .map(|l| (l.kind, l.text.as_str()))
            .collect();
        use DiffLineKind::*;
        assert_eq!(
            lines,
            [
                (Context, ""),
                (Removed, "-- x"),
                (Added, "++ y"),
                (Context, "z")
            ]
        );
        assert_eq!(d.hunks.len(), 1);
    }
}
