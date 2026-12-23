//! git の出力を構造体に変換する。

use std::collections::HashMap;

use super::conflict::ConflictKind;

/// 一覧に出す 1 コミット分の情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    /// UNIX 時刻（秒）
    pub author_time: i64,
    pub subject: String,
}

impl Commit {
    pub fn short_hash(&self) -> &str {
        short(&self.hash)
    }
}

pub fn short(hash: &str) -> &str {
    &hash[..hash.len().min(8)]
}

/// `git log` 用の書式。`parse_log` と対になる。
pub const LOG_FORMAT: &str = "--format=%x1e%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s";

pub fn parse_log(out: &str) -> Vec<Commit> {
    out.split('\x1e')
        .filter_map(|rec| {
            let rec = rec.trim_end_matches(['\n', '\r']);
            if rec.is_empty() {
                return None;
            }
            let f: Vec<&str> = rec.splitn(6, '\x1f').collect();
            if f.len() < 6 {
                return None;
            }
            Some(Commit {
                hash: f[0].to_string(),
                parents: f[1].split_whitespace().map(str::to_string).collect(),
                author_name: f[2].to_string(),
                author_email: f[3].to_string(),
                author_time: f[4].parse().unwrap_or(0),
                subject: f[5].to_string(),
            })
        })
        .collect()
}

/// コミットの詳細（右パネル用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    pub hash: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub author_time: i64,
    pub committer_name: String,
    pub committer_email: String,
    pub commit_time: i64,
    pub message: String,
    pub files: Vec<FileChange>,
}

pub const DETAIL_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%B";

pub fn parse_detail(out: &str) -> Option<CommitDetail> {
    let f: Vec<&str> = out.splitn(9, '\x1f').collect();
    if f.len() < 9 {
        return None;
    }
    Some(CommitDetail {
        hash: f[0].trim().to_string(),
        parents: f[1].split_whitespace().map(str::to_string).collect(),
        author_name: f[2].to_string(),
        author_email: f[3].to_string(),
        author_time: f[4].parse().unwrap_or(0),
        committer_name: f[5].to_string(),
        committer_email: f[6].to_string(),
        commit_time: f[7].parse().unwrap_or(0),
        message: f[8].trim_end().to_string(),
        files: Vec::new(),
    })
}

/// 変更の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    /// 一覧に出す 1 文字の記号。
    pub fn letter(self) -> &'static str {
        match self {
            ChangeKind::Added => "A",
            ChangeKind::Modified => "M",
            ChangeKind::Deleted => "D",
            ChangeKind::Renamed => "R",
            ChangeKind::Copied => "C",
            ChangeKind::TypeChanged => "T",
            ChangeKind::Untracked => "U",
            ChangeKind::Conflicted => "!",
        }
    }

    fn from_letter(c: char) -> Option<ChangeKind> {
        Some(match c {
            'A' => ChangeKind::Added,
            'M' => ChangeKind::Modified,
            'D' => ChangeKind::Deleted,
            'R' => ChangeKind::Renamed,
            'C' => ChangeKind::Copied,
            'T' => ChangeKind::TypeChanged,
            'U' => ChangeKind::Conflicted,
            '?' => ChangeKind::Untracked,
            _ => return None,
        })
    }
}

/// 変更されたファイル 1 件。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileChange {
    pub kind: ChangeKind,
    /// 変更後のパス（`/` 区切り、リポジトリ最上位からの相対）
    pub path: String,
    /// 名前変更・コピーのときの元のパス
    pub old_path: Option<String>,
}

/// `git diff-tree -z --name-status` の出力を読む。
pub fn parse_name_status(out: &str) -> Vec<FileChange> {
    let mut parts = out.split('\0').filter(|s| !s.is_empty());
    let mut files = Vec::new();
    while let Some(status) = parts.next() {
        let Some(kind) = status.chars().next().and_then(ChangeKind::from_letter) else {
            continue;
        };
        match kind {
            ChangeKind::Renamed | ChangeKind::Copied => {
                let (Some(old), Some(new)) = (parts.next(), parts.next()) else {
                    break;
                };
                files.push(FileChange {
                    kind,
                    path: new.to_string(),
                    old_path: Some(old.to_string()),
                });
            }
            _ => {
                let Some(path) = parts.next() else { break };
                files.push(FileChange {
                    kind,
                    path: path.to_string(),
                    old_path: None,
                });
            }
        }
    }
    files
}

/// 作業ツリーの状態。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub staged: Vec<StatusEntry>,
    pub unstaged: Vec<StatusEntry>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty()
    }

    /// 追跡中のファイルに変更（ステージ済み・コンフリクトを含む）があるか。未追跡のファイルは数えない。
    pub fn has_tracked_changes(&self) -> bool {
        !self.staged.is_empty()
            || self
                .unstaged
                .iter()
                .any(|e| e.change.kind != ChangeKind::Untracked)
    }

    pub fn conflicted(&self) -> bool {
        self.unstaged.iter().any(|e| e.conflict.is_some())
    }

    /// コンフリクトしているファイル。
    pub fn conflicts(&self) -> impl Iterator<Item = &StatusEntry> {
        self.unstaged.iter().filter(|e| e.conflict.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StatusEntry {
    pub change: FileChange,
    /// コンフリクトしているときはその種類
    pub conflict: Option<ConflictKind>,
}

/// `git status --porcelain=v1 -z` の出力を読む。
pub fn parse_status(out: &str) -> Status {
    let mut status = Status::default();
    let mut parts = out.split('\0').filter(|s| !s.is_empty());
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let mut chars = entry.chars();
        let x = chars.next().unwrap_or(' ');
        let y = chars.next().unwrap_or(' ');
        let path = entry[3..].to_string();
        let renamed = x == 'R' || x == 'C' || y == 'R' || y == 'C';
        let old_path = if renamed {
            parts.next().map(str::to_string)
        } else {
            None
        };

        if let Some(conflict) = ConflictKind::from_xy(x, y) {
            status.unstaged.push(StatusEntry {
                change: FileChange {
                    kind: ChangeKind::Conflicted,
                    path,
                    old_path: None,
                },
                conflict: Some(conflict),
            });
            continue;
        }
        if x == '?' {
            status.unstaged.push(StatusEntry {
                change: FileChange {
                    kind: ChangeKind::Untracked,
                    path,
                    old_path: None,
                },
                conflict: None,
            });
            continue;
        }
        if x == '!' {
            continue;
        }
        if let Some(kind) = ChangeKind::from_letter(x) {
            status.staged.push(StatusEntry {
                change: FileChange {
                    kind,
                    path: path.clone(),
                    old_path: old_path.clone(),
                },
                conflict: None,
            });
        }
        if let Some(kind) = ChangeKind::from_letter(y) {
            status.unstaged.push(StatusEntry {
                change: FileChange {
                    kind,
                    path,
                    old_path,
                },
                conflict: None,
            });
        }
    }
    status
}

/// ブランチ・タグなどの参照の種類。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// ローカルブランチ
    Branch,
    /// リモートブランチ（`remote` はリモート名）
    Remote {
        remote: String,
    },
    Tag {
        annotated: bool,
    },
}

/// コミットに付くラベル 1 つ。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RefLabel {
    pub kind: RefKind,
    /// 表示名（例: `main`、`origin/main`、`v1.0`）
    pub name: String,
    /// 完全な名前（例: `refs/heads/main`）
    pub full_name: String,
    /// 指しているコミット（注釈付きタグは中身のコミット）
    pub target: String,
    /// ローカルブランチの upstream（例: `origin/main`）
    pub upstream: Option<String>,
    /// upstream との差（`[ahead 1, behind 2]` など、git の表記のまま）
    pub track: String,
    /// 別の worktree で開いているブランチか
    pub other_worktree: bool,
}

impl RefLabel {
    /// リモートブランチの、リモート名を除いた部分（`origin/feature/x` → `feature/x`）。
    pub fn remote_branch_name(&self) -> Option<&str> {
        match &self.kind {
            RefKind::Remote { remote } => {
                self.name.strip_prefix(remote.as_str())?.strip_prefix('/')
            }
            _ => None,
        }
    }
}

/// リポジトリの参照の一覧。
#[derive(Debug, Clone, Default)]
pub struct Refs {
    pub head: Option<String>,
    /// チェックアウト中のブランチ名（detached のときは None）
    pub head_branch: Option<String>,
    pub labels: Vec<RefLabel>,
    pub by_commit: HashMap<String, Vec<usize>>,
    pub stashes: Vec<StashEntry>,
    pub remotes: Vec<String>,
    /// リモートの名前と URL（`remotes` と同じ順）
    pub remote_urls: Vec<(String, String)>,
}

impl Refs {
    pub fn branches(&self) -> impl Iterator<Item = &RefLabel> {
        self.labels.iter().filter(|l| l.kind == RefKind::Branch)
    }
    pub fn remote_branches(&self) -> impl Iterator<Item = &RefLabel> {
        self.labels
            .iter()
            .filter(|l| matches!(l.kind, RefKind::Remote { .. }))
    }
    pub fn tags(&self) -> impl Iterator<Item = &RefLabel> {
        self.labels
            .iter()
            .filter(|l| matches!(l.kind, RefKind::Tag { .. }))
    }
    pub fn labels_for(&self, hash: &str) -> impl Iterator<Item = &RefLabel> {
        self.by_commit
            .get(hash)
            .into_iter()
            .flatten()
            .map(|&i| &self.labels[i])
    }
    pub fn find(&self, full_name: &str) -> Option<&RefLabel> {
        self.labels.iter().find(|l| l.full_name == full_name)
    }
}

pub const REF_FORMAT: &str = "--format=%(objectname)%1f%(refname)%1f%(*objectname)%1f%(upstream:short)%1f%(upstream:track)%1f%(HEAD)%1f%(worktreepath)";

/// `[ahead 1, behind 2]` → `(1, 2)`
pub fn ahead_behind(track: &str) -> (u32, u32) {
    let (mut ahead, mut behind) = (0, 0);
    for part in track.trim_matches(['[', ']']).split(',') {
        let part = part.trim();
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

/// 追跡先がリモートで消えているか。
pub fn is_gone(track: &str) -> bool {
    track.trim_matches(['[', ']']) == "gone"
}

/// `git for-each-ref` の出力を読む。`remotes` はリモート名の一覧（`origin/x` の区切りに使う）。
pub fn parse_refs(out: &str, remotes: &[String]) -> Vec<RefLabel> {
    let mut labels = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.split('\x1f').collect();
        if f.len() < 5 {
            continue;
        }
        let (object, full, peeled, upstream, track) = (f[0], f[1], f[2], f[3], f[4]);
        if let Some(name) = full.strip_prefix("refs/heads/") {
            labels.push(RefLabel {
                kind: RefKind::Branch,
                name: name.to_string(),
                full_name: full.to_string(),
                target: object.to_string(),
                upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
                track: track.to_string(),
                other_worktree: matches!(
                    f.get(5..7),
                    Some([head, path]) if *head != "*" && !path.is_empty()
                ),
            });
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            if name.ends_with("/HEAD") {
                continue;
            }
            // リモート名に `/` を含む場合もあるので、一番長く一致するものを選ぶ
            let remote = remotes
                .iter()
                .filter(|r| name.starts_with(&format!("{r}/")))
                .max_by_key(|r| r.len())
                .cloned()
                .unwrap_or_else(|| name.split('/').next().unwrap_or("").to_string());
            labels.push(RefLabel {
                kind: RefKind::Remote { remote },
                name: name.to_string(),
                full_name: full.to_string(),
                target: object.to_string(),
                upstream: None,
                track: String::new(),
                other_worktree: false,
            });
        } else if let Some(name) = full.strip_prefix("refs/tags/") {
            let annotated = !peeled.is_empty();
            labels.push(RefLabel {
                kind: RefKind::Tag { annotated },
                name: name.to_string(),
                full_name: full.to_string(),
                target: if annotated { peeled } else { object }.to_string(),
                upstream: None,
                track: String::new(),
                other_worktree: false,
            });
        }
    }
    labels
}

/// スタッシュ 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashEntry {
    pub hash: String,
    /// `stash@{0}` の形
    pub selector: String,
    pub time: i64,
    pub message: String,
    pub parents: Vec<String>,
}

pub const STASH_FORMAT: &str = "--format=%H%x1f%gd%x1f%at%x1f%gs%x1f%P";

pub fn parse_stashes(out: &str) -> Vec<StashEntry> {
    out.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\x1f').collect();
            if f.len() < 5 {
                return None;
            }
            Some(StashEntry {
                hash: f[0].to_string(),
                selector: f[1].to_string(),
                time: f[2].parse().unwrap_or(0),
                message: f[3].to_string(),
                parents: f[4].split_whitespace().map(str::to_string).collect(),
            })
        })
        .collect()
}

/// `git version 2.45.1.windows.1` から (2, 45, 1) を取り出す。
pub fn parse_version(out: &str) -> Option<(u32, u32, u32)> {
    let v = out.trim().strip_prefix("git version ")?;
    let mut nums = v.split('.').map(|p| {
        p.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u32>()
            .ok()
    });
    let major = nums.next()??;
    let minor = nums.next()??;
    let patch = nums.next().flatten().unwrap_or(0);
    Some((major, minor, patch))
}

/// HEAD が指すもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    /// ブランチ（完全な名前。例: `refs/heads/main`）。まだコミットのないブランチのこともある
    Branch(String),
    /// コミットを直接指している（detached）
    Detached(String),
}

/// `.git/HEAD` の中身を読む。形がおかしければ None。
pub fn parse_head_file(text: &str) -> Option<Head> {
    let t = text.trim();
    if let Some(r) = t.strip_prefix("ref:") {
        let r = r.trim();
        return (!r.is_empty()).then(|| Head::Branch(r.to_string()));
    }
    (t.len() >= 40 && t.chars().all(|c| c.is_ascii_hexdigit())).then(|| Head::Detached(t.into()))
}

/// `git config --get-regexp ^remote\.` の出力から、リモートの名前と URL を出てきた順に読む。
pub fn parse_remote_config(out: &str) -> Vec<(String, String)> {
    let mut remotes: Vec<(String, String)> = Vec::new();
    for line in out.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        // 名前に `.` が入ることもあるので、最後の `.` で区切る
        let Some((name, var)) = key.strip_prefix("remote.").and_then(|k| k.rsplit_once('.')) else {
            continue;
        };
        let i = match remotes.iter().position(|(n, _)| n == name) {
            Some(i) => i,
            None => {
                remotes.push((name.to_string(), String::new()));
                remotes.len() - 1
            }
        };
        if var == "url" && remotes[i].1.is_empty() {
            remotes[i].1 = value.to_string();
        }
    }
    remotes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_file() {
        assert_eq!(
            parse_head_file("ref: refs/heads/main\n"),
            Some(Head::Branch("refs/heads/main".into()))
        );
        let h = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            parse_head_file(&format!("{h}\n")),
            Some(Head::Detached(h.into()))
        );
        assert_eq!(parse_head_file("garbage"), None);
    }

    #[test]
    fn remote_config() {
        let out = "remote.origin.url git@github.com:a/b.git\n\
                   remote.origin.fetch +refs/heads/*:refs/remotes/origin/*\n\
                   remote.my.fork.url https://example.invalid/x.git\n\
                   remote.nourl.fetch +refs/heads/*:refs/remotes/nourl/*\n";
        assert_eq!(
            parse_remote_config(out),
            vec![
                ("origin".into(), "git@github.com:a/b.git".into()),
                ("my.fork".into(), "https://example.invalid/x.git".into()),
                ("nourl".into(), String::new()),
            ]
        );
    }

    #[test]
    fn status_with_rename_and_untracked() {
        let out = "R  new.txt\0old.txt\0 M a.txt\0?? b.txt\0MM c.txt\0UU d.txt\0";
        let s = parse_status(out);
        assert_eq!(s.staged.len(), 2);
        assert_eq!(s.staged[0].change.kind, ChangeKind::Renamed);
        assert_eq!(s.staged[0].change.old_path.as_deref(), Some("old.txt"));
        assert_eq!(s.staged[1].change.path, "c.txt");
        let kinds: Vec<_> = s.unstaged.iter().map(|e| e.change.kind).collect();
        assert_eq!(
            kinds,
            vec![
                ChangeKind::Modified,
                ChangeKind::Untracked,
                ChangeKind::Modified,
                ChangeKind::Conflicted
            ]
        );
    }

    #[test]
    fn name_status() {
        let out = "M\0src/a.rs\0R087\0old\0new\0A\0x\0";
        let f = parse_name_status(out);
        assert_eq!(f.len(), 3);
        assert_eq!(f[1].kind, ChangeKind::Renamed);
        assert_eq!(f[1].path, "new");
        assert_eq!(f[2].kind, ChangeKind::Added);
    }

    #[test]
    fn version() {
        assert_eq!(
            parse_version("git version 2.45.1.windows.1\n"),
            Some((2, 45, 1))
        );
        assert_eq!(parse_version("git version 2.30.0"), Some((2, 30, 0)));
    }
}
