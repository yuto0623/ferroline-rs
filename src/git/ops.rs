//! リポジトリに対する読み取り・書き込みの操作。

use std::path::{Path, PathBuf};

use super::conflict::{Side, has_markers};
use super::diff::{FileDiff, parse_diff};
use super::parse::{self, Commit, CommitDetail, FileChange, Head, Refs, Status};
use super::{GitError, GitResult, Repo};
use crate::filter::Tips;

/// コミットの並べ方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    /// トポロジカル順（子が親より上）
    #[default]
    Topo,
    /// 日付順（ただし子は親より上）
    Date,
}

/// 差分を出す対象。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffTarget {
    /// コミットとその第 1 親の差
    Commit {
        hash: String,
        parent: Option<String>,
    },
    /// 2 つのコミットの差
    Range { from: String, to: String },
    /// ステージ済み（HEAD とインデックスの差）
    Staged,
    /// 未ステージ（インデックスと作業ツリーの差）
    Unstaged,
    /// まだ追跡されていないファイル
    Untracked,
    /// コンフリクトしているファイル（解決画面で開く）
    Conflict,
}

/// マージの方法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MergeOptions {
    pub no_ff: bool,
    pub squash: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushOptions {
    pub remote: String,
    pub branch: String,
    pub set_upstream: bool,
    pub force_with_lease: bool,
}

/// リセットの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

impl ResetMode {
    fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }
}

impl Repo {
    // ---- 読み取り ----

    /// すべてのブランチ・タグ・リモートブランチ・HEAD から辿れるコミットを、最大 `limit` 件読む。
    pub fn log(&self, limit: usize, order: Order) -> GitResult<Vec<Commit>> {
        self.log_with(limit, order, true)
    }

    /// `include_remotes` が false ならリモートブランチだけから辿れるコミットは含めない。
    pub fn log_with(
        &self,
        limit: usize,
        order: Order,
        include_remotes: bool,
    ) -> GitResult<Vec<Commit>> {
        // ふつうは HEAD を含めて 1 回で読む。まだコミットのない HEAD だと失敗するので、
        // そのときだけ HEAD を確かめて読み直す（git の起動は 1 回ごとに時間がかかる）
        if let Ok(out) = self.run(self.log_args(limit, order, include_remotes, true)) {
            return Ok(parse::parse_log(&out));
        }
        let has_head = self.has_head()?;
        if !has_head && self.run(["for-each-ref", "--count=1"])?.trim().is_empty() {
            return Ok(Vec::new());
        }
        let args = self.log_args(limit, order, include_remotes, has_head);
        Ok(parse::parse_log(&self.run(&args)?))
    }

    fn log_args(
        &self,
        limit: usize,
        order: Order,
        include_remotes: bool,
        has_head: bool,
    ) -> Vec<String> {
        let mut args: Vec<String> = vec![
            "log".into(),
            parse::LOG_FORMAT.into(),
            format!("--max-count={limit}"),
            match order {
                Order::Topo => "--topo-order".into(),
                Order::Date => "--date-order".into(),
            },
            "--branches".into(),
            "--tags".into(),
        ];
        if include_remotes {
            args.push("--remotes".into());
        }
        if has_head {
            args.push("HEAD".into());
        }
        args.push("--".into());
        args
    }

    /// 絞り込んだブランチから辿れるコミットを、最大 `limit` 件読む。
    pub fn log_tips(&self, limit: usize, order: Order, tips: &Tips<'_>) -> GitResult<Vec<Commit>> {
        let mut input: String = tips.shown.iter().map(|h| format!("{h}\n")).collect();
        if tips.tags {
            for tag in self.tags_outside(&tips.hidden)? {
                input.push_str(&tag);
                input.push('\n');
            }
        }
        // 起点が 1 つもないと、git は HEAD から読んでしまう
        if input.is_empty() {
            return Ok(Vec::new());
        }
        // ブランチが多いとコマンドの長さの上限を超えるので、起点は標準入力で渡す
        let mut args = self.log_args(limit, order, false, false);
        args.retain(|a| !matches!(a.as_str(), "--branches" | "--tags" | "--"));
        args.push("--stdin".into());
        Ok(parse::parse_log(&self.run_with_input(&args, Some(&input))?))
    }

    /// `hidden` のどのコミットからも辿れないタグ。隠したブランチのコミットが、付いているタグの
    /// せいで残らないようにする。
    fn tags_outside(&self, hidden: &[&str]) -> GitResult<Vec<String>> {
        let list = |hidden: &[&str]| -> GitResult<Vec<String>> {
            let mut args = vec!["for-each-ref".to_string(), "--format=%(objectname)".into()];
            args.extend(hidden.iter().map(|h| format!("--no-merged={h}")));
            args.push("refs/tags/".into());
            Ok(self.run(&args)?.lines().map(str::to_string).collect())
        };
        let mut hidden = hidden.chunks(200);
        let mut tags = list(hidden.next().unwrap_or_default())?;
        for more in hidden {
            let kept: std::collections::HashSet<String> = list(more)?.into_iter().collect();
            tags.retain(|t| kept.contains(t));
        }
        Ok(tags)
    }

    /// 特定のファイルを変えたコミットの一覧（名前変更をたどる）。
    pub fn file_log(&self, path: &str, limit: usize) -> GitResult<Vec<Commit>> {
        let out = self.run([
            "log",
            parse::LOG_FORMAT,
            &format!("--max-count={limit}"),
            "--follow",
            "--",
            path,
        ])?;
        Ok(parse::parse_log(&out))
    }

    pub fn has_head(&self) -> GitResult<bool> {
        Ok(self
            .run_raw(["rev-parse", "--verify", "-q", "HEAD"])?
            .status
            == 0)
    }

    pub fn remotes(&self) -> GitResult<Vec<String>> {
        Ok(self
            .remote_urls()?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    /// リモートの名前と URL（URL のないリモートは空文字）を、設定の順に読む。
    pub fn remote_urls(&self) -> GitResult<Vec<(String, String)>> {
        // 該当する設定がないと終了コード 1 になる
        let out = self.run_raw(["config", "--get-regexp", r"^remote\."])?;
        if out.status > 1 {
            return Err(GitError {
                command: "git config --get-regexp ^remote\\.".into(),
                message: out.stderr.trim().to_string(),
            });
        }
        Ok(parse::parse_remote_config(&out.stdout))
    }

    /// ブランチ・タグ・スタッシュ・HEAD をまとめて読む。
    /// git の起動は 1 回ごとに時間がかかるので、互いに関係のない読み取りは同時に走らせる。
    pub fn refs(&self) -> GitResult<Refs> {
        let (refs_out, remotes, stashes, head) = std::thread::scope(|s| {
            let refs = s.spawn(|| self.run(["for-each-ref", parse::REF_FORMAT]));
            let remotes = s.spawn(|| self.remote_urls());
            let stashes = s.spawn(|| self.stashes());
            let head = s.spawn(|| self.read_head());
            (join(refs), join(remotes), join(stashes), join(head))
        });
        let (refs_out, remote_urls, stashes, head) = (refs_out?, remotes?, stashes?, head?);
        let remotes: Vec<String> = remote_urls.iter().map(|(n, _)| n.clone()).collect();
        let labels = parse::parse_refs(&refs_out, &remotes);
        let (head, head_branch) = match head {
            Head::Branch(full) => {
                let hash = labels
                    .iter()
                    .find(|l| l.full_name == full)
                    .map(|l| l.target.clone());
                let name = full
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&full)
                    .to_string();
                (hash, Some(name))
            }
            Head::Detached(hash) => (Some(hash), None),
        };
        let mut refs = Refs {
            head,
            head_branch,
            labels,
            stashes,
            remotes,
            remote_urls,
            ..Default::default()
        };
        for (i, l) in refs.labels.iter().enumerate() {
            refs.by_commit.entry(l.target.clone()).or_default().push(i);
        }
        Ok(refs)
    }

    /// スタッシュの一覧。スタッシュの記録がなければ git を呼ばない。
    pub(super) fn stashes(&self) -> GitResult<Vec<parse::StashEntry>> {
        if !self.common_dir().join("logs/refs/stash").exists() {
            return Ok(Vec::new());
        }
        let out = self.run_raw(["stash", "list", parse::STASH_FORMAT])?;
        Ok(parse::parse_stashes(&out.stdout))
    }

    /// HEAD が指すもの。ふつうは `.git/HEAD` を直接読み、読めないときだけ git に聞く。
    pub(super) fn read_head(&self) -> GitResult<Head> {
        // reftable 形式のリポジトリでは HEAD ファイルに本当の値が入っていない
        if !self.git_dir().join("reftable").exists()
            && !self.common_dir().join("reftable").exists()
            && let Ok(text) = std::fs::read_to_string(self.git_dir().join("HEAD"))
            && let Some(head) = parse::parse_head_file(&text)
        {
            return Ok(head);
        }
        let branch = self.run_raw(["symbolic-ref", "-q", "HEAD"])?;
        if branch.status == 0 {
            return Ok(Head::Branch(branch.stdout.trim().to_string()));
        }
        let hash = self.run(["rev-parse", "--verify", "-q", "HEAD"])?;
        Ok(Head::Detached(hash.trim().to_string()))
    }

    pub fn status(&self) -> GitResult<Status> {
        let out = self.run(["status", "--porcelain=v1", "-z", "--untracked-files=all"])?;
        Ok(parse::parse_status(&out))
    }

    /// コミットの詳細と、第 1 親との間の変更ファイル。
    pub fn commit_detail(&self, hash: &str) -> GitResult<CommitDetail> {
        // 詳細と変更ファイルを同時に読む。変更ファイルは第 1 親（`hash^`）と比べ、
        // 親のない最初のコミットだけ、詳細を読んでから読み直す
        let first_parent = format!("{hash}^");
        let (detail, files) = std::thread::scope(|s| {
            let files = s.spawn(|| self.changed_files(Some(&first_parent), hash));
            (self.commit_metadata(hash), join(files))
        });
        let mut detail = detail?;
        detail.files = match detail.parents.first() {
            Some(_) => files?,
            None => self.changed_files(None, hash)?,
        };
        Ok(detail)
    }

    /// 終点のコミット情報に、始点と終点のツリーの差を載せる。
    pub fn comparison_detail(&self, from: &str, to: &str) -> GitResult<CommitDetail> {
        let (detail, files) = std::thread::scope(|s| {
            let files = s.spawn(|| self.changed_files(Some(from), to));
            (self.commit_metadata(to), join(files))
        });
        let mut detail = detail?;
        detail.files = files?;
        Ok(detail)
    }

    fn commit_metadata(&self, hash: &str) -> GitResult<CommitDetail> {
        let out = self.run(["show", "-s", parse::DETAIL_FORMAT, hash, "--"])?;
        parse::parse_detail(&out).ok_or_else(|| GitError {
            command: format!("git show {hash}"),
            message: "unexpected output".into(),
        })
    }

    /// `from` から `to` までに変わったファイル。`from` が None なら最初のコミットとして扱う。
    pub fn changed_files(&self, from: Option<&str>, to: &str) -> GitResult<Vec<FileChange>> {
        let out = match from {
            Some(from) => self.run(["diff-tree", "-r", "-z", "-M", "--name-status", from, to])?,
            None => self.run(["diff-tree", "-r", "-z", "-M", "--name-status", "--root", to])?,
        };
        let mut files = parse::parse_name_status(&out);
        // --root の場合、先頭にコミット ID の行が来ることがあるので除く
        files.retain(|f| !f.path.is_empty());
        Ok(files)
    }

    /// 1 ファイルの差分。
    pub fn diff_file(
        &self,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
    ) -> GitResult<FileDiff> {
        let mut paths: Vec<&str> = vec![path];
        if let Some(o) = old_path {
            paths.push(o);
        }
        let out = match target {
            DiffTarget::Commit { hash, parent } => {
                let mut args = vec!["diff", "-M", "--no-ext-diff"];
                let empty;
                match parent {
                    Some(p) => args.push(p),
                    None => {
                        empty = self.empty_tree()?;
                        args.push(&empty);
                    }
                }
                args.push(hash);
                args.push("--");
                args.extend(&paths);
                self.run(args)?
            }
            DiffTarget::Range { from, to } => {
                let mut args = vec!["diff", "-M", "--no-ext-diff", from, to, "--"];
                args.extend(&paths);
                self.run(args)?
            }
            DiffTarget::Staged => {
                let mut args = vec!["diff", "-M", "--no-ext-diff", "--cached", "--"];
                args.extend(&paths);
                self.run(args)?
            }
            DiffTarget::Unstaged | DiffTarget::Conflict => {
                self.run(["diff", "--no-ext-diff", "--", path])?
            }
            DiffTarget::Untracked => {
                // 差分があると終了コード 1 になるので、結果を直接見る
                let out = self.run_raw([
                    "diff",
                    "--no-ext-diff",
                    "--no-index",
                    "--",
                    "/dev/null",
                    path,
                ])?;
                if out.status > 1 {
                    return Err(GitError {
                        command: format!("git diff --no-index -- /dev/null {path}"),
                        message: out.stderr,
                    });
                }
                out.stdout
            }
        };
        Ok(parse_diff(&out))
    }

    pub(super) fn empty_tree(&self) -> GitResult<String> {
        Ok(self
            .run_with_input(["hash-object", "-t", "tree", "--stdin"], Some(""))?
            .trim()
            .to_string())
    }

    /// あるコミットの時点のファイルの中身。
    pub fn file_at(&self, rev: &str, path: &str) -> GitResult<Vec<u8>> {
        self.run_bytes(["cat-file", "blob", &format!("{rev}:{path}")])
    }

    /// 変更ファイルを、フォルダ構成を保ったまま `dest` に書き出す（削除されたファイルは除く）。
    pub fn export_files(&self, rev: &str, files: &[FileChange], dest: &Path) -> GitResult<usize> {
        let mut n = 0;
        for f in files {
            if f.kind == parse::ChangeKind::Deleted {
                continue;
            }
            let data = self.file_at(rev, &f.path)?;
            let target = dest.join(f.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            let io_err = |e: std::io::Error| GitError {
                command: format!("write {}", target.display()),
                message: e.to_string(),
            };
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(io_err)?;
            }
            std::fs::write(&target, data).map_err(io_err)?;
            n += 1;
        }
        Ok(n)
    }

    /// `parent` の下に `name` のフォルダを新しく作り、その中に変更ファイルを書き出す。
    /// 同じ名前のフォルダがあれば ` (2)`、` (3)` … を付けて、既存のフォルダには書き込まない。
    pub fn export_files_to_new_dir(
        &self,
        rev: &str,
        files: &[FileChange],
        parent: &Path,
        name: &str,
    ) -> GitResult<(PathBuf, usize)> {
        let dir = create_new_dir(parent, name).map_err(|e| GitError {
            command: format!("create {}", parent.join(name).display()),
            message: e.to_string(),
        })?;
        let n = self.export_files(rev, files, &dir)?;
        Ok((dir, n))
    }

    pub fn config_get(&self, key: &str) -> GitResult<Option<String>> {
        let out = self.run_raw(["config", "--get", key])?;
        Ok((out.status == 0).then(|| out.stdout.trim().to_string()))
    }

    /// このリポジトリだけの設定（`git config --local`）を読む。
    pub fn config_get_local(&self, key: &str) -> GitResult<Option<String>> {
        let out = self.run_raw(["config", "--local", "--get", key])?;
        Ok((out.status == 0).then(|| out.stdout.trim().to_string()))
    }

    /// このリポジトリだけの設定を書く。`value` が空なら消す。
    pub fn config_set_local(&self, key: &str, value: &str) -> GitResult<()> {
        if value.is_empty() {
            let out = self.run_raw(["config", "--local", "--unset", key])?;
            // 5 = もともと設定がない
            if out.status == 0 || out.status == 5 {
                return Ok(());
            }
            return Err(GitError {
                command: format!("git config --local --unset {key}"),
                message: out.stderr.trim().to_string(),
            });
        }
        self.run(["config", "--local", key, value]).map(drop)
    }

    pub fn remote_url(&self, remote: &str) -> GitResult<Option<String>> {
        self.config_get(&format!("remote.{remote}.url"))
    }

    // ---- ステージングとコミット ----

    pub fn stage(&self, paths: &[&str]) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args = vec!["add", "-A", "--"];
        args.extend(paths);
        self.run(args).map(drop)
    }

    pub fn stage_all(&self) -> GitResult<()> {
        self.run(["add", "-A"]).map(drop)
    }

    pub fn unstage(&self, paths: &[&str]) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args = if self.has_head()? {
            vec!["reset", "-q", "HEAD", "--"]
        } else {
            vec!["rm", "--cached", "-r", "-q", "--"]
        };
        args.extend(paths);
        self.run(args).map(drop)
    }

    pub fn unstage_all(&self) -> GitResult<()> {
        if self.has_head()? {
            self.run(["reset", "-q", "HEAD"]).map(drop)
        } else {
            self.run(["rm", "--cached", "-r", "-q", "."]).map(drop)
        }
    }

    /// hunk 単位でステージする（`reverse` なら取り消し）。
    pub fn apply_patch_cached(&self, patch: &str, reverse: bool) -> GitResult<()> {
        let mut args = vec!["apply", "--cached", "--recount", "--whitespace=nowarn"];
        if reverse {
            args.push("--reverse");
        }
        args.push("-");
        self.run_with_input(args, Some(patch)).map(drop)
    }

    /// 作業ツリーの変更を破棄する。`untracked` は未追跡ファイル（削除される）。
    pub fn discard(&self, tracked: &[&str], untracked: &[&str]) -> GitResult<()> {
        if !tracked.is_empty() {
            let mut args = vec!["checkout", "--"];
            args.extend(tracked);
            self.run(args)?;
        }
        if !untracked.is_empty() {
            let mut args = vec!["clean", "-f", "-q", "--"];
            args.extend(untracked);
            self.run(args)?;
        }
        Ok(())
    }

    pub fn commit(&self, message: &str, amend: bool) -> GitResult<()> {
        let mut args = vec!["commit", "-F", "-", "--cleanup=strip"];
        if amend {
            args.push("--amend");
        }
        self.run_with_input(args, Some(message)).map(drop)
    }

    /// 直前のコミットのメッセージ（amend の初期値用）。
    pub fn head_message(&self) -> GitResult<String> {
        Ok(self
            .run(["log", "-1", "--format=%B"])?
            .trim_end()
            .to_string())
    }

    // ---- ブランチ ----

    pub fn create_branch(&self, name: &str, start: &str, checkout: bool) -> GitResult<()> {
        if checkout {
            self.run(["switch", "-c", name, start]).map(drop)
        } else {
            self.run(["branch", name, start]).map(drop)
        }
    }

    pub fn checkout_branch(&self, name: &str) -> GitResult<()> {
        self.run(["switch", name]).map(drop)
    }

    /// コミットを直接チェックアウトする（detached HEAD）。
    pub fn checkout_detached(&self, rev: &str) -> GitResult<()> {
        self.run(["switch", "--detach", rev]).map(drop)
    }

    /// リモートブランチから追跡するローカルブランチを作ってチェックアウトする。
    pub fn checkout_remote(&self, local: &str, remote_ref: &str) -> GitResult<()> {
        self.run(["switch", "-c", local, "--track", remote_ref])
            .map(drop)
    }

    pub fn rename_branch(&self, old: &str, new: &str) -> GitResult<()> {
        self.run(["branch", "-m", old, new]).map(drop)
    }

    pub fn delete_branch(&self, name: &str, force: bool) -> GitResult<()> {
        self.run(["branch", if force { "-D" } else { "-d" }, name])
            .map(drop)
    }

    pub fn delete_remote_branch(&self, remote: &str, branch: &str) -> GitResult<()> {
        self.run(["push", remote, "--delete", branch]).map(drop)
    }

    pub fn merge(&self, rev: &str, opts: MergeOptions) -> GitResult<String> {
        let mut args = vec!["merge"];
        if opts.squash {
            args.push("--squash");
        } else if opts.no_ff {
            args.push("--no-ff");
            args.push("--no-edit");
        } else {
            args.push("--no-edit");
        }
        args.push(rev);
        self.run(args)
    }

    pub fn rebase(&self, onto: &str) -> GitResult<String> {
        self.run(["rebase", onto])
    }

    pub fn abort_merge(&self) -> GitResult<()> {
        self.run(["merge", "--abort"]).map(drop)
    }

    pub fn abort_rebase(&self) -> GitResult<()> {
        self.run(["rebase", "--abort"]).map(drop)
    }

    /// 途中で止まっている操作を中止する。
    pub fn abort_in_progress(&self, ip: InProgress) -> GitResult<()> {
        self.run([ip.command(), "--abort"]).map(drop)
    }

    /// 途中で止まっている操作を続ける。コミットメッセージは git が用意したものを使う
    /// （エディタは開かない）。
    pub fn continue_in_progress(&self, ip: InProgress) -> GitResult<String> {
        self.run_with_env(
            [ip.command(), "--continue"],
            &[("GIT_EDITOR", "true"), ("GIT_SEQUENCE_EDITOR", "true")],
        )
    }

    /// 今のコミットを飛ばして続ける（リベース・チェリーピック・リバートのみ）。
    pub fn skip_in_progress(&self, ip: InProgress) -> GitResult<String> {
        self.run_with_env(
            [ip.command(), "--skip"],
            &[("GIT_EDITOR", "true"), ("GIT_SEQUENCE_EDITOR", "true")],
        )
    }

    // ---- コンフリクトの解決 ----

    /// 作業ツリーのファイルの中身。
    pub fn read_worktree_file(&self, path: &str) -> GitResult<Vec<u8>> {
        std::fs::read(self.root().join(path)).map_err(|e| GitError {
            command: format!("read {path}"),
            message: e.to_string(),
        })
    }

    /// コンフリクトしているファイルに、自分（2）・相手（3）の版があるか。
    fn conflict_sides(&self, path: &str) -> GitResult<(bool, bool)> {
        let out = self.run(["ls-files", "-u", "-z", "--", path])?;
        let mut ours = false;
        let mut theirs = false;
        for entry in out.split('\0').filter(|s| !s.is_empty()) {
            // 形式: <mode> <object> <stage>\t<path>
            let stage = entry.split('\t').next().and_then(|h| h.rsplit(' ').next());
            match stage {
                Some("2") => ours = true,
                Some("3") => theirs = true,
                _ => {}
            }
        }
        Ok((ours, theirs))
    }

    /// ファイル全体をどちらかの側の版にして、解決済みにする。
    /// その側でファイルが削除されていれば、削除して解決済みにする。
    pub fn resolve_with_side(&self, path: &str, side: Side) -> GitResult<()> {
        let (ours, theirs) = self.conflict_sides(path)?;
        let (exists, flag) = match side {
            Side::Ours => (ours, "--ours"),
            Side::Theirs => (theirs, "--theirs"),
        };
        if exists {
            self.run(["checkout", flag, "--", path])?;
            self.run(["add", "--", path]).map(drop)
        } else {
            self.run(["rm", "-q", "-f", "--", path]).map(drop)
        }
    }

    /// 作業ツリーの今の状態で解決済みにする（ファイルがなければ削除として記録する）。
    pub fn mark_resolved(&self, path: &str) -> GitResult<()> {
        self.run(["add", "-A", "--", path]).map(drop)
    }

    /// 作業ツリーのファイルに git の印（`<<<<<<<` など）が残っているか。
    pub fn has_conflict_markers(&self, path: &str) -> bool {
        self.read_worktree_file(path)
            .map(|b| has_markers(&String::from_utf8_lossy(&b)))
            .unwrap_or(false)
    }

    /// 解決した中身を書き込み、印が残っていなければ解決済みにする。
    /// 解決済みにしたら true を返す。
    pub fn save_resolution(&self, path: &str, content: &str) -> GitResult<bool> {
        std::fs::write(self.root().join(path), content).map_err(|e| GitError {
            command: format!("write {path}"),
            message: e.to_string(),
        })?;
        if has_markers(content) {
            return Ok(false);
        }
        self.mark_resolved(path)?;
        Ok(true)
    }

    /// 進行中の操作（マージ・リベースなど）。
    pub fn in_progress(&self) -> Option<InProgress> {
        let dir = self.git_dir();
        if dir.join("rebase-merge").exists() || dir.join("rebase-apply").exists() {
            Some(InProgress::Rebase)
        } else if dir.join("MERGE_HEAD").exists() {
            Some(InProgress::Merge)
        } else if dir.join("CHERRY_PICK_HEAD").exists() {
            Some(InProgress::CherryPick)
        } else if dir.join("REVERT_HEAD").exists() {
            Some(InProgress::Revert)
        } else {
            None
        }
    }

    // ---- リモート ----

    pub fn fetch(&self, prune: bool) -> GitResult<String> {
        let mut args = vec!["fetch", "--all"];
        if prune {
            args.push("--prune");
        }
        self.run(args)
    }

    pub fn pull(&self, rebase: bool) -> GitResult<String> {
        self.run(["pull", if rebase { "--rebase" } else { "--no-rebase" }])
    }

    pub fn push(&self, opts: &PushOptions) -> GitResult<String> {
        let mut args = vec!["push"];
        if opts.set_upstream {
            args.push("-u");
        }
        if opts.force_with_lease {
            args.push("--force-with-lease");
        }
        args.push(&opts.remote);
        args.push(&opts.branch);
        self.run(args)
    }

    // ---- タグ ----

    pub fn create_tag(&self, name: &str, rev: &str, message: Option<&str>) -> GitResult<()> {
        match message {
            Some(m) => self
                .run_with_input(["tag", "-a", name, "-F", "-", rev], Some(m))
                .map(drop),
            None => self.run(["tag", name, rev]).map(drop),
        }
    }

    pub fn delete_tag(&self, name: &str) -> GitResult<()> {
        self.run(["tag", "-d", name]).map(drop)
    }

    pub fn push_tag(&self, remote: &str, name: &str) -> GitResult<String> {
        self.run(["push", remote, &format!("refs/tags/{name}")])
    }

    // ---- コミット操作 ----

    pub fn cherry_pick(&self, hash: &str) -> GitResult<String> {
        self.run(["cherry-pick", hash])
    }

    pub fn revert(&self, hash: &str) -> GitResult<String> {
        self.run(["revert", "--no-edit", hash])
    }

    pub fn reset(&self, rev: &str, mode: ResetMode) -> GitResult<()> {
        self.run(["reset", "-q", mode.flag(), rev]).map(drop)
    }

    // ---- スタッシュ ----

    pub fn stash_push(&self, message: &str, include_untracked: bool) -> GitResult<()> {
        let mut args = vec!["stash", "push"];
        if include_untracked {
            args.push("--include-untracked");
        }
        if !message.is_empty() {
            args.push("-m");
            args.push(message);
        }
        self.run(args).map(drop)
    }

    pub fn stash_apply(&self, selector: &str) -> GitResult<()> {
        self.run(["stash", "apply", selector]).map(drop)
    }

    pub fn stash_pop(&self, selector: &str) -> GitResult<()> {
        self.run(["stash", "pop", selector]).map(drop)
    }

    pub fn stash_drop(&self, selector: &str) -> GitResult<()> {
        self.run(["stash", "drop", selector]).map(drop)
    }
}

/// スレッドの結果を受け取る（中で落ちたらエラーにする）。
pub(super) fn join<T>(h: std::thread::ScopedJoinHandle<'_, GitResult<T>>) -> GitResult<T> {
    h.join().unwrap_or_else(|_| {
        Err(GitError {
            command: "git".into(),
            message: "internal error: reader thread panicked".into(),
        })
    })
}

/// 途中で止まっている操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InProgress {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl InProgress {
    /// 続行・中止に使う git のサブコマンド。
    pub fn command(self) -> &'static str {
        match self {
            InProgress::Merge => "merge",
            InProgress::Rebase => "rebase",
            InProgress::CherryPick => "cherry-pick",
            InProgress::Revert => "revert",
        }
    }

    /// 「飛ばす」ができるか（マージにはない）。
    pub fn can_skip(self) -> bool {
        self != InProgress::Merge
    }
}

/// リモートの URL から GitHub のリポジトリのページを作る（`owner/repo` 形式）。
pub fn github_repo_url(remote_url: &str) -> Option<String> {
    let u = remote_url
        .trim()
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let path = if let Some(rest) = u.strip_prefix("git@github.com:") {
        rest
    } else if let Some(rest) = u.strip_prefix("ssh://git@github.com/") {
        rest
    } else {
        let i = u.find("github.com/")?;
        if u.starts_with("https://") || u.starts_with("http://") {
            &u[i + "github.com/".len()..]
        } else {
            return None;
        }
    };
    let mut it = path.split('/');
    let owner = it.next().filter(|s| !s.is_empty())?;
    let repo = it.next().filter(|s| !s.is_empty())?;
    Some(format!("https://github.com/{owner}/{repo}"))
}

/// 書き出し先のフォルダ名。リポジトリ名と、コミット（比較なら始点-終点）の短いハッシュ。
pub fn export_dir_name(repo: &str, from: Option<&str>, to: &str) -> String {
    match from {
        Some(from) => format!("{repo}_{}-{}", parse::short(from), parse::short(to)),
        None => format!("{repo}_{}", parse::short(to)),
    }
}

/// `parent` の下に `name` のフォルダを作る。すでにあれば ` (2)` などを付けた名前で作る。
fn create_new_dir(parent: &Path, name: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(parent)?;
    for i in 1.. {
        let dir = match i {
            1 => parent.join(name),
            _ => parent.join(format!("{name} ({i})")),
        };
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// ブランチの PR 作成ページの URL。
pub fn github_compare_url(remote_url: &str, branch: &str) -> Option<String> {
    Some(format!(
        "{}/compare/{}?expand=1",
        github_repo_url(remote_url)?,
        branch
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_urls() {
        assert_eq!(
            github_repo_url("git@github.com:me/proj.git").as_deref(),
            Some("https://github.com/me/proj")
        );
        assert_eq!(
            github_repo_url("https://github.com/me/proj").as_deref(),
            Some("https://github.com/me/proj")
        );
        assert_eq!(
            github_compare_url("https://user@github.com/me/proj.git", "feat/x").as_deref(),
            Some("https://github.com/me/proj/compare/feat/x?expand=1")
        );
        assert_eq!(github_repo_url("https://gitlab.com/me/proj.git"), None);
    }

    #[test]
    fn export_dir_names() {
        let (a, b) = ("0123456789abcdef", "fedcba9876543210");
        assert_eq!(export_dir_name("proj", None, b), "proj_fedcba98");
        assert_eq!(
            export_dir_name("proj", Some(a), b),
            "proj_01234567-fedcba98"
        );
    }
}
