//! 不具合の入ったコミットを探す（`git bisect`）。
//!
//! 動かすのは git の bisect そのもので、ferroline は自分の控えを持たない。今どこまで絞れたかは、
//! いつも `.git/BISECT_*` と `refs/bisect/*` から読む。アプリを閉じて開き直しても、ターミナルで
//! 始めた・進めた・終えたときも、同じように見せられる。
//!
//! git は、古いコミットへ移るときに「無視しているファイル」を黙って上書きする。移る先に同じ場所の
//! ファイルがあるときは、移る前に止める。

use std::collections::{BTreeSet, HashSet};

use super::ops::join;
use super::parse::Head;
use super::tidy::names;
use super::{GitError, GitResult, Repo};

/// 「不具合がない」コミットの候補として読む数（タグとコミットで、それぞれ）。
const CHOICES: usize = 300;
/// サブモジュールの位置の印。中のファイルは、コミットを移っても git は触らない。
const SUBMODULE: &str = "160000";

/// 途中の不具合探し。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bisect {
    pub start: Start,
    pub bad: Option<String>,
    /// `bad` より前に「ある」と答えたもの
    pub was_bad: Vec<String>,
    pub good: Vec<String>,
    pub skipped: Vec<String>,
    /// 「ある」と「ない」の呼び方。ターミナルで変えて始めたときだけ、`bad`・`good` と違う
    pub terms: (String, String),
    pub at: At,
}

/// 始める前にいたところ。終わると、ここへ戻る。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// ブランチの名前か、直接開いていたコミットのハッシュ
    pub name: String,
    pub is_branch: bool,
    /// 今あるコミット。None なら、その間にブランチが消えた・名前が変わった
    pub hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    /// 「ある」と「ない」が、まだそろっていない（ターミナルで始めたとき）
    Waiting,
    /// `commit` を確かめているところ
    Testing {
        commit: String,
        /// まだ疑わしいコミット（「ある」と分かっているものを含む）
        suspects: HashSet<String>,
        /// 調べるコミットから、外で離れている
        away: bool,
    },
    Found(String),
    /// 残りが飛ばしたコミットだけで、どれなのか決められない
    Unsure(HashSet<String>),
}

impl Bisect {
    /// まだ疑わしいコミット。決まっていなければ None。
    pub fn suspects(&self) -> Option<&HashSet<String>> {
        match &self.at {
            At::Testing { suspects, .. } | At::Unsure(suspects) => Some(suspects),
            _ => None,
        }
    }
}

/// 疑わしいコミットが `n` 件のとき、あと何回確かめると見つかるか。
pub fn steps(n: usize) -> u32 {
    n.max(1).next_power_of_two().ilog2()
}

/// 確かめた結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Bad,
    Good,
    Skip,
}

/// 「不具合がない」コミットの候補。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub hash: String,
    pub tag: Option<String>,
    pub subject: String,
}

/// 始める前に決めること。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    /// 不具合があるコミット
    pub bad: Candidate,
    /// それより古いもの。タグ、コミットの順で、それぞれ新しい順
    pub good: Vec<Candidate>,
    /// 終わると戻るところ（ブランチの名前か、短いハッシュ）
    pub back: String,
}

/// 不具合探しを始められない・進められない理由。どれも、何も変えずに止まっている。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BisectRefusal {
    /// マージ・リベースなどの途中
    InProgress,
    /// コミットの整理が途中
    Tidying,
    /// 「元に戻す」が途中
    Undoing,
    Conflicted,
    /// もう始まっている
    Already,
    /// コミットしていない変更がある
    Changed(Vec<String>),
    /// 移ると上書きされる、Git に入れていないファイルがある
    InTheWay(Vec<String>),
    /// 「ない」コミットが、「ある」コミットより前のものではない
    NotOlder,
    /// より古いコミットがない
    NothingOlder,
    /// 見ている間に、外で進んだ・終わった
    Moved,
    /// 戻る先のブランチが、もうない
    StartGone(String),
    /// どのブランチにもないコミットの上にいる。戻ると見失う
    Loose(usize),
}

type Checked<T> = GitResult<Result<T, BisectRefusal>>;

/// `Err(理由)` なら、そのまま返す。
macro_rules! check {
    ($e:expr) => {
        match $e? {
            Ok(v) => v,
            Err(why) => return Ok(Err(why)),
        }
    };
}

impl Repo {
    /// 不具合探しの途中か。git は起動しない。
    pub fn is_bisecting(&self) -> bool {
        let there = |f: &str| self.git_dir().join(f).exists();
        there("BISECT_START") || there("BISECT_LOG")
    }

    /// 不具合探しの途中なら断る。git は警告を出すだけで、そのまま動いてしまう。
    pub(super) fn refuse_while_bisecting(&self) -> GitResult<()> {
        if !self.is_bisecting() {
            return Ok(());
        }
        Err(GitError {
            command: "git bisect".into(),
            message: crate::text::BISECT_FIRST.into(),
        })
    }

    /// 途中の不具合探しを読む。途中でなければ git を起動しない。
    pub fn bisect(&self) -> GitResult<Option<Bisect>> {
        if !self.is_bisecting() {
            return Ok(None);
        }
        let read = |f: &str| {
            let text = std::fs::read_to_string(self.git_dir().join(f));
            text.unwrap_or_default()
        };
        let terms = read("BISECT_TERMS");
        let mut terms = terms.lines().map(str::to_string);
        let bad_term = terms.next().unwrap_or_else(|| "bad".into());
        let good_term = terms.next().unwrap_or_else(|| "good".into());
        let start = read("BISECT_START").trim().to_string();
        let (refs, start, head) = std::thread::scope(|s| {
            let refs = s.spawn(|| {
                self.run([
                    "for-each-ref",
                    "--format=%(refname:strip=2)%00%(objectname)",
                    "refs/bisect/",
                ])
            });
            let start = s.spawn(|| self.bisect_origin(&start));
            (join(refs), join(start), self.head_commit())
        });
        let (refs, start, head) = (refs?, start?, head?);
        let (mut bad, mut good, mut skipped) = (None, Vec::new(), Vec::new());
        for line in refs.lines() {
            let Some((name, hash)) = line.split_once('\0') else {
                continue;
            };
            let is = |term: &str| {
                let rest = name.strip_prefix(term);
                rest.is_some_and(|r| r.starts_with('-'))
            };
            if name == bad_term {
                bad = Some(hash.to_string());
            } else if is(&good_term) {
                good.push(hash.to_string());
            } else if is("skip") {
                skipped.push(hash.to_string());
            }
        }
        // `refs/bisect/bad` は最後に答えたものだけを指すので、その前の分は記録から読む
        let said = format!("# {bad_term}: [");
        let log = read("BISECT_LOG");
        let was_bad = log.lines().filter_map(|l| {
            let hash = l.strip_prefix(&said)?.split(']').next()?;
            (Some(hash) != bad.as_deref()).then(|| hash.to_string())
        });
        let was_bad = was_bad.collect();
        let mut b = Bisect {
            start,
            bad,
            was_bad,
            good,
            skipped,
            terms: (bad_term, good_term),
            at: At::Waiting,
        };
        let Some(bad) = b.bad.clone().filter(|_| !b.good.is_empty()) else {
            return Ok(Some(b));
        };
        let mut args = vec!["rev-list".to_string()];
        if self.git_dir().join("BISECT_FIRST_PARENT").exists() {
            args.push("--first-parent".into());
        }
        args.push(bad.clone());
        args.extend(b.good.iter().map(|g| format!("^{g}")));
        args.push("--".into());
        // ターミナルから、フォルダを絞って始めたとき
        args.extend(unquote(&read("BISECT_NAMES")));
        let suspects = self.run(&args)?;
        let suspects: HashSet<String> = suspects.lines().map(str::to_string).collect();
        let mut open = suspects
            .iter()
            .filter(|h| **h != bad && !b.skipped.contains(h));
        b.at = if suspects.iter().all(|h| *h == bad) {
            At::Found(bad)
        } else if open.next().is_none() {
            At::Unsure(suspects)
        } else {
            let expected = read("BISECT_EXPECTED_REV").trim().to_string();
            let commit = match (expected.is_empty(), &head) {
                (false, _) => expected,
                (true, Some(h)) => h.clone(),
                (true, None) => bad,
            };
            // `--no-checkout` で始めたときは、ファイルもブランチも動かない
            let stays = self.git_dir().join("BISECT_HEAD").exists();
            At::Testing {
                away: !stays && head.as_ref() != Some(&commit),
                commit,
                suspects,
            }
        };
        Ok(Some(b))
    }

    /// 始める前にいたところが、今どうなっているか。
    fn bisect_origin(&self, name: &str) -> GitResult<Start> {
        let find = |rev: &str| -> GitResult<Option<String>> {
            let rev = format!("{rev}^{{commit}}");
            let out = self.run_raw(["rev-parse", "--verify", "-q", &rev])?;
            Ok((out.status == 0).then(|| out.stdout.trim().to_string()))
        };
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let branch = find(&format!("refs/heads/{name}"))?;
        let looks_like_hash = name.len() >= 40 && name.bytes().all(|b| b.is_ascii_hexdigit());
        let is_branch = branch.is_some() || !looks_like_hash;
        let hash = match branch {
            None if looks_like_hash => find(name)?,
            hash => hash,
        };
        Ok(Start {
            name: name.to_string(),
            is_branch,
            hash,
        })
    }

    fn head_commit(&self) -> GitResult<Option<String>> {
        if let Head::Detached(hash) = self.read_head()? {
            return Ok(Some(hash));
        }
        let out = self.run_raw(["rev-parse", "--verify", "-q", "HEAD"])?;
        Ok((out.status == 0).then(|| out.stdout.trim().to_string()))
    }

    /// ほかの操作の途中でないか。
    pub(super) fn nothing_else_running(&self) -> Checked<()> {
        if self.tidy_unfinished()? {
            return Ok(Err(BisectRefusal::Tidying));
        }
        if self.in_progress().is_some() {
            return Ok(Err(BisectRefusal::InProgress));
        }
        if self.read_undo_log()?.interrupted().is_some() {
            return Ok(Err(BisectRefusal::Undoing));
        }
        if !self.run(["ls-files", "-u"])?.is_empty() {
            return Ok(Err(BisectRefusal::Conflicted));
        }
        Ok(Ok(()))
    }

    /// 始められる状態か。
    fn bisect_ready(&self) -> Checked<()> {
        if self.is_bisecting() {
            return Ok(Err(BisectRefusal::Already));
        }
        check!(self.nothing_else_running());
        let changed = self.tracked_changes()?;
        Ok(if changed.is_empty() {
            Ok(())
        } else {
            Err(BisectRefusal::Changed(changed))
        })
    }

    /// `bad` から始められるかを確かめ、「不具合がない」コミットの候補を読む。何も変えない。
    pub fn bisect_choices(&self, bad: &str) -> Checked<Choices> {
        check!(self.bisect_ready());
        let count = format!("--count={CHOICES}");
        let max = format!("--max-count={}", CHOICES + 1);
        let merged = format!("--merged={bad}");
        let (tags, commits) = std::thread::scope(|s| {
            let tags = s.spawn(|| {
                self.run([
                    "for-each-ref",
                    &merged,
                    "--sort=-creatordate",
                    &count,
                    "--format=%(refname:strip=2)%1f%(objectname)%1f%(contents:subject)\
                     %1f%(*objectname)%1f%(*contents:subject)",
                    "refs/tags/",
                ])
            });
            let commits = self.run([
                "log",
                &max,
                "--topo-order",
                "--no-show-signature",
                "--format=%H%x1f%s",
                bad,
                "--",
            ]);
            (join(tags), commits)
        });
        let (tags, commits) = (tags?, commits?);
        let mut commits = commits.lines().filter_map(|l| {
            let (hash, subject) = l.split_once('\x1f')?;
            Some(Candidate {
                hash: hash.into(),
                tag: None,
                subject: subject.into(),
            })
        });
        let Some(bad) = commits.next() else {
            return Ok(Err(BisectRefusal::NothingOlder));
        };
        let mut good: Vec<Candidate> = tags
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\x1f').collect();
                let [tag, own, own_subject, commit, subject] = f[..] else {
                    return None;
                };
                // 注釈付きのタグは、指しているコミットのほうを使う
                let (hash, subject) = match commit {
                    "" => (own, own_subject),
                    _ => (commit, subject),
                };
                Some(Candidate {
                    hash: hash.into(),
                    tag: Some(tag.into()),
                    subject: subject.into(),
                })
            })
            .filter(|c| c.hash != bad.hash)
            .collect();
        good.extend(commits);
        if good.is_empty() {
            return Ok(Err(BisectRefusal::NothingOlder));
        }
        let back = match self.read_head()? {
            Head::Branch(full) => super::undo::short_ref(&full),
            Head::Detached(hash) => super::parse::short(&hash).to_string(),
        };
        Ok(Ok(Choices { bad, good, back }))
    }

    /// `good` より後で `bad` までにあるコミットの数。
    pub fn bisect_count(&self, bad: &str, good: &str) -> Checked<usize> {
        let older = self.run_raw(["merge-base", "--is-ancestor", good, bad])?;
        if older.status != 0 {
            return Ok(Err(BisectRefusal::NotOlder));
        }
        let range = format!("{good}..{bad}");
        let n = self.run(["rev-list", "--count", &range, "--"])?;
        Ok(match n.trim().parse() {
            Ok(0) | Err(_) => Err(BisectRefusal::NotOlder),
            Ok(n) => Ok(n),
        })
    }

    /// 始める。真ん中のコミットへ移る。
    pub fn bisect_start(&self, bad: &str, good: &str) -> Checked<()> {
        check!(self.bisect_ready());
        check!(self.bisect_count(bad, good));
        let paths = self.paths_in(bad, &[good.to_string()])?;
        check!(self.can_move(&paths));
        match self.run(["bisect", "start", bad, good, "--"]) {
            Ok(_) => Ok(Ok(())),
            Err(e) => {
                // 途中まで書いた印だけが残ると、始まったように見えてしまう
                if self.is_bisecting() {
                    let _ = self.run(["bisect", "reset"]);
                }
                Err(e)
            }
        }
    }

    /// `commit` を確かめた結果を伝え、次のコミットへ移る。
    pub fn bisect_mark(&self, commit: &str, mark: Mark) -> Checked<()> {
        let Some(b) = self.bisect()? else {
            return Ok(Err(BisectRefusal::Moved));
        };
        let At::Testing {
            commit: now,
            away: false,
            ..
        } = &b.at
        else {
            return Ok(Err(BisectRefusal::Moved));
        };
        let (Some(bad), true) = (&b.bad, now == commit) else {
            return Ok(Err(BisectRefusal::Moved));
        };
        check!(self.nothing_else_running());
        let paths = self.paths_in(bad, &b.good)?;
        check!(self.can_move(&paths));
        let term = match mark {
            Mark::Bad => b.terms.0.as_str(),
            Mark::Good => b.terms.1.as_str(),
            Mark::Skip => "skip",
        };
        let out = self.run_raw(["bisect", term, commit])?;
        // 2 は、残りが飛ばしたコミットだけになったとき。失敗ではない
        if matches!(out.status, 0 | 2) {
            return Ok(Ok(()));
        }
        Err(GitError {
            command: format!("git bisect {term} {commit}"),
            message: super::pick_message(&out),
        })
    }

    /// 外で離れていたときに、調べるコミットへ戻る。
    pub fn bisect_return(&self) -> Checked<()> {
        let Some(Bisect {
            at: At::Testing { commit, .. },
            ..
        }) = self.bisect()?
        else {
            return Ok(Err(BisectRefusal::Moved));
        };
        check!(self.nothing_else_running());
        check!(self.nothing_loose(None));
        let paths = self.paths_from_here(&commit)?;
        check!(self.can_move(&paths));
        self.run([
            "checkout",
            "-q",
            "--no-overwrite-ignore",
            "--detach",
            &commit,
        ])?;
        Ok(Ok(()))
    }

    /// 終わって、始める前のところへ戻る。`stay` なら、今のコミットのまま終わる。
    pub fn bisect_end(&self, stay: bool) -> Checked<()> {
        let Some(b) = self.bisect()? else {
            // 外でもう終わっている
            return Ok(Err(BisectRefusal::Moved));
        };
        check!(self.nothing_else_running());
        if stay {
            self.run(["bisect", "reset", "HEAD"])?;
            return Ok(Ok(()));
        }
        let Some(back) = &b.start.hash else {
            return Ok(Err(BisectRefusal::StartGone(b.start.name)));
        };
        check!(self.nothing_loose(Some(back)));
        let paths = self.paths_from_here(back)?;
        check!(self.can_move(&paths));
        self.run(["bisect", "reset"])?;
        Ok(Ok(()))
    }

    /// 今いるコミットが、どこかのブランチなどから辿れるか。辿れないと、離れたあとに見失う。
    fn nothing_loose(&self, back: Option<&String>) -> Checked<()> {
        let mut args = vec![
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--branches",
            "--tags",
            "--remotes",
            "--glob=refs/bisect/*",
        ];
        args.extend(back.map(String::as_str));
        let n = self.run(args)?.trim().parse().unwrap_or(0);
        Ok(match n {
            0 => Ok(()),
            n => Err(BisectRefusal::Loose(n)),
        })
    }

    /// `bad` から `good` の手前までの、どのコミットへ移っても変わりうるファイル。
    fn paths_in(&self, bad: &str, good: &[String]) -> GitResult<BTreeSet<String>> {
        let mut args = vec![
            "log".to_string(),
            "-m".into(),
            "--raw".into(),
            "--no-renames".into(),
            "--no-show-signature".into(),
            "-z".into(),
            "--format=".into(),
            bad.into(),
        ];
        args.extend(good.iter().map(|g| format!("^{g}")));
        args.push("--".into());
        let (range, here) = std::thread::scope(|s| {
            let range = s.spawn(|| self.run(&args));
            (range.join(), self.paths_from_here(bad))
        });
        let range = range.map_err(|_| GitError {
            command: "git log".into(),
            message: "internal error: reader thread panicked".into(),
        })??;
        let mut paths = here?;
        paths.extend(raw_paths(&range));
        Ok(paths)
    }

    /// 今いるコミットから `to` へ移ると変わるファイル。
    fn paths_from_here(&self, to: &str) -> GitResult<BTreeSet<String>> {
        let out = self.run([
            "diff-tree",
            "-r",
            "--raw",
            "--no-renames",
            "-z",
            "HEAD",
            to,
            "--",
        ])?;
        Ok(raw_paths(&out).collect())
    }

    /// `paths` が変わるところへ移っても、手元の変更とファイルが失われないか。
    fn can_move(&self, paths: &BTreeSet<String>) -> Checked<()> {
        let changed = self.tracked_changes()?;
        let changed: Vec<String> = changed.into_iter().filter(|p| paths.contains(p)).collect();
        if !changed.is_empty() {
            return Ok(Err(BisectRefusal::Changed(changed)));
        }
        let tracked: HashSet<String> = names(&self.run(["ls-files", "-z"])?).into_iter().collect();
        let new = paths.iter().filter(|p| !tracked.contains(*p));
        let in_the_way = self.untracked_at(new.map(String::as_str))?;
        Ok(if in_the_way.is_empty() {
            Ok(())
        } else {
            Err(BisectRefusal::InTheWay(in_the_way))
        })
    }
}

/// `--raw -z` の出力にある、ファイルの場所。サブモジュールの位置だけの変化は除く。
fn raw_paths(out: &str) -> impl Iterator<Item = String> {
    let mut fields = out.split('\0');
    std::iter::from_fn(move || {
        loop {
            let head = fields.next()?.trim_start_matches('\n');
            // 例: `:100644 100644 1234 5678 M`
            let Some(head) = head.strip_prefix(':') else {
                continue;
            };
            let path = fields.next()?;
            let mut modes = head.split(' ').take(2);
            let file = modes.any(|m| m != SUBMODULE && m != "000000");
            if file {
                return Some(path.to_string());
            }
        }
    })
}

/// git がシェル向けに `'…'` で囲んで並べた言葉を分ける。
fn unquote(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut chars = line.trim_end_matches(['\r', '\n']).chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            ' ' if !quoted => words.extend(word.take()),
            '\\' if !quoted => word.get_or_insert_default().extend(chars.next()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

#[cfg(test)]
mod tests {
    use super::{raw_paths, steps, unquote};

    #[test]
    fn steps_are_halvings() {
        let all: Vec<u32> = [1, 2, 3, 4, 5, 18, 1000].map(steps).to_vec();
        assert_eq!(all, [0, 1, 2, 2, 3, 5, 10]);
    }

    #[test]
    fn quoted_names_are_split() {
        assert_eq!(
            unquote(" 'a b' 'it'\\''s' 'c'\n"),
            ["a b", "it's", "c"].map(String::from)
        );
        assert!(unquote("\n").is_empty());
    }

    #[test]
    fn submodule_moves_are_not_files() {
        let out = "\n:100644 100644 1 2 M\0a b\0:160000 160000 1 2 M\0sub\0\
                   :000000 160000 0 2 A\0new\0:160000 100644 1 2 T\0was\0\n:000000 100644 0 1 A\0c\0";
        assert_eq!(raw_paths(out).collect::<Vec<_>>(), ["a b", "was", "c"]);
    }
}
