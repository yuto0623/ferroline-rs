//! 手元の全ブランチのプル。フェッチしてから、先に進めるだけ（fast-forward）のブランチだけを進める。
//!
//! 強制更新・マージコミット・リベース・スタッシュ・ブランチの新規作成はしない。
//! 進められないブランチは触らず、理由を返す。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::ops::InProgress;
use super::parse::{RefKind, RefLabel, ahead_behind, is_gone};
use super::{GitError, GitResult, Repo, Status};

/// 遅れているのに触らなかった理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// 手元とリモートの両方が進んでいる
    Diverged,
    /// 別の worktree で開いている
    OtherWorktree,
    /// 今開いていて、追跡中のファイルにコミットしていない変更がある
    Uncommitted,
    /// 今開いていて、届くファイルと名前がぶつかる、追加していないファイルがある（そのパス）
    Untracked(Vec<String>),
    /// マージ・リベースなどの途中
    InProgress,
    /// 進めようとしたら、ほかの操作が先に動かしていた
    Moved,
    /// git が断った（git の出した文）
    Failed(String),
}

/// プルの対象にならない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    NoUpstream,
    Gone,
    /// 追跡先がリモートではなく、手元のブランチ
    LocalUpstream,
    /// ほかの参照の別名（symbolic ref）
    Alias,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 進めた
    Pulled,
    /// 遅れていない
    UpToDate,
    /// 要確認（触っていない）
    Hold(Hold),
    /// 対象外
    Skip(Skip),
    /// 追跡先のリモート（名前）をフェッチできず、最新かどうか分からない
    Unknown(String),
}

/// ブランチ 1 本の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchResult {
    /// 例: `feature/gift`
    pub name: String,
    pub ahead: u32,
    pub behind: u32,
    pub outcome: Outcome,
}

/// フェッチできなかったリモート。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchFailure {
    pub remote: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullAllReport {
    pub branches: Vec<BranchResult>,
    pub fetch_failures: Vec<FetchFailure>,
}

impl PullAllReport {
    pub fn pulled(&self) -> impl Iterator<Item = &BranchResult> {
        self.branches
            .iter()
            .filter(|b| b.outcome == Outcome::Pulled)
    }

    pub fn held(&self) -> impl Iterator<Item = (&BranchResult, &Hold)> {
        self.branches.iter().filter_map(|b| match &b.outcome {
            Outcome::Hold(h) => Some((b, h)),
            _ => None,
        })
    }

    pub fn skipped(&self) -> impl Iterator<Item = (&BranchResult, Skip)> {
        self.branches.iter().filter_map(|b| match b.outcome {
            Outcome::Skip(s) => Some((b, s)),
            _ => None,
        })
    }

    /// フェッチの失敗で、最新か分からないブランチ。
    pub fn unknown(&self) -> impl Iterator<Item = (&BranchResult, &str)> {
        self.branches.iter().filter_map(|b| match &b.outcome {
            Outcome::Unknown(remote) => Some((b, remote.as_str())),
            _ => None,
        })
    }
}

/// 今の画面の情報だけで分かる、プルできない理由（▼ のメニュー用）。None なら先に進めるだけ。
/// `blockers` は今開いているブランチの `Repo::pull_blockers`。
/// 遅れているブランチに使う。実行するときは `Repo::pull_all_branches` があらためて確かめる。
pub fn hold_reason(
    label: &RefLabel,
    is_current: bool,
    status: &Status,
    blockers: &[String],
    in_progress: Option<InProgress>,
) -> Option<Hold> {
    debug_assert!(label.kind == RefKind::Branch);
    let (ahead, _) = ahead_behind(&label.track);
    if ahead > 0 {
        Some(Hold::Diverged)
    } else if label.other_worktree {
        Some(Hold::OtherWorktree)
    } else if is_current && in_progress.is_some() {
        Some(Hold::InProgress)
    } else if is_current && status.has_tracked_changes() {
        Some(Hold::Uncommitted)
    } else if is_current && !blockers.is_empty() {
        Some(Hold::Untracked(blockers.to_vec()))
    } else {
        None
    }
}

/// 進めるかどうかの判断に使う、ブランチ 1 本の今の状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchState {
    /// 例: `refs/heads/feature/gift`
    pub full_name: String,
    pub hash: String,
    /// 追跡先の参照の完全な名前（例: `refs/remotes/origin/main`）。なければ空
    upstream: String,
    remote: String,
    track: String,
    /// この作業ツリーで開いている
    is_current: bool,
    /// どこかの作業ツリーで開いている
    checked_out: bool,
    is_alias: bool,
}

const BRANCH_FORMAT: &str = "--format=%(refname)%1f%(objectname)%1f%(upstream)%1f\
     %(upstream:remotename)%1f%(upstream:track)%1f%(HEAD)%1f%(worktreepath)%1f%(symref)";

impl Repo {
    /// フェッチしてから、手元のブランチのうち先に進めるだけのものをすべて進める。
    /// 一部のリモートがフェッチできなくても続け、そのリモートを追跡するブランチには触らない。
    pub fn pull_all_branches(&self) -> GitResult<PullAllReport> {
        // 追跡しているリモートだけをフェッチする。1 つずつ行い、どれが失敗したかを分かるようにする
        let mut remotes: Vec<String> = Vec::new();
        for b in self.branch_states()? {
            if !b.upstream.is_empty() && b.remote != "." && !remotes.contains(&b.remote) {
                remotes.push(b.remote);
            }
        }
        let mut fetch_failures = Vec::new();
        for remote in remotes {
            if let Err(e) = self.fetch_tracking(&remote) {
                fetch_failures.push(FetchFailure {
                    remote,
                    message: e.message.trim().to_string(),
                });
            }
        }

        let mut states = self.branch_states()?;
        states.sort_by_key(|b| !b.is_current);
        let mut branches = Vec::with_capacity(states.len());
        for b in &states {
            let (ahead, behind) = ahead_behind(&b.track);
            let failed = fetch_failures.iter().any(|f| f.remote == b.remote);
            let outcome = if !b.upstream.is_empty() && failed {
                Outcome::Unknown(b.remote.clone())
            } else {
                self.advance_branch(b)?
            };
            branches.push(BranchResult {
                name: b
                    .full_name
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&b.full_name)
                    .to_string(),
                ahead,
                behind,
                outcome,
            });
        }
        Ok(PullAllReport {
            branches,
            fetch_failures,
        })
    }

    /// 手元のブランチの今の状態。
    pub fn branch_states(&self) -> GitResult<Vec<BranchState>> {
        self.read_branch_states("refs/heads/")
    }

    fn read_branch_states(&self, pattern: &str) -> GitResult<Vec<BranchState>> {
        let out = self.run(["for-each-ref", BRANCH_FORMAT, pattern])?;
        Ok(out.lines().filter_map(parse_state).collect())
    }

    fn fetch_tracking(&self, remote: &str) -> GitResult<()> {
        // ミラーの設定（`+refs/heads/*:refs/heads/*` など）では、フェッチが手元のブランチを
        // 直接書き換えてしまう。強制更新になりうるので行わない
        let specs = self.run_raw(["config", "--get-all", &format!("remote.{remote}.fetch")])?;
        if specs.stdout.lines().any(writes_local_branches) {
            return Err(GitError {
                command: format!("git fetch {remote}"),
                message: "このリモートのフェッチは、手元のブランチを直接書き換える設定です".into(),
            });
        }
        self.run(["fetch", "--prune", "--", remote]).map(drop)
    }

    /// `b` を読んだときの状態から変わっていなければ、追跡先まで進める。
    /// 直前にもう 1 度確かめ、途中でほかの操作が動かしていたら触らない。
    pub fn advance_branch(&self, b: &BranchState) -> GitResult<Outcome> {
        if b.is_alias {
            return Ok(Outcome::Skip(Skip::Alias));
        }
        if b.upstream.is_empty() {
            return Ok(Outcome::Skip(Skip::NoUpstream));
        }
        if b.remote == "." {
            return Ok(Outcome::Skip(Skip::LocalUpstream));
        }
        if is_gone(&b.track) {
            return Ok(Outcome::Skip(Skip::Gone));
        }
        match ahead_behind(&b.track) {
            (_, 0) => return Ok(Outcome::UpToDate),
            (0, _) => {}
            _ => return Ok(Outcome::Hold(Hold::Diverged)),
        }

        // 進める先を固定してから確かめ直す。以降はこのハッシュだけを使う
        let new = self.run(["rev-parse", "--verify", "-q", &b.upstream])?;
        let new = new.trim();
        let ancestor = self.run_raw(["merge-base", "--is-ancestor", &b.hash, new])?;
        if ancestor.status != 0 {
            return Ok(Outcome::Hold(Hold::Diverged));
        }
        if b.is_current && self.in_progress().is_some() {
            return Ok(Outcome::Hold(Hold::InProgress));
        }
        if b.is_current {
            if self.status()?.has_tracked_changes() {
                return Ok(Outcome::Hold(Hold::Uncommitted));
            }
            let blockers = self.pull_blockers(&b.hash, new)?;
            if !blockers.is_empty() {
                return Ok(Outcome::Hold(Hold::Untracked(blockers)));
            }
        }
        if self.busy_branches().contains(&b.full_name) {
            return Ok(Outcome::Hold(Hold::InProgress));
        }
        let now = self.read_branch_states(&b.full_name)?;
        let Some(now) = now.iter().find(|n| n.full_name == b.full_name) else {
            return Ok(Outcome::Hold(Hold::Moved));
        };
        if now.checked_out && !now.is_current {
            return Ok(Outcome::Hold(Hold::OtherWorktree));
        }
        if now.hash != b.hash || now.is_current != b.is_current || now.is_alias {
            return Ok(Outcome::Hold(Hold::Moved));
        }

        let result = if b.is_current {
            // 確かめたあとに未追跡のファイルができても、git が上書きせずに断る。
            // 設定（merge.ff・merge.autoStash・branch.*.mergeOptions）より、ここの指定が優先される
            self.run([
                "merge",
                "--ff-only",
                "--no-squash",
                "--commit",
                "--no-autostash",
                "--no-overwrite-ignore",
                "--no-stat",
                new,
            ])
        } else {
            // 最後の引数は今あるはずの値。違っていれば git が断る
            self.run([
                "update-ref",
                "--no-deref",
                "-m",
                "pull: Fast-forward",
                &b.full_name,
                new,
                &b.hash,
            ])
        };
        match result {
            Ok(_) => Ok(Outcome::Pulled),
            Err(e) => {
                let now = self.read_branch_states(&b.full_name)?;
                let same = now.iter().any(|n| n.hash == b.hash);
                Ok(Outcome::Hold(if same {
                    Hold::Failed(e.message.trim().to_string())
                } else {
                    Hold::Moved
                }))
            }
        }
    }

    /// `old`（今の HEAD）から `new` へ進めると上書き・削除されてしまう、追加していないファイル。
    /// 無視しているファイル、大文字小文字だけ違う名前、フォルダとファイルのぶつかりも見つける。
    pub fn pull_blockers(&self, old: &str, new: &str) -> GitResult<Vec<String>> {
        let added = self.run([
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            "--diff-filter=A",
            old,
            new,
            "--",
        ])?;
        let mut blockers = BTreeSet::new();
        // 途中のフォルダは 1 度だけ調べる。true なら本物のフォルダなので、その中を見る
        let mut parents: HashMap<&str, bool> = HashMap::new();
        // 追跡中のファイルの一覧は、同じ名前のものが手元にあるときだけ読む
        let mut tracked: Option<Tracked> = None;
        'files: for path in added.split('\0').filter(|p| !p.is_empty()) {
            for (i, _) in path.match_indices('/') {
                let parent = &path[..i];
                let is_dir = match parents.get(parent) {
                    Some(d) => *d,
                    None => {
                        let meta = std::fs::symlink_metadata(self.root().join(parent));
                        let is_dir = meta.as_ref().is_ok_and(|m| m.is_dir());
                        // フォルダになる場所に、ファイルやリンクがある
                        if meta.is_ok() && !is_dir && !self.tracked(&mut tracked)?.contains(parent)
                        {
                            blockers.insert(parent.to_string());
                        }
                        parents.insert(parent, is_dir);
                        is_dir
                    }
                };
                if !is_dir {
                    continue 'files;
                }
            }
            let full = self.root().join(path);
            let Ok(meta) = std::fs::symlink_metadata(&full) else {
                continue;
            };
            let tracked = self.tracked(&mut tracked)?;
            if meta.is_dir() {
                // ファイルになる場所に、フォルダがある
                blockers.extend(first_untracked(&full, path, tracked));
            } else if !tracked.contains(path) {
                blockers.insert(path.to_string());
            }
        }
        Ok(blockers.into_iter().collect())
    }

    fn tracked<'a>(&self, cache: &'a mut Option<Tracked>) -> GitResult<&'a Tracked> {
        if cache.is_none() {
            let ignore_case =
                self.run_raw(["config", "--type=bool", "--get", "core.ignorecase"])?;
            let ignore_case = ignore_case.stdout.trim() == "true";
            let files = self.run(["ls-files", "-z"])?;
            *cache = Some(Tracked {
                files: files
                    .split('\0')
                    .map(|f| fold_case(f, ignore_case))
                    .collect(),
                ignore_case,
            });
        }
        Ok(cache.as_ref().expect("直前に入れた"))
    }

    /// どこかの作業ツリーでリベースや二分探索（bisect）の途中になっているブランチ。
    /// その間 HEAD はブランチを離れるので、開いているブランチとしては見えない。
    fn busy_branches(&self) -> HashSet<String> {
        let mut dirs: Vec<PathBuf> = vec![self.common_dir().to_path_buf()];
        if let Ok(entries) = std::fs::read_dir(self.common_dir().join("worktrees")) {
            dirs.extend(entries.flatten().map(|e| e.path()));
        }
        let mut busy = HashSet::new();
        for dir in dirs {
            for file in [
                "rebase-merge/head-name",
                "rebase-apply/head-name",
                // `git rebase --update-refs` が一緒に動かすブランチ（ハッシュの行も混ざるが害はない）
                "rebase-merge/update-refs",
            ] {
                if let Ok(text) = std::fs::read_to_string(dir.join(file)) {
                    busy.extend(text.lines().map(|l| l.trim().to_string()));
                }
            }
            if let Ok(text) = std::fs::read_to_string(dir.join("BISECT_START")) {
                let name = text.trim();
                let name = name.strip_prefix("refs/heads/").unwrap_or(name);
                busy.insert(format!("refs/heads/{name}"));
            }
        }
        busy
    }
}

/// 追跡中のファイル。大文字小文字の扱いは git（`core.ignorecase`、ASCII だけ）に合わせる。
struct Tracked {
    files: HashSet<String>,
    ignore_case: bool,
}

impl Tracked {
    fn contains(&self, path: &str) -> bool {
        self.files.contains(&fold_case(path, self.ignore_case))
    }
}

fn fold_case(path: &str, ignore_case: bool) -> String {
    if ignore_case {
        path.to_ascii_lowercase()
    } else {
        path.to_string()
    }
}

/// フォルダの中の、追跡していないファイルを 1 つ返す。中を読めなければフォルダ自体を返す。
fn first_untracked(dir: &Path, path: &str, tracked: &Tracked) -> Option<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Some(path.to_string());
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return Some(path.to_string());
        };
        let child = format!("{path}/{}", entry.file_name().to_string_lossy());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if let Some(found) = first_untracked(&entry.path(), &child, tracked) {
                return Some(found);
            }
        } else if !tracked.contains(&child) {
            return Some(child);
        }
    }
    None
}

fn parse_state(line: &str) -> Option<BranchState> {
    let f: Vec<&str> = line.split('\x1f').collect();
    let [name, hash, upstream, remote, track, head, worktree, symref] = f[..] else {
        return None;
    };
    Some(BranchState {
        full_name: name.to_string(),
        hash: hash.to_string(),
        upstream: upstream.to_string(),
        remote: remote.to_string(),
        track: track.to_string(),
        is_current: head == "*",
        checked_out: !worktree.is_empty(),
        is_alias: !symref.is_empty(),
    })
}

/// フェッチの設定 1 行が、手元のブランチ（`refs/heads/`）へ書き込むものか。
fn writes_local_branches(spec: &str) -> bool {
    let Some((_, dst)) = spec.split_once(':') else {
        return false;
    };
    let dst = dst.trim();
    dst.starts_with("refs/heads/") || dst.starts_with("heads/") || dst.starts_with("refs/*")
}

#[cfg(test)]
mod tests {
    use super::writes_local_branches;

    #[test]
    fn mirror_refspecs_are_refused() {
        assert!(writes_local_branches("+refs/heads/*:refs/heads/*"));
        assert!(writes_local_branches("+refs/*:refs/*"));
        assert!(!writes_local_branches(
            "+refs/heads/*:refs/remotes/origin/*"
        ));
        assert!(!writes_local_branches("^refs/heads/wip"));
        assert!(!writes_local_branches("refs/heads/main"));
    }
}
