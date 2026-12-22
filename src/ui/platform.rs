//! OS ごとに変える見た目の値（書体・差し色・角丸など）。
//!
//! Windows の値と Mac の値を並べて持ち、どちらの OS でビルドしても両方の型と中身を確かめられるようにする。

use super::theme::{Tone, tone};

pub struct PlatformStyle {
    /// 欧文と画面の文字
    pub ui_font: &'static str,
    /// 和文。グラフの丸の頭文字にも使う
    pub jp_font: &'static str,
    /// 等幅。差分の桁はこの書体で計るので、必ずその OS に標準で入っている等幅の書体にする
    /// （見つからないと GPUI が幅のそろわない書体に置き換え、桁がずれる）
    pub mono_font: &'static str,
    /// カードの角丸
    pub card_radius: f32,
    /// ボタン・入力欄・メニューなど、部品の角丸
    pub control_radius: f32,
    /// サイドバーの行の角丸
    pub row_radius: f32,
    /// サイドバーで選んでいる行の左に、短い縦線を出す（Windows 11 の作法）
    pub selection_bar: bool,
    pub accent: Tone,
    pub accent_hover: Tone,
    pub accent_active: Tone,
    /// 差し色で塗ったボタンの上の文字
    pub on_accent: Tone,
}

pub const WINDOWS: PlatformStyle = PlatformStyle {
    ui_font: "Segoe UI",
    jp_font: "Yu Gothic UI",
    mono_font: "Consolas",
    card_radius: 8.,
    control_radius: 4.,
    row_radius: 4.,
    selection_bar: true,
    accent: tone(0x005fb8, 0x6cb4f2),
    accent_hover: tone(0x1a6fc0, 0x85c2f6),
    accent_active: tone(0x0a5299, 0x58a2e2),
    on_accent: tone(0xffffff, 0x10202e),
};

pub const MAC: PlatformStyle = PlatformStyle {
    // GPUI がシステムの書体（San Francisco）に読み替える名前
    ui_font: ".SystemUIFont",
    jp_font: "Hiragino Sans",
    mono_font: "Menlo",
    card_radius: 10.,
    control_radius: 6.,
    row_radius: 7.,
    selection_bar: false,
    accent: tone(0x0062d1, 0x5aa9ff),
    accent_hover: tone(0x1a72d8, 0x78b9ff),
    accent_active: tone(0x0053b3, 0x4798ee),
    on_accent: tone(0xffffff, 0x0b1c30),
};

pub const STYLE: PlatformStyle = if cfg!(target_os = "macos") {
    MAC
} else {
    WINDOWS
};
