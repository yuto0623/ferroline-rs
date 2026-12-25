//! 行ごとの作者（`git blame`）。
//!
//! 本文を先に読み、作者は分かった行から少しずつ渡す。長い履歴でも待たせず、途中でやめられる。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::encoding::Reader;
use super::watched::{Ended, stream};
use super::{GitResult, Repo};

/// これより大きいファイルは扱わない。
const MAX_BYTES: u64 = 20 << 20;
/// 1 行に見せる文字の数。1 行にまとめた大きいファイルで、描くのが遅くならないようにする。
const MAX_CHARS: usize = 2000;

/// どの版を見るか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    /// そのコミットの時点。そこにファイルがなければ、`before` の時点
    Commit {
        hash: String,
        before: Option<String>,
    },
    Index,
    Worktree,
}

/// 見られない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cannot {
    Binary,
    TooBig,
    Symlink,
    Submodule,
    /// どの版にもない
    Missing,
}

/// 作者を調べるファイルの本文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub path: String,
    /// 実際に読んだ版
    pub at: At,
    pub lines: Vec<Arc<str>>,
    raw: Arc<[u8]>,
}

/// 1 つ前の版の、コミットとファイルの名前。
pub type Previous = Option<(String, String)>;

/// 行を最後に変えたコミット。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub hash: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub subject: String,
    /// そのコミットの 1 つ前の版。そのコミットでファイルができたなら None
    pub previous: Previous,
}

/// 同じコミットから来た、続いている行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// 最初の行（0 から数える）
    pub start: usize,
    pub count: usize,
    /// そのコミットの版での、最初の行（0 から数える）
    pub from: usize,
    /// まだコミットしていない行なら None
    pub origin: Option<Arc<Origin>>,
}

impl Repo {
    /// 作者を調べるファイルの本文を読む。
    pub fn blame_text(&self, path: &str, at: &At) -> GitResult<Result<Text, Cannot>> {
        let mut at = at.clone();
        let raw = loop {
            let found = match &at {
                At::Commit { hash, .. } => {
                    let out =
                        self.run(["--literal-pathspecs", "ls-tree", "-z", hash, "--", path])?;
                    // 形式: <mode> <type> <object>\t<path>
                    let entry = out.split('\0').next().and_then(|e| e.split_once('\t'));
                    let entry = entry.map(|(head, _)| head.split(' '));
                    entry.and_then(|mut f| Some((f.next()?.to_string(), f.nth(1)?.to_string())))
                }
                At::Index => self.index_entry(path)?,
                At::Worktree => {
                    let full = self.root().join(path);
                    match std::fs::symlink_metadata(&full) {
                        Ok(m) if m.is_symlink() => return Ok(Err(Cannot::Symlink)),
                        Ok(m) if m.is_dir() => return Ok(Err(Cannot::Submodule)),
                        Ok(m) if m.len() > MAX_BYTES => return Ok(Err(Cannot::TooBig)),
                        Ok(_) => break self.read_worktree_file(path)?,
                        Err(_) => None,
                    }
                }
            };
            match (found, &at) {
                (Some((mode, _)), _) if mode == "120000" => return Ok(Err(Cannot::Symlink)),
                (Some((mode, _)), _) if mode == "160000" => return Ok(Err(Cannot::Submodule)),
                (Some((_, blob)), _) => {
                    let size = self.run(["cat-file", "-s", &blob])?;
                    if size.trim().parse::<u64>().is_ok_and(|n| n > MAX_BYTES) {
                        return Ok(Err(Cannot::TooBig));
                    }
                    break self.blob(&blob)?;
                }
                // 消したファイルは、消す前の版を見る
                (None, At::Worktree) => at = At::Index,
                (None, At::Index) if self.has_head()? => {
                    at = At::Commit {
                        hash: self.run(["rev-parse", "HEAD"])?.trim().to_string(),
                        before: None,
                    }
                }
                (
                    None,
                    At::Commit {
                        before: Some(before),
                        ..
                    },
                ) => {
                    at = At::Commit {
                        hash: before.clone(),
                        before: None,
                    }
                }
                (None, _) => return Ok(Err(Cannot::Missing)),
            }
        };
        // git と同じ見分け方
        if raw.iter().take(8000).any(|b| *b == 0) {
            return Ok(Err(Cannot::Binary));
        }
        let lines = || {
            let lines = raw.split_inclusive(|b| *b == b'\n');
            lines.map(|l| {
                let l = l.strip_suffix(b"\n").unwrap_or(l);
                l.strip_suffix(b"\r").unwrap_or(l)
            })
        };
        let reader = Reader::of(lines());
        let lines = lines().map(|l| {
            let text = reader.read(l);
            match text.char_indices().nth(MAX_CHARS) {
                Some((end, _)) => format!("{}…", &text[..end]).into(),
                None => text.into(),
            }
        });
        Ok(Ok(Text {
            path: path.to_string(),
            at,
            lines: lines.collect(),
            raw: raw.clone().into(),
        }))
    }

    /// `text` の各行の作者を調べ、分かった行から `on_part` に渡す。`cancel` を立てるとやめる。
    pub fn blame(
        &self,
        text: &Text,
        cancel: &AtomicBool,
        on_part: &mut dyn FnMut(Part),
    ) -> GitResult<Ended> {
        let whole = Part {
            start: 0,
            count: text.lines.len(),
            from: 0,
            origin: None,
        };
        if whole.count == 0 {
            return Ok(Ended::Done);
        }
        let mut args = vec!["blame", "--incremental", "--no-textconv"];
        // 画面に出した本文と食い違わないよう、読んだものをそのまま渡す
        let input = match &text.at {
            At::Commit { hash, .. } => {
                args.push(hash);
                None
            }
            At::Index | At::Worktree => {
                args.extend(["--contents", "-"]);
                Some(text.raw.clone())
            }
        };
        args.extend(["--", &text.path]);
        let mut parser = Parser::default();
        let mut some = false;
        let ended = stream(self.root(), &args, input, cancel, &mut |line| {
            if let Some(part) = parser.line(line) {
                some = true;
                on_part(part);
            }
        });
        if ended.is_err() && !some && !matches!(text.at, At::Commit { .. }) {
            // 新しいファイルは、最後のコミットにないので調べられない
            let known = format!("HEAD:{}", text.path);
            if self.run_raw(["cat-file", "-e", &known])?.status != 0 {
                on_part(whole);
                return Ok(Ended::Done);
            }
        }
        ended
    }
}

/// `git blame --incremental` の出力の読み取り。
///
/// 作者などは、そのコミットが初めて出たときだけ書かれる。かたまりは `filename` の行で終わる。
#[derive(Default)]
struct Parser {
    commits: HashMap<String, Origin>,
    origins: HashMap<(String, Previous), Arc<Origin>>,
    now: Option<(String, Part)>,
    previous: Previous,
}

impl Parser {
    fn line(&mut self, line: &[u8]) -> Option<Part> {
        let line = String::from_utf8_lossy(line);
        let (key, value) = line.split_once(' ').unwrap_or((&line, ""));
        let Some((hash, part)) = &mut self.now else {
            // <ハッシュ> <元の行> <今の行> <行数>
            let mut n = value.split(' ').map(|n| n.parse::<usize>().ok());
            let (from, start, count) = (n.next()??, n.next()??, n.next()??);
            let part = Part {
                start: start.checked_sub(1)?,
                count,
                from: from.checked_sub(1)?,
                origin: None,
            };
            self.previous = None;
            self.now = Some((key.to_string(), part));
            return None;
        };
        if key == "filename" {
            let committed = hash.bytes().any(|b| b != b'0');
            if committed {
                let id = (hash.clone(), self.previous.take());
                let commits = &self.commits;
                let origin = self
                    .origins
                    .entry(id)
                    .or_insert_with_key(|(hash, previous)| {
                        let mut o = commits.get(hash).cloned().unwrap_or_else(|| blank(hash));
                        o.previous = previous.clone();
                        Arc::new(o)
                    });
                part.origin = Some(origin.clone());
            }
            return self.now.take().map(|(_, part)| part);
        }
        if key == "previous" {
            let (hash, path) = value.split_once(' ')?;
            self.previous = Some((hash.to_string(), unquote(path)));
            return None;
        }
        let commit = self
            .commits
            .entry(hash.clone())
            .or_insert_with_key(|h| blank(h));
        match key {
            "author" => commit.author = value.into(),
            "author-mail" => commit.email = value.trim_matches(['<', '>']).into(),
            "author-time" => commit.time = value.parse().unwrap_or(0),
            "summary" => commit.subject = value.into(),
            _ => {}
        }
        None
    }
}

fn blank(hash: &str) -> Origin {
    Origin {
        hash: hash.to_string(),
        author: String::new(),
        email: String::new(),
        time: 0,
        subject: String::new(),
        previous: None,
    }
}

/// `"` や改行の入った名前は、C 言語の文字列の形で書かれる。
fn unquote(name: &str) -> String {
    let Some(body) = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) else {
        return name.to_string();
    };
    let mut out = Vec::new();
    let mut bytes = body.bytes().peekable();
    while let Some(b) = bytes.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match bytes.next() {
            Some(d @ b'0'..=b'7') => {
                let mut n = u32::from(d - b'0');
                while let Some(d) = bytes.next_if(|b| (b'0'..=b'7').contains(b)) {
                    n = n * 8 + u32::from(d - b'0');
                }
                out.push(n as u8);
            }
            Some(c) => out.push(match c {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'a' => 7,
                b'b' => 8,
                b'v' => 11,
                b'f' => 12,
                c => c,
            }),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_read_as_they_come() {
        let (a, b, z) = ("a".repeat(40), "b".repeat(40), "0".repeat(40));
        let out = format!(
            "{a} 3 5 2\nauthor 青木\nauthor-mail <a@example.com>\nauthor-time 100\n\
             author-tz +0900\nsummary filename の直し\nprevious {b} \"\\346\\227\\245 \\\"x\\\".txt\"\nfilename n.txt\n\
             {a} 9 1 1\nfilename o.txt\n{z} 1 2 1\nauthor External file (--contents)\nfilename n.txt\n"
        );
        let mut p = Parser::default();
        let parts: Vec<Part> = out.lines().filter_map(|l| p.line(l.as_bytes())).collect();
        assert_eq!(parts.len(), 3);
        assert_eq!((parts[0].start, parts[0].count, parts[0].from), (4, 2, 2));
        let first = parts[0].origin.as_ref().unwrap();
        assert_eq!(first.subject, "filename の直し");
        assert_eq!((first.author.as_str(), first.time), ("青木", 100));
        assert_eq!(first.email, "a@example.com");
        assert_eq!(first.previous, Some((b, "日 \"x\".txt".into())));
        // 2 回目は作者が書かれない。前の版は、かたまりごとに違う
        let second = parts[1].origin.as_ref().unwrap();
        assert_eq!((second.author.as_str(), &second.previous), ("青木", &None));
        assert_eq!(parts[2].origin, None);
    }
}
