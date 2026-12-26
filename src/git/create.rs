//! リポジトリをクローンする・新しく作る。
//!
//! すでにあるフォルダは上書きも削除もしない。中止や失敗のときに片づけるのは、ここで作ったものだけ。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::watched::{Ended, Watch, progress, run_watched};
use super::{GitError, GitResult, run_in};

/// クローンに要るもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneRequest {
    pub url: String,
    /// 置き場所（すでにあるフォルダ）
    pub parent: PathBuf,
    /// 中に作るフォルダの名前
    pub name: String,
    pub submodules: bool,
}

impl CloneRequest {
    pub fn target(&self) -> PathBuf {
        self.parent.join(&self.name)
    }
}

/// いま何をしているところか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Connecting,
    /// 相手が送るものを準備している
    Preparing,
    Receiving,
    Resolving,
    /// ファイルを書き出している
    Writing,
    Submodules,
}

/// クローンの進み具合。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Progress {
    pub stage: Stage,
    /// この段階の割合
    pub percent: Option<u8>,
    /// 済んだ数と全部の数
    pub count: Option<(u64, u64)>,
    /// 受け取った量と速さ（git の書いたまま。例: `1.20 MiB`、`600.00 KiB/s`）
    pub received: Option<(String, Option<String>)>,
}

impl Progress {
    /// git の 1 行を読む。進み具合でなければ None。
    fn read(line: &str) -> Option<Progress> {
        let (stage, percent) = progress(line)?;
        let stage = match stage {
            "Counting objects" | "Compressing objects" => Stage::Preparing,
            "Receiving objects" => Stage::Receiving,
            "Resolving deltas" => Stage::Resolving,
            "Updating files" | "Checking out files" | "Filtering content" => Stage::Writing,
            _ => return None,
        };
        let inside = |s: &str| {
            let (_, rest) = s.split_once('(')?;
            let (n, rest) = rest.split_once('/')?;
            let (all, rest) = rest.split_once(')')?;
            Some(((n.parse().ok()?, all.parse().ok()?), rest.to_string()))
        };
        let (count, rest) = inside(line).unzip();
        let received = rest
            .as_deref()
            .and_then(|r| r.strip_prefix(", "))
            .map(|r| r.trim_end_matches(", done."))
            .filter(|r| r.contains('B') || r.contains("byte"))
            .map(|r| match r.split_once(" | ") {
                Some((size, speed)) => (size.to_string(), Some(speed.to_string())),
                None => (r.to_string(), None),
            });
        Some(Progress {
            stage,
            percent: Some(percent),
            count,
            received,
        })
    }
}

/// クローンの終わり方（失敗は `CloneError`）。
#[derive(Debug, Clone)]
pub enum Cloned {
    Done(PathBuf),
    /// 履歴は受け取れたが、ファイルの書き出しやサブモジュールでつまずいた。
    /// 受け取った分を捨てずに、開いて直せるようにする
    Partial(PathBuf, GitError),
    Cancelled {
        /// 片づけられずに残ったフォルダ
        left: Option<PathBuf>,
    },
}

#[derive(Debug, Clone)]
pub struct CloneError {
    pub error: GitError,
    /// 片づけられずに残ったフォルダ
    pub left: Option<PathBuf>,
}

/// クローンする。終わるまで戻らないので、裏のスレッドで呼ぶ。
pub fn clone(
    request: &CloneRequest,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(Progress),
) -> Result<Cloned, CloneError> {
    let target = request.target();
    // 先に自分でフォルダを作る。すでにあれば失敗するので、人のフォルダには書き込まないし、
    // 片づけるときも、自分で作ったものだと分かる
    if let Err(e) = std::fs::create_dir(&target) {
        let message = match e.kind() {
            ErrorKind::AlreadyExists => "同じ名前のフォルダがすでにあります".into(),
            _ => e.to_string(),
        };
        return Err(CloneError {
            error: GitError {
                command: format!("mkdir {}", target.display()),
                message,
            },
            left: None,
        });
    }
    let path = target.to_string_lossy().into_owned();
    let run = |dir: &Path, args: &[&str], on_line: &mut dyn FnMut(&str)| {
        run_watched(
            dir,
            args,
            Watch {
                envs: &[],
                cancel,
                limit: None,
                on_line,
            },
        )
    };
    let cancelled = || {
        let left = remove_created(&target).err().map(|_| target.clone());
        Ok(Cloned::Cancelled { left })
    };

    let args = ["clone", "--progress", "--", &request.url, &path];
    match run(&request.parent, &args, &mut |line| {
        if let Some(p) = Progress::read(line) {
            on_progress(p);
        }
    }) {
        Ok(Ended::Done) => {}
        Ok(_) => return cancelled(),
        Err(_) if cancel.load(Ordering::Relaxed) => return cancelled(),
        Err(error) if has_history(&target) => return Ok(Cloned::Partial(target, error)),
        Err(error) => {
            let left = remove_created(&target).err().map(|_| target.clone());
            return Err(CloneError { error, left });
        }
    }
    if request.submodules {
        let stage = Progress {
            stage: Stage::Submodules,
            ..Progress::default()
        };
        on_progress(stage.clone());
        let args = ["submodule", "update", "--init", "--recursive", "--progress"];
        match run(&target, &args, &mut |line| {
            if let Some(p) = Progress::read(line) {
                on_progress(Progress {
                    percent: p.percent,
                    ..stage.clone()
                });
            }
        }) {
            Ok(Ended::Done) => {}
            Ok(_) => return cancelled(),
            Err(_) if cancel.load(Ordering::Relaxed) => return cancelled(),
            Err(error) => return Ok(Cloned::Partial(target, error)),
        }
    }
    Ok(Cloned::Done(target))
}

/// 履歴を受け取り終えているか。git は受け取りに失敗すると、作った `.git` を自分で消す。
fn has_history(target: &Path) -> bool {
    target.join(".git").is_dir()
        && run_in(
            target,
            ["rev-parse", "--verify", "-q", "HEAD^{commit}"],
            None,
        )
        .is_ok_and(|out| out.status == 0)
}

/// 自分で作ったフォルダを片づける。リンクの先は消さない（`remove_dir_all` はたどらない）。
/// 止めたばかりの git やウイルス対策がファイルをつかんでいることがあるので、少し待ってやり直す。
pub(super) fn remove_created(target: &Path) -> std::io::Result<()> {
    let mut result = Ok(());
    for wait in [0, 100, 300, 600, 1000, 2000] {
        std::thread::sleep(Duration::from_millis(wait));
        result = std::fs::remove_dir_all(target);
        match &result {
            Ok(()) => return result,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(_) => {}
        }
    }
    result
}

/// 新しいリポジトリを作る。中にファイルがあってもよく、ファイルには触らない。
pub fn init(dir: &Path, branch: &str) -> GitResult<()> {
    let command = format!("git init {}", dir.display());
    let fail = |message: String| GitError {
        command: command.clone(),
        message,
    };
    let created = match std::fs::create_dir(dir) {
        Ok(()) => true,
        Err(e) if e.kind() == ErrorKind::AlreadyExists && dir.is_dir() => false,
        Err(e) => return Err(fail(e.to_string())),
    };
    let dot_git = dir.join(".git");
    if dot_git.symlink_metadata().is_ok() {
        return Err(fail("このフォルダは、すでにリポジトリです".into()));
    }
    let first = format!("--initial-branch={branch}");
    let path = dir.to_string_lossy();
    let result = run_in(dir, ["init", "-q", &first, "--", &path], None).and_then(|out| {
        if out.status == 0 {
            Ok(())
        } else {
            Err(fail(super::pick_message(&out)))
        }
    });
    if result.is_err() {
        // ここまで `.git` はなかったので、あるなら今できたもの
        if dot_git.symlink_metadata().is_ok() {
            let _ = remove_created(&dot_git);
        }
        if created {
            // 空のときだけ消える
            let _ = std::fs::remove_dir(dir);
        }
    }
    result
}

/// `dir` を含むリポジトリ（あれば、その最上位）。
fn enclosing_repo(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .skip(1)
        .find(|p| p.join(".git").symlink_metadata().is_ok())
        .map(Path::to_path_buf)
}

/// 新しいリポジトリを作ろうとしている場所に、何があるか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// まだない。フォルダから作る
    New {
        inside: Option<PathBuf>,
    },
    /// フォルダがあり、中にファイルがある（なければ 0）
    Folder {
        files: usize,
        inside: Option<PathBuf>,
    },
    NoParent,
    File,
    Repository,
}

/// `dir` に何があるかを調べる。ファイルは `max` まで数える。
pub fn look_at(dir: &Path, max: usize) -> Place {
    // 別のリポジトリの中なら、その最上位
    let inside = enclosing_repo(dir);
    if dir.join(".git").symlink_metadata().is_ok() {
        Place::Repository
    } else if dir.is_dir() {
        let files = if max == 0 { 0 } else { count_files(dir, max) };
        Place::Folder { files, inside }
    } else if dir.symlink_metadata().is_ok() {
        Place::File
    } else if !dir.parent().is_some_and(Path::is_dir) {
        Place::NoParent
    } else {
        Place::New { inside }
    }
}

/// フォルダの中のファイルの数。`max` まで数えたらやめる。リンクの先は数えない。
fn count_files(dir: &Path, max: usize) -> usize {
    let mut n = 0;
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(d).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(t) if t.is_dir() => dirs.push(entry.path()),
                Ok(_) => n += 1,
                Err(_) => {}
            }
            if n >= max {
                return n;
            }
        }
    }
    n
}

/// URL から、フォルダの名前の候補を作る。使えない文字は `-` にする。
pub fn folder_name(url: &str) -> String {
    let url = url.trim();
    let url = match url.split_once("://") {
        // `https://host` だけのときは、まだ名前がない
        Some((_, rest)) => match rest.split_once('/') {
            Some((_, path)) => path.split(['?', '#']).next().unwrap_or_default(),
            None => return String::new(),
        },
        None => url,
    };
    let mut path = url.trim_end_matches(['/', '\\']);
    for suffix in ["/.git", "\\.git", ".git", ".bundle"] {
        if let Some(p) = path.strip_suffix(suffix) {
            path = p.trim_end_matches(['/', '\\']);
            break;
        }
    }
    let name = path.rsplit(['/', '\\', ':']).next().unwrap_or_default();
    let name: String = name
        .chars()
        .map(|c| if is_bad_in_name(c) { '-' } else { c })
        .collect();
    name.trim().trim_end_matches('.').to_string()
}

fn is_bad_in_name(c: char) -> bool {
    c.is_control() || r#"\/:*?"<>|"#.contains(c)
}

/// フォルダの名前に使えるか。Windows で作れない名前は、どの OS でも断る。
pub fn is_folder_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    !name.is_empty()
        && !name.contains(is_bad_in_name)
        && !name.ends_with(['.', ' '])
        && !name.starts_with(' ')
        && !name.eq_ignore_ascii_case(".git")
        && !device
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_come_from_urls() {
        for (url, want) in [
            (
                "https://git.example.com/aosora/yoyaku-site.git",
                "yoyaku-site",
            ),
            ("https://git.example.com/aosora/yoyaku-site/", "yoyaku-site"),
            ("https://me:pw@git.example.com/a/b?x=1", "b"),
            ("git@example.com:a/予約 サイト.git", "予約 サイト"),
            ("git@example.com:b.git", "b"),
            (r"D:\work\元の場所\.git", "元の場所"),
            ("file:///C:/work/a.git/", "a"),
            ("ssh://git@example.com:22/a/b.git", "b"),
            ("https://example.com", ""),
            ("https://example.com/", ""),
            ("https://example.com/a/b%3Fc|d", "b%3Fc-d"),
            ("-x", "-x"),
            ("", ""),
        ] {
            assert_eq!(folder_name(url), want, "{url}");
        }
    }

    #[test]
    fn bad_folder_names_are_refused() {
        for good in [
            "yoyaku-site",
            "予約 サイト",
            "-x",
            ".config",
            "console",
            "com10",
        ] {
            assert!(is_folder_name(good), "{good}");
        }
        for bad in [
            "", ".", "..", "a/b", r"a\b", "a:b", "a.", "a ", " a", ".git", ".GIT", "nul",
            "CON.txt", "com1", "a\nb",
        ] {
            assert!(!is_folder_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn progress_is_read() {
        let p = Progress::read("Receiving objects:  62% (1846/2977), 18.40 MiB | 3.10 MiB/s");
        let p = p.unwrap();
        assert_eq!((p.stage, p.percent), (Stage::Receiving, Some(62)));
        assert_eq!(p.count, Some((1846, 2977)));
        let received = ("18.40 MiB".to_string(), Some("3.10 MiB/s".to_string()));
        assert_eq!(p.received, Some(received));
        let p = Progress::read("remote: Counting objects: 100% (9/9), done.").unwrap();
        assert_eq!((p.stage, p.received), (Stage::Preparing, None));
        assert_eq!(Progress::read("fatal: 50% broken"), None);
    }
}
