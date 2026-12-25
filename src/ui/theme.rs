//! Ferroline の配色（仕様書 4.1）。明るい画面と暗い画面の 2 組を持つ。
//!
//! 灰色の地に、それより明るい面（カード）を置き、差し色は青にする。

use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;

use super::platform::STYLE;

/// 明るい画面と暗い画面の色の組。どちらを使うかは、描くときに [`is_dark`] で決まる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tone {
    pub light: u32,
    pub dark: u32,
}

pub(super) const fn tone(light: u32, dark: u32) -> Tone {
    Tone { light, dark }
}

impl Tone {
    fn now(self) -> u32 {
        if is_dark() { self.dark } else { self.light }
    }
}

/// いまの明るさに合う色を Hsla にする。
pub fn hex(c: Tone) -> Hsla {
    rgb(c.now()).into()
}

pub fn hexa(c: Tone, alpha: f32) -> Hsla {
    let mut h = hex(c);
    h.a = alpha;
    h
}

static DARK: AtomicBool = AtomicBool::new(false);

/// 暗い画面にするかどうかを切り替える（`apply_theme` から呼ぶ）。
pub fn set_dark(on: bool) {
    DARK.store(on, Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// 画面全体の色。
pub struct Palette;

impl Palette {
    /// 中心の面（一覧・詳細・差分のカード）
    pub const BG: Tone = tone(0xffffff, 0x25272b);
    /// 浮かぶ面（ダイアログ・ポップアップ）
    pub const PANEL: Tone = tone(0xffffff, 0x33363c);
    /// カードの後ろの地。タブ列とサイドバーもこの上に置く
    pub const BASE: Tone = tone(0xeef1f5, 0x191b1e);
    /// ツールバーと、選んでいるタブ
    pub const CHROME: Tone = tone(0xf9fafb, 0x212327);
    /// 白い面の中で一段沈ませる所（差分の区切り・ダイアログの中の枠）
    pub const SUBTLE: Tone = tone(0xf3f5f8, 0x2e3136);
    /// 浮き上がった部品・選んだ行
    pub const RAISED: Tone = tone(0xe9edf2, 0x363a40);
    pub const BORDER: Tone = tone(0xdfe3e8, 0x3b3f45);
    /// メニューなど浮かぶ面の枠（暗い画面で使う）
    pub const FLOAT_BORDER: Tone = tone(0xdfe3e8, 0x565c66);
    /// 入力欄とチェックボックスの枠。押せる所だと分かるように BORDER より濃くする。
    pub const INPUT_BORDER: Tone = tone(0x868d96, 0x878d96);
    /// コミットの丸の内側
    pub const NODE: Tone = tone(0xffffff, 0x25272b);
    pub const TEXT: Tone = tone(0x1b1b1b, 0xe8e8ea);
    pub const TEXT_DIM: Tone = tone(0x555555, 0xc3c6cc);
    pub const TEXT_FAINT: Tone = tone(0x636363, 0xa1a5ac);
    /// 差し色（その OS の青）。選択・チェックアウト中・主なボタンに使う
    pub const ACCENT: Tone = STYLE.accent;
    pub const ACCENT_HOVER: Tone = STYLE.accent_hover;
    pub const ACCENT_ACTIVE: Tone = STYLE.accent_active;
    pub const DANGER: Tone = tone(0xb3261e, 0xf5968c);
    pub const WARNING: Tone = tone(0x8a5300, 0xdfae66);
    /// 検索で当たった言葉に付ける印。上の文字は TEXT
    pub const MARK: Tone = tone(0xffe08a, 0x7a5a17);
    /// 縮めた検索欄の面と、マウスを乗せたときの面
    pub const QUIET: Tone = tone(0xe9edf2, 0x2e3136);
    pub const QUIET_HOVER: Tone = tone(0xdfe5ec, 0x363a40);
    pub const ADDED: Tone = tone(0x0f6b2f, 0x86d49d);
    pub const REMOVED: Tone = tone(0xb3261e, 0xf5968c);
    pub const ADDED_BG: Tone = tone(0xe4f4e8, 0x20392a);
    pub const REMOVED_BG: Tone = tone(0xfde9e7, 0x472a2c);
    pub const ADDED_WORD: Tone = tone(0xb4e0c0, 0x2f6142);
    pub const REMOVED_WORD: Tone = tone(0xf6c4bf, 0x7a3d3d);
    /// 差し色・危険色で塗ったボタンの上の文字
    pub const ON_ACCENT: Tone = STYLE.on_accent;
    pub const ON_DANGER: Tone = tone(0xffffff, 0x2b1110);
    /// 並べ方の切り替えで、選んでいる側の面
    pub const TOGGLE_ON: Tone = tone(0xffffff, 0x454a52);
    /// ウィンドウの閉じるボタンに乗せたときの赤と、その上の印（明暗で同じ）
    pub const CLOSE: Tone = tone(0xc42b1c, 0xc42b1c);
    pub const ON_CLOSE: Tone = tone(0xffffff, 0xffffff);
    /// 名前変更・コピーの印
    pub const RENAMED: Tone = tone(0x005fb8, 0x7db6e8);
    /// 画像の後ろに敷く市松模様の、濃いほう（薄いほうは BG）
    pub const CHECK: Tone = tone(0xe6e6e6, 0x46484b);
    /// 画像の境目のつまみの印。つまみは明暗どちらでも白い
    pub const ON_KNOB: Tone = tone(0x1b1b1b, 0x1b1b1b);
}

/// マウスを乗せたときなど、下の色を少しだけ変える重ね色。
/// 明るい画面では黒、暗い画面では白を重ねる（暗い面では差が見えにくいので濃くする）。
pub fn shade(alpha: f32) -> Hsla {
    let mut h = if is_dark() { white() } else { black() };
    h.a = if is_dark() { alpha * 1.5 } else { alpha };
    h
}

/// レーンの色（Ferroline 独自）。順に使い、足りなければ繰り返す。
///
/// どちらの面の上でも丸の中の頭文字まで読めるよう、面とのコントラストを 4.5:1 以上にする。
/// 暗い画面の色がもとの色で、明るい画面では色味を保って濃くしている。
pub const LANE_COLORS: [Tone; 10] = [
    tone(0x3c8078, 0x4fa89e), // 青緑
    tone(0xaa6230, 0xd08a5a), // 橙
    tone(0x7267ca, 0x9188d6), // 菫
    tone(0x85742c, 0xc9b45a), // 黄土
    tone(0xc34a71, 0xcf6f8e), // 薔薇
    tone(0x3479b6, 0x6aa2d4), // 空
    tone(0x57803f, 0x86b56a), // 若草
    tone(0x9f5aae, 0xb987c4), // 藤
    tone(0xa0692c, 0xd6a36a), // 杏
    tone(0x3a7e7e, 0x6cbcbc), // 水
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

/// 画面の文字の書体。欧文と和文の書体は OS ごとに決める（`platform`）。
pub fn ui_font() -> Font {
    Font {
        fallbacks: Some(FontFallbacks::from_fonts(vec![JP_FONT.to_string()])),
        ..font(STYLE.ui_font)
    }
}

/// 和文の書体。グラフの丸の頭文字にも使う。
pub const JP_FONT: &str = STYLE.jp_font;

/// 白い面（カード）。角を丸め、細い枠で囲む。
///
/// GPUI は子を四角くしか切り抜かないので、下に少し余白を取り、行の背景が角からはみ出さないようにする。
pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(STYLE.card_radius))
        .border_1()
        .border_color(hex(Palette::BORDER))
        .bg(bg())
        .pb(px(4.))
}

#[cfg(test)]
mod tests {
    use super::{LANE_COLORS, Palette, Tone};
    use crate::ui::platform::{MAC, WINDOWS};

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
        fn check(pick: fn(Tone) -> u32) {
            let ok = |text: Tone, on: Tone| {
                let (t, s) = (pick(text), pick(on));
                assert!(contrast(t, s) >= 4.5, "{t:06x} on {s:06x}");
            };
            let surfaces = [
                Palette::BG,
                Palette::PANEL,
                Palette::BASE,
                Palette::CHROME,
                Palette::SUBTLE,
                Palette::RAISED,
                Palette::ADDED_BG,
                Palette::REMOVED_BG,
            ];
            for text in [Palette::TEXT, Palette::TEXT_DIM, Palette::TEXT_FAINT] {
                for s in surfaces {
                    ok(text, s);
                }
            }
            for text in [
                WINDOWS.accent,
                MAC.accent,
                Palette::DANGER,
                Palette::WARNING,
                Palette::ADDED,
                Palette::REMOVED,
                Palette::RENAMED,
            ] {
                ok(text, Palette::BG);
                ok(text, Palette::PANEL);
            }
            ok(Palette::ADDED, Palette::ADDED_BG);
            ok(Palette::REMOVED, Palette::REMOVED_BG);
            ok(Palette::TEXT, Palette::ADDED_WORD);
            ok(Palette::TEXT, Palette::REMOVED_WORD);
            ok(Palette::TEXT, Palette::TOGGLE_ON);
            ok(Palette::TEXT, Palette::MARK);
            ok(Palette::TEXT_FAINT, Palette::QUIET);
            ok(Palette::TEXT_FAINT, Palette::QUIET_HOVER);
            for os in [WINDOWS, MAC] {
                for fill in [os.accent, os.accent_hover, os.accent_active] {
                    ok(os.on_accent, fill);
                }
            }
            ok(Palette::ON_DANGER, Palette::DANGER);
            for c in LANE_COLORS {
                ok(c, Palette::NODE);
            }
        }
        check(|t| t.light);
        check(|t| t.dark);
    }
}
