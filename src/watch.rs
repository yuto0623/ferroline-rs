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
    pub fn new(root: &Path, git_dir: &Path) -> notify::Result<RepoWatcher> {
        let flags = Arc::new(Flags::default());
        let f = flags.clone();
        let root_c = root.to_path_buf();
        let git_c = git_dir.to_path_buf();
        let mut watcher =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                let Ok(event) = res else { return };
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                for p in &event.paths {
                    match classify(p, &root_c, &git_c) {
                        Some(Kind::Refs) => f.refs.store(true, Ordering::Relaxed),
                        Some(Kind::Worktree) => f.worktree.store(true, Ordering::Relaxed),
                        None => {}
                    }
                }
            })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        // ワークツリーなどで .git が作業フォルダの外にある場合
        if !git_dir.starts_with(root) {
            watcher.watch(git_dir, RecursiveMode::Recursive)?;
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

fn classify(path: &Path, root: &Path, git_dir: &Path) -> Option<Kind> {
    if let Ok(rel) = path.strip_prefix(git_dir) {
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
        if first == "ferroline" || rel.starts_with("refs/ferroline") {
            return None;
        }
        return match first.as_str() {
            // 中身のオブジェクトの追加だけでは表示は変わらない
            "objects" | "logs" | "hooks" | "lfs" | "fsmonitor--daemon" => None,
            "index" => Some(Kind::Worktree),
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
            classify(Path::new("/r/.git/refs/heads/main"), root, git),
            Some(Kind::Refs)
        );
        assert_eq!(
            classify(Path::new("/r/.git/HEAD"), root, git),
            Some(Kind::Refs)
        );
        assert_eq!(
            classify(Path::new("/r/.git/objects/ab/cd"), root, git),
            None
        );
        assert_eq!(classify(Path::new("/r/.git/index.lock"), root, git), None);
        for own in ["ferroline/undo.json", "refs/ferroline/undo/1/0"] {
            assert_eq!(classify(&git.join(own), root, git), None);
        }
        assert_eq!(
            classify(Path::new("/r/.git/index"), root, git),
            Some(Kind::Worktree)
        );
        assert_eq!(
            classify(Path::new("/r/src/a.rs"), root, git),
            Some(Kind::Worktree)
        );
        assert_eq!(classify(Path::new("/other/x"), root, git), None);
    }
}
