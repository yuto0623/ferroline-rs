//! 画像の差分のために、前と後の中身を読む。

use std::path::Path;
use std::sync::Arc;

use super::ops::DiffTarget;
use super::{GitResult, Repo};
use crate::picture::{MAX_BYTES, Unreadable};

/// 前か後の、どちらかの中身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    /// ファイルの大きさ。Git LFS の印なら、本物の大きさ
    pub size: u64,
    pub bytes: Result<Arc<[u8]>, Unreadable>,
}

/// 前と後。追加や削除では、片方がない。
pub type Sides = [Option<Content>; 2];

impl Repo {
    /// 差分の前と後の中身を読む。
    pub fn picture_sides(
        &self,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
    ) -> GitResult<Sides> {
        let old = old_path.unwrap_or(path);
        let before = || match target {
            DiffTarget::Commit { parent, .. } => match parent {
                Some(p) => self.committed(p, old),
                None => Ok(None),
            },
            DiffTarget::Range { from, .. } => self.committed(from, old),
            DiffTarget::Staged => match self.has_head()? {
                true => self.committed("HEAD", old),
                false => Ok(None),
            },
            DiffTarget::Unstaged => self.staged(path),
            DiffTarget::Untracked | DiffTarget::Conflict => Ok(None),
        };
        let after = || match target {
            DiffTarget::Commit { hash, .. } => self.committed(hash, path),
            DiffTarget::Range { to, .. } => self.committed(to, path),
            DiffTarget::Staged => self.staged(path),
            _ => self.in_worktree(path),
        };
        // 片側で git を 3 回ほど起動するので、同時に読んで待ち時間を半分にする
        std::thread::scope(|s| {
            let before = s.spawn(before);
            let after = after();
            let before = before.join().expect("前の中身を読むスレッドが落ちた");
            Ok([before?, after?])
        })
    }

    fn committed(&self, rev: &str, path: &str) -> GitResult<Option<Content>> {
        self.content(self.entry_at(rev, path)?)
    }

    fn staged(&self, path: &str) -> GitResult<Option<Content>> {
        self.content(self.index_entry(path)?)
    }

    fn content(&self, entry: Option<(String, String)>) -> GitResult<Option<Content>> {
        let Some((mode, blob)) = entry else {
            return Ok(None);
        };
        if !mode.starts_with("100") {
            // シンボリックリンクとサブモジュール
            return Ok(Some(Content {
                size: 0,
                bytes: Err(Unreadable::Unknown),
            }));
        }
        let size = self.run(["cat-file", "-s", &blob])?;
        let size = size.trim().parse().unwrap_or(u64::MAX);
        if size > MAX_BYTES {
            return Ok(Some(heavy(size)));
        }
        let bytes = self.blob(&blob)?;
        Ok(Some(self.real(bytes)))
    }

    fn in_worktree(&self, path: &str) -> GitResult<Option<Content>> {
        let full = self.root().join(path);
        Ok(match std::fs::symlink_metadata(&full) {
            Ok(m) if m.is_file() && m.len() > MAX_BYTES => Some(heavy(m.len())),
            Ok(m) if m.is_file() => Some(self.real(self.read_worktree_file(path)?)),
            Ok(_) => Some(Content {
                size: 0,
                bytes: Err(Unreadable::Unknown),
            }),
            Err(_) => None,
        })
    }

    /// Git LFS の印なら、手元にある本物を読む。なければ取りに行かず、ないことを返す。
    fn real(&self, bytes: Vec<u8>) -> Content {
        let Some((oid, size)) = lfs_pointer(&bytes) else {
            return Content {
                size: bytes.len() as u64,
                bytes: Ok(bytes.into()),
            };
        };
        if size > MAX_BYTES {
            return heavy(size);
        }
        let store = self.common_dir().join("lfs").join("objects");
        let file = store.join(&oid[..2]).join(&oid[2..4]).join(&oid);
        Content {
            size,
            bytes: read_small(&file).ok_or(Unreadable::Lfs),
        }
    }
}

fn heavy(size: u64) -> Content {
    Content {
        size,
        bytes: Err(Unreadable::TooHeavy),
    }
}

fn read_small(file: &Path) -> Option<Arc<[u8]>> {
    let small = std::fs::metadata(file).ok()?.len() <= MAX_BYTES;
    small
        .then(|| std::fs::read(file).ok())
        .flatten()
        .map(Into::into)
}

/// Git LFS の印に書かれた、本物のハッシュと大きさ。
fn lfs_pointer(bytes: &[u8]) -> Option<(String, u64)> {
    if bytes.len() > 1024 || !bytes.starts_with(b"version https://git-lfs.github.com/spec/") {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let value = |key| text.lines().find_map(|l| l.strip_prefix(key));
    let oid = value("oid sha256:")?;
    // フォルダの名前に使うので、決まった形のものだけにする
    let plain = oid.len() == 64 && oid.bytes().all(|b| b.is_ascii_hexdigit());
    plain.then_some((oid.to_string(), value("size ")?.parse().ok()?))
}
