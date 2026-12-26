//! 直前の操作を元に戻す。
//!
//! 操作の前と後で、HEAD・ブランチ・タグ・ステージの中身・スタッシュを読み、差を 1 件の記録に
//! する（`Repo::recorded`）。戻すときは、今の状態が記録の「後」と同じであることを確かめてから、
//! 差のあるものだけを「前」に戻す。手元で動かしたあとの変更を上書きすることはない。
//!
//! 記録は `.git/ferroline/undo.json` に置く。戻すのに要るコミットとステージの中身は、git が
//! 片づけてしまわないよう `refs/ferroline/undo/<記録の番号>/<連番>` で指しておく
//! （worktree では、番号がほかとぶつからないよう `refs/worktree/ferroline/undo/…`）。
//! 戻している途中の印（`undoing`）も同じファイルに書くので、途中でアプリが閉じても、次に開いた
//! ときに続けるか、戻す前の状態にするかを選べる。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::ops::{InProgress, ResetMode};
use super::parse::{Head, short};
use super::{GitError, GitResult, Repo};

#[cfg(test)]
pub(super) mod tests;

/// 覚えておく操作の数。
const LIMIT: usize = 30;
const NO_OBJECT: &str = "0000000000000000000000000000000000000000";

/// 記録する操作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Kind {
    Commit {
        subject: String,
    },
    Amend {
        subject: String,
    },
    Merge {
        source: String,
        target: String,
        squash: bool,
    },
    Rebase {
        branch: String,
        onto: String,
    },
    Pull {
        branch: String,
    },
    /// すべてのブランチをプル
    PullAll,
    CherryPick {
        commit: String,
    },
    Revert {
        commit: String,
    },
    Reset {
        branch: String,
        to: String,
        mode: Reset,
    },
    Checkout {
        to: String,
    },
    CreateBranch {
        name: String,
    },
    RenameBranch {
        old: String,
        new: String,
    },
    DeleteBranch {
        name: String,
    },
    CreateTag {
        name: String,
    },
    DeleteTag {
        name: String,
    },
    Stash {
        message: String,
    },
    DropStash {
        message: String,
    },
    /// コミットの整理
    Tidy {
        branch: String,
        from: usize,
        to: usize,
    },
    // ---- ここから下は戻せない ----
    ApplyStash {
        message: String,
        pop: bool,
    },
    Discard {
        first: String,
        count: usize,
    },
    Push {
        branch: String,
        remote: String,
    },
    PushTag {
        name: String,
        remote: String,
    },
    DeleteRemoteBranch {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reset {
    Soft,
    Mixed,
    Hard,
}

impl From<ResetMode> for Reset {
    fn from(m: ResetMode) -> Self {
        match m {
            ResetMode::Soft => Reset::Soft,
            ResetMode::Mixed => Reset::Mixed,
            ResetMode::Hard => Reset::Hard,
        }
    }
}

/// 戻せない操作の扱い。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    /// リモートに送った。これより下の操作も戻せない
    Sent,
    /// 消えた変更や、作業ツリーに混ざった変更は戻せない。下の操作は戻せる
    Gone,
}

/// 作業中のファイルとステージの戻し方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Files {
    /// 触らない（コミットを取り消すと、内容はステージに残る）
    Keep,
    /// ステージだけを戻す
    Index,
    /// ステージと作業中のファイルを戻す
    Update,
}

impl Kind {
    pub fn lock(&self) -> Option<Lock> {
        match self {
            Kind::Push { .. } | Kind::PushTag { .. } | Kind::DeleteRemoteBranch { .. } => {
                Some(Lock::Sent)
            }
            Kind::ApplyStash { .. } | Kind::Discard { .. } => Some(Lock::Gone),
            _ => None,
        }
    }

    fn files(&self) -> Files {
        match self {
            Kind::Commit { .. }
            | Kind::Amend { .. }
            | Kind::Reset {
                mode: Reset::Soft, ..
            }
            | Kind::RenameBranch { .. }
            | Kind::DeleteBranch { .. }
            | Kind::CreateTag { .. }
            | Kind::DeleteTag { .. }
            | Kind::Stash { .. }
            | Kind::DropStash { .. } => Files::Keep,
            Kind::Reset {
                mode: Reset::Mixed, ..
            } => Files::Index,
            _ => Files::Update,
        }
    }

    /// 不具合探しの途中では受け付けない操作か。今いるコミットが動いて何を調べているのかが
    /// 分からなくなるものと、終わって元のブランチに戻ると見失うものを止める。
    fn stops_while_bisecting(&self) -> bool {
        matches!(
            self,
            Kind::Commit { .. }
                | Kind::Amend { .. }
                | Kind::Merge { .. }
                | Kind::Rebase { .. }
                | Kind::Pull { .. }
                | Kind::CherryPick { .. }
                | Kind::Revert { .. }
                | Kind::Reset { .. }
                | Kind::Checkout { .. }
                | Kind::Tidy { .. }
        )
    }

    /// タグを作る・消す操作か。ほかの操作の間に届いたタグ（自動フェッチなど）は記録しない。
    fn is_tag(&self) -> bool {
        matches!(self, Kind::CreateTag { .. } | Kind::DeleteTag { .. })
    }

    /// コンフリクトで止まることがあり、続きを終えてから 1 件にまとめる操作か。
    fn can_stop(&self) -> bool {
        matches!(
            self,
            Kind::Merge { .. }
                | Kind::Rebase { .. }
                | Kind::Pull { .. }
                | Kind::CherryPick { .. }
                | Kind::Revert { .. }
        )
    }
}

/// HEAD とステージの状態。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// 今のブランチの完全な名前。None なら、コミットを直接開いている
    pub branch: Option<String>,
    /// HEAD のコミット。まだコミットがなければ None
    pub commit: Option<String>,
    /// ステージの中身（tree）。コンフリクト中は None
    pub tree: Option<String>,
}

/// 操作で動いた参照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefMove {
    /// 完全な名前（例: `refs/heads/main`）
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// 記録したとき、`after` がもうリモートにあった
    pub published: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashMove {
    pub hash: String,
    pub message: String,
    /// 消す前に、上から何番目だったか
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: u64,
    /// 操作した時刻（UNIX 秒）
    pub time: i64,
    pub what: Kind,
    #[serde(default)]
    pub before: Place,
    #[serde(default)]
    pub after: Place,
    #[serde(default)]
    pub refs: Vec<RefMove>,
    /// 消したブランチ・作ったブランチの、操作する前の設定（upstream など）
    #[serde(default)]
    pub config: Vec<(String, String)>,
    #[serde(default)]
    pub stash: Option<StashMove>,
    /// リセットで消えた、ステージしていなかった変更
    #[serde(default)]
    pub lost: Vec<String>,
    /// 隠し参照で押さえているものの数
    #[serde(default)]
    kept: usize,
}

/// コンフリクトなどで止まっている操作の、始める前の状態。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    what: Kind,
    before: Snapshot,
    /// 止まった場所の印。ほかで中止されて別のものが始まっていないかを確かめる
    token: String,
}

/// 記録の一覧。新しい順。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Log {
    #[serde(default)]
    pub records: Vec<Record>,
    #[serde(default)]
    pending: Option<Pending>,
    #[serde(default)]
    undoing: Option<Undoing>,
}

/// 戻している途中の印。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Undoing {
    id: u64,
    /// 始める前の設定のファイル。やめるときに、消したブランチの設定を戻す
    config: String,
}

impl Log {
    /// 途中で止まっている「元に戻す」。
    pub fn interrupted(&self) -> Option<&Record> {
        let id = self.undoing.as_ref()?.id;
        self.records.iter().find(|r| r.id == id)
    }

    /// 次に戻す記録。戻せないが塞がない記録（変更の破棄など）は飛ばす。
    pub fn next(&self) -> Option<&Record> {
        self.records
            .iter()
            .find(|r| r.what.lock() != Some(Lock::Gone))
            .filter(|r| r.what.lock().is_none())
    }
}

/// ある時点の状態。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub(super) place: Place,
    pub(super) refs: BTreeMap<String, String>,
    stashes: Vec<(String, String)>,
    /// 設定のファイルの中身。ブランチを作った・消したときだけ、読み解く
    config: String,
}

/// 元に戻せない理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// 記録がない（ほかの窓で戻したなど）
    NotFound,
    /// マージなどの途中
    InProgress,
    /// コンフリクトが残っている
    Conflicted,
    /// 操作のあと、ferroline の外で動いた（ブランチやタグの名前。HEAD は "HEAD"）
    Moved(String),
    /// 操作のあと、リモートに送られた
    Published(String),
    /// 別の worktree で開いている、またはその途中で使っている
    OtherWorktree(String),
    /// スタッシュがもうない
    StashGone,
    /// 戻すための情報が足りない
    Incomplete,
    /// コミットしていない変更が失われる
    WouldLose(Loss),
    /// 前に始めた「元に戻す」が途中
    Undoing,
}

/// 元に戻すと失われる変更。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loss {
    pub files: Vec<String>,
    /// スタッシュにしまえば戻せる（無視しているファイルは、しまえない）
    pub can_stash: bool,
    /// まだ追加していないファイルもしまう必要がある
    untracked: bool,
}

/// 元に戻すとどうなるか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub record: Record,
    /// 「今」と「戻したあと」の HEAD から上の数件
    pub now: Vec<PlanCommit>,
    pub then: Vec<PlanCommit>,
    /// ステージに戻る内容
    pub staged: Vec<String>,
    /// 今コミットしていない変更の数（そのまま残る）
    pub uncommitted: usize,
    /// 戻すと、履歴から外れるコミットと、戻ってくるコミットの数
    pub leaving: usize,
    pub returning: usize,
    /// 動いたコミットは、どのリモートにもない
    pub unpublished: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCommit {
    pub hash: String,
    pub subject: String,
}

/// 元に戻した結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undone {
    pub what: Kind,
    /// 取り消したコミットのメッセージ
    pub message: Option<String>,
    /// 先に変更をスタッシュにしまった
    pub stashed: bool,
}

/// 途中で止まった「元に戻す」を、始める前に戻した結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// 始める前の状態にした
    Restored,
    /// そのあと外で動いていたので、今の状態のままにした
    LeftAsIs,
}

/// 2 つの tree の間で違うファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    path: String,
    /// モードと内容。None ならファイルがない
    old: Option<(String, String)>,
    new: Option<(String, String)>,
}

const SUBMODULE: &str = "160000";

impl Repo {
    /// ferroline が記録などを置くフォルダ。
    pub(super) fn own_dir(&self) -> PathBuf {
        self.git_dir().join("ferroline")
    }

    /// ferroline だけが使う参照の置き場所。記録は作業フォルダごとに持つので、worktree では、
    /// git が作業フォルダごとに分けて持つ `refs/worktree/` に置く。
    pub(super) fn own_refs(&self, what: &str) -> String {
        if self.git_dir() == self.common_dir() {
            format!("refs/ferroline/{what}")
        } else {
            format!("refs/worktree/ferroline/{what}")
        }
    }

    fn undo_file(&self) -> PathBuf {
        self.own_dir().join("undo.json")
    }

    /// 画面に出すための記録。読めなければ、ないものとして見せる。
    pub fn undo_log(&self) -> Log {
        self.read_undo_log().unwrap_or_default()
    }

    /// 書き換えたり判断したりするための記録。
    ///
    /// ほかのソフトが開いているなどで一時的に読めないときは、「記録がない」とは見なさず
    /// エラーにする。空のまま保存すると、前の記録や、途中で止まった印を消してしまう。
    pub(super) fn read_undo_log(&self) -> GitResult<Log> {
        Ok(read_state(&self.undo_file())?
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default())
    }

    fn save_undo_log(&self, log: &Log) -> GitResult<()> {
        write_json(&self.undo_file(), log)
    }

    // ---------------------------------------------------------------
    // 記録
    // ---------------------------------------------------------------

    /// 操作して、元に戻せるように記録する。記録できなくても、操作の結果はそのまま返す。
    pub fn recorded<T>(&self, what: Kind, op: impl FnOnce(&Repo) -> GitResult<T>) -> GitResult<T> {
        if what.stops_while_bisecting() {
            self.refuse_while_bisecting()?;
        }
        if what.lock().is_some() {
            let result = op(self);
            // スタッシュの適用は、コンフリクトで失敗しても変更が混ざっている
            let mixed = matches!(what, Kind::ApplyStash { .. })
                && self.run(["ls-files", "-u"]).is_ok_and(|o| !o.is_empty());
            if result.is_ok() || mixed {
                let _ = self.add_record(blank_record(what));
            }
            return result;
        }
        let was = self.progress_token();
        let before = self.snapshot_for(&what);
        let lost = match what {
            Kind::Reset {
                mode: Reset::Hard, ..
            } => self.unstaged_files().unwrap_or_default(),
            _ => Vec::new(),
        };
        let result = op(self);
        let _ = before.and_then(|b| self.note(what, was, b, lost, result.is_ok()));
        result
    }

    /// 止まっていた操作を続ける（または飛ばす）。終わったら、始める前からの 1 件として記録する。
    pub fn recorded_resume<T>(&self, op: impl FnOnce(&Repo) -> GitResult<T>) -> GitResult<T> {
        let was = self.progress_token();
        let result = op(self);
        if was.is_some() && self.progress_token().is_none() {
            let _ = self.finish_pending(was);
        }
        result
    }

    /// 止まっている操作を中止する。始める前に別のブランチへ移っていれば、その移動だけを記録する。
    pub fn recorded_abort(&self, ip: InProgress) -> GitResult<()> {
        self.abort_in_progress(ip)?;
        // 中止はもう済んでいるので、記録を読めなくても失敗にはしない
        let Ok(mut log) = self.read_undo_log() else {
            return Ok(());
        };
        if let Some(p) = log.pending.take() {
            let _ = self.save_undo_log(&log);
            let _ = self.snapshot().and_then(|after| {
                let to = branch_name(&after.place).to_string();
                self.record_between(Kind::Checkout { to }, p.before, after, Vec::new())
            });
        }
        Ok(())
    }

    fn note(
        &self,
        what: Kind,
        was: Option<String>,
        before: Snapshot,
        lost: Vec<String>,
        ok: bool,
    ) -> GitResult<()> {
        let now = self.progress_token();
        if was.is_some() && matches!(what, Kind::Commit { .. } | Kind::Amend { .. }) {
            // コンフリクトを直してコミットした。リベースの途中のコミットなら、まだ記録しない
            return match now {
                None => self.finish_pending(was),
                Some(_) => Ok(()),
            };
        }
        let after = self.snapshot_for(&what)?;
        let mut log = self.read_undo_log()?;
        let stopped = now
            .clone()
            .or_else(|| after.place.tree.is_none().then(|| unmerged_token(&after)));
        if was.is_none()
            && what.can_stop()
            && before.place.tree.is_some()
            && let Some(token) = stopped
        {
            log.pending = Some(Pending {
                what,
                before,
                token,
            });
            return self.save_undo_log(&log);
        }
        // まとめて 1 つにするマージがコンフリクトしたあとのコミット
        if let Some(p) = log.pending.take_if(|p| {
            ok && matches!(what, Kind::Commit { .. }) && p.token == unmerged_token(&before)
        }) {
            self.save_undo_log(&log)?;
            return self.record_between(p.what, p.before, self.snapshot()?, Vec::new());
        }
        if now.is_none() && log.pending.take().is_some() {
            self.save_undo_log(&log)?;
        }
        self.record_between(what, before, after, lost)
    }

    fn finish_pending(&self, was: Option<String>) -> GitResult<()> {
        let mut log = self.read_undo_log()?;
        let Some(p) = log.pending.take() else {
            // ferroline の外で始めた操作は、始める前が分からない
            return Ok(());
        };
        self.save_undo_log(&log)?;
        if Some(&p.token) != was.as_ref() {
            return Ok(());
        }
        self.record_between(p.what, p.before, self.snapshot()?, Vec::new())
    }

    /// 前後の状態の差を 1 件にする。何も変わっていなければ記録しない。
    pub(super) fn record_between(
        &self,
        what: Kind,
        before: Snapshot,
        after: Snapshot,
        lost: Vec<String>,
    ) -> GitResult<()> {
        let mut r = blank_record(what);
        let prefix = if r.what.is_tag() {
            "refs/tags/"
        } else {
            "refs/heads/"
        };
        let names: BTreeSet<&String> = before
            .refs
            .keys()
            .chain(after.refs.keys())
            .filter(|n| n.starts_with(prefix))
            .collect();
        for name in names {
            let (b, a) = (before.refs.get(name), after.refs.get(name));
            if b != a {
                r.refs.push(RefMove {
                    name: name.clone(),
                    before: b.cloned(),
                    after: a.cloned(),
                    published: false,
                });
            }
        }
        // 今作ったばかりのコミットは、まだどこにも送られていない
        let fresh = matches!(
            r.what,
            Kind::Commit { .. }
                | Kind::Amend { .. }
                | Kind::CherryPick { .. }
                | Kind::Revert { .. }
        );
        for m in &mut r.refs {
            if let (Some(_), Some(after), false) = (&m.before, &m.after, fresh) {
                m.published = self.is_published(after)?;
            }
        }
        // 作った・消したブランチは、設定も元に戻す
        if r.refs
            .iter()
            .any(|m| m.before.is_some() != m.after.is_some())
        {
            r.config = self.branch_config(&before.config)?;
            r.config.retain(|(key, _)| {
                let mut made = r
                    .refs
                    .iter()
                    .filter(|m| m.before.is_some() != m.after.is_some());
                made.any(|m| is_config_of(key, &m.name))
            });
        }
        r.stash = match &r.what {
            Kind::Stash { .. } => after
                .stashes
                .first()
                .filter(|s| !before.stashes.contains(s))
                .map(|(hash, message)| (0, hash, message)),
            Kind::DropStash { .. } => before
                .stashes
                .iter()
                .enumerate()
                .find(|(_, s)| !after.stashes.contains(s))
                .map(|(i, (hash, message))| (i, hash, message)),
            _ => None,
        }
        .map(|(index, hash, message)| StashMove {
            hash: hash.clone(),
            message: message.clone(),
            index,
        });
        r.lost = lost;
        (r.before, r.after) = (before.place, after.place);
        let moved = r.before.branch != r.after.branch || r.before.commit != r.after.commit;
        let files = r.what.files() != Files::Keep && r.before.tree != r.after.tree;
        if r.refs.is_empty() && r.stash.is_none() && !moved && !files && r.lost.is_empty() {
            return Ok(());
        }
        self.add_record(r)
    }

    fn add_record(&self, mut r: Record) -> GitResult<()> {
        // 戻すのに要るものを先に押さえる。記録だけがあって中身がない、ということがないようにする
        let mut keep: Vec<&String> = Vec::new();
        // 進めただけの操作なら、前のコミットは今の履歴に含まれている
        let advanced = matches!(
            r.what,
            Kind::Commit { .. }
                | Kind::Merge { .. }
                | Kind::CherryPick { .. }
                | Kind::Revert { .. }
                | Kind::CreateBranch { .. }
                | Kind::CreateTag { .. }
        );
        if !advanced {
            keep.extend(r.refs.iter().filter_map(|m| m.before.as_ref()));
            keep.extend(&r.before.commit);
        }
        keep.extend(r.stash.iter().map(|s| &s.hash));
        if r.what.files() != Files::Keep && r.before.tree != r.after.tree {
            keep.extend(&r.before.tree);
            keep.extend(&r.after.tree);
        }
        let mut seen = HashSet::new();
        keep.retain(|h| seen.insert(*h));
        let refs = self.own_refs("undo");
        let mut input = String::new();
        for (i, hash) in keep.iter().enumerate() {
            input += &format!("create {refs}/{}/{i}\0{hash}\0", r.id);
        }
        let kept = keep.len();
        if !input.is_empty() {
            self.run_with_input(["update-ref", "-z", "--stdin"], Some(&input))?;
        }
        r.kept = kept;
        let mut log = self.read_undo_log()?;
        log.records.insert(0, r);
        let dropped = log.records.split_off(log.records.len().min(LIMIT));
        self.save_undo_log(&log)?;
        self.release(&dropped)
    }

    /// いちばん新しい記録が `ours` なら忘れる。
    pub(super) fn forget_newest(&self, ours: impl Fn(&Record) -> bool) -> GitResult<()> {
        let mut log = self.read_undo_log()?;
        if !log.records.first().is_some_and(ours) {
            return Ok(());
        }
        let gone = log.records.remove(0);
        self.save_undo_log(&log)?;
        self.release(&[gone])
    }

    /// 要らなくなった記録が押さえていたものを放す。
    fn release(&self, dropped: &[Record]) -> GitResult<()> {
        let refs = self.own_refs("undo");
        let input: String = dropped
            .iter()
            .flat_map(|r| (0..r.kept).map(|i| (r.id, i)))
            .map(|(id, i)| format!("delete {refs}/{id}/{i}\0\0"))
            .collect();
        if input.is_empty() {
            return Ok(());
        }
        self.run_with_input(["update-ref", "-z", "--stdin"], Some(&input))
            .map(drop)
    }

    /// 今の状態を読む。
    ///
    /// 操作のたびに 2 回読むので、git はなるべく起動しない（1 回ごとに時間がかかる）。
    pub(super) fn snapshot(&self) -> GitResult<Snapshot> {
        let mut s = self.snapshot_refs()?;
        s.place.tree = self.index_tree()?;
        Ok(s)
    }

    /// `what` の記録に要るものだけを読む。ファイルを戻さない操作では、ステージの中身を読まない。
    fn snapshot_for(&self, what: &Kind) -> GitResult<Snapshot> {
        match what.files() {
            Files::Keep => self.snapshot_refs(),
            _ => self.snapshot(),
        }
    }

    fn snapshot_refs(&self) -> GitResult<Snapshot> {
        let refs = self.heads_and_tags()?;
        let (branch, commit) = match self.read_head()? {
            Head::Branch(full) => {
                let commit = refs.get(&full).cloned();
                (Some(full), commit)
            }
            Head::Detached(hash) => (None, Some(hash)),
        };
        Ok(Snapshot {
            place: Place {
                branch,
                commit,
                tree: None,
            },
            refs,
            stashes: self.stash_hashes()?,
            config: std::fs::read_to_string(self.common_dir().join("config")).unwrap_or_default(),
        })
    }

    fn uses_reftable(&self) -> bool {
        self.common_dir().join("reftable").exists() || self.git_dir().join("reftable").exists()
    }

    /// ブランチとタグ。ふつうのリポジトリでは、参照のファイルを直接読む。
    fn heads_and_tags(&self) -> GitResult<BTreeMap<String, String>> {
        if !self.uses_reftable()
            && let Some(refs) = read_ref_files(self.common_dir())
        {
            return Ok(refs);
        }
        let out = self.run([
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(symref)",
            "refs/heads/",
            "refs/tags/",
        ])?;
        let refs = out.lines().filter_map(|l| {
            let mut f = l.split('\0');
            let (name, hash, alias) = (f.next()?, f.next()?, f.next()?);
            // 別名は、指している先と一緒に動く
            alias.is_empty().then(|| (name.into(), hash.into()))
        });
        Ok(refs.collect())
    }

    /// スタッシュのハッシュと説明。新しい順。
    fn stash_hashes(&self) -> GitResult<Vec<(String, String)>> {
        if self.uses_reftable() {
            let all = self.stashes()?;
            return Ok(all.into_iter().map(|s| (s.hash, s.message)).collect());
        }
        let log = std::fs::read(self.common_dir().join("logs/refs/stash")).unwrap_or_default();
        // 形式: <前> <後> <名前> <メール> <時刻> <時差> TAB <説明>
        let log = String::from_utf8_lossy(&log);
        let entries = log.lines().rev().filter_map(|l| {
            let (head, message) = l.split_once('\t').unwrap_or((l, ""));
            Some((head.split(' ').nth(1)?.to_string(), message.to_string()))
        });
        Ok(entries.collect())
    }

    /// ステージの中身を tree にする。コンフリクト中は None。
    fn index_tree(&self) -> GitResult<Option<String>> {
        match self.run(["write-tree"]) {
            Ok(tree) => Ok(Some(tree.trim().to_string())),
            Err(e) => match self.run(["ls-files", "-u"])?.is_empty() {
                true => Err(e),
                false => Ok(None),
            },
        }
    }

    /// 設定のファイルの中身から、`branch.*` を取り出す。
    fn branch_config(&self, text: &str) -> GitResult<Vec<(String, String)>> {
        if !text.contains("[branch") {
            return Ok(Vec::new());
        }
        let args = ["config", "--file", "-", "-z", "--get-regexp", r"^branch\."];
        let out = match self.run_with_input(args, Some(text)) {
            Ok(out) => out,
            // 1 つもなければ終了コード 1 になる
            Err(e) if e.message == "exit code 1" => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let entries = out.split('\0').filter(|s| !s.is_empty()).map(|s| {
            let (key, value) = s.split_once('\n').unwrap_or((s, ""));
            (key.to_string(), value.to_string())
        });
        Ok(entries.collect())
    }

    /// ステージしていない変更のある、追跡中のファイル。
    fn unstaged_files(&self) -> GitResult<Vec<String>> {
        let _ = self.run_raw(["update-index", "-q", "--refresh"]);
        Ok(list(&self.run(["diff-files", "--name-only", "-z"])?))
    }

    /// どれかのリモートのブランチから辿れるコミットか。
    pub(super) fn is_published(&self, commit: &str) -> GitResult<bool> {
        let out = self.run(["rev-list", "--max-count=1", commit, "--not", "--remotes"])?;
        Ok(out.trim().is_empty())
    }

    /// 途中で止まっている操作の印。続けている間は変わらない。
    fn progress_token(&self) -> Option<String> {
        let ip = self.in_progress()?;
        let read = |file: &str| {
            let text = std::fs::read_to_string(self.git_dir().join(file)).unwrap_or_default();
            text.trim().to_string()
        };
        Some(match ip {
            InProgress::Rebase => ["merge", "apply"]
                .iter()
                .map(|k| {
                    let (a, b) = (format!("rebase-{k}/orig-head"), format!("rebase-{k}/onto"));
                    format!("rebase {} {}", read(&a), read(&b))
                })
                .collect::<Vec<_>>()
                .join(" "),
            InProgress::Merge => format!("merge {}", read("MERGE_HEAD")),
            InProgress::CherryPick => format!("cherry-pick {}", read("CHERRY_PICK_HEAD")),
            InProgress::Revert => format!("revert {}", read("REVERT_HEAD")),
        })
    }

    // ---------------------------------------------------------------
    // 戻す前に確かめる
    // ---------------------------------------------------------------

    /// 記録 `id` を元に戻すとどうなるか。戻せなければ理由を返す。何も変えない。
    pub fn undo_plan(&self, id: u64) -> GitResult<Result<Plan, Refusal>> {
        let log = self.read_undo_log()?;
        if log.interrupted().is_some() {
            return Ok(Err(Refusal::Undoing));
        }
        let Some(record) = log.next().filter(|r| r.id == id).cloned() else {
            return Ok(Err(Refusal::NotFound));
        };
        if let Err(refusal) = self.check_undo(&record)? {
            return Ok(Err(refusal));
        }
        let (from, to) = (&record.after.commit, &record.before.commit);
        let history = |commit: &Option<String>| -> GitResult<Vec<PlanCommit>> {
            let Some(c) = commit else {
                return Ok(Vec::new());
            };
            let out = self.run([
                "log",
                "--first-parent",
                "--max-count=3",
                "--format=%H%x00%s",
                c,
                "--",
            ])?;
            Ok(out
                .lines()
                .filter_map(|l| l.split_once('\0'))
                .map(|(hash, subject)| PlanCommit {
                    hash: hash.into(),
                    subject: subject.into(),
                })
                .collect())
        };
        let count = || -> GitResult<(usize, usize)> {
            if from == to {
                return Ok((0, 0));
            }
            let mut args = vec![
                "rev-list".to_string(),
                "--count".into(),
                "--left-right".into(),
            ];
            args.push(match (from, to) {
                (Some(a), Some(b)) => format!("{a}...{b}"),
                (Some(a), None) | (None, Some(a)) => a.clone(),
                (None, None) => return Ok((0, 0)),
            });
            let out = self.run(&args)?;
            let mut n = out.split_whitespace().map(|n| n.parse().unwrap_or(0));
            let (left, right) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
            // 片方だけのときは、どちら側の印も付かず、右に数えられる
            Ok(if to.is_none() {
                (left + right, 0)
            } else {
                (left, right)
            })
        };
        let staged = || -> GitResult<Vec<String>> {
            let (true, Some(from)) = (
                matches!(record.what, Kind::Commit { .. } | Kind::Amend { .. }),
                from,
            ) else {
                return Ok(Vec::new());
            };
            let files = self.changed_files(to.as_deref(), from)?;
            Ok(files.into_iter().map(|f| f.path).collect())
        };
        let (now, then, count, staged, status) = std::thread::scope(|s| {
            let now = s.spawn(|| history(from));
            let then = s.spawn(|| history(to));
            let count = s.spawn(count);
            let staged = s.spawn(staged);
            let status = self.status();
            (join(now), join(then), join(count), join(staged), status)
        });
        let (leaving, returning) = count?;
        let status = status?;
        let paths: HashSet<&str> = status
            .staged
            .iter()
            .chain(&status.unstaged)
            .map(|e| e.change.path.as_str())
            .collect();
        Ok(Ok(Plan {
            now: now?,
            then: then?,
            staged: staged?,
            uncommitted: paths.len(),
            leaving,
            returning,
            unpublished: record
                .refs
                .iter()
                .filter(|m| m.after.is_some())
                .all(|m| !m.published),
            record,
        }))
    }

    /// 今の状態が記録の「後」と同じで、戻しても何も失われないか。
    fn check_undo(&self, r: &Record) -> GitResult<Result<(), Refusal>> {
        if self.in_progress().is_some() || self.is_bisecting() {
            return Ok(Err(Refusal::InProgress));
        }
        let mode = r.what.files();
        let files = mode != Files::Keep && r.before.tree != r.after.tree;
        if mode != Files::Keep && (r.before.tree.is_none() || r.after.tree.is_none()) {
            return Ok(Err(Refusal::Incomplete));
        }
        let now = self.snapshot()?;
        let Some(index) = &now.place.tree else {
            return Ok(Err(Refusal::Conflicted));
        };
        // HEAD を動かす記録だけでなく、ファイルを戻す記録でも、開いている場所が同じことを確かめる
        let moves_head = r.before.branch != r.after.branch
            || r.before.commit != r.after.commit
            || files
            || matches!(r.what, Kind::Stash { .. });
        if moves_head && (now.place.branch != r.after.branch || now.place.commit != r.after.commit)
        {
            return Ok(Err(Refusal::Moved(branch_name(&r.after).to_string())));
        }
        for m in &r.refs {
            let name = short_ref(&m.name);
            if now.refs.get(&m.name) != m.after.as_ref() {
                return Ok(Err(Refusal::Moved(name)));
            }
            let rewrites = m.before.is_some() || matches!(r.what, Kind::Commit { .. });
            if let Some(after) = &m.after
                && rewrites
                && !m.published
                && m.name.starts_with("refs/heads/")
                && self.is_published(after)?
            {
                return Ok(Err(Refusal::Published(name)));
            }
        }
        // コミットを直接開いた状態でのコミット
        if let (Kind::Commit { .. } | Kind::Amend { .. }, true, Some(c)) =
            (&r.what, r.refs.is_empty(), &r.after.commit)
            && self.is_published(c)?
        {
            return Ok(Err(Refusal::Published(short(c).to_string())));
        }
        if let Some(name) = self.used_elsewhere(r)? {
            return Ok(Err(Refusal::OtherWorktree(short_ref(&name))));
        }
        if let Some(s) = &r.stash {
            let there = now.stashes.iter().any(|(hash, _)| *hash == s.hash);
            match r.what {
                Kind::Stash { .. } if !there => return Ok(Err(Refusal::StashGone)),
                Kind::DropStash { .. } if there => return Ok(Err(Refusal::NotFound)),
                _ => {}
            }
        }
        let loss = match (&r.before.tree, &r.after.tree, &r.stash, &r.what) {
            (Some(before), Some(after), ..) if files => {
                self.would_lose(after, before, index, mode)?
            }
            (_, _, Some(s), Kind::Stash { .. }) => self.stash_would_lose(&s.hash, index)?,
            _ => Loss::default(),
        };
        if !loss.files.is_empty() {
            return Ok(Err(Refusal::WouldLose(loss)));
        }
        Ok(Ok(()))
    }

    /// 動かす参照のうち、別の worktree で開いているか、その途中で使っているもの。
    fn used_elsewhere(&self, r: &Record) -> GitResult<Option<String>> {
        if r.refs.is_empty() || !self.common_dir().join("worktrees").exists() {
            return Ok(None);
        }
        let mut args = vec![
            "for-each-ref".to_string(),
            "--format=%(refname)%00%(worktreepath)%00%(HEAD)".into(),
        ];
        args.extend(r.refs.iter().map(|m| m.name.clone()));
        let out = self.run(&args)?;
        let opened = out.lines().find_map(|l| {
            let mut f = l.split('\0');
            let (name, path, head) = (f.next()?, f.next()?, f.next()?);
            (!path.is_empty() && head != "*").then(|| name.to_string())
        });
        if opened.is_some() {
            return Ok(opened);
        }
        let busy = self.busy_branches();
        Ok(r.refs
            .iter()
            .find(|m| busy.contains(&m.name))
            .map(|m| m.name.clone()))
    }

    /// ステージと作業中のファイルを `from` から `to` にすると失われる変更。`index` は今のステージ。
    fn would_lose(&self, from: &str, to: &str, index: &str, mode: Files) -> GitResult<Loss> {
        let changes = self.tree_changes(from, to)?;
        if changes.is_empty() {
            return Ok(Loss::default());
        }
        if mode == Files::Index {
            // 作業中のファイルは変えない。ステージだけにある内容（ファイルとも違う）が失われる
            if index == from {
                return Ok(Loss::default());
            }
            let staged_from = self.index_differs(from)?;
            let current = self.tree_changes(to, index)?;
            let current: Vec<Change> = current.into_iter().filter(|c| c.new.is_some()).collect();
            let differs = self.files_differ(&current, |c| c.new.as_ref())?;
            let mine: HashSet<&str> = changes.iter().map(|c| c.path.as_str()).collect();
            let files = differs
                .into_iter()
                .filter(|p| staged_from.contains(p) && mine.contains(p.as_str()))
                .collect();
            return Ok(Loss {
                files,
                can_stash: true,
                untracked: false,
            });
        }
        let (kept, blockers) = std::thread::scope(|s| {
            let blockers = s.spawn(|| self.pull_blockers(from, to));
            let kept = self.not_as(&changes, from, index, |c| c.old.is_some());
            (kept, join(blockers))
        });
        let (mut kept, blockers) = (kept?, blockers?);
        if !kept.is_empty() {
            // もう戻した先と同じ内容になっているものは、戻しても変わらない
            let also = self.not_as(&changes, to, index, |c| c.new.is_some())?;
            kept.retain(|p| also.contains(p));
        }
        // 戻すと現れるファイルの場所に、追加していないファイルがある
        let mut files: BTreeSet<String> = kept.into_iter().collect();
        let untracked = !blockers.is_empty();
        files.extend(blockers.iter().cloned());
        Ok(Loss {
            files: files.into_iter().collect(),
            can_stash: !self.any_ignored(&blockers)?,
            untracked,
        })
    }

    /// `changes` のうち、ステージか作業中のファイルが `tree` と違うもの。
    fn not_as(
        &self,
        changes: &[Change],
        tree: &str,
        index: &str,
        exists: impl Fn(&Change) -> bool,
    ) -> GitResult<HashSet<String>> {
        let args = ["diff", "--name-only", "--no-renames", "--no-ext-diff"];
        let args = args
            .into_iter()
            .chain(["--ignore-submodules", "-z", tree, "--"]);
        let mut differs: HashSet<String> = list(&self.run(args)?).into_iter().collect();
        if index != tree {
            differs.extend(self.index_differs(tree)?);
        }
        let there = |c: &Change| {
            let meta = std::fs::symlink_metadata(self.root().join(&c.path));
            meta.is_ok_and(|m| !m.is_dir())
        };
        let found = changes
            .iter()
            .filter(|c| differs.contains(&c.path) || (!exists(c) && there(c)));
        Ok(found.map(|c| c.path.clone()).collect())
    }

    /// スタッシュを取り出すとぶつかる変更。
    fn stash_would_lose(&self, stash: &str, index: &str) -> GitResult<Loss> {
        let tree = |rev: String| self.run(["rev-parse", "--verify", "-q", &rev]);
        let base = tree(format!("{stash}^1^{{tree}}"))?.trim().to_string();
        let mut loss = Loss::default();
        for part in [format!("{stash}^{{tree}}"), format!("{stash}^2^{{tree}}")] {
            let part = tree(part)?.trim().to_string();
            let l = self.would_lose(&base, &part, index, Files::Update)?;
            loss.files.extend(l.files);
        }
        if let Ok(untracked) = tree(format!("{stash}^3^{{tree}}")) {
            let empty = self.empty_tree()?;
            loss.files
                .extend(self.pull_blockers(&empty, untracked.trim())?);
        }
        loss.files.sort();
        loss.files.dedup();
        // しまい直しても同じ場所に戻すだけなので、スタッシュは勧めない
        Ok(loss)
    }

    fn any_ignored(&self, paths: &[String]) -> GitResult<bool> {
        if paths.is_empty() {
            return Ok(false);
        }
        let input: String = paths.iter().map(|p| format!("{p}\0")).collect();
        // 1 つも当てはまらなければ終了コード 1 になる
        match self.run_with_input(["check-ignore", "-z", "--stdin"], Some(&input)) {
            Ok(out) => Ok(!out.is_empty()),
            Err(e) if e.message == "exit code 1" => Ok(false),
            Err(e) => Err(e),
        }
    }

    // ---------------------------------------------------------------
    // 戻す
    // ---------------------------------------------------------------

    /// 記録 `id` を元に戻す。直前にもう 1 度確かめ、途中で失敗したら戻す前の状態にする。
    pub fn undo(&self, id: u64) -> GitResult<Result<Undone, Refusal>> {
        let mut log = self.read_undo_log()?;
        if log.interrupted().is_some() {
            return Ok(Err(Refusal::Undoing));
        }
        let Some(r) = log.next().filter(|r| r.id == id).cloned() else {
            return Ok(Err(Refusal::NotFound));
        };
        if let Err(refusal) = self.check_undo(&r)? {
            return Ok(Err(refusal));
        }
        let message = match (&r.what, &r.after.commit) {
            (Kind::Commit { .. } | Kind::Amend { .. }, Some(c)) => Some(
                self.run(["log", "-1", "--format=%B", c, "--"])?
                    .trim_end()
                    .to_string(),
            ),
            _ => None,
        };
        match &r.what {
            Kind::RenameBranch { old, new } => self.rename_branch(new, old)?,
            Kind::Stash { .. } => self.take_out_stash(&r)?,
            Kind::DropStash { .. } => self.put_back_stash(&r)?,
            _ => {
                log.undoing = Some(Undoing {
                    id,
                    config: self.snapshot_refs()?.config,
                });
                self.save_undo_log(&log)?;
                if let Err(e) = self.move_back(&r) {
                    #[cfg(test)]
                    if tests::crashed() {
                        return Err(e);
                    }
                    // 戻しきれなかったときは印を残し、画面から選び直せるようにする
                    let _ = self.undo_rollback();
                    return Err(e);
                }
            }
        }
        #[cfg(test)]
        tests::fail_point("done")?;
        let mut log = self.read_undo_log()?;
        log.undoing = None;
        log.records.retain(|x| x.id != id);
        self.save_undo_log(&log)?;
        let _ = self.release(std::slice::from_ref(&r));
        Ok(Ok(Undone {
            what: r.what,
            message,
            stashed: false,
        }))
    }

    /// 失われる変更をスタッシュにしまってから元に戻す。戻せなかったら、しまった変更を取り出す。
    pub fn undo_with_stash(&self, id: u64, message: &str) -> GitResult<Result<Undone, Refusal>> {
        let log = self.read_undo_log()?;
        let Some(r) = log.next().filter(|r| r.id == id) else {
            return Ok(Err(Refusal::NotFound));
        };
        let loss = match self.check_undo(r)? {
            Ok(()) => return self.undo(id),
            Err(Refusal::WouldLose(loss)) if loss.can_stash => loss,
            Err(other) => return Ok(Err(other)),
        };
        let top = |repo: &Repo| -> GitResult<Option<String>> {
            Ok(repo.stashes()?.into_iter().next().map(|s| s.hash))
        };
        let old = top(self)?;
        self.stash_push(message, loss.untracked)?;
        let new = top(self)?.filter(|h| Some(h) != old.as_ref());
        let result = self.undo(id);
        match (&result, new) {
            (Ok(Ok(_)), _) | (_, None) => {}
            (_, Some(stash)) => {
                self.run(["stash", "apply", "--index", "-q", &stash])?;
                self.drop_stash_by_hash(&stash)?;
            }
        }
        Ok(result?.map(|u| Undone { stashed: true, ..u }))
    }

    /// 途中で止まった「元に戻す」を終わらせる。いったん始める前の状態にして、やり直す。
    pub fn undo_finish(&self) -> GitResult<Result<Undone, Refusal>> {
        let Some(id) = self.read_undo_log()?.interrupted().map(|r| r.id) else {
            return Ok(Err(Refusal::NotFound));
        };
        match self.undo_rollback()? {
            Settled::Restored => self.undo(id),
            Settled::LeftAsIs => Ok(Err(Refusal::Moved("HEAD".into()))),
        }
    }

    /// 途中で止まった「元に戻す」を、始める前の状態に戻す。
    ///
    /// どこまで進んでいたかは、参照とファイルを見て判断する。記録の「前」と「後」のどちらでも
    /// ないものがあれば、そのあとに誰かが変えたものなので上書きしない。
    pub fn undo_rollback(&self) -> GitResult<Settled> {
        let mut log = self.read_undo_log()?;
        let Some(r) = log.interrupted().cloned() else {
            log.undoing = None;
            self.save_undo_log(&log)?;
            return Ok(Settled::LeftAsIs);
        };
        let known =
            |now: Option<&String>, m: &RefMove| now == m.after.as_ref() || now == m.before.as_ref();
        self.clear_stale_lock()?;
        let now = self.snapshot()?;
        let head = &now.place.branch;
        let detached = head.is_none();
        let commit_known =
            now.place.commit == r.after.commit || now.place.commit == r.before.commit;
        let same = (head == &r.after.branch || head == &r.before.branch)
            && r.refs.iter().all(|m| known(now.refs.get(&m.name), m))
            && (!detached || commit_known)
            && self.in_progress().is_none();
        if !same {
            log.undoing = None;
            self.save_undo_log(&log)?;
            return Ok(Settled::LeftAsIs);
        }
        if let (Some(before), Some(after)) = (&r.before.tree, &r.after.tree)
            && before != after
        {
            match r.what.files() {
                Files::Keep => {}
                Files::Index => self.set_index(&self.tree_changes(before, after)?)?,
                Files::Update => self.files_back(before, after)?,
            }
        }
        let back = Record {
            before: r.after.clone(),
            after: r.before.clone(),
            refs: r
                .refs
                .iter()
                .map(|m| RefMove {
                    before: m.after.clone(),
                    after: m.before.clone(),
                    ..m.clone()
                })
                .collect(),
            config: match log.undoing.take() {
                Some(u) if makes_branch(&r) => self.branch_config(&u.config)?,
                _ => Vec::new(),
            },
            ..r.clone()
        };
        self.move_refs(&back, &now)?;
        self.restore_config(&back)?;
        log.undoing = None;
        self.save_undo_log(&log)?;
        Ok(Settled::Restored)
    }

    /// ファイル → 参照 → HEAD → 消す参照 → 設定、の順に「前」へ戻す。
    fn move_back(&self, r: &Record) -> GitResult<()> {
        #[cfg(test)]
        tests::fail_point("start")?;
        if let (Some(before), Some(after)) = (&r.before.tree, &r.after.tree)
            && before != after
        {
            match r.what.files() {
                Files::Keep => {}
                Files::Index => self.set_index(&self.tree_changes(after, before)?)?,
                Files::Update => self.move_files(after, before)?,
            }
        }
        #[cfg(test)]
        tests::fail_point("files")?;
        self.move_refs(r, &self.snapshot_refs()?)?;
        self.restore_config(r)?;
        #[cfg(test)]
        tests::fail_point("config")?;
        if matches!(r.what, Kind::Merge { squash: true, .. }) {
            // 次のコミットのメッセージの下書きとして git が残したもの
            let _ = std::fs::remove_file(self.git_dir().join("SQUASH_MSG"));
        }
        Ok(())
    }

    /// ステージと作業中のファイルを `from` から `to` にする。手元の変更とぶつかるなら、git が
    /// 何も変えずに断る。
    fn move_files(&self, from: &str, to: &str) -> GitResult<()> {
        let _ = self.run_raw(["update-index", "-q", "--refresh"]);
        self.run(["read-tree", "-m", "-u", from, to]).map(drop)
    }

    /// 参照と HEAD を「前」に戻す。もう「前」になっているものはそのままにする。
    fn move_refs(&self, r: &Record, now: &Snapshot) -> GitResult<()> {
        let note = "ferroline: undo";
        let todo = |m: &&RefMove| now.refs.get(&m.name) != m.before.as_ref();
        let mut input = String::new();
        for m in r.refs.iter().filter(todo) {
            match (&m.before, &m.after) {
                (Some(b), Some(a)) => input += &format!("update {}\0{b}\0{a}\0", m.name),
                (Some(b), None) => input += &format!("create {}\0{b}\0", m.name),
                (None, _) => {}
            }
        }
        if !input.is_empty() {
            self.run_with_input(["update-ref", "-z", "-m", note, "--stdin"], Some(&input))?;
        }
        #[cfg(test)]
        tests::fail_point("refs")?;
        match (&r.before.branch, &r.before.commit) {
            (Some(b), _) if now.place.branch.as_ref() != Some(b) => {
                self.run(["symbolic-ref", "-m", note, "HEAD", b])?;
            }
            (None, Some(c))
                if now.place.branch.is_some() || now.place.commit != Some(c.clone()) =>
            {
                self.run(["update-ref", "--no-deref", "-m", note, "HEAD", c])?;
            }
            _ => {}
        }
        #[cfg(test)]
        tests::fail_point("head")?;
        let mut input = String::new();
        for m in r.refs.iter().filter(todo) {
            if let (None, Some(a)) = (&m.before, &m.after) {
                input += &format!("delete {}\0{a}\0", m.name);
            }
        }
        if !input.is_empty() {
            self.run_with_input(["update-ref", "-z", "-m", note, "--stdin"], Some(&input))?;
        }
        #[cfg(test)]
        tests::fail_point("deleted")?;
        Ok(())
    }

    /// 作った・消したブランチの設定を、操作する前と同じにする。
    fn restore_config(&self, r: &Record) -> GitResult<()> {
        if !makes_branch(r) {
            return Ok(());
        }
        let now = self.branch_config(&self.snapshot_refs()?.config)?;
        for m in &r.refs {
            if m.before.is_some() == m.after.is_some() {
                continue;
            }
            let of = |all: &[(String, String)]| -> Vec<(String, String)> {
                let mine = all.iter().filter(|(k, _)| is_config_of(k, &m.name));
                mine.cloned().collect()
            };
            let (have, want) = (of(&now), of(&r.config));
            if have == want {
                continue;
            }
            if !have.is_empty() {
                let section = format!("branch.{}", short_ref(&m.name));
                self.run(["config", "--local", "--remove-section", &section])?;
            }
            for (key, value) in want {
                self.run(["config", "--local", "--add", &key, &value])?;
            }
        }
        Ok(())
    }

    /// 途中まで進んだかもしれないファイルを、`to`（元に戻す前）にそろえる。
    fn files_back(&self, from: &str, to: &str) -> GitResult<()> {
        let changes = self.tree_changes(from, to)?;
        let staged = self.index_differs(to)?;
        if changes.iter().any(|c| staged.contains(&c.path)) {
            // ステージは最後に書かれるので、ファイルもすべて進んでいる
            return self.move_files(from, to);
        }
        let not_from = self.files_differ(&changes, |c| c.old.as_ref())?;
        let not_to = self.files_differ(&changes, |c| c.new.as_ref())?;
        let mut unknown = Vec::new();
        let (mut remove, mut write) = (Vec::new(), String::new());
        for c in changes.iter().filter(|c| not_to.contains(&c.path)) {
            let full = self.root().join(&c.path);
            let missing = std::fs::symlink_metadata(&full).is_err();
            if !missing && not_from.contains(&c.path) && !full.is_dir() {
                unknown.push(c.path.clone());
            } else if c.new.is_some() {
                write += &format!("{}\0", c.path);
                if !missing && !full.is_dir() {
                    remove.push(full);
                }
            } else {
                remove.push(full);
            }
        }
        if !unknown.is_empty() {
            return Err(GitError {
                command: "ferroline: 元に戻す".into(),
                message: crate::text::undo_unknown_files(&unknown),
            });
        }
        for full in remove {
            std::fs::remove_file(&full).map_err(|e| GitError {
                command: format!("remove {}", full.display()),
                message: e.to_string(),
            })?;
            // 空になったフォルダも、git と同じように片づける
            let mut dir = full.parent();
            while let Some(d) = dir.filter(|d| *d != self.root()) {
                if std::fs::remove_dir(d).is_err() {
                    break;
                }
                dir = d.parent();
            }
        }
        if !write.is_empty() {
            self.run_with_input(
                ["checkout-index", "-f", "-u", "-z", "--stdin"],
                Some(&write),
            )?;
        }
        Ok(())
    }

    /// 電源が切れたときなどに残った、ステージの鍵のファイルをどける。
    /// 動いている git のものかもしれないので、しばらく変わっていないものだけにする。
    pub(super) fn clear_stale_lock(&self) -> GitResult<()> {
        let lock = self.git_dir().join("index.lock");
        let Ok(age) = std::fs::metadata(&lock)
            .and_then(|m| m.modified())
            .map(|t| t.elapsed().unwrap_or_default())
        else {
            return Ok(());
        };
        if age.as_secs() < 60 {
            return Err(GitError {
                command: lock.display().to_string(),
                message: crate::text::GIT_STILL_RUNNING.into(),
            });
        }
        let _ = std::fs::rename(&lock, self.own_dir().join("index.lock.old"));
        Ok(())
    }

    fn take_out_stash(&self, r: &Record) -> GitResult<()> {
        let Some(s) = &r.stash else { return Ok(()) };
        self.run(["stash", "apply", "--index", "-q", &s.hash])?;
        self.drop_stash_by_hash(&s.hash)
    }

    /// 消したスタッシュを、元の順番に戻す。上にあるものを積み直してから古いほうを消すので、
    /// 途中で止まっても失われない。
    fn put_back_stash(&self, r: &Record) -> GitResult<()> {
        let Some(s) = &r.stash else { return Ok(()) };
        let now = self.stashes()?;
        let above: Vec<_> = now.iter().take(s.index).collect();
        self.run(["stash", "store", "-m", &s.message, &s.hash])?;
        for a in above.iter().rev() {
            self.run(["stash", "store", "-m", &a.message, &a.hash])?;
        }
        for _ in &above {
            let old = format!("stash@{{{}}}", above.len() + 1);
            self.run(["stash", "drop", "-q", &old])?;
        }
        Ok(())
    }

    /// スタッシュはほかの worktree と共有なので、番号はその場で探す。
    pub(super) fn drop_stash_by_hash(&self, hash: &str) -> GitResult<()> {
        match self.stashes()?.iter().position(|s| s.hash == hash) {
            Some(i) => self.stash_drop(&format!("stash@{{{i}}}")),
            None => Ok(()),
        }
    }

    // ---------------------------------------------------------------
    // tree とファイルを比べる
    // ---------------------------------------------------------------

    fn tree_changes(&self, from: &str, to: &str) -> GitResult<Vec<Change>> {
        if from == to {
            return Ok(Vec::new());
        }
        let out = self.run([
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--raw",
            from,
            to,
            "--",
        ])?;
        let mut fields = out.split('\0');
        let mut changes = Vec::new();
        // 形式: :<前のモード> <後のモード> <前の内容> <後の内容> <種類> NUL <パス>
        while let (Some(head), Some(path)) = (fields.next(), fields.next()) {
            let f: Vec<&str> = head.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old, new, _] = f[..] else {
                continue;
            };
            let side = |mode: &str, hash: &str| {
                (mode != "000000").then(|| (mode.to_string(), hash.to_string()))
            };
            changes.push(Change {
                path: path.to_string(),
                old: side(old_mode, old),
                new: side(new_mode, new),
            });
        }
        Ok(changes)
    }

    /// ステージの中身が `tree` と違うファイル。
    fn index_differs(&self, tree: &str) -> GitResult<HashSet<String>> {
        let out = self.run([
            "diff-index",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            tree,
            "--",
        ])?;
        Ok(list(&out).into_iter().collect())
    }

    /// 作業中のファイルが、`side` の内容と違うもの。`side` でないはずのファイルがあれば、それも含む。
    ///
    /// 改行の変換やシンボリックリンクの扱いを git と同じにするため、調べるファイルだけを入れた
    /// 一時的なステージを作って比べる。
    fn files_differ(
        &self,
        changes: &[Change],
        side: impl Fn(&Change) -> Option<&(String, String)>,
    ) -> GitResult<HashSet<String>> {
        let hidden = self.sparse_paths()?;
        let mut differs = HashSet::new();
        let mut input = String::new();
        for c in changes {
            match side(c) {
                Some((mode, _)) if mode == SUBMODULE => {}
                Some(_) if hidden.contains(&c.path) => {}
                Some((mode, hash)) => input += &format!("{mode} {hash}\t{}\0", c.path),
                None => {
                    let meta = std::fs::symlink_metadata(self.root().join(&c.path));
                    if meta.is_ok_and(|m| !m.is_dir()) {
                        differs.insert(c.path.clone());
                    }
                }
            }
        }
        if input.is_empty() {
            return Ok(differs);
        }
        let io_err = |e: std::io::Error| GitError {
            command: "ferroline: index".into(),
            message: e.to_string(),
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(self.own_dir()).map_err(io_err)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let file = self
            .own_dir()
            .join(format!("index-{}-{n}", std::process::id()));
        let path = file.to_string_lossy().into_owned();
        let env = [("GIT_INDEX_FILE", path.as_str())];
        let result = (|| {
            self.run_full(["update-index", "-z", "--index-info"], Some(&input), &env)?;
            // 中身が同じかを確かめる。違うものがあると終了コード 1 になる
            let _ = self.run_full(["update-index", "-q", "--refresh"], None, &env);
            self.run_full(["diff-files", "--name-only", "-z"], None, &env)
        })();
        let _ = std::fs::remove_file(&file);
        differs.extend(list(&result?));
        Ok(differs)
    }

    /// sparse checkout で、手元に出していないファイル。
    fn sparse_paths(&self) -> GitResult<HashSet<String>> {
        if !self.git_dir().join("info/sparse-checkout").exists() {
            return Ok(HashSet::new());
        }
        let out = self.run(["ls-files", "-t", "-z"])?;
        Ok(out
            .split('\0')
            .filter_map(|l| l.strip_prefix("S "))
            .map(str::to_string)
            .collect())
    }

    /// 作業中のファイルを変えずに、ステージの中身だけを `new` 側にする。
    fn set_index(&self, changes: &[Change]) -> GitResult<()> {
        // ファイルとフォルダが入れ替わることがあるので、消すほうを先にする
        let mut input = String::new();
        for c in changes.iter().filter(|c| c.new.is_none()) {
            input += &format!("0 {NO_OBJECT}\t{}\0", c.path);
        }
        for c in changes {
            if let Some((mode, hash)) = &c.new {
                input += &format!("{mode} {hash}\t{}\0", c.path);
            }
        }
        self.run_with_input(["update-index", "-z", "--index-info"], Some(&input))?;
        let _ = self.run_raw(["update-index", "-q", "--refresh"]);
        Ok(())
    }
}

/// ブランチを作った・消した記録か。
fn makes_branch(r: &Record) -> bool {
    let mut refs = r.refs.iter();
    refs.any(|m| m.before.is_some() != m.after.is_some() && m.name.starts_with("refs/heads/"))
}

/// `.git` の中のファイルから、ブランチとタグを読む。読めないものがあれば None（git に任せる）。
fn read_ref_files(git: &Path) -> Option<BTreeMap<String, String>> {
    fn walk(dir: &Path, name: &str, refs: &mut BTreeMap<String, Option<String>>) -> Option<()> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Some(());
        };
        for e in entries {
            let e = e.ok()?;
            let name = format!("{name}/{}", e.file_name().to_str()?);
            if e.file_type().ok()?.is_dir() {
                walk(&e.path(), &name, refs)?;
            } else if !name.ends_with(".lock") {
                let text = std::fs::read_to_string(e.path()).ok()?;
                let text = text.trim();
                let hash = text.len() >= 40 && text.bytes().all(|b| b.is_ascii_hexdigit());
                // 別名は、指している先と一緒に動くので数えない
                if !hash && !text.starts_with("ref:") {
                    return None;
                }
                refs.insert(name, hash.then(|| text.to_string()));
            }
        }
        Some(())
    }
    let mut refs = BTreeMap::new();
    // まとめる処理（pack-refs）と重なっても見落とさないよう、1 つずつのファイルを先に読む
    for kind in ["refs/heads", "refs/tags"] {
        walk(&git.join(kind), kind, &mut refs)?;
    }
    if let Ok(packed) = std::fs::read_to_string(git.join("packed-refs")) {
        for line in packed.lines() {
            if let Some((hash, name)) = line.split_once(' ')
                && (name.starts_with("refs/heads/") || name.starts_with("refs/tags/"))
                && !line.starts_with('#')
            {
                refs.entry(name.into()).or_insert(Some(hash.into()));
            }
        }
    }
    Some(
        refs.into_iter()
            .filter_map(|(n, h)| Some((n, h?)))
            .collect(),
    )
}

fn blank_record(what: Kind) -> Record {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    Record {
        // 記録は worktree ごとだが、隠し参照は共有なので、ぶつからない番号にする
        id: now.as_nanos() as u64,
        time: now.as_secs() as i64,
        what,
        before: Place::default(),
        after: Place::default(),
        refs: Vec::new(),
        config: Vec::new(),
        stash: None,
        lost: Vec::new(),
        kept: 0,
    }
}

/// スカッシュのマージが止まったときの印。HEAD は動かない。
fn unmerged_token(s: &Snapshot) -> String {
    format!("unmerged {}", s.place.commit.as_deref().unwrap_or_default())
}

fn is_config_of(key: &str, full_name: &str) -> bool {
    key.strip_prefix("branch.")
        .and_then(|k| k.rsplit_once('.'))
        .is_some_and(|(name, _)| Some(name) == full_name.strip_prefix("refs/heads/"))
}

/// 画面に出す名前（`refs/heads/` などを除く）。
pub(super) fn short_ref(full: &str) -> String {
    full.strip_prefix("refs/heads/")
        .or_else(|| full.strip_prefix("refs/tags/"))
        .unwrap_or(full)
        .to_string()
}

/// 今のブランチの名前。コミットを直接開いていれば、短いハッシュ。
fn branch_name(p: &Place) -> &str {
    match (&p.branch, &p.commit) {
        (Some(b), _) => b.strip_prefix("refs/heads/").unwrap_or(b),
        (None, Some(c)) => short(c),
        _ => "HEAD",
    }
}

fn list(out: &str) -> Vec<String> {
    let files = out.split('\0').filter(|p| !p.is_empty());
    files.map(str::to_string).collect()
}

/// 書きかけを残さないよう、別のファイルに書いてから置き換える。
pub(super) fn write_json<T: Serialize>(path: &std::path::Path, value: &T) -> GitResult<()> {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
        let mut file = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut file, &text)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| GitError {
        command: format!("write {}", path.display()),
        message: e.to_string(),
    })
}

/// ファイルの中身。ないときだけ None にし、あるのに読めないときはエラーにする。
pub(super) fn read_state(path: &std::path::Path) -> GitResult<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(GitError {
            command: format!("read {}", path.display()),
            message: e.to_string(),
        }),
    }
}

fn join<T>(h: std::thread::ScopedJoinHandle<'_, GitResult<T>>) -> GitResult<T> {
    super::ops::join(h)
}
