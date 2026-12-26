//! コミットの整理（並べ替え・まとめ・メッセージの書き直し・削除）。
//!
//! 動かすのは `git rebase -i` で、手順（todo）をこちらで作って渡す。メッセージを直すコミットは、
//! 先に書き直したものを作っておき、それを積む。
//!
//! 始める前の位置・よけた変更・手順は `.git/ferroline/tidy.json` に置き、段階が変わるたびに
//! 書き直す。途中でアプリが閉じても、開き直したときに続けるか、やめて始める前に戻すかを選べる。
//! 要るコミットは、git が片づけてしまわないよう `refs/ferroline/tidy/*` で指しておく。
//! 終わったら「元に戻す」に 1 件として記録する。

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ops::{InProgress, join};
use super::parse::Head;
use super::undo::{Kind, Snapshot, read_state, short_ref, write_json};
use super::{GitError, GitResult, Repo};

#[cfg(test)]
mod tests;

/// 1 度に整理できる数。
pub const LIMIT: usize = 100;
/// 選んだところより下に、続けて見せるプッシュ済みのコミットの数。
const MORE: usize = 8;
/// 要るコミットを指す参照の名前（`own_refs` に渡す）。
const REFS: &str = "tidy";
/// よけた変更に付ける説明の頭。
const STASH_PREFIX: &str = "コミットの整理の前の変更";
/// 改行コードの控えを取るファイルの大きさの上限。
const RAW_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TidyCommit {
    pub hash: String,
    pub subject: String,
    pub message: String,
    pub author: String,
    pub email: String,
    /// 作者の日時（UNIX 秒）
    pub time: i64,
}

/// 並びの下の端が、なぜそこなのか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Below {
    Merge,
    Root,
    Signed,
    /// まだ続いているが、選んだ範囲はここまで
    More,
}

/// 整理できる並び。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TidyRange {
    pub branch: String,
    pub head: String,
    /// 新しい順
    pub commits: Vec<TidyCommit>,
    /// ここから下は、どこかのリモートにある（`commits` の番号。なければ長さと同じ）
    pub published: usize,
    pub below: Below,
    /// 整理の間だけよける、コミットしていない変更の数
    pub uncommitted: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Keep,
    Reword(String),
    /// 下のコミットにまとめる（メッセージは下のものを使う）
    Fold,
    Drop,
}

/// 整理のしかた。新しい順。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TidyPlan {
    pub head: String,
    pub items: Vec<(String, Step)>,
    /// プッシュ済みのコミットを書き換えてよい
    pub published_ok: bool,
}

/// 整理を始められない理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TidyRefusal {
    /// ブランチを開いていない
    Detached,
    /// 選んだコミットが、今のブランチにない
    NotOnBranch,
    Merge,
    Root,
    Signed,
    TooMany,
    /// コミットに署名を付ける設定になっている
    Signing,
    /// 別の操作の途中
    InProgress,
    Bisecting,
    /// 前の整理が途中
    Unfinished,
    /// 「元に戻す」が途中
    Undoing,
    OtherWorktree(String),
    Conflicted,
    /// `git add -N` のファイルは、よけられない
    IntentToAdd(Vec<String>),
    /// 整理の間に現れるファイルと同じ場所に、追跡していないファイルがある
    InTheWay(Vec<String>),
    /// 見ていた間に、ブランチやファイルが動いた
    Moved,
    Published,
    EmptyMessage,
    /// commit-msg フックが、直したメッセージを断った
    Hook(String),
    /// 手順が正しくない（変更がない、全部を消すなど）
    BadPlan,
}

#[derive(Debug, Clone)]
pub enum TidyEnd {
    Done {
        branch: String,
        from: usize,
        to: usize,
        /// よけた変更が整理した結果とぶつかるので、スタッシュに残した
        left_in_stash: bool,
    },
    /// 止まった。コンフリクトでなければ、git の出した文を付ける
    Stopped(Option<GitError>),
}

/// 整理をやめた結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TidyBack {
    Restored {
        /// 止まっている間に変えたものなどを、スタッシュに残した
        left_in_stash: bool,
    },
    /// 外で動いていたので、今の状態のままにした
    LeftAsIs { left_in_stash: bool },
}

/// 途中で止まっている整理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TidyProgress {
    pub branch: String,
    pub at: TidyAt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TidyAt {
    /// コンフリクトやフックの失敗で止まった
    Stopped {
        done: usize,
        total: usize,
        subject: String,
        fold: bool,
    },
    /// 途中でアプリが閉じた、または外で続けられた
    Broken { can_continue: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    /// まだ何も変えていない
    Preparing,
    /// 変更をよけている
    Stashing,
    /// `git rebase` の途中
    Rebasing,
    /// 積み終わり、メッセージの確かめと変更の戻しをしている
    Finishing,
    /// やめて、始める前に戻している
    Aborting,
}

/// 積む 1 件。古い順に並べる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Line {
    /// 積むコミット（メッセージを直したものは、書き直したほう）
    hash: String,
    subject: String,
    message: String,
    /// `author` の行そのもの
    author: String,
    fold: bool,
    skipped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    id: u64,
    phase: Phase,
    /// 完全な名前
    branch: String,
    orig: String,
    base: String,
    lines: Vec<Line>,
    /// 整理する前の数
    from: usize,
    /// `from` のうち、いちばん下の変わらないコミットの数（積み直さない）
    untouched: usize,
    before: Snapshot,
    /// よける変更があった
    dirty: bool,
    stash: Option<String>,
    /// 止まったときの HEAD。続けるときに、外でコミットされていないかを見る
    stopped_at: Option<String>,
    /// 中身の控えを取ったファイル。改行コードまで元どおりにするため
    files: Vec<String>,
}

/// 生のコミット。
#[derive(Debug, Clone)]
struct Raw {
    hash: String,
    tree: String,
    parents: Vec<String>,
    author: String,
    signed: bool,
    message: String,
}

impl Raw {
    fn subject(&self) -> String {
        subject(&self.message)
    }
}

fn subject(message: &str) -> String {
    let first = message.trim_start().lines().next();
    first.unwrap_or_default().trim_end().to_string()
}

/// `rev-list --header` の 1 件を読む。
fn parse_raw(text: &str) -> Option<Raw> {
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let mut lines = head.lines();
    let mut raw = Raw {
        hash: lines.next()?.split(' ').next()?.to_string(),
        tree: String::new(),
        parents: Vec::new(),
        author: String::new(),
        signed: false,
        message: String::new(),
    };
    for l in lines {
        match l.split_once(' ').unwrap_or((l, "")) {
            ("tree", v) => raw.tree = v.into(),
            ("parent", v) => raw.parents.push(v.into()),
            ("author", v) => raw.author = v.into(),
            ("gpgsig" | "gpgsig-sha256", _) => raw.signed = true,
            _ => {}
        }
    }
    let body: Vec<&str> = body
        .lines()
        .map(|l| l.strip_prefix("    ").unwrap_or(l))
        .collect();
    raw.message = body.join("\n").trim_end().to_string();
    (!raw.tree.is_empty()).then_some(raw)
}

/// `名前 <メール> 秒 時差` を分ける。
fn parse_author(line: &str) -> (String, String, i64) {
    let (who, when) = line.rsplit_once('>').unwrap_or((line, ""));
    let (name, email) = who.split_once('<').unwrap_or((who, ""));
    let time = when.split_whitespace().next().and_then(|t| t.parse().ok());
    (name.trim().into(), email.into(), time.unwrap_or_default())
}

impl From<&Raw> for TidyCommit {
    fn from(r: &Raw) -> Self {
        let (author, email, time) = parse_author(&r.author);
        TidyCommit {
            hash: r.hash.clone(),
            subject: r.subject(),
            message: r.message.clone(),
            author,
            email,
            time,
        }
    }
}

/// 整理したあとのコミット（それぞれ、まとまりの先頭の行）。古い順。
fn outcome(lines: &[Line]) -> Vec<&Line> {
    let mut out: Vec<&Line> = Vec::new();
    let mut open = false;
    for l in lines {
        open &= l.fold;
        if !l.skipped {
            if !open {
                out.push(l);
            }
            open = true;
        }
    }
    out
}

/// 改行コードだけが違うか。
fn same_but_eol(a: &[u8], b: &[u8]) -> bool {
    let plain = |v: &[u8]| -> Vec<u8> { v.iter().copied().filter(|c| *c != b'\r').collect() };
    a != b && plain(a) == plain(b)
}

#[cfg(test)]
fn fail_point(at: &str) -> GitResult<()> {
    tests::fail_point(at)
}
#[cfg(not(test))]
fn fail_point(_: &str) -> GitResult<()> {
    Ok(())
}

impl Repo {
    fn tidy_file(&self) -> PathBuf {
        self.own_dir().join("tidy.json")
    }
    fn tidy_copies(&self) -> PathBuf {
        self.own_dir().join("tidy")
    }

    /// 途中の整理の印。
    ///
    /// あるのに読めないときは、「途中の整理はない」とは見なさずエラーにする。見なすと、始める前に
    /// 戻すための控えを、新しい整理が消してしまう。
    fn tidy_state(&self) -> GitResult<Option<State>> {
        let Some(bytes) = read_state(&self.tidy_file())? else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| GitError {
                command: format!("read {}", self.tidy_file().display()),
                message: crate::text::tidy_unreadable(&e.to_string()),
            })
    }

    /// 途中で止まっている整理があるか。
    pub(super) fn tidy_unfinished(&self) -> GitResult<bool> {
        let state = self.tidy_state()?;
        Ok(state.is_some_and(|s| s.phase != Phase::Preparing))
    }

    fn save_tidy(&self, s: &State) -> GitResult<()> {
        write_json(&self.tidy_file(), s)
    }

    fn set_phase(&self, s: &mut State, phase: Phase) -> GitResult<()> {
        s.phase = phase;
        self.save_tidy(s)
    }

    /// 終わったので、控えと印を消す。
    fn clear_tidy(&self) -> GitResult<()> {
        let refs = self.run([
            "for-each-ref",
            "--format=delete %(refname)",
            &self.own_refs(REFS),
        ])?;
        if !refs.is_empty() {
            self.run_with_input(["update-ref", "--stdin"], Some(&refs))?;
        }
        let _ = std::fs::remove_dir_all(self.tidy_copies());
        match std::fs::remove_file(self.tidy_file()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(GitError {
                command: self.tidy_file().display().to_string(),
                message: e.to_string(),
            }),
            _ => Ok(()),
        }
    }

    fn raw_commits(&self, args: &[&str]) -> GitResult<Vec<Raw>> {
        let mut all = vec![
            "-c",
            "i18n.logOutputEncoding=UTF-8",
            "rev-list",
            "--header",
            "--topo-order",
        ];
        all.extend(args);
        let out = self.run(all)?;
        Ok(out
            .split('\0')
            .filter_map(|c| parse_raw(c.trim_start_matches('\n')))
            .collect())
    }

    /// 動いている rebase が、この整理のものか。
    fn rebase_is_ours(&self, s: &State) -> bool {
        let read = |f: &str| {
            let text = std::fs::read_to_string(self.git_dir().join("rebase-merge").join(f));
            text.unwrap_or_default().trim().to_string()
        };
        read("orig-head") == s.orig && read("onto") == s.base && read("head-name") == s.branch
    }

    /// 途中で止まっている整理。git は起動しない（読み直しのたびに呼ぶ）。
    pub fn tidy_progress(&self) -> Option<TidyProgress> {
        let s = self.tidy_state().ok()??;
        if s.phase == Phase::Preparing {
            return None;
        }
        let branch = short_ref(&s.branch);
        let ip = self.in_progress();
        if ip == Some(InProgress::Rebase) && self.rebase_is_ours(&s) && s.phase != Phase::Aborting {
            let read = |f: &str| {
                let text = std::fs::read_to_string(self.git_dir().join("rebase-merge").join(f));
                text.ok().and_then(|t| t.trim().parse::<usize>().ok())
            };
            let done = read("msgnum").unwrap_or(1).max(1);
            let line = s.lines.get(done - 1);
            return Some(TidyProgress {
                branch,
                at: TidyAt::Stopped {
                    done,
                    total: s.lines.len(),
                    subject: line.map(|l| l.subject.clone()).unwrap_or_default(),
                    fold: line.is_some_and(|l| l.fold),
                },
            });
        }
        // 別の操作の途中なら、それが終わってから知らせる
        if ip.is_some() && !self.rebase_is_ours(&s) {
            return None;
        }
        let can_continue = s.phase != Phase::Aborting;
        Some(TidyProgress {
            branch,
            at: TidyAt::Broken { can_continue },
        })
    }

    // ---------------------------------------------------------------
    // 始める前
    // ---------------------------------------------------------------

    /// いつでも確かめること。今のブランチの完全な名前を返す。
    fn tidy_ready(&self) -> GitResult<Result<String, TidyRefusal>> {
        if self.tidy_unfinished()? {
            return Ok(Err(TidyRefusal::Unfinished));
        }
        if self.in_progress().is_some() {
            return Ok(Err(TidyRefusal::InProgress));
        }
        if self.read_undo_log()?.interrupted().is_some() {
            return Ok(Err(TidyRefusal::Undoing));
        }
        if self.is_bisecting() {
            return Ok(Err(TidyRefusal::Bisecting));
        }
        let Head::Branch(branch) = self.read_head()? else {
            return Ok(Err(TidyRefusal::Detached));
        };
        if self.config_get("commit.gpgsign")?.is_some_and(|v| {
            !matches!(v.to_lowercase().as_str(), "" | "false" | "no" | "off" | "0")
        }) {
            return Ok(Err(TidyRefusal::Signing));
        }
        if self.open_elsewhere(&branch)? {
            return Ok(Err(TidyRefusal::OtherWorktree(short_ref(&branch))));
        }
        Ok(Ok(branch))
    }

    /// 別の worktree で、このブランチを開いているか、リベースなどに使っているか。
    fn open_elsewhere(&self, branch: &str) -> GitResult<bool> {
        if !self.common_dir().join("worktrees").exists() {
            return Ok(false);
        }
        if self.busy_branches().contains(branch) {
            return Ok(true);
        }
        let out = self.run(["worktree", "list", "--porcelain"])?;
        let line = format!("branch {branch}");
        Ok(out.lines().filter(|l| *l == line).count() > 1)
    }

    /// `from` から今の先頭までを整理できるか調べる。何も変えない。
    pub fn tidy_range(&self, from: &str) -> GitResult<Result<TidyRange, TidyRefusal>> {
        let branch = match self.tidy_ready()? {
            Ok(b) => b,
            Err(why) => return Ok(Err(why)),
        };
        let max = format!("--max-count={}", LIMIT + MORE + 1);
        let (raws, unpublished, uncommitted, unmerged) = std::thread::scope(|t| {
            let raws = t.spawn(|| self.raw_commits(&[&max, "HEAD"]));
            let unpublished =
                t.spawn(|| self.run(["rev-list", &max, "HEAD", "--not", "--remotes"]));
            let uncommitted = t.spawn(|| self.tracked_changes());
            let unmerged = self.run(["ls-files", "-u"]);
            (join(raws), join(unpublished), join(uncommitted), unmerged)
        });
        let (raws, unpublished, unmerged) = (raws?, unpublished?, unmerged?);
        let unpublished: HashSet<&str> = unpublished.lines().collect();
        let shallow =
            std::fs::read_to_string(self.common_dir().join("shallow")).unwrap_or_default();
        let shallow: HashSet<&str> = shallow.lines().map(str::trim).collect();

        let mut commits: Vec<TidyCommit> = Vec::new();
        let mut published = None;
        let mut below = Below::More;
        let mut found = false;
        let mut extra = 0;
        let mut want: Option<&str> = None;
        for r in &raws {
            // 並びは一直線なので、次は必ず前の親になる
            if want.is_some_and(|w| w != r.hash) {
                break;
            }
            let end = if r.parents.len() > 1 {
                Some(Below::Merge)
            } else if r.parents.is_empty() || shallow.contains(r.hash.as_str()) {
                Some(Below::Root)
            } else {
                r.signed.then_some(Below::Signed)
            };
            if let Some(end) = end {
                below = end;
                break;
            }
            let is_public = !unpublished.contains(r.hash.as_str());
            if found {
                // 選んだところより下は、プッシュ済みのものを数件だけ続けて見せる
                if !is_public || extra == MORE {
                    break;
                }
                extra += 1;
            }
            if is_public {
                published.get_or_insert(commits.len());
            }
            commits.push(r.into());
            found |= r.hash == from;
            if !found && commits.len() == LIMIT {
                break;
            }
            want = r.parents.first().map(String::as_str);
        }
        if !found {
            let inside = self
                .run_raw(["merge-base", "--is-ancestor", from, "HEAD"])?
                .status
                == 0;
            return Ok(Err(match below {
                _ if !inside => TidyRefusal::NotOnBranch,
                Below::Merge => TidyRefusal::Merge,
                Below::Root => TidyRefusal::Root,
                Below::Signed => TidyRefusal::Signed,
                Below::More => TidyRefusal::TooMany,
            }));
        }
        if !unmerged.is_empty() {
            return Ok(Err(TidyRefusal::Conflicted));
        }
        Ok(Ok(TidyRange {
            branch: short_ref(&branch),
            head: raws[0].hash.clone(),
            published: published.unwrap_or(commits.len()),
            commits,
            below,
            uncommitted: uncommitted?.len(),
        }))
    }

    /// コミットしていない、追跡中のファイルの変更（ステージ済みも）。
    pub(super) fn tracked_changes(&self) -> GitResult<Vec<String>> {
        let _ = self.run_raw(["update-index", "-q", "--refresh"]);
        let out = self.run([
            "diff-index",
            "--name-only",
            "--no-renames",
            "--ignore-submodules",
            "-z",
            "HEAD",
            "--",
        ])?;
        Ok(names(&out))
    }

    /// 手順を確かめて、積む並び（古い順）にする。
    fn tidy_lines(
        &self,
        items: &[(String, Step)],
        raws: &[Raw],
    ) -> GitResult<Result<Vec<Line>, TidyRefusal>> {
        let mut lines: Vec<Line> = Vec::new();
        for (hash, step) in items.iter().rev() {
            let Some(r) = raws.iter().find(|r| r.hash == *hash) else {
                return Ok(Err(TidyRefusal::Moved));
            };
            let mut line = Line {
                hash: hash.clone(),
                subject: r.subject(),
                message: r.message.clone(),
                author: r.author.clone(),
                fold: false,
                skipped: false,
            };
            match step {
                Step::Drop => continue,
                Step::Keep => {}
                Step::Fold if lines.is_empty() => return Ok(Err(TidyRefusal::BadPlan)),
                Step::Fold => line.fold = true,
                Step::Reword(message) => {
                    if message.trim().is_empty() {
                        return Ok(Err(TidyRefusal::EmptyMessage));
                    }
                    let message = match self.check_message(message)? {
                        Ok(m) => m,
                        Err(why) => return Ok(Err(why)),
                    };
                    if message != r.message {
                        line.hash =
                            self.write_commit(&r.tree, r.parents.first(), &r.author, &message)?;
                        line.subject = subject(&message);
                        line.message = message;
                    }
                }
            }
            lines.push(line);
        }
        let as_is = |(l, r): (&Line, &Raw)| l.hash == r.hash && !l.fold;
        let same = lines.len() == items.len() && lines.iter().rev().zip(raws).all(as_is);
        Ok(match lines.is_empty() || same {
            true => Err(TidyRefusal::BadPlan),
            false => Ok(lines),
        })
    }

    /// 直したメッセージを commit-msg フックに見せる。フックが書き足せば、それを使う。
    fn check_message(&self, message: &str) -> GitResult<Result<String, TidyRefusal>> {
        let tidy = |m: &str| {
            let lines: Vec<&str> = m.lines().map(str::trim_end).collect();
            lines.join("\n").trim_matches('\n').to_string()
        };
        let message = tidy(message);
        let file = self.own_dir().join("TIDY_EDITMSG");
        let io = |e: std::io::Error| GitError {
            command: file.display().to_string(),
            message: e.to_string(),
        };
        std::fs::create_dir_all(self.own_dir()).map_err(io)?;
        std::fs::write(&file, format!("{message}\n")).map_err(io)?;
        let path = file.to_string_lossy().replace('\\', "/");
        let out = self.run_raw(["hook", "run", "--ignore-missing", "commit-msg", "--", &path])?;
        let after = std::fs::read_to_string(&file).map_err(io);
        let _ = std::fs::remove_file(&file);
        // `git hook` のない古い git では、フックを通せない
        if out.status != 0 && !out.stderr.contains("is not a git command") {
            let said = [out.stdout.trim(), out.stderr.trim()].join("\n");
            return Ok(Err(TidyRefusal::Hook(said.trim().to_string())));
        }
        let after = tidy(&after?);
        Ok(match after.is_empty() {
            true => Err(TidyRefusal::EmptyMessage),
            false => Ok(after),
        })
    }

    /// 作者と日時をそのまま使って、コミットを 1 つ作る。
    fn write_commit(
        &self,
        tree: &str,
        parent: Option<&String>,
        author: &str,
        message: &str,
    ) -> GitResult<String> {
        let me = self.run(["var", "GIT_COMMITTER_IDENT"])?;
        let parent = parent.map(|p| format!("parent {p}\n")).unwrap_or_default();
        let text = format!(
            "tree {tree}\n{parent}author {author}\ncommitter {}\n\n{message}\n",
            me.trim()
        );
        let args = ["hash-object", "-t", "commit", "-w", "--stdin"];
        Ok(self.run_with_input(args, Some(&text))?.trim().to_string())
    }

    // ---------------------------------------------------------------
    // 整理する
    // ---------------------------------------------------------------

    /// 整理する。断ったときは、何も変えていない。
    pub fn tidy(&self, plan: &TidyPlan) -> GitResult<Result<TidyEnd, TidyRefusal>> {
        let branch = match self.tidy_ready()? {
            Ok(b) => b,
            Err(why) => return Ok(Err(why)),
        };
        let n = plan.items.len();
        let raws = self.raw_commits(&[&format!("--max-count={}", n + 1), "HEAD"])?;
        let same_place = raws.first().is_some_and(|r| r.hash == plan.head)
            && raws.len() == n + 1
            && raws.windows(2).all(|w| w[0].parents == [w[1].hash.clone()])
            && {
                let known: BTreeSet<&String> = raws[..n].iter().map(|r| &r.hash).collect();
                let given: BTreeSet<&String> = plan.items.iter().map(|(h, _)| h).collect();
                known == given
            };
        if !same_place {
            return Ok(Err(TidyRefusal::Moved));
        }
        let items = &plan.items[..changed_part(&plan.items, &raws)];
        if items.is_empty() {
            return Ok(Err(TidyRefusal::BadPlan));
        }
        let (used, base) = (&raws[..items.len()], raws[items.len()].hash.clone());
        if used.iter().any(|r| r.signed) {
            return Ok(Err(TidyRefusal::Signed));
        }
        let lowest = &raws[items.len() - 1].hash;
        let (published, unmerged, new_only, touched) = std::thread::scope(|t| {
            let published = t.spawn(|| self.is_published(lowest));
            let unmerged = t.spawn(|| self.run(["ls-files", "-u"]));
            let new_only =
                t.spawn(|| self.run(["diff-files", "--name-only", "--diff-filter=A", "-z"]));
            let touched = self.touched(&base);
            (join(published), join(unmerged), join(new_only), touched)
        });
        let (touched, new_only) = (touched?, names(&new_only?));
        if published? && !plan.published_ok {
            return Ok(Err(TidyRefusal::Published));
        }
        if !unmerged?.is_empty() {
            return Ok(Err(TidyRefusal::Conflicted));
        }
        if !new_only.is_empty() {
            return Ok(Err(TidyRefusal::IntentToAdd(new_only)));
        }
        let in_the_way = self.untracked_among(&touched)?;
        if !in_the_way.is_empty() {
            return Ok(Err(TidyRefusal::InTheWay(in_the_way)));
        }
        let lines = match self.tidy_lines(items, &raws)? {
            Ok(l) => l,
            Err(why) => return Ok(Err(why)),
        };
        let changes = self.tracked_changes()?;
        let mut s = State {
            id: crate::text::now_unix().unsigned_abs() * 1000
                + u64::from(std::process::id() % 1000),
            phase: Phase::Preparing,
            branch,
            orig: plan.head.clone(),
            base,
            lines,
            from: n,
            untouched: n - items.len(),
            before: self.snapshot()?,
            dirty: !changes.is_empty(),
            stash: None,
            stopped_at: None,
            files: Vec::new(),
        };
        if s.before.place.commit.as_ref() != Some(&s.orig) {
            return Ok(Err(TidyRefusal::Moved));
        }
        match self.tidy_state()? {
            // 前の準備の途中で落ちた残り
            Some(old) if old.phase == Phase::Preparing => self.clear_tidy()?,
            Some(_) => return Ok(Err(TidyRefusal::Unfinished)),
            None => {}
        }
        self.run_tidy(&mut s, changes.iter().chain(&touched))
            .or_else(|e| self.tidy_failed(e))
            .map(Ok)
    }

    fn run_tidy<'a>(
        &self,
        s: &mut State,
        files: impl Iterator<Item = &'a String>,
    ) -> GitResult<TidyEnd> {
        self.save_tidy(s)?;
        self.keep_for_tidy(s)?;
        s.files = self.copy_files(files)?;
        fail_point("prepared")?;
        self.set_phase(s, Phase::Stashing)?;
        self.set_aside(s)?;
        self.start_rebase(s)
    }

    /// 始めたあとの失敗。止まって選べる状態でなければ、始める前に戻してからエラーを返す。
    fn tidy_failed<T>(&self, e: GitError) -> GitResult<T> {
        #[cfg(test)]
        if tests::crashed() {
            return Err(e);
        }
        let state = self.tidy_state();
        if state.is_ok_and(|s| s.is_some_and(|s| s.phase != Phase::Finishing)) {
            // 戻しきれなければ印が残り、画面から選び直せる
            let _ = self.tidy_abort();
        }
        Err(e)
    }

    /// 要るコミットを、片づけられないように指しておく。
    fn keep_for_tidy(&self, s: &State) -> GitResult<()> {
        let refs = self.own_refs(REFS);
        let mut input = format!("create {refs}/orig\0{}\0", s.orig);
        for (i, l) in s.lines.iter().enumerate() {
            input += &format!("create {refs}/{i}\0{}\0", l.hash);
        }
        if let Some(tree) = &s.before.place.tree {
            input += &format!("create {refs}/index\0{tree}\0");
        }
        self.run_with_input(["update-ref", "-z", "--stdin"], Some(&input))
            .map(drop)
    }

    /// 整理の間に変わり得るファイル。
    fn touched(&self, base: &str) -> GitResult<Vec<String>> {
        let range = format!("{base}..HEAD");
        let args = ["log", "--format=", "--name-only", "--no-renames", "-z"];
        let out = self.run(args.into_iter().chain([range.as_str(), "--"]))?;
        let mut all = names(&out);
        all.sort();
        all.dedup();
        Ok(all)
    }

    /// `paths` のうち、追跡していないのに、そこにファイルがあるもの。
    fn untracked_among(&self, paths: &[String]) -> GitResult<Vec<String>> {
        let there =
            |p: &&String| std::fs::symlink_metadata(self.root().join(p)).is_ok_and(|m| !m.is_dir());
        let there: Vec<&String> = paths.iter().filter(there).collect();
        if there.is_empty() {
            return Ok(Vec::new());
        }
        let tracked = names(&self.run(["ls-files", "-z"])?);
        let tracked: HashSet<&String> = tracked.iter().collect();
        let free = there.into_iter().filter(|p| !tracked.contains(p));
        Ok(free.cloned().collect())
    }

    /// ファイルの中身を、改行コードも含めてそのまま控える。
    fn copy_files<'a>(&self, paths: impl Iterator<Item = &'a String>) -> GitResult<Vec<String>> {
        let dir = self.tidy_copies();
        let mut done: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for p in paths.filter(|p| seen.insert(*p)) {
            let from = self.root().join(p);
            let plain =
                std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_file() && m.len() <= RAW_LIMIT);
            if !plain {
                continue;
            }
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::copy(&from, dir.join(done.len().to_string())))
                .map_err(|e| GitError {
                    command: from.display().to_string(),
                    message: e.to_string(),
                })?;
            done.push(p.clone());
        }
        Ok(done)
    }

    /// 改行コードだけが変わったファイルを、控えの中身に戻す。
    fn files_as_before(&self, s: &State) {
        let mut wrote = false;
        for (i, p) in s.files.iter().enumerate() {
            let to = self.root().join(p);
            let (Ok(now), Ok(was)) = (
                std::fs::read(&to),
                std::fs::read(self.tidy_copies().join(i.to_string())),
            ) else {
                continue;
            };
            if same_but_eol(&now, &was) {
                wrote |= std::fs::write(&to, &was).is_ok();
            }
        }
        if wrote {
            let _ = self.reread_index(&s.files);
        }
    }

    /// 大きさが変わったファイルを、git は中身を見ずに「変わった」とする。覚えている大きさを
    /// 捨てさせて、中身から確かめ直させる。
    fn reread_index(&self, paths: &[String]) -> GitResult<()> {
        let paths: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let entries: String = self
            .run(["ls-files", "-s", "-z"])?
            .split_inclusive('\0')
            .filter(|e| {
                let path = e.trim_end_matches('\0').split_once('\t');
                path.is_some_and(|(_, p)| paths.contains(p))
            })
            .collect();
        self.run_with_input(["update-index", "-z", "--index-info"], Some(&entries))?;
        self.run_raw(["update-index", "-q", "--refresh"]).map(drop)
    }

    fn stash_message(s: &State) -> String {
        format!("{STASH_PREFIX}（{}）", s.id)
    }

    /// よけた変更を探す。印を書く前に落ちたときは、説明で見分ける。
    fn find_stash(&self, s: &mut State) -> GitResult<bool> {
        let all = self.stashes()?;
        if s.stash.is_none() {
            let message = Self::stash_message(s);
            s.stash = all
                .iter()
                .find(|x| x.message.contains(&message))
                .map(|x| x.hash.clone());
        }
        Ok(all.iter().any(|x| Some(&x.hash) == s.stash.as_ref()))
    }

    /// コミットしていない変更をよける。
    fn set_aside(&self, s: &mut State) -> GitResult<()> {
        fail_point("stashing")?;
        if s.dirty && !self.find_stash(s)? {
            self.run(["stash", "push", "-q", "-m", &Self::stash_message(s)])?;
            fail_point("stashed")?;
            if !self.find_stash(s)? {
                return Err(GitError {
                    command: "git stash push".into(),
                    message: crate::text::TIDY_NO_STASH.into(),
                });
            }
        }
        if let Some(stash) = &s.stash {
            self.run([
                "update-ref",
                &format!("{}/stash", self.own_refs(REFS)),
                stash,
            ])?;
        }
        Ok(())
    }

    fn start_rebase(&self, s: &mut State) -> GitResult<TidyEnd> {
        self.set_phase(s, Phase::Rebasing)?;
        fail_point("rebasing")?;
        let todo: String = s
            .lines
            .iter()
            .map(|l| format!("{} {}\n", if l.fold { "fixup" } else { "pick" }, l.hash))
            .collect();
        let file = self.own_dir().join("tidy.todo");
        std::fs::write(&file, todo).map_err(|e| GitError {
            command: file.display().to_string(),
            message: e.to_string(),
        })?;
        let path = file.to_string_lossy().replace('\\', "/");
        let result = self.run_with_env(
            [
                "-c",
                "rebase.missingCommitsCheck=ignore",
                "-c",
                "rebase.updateRefs=false",
                "-c",
                "rebase.autoStash=false",
                "-c",
                "rebase.autoSquash=false",
                "rebase",
                "-i",
                "--empty=keep",
                s.base.as_str(),
            ],
            &[
                ("GIT_EDITOR", "true"),
                ("FERROLINE_TODO", &path),
                ("GIT_SEQUENCE_EDITOR", "cp -- \"$FERROLINE_TODO\""),
            ],
        );
        let _ = std::fs::remove_file(&file);
        self.after_step(s, result)
    }

    /// `git rebase` が返ってきたあと。止まったのか、終わったのか、始まらなかったのかを見る。
    fn after_step(&self, s: &mut State, result: GitResult<String>) -> GitResult<TidyEnd> {
        if self.in_progress() == Some(InProgress::Rebase) && self.rebase_is_ours(s) {
            s.stopped_at = Some(self.head_hash()?);
            self.save_tidy(s)?;
            let conflicted = !self.run(["ls-files", "-u"])?.is_empty();
            return Ok(TidyEnd::Stopped(result.err().filter(|_| !conflicted)));
        }
        result?;
        fail_point("rebased")?;
        self.finish_tidy(s)
    }

    fn head_hash(&self) -> GitResult<String> {
        let out = self.run(["rev-parse", "--verify", "HEAD^{commit}"])?;
        Ok(out.trim().to_string())
    }

    /// 今のブランチの先頭が、この整理でできたものか。
    fn result_of(&self, s: &State) -> GitResult<Option<Vec<Raw>>> {
        if self.read_head()? != Head::Branch(s.branch.clone()) || self.in_progress().is_some() {
            return Ok(None);
        }
        let base = self.run_raw(["merge-base", "--is-ancestor", &s.base, "HEAD"])?;
        if base.status != 0 {
            return Ok(None);
        }
        let mut made = self.raw_commits(&[&format!("{}..HEAD", s.base)])?;
        made.reverse();
        let want = outcome(&s.lines);
        let same =
            made.len() == want.len() && made.iter().zip(&want).all(|(m, w)| m.author == w.author);
        Ok(same.then_some(made))
    }

    /// 積み終わったあと: メッセージを確かめ、よけた変更を戻し、記録する。
    fn finish_tidy(&self, s: &mut State) -> GitResult<TidyEnd> {
        self.set_phase(s, Phase::Finishing)?;
        if let Some(made) = self.result_of(s)? {
            self.fix_messages(s, &made)?;
        }
        fail_point("messages")?;
        let left_in_stash = !self.bring_back(s)?;
        self.files_as_before(s);
        fail_point("restored")?;
        let to = outcome(&s.lines).len() + s.untouched;
        let what = Kind::Tidy {
            branch: short_ref(&s.branch),
            from: s.from,
            to,
        };
        let mut before = s.before.clone();
        if left_in_stash {
            // 手元の変更はスタッシュに移ったので、元に戻すときは、変更のない状態に戻す
            let tree = self.run(["rev-parse", "--verify", &format!("{}^{{tree}}", s.orig)])?;
            before.place.tree = Some(tree.trim().to_string());
        }
        let after = self.snapshot()?;
        let tip = after.place.commit.clone();
        let log = self.read_undo_log()?;
        let recorded = log.records.first().is_some_and(|r| {
            r.what == what && r.before.commit.as_ref() == Some(&s.orig) && r.after.commit == tip
        });
        if !recorded {
            self.record_between(what, before, after, Vec::new())?;
        }
        fail_point("recorded")?;
        self.clear_tidy()?;
        Ok(TidyEnd::Done {
            branch: short_ref(&s.branch),
            from: s.from,
            to,
            left_in_stash,
        })
    }

    /// コンフリクトのあとなどで崩れたメッセージを、決めたとおりに直す。中身は変えない。
    fn fix_messages(&self, s: &State, made: &[Raw]) -> GitResult<()> {
        let want = outcome(&s.lines);
        let Some(first) = made
            .iter()
            .zip(&want)
            .position(|(m, w)| m.message.trim_end() != w.message.trim_end())
        else {
            return Ok(());
        };
        let mut parent = made[first].parents.first().cloned();
        for (m, w) in made.iter().zip(&want).skip(first) {
            parent = Some(self.write_commit(&m.tree, parent.as_ref(), &m.author, &w.message)?);
        }
        let (Some(new), Some(old)) = (parent, made.last()) else {
            return Ok(());
        };
        self.run([
            "update-ref",
            "-m",
            "ferroline: tidy",
            &s.branch,
            &new,
            &old.hash,
        ])
        .map(drop)
    }

    /// よけた変更を戻す。ぶつかるときや、そのあとで変わったファイルがあるときは、
    /// 上書きせずにスタッシュに残して false を返す。
    fn bring_back(&self, s: &mut State) -> GitResult<bool> {
        if !s.dirty || !self.find_stash(s)? {
            return Ok(true);
        }
        let Some(stash) = s.stash.clone() else {
            return Ok(true);
        };
        if self.tracked_changes()?.is_empty() {
            let applied = self.run(["stash", "apply", "--index", "-q", &stash]);
            if applied.is_err() {
                // 直前まで変更がなかったので、途中まで入ったものだけが消える
                self.run(["reset", "-q", "--hard", "HEAD"])?;
                return Ok(false);
            }
        } else if !self.stash_is_applied(s, &stash)? {
            return Ok(false);
        }
        fail_point("applied")?;
        self.drop_stash_by_hash(&stash)?;
        fail_point("dropped")?;
        Ok(true)
    }

    /// 今の作業中のファイルが、よけた変更を戻し終えたものと同じか。ステージだけが
    /// 戻っていなければ、ここで戻す。
    fn stash_is_applied(&self, s: &State, stash: &str) -> GitResult<bool> {
        let tree = |rev: &str| -> GitResult<String> {
            let out = self.run(["rev-parse", "--verify", &format!("{rev}^{{tree}}")])?;
            Ok(out.trim().to_string())
        };
        let made = self.run(["stash", "create"])?;
        let head = tree("HEAD")?;
        let now = match made.trim() {
            "" => head.clone(),
            c => tree(c)?,
        };
        let same_base = head == tree(&s.orig)?;
        let want = match same_base {
            true => tree(stash)?,
            false => {
                let base = format!("--merge-base={}", s.orig);
                let args = [
                    "merge-tree",
                    "--write-tree",
                    "--no-messages",
                    &base,
                    "HEAD",
                    stash,
                ];
                let out = self.run_raw(args)?;
                if out.status != 0 {
                    return Ok(false);
                }
                out.stdout.trim().to_string()
            }
        };
        if now != want {
            return Ok(false);
        }
        if same_base {
            let index = tree(&format!("{stash}^2"))?;
            if self.run(["write-tree"])?.trim() != index {
                self.run(["read-tree", &index])?;
                let _ = self.run_raw(["update-index", "-q", "--refresh"]);
            }
        }
        Ok(true)
    }

    // ---------------------------------------------------------------
    // 止まったあと
    // ---------------------------------------------------------------

    /// 止まっている整理を続ける。
    pub fn tidy_continue(&self) -> GitResult<Result<TidyEnd, TidyRefusal>> {
        let Some(mut s) = self.tidy_state()? else {
            return Ok(Err(TidyRefusal::Moved));
        };
        if self.in_progress() == Some(InProgress::Rebase) && self.rebase_is_ours(&s) {
            if !self.run(["ls-files", "-u"])?.is_empty() {
                return Ok(Err(TidyRefusal::Conflicted));
            }
            self.commit_step(&s)?;
            let result = self.continue_in_progress(InProgress::Rebase);
            return self.after_step(&mut s, result).map(Ok);
        }
        if self.in_progress().is_some() {
            return Ok(Err(TidyRefusal::InProgress));
        }
        self.clear_stale_lock()?;
        let on_branch = self.read_head()? == Head::Branch(s.branch.clone());
        if !on_branch || s.phase == Phase::Aborting {
            return Ok(Err(TidyRefusal::Moved));
        }
        if self.head_hash()? != s.orig {
            // 積み終わっている
            return match self.result_of(&s)? {
                Some(_) => self.finish_tidy(&mut s).map(Ok),
                None => Ok(Err(TidyRefusal::Moved)),
            };
        }
        // まだ積み始めていない
        let was_set_aside = self.find_stash(&mut s)?;
        if !self.tracked_changes()?.is_empty() {
            let stash = s.stash.clone().unwrap_or_default();
            if was_set_aside && self.stash_is_applied(&s, &stash)? {
                // よけた直後に落ちて、ファイルがまだ残っている
                self.run(["reset", "-q", "--hard", "HEAD"])?;
            } else if was_set_aside || s.phase != Phase::Stashing {
                return Ok(Err(TidyRefusal::Moved));
            }
        }
        self.set_aside(&mut s)?;
        self.start_rebase(&mut s).map(Ok)
    }

    /// 止まっているところの内容を、決めておいたメッセージと作者でコミットする。
    /// git に任せると、変更がなくなったときに止まったままになる。
    fn commit_step(&self, s: &State) -> GitResult<()> {
        let dir = self.git_dir().join("rebase-merge");
        let read = |f: &str| {
            let text = std::fs::read_to_string(dir.join(f)).unwrap_or_default();
            text.trim().to_string()
        };
        let done = read("msgnum").parse::<usize>().unwrap_or_default();
        let (Some(line), Some(at)) = (s.lines.get(done.wrapping_sub(1)), &s.stopped_at) else {
            return Ok(());
        };
        // 外でコミットした・ほかの理由で止まったときは、git に任せる
        if self.head_hash()? != *at || read("stopped-sha").is_empty() {
            return Ok(());
        }
        let open = {
            let before = &s.lines[..done - 1];
            line.fold && outcome(&s.lines[..done]).len() == outcome(before).len()
        };
        let mut args = vec!["commit", "-q", "--allow-empty", "-n", "--cleanup=verbatim"];
        if open {
            args.extend(["--amend", "-C", "HEAD"]);
        } else {
            args.extend(["-C", &line.hash]);
        }
        self.run_with_env(args, &[("GIT_EDITOR", "true")]).map(drop)
    }

    /// 止まっているコミットを飛ばして続ける。
    pub fn tidy_skip(&self) -> GitResult<Result<TidyEnd, TidyRefusal>> {
        let Some(mut s) = self
            .tidy_state()?
            .filter(|s| self.in_progress() == Some(InProgress::Rebase) && self.rebase_is_ours(s))
        else {
            return Ok(Err(TidyRefusal::Moved));
        };
        let dir = self.git_dir().join("rebase-merge");
        let text = std::fs::read_to_string(dir.join("msgnum")).unwrap_or_default();
        let done = text.trim().parse::<usize>().unwrap_or_default();
        let Some(line) = s.lines.get_mut(done.wrapping_sub(1)) else {
            return Ok(Err(TidyRefusal::Moved));
        };
        line.skipped = true;
        self.save_tidy(&s)?;
        // まとめる先を飛ばしたら、次のコミットが違うコミットにまとまらないよう、独り立ちさせる
        let next = s.lines.get(done).is_some_and(|l| l.fold)
            && outcome(&s.lines[..=done]).len() > outcome(&s.lines[..done]).len();
        if next {
            let file = dir.join("git-rebase-todo");
            let change = || -> std::io::Result<()> {
                let todo = std::fs::read_to_string(&file)?;
                if let Some(rest) = todo.strip_prefix("fixup ") {
                    std::fs::write(&file, format!("pick {rest}"))?;
                }
                Ok(())
            };
            change().map_err(|e| GitError {
                command: file.display().to_string(),
                message: e.to_string(),
            })?;
        }
        let result = self.skip_in_progress(InProgress::Rebase);
        self.after_step(&mut s, result).map(Ok)
    }

    /// やめて、始める前とまったく同じ状態に戻す。途中で失敗しても、もう 1 度呼べる。
    pub fn tidy_abort(&self) -> GitResult<TidyBack> {
        let Some(mut s) = self.tidy_state()? else {
            return Ok(TidyBack::LeftAsIs {
                left_in_stash: false,
            });
        };
        if s.phase == Phase::Preparing {
            self.clear_tidy()?;
            return Ok(TidyBack::Restored {
                left_in_stash: false,
            });
        }
        self.clear_stale_lock()?;
        let ours = self.in_progress() == Some(InProgress::Rebase) && self.rebase_is_ours(&s);
        if ours {
            self.set_phase(&mut s, Phase::Aborting)?;
            self.abort_in_progress(InProgress::Rebase)?;
            fail_point("aborted")?;
        }
        let on_branch =
            self.read_head()? == Head::Branch(s.branch.clone()) && self.in_progress().is_none();
        let at_start = on_branch && self.head_hash()? == s.orig;
        if !at_start && (!on_branch || self.result_of(&s)?.is_none()) {
            // 外で動いたあと。よけた変更は、スタッシュに残っている
            let left_in_stash = self.find_stash(&mut s)?;
            self.clear_tidy()?;
            return Ok(TidyBack::LeftAsIs { left_in_stash });
        }
        self.set_phase(&mut s, Phase::Aborting)?;
        let mut kept = false;
        if !at_start {
            kept = self.back_to_start(&mut s)?;
            fail_point("moved")?;
        }
        let back = self.bring_back(&mut s)?;
        self.files_as_before(&s);
        self.forget_tidy_record(&s)?;
        self.clear_tidy()?;
        Ok(TidyBack::Restored {
            left_in_stash: kept || !back,
        })
    }

    /// 積み終わったブランチを、始める前の位置に戻す。止まっている間に変えたものがあれば、
    /// 消さずにスタッシュに残して true を返す。
    fn back_to_start(&self, s: &mut State) -> GitResult<bool> {
        let mut kept = false;
        if !self.tracked_changes()?.is_empty() {
            let applied = match s.stash.clone() {
                Some(stash) => self.stash_is_applied(s, &stash)?,
                None => false,
            };
            match applied {
                true => {
                    // もう消していたら、積み直しておく。このあとの手順は同じになる
                    if !self.find_stash(s)?
                        && let Some(stash) = &s.stash
                    {
                        let message = Self::stash_message(s);
                        self.run(["stash", "store", "-m", &message, stash])?;
                    }
                    self.run(["reset", "-q", "--hard", "HEAD"])?;
                }
                false => {
                    let message = crate::text::TIDY_KEPT_CHANGES;
                    self.run(["stash", "push", "-q", "-m", message])?;
                    kept = true;
                }
            }
        }
        // 追跡していないファイルを上書きしそうなら、ここで断られて何も変わらない
        self.run(["read-tree", "-m", "-u", "HEAD", &s.orig])?;
        let message = "ferroline: tidy abort";
        self.run(["update-ref", "-m", message, "HEAD", &s.orig])?;
        Ok(kept)
    }

    /// 記録まで進んでからやめたときに、「元に戻す」の一覧から外す。
    fn forget_tidy_record(&self, s: &State) -> GitResult<()> {
        let ours = |k: &Kind, before: Option<&String>| {
            matches!(k, Kind::Tidy { .. }) && before == Some(&s.orig)
        };
        self.forget_newest(|r| {
            ours(&r.what, r.before.commit.as_ref()) && r.time.unsigned_abs() >= s.id / 1000
        })
    }
}

/// いちばん下の、変わらないコミットを除いた数。
fn changed_part(items: &[(String, Step)], raws: &[Raw]) -> usize {
    let mut n = items.len();
    while n > 0 && items[n - 1].1 == Step::Keep && items[n - 1].0 == raws[n - 1].hash {
        // すぐ上がここにまとまるなら、このコミットも変わる
        let above = items[..n - 1].iter().rev().find(|i| i.1 != Step::Drop);
        if above.is_some_and(|i| i.1 == Step::Fold) {
            break;
        }
        n -= 1;
    }
    n
}

pub(super) fn names(out: &str) -> Vec<String> {
    let files = out.split('\0').map(|p| p.trim_start_matches('\n'));
    files
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}
