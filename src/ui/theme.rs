//! Ferroline の配色（仕様書 4.1）。暗いテーマを基本にした独自のパレット。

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
    /// いちばん奥の背景
    pub const BG: u32 = 0x16191f;
    /// パネルの背景
    pub const PANEL: u32 = 0x1c2028;
    /// ツールバー・タブ列
    pub const CHROME: u32 = 0x12151a;
    /// 浮き上がった部品（ラベル・入力欄）
    pub const RAISED: u32 = 0x262b35;
    pub const BORDER: u32 = 0x2c323d;
    pub const TEXT: u32 = 0xdfe3ea;
    pub const TEXT_DIM: u32 = 0x8a93a3;
    pub const TEXT_FAINT: u32 = 0x5d6575;
    pub const ACCENT: u32 = 0x3fb6a8;
    pub const DANGER: u32 = 0xe5675f;
    pub const WARNING: u32 = 0xe3a74f;
    pub const ADDED: u32 = 0x58c27d;
    pub const REMOVED: u32 = 0xe5675f;
    pub const ADDED_BG: u32 = 0x1d3327;
    pub const REMOVED_BG: u32 = 0x3a2224;
    pub const ADDED_WORD: u32 = 0x24543a;
    pub const REMOVED_WORD: u32 = 0x5e2c2e;
}

/// レーンの色（Ferroline 独自）。順に使い、足りなければ繰り返す。
pub const LANE_COLORS: [u32; 10] = [
    0x3fb6a8, // 青緑
    0xe0844a, // 橙
    0x8f7fe8, // 菫
    0xd9c24a, // 黄土
    0xe0628c, // 薔薇
    0x56a8e8, // 空
    0x7fc458, // 若草
    0xc77ad6, // 藤
    0xe8a35c, // 杏
    0x5fc9c9, // 水
];

pub fn lane_color(index: usize) -> Hsla {
    hex(LANE_COLORS[index % LANE_COLORS.len()])
}

pub fn lane_color_alpha(index: usize, alpha: f32) -> Hsla {
    hexa(LANE_COLORS[index % LANE_COLORS.len()], alpha)
}
