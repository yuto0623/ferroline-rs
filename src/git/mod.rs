//! git コマンドを呼び出す層。
//!
//! すべての操作は端末にインストールされた `git` を子プロセスとして実行する。
//! 出力の解析は `parse` モジュールにまとめ、ここではコマンドの組み立てと実行だけを行う。

pub mod bisect;
pub mod blame;
pub mod conflict;
pub mod create;
pub mod diff;
pub mod encoding;
#[cfg(windows)]
mod job;
pub mod lineage;
pub mod ops;
pub mod parse;
pub mod picture;
pub mod pull_all;
pub mod pull_request;
pub mod remote;
pub mod squash;
pub mod stage;
pub mod submodule;
pub mod tidy;
pub mod undo;
pub mod watched;
pub mod worktree;

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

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
    /// `.git` フォルダ（ワークツリーやサブモジュールでは別の場所になる）
    git_dir: PathBuf,
    /// ワークツリーの間で共有する `.git` フォルダ（スタッシュなどがある）
    common_dir: PathBuf,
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
        // git の起動は 1 回 0.1 秒ほどかかり、起動時にタブの数だけ待つことになる。
        // ふつうのリポジトリは `.git` フォルダを探せば場所が分かるので、git に聞かない
        if let Some(repo) = Self::find_plain(path) {
            return Ok(repo);
        }
        Self::open_with_git(path)
    }

    /// `path` かその上に `.git` フォルダがある、ふつうのリポジトリを git を使わずに見つける。
    /// 場所は `git rev-parse` と同じ形（実際の名前・`/` 区切り）にそろえる。
    /// ワークツリー・サブモジュール（`.git` がファイル）、裸のリポジトリ、ネットワーク上の
    /// フォルダ、git の環境変数で場所を変えている場合は None を返し、git に任せる。
    pub fn find_plain(path: &Path) -> Option<Repo> {
        if [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_CEILING_DIRECTORIES",
        ]
        .iter()
        .any(|v| std::env::var_os(v).is_some())
        {
            return None;
        }
        let real = std::fs::canonicalize(path).ok()?;
        let real = real.to_str()?;
        // `\\?\C:\...` だけを扱う（`\\?\UNC\...` などは git に任せる）
        let local = real.strip_prefix(r"\\?\")?;
        let bytes = local.as_bytes();
        if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
            return None;
        }
        let mut dir = PathBuf::from(local);
        loop {
            let dot_git = dir.join(".git");
            match std::fs::symlink_metadata(&dot_git) {
                Ok(m) if m.is_dir() => {
                    // ドライブ直下（`C:/`）は形がほかと違うので git に任せる
                    if dir.parent().is_none() || dot_git.join("commondir").exists() {
                        return None;
                    }
                    let root = dir.to_str()?.trim_end_matches('\\').replace('\\', "/");
                    let git_dir = PathBuf::from(format!("{root}/.git"));
                    return Some(Repo {
                        root: PathBuf::from(root),
                        common_dir: git_dir.clone(),
                        git_dir,
                    });
                }
                Ok(_) => return None,
                Err(_) => {}
            }
            if !dir.pop() {
                return None;
            }
        }
    }

    /// `git rev-parse` で場所を聞いて開く。
    pub fn open_with_git(path: impl AsRef<Path>) -> GitResult<Repo> {
        let path = path.as_ref();
        // 場所はここで 1 度だけ聞いて覚えておく（git の起動は 1 回ごとに時間がかかる）
        let args = [
            "rev-parse",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
        ];
        let out = run_in(path, args, None)?;
        let mut lines = out.stdout.lines().map(str::trim);
        let (0, Some(top), Some(git_dir), Some(common)) =
            (out.status, lines.next(), lines.next(), lines.next())
        else {
            return Err(GitError {
                command: describe(&args.map(std::ffi::OsString::from)),
                message: pick_message(&out),
            });
        };
        // --git-common-dir は実行した場所からの相対で返ることがある
        let common = Path::new(common);
        let common_dir = if common.is_absolute() {
            common.to_path_buf()
        } else {
            path.join(common)
        };
        Ok(Repo {
            root: PathBuf::from(top),
            git_dir: PathBuf::from(git_dir),
            common_dir,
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
        self.git_dir.clone()
    }

    /// ワークツリーの間で共有する `.git` フォルダ。
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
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
        let mut cmd = git_command();
        cmd.current_dir(&self.root).args(&args).stdin(Stdio::null());
        let out = cmd.output().map_err(|e| GitError {
            command: describe(&args),
            message: e.to_string(),
        })?;
        if !out.status.success() {
            return Err(GitError {
                command: describe(&args),
                message: remote::redact(String::from_utf8_lossy(&out.stderr).trim()),
            });
        }
        Ok(out.stdout)
    }

    /// 入出力をバイト列のまま扱って git を実行し、終了コードと標準出力を返す。
    /// 文字コードを変えずに、ファイルの中身を渡したり受け取ったりするとき用。
    pub(super) fn run_exact<I, S>(
        &self,
        args: I,
        input: Option<&[u8]>,
        allowed: &[i32],
    ) -> GitResult<Vec<u8>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
        let out = exec(&self.root, &args, input, &[])?;
        let status = out.status.code().unwrap_or(-1);
        if status == 0 || allowed.contains(&status) {
            return Ok(out.stdout);
        }
        Err(GitError {
            command: describe(&args),
            message: pick_message(&to_text(out)),
        })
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

/// 失敗を伝える文。git は URL をそのまま出すので、ログイン情報を隠す。
fn pick_message(out: &Output) -> String {
    let err = out.stderr.trim();
    if !err.is_empty() {
        return remote::redact(err);
    }
    let o = out.stdout.trim();
    if !o.is_empty() {
        return remote::redact(o);
    }
    format!("exit code {}", out.status)
}

fn describe(args: &[std::ffi::OsString]) -> String {
    let mut s = String::from("git");
    for a in args {
        s.push(' ');
        s.push_str(&remote::redact(&a.to_string_lossy()));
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
    exec(dir, &args, input.map(str::as_bytes), envs).map(to_text)
}

fn to_text(out: std::process::Output) -> Output {
    Output {
        status: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn exec(
    dir: &Path,
    args: &[OsString],
    input: Option<&[u8]>,
    envs: &[(&str, &str)],
) -> GitResult<std::process::Output> {
    let error = |e: std::io::Error| GitError {
        command: describe(args),
        message: e.to_string(),
    };
    let mut cmd = git_command();
    cmd.current_dir(dir)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .args(args)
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
    let mut child = cmd.spawn().map_err(error)?;
    if let Some(bytes) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(bytes);
    }
    child.wait_with_output().map_err(error)
}

/// git を起動するコマンド（コンソールの窓は出さない）。
fn git_command() -> Command {
    let mut cmd = Command::new("git");
    if cfg!(target_os = "macos") {
        static SEARCH_PATH: OnceLock<OsString> = OnceLock::new();
        cmd.env("PATH", SEARCH_PATH.get_or_init(tool_path));
    }
    hide_console(&mut cmd);
    cmd
}

/// Mac で git と、git が呼ぶもの（git-lfs・gh・フックなど）が入ることの多い場所。
const MAC_TOOL_DIRS: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"];

/// PATH に足りない [`MAC_TOOL_DIRS`] を先頭に足す。
///
/// Finder や Dock から開いたアプリの PATH は `/usr/bin:/bin:/usr/sbin:/sbin` だけで、Homebrew などで
/// 入れた git が見つからない。`/usr/bin/git` は開発ツールの導入を促すだけの仮のもののことがあるので、
/// その前に探す。もとから PATH にある場所の順番は変えない。
fn with_mac_tool_dirs(current: &OsStr, exists: impl Fn(&Path) -> bool) -> OsString {
    let current_dirs: Vec<PathBuf> = std::env::split_paths(current).collect();
    let missing = MAC_TOOL_DIRS
        .iter()
        .map(PathBuf::from)
        .filter(|dir| !current_dirs.contains(dir) && exists(dir));
    let dirs: Vec<PathBuf> = missing.chain(current_dirs.iter().cloned()).collect();
    std::env::join_paths(dirs).unwrap_or_else(|_| current.to_os_string())
}

/// git とほかの道具（gh）を探す PATH。
pub(crate) fn tool_path() -> OsString {
    let current = std::env::var_os("PATH").unwrap_or_default();
    if cfg!(target_os = "macos") {
        with_mac_tool_dirs(&current, |dir| dir.is_dir())
    } else {
        current
    }
}

/// git をコンソールなしで起動する。
///
/// `CREATE_NO_WINDOW` だと見えないコンソールを毎回作るため、1 回あたり 25 ms ほど余計にかかる。
/// 入出力はパイプでつなぐのでコンソールは要らない。git がさらに起動するもの（ssh・フック）にも
/// 窓は出ない（コンソールのない親から起動されると、git が窓を出さないように起動する）。
#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    cmd.creation_flags(DETACHED_PROCESS);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}

/// インストールされている git のバージョン（例: (2, 45, 1)）。
pub fn version() -> Option<(u32, u32, u32)> {
    let out = run_in(Path::new("."), ["--version"], None).ok()?;
    parse::parse_version(&out.stdout)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    fn dirs(current: &[&str], existing: &[&str]) -> Vec<PathBuf> {
        let path = std::env::join_paths(current).unwrap();
        let out = super::with_mac_tool_dirs(&path, |d| existing.iter().any(|e| d == *e));
        std::env::split_paths(&out).collect()
    }

    #[test]
    fn mac_tool_dirs_are_searched_first_when_missing() {
        let want = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
        // Finder から開いたとき。無い場所は足さない
        assert_eq!(
            dirs(&["/usr/bin", "/bin"], &["/opt/homebrew/bin"]),
            want(&["/opt/homebrew/bin", "/usr/bin", "/bin"])
        );
        // ターミナルから開いたとき。もとの順番のまま
        let shell = ["/usr/bin", "/opt/homebrew/bin"];
        assert_eq!(dirs(&shell, &["/opt/homebrew/bin"]), want(&shell));
    }
}
