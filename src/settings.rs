//! 設定（`settings.json`）と、前回の状態（`state.json`）の保存。
//!
//! 保存先は `%APPDATA%\Ferroline\`（仕様書 3.1・8 章）。キーは独自に決めたもの。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    pub appearance: AppearanceSettings,
}

/// 見た目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppearanceSettings {
    /// ウィンドウを半透明のすりガラスにする
    pub translucent: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        AppearanceSettings { translucent: true }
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
}

impl Default for CommitListSettings {
    fn default() -> Self {
        CommitListSettings {
            date_format: DateFormat::Absolute,
            page_size: 1000,
            columns: ColumnWidths::default(),
        }
    }
}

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
            author: 120.0,
            date: 118.0,
            hash: 76.0,
        }
    }
}

impl ColumnWidths {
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
    /// 片側の列だけを変え、残りはメッセージの列が使う。
    pub fn dragged(start: ColumnWidths, boundary: Boundary, dx: f32) -> ColumnWidths {
        let mut w = start;
        match boundary {
            Boundary::LabelsGraph => w.set(Column::Labels, start.get(Column::Labels) + dx),
            Boundary::MessageAuthor => w.set(Column::Author, start.get(Column::Author) - dx),
            Boundary::AuthorDate => w.trade(start, Column::Author, Column::Date, dx),
            Boundary::DateHash => w.trade(start, Column::Date, Column::Hash, dx),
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
            self.set(*col, d.get(*col));
        }
    }
}

/// コミット一覧の、幅を変えられる境目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    /// ブランチ・タグ ｜ グラフ
    LabelsGraph,
    /// メッセージ ｜ 作者
    MessageAuthor,
    /// 作者 ｜ 日時
    AuthorDate,
    /// 日時 ｜ ハッシュ
    DateHash,
}

impl Boundary {
    /// この境目を動かすと幅の変わる列。
    pub fn columns(self) -> &'static [Column] {
        match self {
            Boundary::LabelsGraph => &[Column::Labels],
            Boundary::MessageAuthor => &[Column::Author],
            Boundary::AuthorDate => &[Column::Author, Column::Date],
            Boundary::DateHash => &[Column::Date, Column::Hash],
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
    pub layout: DiffLayout,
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
    #[default]
    Tree,
    List,
}

/// 前回の状態（開いていたタブなど）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AppState {
    pub open_tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub recent: Vec<PathBuf>,
    pub sidebar_width: Option<f32>,
    pub detail_width: Option<f32>,
    pub sidebar_hidden: bool,
    pub detail_hidden: bool,
}

impl AppState {
    /// 最近のリポジトリの先頭に追加する（重複は除き、20 件まで）。
    pub fn touch_recent(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(20);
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
    pub fn load() -> Settings {
        load_json(&Self::path())
    }
    pub fn save(&self) -> std::io::Result<()> {
        save_json(&Self::path(), self)
    }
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
        let w = ColumnWidths::dragged(d, Boundary::AuthorDate, 30.0);
        assert_eq!((w.author, w.date, w.hash), (150.0, 88.0, 76.0));
        assert_eq!(w.author + w.date, d.author + d.date);
        // 日時の下限（60）を超えては動かない。作者も日時を食った分しか広がらない
        let w = ColumnWidths::dragged(d, Boundary::AuthorDate, 500.0);
        assert_eq!((w.author, w.date), (178.0, 60.0));
        // メッセージ｜作者 を左へ 40: 作者だけが広がる（メッセージの列が狭くなる）
        let w = ColumnWidths::dragged(d, Boundary::MessageAuthor, -40.0);
        assert_eq!((w.author, w.date), (160.0, 118.0));
        // ブランチ・タグ｜グラフ を右へ 100
        let w = ColumnWidths::dragged(d, Boundary::LabelsGraph, 100.0);
        assert_eq!(w.labels, 280.0);
        // ダブルクリックで両隣を戻す
        let mut w = ColumnWidths::dragged(d, Boundary::DateHash, 20.0);
        w.reset(Boundary::DateHash);
        assert_eq!(w, d);
    }

    #[test]
    fn keys_are_camel_case() {
        let v = serde_json::to_value(Settings::default()).unwrap();
        assert!(v["graph"]["rowHeight"].is_number());
        assert_eq!(v["commitList"]["dateFormat"], "absolute");
        assert_eq!(v["diff"]["layout"], "sideBySide");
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
