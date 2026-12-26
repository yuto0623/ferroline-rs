//! worktree（同じリポジトリの別のブランチを、別のフォルダで開く仕組み）の一覧・作成・削除。
//!
//! `git worktree remove` は、変更のあるファイルと追加していないファイルでは止まるが、無視している
//! ファイル（`.env` など）と、どのブランチにもないコミットは黙って消す。消す前にここで全部を
//! 数え、残っているものがあれば止めて、何があるかを返す。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::create::remove_created;
use super::watched::{Ended, Watch, run_until, run_watched};
use super::{GitError, GitResult, Repo};

/// 1 つの作業フォルダ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: String,
    /// 開いているブランチ。なければ、コミットを直に開いている
    pub branch: Option<String>,
    /// もとの作業フォルダ（`.git` があるところ）。消せない
    pub main: bool,
    /// ファイルを持たないリポジトリ
    pub bare: bool,
    /// 消されないように鍵がかかっている。理由は空のことがある
    pub locked: Option<String>,
    /// フォルダが見つからない（消した、移した、外したドライブにある）
    pub missing: bool,
}

impl Worktree {
    /// 画面に出す名前（フォルダの名前）。
    pub fn name(&self) -> String {
        match self.path.file_name() {
            Some(n) => n.to_string_lossy().into_owned(),
            None => self.path.display().to_string(),
        }
    }
}

/// worktree を消せない理由。どれも、何も変えずに止まっている。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stays {
    Main,
    /// 今開いているところ
    Here,
    Locked(String),
    /// 同じ場所に、別のものがある
    Replaced,
    /// マージ・リベース・整理・不具合探しなどの途中
    Busy,
    /// コミットしていない変更か、追加していないファイルがある
    Changed(Vec<String>),
    /// どのブランチにもないコミットの上にいる
    Commits(usize),
    /// 中でサブモジュールを使っている。サブモジュールの履歴も一緒に消えてしまう
    Submodules(Vec<String>),
}

/// 消す前に分かったこと。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub worktree: Worktree,
    pub stays: Option<Stays>,
    /// 一緒に消える、無視しているファイルとフォルダ
    pub ignored: Vec<String>,
    /// まだ取得していないサブモジュールがあり、`--force` を付けないと git が断る
    empty_submodules: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removed {
    Done,
    /// 登録は外れたが、使っている最中のファイルがあって、フォルダが残った
    Left(PathBuf),
    /// 見せたあとに中身が変わった。何も消していない
    Changed(Box<Removal>),
}

#[derive(Debug, Clone)]
pub enum Added {
    Done,
    /// できたが、フックなどが失敗した
    Trouble(GitError),
}

/// 同じ場所を指しているか。Windows では大文字小文字と区切りの違いを気にしない。
pub fn same_path(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| {
        let p = p.to_string_lossy();
        if cfg!(windows) {
            let p = p.replace('\\', "/").to_lowercase();
            p.trim_end_matches('/').to_string()
        } else {
            p.trim_end_matches('/').to_string()
        }
    };
    plain(a) == plain(b)
}

/// `git worktree list --porcelain` を読む。1 つ目がもとの作業フォルダ。
fn parse(out: &str, end: char) -> Vec<Worktree> {
    let mut all: Vec<Worktree> = Vec::new();
    for line in out.split(end) {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            all.push(Worktree {
                // git は「/」区切りで返すので、その OS の書き方にそろえる
                path: Path::new(value).components().collect(),
                head: String::new(),
                branch: None,
                main: all.is_empty(),
                bare: false,
                locked: None,
                missing: false,
            });
            continue;
        }
        let Some(w) = all.last_mut() else { continue };
        match key {
            "HEAD" => w.head = value.to_string(),
            "branch" => {
                let name = value.strip_prefix("refs/heads/").unwrap_or(value);
                w.branch = Some(name.to_string());
            }
            "bare" => w.bare = true,
            "locked" => w.locked = Some(value.to_string()),
            _ => {}
        }
    }
    all
}

/// `dir` の作業フォルダに、コミットしていない変更か、追加していないファイルがあるか。
/// やめたら None。
pub fn has_changes(dir: &Path, cancel: &AtomicBool) -> GitResult<Option<bool>> {
    let args = ["status", "--porcelain=v1", "-z", "--untracked-files=normal"];
    Ok(run_until(dir, &args, cancel)?.map(|out| !out.is_empty()))
}

/// `path` が `dir` と同じか、その中にあるか。
fn inside(path: &Path, dir: &Path) -> bool {
    path.ancestors().any(|p| same_path(p, dir))
}

impl Repo {
    /// 別のフォルダでも開いているか。git は起動しない。
    fn has_worktrees(&self) -> bool {
        let dir = std::fs::read_dir(self.common_dir().join("worktrees"));
        dir.is_ok_and(|mut d| d.next().is_some())
    }

    /// 作業フォルダの一覧。1 つしかなければ空で、git も起動しない。
    pub fn worktrees(&self) -> GitResult<Vec<Worktree>> {
        if !self.has_worktrees() {
            return Ok(Vec::new());
        }
        let out = self.run_raw(["worktree", "list", "--porcelain", "-z"])?;
        let mut all = if out.status == 0 {
            parse(&out.stdout, '\0')
        } else {
            // `-z` は git 2.36 から
            parse(&self.run(["worktree", "list", "--porcelain"])?, '\n')
        };
        for w in &mut all {
            w.missing = !w.bare && w.path.symlink_metadata().is_err();
        }
        if all.len() < 2 {
            all.clear();
        }
        Ok(all)
    }

    fn worktree_at(&self, path: &Path) -> GitResult<Worktree> {
        let mut all = self.worktrees()?.into_iter();
        all.find(|w| same_path(&w.path, path))
            .ok_or_else(|| GitError {
                command: "git worktree list".into(),
                message: crate::text::WORKTREE_GONE.into(),
            })
    }

    /// `path` にファイルを作ると、このリポジトリの「追加していないファイル」として出るか。
    pub fn shows_inside(&self, path: &Path) -> bool {
        let parent = path.parent().map(real).unwrap_or_default();
        if !inside(&parent, &real(self.root())) {
            return false;
        }
        if inside(&parent, &real(&self.git_dir())) {
            return true;
        }
        let at = format!("{}/", path.to_string_lossy());
        let out = self.run_raw(["check-ignore", "-q", "--", &at]);
        out.is_ok_and(|o| o.status != 0)
    }

    // ---- 作る ----

    /// `branch` を、新しいフォルダ `path` で開く。やめたら None（作りかけは片づける）。
    pub fn add_worktree(
        &self,
        path: &Path,
        branch: &str,
        cancel: &AtomicBool,
    ) -> GitResult<Option<Added>> {
        // 先に自分でフォルダを作る。すでにあれば失敗するので、人のフォルダには書き込まないし、
        // 片づけるときも、自分で作ったものだと分かる
        std::fs::create_dir(path).map_err(|e| GitError {
            command: format!("mkdir {}", path.display()),
            message: match e.kind() {
                ErrorKind::AlreadyExists => crate::text::FOLDER_EXISTS.into(),
                _ => e.to_string(),
            },
        })?;
        let shown = path.to_string_lossy();
        let args = ["worktree", "add", "--", &shown, branch];
        let ended = run_watched(
            self.root(),
            &args,
            Watch {
                envs: &[],
                cancel,
                limit: None,
                on_line: &mut |_| {},
            },
        );
        match ended {
            Ok(Ended::Done) => Ok(Some(Added::Done)),
            Err(e) if !cancel.load(Ordering::Relaxed) => {
                if self.worktree_is_ready(path) {
                    return Ok(Some(Added::Trouble(e)));
                }
                self.drop_half_made(path)?;
                Err(e)
            }
            Ok(_) | Err(_) => {
                self.drop_half_made(path)?;
                Ok(None)
            }
        }
    }

    /// 作り終えているか。作っている間は、git が `initializing` という理由で鍵をかけている。
    fn worktree_is_ready(&self, path: &Path) -> bool {
        self.admin_dir(path).is_some_and(|d| {
            !d.join("locked").exists() && d.join("index").exists() && path.join(".git").is_file()
        })
    }

    /// `path` の worktree のために git が `.git/worktrees` に置いたフォルダ。
    fn admin_dir(&self, path: &Path) -> Option<PathBuf> {
        let dirs = std::fs::read_dir(self.common_dir().join("worktrees")).ok()?;
        let dot_git = path.join(".git");
        let real = std::fs::canonicalize(path).ok();
        let real = real.map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\")));
        let real = real.map(|p| p.join(".git"));
        dirs.flatten().map(|d| d.path()).find(|d| {
            let Ok(at) = std::fs::read_to_string(d.join("gitdir")) else {
                return false;
            };
            let at = Path::new(at.trim());
            same_path(at, &dot_git) || real.as_ref().is_some_and(|r| same_path(at, r))
        })
    }

    /// 作りかけの worktree を、登録もフォルダも消す。
    fn drop_half_made(&self, path: &Path) -> GitResult<()> {
        let error = |e: std::io::Error| GitError {
            command: format!("rmdir {}", path.display()),
            message: format!("{}\n{e}", crate::text::HALF_MADE_LEFT),
        };
        // フォルダを消すと本当の場所を調べられなくなるので、先に探しておく
        let admin = self.admin_dir(path);
        remove_created(path).map_err(error)?;
        match admin {
            Some(dir) => remove_created(&dir).map_err(error),
            None => Ok(()),
        }
    }

    // ---- 消す ----

    /// 消してよいかを調べる。何も変えない。やめたら None。
    pub fn worktree_removal(&self, path: &Path, cancel: &AtomicBool) -> GitResult<Option<Removal>> {
        let mut r = Removal {
            worktree: self.worktree_at(path)?,
            stays: None,
            ignored: Vec::new(),
            empty_submodules: false,
        };
        let w = &r.worktree;
        r.stays = if w.main {
            Some(Stays::Main)
        } else if same_path(&w.path, self.root()) {
            Some(Stays::Here)
        } else {
            w.locked.clone().map(Stays::Locked)
        };
        if r.stays.is_some() {
            return Ok(Some(r));
        }
        if !w.missing {
            let there = match Repo::open_with_git(&w.path) {
                Ok(there)
                    if same_path(there.root(), &w.path)
                        && same_path(&real(there.common_dir()), &real(self.common_dir())) =>
                {
                    there
                }
                _ => {
                    r.stays = Some(Stays::Replaced);
                    return Ok(Some(r));
                }
            };
            if there.is_bisecting() || there.nothing_else_running()?.is_err() {
                r.stays = Some(Stays::Busy);
                return Ok(Some(r));
            }
            let Some((mut changed, ignored)) = there.leftovers(cancel)? else {
                return Ok(None);
            };
            changed.extend(there.hidden_changes()?);
            r.ignored = ignored;
            let (used, empty) = there.inner_submodules(&mut changed)?;
            r.empty_submodules = empty;
            if !changed.is_empty() {
                r.stays = Some(Stays::Changed(changed));
                return Ok(Some(r));
            }
            if !used.is_empty() {
                r.stays = Some(Stays::Submodules(used));
                return Ok(Some(r));
            }
        }
        if r.worktree.branch.is_none() {
            let head = r.worktree.head.as_str();
            let args = [
                "rev-list",
                "--count",
                head,
                "--not",
                "--branches",
                "--tags",
                "--remotes",
                "--",
            ];
            let Some(count) = self.run_until(&args, cancel)? else {
                return Ok(None);
            };
            match count.trim().parse() {
                Ok(0) => {}
                Ok(n) => r.stays = Some(Stays::Commits(n)),
                Err(_) => r.stays = Some(Stays::Commits(1)),
            }
        }
        Ok(Some(r))
    }

    /// worktree を消す。`agreed` は、消えてよいと確かめた、無視しているファイル。
    /// 消し始めてからは途中でやめられない（やめると、フォルダが半端に残る）。
    pub fn remove_worktree(
        &self,
        path: &Path,
        agreed: &[String],
        cancel: &AtomicBool,
    ) -> GitResult<Option<Removed>> {
        // 見せてから押すまでに、中で何か増えているかもしれない
        let Some(now) = self.worktree_removal(path, cancel)? else {
            return Ok(None);
        };
        if now.stays.is_some() || now.ignored.iter().any(|p| !agreed.contains(p)) {
            return Ok(Some(Removed::Changed(Box::new(now))));
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let at = now.worktree.path;
        let shown = at.to_string_lossy();
        let mut args = vec!["worktree", "remove"];
        if now.empty_submodules {
            args.push("--force");
        }
        args.extend(["--", &shown]);
        match self.run(&args) {
            Ok(_) => Ok(Some(Removed::Done)),
            Err(e) => {
                let still = self.worktrees()?.iter().any(|w| same_path(&w.path, &at));
                if !still && at.exists() {
                    return Ok(Some(Removed::Left(at)));
                }
                Err(e)
            }
        }
    }

    /// コミットしていないもの（変更と、追加していないファイル）と、無視しているもの。
    /// 中身が全部そうなら、フォルダでまとめる。
    fn leftovers(&self, cancel: &AtomicBool) -> GitResult<Option<(Vec<String>, Vec<String>)>> {
        let args = [
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=normal",
            "--ignored=matching",
            "--ignore-submodules=none",
        ];
        let Some(out) = self.run_until(&args, cancel)? else {
            return Ok(None);
        };
        let (mut changed, mut ignored) = (Vec::new(), Vec::new());
        for e in out.split('\0') {
            let (Some(kind), Some(path)) = (e.get(..2), e.get(3..)) else {
                continue;
            };
            let to = if kind == "!!" {
                &mut ignored
            } else {
                &mut changed
            };
            to.push(path.to_string());
        }
        Ok(Some((changed, ignored)))
    }

    /// 「変更を見ない」印（skip-worktree・assume-unchanged）が付いていて、`git status` に出ない変更。
    fn hidden_changes(&self) -> GitResult<Vec<String>> {
        let out = self.run(["ls-files", "-v", "-z"])?;
        let hidden: Vec<&str> = out
            .split('\0')
            .filter_map(|l| l.split_once(' '))
            .filter(|(flag, _)| *flag == "S" || flag.chars().all(|c| c.is_ascii_lowercase()))
            .map(|(_, path)| path)
            // 一部だけ書き出す設定では、書き出していないものにも印が付く
            .filter(|p| self.root().join(p).symlink_metadata().is_ok())
            .collect();
        if hidden.is_empty() {
            return Ok(Vec::new());
        }
        let staged = self.run(["ls-files", "-s", "-z"])?;
        let staged: std::collections::HashMap<&str, &str> = staged
            .split('\0')
            .filter_map(|l| {
                let (meta, path) = l.split_once('\t')?;
                Some((path, meta.split(' ').nth(1)?))
            })
            .collect();
        let mut input = String::new();
        for p in &hidden {
            input += &format!("{p}\n");
        }
        let now = self.run_with_input(["hash-object", "--stdin-paths"], Some(&input))?;
        let changed = hidden.iter().zip(now.lines());
        Ok(changed
            .filter(|(p, now)| staged.get(*p) != Some(now))
            .map(|(p, _)| p.to_string())
            .collect())
    }

    /// 中で取得して使っているサブモジュールと、取得していないものがあるか。
    /// 取得していないはずのフォルダにファイルがあれば、`changed` に足す。
    fn inner_submodules(&self, changed: &mut Vec<String>) -> GitResult<(Vec<String>, bool)> {
        let modules = self.git_dir().join("modules");
        let kept = std::fs::read_dir(modules).is_ok_and(|mut d| d.next().is_some());
        if !kept && !self.root().join(".gitmodules").exists() {
            return Ok((Vec::new(), false));
        }
        let (mut used, mut empty) = (Vec::new(), false);
        for link in self.gitlinks()? {
            let dir = self.root().join(&link.path);
            if dir.join(".git").symlink_metadata().is_ok() {
                used.push(link.path);
                continue;
            }
            empty = true;
            if std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some())
                && !changed.contains(&link.path)
            {
                changed.push(link.path);
            }
        }
        if kept && used.is_empty() {
            used.push(".git/modules".into());
        }
        Ok((used, empty))
    }
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_worktrees() {
        let out = "worktree C:/w/a|HEAD 11|branch refs/heads/main||worktree C:/w/b c|HEAD 22|\
                   detached|locked usb\n2|prunable x||worktree C:/w/d|HEAD 33|branch refs/heads/f/g|locked||";
        let all = parse(out, '|');
        assert_eq!(all.len(), 3);
        assert!(all[0].main && !all[1].main);
        assert_eq!(all[0].branch.as_deref(), Some("main"));
        assert_eq!(
            (all[1].name().as_str(), all[1].branch.as_ref()),
            ("b c", None)
        );
        assert_eq!(all[1].locked.as_deref(), Some("usb\n2"));
        assert_eq!(all[2].branch.as_deref(), Some("f/g"));
        assert_eq!(all[2].locked.as_deref(), Some(""));
    }

    #[test]
    #[cfg(windows)]
    fn places_are_compared_loosely() {
        assert!(same_path(Path::new("C:/Work/A"), Path::new(r"c:\work\a\")));
        assert!(!same_path(Path::new("C:/work/a"), Path::new("C:/work/ab")));
    }
}
