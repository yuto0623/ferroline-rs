//! プルリクエストのコミットを、手元の git で扱う（変更ファイル・取得・手元で開く）。
//!
//! 番号・名前・コミットは GitHub から届いたもの。git には、形を確かめてから渡す。

use std::sync::atomic::AtomicBool;

use super::undo::Kind;
use super::{CommitDetail, GitError, GitResult, RefKind, Refs, Repo};
use crate::pulls::Pull;

/// 手元にあるコミットから求めた、プルリクエストの中身。
#[derive(Debug, Clone)]
pub struct Contents {
    /// 分かれたところ。変更ファイルは、ここと先頭を比べたもの
    pub from: String,
    /// 含まれるコミット（新しい順）
    pub commits: Vec<String>,
    pub detail: CommitDetail,
}

/// 「手元で開く」で何をするか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// すでに手元にあるブランチに切り替える。中身は変えない
    Switch { branch: String, same: bool },
    /// リモートのブランチを取得し、同じ名前で作って追跡する
    Track { branch: String },
    /// プルリクエストの今の位置に、新しいブランチを作る（追跡はしない）
    New { branch: String },
}

impl Opening {
    pub fn branch(&self) -> &str {
        match self {
            Opening::Switch { branch, .. }
            | Opening::Track { branch }
            | Opening::New { branch } => branch,
        }
    }

    /// リモートにつなぐか。
    pub fn connects(&self) -> bool {
        !matches!(self, Opening::Switch { .. })
    }
}

fn failed(what: &str, message: impl Into<String>) -> GitError {
    GitError {
        command: what.to_string(),
        message: message.into(),
    }
}

/// `pull` を手元で開くときの、ブランチの決め方。
///
/// 同じ名前のブランチが手元にあっても、そのリモートのものを追跡していなければ別のものと見なし、
/// 触らずに `pr-番号` を作る。ほかの人のリポジトリから来たものも、名前がぶつかるので `pr-番号` にする。
pub fn plan_opening(pull: &Pull, remote: &str, refs: &Refs) -> Opening {
    let local = |name: &str| {
        let mut all = refs.labels.iter();
        all.find(|l| l.kind == RefKind::Branch && l.name == name)
    };
    let same = |l: &super::RefLabel| l.target == pull.head_commit;
    if pull.fork.is_none() {
        match local(&pull.head) {
            None => {
                return Opening::Track {
                    branch: pull.head.clone(),
                };
            }
            Some(l) if l.upstream.as_deref() == Some(&format!("{remote}/{}", pull.head)) => {
                return Opening::Switch {
                    branch: pull.head.clone(),
                    same: same(l),
                };
            }
            Some(_) => {}
        }
    }
    let branch = format!("pr-{}", pull.number);
    match local(&branch) {
        Some(l) => Opening::Switch {
            same: same(l),
            branch,
        },
        None => Opening::New { branch },
    }
}

impl Repo {
    /// コミットが手元にあるか。
    fn commit_is_here(&self, hash: &str) -> bool {
        let is_hash = hash.len() >= 40 && hash.chars().all(|c| c.is_ascii_hexdigit());
        is_hash
            && self
                .run_raw(["cat-file", "-e", &format!("{hash}^{{commit}}")])
                .is_ok_and(|o| o.status == 0)
    }

    /// 変更ファイルと、含まれるコミット。先頭のコミットが手元になければ None。通信はしない。
    pub fn pull_contents(&self, pull: &Pull, remote: &str) -> GitResult<Option<Contents>> {
        let head = pull.head_commit.as_str();
        if !self.commit_is_here(head) {
            return Ok(None);
        }
        // 取り込む先の今の位置が手元になければ、最後にフェッチした位置と比べる
        let base = if self.commit_is_here(&pull.base_commit) {
            pull.base_commit.clone()
        } else {
            format!("refs/remotes/{remote}/{}", pull.base)
        };
        let out = self.run_raw(["merge-base", &base, head])?;
        let from = out.stdout.trim().to_string();
        if out.status != 0 || from.is_empty() {
            return Ok(None);
        }
        let range = format!("{from}..{head}");
        let commits = self.run(["rev-list", "--max-count=5000", &range, "--"])?;
        Ok(Some(Contents {
            commits: commits.lines().map(str::to_string).collect(),
            detail: self.comparison_detail(&from, head)?,
            from,
        }))
    }

    /// プルリクエストのコミットだけを取得する。ブランチは作らず、動かさない。
    /// 途中でやめたら None。
    pub fn fetch_pull(
        &self,
        pull: &Pull,
        remote: &str,
        cancel: &AtomicBool,
    ) -> GitResult<Option<()>> {
        let spec = format!("refs/pull/{}/head", pull.number);
        let Some(()) = self.fetch_spec(remote, &spec, cancel)? else {
            return Ok(None);
        };
        if !self.commit_is_here(&pull.head_commit) {
            return Err(failed(
                &format!("git fetch {remote} {spec}"),
                crate::text::PULL_MOVED_ON,
            ));
        }
        Ok(Some(()))
    }

    fn fetch_spec(&self, remote: &str, spec: &str, cancel: &AtomicBool) -> GitResult<Option<()>> {
        let args = [
            "-c",
            super::ops::NOT_INTO_SUBMODULES,
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            remote,
            spec,
        ];
        Ok(self.run_until(&args, cancel)?.map(drop))
    }

    /// プルリクエストを手元で開く。取得の間だけ、途中でやめられる（やめたら None）。
    pub fn open_pull(
        &self,
        pull: &Pull,
        remote: &str,
        how: &Opening,
        cancel: &AtomicBool,
    ) -> GitResult<Option<()>> {
        self.refuse_while_bisecting()?;
        let branch = how.branch();
        // ほかの人が付けた名前なので、ブランチの名前として正しいかを先に確かめる
        let name = self.run_raw(["check-ref-format", "--branch", branch])?;
        if name.status != 0 || name.stdout.trim() != branch {
            return Err(failed("git check-ref-format", crate::text::PULL_BAD_NAME));
        }
        let start = match how {
            Opening::Switch { .. } => None,
            Opening::Track { branch } => {
                self.refuse_mirror(remote)?;
                let spec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
                if self.fetch_spec(remote, &spec, cancel)?.is_none() {
                    return Ok(None);
                }
                Some(format!("{remote}/{branch}"))
            }
            Opening::New { .. } => {
                if !self.commit_is_here(&pull.head_commit)
                    && self.fetch_pull(pull, remote, cancel)?.is_none()
                {
                    return Ok(None);
                }
                Some(pull.head_commit.clone())
            }
        };
        let to = branch.to_string();
        self.recorded(Kind::Checkout { to }, |r| match (&start, how) {
            (Some(remote_ref), Opening::Track { .. }) => r.checkout_remote(branch, remote_ref),
            (Some(hash), _) => r
                .run(["switch", "--no-track", "-c", branch, hash])
                .map(drop),
            (None, _) => r.checkout_branch(branch),
        })?;
        Ok(Some(()))
    }
}
