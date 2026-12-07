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
