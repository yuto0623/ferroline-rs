//! リポジトリのフォルダを監視し、変更があったことを知らせる。
//!
//! `.git` の中の変更（ブランチの移動など）は「全体の再読み込み」、作業ツリーの変更は
//! 「状態（git status）だけの再読み込み」として区別する。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use notify::{EventKind, RecursiveMode, Watcher};

#[derive(Default)]
pub struct Flags {
    refs: AtomicBool,
    worktree: AtomicBool,
}

/// 監視中のあいだ保持しておく。drop すると監視を止める。
pub struct RepoWatcher {
    _watcher: notify::RecommendedWatcher,
    flags: Arc<Flags>,
}

/// たまった変更の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes {
    pub refs: bool,
    pub worktree: bool,
}

impl RepoWatcher {
    /// `common_dir` は、worktree の間で共有する `.git`（ふつうは `git_dir` と同じ）。
    pub fn new(root: &Path, git_dir: &Path, common_dir: &Path) -> notify::Result<RepoWatcher> {
        let flags = Arc::new(Flags::default());
        let f = flags.clone();
        let root_c = root.to_path_buf();
        let git_c = git_dir.to_path_buf();
        let common_c = common_dir.to_path_buf();
        let mut watcher =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                let Ok(event) = res else { return };
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                for p in &event.paths {
                    match classify(p, &root_c, &git_c, &common_c) {
                        Some(Kind::Refs) => f.refs.store(true, Ordering::Relaxed),
                        Some(Kind::Worktree) => f.worktree.store(true, Ordering::Relaxed),
                        None => {}
                    }
                }
            })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        // ワークツリーなどで .git が作業フォルダの外にある場合
        let outside = |dir: &Path| !dir.starts_with(root);
        if outside(git_dir) {
            watcher.watch(git_dir, RecursiveMode::Recursive)?;
        }
        // ブランチは共有しているので、ほかの作業フォルダでのコミットなども見る
        if outside(common_dir) && !git_dir.starts_with(root) && common_dir != git_dir {
            for (dir, mode) in [
                (common_dir.to_path_buf(), RecursiveMode::NonRecursive),
                (common_dir.join("refs"), RecursiveMode::Recursive),
                (common_dir.join("worktrees"), RecursiveMode::NonRecursive),
            ] {
                // なくても、見張れる分だけで動く
                let _ = watcher.watch(&dir, mode);
            }
        }
        Ok(RepoWatcher {
            _watcher: watcher,
            flags,
        })
    }

    /// たまった変更を取り出して、フラグを戻す。
    pub fn take(&self) -> Changes {
        Changes {
            refs: self.flags.refs.swap(false, Ordering::Relaxed),
            worktree: self.flags.worktree.swap(false, Ordering::Relaxed),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Refs,
    Worktree,
}

fn classify(path: &Path, root: &Path, git_dir: &Path, common_dir: &Path) -> Option<Kind> {
    let in_git = path.strip_prefix(git_dir);
    let own = in_git.is_ok();
    if let Ok(rel) = in_git.or_else(|_| path.strip_prefix(common_dir)) {
        let rel: PathBuf = rel.to_path_buf();
        let first = rel
            .components()
            .next()?
            .as_os_str()
            .to_string_lossy()
            .to_string();
        let name = path.file_name()?.to_string_lossy();
        if name.ends_with(".lock") {
            return None;
        }
        // ferroline が元に戻すために書くもの
        if first == "ferroline"
            || rel.starts_with("refs/ferroline")
            || rel.starts_with("refs/worktree/ferroline")
        {
            return None;
        }
        // ほかの作業フォルダやサブモジュールの、ステージや中身の追加では表示は変わらない
        if matches!(first.as_str(), "worktrees" | "modules") {
            let inner = rel.components().any(|c| {
                let c = c.as_os_str();
                ["objects", "logs", "ferroline", "index"]
                    .iter()
                    .any(|n| c == *n)
            });
            return (!inner).then_some(Kind::Refs);
        }
        return match first.as_str() {
            // 中身のオブジェクトの追加だけでは表示は変わらない
            "objects" | "logs" | "hooks" | "lfs" | "fsmonitor--daemon" => None,
            // 共有している `.git` の index は、メインの作業フォルダのもの
            "index" => own.then_some(Kind::Worktree),
            _ => Some(Kind::Refs),
        };
    }
    if path.strip_prefix(root).is_ok() {
        return Some(Kind::Worktree);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        let root = Path::new("/r");
        let git = Path::new("/r/.git");
        assert_eq!(
            classify(Path::new("/r/.git/refs/heads/main"), root, git, git),
            Some(Kind::Refs)
        );
        assert_eq!(
            classify(Path::new("/r/.git/HEAD"), root, git, git),
            Some(Kind::Refs)
        );
        assert_eq!(
            classify(Path::new("/r/.git/objects/ab/cd"), root, git, git),
            None
        );
        assert_eq!(
            classify(Path::new("/r/.git/index.lock"), root, git, git),
            None
        );
        for own in ["ferroline/undo.json", "refs/ferroline/undo/1/0"] {
            assert_eq!(classify(&git.join(own), root, git, git), None);
        }
        assert_eq!(
            classify(Path::new("/r/.git/index"), root, git, git),
            Some(Kind::Worktree)
        );
        assert_eq!(
            classify(Path::new("/r/src/a.rs"), root, git, git),
            Some(Kind::Worktree)
        );
        assert_eq!(classify(Path::new("/other/x"), root, git, git), None);
        // ほかの作業フォルダでは、ブランチの切り替えだけを見る
        for (path, want) in [
            ("worktrees/b/HEAD", Some(Kind::Refs)),
            ("worktrees/b/index", None),
            ("worktrees/b/logs/HEAD", None),
            ("modules/ui/objects/ab/cd", None),
            ("modules/ui/HEAD", Some(Kind::Refs)),
        ] {
            assert_eq!(classify(&git.join(path), root, git, git), want, "{path}");
        }
        // worktree のタブから見た、共有している `.git`
        let (root, own) = (Path::new("/w"), git.join("worktrees/w"));
        let at = |p: &str| classify(&git.join(p), root, &own, git);
        assert_eq!(at("refs/heads/main"), Some(Kind::Refs));
        assert_eq!(at("worktrees/w/index"), Some(Kind::Worktree));
        assert_eq!(at("index"), None);
    }
}
