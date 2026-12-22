//! unified diff（`git diff` の出力）を読み、表示しやすい形にする。

use std::ops::Range;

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
    /// `diff --git` から `+++` までのヘッダー行（hunk 単位のパッチを作るときに使う）
    pub header: Vec<String>,
    pub hunks: Vec<Hunk>,
    pub binary: bool,
}

impl FileDiff {
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty() && !self.binary
    }

    /// 指定した hunk だけを含むパッチを作る（`git apply --cached` に渡す）。
    pub fn patch_for_hunk(&self, index: usize) -> Option<String> {
        let hunk = self.hunks.get(index)?;
        let mut s = String::new();
        for h in &self.header {
            s.push_str(h);
            s.push('\n');
        }
        s.push_str(&hunk.header);
        s.push('\n');
        for l in &hunk.lines {
            let prefix = match l.kind {
                DiffLineKind::Context => ' ',
                DiffLineKind::Added => '+',
                DiffLineKind::Removed => '-',
                DiffLineKind::NoNewline => '\\',
            };
            s.push(prefix);
            s.push_str(&l.text);
            s.push('\n');
        }
        Some(s)
    }
}

/// 1 ファイル分の `git diff` の出力を読む（複数ファイル分が来たら最初の 1 つだけ）。
pub fn parse_diff(out: &str) -> FileDiff {
    let mut diff = FileDiff::default();
    let mut in_header = true;
    let mut seen_file = false;
    let mut old_no = 0u32;
    let mut new_no = 0u32;
    for raw in out.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.starts_with("diff --git ") {
            if seen_file {
                break;
            }
            seen_file = true;
            in_header = true;
            diff.header.push(line.to_string());
            continue;
        }
        if line.starts_with("@@") {
            in_header = false;
            if let Some(h) = parse_hunk_header(line) {
                old_no = h.old_start;
                new_no = h.new_start;
                diff.hunks.push(h);
            }
            continue;
        }
        if in_header {
            if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
                diff.binary = true;
            }
            if !line.is_empty() {
                diff.header.push(line.to_string());
            }
            continue;
        }
        let Some(hunk) = diff.hunks.last_mut() else {
            continue;
        };
        let (kind, text) = match line.chars().next() {
            Some('+') => (DiffLineKind::Added, &line[1..]),
            Some('-') => (DiffLineKind::Removed, &line[1..]),
            Some(' ') => (DiffLineKind::Context, &line[1..]),
            Some('\\') => (DiffLineKind::NoNewline, &line[1..]),
            // 末尾の空行など
            _ => continue,
        };
        let (o, n) = match kind {
            DiffLineKind::Context => {
                let r = (Some(old_no), Some(new_no));
                old_no += 1;
                new_no += 1;
                r
            }
            DiffLineKind::Added => {
                let r = (None, Some(new_no));
                new_no += 1;
                r
            }
            DiffLineKind::Removed => {
                let r = (Some(old_no), None);
                old_no += 1;
                r
            }
            DiffLineKind::NoNewline => (None, None),
        };
        hunk.lines.push(DiffLine {
            kind,
            old_no: o,
            new_no: n,
            text: text.to_string(),
        });
    }
    diff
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

/// 左右に並べる表示用の 1 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBySideRow {
    pub left: Option<DiffLine>,
    pub right: Option<DiffLine>,
}

/// hunk の行を左右に並べる。削除と追加が続く部分は横に並べて対応させる。
pub fn side_by_side(hunk: &Hunk) -> Vec<SideBySideRow> {
    let mut rows = Vec::new();
    let mut removed: Vec<DiffLine> = Vec::new();
    let mut added: Vec<DiffLine> = Vec::new();
    let flush =
        |rows: &mut Vec<SideBySideRow>, removed: &mut Vec<DiffLine>, added: &mut Vec<DiffLine>| {
            let n = removed.len().max(added.len());
            let mut r = removed.drain(..);
            let mut a = added.drain(..);
            for _ in 0..n {
                rows.push(SideBySideRow {
                    left: r.next(),
                    right: a.next(),
                });
            }
        };
    for l in &hunk.lines {
        match l.kind {
            DiffLineKind::Removed => {
                if !added.is_empty() {
                    flush(&mut rows, &mut removed, &mut added);
                }
                removed.push(l.clone());
            }
            DiffLineKind::Added => added.push(l.clone()),
            DiffLineKind::Context => {
                flush(&mut rows, &mut removed, &mut added);
                rows.push(SideBySideRow {
                    left: Some(l.clone()),
                    right: Some(l.clone()),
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
        assert_eq!(d.header.len(), 4);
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
        let rows = side_by_side(&d.hunks[0]);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].left.as_ref().unwrap().text, "two");
        assert_eq!(rows[1].right.as_ref().unwrap().text, "TWO");
        assert!(rows[2].left.is_none());
        assert_eq!(rows[2].right.as_ref().unwrap().text, "two and a half");
    }

    #[test]
    fn hunk_patch_roundtrip() {
        let d = parse_diff(SAMPLE);
        let p = d.patch_for_hunk(0).unwrap();
        assert!(p.starts_with("diff --git a/a.txt b/a.txt\n"));
        assert!(p.contains("@@ -1,3 +1,4 @@ head\n one\n-two\n+TWO\n"));
    }
}
