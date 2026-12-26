//! 設定（`settings.json`）と、前回の状態（`state.json`）の保存。
//!
//! 保存先は `%APPDATA%\Ferroline\`（仕様書 3.1・8 章）。キーは独自に決めたもの。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::filter::BranchFilter;

/// 設定・データの保存フォルダ。環境変数 `FERROLINE_CONFIG_DIR` があればそちらを使う（テスト・確認用）。
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("FERROLINE_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Ferroline");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("ferroline");
    }
    PathBuf::from(".ferroline")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[derive(Default)]
pub struct Settings {
    pub graph: GraphSettings,
    pub commit_list: CommitListSettings,
    pub diff: DiffSettings,
    pub files: FileSettings,
    pub avatars: AvatarSettings,
    pub remote: RemoteSettings,
    pub appearance: AppearanceSettings,
}

/// リモートとのやりとり。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RemoteSettings {
    /// 自動でフェッチする間隔（分）。0 なら、しない
    pub auto_fetch_minutes: u32,
    /// GitHub のプルリクエストを出す。オンにするまで `gh` は起動しない
    pub pull_requests: bool,
}

/// 見た目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppearanceSettings {
    /// ウィンドウを半透明のすりガラスにする
    pub translucent: bool,
    /// 画面の明るさ
    pub theme: ThemeSetting,
}

/// 画面の明るさ。初期値は OS の設定に合わせる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ThemeSetting {
    #[default]
    System,
    Light,
    Dark,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        AppearanceSettings {
            translucent: true,
            theme: ThemeSetting::System,
        }
    }
}

/// 作者のアイコン（仕様書 9 章: 初期値はオフ）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AvatarSettings {
    /// GitHub からアイコンを取ってくる
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphSettings {
    /// 1 行の高さ（px）
    pub row_height: f32,
    /// `topo`（トポロジカル順）または `date`（日付順）
    pub order: CommitOrder,
    /// リモートブランチもグラフに含める
    pub show_remote_branches: bool,
}

impl Default for GraphSettings {
    fn default() -> Self {
        GraphSettings {
            row_height: 30.0,
            order: CommitOrder::Topo,
            show_remote_branches: true,
        }
    }
}

/// 設定画面で選ぶ、一覧の行の間隔。ファイルには高さ（`graph.rowHeight`）で書く。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowSpacing {
    Narrow,
    Normal,
    Wide,
}

impl RowSpacing {
    pub const ALL: [RowSpacing; 3] = [RowSpacing::Narrow, RowSpacing::Normal, RowSpacing::Wide];

    pub fn height(self) -> f32 {
        match self {
            RowSpacing::Narrow => 26.0,
            RowSpacing::Normal => 30.0,
            RowSpacing::Wide => 36.0,
        }
    }

    /// 高さに当てはまるもの。ファイルに書いたほかの高さなら `None`。
    pub fn of(height: f32) -> Option<RowSpacing> {
        Self::ALL.into_iter().find(|r| r.height() == height)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CommitOrder {
    #[default]
    Topo,
    Date,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommitListSettings {
    /// `absolute`（2026/12/02 10:09）または `relative`（3 時間前）
    pub date_format: DateFormat,
    /// 一度に読み込むコミット数
    pub page_size: usize,
    /// 列の幅（px）。見出しの境目をドラッグして変える
    pub columns: ColumnWidths,
    /// 出す列。見出しの右クリックで切り替える
    pub shown: ShownColumns,
}

impl Default for CommitListSettings {
    fn default() -> Self {
        CommitListSettings {
            date_format: DateFormat::Absolute,
            page_size: 1000,
            columns: ColumnWidths::default(),
            shown: ShownColumns::default(),
        }
    }
}

/// コミット一覧の、出すかどうかを切り替えられる列（メッセージの列はいつも出す）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListColumn {
    Labels,
    Graph,
    Author,
    Date,
    Hash,
}

impl ListColumn {
    /// 左から並ぶ順。
    pub const ALL: [ListColumn; 5] = [
        ListColumn::Labels,
        ListColumn::Graph,
        ListColumn::Author,
        ListColumn::Date,
        ListColumn::Hash,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShownColumns {
    /// ブランチ・タグ
    pub labels: bool,
    pub graph: bool,
    pub author: bool,
    pub date: bool,
    pub hash: bool,
}

impl Default for ShownColumns {
    fn default() -> Self {
        ShownColumns {
            labels: true,
            graph: true,
            author: true,
            date: true,
            // 右パネルを広く取る配置なので、初めは隠しておく（ハッシュは右パネルに出る）
            hash: false,
        }
    }
}

impl ShownColumns {
    /// 一覧の幅に収まるように列を減らす。列を最小の幅まで縮めてもメッセージに
    /// `MIN_MESSAGE` が残らないとき、ハッシュ → 作者 → 日時の順に、足りるまで隠す（設定は変えない）。
    /// `list_w` はコミット一覧の幅、`graph_w` はグラフの列の幅。
    ///
    /// いまの列の幅は見ない。見ると、列を広げるドラッグだけで列が消えてしまう。
    /// 入りきらない幅は `ColumnWidths::fitted` で縮める。
    pub fn fitted(mut self, list_w: f32, graph_w: f32) -> ShownColumns {
        for col in [Column::Hash, Column::Author, Column::Date] {
            // パネルの境目がちょうど下限で止まったとき、小数の誤差で隠さない
            if list_w + 0.5 >= self.min_list_width(graph_w) {
                break;
            }
            match col {
                Column::Hash => self.hash = false,
                Column::Author => self.author = false,
                _ => self.date = false,
            }
        }
        self
    }

    /// この列をどれも隠さずに出せる、一覧の幅の下限。
    pub fn min_list_width(&self, graph_w: f32) -> f32 {
        let graph_w = if self.graph { graph_w } else { 0.0 };
        let columns: f32 = self.sized_columns().iter().map(|c| c.range().0).sum();
        columns + graph_w + MIN_MESSAGE
    }

    /// 出している列のうち、幅を変えられるものを左から順に。
    fn sized_columns(&self) -> Vec<Column> {
        let labels = self.labels.then_some(Column::Labels);
        labels.into_iter().chain(self.right_columns()).collect()
    }

    pub fn is_shown(&self, col: ListColumn) -> bool {
        match col {
            ListColumn::Labels => self.labels,
            ListColumn::Graph => self.graph,
            ListColumn::Author => self.author,
            ListColumn::Date => self.date,
            ListColumn::Hash => self.hash,
        }
    }

    pub fn toggle(&mut self, col: ListColumn) {
        let v = match col {
            ListColumn::Labels => &mut self.labels,
            ListColumn::Graph => &mut self.graph,
            ListColumn::Author => &mut self.author,
            ListColumn::Date => &mut self.date,
            ListColumn::Hash => &mut self.hash,
        };
        *v = !*v;
    }

    /// 出している右側の列（作者・日時・ハッシュ）を左から順に。
    pub fn right_columns(&self) -> Vec<Column> {
        [
            (Column::Author, self.author),
            (Column::Date, self.date),
            (Column::Hash, self.hash),
        ]
        .into_iter()
        .filter_map(|(c, on)| on.then_some(c))
        .collect()
    }

    /// 右側の列 `col` の左の境目。左隣がメッセージの列ならその列だけを変え、
    /// そうでなければ左隣の列と幅をやりとりする。
    pub fn left_boundary(&self, col: Column) -> Boundary {
        let cols = self.right_columns();
        match cols.iter().position(|c| *c == col) {
            Some(i) if i > 0 => Boundary::Trade(cols[i - 1], col),
            _ => Boundary::Shrink(col),
        }
    }
}

/// ほかの列を最小の幅にしたとき、メッセージの列に残っていてほしい幅（px）。足りなければ列を隠す。
const MIN_MESSAGE: f32 = 300.0;
/// メッセージの列の最小の幅（px）。ほかの列はこれを残すところまで広げられ、入りきらなければ縮める。
const MIN_MESSAGE_NARROW: f32 = 180.0;
/// 自動で縮めるときの、ブランチ・タグの列の下限（px）。
const MIN_LABELS_FITTED: f32 = 100.0;

/// コミット一覧の列。幅を変えられるもの（メッセージの列は残りの幅を使う）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Labels,
    Author,
    Date,
    Hash,
}

impl Column {
    /// 変えられる幅の範囲（px）
    pub fn range(self) -> (f32, f32) {
        match self {
            Column::Labels => (80.0, 520.0),
            Column::Author => (50.0, 320.0),
            Column::Date => (60.0, 240.0),
            Column::Hash => (50.0, 200.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColumnWidths {
    /// ブランチ・タグ
    pub labels: f32,
    pub author: f32,
    pub date: f32,
    pub hash: f32,
}

impl Default for ColumnWidths {
    fn default() -> Self {
        ColumnWidths {
            labels: 180.0,
            author: 96.0,
            date: 118.0,
            hash: 76.0,
        }
    }
}

impl ColumnWidths {
    /// 一覧に入りきらない列を縮めて、メッセージの列に `MIN_MESSAGE_NARROW` を残す（設定は変えない）。
    /// 初期の幅より広げた分 → ブランチ・タグ（100px まで）→ 残りの列（最小の幅まで）の順に縮める。
    /// `shown` は `ShownColumns::fitted` で列を減らしたあとのもの。
    pub fn fitted(mut self, shown: &ShownColumns, list_w: f32, graph_w: f32) -> ColumnWidths {
        let default = ColumnWidths::default();
        let columns = shown.sized_columns();
        let floors: [fn(Column, f32) -> f32; 3] = [
            |_, default| default,
            |c, default| match c {
                Column::Labels => MIN_LABELS_FITTED,
                _ => default,
            },
            |c, _| match c {
                Column::Labels => MIN_LABELS_FITTED,
                _ => c.range().0,
            },
        ];
        for floor in floors {
            let over = -self.spare(shown, list_w, graph_w);
            if over <= 0.0 {
                break;
            }
            // 縮められる幅の大きい列ほど多く縮める
            let give = |c: Column| (self.get(c) - floor(c, default.get(c))).max(0.0);
            let total: f32 = columns.iter().map(|c| give(*c)).sum();
            if total <= 0.0 {
                continue;
            }
            let rate = (over / total).min(1.0);
            let mut next = self;
            for c in &columns {
                next.set(*c, (self.get(*c) - give(*c) * rate).floor());
            }
            self = next;
        }
        self
    }

    /// メッセージの列に最小の幅を残したうえで、ほかの列に使える残りの幅（足りなければ負）。
    pub fn spare(&self, shown: &ShownColumns, list_w: f32, graph_w: f32) -> f32 {
        let graph_w = if shown.graph { graph_w } else { 0.0 };
        let columns: f32 = shown.sized_columns().iter().map(|c| self.get(*c)).sum();
        list_w - graph_w - columns - MIN_MESSAGE_NARROW
    }

    /// 列の幅（設定ファイルを手で書き換えても、範囲の外にはしない）。
    pub fn get(&self, col: Column) -> f32 {
        let w = match col {
            Column::Labels => self.labels,
            Column::Author => self.author,
            Column::Date => self.date,
            Column::Hash => self.hash,
        };
        let (min, max) = col.range();
        if w.is_finite() {
            w.clamp(min, max)
        } else {
            Self::default().get(col)
        }
    }

    pub fn set(&mut self, col: Column, w: f32) {
        let (min, max) = col.range();
        let w = w.clamp(min, max).round();
        match col {
            Column::Labels => self.labels = w,
            Column::Author => self.author = w,
            Column::Date => self.date = w,
            Column::Hash => self.hash = w,
        }
    }

    /// 境目を `start` の状態から `dx` だけ動かしたときの幅（右へ動かすと dx が正）。
    ///
    /// 2 つの列の間の境目は、両隣の列の間で幅をやりとりする（片方が広がった分だけ、
    /// もう片方が狭くなる）。メッセージの列と接する境目は、相手がメッセージの列なので
    /// 片側の列だけを変え、残りはメッセージの列が使う。`spare` は、その列をあとどれだけ
    /// 広げられるか（`ColumnWidths::spare`）。メッセージの列が最小の幅になったら止まる。
    pub fn dragged(start: ColumnWidths, boundary: Boundary, dx: f32, spare: f32) -> ColumnWidths {
        let mut w = start;
        let spare = spare.max(0.0).floor();
        match boundary {
            Boundary::Grow(c) => w.set(c, start.get(c) + dx.min(spare)),
            Boundary::Shrink(c) => w.set(c, start.get(c) - dx.max(-spare)),
            Boundary::Trade(l, r) => w.trade(start, l, r, dx),
        }
        w
    }

    /// 左の列を dx 広げ、右の列を同じだけ狭める（どちらも範囲に収まるところまで）。
    fn trade(&mut self, start: ColumnWidths, left: Column, right: Column, dx: f32) {
        let (l, r) = (start.get(left), start.get(right));
        let (lmin, lmax) = left.range();
        let (rmin, rmax) = right.range();
        let lo = (lmin - l).max(r - rmax);
        let hi = (lmax - l).min(r - rmin);
        let dx = dx.clamp(lo.min(0.0), hi.max(0.0));
        self.set(left, l + dx);
        self.set(right, r - dx);
    }

    /// 境目をダブルクリックしたとき: その境目で幅の変わる列を初期の幅に戻す。
    pub fn reset(&mut self, boundary: Boundary) {
        let d = ColumnWidths::default();
        for col in boundary.columns() {
            self.set(col, d.get(col));
        }
    }
}

/// コミット一覧の、幅を変えられる境目。隠した列があると、どの列の間かが変わる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    /// 列の右の境目（ブランチ・タグ ｜ グラフなど）。右へ動かすと広がる
    Grow(Column),
    /// メッセージの列と接する、列の左の境目。右へ動かすと狭まる
    Shrink(Column),
    /// 2 つの列の間。両隣で幅をやりとりする
    Trade(Column, Column),
}

impl Boundary {
    /// この境目を動かすと幅の変わる列。
    pub fn columns(self) -> Vec<Column> {
        match self {
            Boundary::Grow(c) | Boundary::Shrink(c) => vec![c],
            Boundary::Trade(l, r) => vec![l, r],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DateFormat {
    #[default]
    Absolute,
    Relative,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct DiffSettings {
    /// 一覧の下に広く出すときの並べ方
    pub layout: DiffLayout,
    /// 右パネルに出すときの並べ方。幅が狭いので別に覚え、初めは 1 列にまとめる
    pub panel_layout: PanelDiffLayout,
}

/// 右パネルの差分の並べ方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PanelDiffLayout(pub DiffLayout);

impl Default for PanelDiffLayout {
    fn default() -> Self {
        PanelDiffLayout(DiffLayout::Inline)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DiffLayout {
    #[default]
    SideBySide,
    Inline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct FileSettings {
    pub view: FileView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum FileView {
    Tree,
    #[default]
    List,
}

/// 以前の右パネルの幅を引き継ぐ下限（px）。
const MIN_INHERITED_RIGHT: f32 = 420.0;

/// 前回の状態（開いていたタブなど）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AppState {
    pub open_tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub recent: Vec<PathBuf>,
    pub sidebar_width: Option<f32>,
    /// 以前の配置での右パネルの幅。差分を下に出していたころの値なので、`right_width` がないときだけ使う
    pub detail_width: Option<f32>,
    /// 右パネル（詳細と差分）の幅
    pub right_width: Option<f32>,
    pub sidebar_hidden: bool,
    pub detail_hidden: bool,
    /// リポジトリごとの、表示するブランチの絞り込み（絞り込んでいるものだけ）
    pub branch_filters: BTreeMap<PathBuf, BranchFilter>,
    /// 最後にクローンした置き場所
    pub clone_parent: Option<PathBuf>,
}

impl AppState {
    /// 前回の右パネルの幅。以前の幅しかなければ、差分が入る幅に足りるときだけ引き継ぐ。
    pub fn saved_right_width(&self) -> Option<f32> {
        self.right_width
            .or(self.detail_width.filter(|w| *w >= MIN_INHERITED_RIGHT))
    }

    /// 最近のリポジトリの先頭に追加する（重複は除き、20 件まで）。
    pub fn touch_recent(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(20);
    }

    /// 絞り込みを覚える。変わったら true。
    pub fn set_branch_filter(&mut self, root: &Path, filter: &BranchFilter) -> bool {
        let before = self.branch_filters.get(root);
        if before == (!filter.is_default()).then_some(filter) {
            return false;
        }
        if !filter.is_default() {
            self.branch_filters
                .insert(root.to_path_buf(), filter.clone());
        } else {
            self.branch_filters.remove(root);
        }
        true
    }
}

fn load_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => T::default(),
    }
}

fn save_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let s = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    // 書きかけのファイルを残さないよう、一時ファイルに書いてから置き換える
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, path)
}

impl Settings {
    pub fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    /// 設定を読む。読めない書き方があれば初期値にして、その理由も返す。元のファイルには触らない。
    pub fn load() -> (Settings, Option<Unreadable>) {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> (Settings, Option<Unreadable>) {
        match Self::read(path) {
            Ok(s) => (s.unwrap_or_default(), None),
            Err(reason) => (
                Settings::default(),
                Some(Unreadable {
                    reason,
                    kept_as: free_backup_path(path),
                }),
            ),
        }
    }

    /// 設定を保存する。今のファイルが読めないときは、上書きで元の内容が消えないよう、
    /// 先に別の名前で残し、その場所を返す。残せなければ保存しない。
    pub fn save(&self) -> std::io::Result<Option<PathBuf>> {
        self.save_to(&Self::path())
    }

    fn save_to(&self, path: &Path) -> std::io::Result<Option<PathBuf>> {
        let kept = match Self::read(path) {
            Ok(_) => None,
            Err(_) => {
                let to = free_backup_path(path);
                std::fs::copy(path, &to)?;
                Some(to)
            }
        };
        save_json(path, self)?;
        Ok(kept)
    }

    /// ファイルを読む。まだ無ければ `Ok(None)`。
    fn read(path: &Path) -> Result<Option<Settings>, UnreadableReason> {
        let s = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                return Err(UnreadableReason::NotUtf8);
            }
            Err(e) => return Err(UnreadableReason::Io(e.to_string())),
        };
        // メモ帳などが先頭に付ける印（BOM）は読み飛ばす
        serde_json::from_str(s.trim_start_matches('\u{feff}'))
            .map(Some)
            .map_err(|e| UnreadableReason::Syntax {
                line: e.line(),
                column: e.column(),
            })
    }
}

/// 設定ファイルを読めなかったこと。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub reason: UnreadableReason,
    /// 次に保存するとき、元の内容を残す場所
    pub kept_as: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnreadableReason {
    /// 読めない書き方がある（1 から数えた行と、その行の中の位置）
    Syntax { line: usize, column: usize },
    /// 文字コードが UTF-8 でない
    NotUtf8,
    /// 開けない（ほかのアプリが使っているなど）。OS のエラー文
    Io(String),
}

/// 読めない設定ファイルを残す場所。前に残したものは上書きしない。
fn free_backup_path(path: &Path) -> PathBuf {
    let name = |n: usize| match n {
        1 => path.with_extension("unreadable.json"),
        n => path.with_extension(format!("unreadable-{n}.json")),
    };
    (1..).map(name).find(|p| !p.exists()).unwrap_or(name(1))
}

impl AppState {
    pub fn path() -> PathBuf {
        config_dir().join("state.json")
    }
    pub fn load() -> AppState {
        load_json(&Self::path())
    }
    pub fn save(&self) -> std::io::Result<()> {
        save_json(&Self::path(), self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_use_defaults() {
        let s: Settings = serde_json::from_str(r#"{"graph":{"rowHeight":24}}"#).unwrap();
        assert_eq!(s.graph.row_height, 24.0);
        assert_eq!(s.graph.order, CommitOrder::Topo);
        assert_eq!(s.commit_list.page_size, 1000);
        assert!(!s.avatars.enabled, "アイコンの取得は初期値でオフ");
        assert_eq!(
            s.remote.auto_fetch_minutes, 0,
            "自動フェッチは初期値でしない"
        );
        assert!(s.appearance.translucent);
    }

    #[test]
    fn column_widths_are_kept_in_range() {
        let s: Settings =
            serde_json::from_str(r#"{"commitList":{"columns":{"labels":9999,"author":10}}}"#)
                .unwrap();
        let c = s.commit_list.columns;
        assert_eq!(c.get(Column::Labels), 520.0);
        assert_eq!(c.get(Column::Author), 50.0);
        // 書いていない列は初期値
        assert_eq!(c.get(Column::Hash), 76.0);
        let mut c = ColumnWidths::default();
        c.set(Column::Date, 150.4);
        assert_eq!(c.get(Column::Date), 150.0);
    }

    #[test]
    fn dragging_a_boundary_trades_width_between_neighbors() {
        let d = ColumnWidths::default();
        // 作者｜日時 を右へ 30: 作者が広がり、日時が同じだけ狭くなる（合計は変わらない）
        let w = ColumnWidths::dragged(
            d,
            Boundary::Trade(Column::Author, Column::Date),
            30.0,
            1000.0,
        );
        assert_eq!((w.author, w.date, w.hash), (126.0, 88.0, 76.0));
        assert_eq!(w.author + w.date, d.author + d.date);
        // 日時の下限（60）を超えては動かない。作者も日時を食った分しか広がらない
        let w = ColumnWidths::dragged(
            d,
            Boundary::Trade(Column::Author, Column::Date),
            500.0,
            1000.0,
        );
        assert_eq!((w.author, w.date), (154.0, 60.0));
        // メッセージ｜作者 を左へ 40: 作者だけが広がる（メッセージの列が狭くなる）
        let w = ColumnWidths::dragged(d, Boundary::Shrink(Column::Author), -40.0, 1000.0);
        assert_eq!((w.author, w.date), (136.0, 118.0));
        // ブランチ・タグ｜グラフ を右へ 100
        let w = ColumnWidths::dragged(d, Boundary::Grow(Column::Labels), 100.0, 1000.0);
        assert_eq!(w.labels, 280.0);
        // ダブルクリックで両隣を戻す
        let b = Boundary::Trade(Column::Date, Column::Hash);
        let mut w = ColumnWidths::dragged(d, b, 20.0, 1000.0);
        w.reset(b);
        assert_eq!(w, d);
    }

    #[test]
    fn boundaries_follow_hidden_columns() {
        let mut s = ShownColumns {
            hash: true,
            ..ShownColumns::default()
        };
        assert_eq!(
            s.left_boundary(Column::Author),
            Boundary::Shrink(Column::Author)
        );
        assert_eq!(
            s.left_boundary(Column::Date),
            Boundary::Trade(Column::Author, Column::Date)
        );
        // 作者を隠すと、日時の左はメッセージの列になる
        s.toggle(ListColumn::Author);
        assert!(!s.is_shown(ListColumn::Author));
        assert_eq!(
            s.left_boundary(Column::Date),
            Boundary::Shrink(Column::Date)
        );
        assert_eq!(
            s.left_boundary(Column::Hash),
            Boundary::Trade(Column::Date, Column::Hash)
        );
        // 書いていないキーは「出す」
        let s: Settings =
            serde_json::from_str(r#"{"commitList":{"shown":{"hash":false}}}"#).unwrap();
        let shown = s.commit_list.shown;
        assert!(shown.labels && shown.graph && !shown.hash);
    }

    /// 右側の列を全部出す設定。
    fn all_columns() -> ShownColumns {
        ShownColumns {
            hash: true,
            ..ShownColumns::default()
        }
    }

    #[test]
    fn narrow_list_hides_columns_until_the_message_fits() {
        let w = ColumnWidths::default();
        let all = all_columns();
        // 最小の幅は 80 + 100 + 50 + 60 + 50 = 340。メッセージに 300 残れば何も隠さない
        assert_eq!(all.fitted(640.0, 100.0), all);
        assert_eq!(all.fitted(639.99, 100.0), all);
        let s = all.fitted(639.0, 100.0);
        assert!(!s.hash && s.author && s.date);
        let s = all.fitted(589.0, 100.0);
        assert!(!s.hash && !s.author && s.date);
        // どんなに狭くても、ラベルとグラフは残す
        let s = all.fitted(300.0, 100.0);
        assert!(s.labels && s.graph && !s.hash && !s.author && !s.date);
        // その代わり、ラベルの列を 100 まで縮める
        assert_eq!(w.fitted(&s, 480.0, 100.0), w);
        assert_eq!(w.fitted(&s, 420.0, 100.0).labels, 140.0);
        assert_eq!(w.fitted(&s, 300.0, 100.0).labels, 100.0);
    }

    #[test]
    fn dragging_a_boundary_never_hides_a_column() {
        let boundaries = [
            Boundary::Grow(Column::Labels),
            Boundary::Shrink(Column::Author),
            Boundary::Trade(Column::Author, Column::Date),
            Boundary::Trade(Column::Date, Column::Hash),
        ];
        let graph_w = 88.0;
        for list_w in (628..1400).step_by(7).map(|w| w as f32) {
            let shown = all_columns().fitted(list_w, graph_w);
            assert_eq!(shown, all_columns());
            let start = ColumnWidths::default().fitted(&shown, list_w, graph_w);
            let spare = start.spare(&shown, list_w, graph_w);
            for b in boundaries {
                for dx in (-900..=900).step_by(50).map(|dx| dx as f32) {
                    let w = ColumnWidths::dragged(start, b, dx, spare);
                    // 描くときに縮め直されない = 境目が指した位置からずれない
                    assert_eq!(w.fitted(&shown, list_w, graph_w), w, "{list_w} {b:?} {dx}");
                    assert!(w.spare(&shown, list_w, graph_w) >= 0.0);
                }
            }
        }
    }

    #[test]
    fn boundary_follows_the_pointer_until_the_message_is_narrowest() {
        // 直す前は、メッセージが 300 を切った所（左へ 41px）で作者の列が消えていた
        let (list_w, graph_w) = (798.0, 64.0);
        let shown = ShownColumns::default().fitted(list_w, graph_w);
        let start = ColumnWidths::default().fitted(&shown, list_w, graph_w);
        assert_eq!(start, ColumnWidths::default());
        let spare = start.spare(&shown, list_w, graph_w);
        let author = |dx| {
            let b = Boundary::Shrink(Column::Author);
            ColumnWidths::dragged(start, b, dx, spare).author
        };
        assert_eq!(author(-41.0), 137.0);
        assert_eq!(author(-160.0), 256.0);
        // メッセージが 180 になったら、そこで止まる
        assert_eq!(author(-600.0), 256.0);
        assert_eq!(author(600.0), 50.0);
    }

    #[test]
    fn too_wide_columns_shrink_to_fit_and_come_back() {
        let saved = ColumnWidths {
            labels: 520.0,
            author: 320.0,
            date: 240.0,
            hash: 200.0,
        };
        let all = all_columns();
        // 保存した幅が大きすぎても、隠さずに縮めて出す
        let shown = all.fitted(700.0, 88.0);
        assert_eq!(shown, all);
        let w = saved.fitted(&shown, 700.0, 88.0);
        assert!(w.spare(&shown, 700.0, 88.0) >= 0.0);
        assert!(w.labels >= 100.0 && w.author >= 50.0 && w.date >= 60.0 && w.hash >= 50.0);
        // 窓を広げれば、保存した幅に戻る
        assert_eq!(saved.fitted(&shown, 1600.0, 88.0), saved);
    }

    #[test]
    fn files_saved_by_the_previous_version_are_read() {
        // 前の版が書いた形（新しいキーがない）
        let s: Settings = serde_json::from_str(
            r#"{"graph":{"rowHeight":30.0,"order":"topo","showRemoteBranches":true},
                "commitList":{"dateFormat":"relative","pageSize":500,
                  "columns":{"labels":240.0,"author":120.0,"date":118.0,"hash":76.0},
                  "shown":{"labels":true,"graph":true,"author":false,"date":true,"hash":true}},
                "diff":{"layout":"sideBySide"},"files":{"view":"tree"},
                "avatars":{"enabled":true},"appearance":{"translucent":true}}"#,
        )
        .unwrap();
        assert_eq!(s.commit_list.columns.get(Column::Labels), 240.0);
        assert!(s.commit_list.shown.hash && !s.commit_list.shown.author);
        assert_eq!(s.files.view, FileView::Tree);
        assert_eq!(s.diff.layout, DiffLayout::SideBySide);
        assert_eq!(s.diff.panel_layout.0, DiffLayout::Inline);
        assert!(s.avatars.enabled && s.appearance.translucent);
        // 明るさの設定がない前の版のファイルは、OS に合わせる
        assert_eq!(s.appearance.theme, ThemeSetting::System);
        let s: Settings = serde_json::from_str(r#"{"appearance":{"theme":"dark"}}"#).unwrap();
        assert_eq!(s.appearance.theme, ThemeSetting::Dark);
        assert!(s.appearance.translucent);

        let read = |s: &str| serde_json::from_str::<AppState>(s).unwrap();
        // 差分が入らない狭い幅は引き継がず、広げてあった幅は引き継ぐ
        assert_eq!(read(r#"{"detailWidth":340.0}"#).saved_right_width(), None);
        assert_eq!(
            read(r#"{"detailWidth":600.0}"#).saved_right_width(),
            Some(600.0)
        );
        assert_eq!(
            read(r#"{"detailWidth":600.0,"rightWidth":450.0}"#).saved_right_width(),
            Some(450.0)
        );
    }

    #[test]
    fn unreadable_file_is_reported_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let read = |p: &Path| std::fs::read(p).unwrap();

        // ファイルがまだ無いのは問題ではない
        assert_eq!(Settings::load_from(&path), (Settings::default(), None));

        // 読めない書き方・知らない値・UTF-8 でないファイルは、どれも知らせる
        let broken = "{\n  \"graph\": { \"rowHeight\": 36, }\n}";
        let cases: [(&[u8], UnreadableReason); 3] = [
            (
                broken.as_bytes(),
                UnreadableReason::Syntax {
                    line: 2,
                    column: 31,
                },
            ),
            (
                br#"{"appearance":{"theme":"blue"}}"#,
                UnreadableReason::Syntax {
                    line: 1,
                    column: 29,
                },
            ),
            (b"{\"x\":\"\x93\xfa\"}", UnreadableReason::NotUtf8),
        ];
        for (i, (bytes, reason)) in cases.into_iter().enumerate() {
            std::fs::write(&path, bytes).unwrap();
            let (s, problem) = Settings::load_from(&path);
            let problem = problem.unwrap();
            assert_eq!((s, problem.reason), (Settings::default(), reason));
            // 読んだだけでは何も変えない
            assert_eq!(read(&path), bytes);
            assert!(!problem.kept_as.exists());
            // 保存すると、知らせた場所に元の内容が残る。前に残したものも消えない
            let kept = Settings::default().save_to(&path).unwrap();
            assert_eq!(kept.as_ref(), Some(&problem.kept_as));
            assert_eq!(read(&problem.kept_as), bytes);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), i + 2);
            // 次からは普通に読めて、もう別の名前では残さない
            assert_eq!(Settings::load_from(&path).1, None);
            assert_eq!(Settings::default().save_to(&path).unwrap(), None);
        }
        assert_eq!(
            read(&dir.path().join("settings.unreadable.json")),
            broken.as_bytes()
        );
    }

    #[test]
    fn unreadable_file_is_not_overwritten_when_it_cannot_be_kept() {
        // ファイルの代わりにフォルダがあると、読めず、写しも作れない
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::create_dir(&path).unwrap();
        assert!(Settings::load_from(&path).1.is_some());
        assert!(Settings::default().save_to(&path).is_err());
        assert!(path.is_dir());
    }

    #[test]
    fn hand_written_values_survive_saving() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // 先頭に BOM があっても読む
        let text = "\u{feff}{\"graph\":{\"rowHeight\":28},\"commitList\":{\"pageSize\":2500}}";
        std::fs::write(&path, text).unwrap();
        let (mut s, problem) = Settings::load_from(&path);
        assert_eq!(problem, None);
        assert_eq!(RowSpacing::of(s.graph.row_height), None);
        // ほかの設定を変えて保存しても、画面に出ない値は変わらない
        s.appearance.theme = ThemeSetting::Dark;
        s.save_to(&path).unwrap();
        let (s, _) = Settings::load_from(&path);
        assert_eq!(s.graph.row_height, 28.0);
        assert_eq!(s.commit_list.page_size, 2500);
        assert_eq!(s.appearance.theme, ThemeSetting::Dark);
    }

    #[test]
    fn row_spacing_matches_only_its_own_heights() {
        for r in RowSpacing::ALL {
            assert_eq!(RowSpacing::of(r.height()), Some(r));
        }
        let default = Settings::default().graph.row_height;
        assert_eq!(RowSpacing::of(default), Some(RowSpacing::Normal));
    }

    #[test]
    fn keys_are_camel_case() {
        let v = serde_json::to_value(Settings::default()).unwrap();
        assert!(v["graph"]["rowHeight"].is_number());
        assert_eq!(v["commitList"]["dateFormat"], "absolute");
        assert_eq!(v["diff"]["layout"], "sideBySide");
        assert_eq!(v["diff"]["panelLayout"], "inline");
        assert_eq!(v["remote"]["pullRequests"], false);
    }

    #[test]
    fn branch_filters_are_saved_per_repository() {
        let refs = crate::git::Refs {
            labels: crate::git::parse::parse_refs(
                "1\x1frefs/heads/機能/予約\x1f\x1f\x1f\x1f\x1f",
                &[],
            ),
            ..Default::default()
        };
        let mut filter = BranchFilter::default();
        filter.toggle(&refs.labels[0], &refs);
        let mut s = AppState::default();
        let root = Path::new("C:/作業 場所/a");
        assert!(s.set_branch_filter(root, &filter));
        assert!(!s.set_branch_filter(root, &filter));
        let saved = serde_json::to_string(&s).unwrap();
        let mut s: AppState = serde_json::from_str(&saved).unwrap();
        assert_eq!(s.branch_filters.get(root), Some(&filter));
        assert_eq!(s.branch_filters.get(Path::new("C:/b")), None);
        // すべて表示に戻したら、残さない
        assert!(s.set_branch_filter(root, &BranchFilter::default()));
        assert!(s.branch_filters.is_empty());
    }

    #[test]
    fn recent_is_deduplicated() {
        let mut s = AppState::default();
        s.touch_recent(Path::new("a"));
        s.touch_recent(Path::new("b"));
        s.touch_recent(Path::new("a"));
        assert_eq!(s.recent, vec![PathBuf::from("a"), PathBuf::from("b")]);
    }
}
