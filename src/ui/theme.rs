//! Ferroline の配色（仕様書 4.1）。暗いテーマを基本にした独自のパレット。
//!
//! 背景は青みのない黒鉄の灰色、差し色は控えめな鋼色。色が目立つのはグラフの線だけにする。

use gpui_kit::{Hsla, Rgba, rgb, rgba};

/// 16 進の色を Hsla にする。
pub fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

pub fn hexa(c: u32, alpha: f32) -> Hsla {
    let mut h: Hsla = rgb(c).into();
    h.a = alpha;
    h
}

#[allow(dead_code)]
pub fn rgba_hex(c: u32) -> Rgba {
    rgba(c)
}

/// 画面全体の色。
pub struct Palette;

impl Palette {
    /// いちばん奥の背景（黒鉄。青みを入れない無彩色）
    pub const BG: u32 = 0x17181a;
    /// パネルの背景
    pub const PANEL: u32 = 0x1e1f22;
    /// ツールバー・タブ列
    pub const CHROME: u32 = 0x131415;
    /// 浮き上がった部品（ラベル・入力欄）
    pub const RAISED: u32 = 0x2a2b2e;
    pub const BORDER: u32 = 0x313236;
    /// コミットの丸の内側
    pub const NODE: u32 = 0x222326;
    pub const TEXT: u32 = 0xe4e4e6;
    pub const TEXT_DIM: u32 = 0x8e9096;
    pub const TEXT_FAINT: u32 = 0x5f6166;
    /// 差し色（鋼）。選択・チェックアウト中・進行状況などに控えめに使う
    pub const ACCENT: u32 = 0x9aa4b2;
    pub const DANGER: u32 = 0xd9695f;
    pub const WARNING: u32 = 0xd6a45a;
    pub const ADDED: u32 = 0x6cb985;
    pub const REMOVED: u32 = 0xd9695f;
    pub const ADDED_BG: u32 = 0x1f2e24;
    pub const REMOVED_BG: u32 = 0x352224;
    pub const ADDED_WORD: u32 = 0x2b4a35;
    pub const REMOVED_WORD: u32 = 0x55302f;
    /// 名前変更・コピーの印
    pub const RENAMED: u32 = 0x6aa2d4;
}

/// レーンの色（Ferroline 独自）。順に使い、足りなければ繰り返す。
pub const LANE_COLORS: [u32; 10] = [
    0x4fa89e, // 青緑
    0xd08a5a, // 橙
    0x9188d6, // 菫
    0xc9b45a, // 黄土
    0xcf6f8e, // 薔薇
    0x6aa2d4, // 空
    0x86b56a, // 若草
    0xb987c4, // 藤
    0xd6a36a, // 杏
    0x6cbcbc, // 水
];

pub fn lane_color(index: usize) -> Hsla {
    hex(LANE_COLORS[index % LANE_COLORS.len()])
}

pub fn lane_color_alpha(index: usize, alpha: f32) -> Hsla {
    hexa(LANE_COLORS[index % LANE_COLORS.len()], alpha)
}
