//! git コマンドを呼び出す層。
//!
//! すべての操作は端末にインストールされた `git` を子プロセスとして実行する。
//! 出力の解析は `parse` モジュールにまとめ、ここではコマンドの組み立てと実行だけを行う。

pub mod conflict;
pub mod diff;
pub mod ops;
pub mod parse;

use std::ffi::OsStr;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use conflict::{ConflictFile, ConflictKind, Pick, Side};
pub use diff::{DiffLine, DiffLineKind, FileDiff, Hunk};
pub use parse::{
    ChangeKind, Commit, CommitDetail, FileChange, RefKind, RefLabel, Refs, StashEntry, Status,
    StatusEntry,
};

/// git の実行に失敗したときのエラー。`message` は git が出した文をそのまま持つ。
#[derive(Debug, Clone)]
pub struct GitError {
    pub command: String,
    pub message: String,
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\n{}", self.command, self.message)
    }
}

impl std::error::Error for GitError {}

pub type GitResult<T> = Result<T, GitError>;

/// 1 つのリポジトリ（作業ツリーの最上位フォルダ）を表す。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Repo {
    root: PathBuf,
}

/// 実行結果。終了コードが 0 以外でも成功扱いにしたい呼び出し（`diff --no-index` など）向け。
pub struct Output {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Repo {
    /// フォルダからリポジトリを開く。フォルダがリポジトリの中なら最上位を探す。
    pub fn open(path: impl AsRef<Path>) -> GitResult<Repo> {
        let path = path.as_ref();
        let out = run_in(path, ["rev-parse", "--show-toplevel"], None)?;
        if out.status != 0 {
            return Err(GitError {
                command: "git rev-parse --show-toplevel".into(),
                message: out.stderr.trim().to_string(),
            });
        }
        let top = out.stdout.trim();
        Ok(Repo {
            root: PathBuf::from(top),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// リポジトリの表示名（フォルダ名）。
    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string())
    }

    /// `.git` フォルダの場所（ワークツリーやサブモジュールでは別の場所になる）。
    pub fn git_dir(&self) -> PathBuf {
        match self.run(["rev-parse", "--absolute-git-dir"]) {
            Ok(s) => PathBuf::from(s.trim()),
            Err(_) => self.root.join(".git"),
        }
    }

    /// git を実行し、成功（終了コード 0）なら標準出力を返す。
    pub fn run<I, S>(&self, args: I) -> GitResult<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.run_with_input(args, None)
    }

    /// 標準入力に文字列を渡して git を実行する。
    pub fn run_with_input<I, S>(&self, args: I, input: Option<&str>) -> GitResult<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.run_full(args, input, &[])
    }

    /// 環境変数を足して git を実行する（エディタを開かせないときなど）。
    pub fn run_with_env<I, S>(&self, args: I, envs: &[(&str, &str)]) -> GitResult<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.run_full(args, None, envs)
    }

    fn run_full<I, S>(
        &self,
        args: I,
        input: Option<&str>,
        envs: &[(&str, &str)],
    ) -> GitResult<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
        let out = run_in_env(&self.root, &args, input, envs)?;
        if out.status == 0 {
            Ok(out.stdout)
        } else {
            Err(GitError {
                command: describe(&args),
                message: pick_message(&out),
            })
        }
    }

    /// 出力をバイト列のまま返す（ファイルの中身を取り出すとき用）。
    pub fn run_bytes<I, S>(&self, args: I) -> GitResult<Vec<u8>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
        let mut cmd = Command::new("git");
        cmd.current_dir(&self.root).args(&args).stdin(Stdio::null());
        hide_console(&mut cmd);
        let out = cmd.output().map_err(|e| GitError {
            command: describe(&args),
            message: e.to_string(),
        })?;
        if !out.status.success() {
            return Err(GitError {
                command: describe(&args),
                message: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            });
        }
        Ok(out.stdout)
    }

    /// 終了コードを問わずに結果を返す。
    pub fn run_raw<I, S>(&self, args: I) -> GitResult<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
        run_in(&self.root, &args, None)
    }
}

fn pick_message(out: &Output) -> String {
    let err = out.stderr.trim();
    if !err.is_empty() {
        return err.to_string();
    }
    let o = out.stdout.trim();
    if !o.is_empty() {
        return o.to_string();
    }
    format!("exit code {}", out.status)
}

fn describe(args: &[std::ffi::OsString]) -> String {
    let mut s = String::from("git");
    for a in args {
        s.push(' ');
        s.push_str(&a.to_string_lossy());
    }
    s
}

fn run_in<I, S>(dir: &Path, args: I, input: Option<&str>) -> GitResult<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_in_env(dir, args, input, &[])
}

fn run_in_env<I, S>(
    dir: &Path,
    args: I,
    input: Option<&str>,
    envs: &[(&str, &str)],
) -> GitResult<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .args(&args)
        // 認証などで端末からの入力を待って止まらないようにする（資格情報マネージャーの画面は使える）
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .envs(envs.iter().copied())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| GitError {
        command: describe(&args),
        message: e.to_string(),
    })?;
    if let Some(text) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| GitError {
        command: describe(&args),
        message: e.to_string(),
    })?;
    Ok(Output {
        status: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}

/// インストールされている git のバージョン（例: (2, 45, 1)）。
pub fn version() -> Option<(u32, u32, u32)> {
    let out = run_in(Path::new("."), ["--version"], None).ok()?;
    parse::parse_version(&out.stdout)
}
