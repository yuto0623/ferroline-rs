//! リポジトリ 1 つ分の画面（タブの中身）。状態の持ち方と、読み込み・git 操作の流れ。
//!
//! 描画は `commit_list` / `sidebar` / `details` / `diff_view` に分けている。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;

use crate::auto_fetch::AutoFetch;
use crate::filter::{BranchFilter, Rule};
use crate::git::bisect::Bisect;
use crate::git::conflict::parse_conflicts;
use crate::git::ops::{DiffTarget, InProgress, Order};
use crate::git::pull_all::PullAllReport;
use crate::git::squash::{PatchIds, Unmerged};
use crate::git::submodule::Submodule;
use crate::git::tidy::TidyProgress;
use crate::git::undo::{Kind, Log};
use crate::git::worktree::Worktree;
use crate::git::{
    ChangeKind, Commit, CommitDetail, ConflictFile, ConflictKind, FileChange, FileDiff, GitError,
    GitResult, Pick, RefKind, RefLabel, Refs, Repo, Status, StatusEntry,
};
use crate::graph::{self, Graph};
use crate::related::Left;
use crate::search::{Hits, SearchIndex};
use crate::settings::{CommitOrder, Settings};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::blame_view::Blame;
use crate::ui::dialogs;
use crate::ui::diff_view::{DiffRows, LinePicks};
use crate::ui::file_list::FileLists;
use crate::ui::picture_view::{Mode, Pictures};
use crate::ui::places::Places;
use crate::ui::pulls::Pulls;
use crate::ui::tidy::Tidy;
use crate::watch::RepoWatcher;

/// 一覧の 1 行が何を表すか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayRow {
    Uncommitted,
    Commit(usize),
}

/// 選んでいる行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Uncommitted,
    Commit(String),
    Commits {
        hashes: HashSet<String>,
        anchor: String,
    },
    /// プルリクエスト。含まれるコミットに色を付ける（手元にあるとき）
    Pull {
        number: u64,
        hashes: HashSet<String>,
        /// 先頭のコミット
        head: String,
    },
}

/// 差分を表示しているファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFile {
    pub target: DiffTarget,
    pub path: String,
    pub old_path: Option<String>,
}

impl OpenFile {
    /// 作業中のファイルの中身を見せているか。
    fn is_worktree(&self) -> bool {
        matches!(self.target, DiffTarget::Unstaged | DiffTarget::Untracked)
    }
}

/// 解決画面で開いているコンフリクトのファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictState {
    pub path: String,
    pub kind: Option<ConflictKind>,
    /// 読み込んだ中身（読み込み中は None）
    pub file: Option<ConflictFile>,
    /// テキストとして読めない
    pub binary: bool,
    /// コンフリクトごとの選び方
    pub picks: Vec<Option<Pick>>,
}

impl ConflictState {
    pub fn picked(&self) -> usize {
        self.picks.iter().filter(|p| p.is_some()).count()
    }

    pub fn all_picked(&self) -> bool {
        !self.picks.is_empty() && self.picks.iter().all(Option::is_some)
    }
}

/// 縦横の分割線のドラッグ中。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resizing {
    Sidebar {
        start_x: f32,
        start_w: f32,
        /// コミット一覧に残す幅。これより狭めると、出ている列が隠れる
        min_list: f32,
    },
    Detail {
        start_x: f32,
        start_w: f32,
        min_list: f32,
    },
    Diff {
        start_y: f32,
        start_h: f32,
    },
    /// 重ねた画像の、前と後の境目
    Swipe,
    /// コミット一覧の列の幅
    Column {
        boundary: crate::settings::Boundary,
        start_x: f32,
        /// ドラッグを始めたときに見えていた幅
        start: crate::settings::ColumnWidths,
        /// そのとき保存してあった幅（窓が狭くて縮めていると `start` と違う）
        saved: crate::settings::ColumnWidths,
        /// メッセージの列を狭めて、ほかの列に使える幅
        spare: f32,
    },
}

/// サイドバーで畳んでいる区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Local,
    Worktrees,
    Remote,
    Submodules,
    Pulls,
    Tags,
    Stashes,
}

pub struct RepoView {
    pub repo: Repo,
    pub(crate) focus: FocusHandle,

    // 読み込んだデータ
    pub commits: Vec<Commit>,
    pub index_of: HashMap<String, usize>,
    pub rows: Vec<DisplayRow>,
    pub graph: Graph,
    pub refs: Refs,
    pub status: Status,
    pub in_progress: Option<InProgress>,
    /// 今のブランチをプルすると上書きされてしまう、追加していないファイル（▼ のメニュー用）
    pub pull_blockers: Vec<String>,
    /// リモートが GitHub ならそのリポジトリ（アイコンの取得に使う）
    pub github: Option<crate::avatar::GitHubRepo>,
    pub limit: usize,
    pub has_more: bool,
    pub loaded_once: bool,
    /// 読み込みを始めたか。起動時、表示していないタブは表示中のタブを読み終えるまで読まない
    pub load_started: bool,
    pub load_error: Option<String>,
    load_gen: u64,
    pub loading: bool,

    // 選択
    pub selection: Option<Selection>,
    pub detail: Option<CommitDetail>,
    pub(super) detail_gen: u64,
    pub open_file: Option<OpenFile>,
    pub diff: Option<Rc<FileDiff>>,
    diff_gen: u64,
    /// 差分を画面の行に直したもの（描くたびに作り直さない）
    pub(super) diff_rows: Option<Rc<DiffRows>>,
    /// ステージするために選んでいる行
    pub(super) line_picks: LinePicks,
    /// 差分の代わりに見せている「行ごとの作者」
    pub(super) blame: Option<Blame>,
    pub(super) blame_gen: u64,
    /// 差分の代わりに見せている画像
    pub(super) pictures: Option<Pictures>,
    /// 画像の見せ方。ほかの画像を開いても同じにする
    pub(super) picture_mode: Mode,
    /// 解決画面（`open_file` の対象が `DiffTarget::Conflict` のとき）
    pub conflict: Option<ConflictState>,
    pub compare_with: Option<String>,
    pub comparison_base: Option<String>,

    // 検索
    pub search: String,
    pub(super) search_index: SearchIndex,
    pub(super) hits: Hits,
    /// 今いる当たりのコミット。読み直しで行がずれても変わらないよう、ハッシュで覚える
    pub(super) current_hit: Option<String>,
    /// 当たりを数え直すたびに増やす（帯の棒を動かすきっかけにする）
    pub(super) hits_version: u64,
    /// 当たりでない行を薄くし始めたとき
    pub(super) dimmed_at: Option<Instant>,

    // 表示
    pub list_scroll: UniformListScrollHandle,
    pub diff_scroll: UniformListScrollHandle,
    pub collapsed_sections: HashSet<Section>,
    /// 表示するブランチの絞り込み。`set_filter` で変える
    pub(super) filter: BranchFilter,
    /// ブランチの名前の数（手元とリモートの同じ名前は 1 本と数える）
    pub(super) branch_count: usize,
    /// サイドバーで開いている、隠しているブランチの並び
    pub(super) hidden_open: HashSet<Left>,
    /// まとめて（squash で）取り込まれたと分かっているブランチの先頭
    landed: Arc<HashSet<String>>,
    /// 上を調べるのに使った値。調べている間はロックする
    patch_ids: Arc<Mutex<PatchIds>>,
    /// 最後に調べた相手。同じなら調べ直さない
    squash_checked: Option<(Vec<String>, Vec<Unmerged>)>,
    /// 絞り込みを変えた直後か。選んでいたコミットが隠れたら、見えているものを選び直す
    filter_changed: bool,
    pub collapsed_dirs: HashSet<String>,
    /// 変更ファイルの一覧の行と、行のボタンのフォーカス
    pub(super) file_lists: FileLists,
    pub sidebar_width: f32,
    /// 右パネルの幅。None なら窓の幅から決める
    pub right_width: Option<f32>,
    /// 差分の高さ。None なら置く場所に合わせて決める
    pub diff_height: Option<f32>,
    pub sidebar_hidden: bool,
    pub detail_hidden: bool,
    pub resizing: Option<Resizing>,
    /// 「+N」から開いた、ラベルを縦に並べたポップアップのコミット
    pub label_popup: Option<String>,
    /// 外側のクリックでポップアップを閉じた位置。同じクリックが「+N」なら開き直さない
    pub label_popup_closed_at: Option<Point<Pixels>>,
    /// 「すべてのブランチをプル」の結果。次のリモートの操作か、× を押すまで札に出す
    pub pull_report: Option<Rc<PullAllReport>>,
    pub pull_report_open: bool,
    /// 一覧にまだ読み込んでいないコミットへ飛ぶとき、読み込めたら選ぶもの
    pub(super) pending_reveal: Option<String>,

    // ステージング
    pub commit_message: Entity<TextareaState>,
    pub amend: bool,

    /// 元に戻せる操作の記録と、その一覧を開いているか
    pub(super) undo_log: Rc<Log>,
    pub(super) undo_open: bool,

    /// 開いている整理の画面と、途中で止まっている整理
    pub(super) tidy: Option<Tidy>,
    pub(super) tidy_progress: Option<TidyProgress>,
    /// ブランチが外で動いて、整理の画面を閉じた。帯で知らせるまで覚えておく
    pub(super) tidy_closed: bool,

    /// 途中の不具合探し
    pub(super) bisect: Option<Bisect>,

    /// ほかの worktree と、サブモジュール
    pub(super) places: Places,
    pub(super) pulls: Pulls,

    /// 実行中の git 操作（その間はほかの操作を受け付けない）
    pub busy: Option<SharedString>,
    /// 途中でやめられる操作なら、やめさせるための印
    pub(super) busy_stop: Option<Arc<AtomicBool>>,

    pub(super) auto_fetch: AutoFetch,
    /// 裏で届いて、まだこのタブを開いて見ていない変更がある
    pub(super) unseen: bool,

    watcher: Option<RepoWatcher>,
    _poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// 背景で読み込む結果。
struct Loaded {
    /// もうないブランチを外したあとの絞り込み
    filter: BranchFilter,
    commits: Vec<Commit>,
    search_index: SearchIndex,
    refs: Refs,
    status: Status,
    in_progress: Option<InProgress>,
    pull_blockers: Vec<String>,
    github: Option<crate::avatar::GitHubRepo>,
    undo_log: Log,
    tidy_progress: Option<TidyProgress>,
    bisect: Option<Bisect>,
    worktrees: Vec<Worktree>,
    submodules: Vec<Submodule>,
}

pub enum RepoViewEvent {
    /// 状態が変わった（ツールバーの表示を更新するため）
    Changed,
    /// 表示するブランチの絞り込みが変わった（覚えておくため）
    FilterChanged,
    /// このフォルダをタブで開く
    OpenPath(PathBuf),
}

impl EventEmitter<RepoViewEvent> for RepoView {}

impl RepoView {
    pub fn new(repo: Repo, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = cx.global::<SettingsGlobal>().0.clone();
        let commit_message = cx
            .new(|cx| TextareaState::new(window, cx).placeholder(text::COMMIT_MESSAGE_PLACEHOLDER));
        let sub = cx.subscribe(&commit_message, |_this, _, _e: &InputEvent, cx| cx.notify());
        let watcher = RepoWatcher::new(repo.root(), &repo.git_dir(), repo.common_dir()).ok();
        let mut view = RepoView {
            repo,
            focus: cx.focus_handle(),
            commits: Vec::new(),
            index_of: HashMap::new(),
            rows: Vec::new(),
            graph: graph::layout(std::iter::empty()),
            refs: Refs::default(),
            status: Status::default(),
            in_progress: None,
            pull_blockers: Vec::new(),
            github: None,
            limit: settings.commit_list.page_size.max(100),
            has_more: false,
            loaded_once: false,
            load_started: false,
            load_error: None,
            load_gen: 0,
            loading: false,
            selection: None,
            detail: None,
            detail_gen: 0,
            open_file: None,
            diff: None,
            diff_gen: 0,
            diff_rows: None,
            line_picks: LinePicks::default(),
            blame: None,
            blame_gen: 0,
            pictures: None,
            picture_mode: Mode::default(),
            conflict: None,
            compare_with: None,
            comparison_base: None,
            search: String::new(),
            search_index: SearchIndex::default(),
            hits: Hits::default(),
            current_hit: None,
            hits_version: 0,
            dimmed_at: None,
            list_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            collapsed_sections: HashSet::new(),
            filter: BranchFilter::default(),
            branch_count: 0,
            hidden_open: HashSet::new(),
            landed: Arc::default(),
            patch_ids: Arc::default(),
            squash_checked: None,
            filter_changed: false,
            collapsed_dirs: HashSet::new(),
            file_lists: FileLists::default(),
            sidebar_width: 240.0,
            right_width: None,
            diff_height: None,
            sidebar_hidden: false,
            detail_hidden: false,
            resizing: None,
            label_popup: None,
            label_popup_closed_at: None,
            pull_report: None,
            pull_report_open: false,
            pending_reveal: None,
            commit_message,
            amend: false,
            undo_log: Rc::default(),
            undo_open: false,
            tidy: None,
            tidy_progress: None,
            tidy_closed: false,
            bisect: None,
            places: Places::default(),
            pulls: Pulls::default(),
            busy: None,
            busy_stop: None,
            auto_fetch: AutoFetch::default(),
            unseen: false,
            watcher,
            _poll: None,
            _subscriptions: vec![sub],
        };
        // 読み込みは開いた側が始める（`ensure_loaded`）
        view.start_polling(cx);
        view
    }

    pub fn settings<'a>(&self, cx: &'a App) -> &'a Settings {
        &cx.global::<SettingsGlobal>().0
    }

    pub fn current_branch(&self) -> Option<&str> {
        self.refs.head_branch.as_deref()
    }

    /// 今のブランチの、upstream に送っていない／取り込んでいないコミットの数。
    pub fn ahead_behind(&self) -> (u32, u32) {
        let current = self.current_branch();
        self.refs
            .labels
            .iter()
            .find(|l| l.kind == crate::git::RefKind::Branch && Some(l.name.as_str()) == current)
            .map_or((0, 0), |l| crate::git::parse::ahead_behind(&l.track))
    }

    // ---------------------------------------------------------------
    // 読み込み
    // ---------------------------------------------------------------

    /// 監視の結果を一定間隔で見て、必要なら読み直す。
    fn start_polling(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let Ok(()) = this.update(cx, |this, cx| {
                    this.auto_fetch_tick(cx);
                    if this.busy.is_some() || this.loading || !this.load_started {
                        return;
                    }
                    let Some(w) = &this.watcher else { return };
                    let changes = w.take();
                    if changes.refs {
                        this.reload(cx);
                    } else if changes.worktree {
                        this.refresh_status(cx);
                    }
                }) else {
                    break;
                };
            }
        });
        self._poll = Some(task);
    }

    /// まだ読み込んでいなければ読み込む。
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.load_started {
            self.reload(cx);
        }
    }

    /// コミット・参照・状態をすべて読み直す。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_started = true;
        let repo = self.repo.clone();
        let limit = self.limit;
        let s = self.settings(cx);
        let order = match s.graph.order {
            CommitOrder::Topo => Order::Topo,
            CommitOrder::Date => Order::Date,
        };
        let remotes = s.graph.show_remote_branches;
        let mut filter = self.filter.clone();
        filter.know_landed(self.landed.clone());
        self.load_gen += 1;
        let generation = self.load_gen;
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_all(&repo, limit, order, remotes, filter) })
                .await;
            this.update(cx, |this, cx| {
                if this.load_gen != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(l) => this.apply_loaded(l, cx),
                    Err(e) => this.load_error = Some(e.to_string()),
                }
                cx.emit(RepoViewEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 作業ツリーの状態だけを読み直す。
    pub fn refresh_status(&mut self, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let generation = self.load_gen;
        let only_behind = only_behind(&self.refs);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (status, blockers) = std::thread::scope(|s| {
                        let blockers = s.spawn(|| Ok(current_pull_blockers(&repo, only_behind)));
                        (repo.status(), join(blockers))
                    });
                    let stopped = (repo.in_progress(), repo.tidy_progress());
                    status.map(|s| (s, stopped, blockers.unwrap_or_default()))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.load_gen != generation {
                    return;
                }
                let Ok((status, (ip, tidy), blockers)) = result else {
                    return;
                };
                this.pull_blockers = blockers;
                if !this.places.submodules.is_empty() {
                    this.check_places(cx);
                }
                if status != this.status || ip != this.in_progress || tidy != this.tidy_progress {
                    this.status = status;
                    this.in_progress = ip;
                    this.tidy_progress = tidy;
                    this.close_stale_tidy();
                    this.close_stale_conflict();
                    this.follow_open_file();
                    this.rebuild_rows();
                    this.reload_open_diff(cx);
                    cx.emit(RepoViewEvent::Changed);
                    cx.notify();
                } else if this.open_file.as_ref().is_some_and(OpenFile::is_worktree) {
                    // もう変わっているファイルが、さらに変わったとき
                    this.reload_open_diff(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_loaded(&mut self, l: Loaded, cx: &mut Context<Self>) {
        self.load_error = None;
        self.has_more = l.commits.len() >= self.limit;
        self.commits = l.commits;
        self.search_index = l.search_index;
        self.index_of = graph::index_by_hash(self.commits.iter().map(|c| c.hash.as_str()));
        self.refs = l.refs;
        self.branch_count = crate::filter::all_names(&self.refs).len();
        // 条件が同じでも、残すブランチの求め直した結果が入っている
        if std::mem::replace(&mut self.filter, l.filter.clone()) != l.filter {
            cx.emit(RepoViewEvent::FilterChanged);
        }
        self.status = l.status;
        self.in_progress = l.in_progress;
        self.pull_blockers = l.pull_blockers;
        self.github = l.github;
        self.undo_log = Rc::new(l.undo_log);
        self.tidy_progress = l.tidy_progress;
        self.bisect = l.bisect;
        self.places.worktrees = l.worktrees;
        self.places.submodules = l.submodules;
        self.close_stale_tidy();
        self.close_stale_conflict();
        self.follow_open_file();
        self.rebuild_rows();
        let had_hits = !self.hits.is_empty();
        self.update_hits();
        // 読み込む前に打った言葉が、読み込んで初めて当たったとき
        if !had_hits && self.current_hit.is_none() {
            self.current_hit = self.hit_near_selection();
        }

        let filter_changed = std::mem::take(&mut self.filter_changed);
        // 選んでいたコミットが消えたら選択を外す
        match &mut self.selection {
            Some(Selection::Commit(h))
                if !self.index_of.contains_key(h)
                    // 隠しているブランチや、まだ読み込んでいないブランチの先頭を見ているとき
                    && (filter_changed || self.refs.labels_for(h).next().is_none()) =>
            {
                self.selection = None;
                self.detail_gen += 1;
                self.detail = None;
                self.compare_with = None;
                self.comparison_base = None;
                self.leave_file();
            }
            Some(Selection::Commits { hashes, anchor }) => {
                hashes.retain(|hash| self.index_of.contains_key(hash));
                if !self.index_of.contains_key(anchor)
                    && let Some(commit) = self.commits.iter().find(|c| hashes.contains(&c.hash))
                {
                    anchor.clone_from(&commit.hash);
                }
                match hashes.len() {
                    0 => self.clear_commit_selection(cx),
                    1 => {
                        let hash = hashes.iter().next().unwrap().clone();
                        self.select_commit_hash(&hash, cx);
                    }
                    _ => self.load_selection_comparison(cx),
                }
            }
            Some(Selection::Uncommitted) if self.status.is_clean() => {
                self.selection = None;
                self.leave_file();
            }
            _ => {}
        }
        if !self.loaded_once {
            self.loaded_once = true;
            // 最初は未コミットの変更か HEAD を選ぶ
            if !self.status.is_clean() {
                self.selection = Some(Selection::Uncommitted);
            } else if let Some(h) = self.refs.head.clone()
                && self.index_of.contains_key(&h)
            {
                self.select_commit_hash(&h, cx);
            }
        }
        if filter_changed && self.selection.is_none() {
            self.select_visible_tip(cx);
        }
        self.reload_open_diff(cx);
        if let Some(hash) = self.pending_reveal.take() {
            self.reveal_commit(&hash, cx);
            self.blame_may_close();
        }
        self.check_squashed(cx);
        self.check_places(cx);
        self.recheck_pull_contents(cx);
    }

    /// 今動いているものとして残ったブランチが、まとめて（squash で）取り込まれていないかを裏で
    /// 調べる。時間がかかるので読み込みとは分け、見つかったら読み直して隠す。
    fn check_squashed(&mut self, cx: &mut Context<Self>) {
        let branches = self.filter.to_check().to_vec();
        if branches.is_empty() {
            return;
        }
        let names: HashSet<&str> = self.filter.trunks().collect();
        let labels = self.refs.labels.iter();
        let on_trunk = labels.filter(|l| l.branch_key().is_some_and(|k| names.contains(k)));
        let trunks: Vec<String> = on_trunk.map(|l| l.target.clone()).collect();
        let wanted = (trunks, branches);
        if self.squash_checked.as_ref() == Some(&wanted) {
            return;
        }
        self.squash_checked = Some(wanted.clone());
        let (repo, ids) = (self.repo.clone(), self.patch_ids.clone());
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let mut ids = ids.lock().unwrap_or_else(|e| e.into_inner());
                    repo.squashed(&wanted.0, &wanted.1, &mut ids)
                })
                .await;
            // 調べられなくても、動いた日で絞った結果はそのまま使える
            let Ok(found) = found else { return };
            this.update(cx, |this, cx| {
                if found.is_subset(&this.landed) {
                    return;
                }
                this.landed = Arc::new(this.landed.union(&found).cloned().collect());
                if this.filter.rule().is_some() {
                    this.reload(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 一覧の行とグラフを作り直す。
    fn rebuild_rows(&mut self) {
        let uncommitted = !self.status.is_clean();
        let mut rows = Vec::with_capacity(self.commits.len() + 1);
        if uncommitted {
            rows.push(DisplayRow::Uncommitted);
        }
        rows.extend((0..self.commits.len()).map(DisplayRow::Commit));
        // 今のブランチを隠しているときは、一覧にない HEAD へ向かう線を下まで引かない
        let head = self.refs.head.iter();
        let head_parent: Vec<String> = head
            .filter(|h| !self.filter.is_active() || self.index_of.contains_key(*h))
            .cloned()
            .collect();
        let uncommitted_id = String::from("\0uncommitted");
        let iter = rows.iter().map(|r| match r {
            DisplayRow::Uncommitted => (uncommitted_id.as_str(), head_parent.as_slice()),
            DisplayRow::Commit(i) => {
                let c = &self.commits[*i];
                (c.hash.as_str(), c.parents.as_slice())
            }
        });
        self.graph = graph::layout(iter);
        self.rows = rows;
    }

    /// 一覧の終わり近くまで来たら続きを読む。
    pub fn maybe_load_more(&mut self, visible_end: usize, cx: &mut Context<Self>) {
        if self.has_more && !self.loading && visible_end + 50 >= self.rows.len() {
            self.limit += self.settings(cx).commit_list.page_size.max(100);
            self.reload(cx);
        }
    }

    // ---------------------------------------------------------------
    // 選択
    // ---------------------------------------------------------------

    /// コミットの行。コミットの上にあるのは「未コミットの変更」の行だけ（`rebuild_rows`）。
    fn row_of_commit(&self, commit: usize) -> usize {
        self.rows.len() - self.commits.len() + commit
    }

    pub fn row_index_of_selection(&self) -> Option<usize> {
        match self.selection.as_ref()? {
            Selection::Uncommitted => self.rows.iter().position(|r| *r == DisplayRow::Uncommitted),
            Selection::Commit(h)
            | Selection::Commits { anchor: h, .. }
            | Selection::Pull { head: h, .. } => {
                self.index_of.get(h).map(|i| self.row_of_commit(*i))
            }
        }
    }

    pub fn click_commit_row(&mut self, row: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(DisplayRow::Commit(i)) = self.rows.get(row).copied() else {
            self.select_row(row, cx);
            return;
        };
        let toggle = modifiers.control || modifiers.platform;
        if !toggle && !modifiers.shift {
            self.select_row(row, cx);
            return;
        }

        let hash = &self.commits[i].hash;
        let (mut hashes, anchor) = match &self.selection {
            Some(Selection::Commit(base)) => (HashSet::from([base.clone()]), base.clone()),
            Some(Selection::Commits { hashes, anchor }) => (hashes.clone(), anchor.clone()),
            _ => (HashSet::new(), hash.clone()),
        };
        let anchor = if modifiers.shift {
            let first = self.index_of.get(&anchor).copied().unwrap_or(i);
            if !toggle {
                hashes.clear();
            }
            hashes.extend(
                self.commits[first.min(i)..=first.max(i)]
                    .iter()
                    .map(|c| c.hash.clone()),
            );
            anchor
        } else {
            if !hashes.remove(hash) {
                hashes.insert(hash.clone());
            }
            hash.clone()
        };

        if hashes.len() == 1 {
            let hash = hashes.into_iter().next().unwrap();
            self.select_commit_hash(&hash, cx);
            return;
        }
        if hashes.is_empty() {
            self.clear_commit_selection(cx);
            return;
        }
        self.selection = Some(Selection::Commits { hashes, anchor });
        self.current_hit = None;
        self.compare_with = None;
        self.load_selection_comparison(cx);
        cx.notify();
    }

    pub(super) fn clear_commit_selection(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        self.detail_gen += 1;
        self.detail = None;
        self.compare_with = None;
        self.comparison_base = None;
        self.close_diff(cx);
    }

    pub fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        match self.rows.get(row).copied() {
            Some(DisplayRow::Uncommitted) => {
                self.current_hit = None;
                if self.selection != Some(Selection::Uncommitted) {
                    self.selection = Some(Selection::Uncommitted);
                    self.detail_gen += 1;
                    self.detail = None;
                    self.compare_with = None;
                    self.comparison_base = None;
                    self.leave_file();
                }
            }
            Some(DisplayRow::Commit(i)) => {
                let h = self.commits[i].hash.clone();
                self.select_commit_hash(&h, cx);
            }
            None => return,
        }
        self.list_scroll.scroll_to_item(row, ScrollStrategy::Center);
        cx.notify();
    }

    pub fn select_commit_hash(&mut self, hash: &str, cx: &mut Context<Self>) {
        self.current_hit = self.hit_position(hash).map(|_| hash.to_string());
        if self.selection.as_ref() == Some(&Selection::Commit(hash.to_string()))
            && self.compare_with.is_none()
        {
            return;
        }
        self.selection = Some(Selection::Commit(hash.to_string()));
        self.detail = None;
        self.compare_with = None;
        self.comparison_base = None;
        self.leave_file();
        self.load_detail(hash.to_string(), None, cx);
        if let Some(row) = self.row_index_of_selection() {
            self.list_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// 手元のブランチの先頭のコミットへ飛ぶ。隠しているブランチなら、表示に戻してから飛ぶ。
    pub fn show_branch(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(label) = self.refs.find(&format!("refs/heads/{name}")).cloned() else {
            return;
        };
        let mut filter = self.filter.clone();
        if filter.reveal(&label, &self.refs) {
            self.set_filter(filter, cx);
            self.pending_reveal = Some(label.target);
        } else {
            self.reveal_commit(&label.target, cx);
        }
    }

    // ---------------------------------------------------------------
    // 表示するブランチの絞り込み
    // ---------------------------------------------------------------

    /// 絞り込みを変えて、一覧を読み直す。ブランチそのものには何もしない。
    pub(super) fn set_filter(&mut self, filter: BranchFilter, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.filter_changed = true;
        self.pending_reveal = None;
        // 隠れるコミットのラベルを開いたままにしない
        self.label_popup = None;
        cx.emit(RepoViewEvent::FilterChanged);
        if self.load_started {
            self.reload(cx);
        }
    }

    pub fn show_only_branch(&mut self, label: &RefLabel, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.show_only(label);
        self.set_filter(filter, cx);
    }

    pub fn toggle_branch(&mut self, label: &RefLabel, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.toggle(label, &self.refs);
        self.set_filter(filter, cx);
    }

    pub fn show_all_branches(&mut self, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.show_all();
        self.set_filter(filter, cx);
    }

    /// このブランチとつながりのあるものだけを表示する。
    pub fn show_related_branches(&mut self, label: &RefLabel, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.show_related(label);
        self.set_filter(filter, cx);
    }

    /// 今動いているブランチだけを表示する。
    pub fn show_active_branches(&mut self, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.show_active();
        self.set_filter(filter, cx);
    }

    pub(super) fn set_active(&mut self, days: u32, mine: bool, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.set_active(days, mine);
        self.set_filter(filter, cx);
    }

    /// 「ここから分かれたものも出す」を切り替える。
    pub(super) fn set_related_children(&mut self, on: bool, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.set_children(on);
        self.set_filter(filter, cx);
    }

    /// 今いるブランチのラベル。ブランチにいないときと、まだコミットがないときは None。
    pub(super) fn current_label(&self) -> Option<&RefLabel> {
        let current = self.current_branch()?;
        self.refs.branches().find(|l| l.name == current)
    }

    /// 選んでいたコミットが絞り込みで隠れたとき、見ているブランチか今のブランチの
    /// 先頭を選ぶ。どちらも見えなければ、いちばん上のコミットを選ぶ。
    fn select_visible_tip(&mut self, cx: &mut Context<Self>) {
        let of_focus = self.filter.focus().and_then(|focus| {
            let mut shown = (self.refs.labels.iter())
                .filter(|l| l.branch_key() == Some(focus) && !self.filter.hides(l));
            let local = shown.clone().find(|l| l.kind == RefKind::Branch);
            local.or_else(|| shown.next()).map(|l| l.target.clone())
        });
        let tip = of_focus
            .or_else(|| self.refs.head.clone())
            .filter(|h| self.index_of.contains_key(h))
            .or_else(|| self.commits.first().map(|c| c.hash.clone()));
        if let Some(tip) = tip {
            self.select_commit_hash(&tip, cx);
        }
    }

    /// コミットを選んで、一覧の見える所へ出す。まだ読み込んでいなければ、見つかるまで続きを読む。
    pub(super) fn reveal_commit(&mut self, hash: &str, cx: &mut Context<Self>) {
        if !self.index_of.contains_key(hash) && self.has_more {
            self.pending_reveal = Some(hash.to_string());
            self.limit *= 2;
            self.reload(cx);
            return;
        }
        self.select_commit_hash(hash, cx);
        // すでに選んでいるコミットでも、見えない所にあれば見せる
        if let Some(row) = self.row_index_of_selection() {
            self.list_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    fn load_detail(&mut self, hash: String, from: Option<String>, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        self.detail_gen += 1;
        let generation = self.detail_gen;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(from) = from {
                        repo.comparison_detail(&from, &hash)
                    } else {
                        repo.commit_detail(&hash)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if this.detail_gen != generation {
                    return;
                }
                match result {
                    Ok(d) => this.detail = Some(d),
                    Err(e) => this.load_error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 選択の両端を比較する。間に未選択の行があっても、差分の始点と終点は同じ。
    fn load_selection_comparison(&mut self, cx: &mut Context<Self>) {
        let Some(Selection::Commits { hashes, .. }) = &self.selection else {
            return;
        };
        let mut indices = hashes
            .iter()
            .filter_map(|hash| self.index_of.get(hash).copied());
        let Some(first) = indices.next() else { return };
        let (top, bottom) = indices.fold((first, first), |(top, bottom), i| {
            (top.min(i), bottom.max(i))
        });
        let from = self.commits[bottom].hash.clone();
        let to = self.commits[top].hash.clone();
        if self.comparison_base.as_ref() == Some(&from)
            && self.detail.as_ref().is_some_and(|detail| detail.hash == to)
        {
            return;
        }
        self.load_comparison(from, to, cx);
    }

    /// 2 つのコミットを比べる（選択中のコミットと `other`）。
    pub fn compare_with_selected(&mut self, other: String, cx: &mut Context<Self>) {
        let Some(Selection::Commit(base)) = self.selection.clone() else {
            return;
        };
        if base == other {
            return;
        }
        // 古い方 → 新しい方の向きにする（一覧で下にある方が古い）
        let (from, to) = match (self.index_of.get(&base), self.index_of.get(&other)) {
            (Some(a), Some(b)) if a < b => (other.clone(), base.clone()),
            _ => (base.clone(), other.clone()),
        };
        self.compare_with = Some(other);
        self.load_comparison(from, to, cx);
    }

    fn load_comparison(&mut self, from: String, to: String, cx: &mut Context<Self>) {
        self.comparison_base = Some(from.clone());
        self.detail = None;
        self.close_diff(cx);
        self.load_detail(to, Some(from), cx);
    }

    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.row_index_of_selection();
        let next = match cur {
            None => 0,
            Some(i) => (i as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize,
        };
        self.select_row(next, cx);
    }

    // ---------------------------------------------------------------
    // 差分
    // ---------------------------------------------------------------

    /// コミット（または比較）の変更ファイルを開く。
    pub fn open_commit_file(&mut self, file: &FileChange, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let target = if let Some(from) = &self.comparison_base {
            DiffTarget::Range {
                from: from.clone(),
                to: detail.hash.clone(),
            }
        } else {
            DiffTarget::Commit {
                hash: detail.hash.clone(),
                parent: detail.parents.first().cloned(),
            }
        };
        self.open(
            OpenFile {
                target,
                path: file.path.clone(),
                old_path: file.old_path.clone(),
            },
            cx,
        );
    }

    pub fn open(&mut self, file: OpenFile, cx: &mut Context<Self>) {
        self.pictures = Pictures::of(&file);
        self.open_file = Some(file);
        self.blame = None;
        self.diff = None;
        self.diff_rows = None;
        self.line_picks = LinePicks::default();
        self.diff_scroll = UniformListScrollHandle::new();
        self.reload_open_diff(cx);
        cx.notify();
    }

    /// Esc。ラベルのポップアップが開いていればそれだけを閉じ、なければ差分を閉じる。
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.label_popup.take().is_some() {
            cx.notify();
        } else if self.dismiss_tidy(cx) || self.dismiss_blame_card(cx) {
        } else if self.open_file.is_some()
            && self.blame.is_none()
            && !self.shows_pictures()
            && !self.line_picks.lines.is_empty()
        {
            self.clear_line_picks(cx);
        } else {
            self.close_diff(cx);
        }
    }

    pub fn close_diff(&mut self, cx: &mut Context<Self>) {
        self.diff_gen += 1;
        self.open_file = None;
        self.diff = None;
        self.blame = None;
        self.pictures = None;
        self.diff_rows = None;
        self.line_picks = LinePicks::default();
        self.conflict = None;
        cx.notify();
    }

    /// 開いているファイルが、追加されて（追加を取り消されて）区分が変わったら、そちらを見せる。
    fn follow_open_file(&mut self) {
        let Some(f) = &mut self.open_file else { return };
        let untracked = |e: &StatusEntry| e.change.kind == ChangeKind::Untracked;
        let entry = self
            .status
            .unstaged
            .iter()
            .find(|e| e.change.path == f.path);
        match (&f.target, entry) {
            (DiffTarget::Untracked, Some(e)) if !untracked(e) && e.conflict.is_none() => {
                f.target = DiffTarget::Unstaged
            }
            (DiffTarget::Untracked, None)
                if self.status.staged.iter().any(|e| e.change.path == f.path) =>
            {
                f.target = DiffTarget::Unstaged
            }
            (DiffTarget::Unstaged, Some(e)) if untracked(e) => f.target = DiffTarget::Untracked,
            _ => {}
        }
    }

    /// 解決画面で開いているファイルが、もうコンフリクトしていなければ閉じる。
    fn close_stale_conflict(&mut self) {
        let Some(f) = &self.open_file else { return };
        if f.target == DiffTarget::Conflict
            && !self.status.conflicts().any(|e| e.change.path == f.path)
        {
            self.leave_file();
            self.conflict = None;
        }
    }

    /// 解決画面で、i 番目のコンフリクトの選び方を変える（同じものを選び直すと外す）。
    pub fn set_pick(&mut self, i: usize, pick: Pick, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.conflict
            && let Some(p) = c.picks.get_mut(i)
        {
            *p = if *p == Some(pick) { None } else { Some(pick) };
            cx.notify();
        }
    }

    /// 解決画面で、すべてのコンフリクトを同じ選び方にする。
    pub fn set_all_picks(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.conflict {
            c.picks.iter_mut().for_each(|p| *p = Some(pick));
            cx.notify();
        }
    }

    /// 解決画面のファイルを読み直す（選んだものは消える）。
    pub fn reload_conflict(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.conflict {
            c.picks.clear();
            c.file = None;
        }
        self.reload_open_diff(cx);
        cx.notify();
    }

    fn reload_open_diff(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.open_file.clone() else {
            return;
        };
        if file.target == DiffTarget::Conflict {
            self.load_conflict(file.path, cx);
            return;
        }
        self.conflict = None;
        self.refresh_blame(cx);
        self.refresh_pictures(cx);
        let repo = self.repo.clone();
        self.diff_gen += 1;
        let generation = self.diff_gen;
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        repo.diff_file(&file.target, &file.path, file.old_path.as_deref())
                    })
                    .await;
            this.update(cx, |this, cx| {
                if this.diff_gen != generation {
                    return;
                }
                match result {
                    Ok(d) => {
                        // 同じ差分なら、選んでいる行をそのままにする
                        if this.diff.as_ref().is_some_and(|old| d.same_as(old)) {
                            return;
                        }
                        this.lose_picks();
                        this.diff = Some(Rc::new(d));
                    }
                    Err(e) => {
                        this.lose_picks();
                        this.diff = Some(Rc::default());
                        this.load_error = Some(e.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// コンフリクトしたファイルを読み、印で分ける。
    /// 読み直しても、コンフリクトの数が変わらなければ選んだものは残す。
    fn load_conflict(&mut self, path: String, cx: &mut Context<Self>) {
        let kind = self
            .status
            .conflicts()
            .find(|e| e.change.path == path)
            .and_then(|e| e.conflict);
        if self.conflict.as_ref().is_none_or(|c| c.path != path) {
            self.conflict = Some(ConflictState {
                path: path.clone(),
                kind,
                file: None,
                binary: false,
                picks: Vec::new(),
            });
        } else if let Some(c) = &mut self.conflict {
            c.kind = kind;
        }
        let repo = self.repo.clone();
        self.diff_gen += 1;
        let generation = self.diff_gen;
        let p = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // 片方で削除されたファイルは作業ツリーにないことがある
                    let bytes = repo.read_worktree_file(&p).unwrap_or_default();
                    if bytes.contains(&0) {
                        return None;
                    }
                    String::from_utf8(bytes).ok().map(|t| parse_conflicts(&t))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.diff_gen != generation {
                    return;
                }
                let Some(c) = &mut this.conflict else { return };
                if c.path != path {
                    return;
                }
                match result {
                    Some(f) => {
                        let n = f.conflict_count();
                        if c.picks.len() != n {
                            c.picks = vec![None; n];
                            debug_picks(&mut c.picks);
                        }
                        c.binary = false;
                        c.file = Some(f);
                    }
                    None => {
                        c.binary = true;
                        c.picks.clear();
                        c.file = Some(ConflictFile::default());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---------------------------------------------------------------
    // 検索
    // ---------------------------------------------------------------

    /// 検索する言葉を変える。選択（右の詳細）はそのままで、選択から下へ見て最初の当たりを
    /// 一覧の見える所へ出す。
    pub fn set_search(&mut self, query: String, cx: &mut Context<Self>) {
        let same = query.trim() == self.search.trim();
        self.search = query;
        cx.notify();
        if same {
            return;
        }
        // 読み込みを待っている移動があっても、あとから打った言葉のほうを優先する
        self.pending_reveal = None;
        self.update_hits();
        self.current_hit = self.hit_near_selection();
        if let Some(i) = self.current_hit_commit() {
            let row = self.row_of_commit(i);
            self.list_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    /// 当たりを数え直す。今いる当たりは、まだ当たりなら変えない。
    fn update_hits(&mut self) {
        self.hits = Hits::find(
            &self.search,
            &self.commits,
            &self.search_index,
            &self.refs,
            &self.filter,
            &self.index_of,
        );
        self.hits_version += 1;
        if self.current_hit_position().is_none() {
            self.current_hit = None;
        }
        self.dimmed_at = match self.hits.is_empty() {
            true => None,
            false => self.dimmed_at.or_else(|| Some(Instant::now())),
        };
    }

    fn hit_position(&self, hash: &str) -> Option<usize> {
        self.hits.position(*self.index_of.get(hash)?)
    }

    /// 今いる当たりが何番目か（0 から）。
    pub(super) fn current_hit_position(&self) -> Option<usize> {
        self.hit_position(self.current_hit.as_deref()?)
    }

    /// 今いる当たりのコミットの番号。
    pub(super) fn current_hit_commit(&self) -> Option<usize> {
        self.current_hit_position().map(|n| self.hits.commits[n])
    }

    /// 選んでいる行から下へ見て最初の当たり。下になければいちばん上の当たり。
    fn hit_near_selection(&self) -> Option<String> {
        let from = self.row_index_of_selection().unwrap_or(0);
        let hits = &self.hits.commits;
        let commit = hits
            .iter()
            .find(|i| self.row_of_commit(**i) >= from)
            .or(hits.first())?;
        Some(self.commits[*commit].hash.clone())
    }

    /// Enter。打っただけでまだ選んでいない当たりがあればそれを選び、選んでいれば次（前）へ移る。
    pub fn enter_search(&mut self, forward: bool, cx: &mut Context<Self>) {
        match self.current_hit_commit() {
            Some(i) if self.selection != Some(Selection::Commit(self.commits[i].hash.clone())) => {
                self.go_to_commit(i, cx)
            }
            _ => self.next_match(forward, cx),
        }
    }

    /// 次（`forward` が false なら前）の当たりへ移る。端まで行ったら反対の端へ戻る。
    pub fn next_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let hits = &self.hits.commits;
        if hits.is_empty() {
            return;
        }
        let last = hits.len() - 1;
        let n = match (self.current_hit_position(), self.row_index_of_selection()) {
            (Some(n), _) if forward => (n < last).then_some(n + 1),
            (Some(n), _) => n.checked_sub(1),
            (None, None) => Some(0),
            // 当たりでない行を選んでいるときは、その行から見て次（前）
            (None, Some(row)) if forward => hits.iter().position(|i| self.row_of_commit(*i) > row),
            (None, Some(row)) => hits.iter().rposition(|i| self.row_of_commit(*i) < row),
        };
        let n = n.unwrap_or(if forward { 0 } else { last });
        self.go_to_commit(hits[n], cx);
    }

    /// 帯の棒を押したとき。その時期の当たりのうち、一覧でいちばん上のものへ移る。
    pub(super) fn go_to_bin(&mut self, bin: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.hits.first_in(bin) {
            self.go_to_commit(i, cx);
        }
    }

    fn go_to_commit(&mut self, commit: usize, cx: &mut Context<Self>) {
        self.pending_reveal = None;
        self.select_row(self.row_of_commit(commit), cx);
    }

    // ---------------------------------------------------------------
    // git 操作の実行
    // ---------------------------------------------------------------

    /// git 操作を背景で実行する。実行中はほかの操作を受け付けない。
    /// 失敗したら git のエラー文をそのまま見せ、終わったら読み直す。
    pub fn run_op<T, F, D>(
        &mut self,
        what: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: F,
        done: D,
    ) where
        T: Send + 'static,
        F: FnOnce(&Repo) -> GitResult<T> + Send + 'static,
        D: FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    {
        if self.busy.is_some() {
            dialogs::notify_error(window, cx, text::BUSY);
            return;
        }
        // ブランチが動くと、整理の画面で直しているものが使えなくなる
        if self.is_tidying() {
            dialogs::notify_error(window, cx, text::TIDY_OPENED);
            return;
        }
        self.run_op_now(what, window, cx, op, done);
    }

    /// `run_op` の中身。整理の画面からだけ直に呼ぶ。
    pub(super) fn run_op_now<T, F, D>(
        &mut self,
        what: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: F,
        done: D,
    ) where
        T: Send + 'static,
        F: FnOnce(&Repo) -> GitResult<T> + Send + 'static,
        D: FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    {
        let what = what.to_string();
        self.busy = Some(text::running(&what).into());
        cx.emit(RepoViewEvent::Changed);
        cx.notify();
        let repo = self.repo.clone();
        let had_conflicts = self.status.conflicted();
        cx.spawn_in(window, async move |this, cx| {
            let (result, conflicted) = cx
                .background_executor()
                .spawn(async move {
                    let r = op(&repo);
                    // マージなどが新しくコンフリクトして止まったのかを見分ける。
                    // 状態を読むのは失敗したときだけ（成功したときに余計な git を呼ばない）
                    let conflicted =
                        r.is_err() && !had_conflicts && repo.status().is_ok_and(|s| s.conflicted());
                    (r, conflicted)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.busy = None;
                this.busy_stop = None;
                match result {
                    Ok(v) => done(this, v, window, cx),
                    Err(_) if conflicted => {
                        dialogs::notify_error(window, cx, text::CONFLICT_OCCURRED);
                        this.selection = Some(Selection::Uncommitted);
                        this.detail = None;
                        this.compare_with = None;
                        this.comparison_base = None;
                        this.leave_file();
                        this.conflict = None;
                    }
                    Err(e) => dialogs::show_git_error(window, cx, &text::failed(&what), &e),
                }
                this.reload(cx);
                cx.emit(RepoViewEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// ステージ・取り消しなど、確認の要らない小さな操作。
    pub fn quick_op<F>(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>, op: F)
    where
        F: FnOnce(&Repo) -> GitResult<()> + Send + 'static,
    {
        self.run_op(what, window, cx, op, |_, _, _, _| {});
    }

    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let message = self.commit_message.read(cx).value().to_string();
        if message.trim().is_empty() {
            dialogs::notify_error(window, cx, text::COMMIT_MESSAGE_EMPTY);
            return;
        }
        if self.status.staged.is_empty() && !self.amend {
            dialogs::notify_error(window, cx, text::NOTHING_STAGED);
            return;
        }
        let amend = self.amend;
        self.run_op(
            text::COMMIT,
            window,
            cx,
            move |repo| {
                let subject = message
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let what = match amend {
                    true => Kind::Amend { subject },
                    false => Kind::Commit { subject },
                };
                repo.recorded(what, |r| r.commit(&message, amend))
            },
            |this, _, window, cx| {
                this.amend = false;
                this.commit_message
                    .update(cx, |s, cx| s.set_value("", window, cx));
            },
        );
    }

    /// amend を切り替える。オンにしたとき、メッセージが空なら直前のメッセージを入れる。
    pub fn toggle_amend(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = on;
        if on
            && self.commit_message.read(cx).value().trim().is_empty()
            && let Ok(msg) = self.repo.head_message()
        {
            self.commit_message
                .update(cx, |s, cx| s.set_value(msg, window, cx));
        }
        cx.notify();
    }

    /// コミット一覧の列を出す・隠す（全部のタブで共通の設定）。
    pub fn toggle_column(&mut self, col: crate::settings::ListColumn, cx: &mut Context<Self>) {
        let g = cx.global_mut::<SettingsGlobal>();
        g.0.commit_list.shown.toggle(col);
        crate::ui::save_settings(cx);
        cx.refresh_windows();
    }

    /// コミット一覧の列の表示と幅を、初期の状態に戻す。
    pub fn reset_columns(&mut self, cx: &mut Context<Self>) {
        let g = cx.global_mut::<SettingsGlobal>();
        g.0.commit_list.shown = Default::default();
        g.0.commit_list.columns = Default::default();
        crate::ui::save_settings(cx);
        cx.refresh_windows();
    }

    /// 一覧の行に付くラベルの、その行での色（グラフのレーン色）。
    pub fn row_color(&self, row: usize) -> usize {
        self.graph.rows.get(row).map(|r| r.color).unwrap_or(0)
    }
}

/// スレッドの結果を受け取る（中で落ちたらエラーにする）。
fn join<T>(h: std::thread::ScopedJoinHandle<'_, GitResult<T>>) -> GitResult<T> {
    h.join().unwrap_or_else(|_| {
        Err(GitError {
            command: "git".into(),
            message: "internal error: reader thread panicked".into(),
        })
    })
}

/// 確認用（デバッグビルドのみ）: `FERROLINE_DEBUG_PICKS` の選び方を解決画面に入れる。
/// `o`（自分）・`t`（相手）・`ot`（両方 自分→相手）・`to`（両方 相手→自分）・`-`（未選択）を `,` 区切りで並べる。
fn debug_picks(picks: &mut [Option<Pick>]) {
    if !cfg!(debug_assertions) {
        return;
    }
    let Ok(s) = std::env::var("FERROLINE_DEBUG_PICKS") else {
        return;
    };
    for (p, v) in picks.iter_mut().zip(s.split(',')) {
        *p = match v.trim() {
            "o" => Some(Pick::Ours),
            "t" => Some(Pick::Theirs),
            "ot" => Some(Pick::OursThenTheirs),
            "to" => Some(Pick::TheirsThenOurs),
            _ => None,
        };
    }
}

/// 今のブランチが遅れているだけ（先に進めるだけ）か。
fn only_behind(refs: &Refs) -> bool {
    refs.branches()
        .find(|l| Some(l.name.as_str()) == refs.head_branch.as_deref())
        .map(|l| crate::git::parse::ahead_behind(&l.track))
        .is_some_and(|(ahead, behind)| ahead == 0 && behind > 0)
}

/// 今のブランチのプルを止めるファイル。遅れているだけでなければ git を呼ばない。
/// 実行するときにあらためて確かめるので、調べられなければないものとして扱う。
fn current_pull_blockers(repo: &Repo, only_behind: bool) -> Vec<String> {
    if !only_behind {
        return Vec::new();
    }
    repo.pull_blockers("HEAD", "@{upstream}")
        .unwrap_or_default()
}

fn load_all(
    repo: &Repo,
    limit: usize,
    order: Order,
    remotes: bool,
    mut filter: BranchFilter,
) -> GitResult<Loaded> {
    // git の起動は 1 回ごとに時間がかかるので、互いに関係のない読み込みは同時に走らせる
    let mut places = (Vec::new(), Vec::new());
    let (refs, commits, status) = std::thread::scope(|s| {
        // 使っていなければ git は起動しない
        s.spawn(|| places = Places::read(repo));
        // 絞り込んでいるときだけは、ブランチを読んでからコミットの起点を決める
        if filter.is_active() {
            let status = s.spawn(|| repo.status());
            let refs = repo.refs();
            let commits = refs.as_ref().map_err(GitError::clone).and_then(|refs| {
                filter.prune(refs);
                let now = chrono::Utc::now().timestamp();
                if filter.needs_pick(refs, now) {
                    let me = match filter.rule() {
                        Some(Rule::Active { mine: true, .. }) => repo.run(["config", "user.email"]),
                        _ => Ok(String::new()),
                    };
                    // 設定していなければ、自分の分は 1 本もない
                    let me = me.unwrap_or_default();
                    filter.pick(refs, &repo.lineage(refs)?, me.trim(), now);
                }
                if filter.is_active() {
                    repo.log_tips(limit, order, &filter.tips(refs, remotes))
                } else {
                    repo.log_with(limit, order, remotes)
                }
            });
            return (refs, commits, join(status));
        }
        let refs = s.spawn(|| repo.refs());
        let commits = s.spawn(|| repo.log_with(limit, order, remotes));
        let status = repo.status();
        (join(refs), join(commits), status)
    });
    let (refs, commits, status) = (refs?, commits?, status?);
    let pull_blockers = current_pull_blockers(repo, only_behind(&refs));
    // origin を優先して、GitHub のリモートを探す
    let mut urls = refs.remote_urls.clone();
    urls.sort_by_key(|(name, _)| name != "origin");
    let github = urls.iter().find_map(|(_, url)| {
        crate::avatar::GitHubRepo::from_page_url(&crate::git::ops::github_repo_url(url)?)
    });
    let search_index = SearchIndex::new(&commits);
    Ok(Loaded {
        filter,
        commits,
        search_index,
        refs,
        status,
        in_progress: repo.in_progress(),
        pull_blockers,
        github,
        undo_log: repo.undo_log(),
        tidy_progress: repo.tidy_progress(),
        // 途中でなければ git は起動しない
        bisect: repo.bisect()?,
        worktrees: places.0,
        submodules: places.1,
    })
}

impl Focusable for RepoView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
