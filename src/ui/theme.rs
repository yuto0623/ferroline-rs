//! Ferroline の配色（仕様書 4.1）。暗いテーマを基本にした独自のパレット。
//!
//! 背景は青みのない黒鉄の灰色、差し色は控えめな鋼色。色が目立つのはグラフの線だけにする。

use std::sync::atomic::{AtomicBool, Ordering};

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

// ---- すりガラス（ウィンドウを半透明にして、後ろをぼかして透かす） ----

static TRANSLUCENT: AtomicBool = AtomicBool::new(false);

/// すりガラスにするかどうかを切り替える（ウィンドウ側の設定は呼ぶ側で行う）。
pub fn set_translucent(on: bool) {
    TRANSLUCENT.store(on, Ordering::Relaxed);
}

pub fn is_translucent() -> bool {
    TRANSLUCENT.load(Ordering::Relaxed)
}

/// 面の色。すりガラスのときは `alpha` の濃さにし、そうでなければ不透明にする。
///
/// 面は「アプリ全体の下地」の上に重なるので、見た目の濃さは
/// 1 - (1 - 下地) × (1 - 面) になる（下地 0.45・面 0.50 で約 0.73）。
/// 後ろが明るくても文字が読めるよう、7 割ほどの濃さにしている。
fn surface(color: u32, alpha: f32) -> Hsla {
    if is_translucent() {
        hexa(color, alpha)
    } else {
        hex(color)
    }
}

/// アプリ全体の下地（何も置いていない所の濃さ）
pub fn root_bg() -> Hsla {
    surface(Palette::BG, 0.45)
}

/// コミット一覧・差分など、中心の面
pub fn bg() -> Hsla {
    surface(Palette::BG, 0.50)
}

/// サイドバー・右パネル・見出し
pub fn panel() -> Hsla {
    surface(Palette::PANEL, 0.50)
}

/// ダイアログの面。すりガラスのときも不透明にする（後ろの一覧と文字が重なって読めなくなるため）。
///
/// gpui-component のダイアログはテーマの背景色で塗るが、すりガラスのときはその色を
/// 透明にしている（`apply_theme`）ので、ダイアログを開くところで必ずこの色を指定する。
pub fn dialog_bg() -> Hsla {
    hex(Palette::PANEL)
}

/// ツールバー・タブ列
pub fn chrome() -> Hsla {
    surface(Palette::CHROME, 0.50)
}
