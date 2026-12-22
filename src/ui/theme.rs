//! Ferroline の配色（仕様書 4.1）。Windows 11 の標準アプリになじむ明るい配色。
//!
//! うすい灰色の地に白い面（カード）を置き、差し色は Windows の青にする。

use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;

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
    /// 中心の面（一覧・詳細・差分のカード）
    pub const BG: u32 = 0xffffff;
    /// 浮かぶ面（ダイアログ・ポップアップ）
    pub const PANEL: u32 = 0xffffff;
    /// カードの後ろの地。タブ列とサイドバーもこの上に置く
    pub const BASE: u32 = 0xeef1f5;
    /// ツールバーと、選んでいるタブ
    pub const CHROME: u32 = 0xf9fafb;
    /// 白い面の中で一段沈ませる所（差分の区切り・ダイアログの中の枠）
    pub const SUBTLE: u32 = 0xf3f5f8;
    /// 浮き上がった部品・選んだ行
    pub const RAISED: u32 = 0xe9edf2;
    pub const BORDER: u32 = 0xdfe3e8;
    /// 入力欄とチェックボックスの枠。押せる所だと分かるように BORDER より濃くする。
    pub const INPUT_BORDER: u32 = 0x868d96;
    /// コミットの丸の内側
    pub const NODE: u32 = 0xffffff;
    pub const TEXT: u32 = 0x1b1b1b;
    pub const TEXT_DIM: u32 = 0x555555;
    pub const TEXT_FAINT: u32 = 0x636363;
    /// 差し色（Windows の青）。選択・チェックアウト中・主なボタンに使う
    pub const ACCENT: u32 = 0x005fb8;
    pub const ACCENT_HOVER: u32 = 0x1a6fc0;
    pub const ACCENT_ACTIVE: u32 = 0x0a5299;
    pub const DANGER: u32 = 0xb3261e;
    pub const WARNING: u32 = 0x8a5300;
    pub const ADDED: u32 = 0x0f6b2f;
    pub const REMOVED: u32 = 0xb3261e;
    pub const ADDED_BG: u32 = 0xe4f4e8;
    pub const REMOVED_BG: u32 = 0xfde9e7;
    pub const ADDED_WORD: u32 = 0xb4e0c0;
    pub const REMOVED_WORD: u32 = 0xf6c4bf;
    /// 名前変更・コピーの印
    pub const RENAMED: u32 = 0x005fb8;
}

/// マウスを乗せたときなど、下の色を少しだけ暗くする重ね色。
pub fn shade(alpha: f32) -> Hsla {
    hexa(0x000000, alpha)
}

/// レーンの色（Ferroline 独自）。順に使い、足りなければ繰り返す。
///
/// 白い面の上で丸の中の頭文字まで読めるよう、色味はそのままで、白との
/// コントラストが 4.5:1 を超える濃さにしている。
pub const LANE_COLORS: [u32; 10] = [
    0x3c8078, // 青緑
    0xaa6230, // 橙
    0x7267ca, // 菫
    0x85742c, // 黄土
    0xc34a71, // 薔薇
    0x3479b6, // 空
    0x57803f, // 若草
    0x9f5aae, // 藤
    0xa0692c, // 杏
    0x3a7e7e, // 水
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

/// アプリ全体の下地。タブ列とサイドバーは、この上にそのまま置く。
///
/// すりガラスのときに透けるのはここだけで、カード・ツールバー・ダイアログは不透明にする。
/// 後ろが暗くてもサイドバーの文字が読めるよう、9 割ほどの濃さにしている。
pub fn root_bg() -> Hsla {
    if is_translucent() {
        hexa(Palette::BASE, 0.9)
    } else {
        hex(Palette::BASE)
    }
}

/// コミット一覧・詳細・差分など、中心の面
pub fn bg() -> Hsla {
    hex(Palette::BG)
}

/// ダイアログの面。すりガラスのときも不透明にする（後ろの一覧と文字が重なって読めなくなるため）。
///
/// gpui-component のダイアログはテーマの背景色で塗るが、すりガラスのときはその色を
/// 透明にしている（`apply_theme`）ので、ダイアログを開くところで必ずこの色を指定する。
pub fn dialog_bg() -> Hsla {
    hex(Palette::PANEL)
}

/// ツールバーと、選んでいるタブ
pub fn chrome() -> Hsla {
    hex(Palette::CHROME)
}

/// 画面の文字の書体。欧文は Segoe UI、和文は Yu Gothic UI で描く。
pub fn ui_font() -> Font {
    Font {
        fallbacks: Some(FontFallbacks::from_fonts(vec![JP_FONT.to_string()])),
        ..font("Segoe UI")
    }
}

/// 和文の書体。グラフの丸の頭文字にも使う。
pub const JP_FONT: &str = "Yu Gothic UI";

/// 白い面（カード）。角を丸め、細い枠で囲む。
///
/// GPUI は子を四角くしか切り抜かないので、下に少し余白を取り、行の背景が角からはみ出さないようにする。
pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(hex(Palette::BORDER))
        .bg(bg())
        .pb(px(4.))
}

#[cfg(test)]
mod tests {
    use super::{LANE_COLORS, Palette};

    fn luminance(c: u32) -> f32 {
        let f = |shift: u32| {
            let v = ((c >> shift) & 0xff) as f32 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
    }

    fn contrast(a: u32, b: u32) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        let surfaces = [
            Palette::BG,
            Palette::BASE,
            Palette::CHROME,
            Palette::SUBTLE,
            Palette::RAISED,
            Palette::ADDED_BG,
            Palette::REMOVED_BG,
        ];
        for text in [Palette::TEXT, Palette::TEXT_DIM, Palette::TEXT_FAINT] {
            for s in surfaces {
                assert!(contrast(text, s) >= 4.5, "{text:06x} on {s:06x}");
            }
        }
        for c in LANE_COLORS {
            assert!(contrast(c, Palette::NODE) >= 4.5, "{c:06x}");
        }
    }
}
