//! ツールバーの検索欄。ふだんは小さく、使うときは左へ伸びて、履歴全体の帯を出す。
//!
//! 帯の灰色の棒はその時期のコミットの数、青い棒は当たりのある時期。集計は `search` で済ませてあり、
//! ここでは高さを動かして描くだけにする。
//!
//! 欄は伸びると一覧の上にも重なるので、ツールバーの中ではなく窓全体の最後に描く。ツールバーには
//! 場所だけを空けておき（[`FerrolineApp::search_slot`]）、並べ終えた位置を次に描くときに使う。

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Enter, Escape, Input, InputState, MoveDown, MoveUp};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::search::Timeline;
use crate::text;
use crate::ui::app::FerrolineApp;
use crate::ui::dialogs::icon_button;
use crate::ui::theme::{Palette, hex, hexa, shade};
use crate::ui::toolbar::{CENTER_W, DebugProbe as _, SEARCH_GAP};

/// 縮めたときの幅
const CLOSED_W: f32 = 280.0;
/// 伸ばしてもこれより狭いと、帯を欄の下の段に出す
const WIDE_MIN: f32 = 560.0;
/// 検索欄の場所の左端から、真ん中のボタンの左端まで
const TOOLS_W: f32 = SEARCH_GAP + CENTER_W;
const LINE_H: f32 = 32.0;
const WIDE_H: f32 = 36.0;
/// 下の段の帯まで入れた高さ
const NARROW_H: f32 = LINE_H + 44.0;
const BORDER: f32 = 1.5;
const INPUT_X: f32 = 33.0;
/// 帯を横に出すときの、文字を打つ所の幅
const INPUT_W: f32 = 130.0;
/// 帯の両端の年月の幅
const MONTH_W: f32 = 42.0;
const BUTTON: f32 = 24.0;
/// 棒の幅の上限（すき間も入れて）。同じ時刻のコミットしかなくても、棒を板のように広げない
const MAX_PITCH: f32 = 24.0;

/// 伸び縮みのばね。0.18 秒ほどで伸びきり、少しだけ行き過ぎて戻る
const OPEN_SPRING: SpringConfig = SpringConfig::new(598., 35., 1.);
/// 今いる場所の印と吹き出しのばね。行き過ぎない
const MARKER_SPRING: SpringConfig = SpringConfig::new(900., 60., 1.);

/// 検索欄を置く場所。
#[derive(Clone, Copy, PartialEq, Debug)]
struct Slot {
    left: f32,
    /// 窓の右端からの距離。窓の幅を変えている間も、右側のボタンとの間がずれない
    right: f32,
    middle: f32,
}

/// 検索欄の、描くための状態。
#[derive(Default)]
pub(super) struct SearchBar {
    slot: Option<Slot>,
    motion: Option<BandMotion>,
    /// 出している帯の、左端と縦の真ん中（窓の座標）、棒の並び
    #[cfg(test)]
    band: Option<(f32, f32, Bars)>,
}

#[cfg(test)]
impl SearchBar {
    /// 帯の棒の真ん中。帯が出ていなければ None。
    pub(super) fn bar_at(&self, bin: usize) -> Option<Point<Pixels>> {
        let (left, y, bars) = self.band?;
        Some(point(px(left + bars.middle(bin)), px(y)))
    }

    /// 縮めた検索欄の中の 1 点。
    pub(super) fn middle(&self, window_w: f32) -> Option<Point<Pixels>> {
        let slot = self.slot?;
        Some(point(px(window_w - slot.right - 60.0), px(slot.middle)))
    }
}

/// 伸びきったとき・縮んだときの寸法。
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sizes {
    wide: bool,
    closed: f32,
    open: f32,
    open_h: f32,
    /// 伸びると、ツールバーの真ん中のボタンを全部おおうか
    covers_tools: bool,
}

fn sizes(slot_w: f32) -> Sizes {
    // 自分の場所で足りなければ、真ん中のボタンの左端まで使う。ボタンを半分だけ隠すことはしない
    let covers_tools = slot_w <= WIDE_MIN;
    let open = slot_w + if covers_tools { TOOLS_W } else { 0.0 };
    let wide = open > WIDE_MIN;
    Sizes {
        wide,
        closed: slot_w.clamp(110.0, CLOSED_W),
        open,
        open_h: if wide { WIDE_H } else { NARROW_H },
        covers_tools,
    }
}

/// 帯の棒の動き。棒は左から順に伸び、言葉を打ちかえると今の高さから次の高さへ動く。
struct BandMotion {
    /// どのタブの、どの集計を出しているか。変わったら最初から伸ばし直す
    shown: (Option<EntityId>, usize, bool),
    opened: Instant,
    hits_version: u64,
    from: Vec<f32>,
    to: Vec<f32>,
    changed: Instant,
}

const BAR_TIME: f32 = 0.2;

/// `i` 本目の棒が、動き始めてから `t` 秒でどこまで進んだか（0〜1）。
fn bar_progress(t: f32, i: usize, step: f32, wait: f32) -> f32 {
    let p = ((t - wait - step * i as f32) / BAR_TIME).clamp(0.0, 1.0);
    1.0 - (1.0 - p).powi(4)
}

impl BandMotion {
    fn total_progress(&self, i: usize, now: Instant) -> f32 {
        bar_progress((now - self.opened).as_secs_f32(), i, 0.004, 0.0)
    }

    fn hit_height(&self, i: usize, now: Instant) -> f32 {
        let from = self.from.get(i).copied().unwrap_or(0.0);
        let to = self.to.get(i).copied().unwrap_or(0.0);
        let t = (now - self.changed).as_secs_f32();
        from + (to - from) * bar_progress(t, i, 0.005, 0.04)
    }

    fn moving(&self, now: Instant) -> bool {
        let longest = BAR_TIME + 0.04 + 0.005 * crate::search::MAX_BINS as f32;
        (now - self.opened.max(self.changed)).as_secs_f32() < longest
    }
}

/// 棒の並べ方。
#[derive(Clone, Copy, PartialEq, Debug)]
struct Bars {
    left: f32,
    /// 棒と次の棒の間隔
    pitch: f32,
}

impl Bars {
    fn new(width: f32, count: usize) -> Bars {
        let count = count.max(1) as f32;
        let pitch = (width / count).min(MAX_PITCH);
        Bars {
            left: (width - pitch * count) / 2.0,
            pitch,
        }
    }

    fn x(&self, i: usize) -> f32 {
        self.left + self.pitch * i as f32
    }

    fn bar_w(&self) -> f32 {
        (self.pitch - 1.5).max(2.0)
    }

    fn middle(&self, i: usize) -> f32 {
        self.x(i) + self.bar_w() / 2.0
    }
}

/// 表示中のタブから、描くのに使うものだけを取り出したもの。
#[derive(Default)]
struct Shown {
    tab: Option<EntityId>,
    query: String,
    hits: usize,
    hits_version: u64,
    /// 今いる当たりの、番号（0 から）・棒・日付と作者
    current: Option<(usize, usize, SharedString)>,
    /// 当たりのある棒
    bins: Vec<usize>,
    commits: usize,
    has_more: bool,
    filtered: bool,
    loaded: bool,
    ends: Option<(i64, i64)>,
}

impl FerrolineApp {
    /// ツールバーの中で、検索欄の場所を空けておく。
    pub(super) fn search_slot(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let app = cx.entity().downgrade();
        let drawn = self.search_bar.slot;
        let place = div().flex_1().min_w(px(110.)).h(px(LINE_H));
        place.ml(px(SEARCH_GAP)).debug_probe("search").child(
            canvas(
                move |bounds, window, cx| {
                    let slot = Slot {
                        left: bounds.left() / px(1.),
                        right: (window.viewport_size().width - bounds.right()) / px(1.),
                        middle: bounds.center().y / px(1.),
                    };
                    if drawn != Some(slot) {
                        // 描いている途中では描き直しを頼めないので、終わってから
                        cx.defer(move |cx| {
                            app.update(cx, |this, cx| {
                                this.search_bar.slot = Some(slot);
                                cx.notify();
                            })
                            .ok();
                        });
                    }
                },
                |_, _, _, _| (),
            )
            .size_full(),
        )
    }

    fn shown(&self, cx: &App) -> Shown {
        let Some(tab) = self.active_tab() else {
            return Shown::default();
        };
        let t = tab.read(cx);
        let line = &t.search_index.timeline;
        let current = t.current_hit_position().map(|n| {
            let c = &t.commits[t.hits.commits[n]];
            let tip = format!("{}　{}", text::format_day(c.author_time), c.author_name);
            (n, line.bin(c.author_time), tip.into())
        });
        let counts = t.hits.counts.iter().enumerate();
        Shown {
            tab: Some(tab.entity_id()),
            query: t.search.trim().to_string(),
            hits: t.hits.len(),
            hits_version: t.hits_version,
            current,
            bins: counts.filter(|(_, n)| **n > 0).map(|(i, _)| i).collect(),
            commits: t.commits.len(),
            has_more: t.has_more,
            filtered: t.filter.is_active(),
            loaded: t.loaded_once,
            ends: (!line.totals.is_empty()).then_some((line.start, line.end)),
        }
    }

    /// 検索語を消す。
    pub(super) fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.with_active(cx, |t, cx| t.set_search(String::new(), cx));
        cx.notify();
    }

    /// 帯やボタンで移ったあとも、続けて Enter と Esc が使えるようにする。
    fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.focus(window, cx));
    }

    /// 日本語の変換中か。変換を決める Enter や取り消す Esc で、移ったり閉じたりしないために見る。
    pub(super) fn composing(&self, cx: &App) -> bool {
        self.search.read(cx).is_composing()
    }

    pub(super) fn search_focused(&self, window: &Window, cx: &App) -> bool {
        self.search.read(cx).focus_handle(cx).is_focused(window)
    }

    /// 検索欄が伸びているか。
    fn search_open(&self, window: &Window, cx: &App) -> bool {
        self.search_focused(window, cx) || !self.search.read(cx).value().is_empty()
    }

    fn search_sizes(&self, slot: Slot, window: &Window) -> Sizes {
        sizes(window.viewport_size().width / px(1.) - slot.left - slot.right)
    }

    /// 伸びた検索欄が、ツールバーの真ん中のボタンをおおっているか。
    pub(super) fn search_covers_tools(&self, window: &Window, cx: &App) -> bool {
        self.search_open(window, cx)
            && (self.search_bar.slot)
                .is_some_and(|slot| self.search_sizes(slot, window).covers_tools)
    }

    /// 棒の動きを今の集計に合わせ、棒の高さ（灰色・青）を返す。
    fn band_heights(
        &mut self,
        shown: &Shown,
        open: bool,
        full: f32,
        window: &Window,
        cx: &App,
    ) -> Vec<(f32, f32)> {
        let Some(tab) = self.active_tab() else {
            return Vec::new();
        };
        let t = tab.read(cx);
        let line: &Timeline = &t.search_index.timeline;
        let scale = |n: u32, least: f32| {
            if n == 0 {
                0.0
            } else {
                (n as f32 / line.max.max(1) as f32 * full).max(least)
            }
        };
        let now = Instant::now();
        let key = (shown.tab, line.totals.len(), open);
        let fresh = self
            .search_bar
            .motion
            .as_ref()
            .is_none_or(|m| m.shown != key);
        let targets = || -> Vec<f32> { t.hits.counts.iter().map(|n| scale(*n, 5.0)).collect() };
        let motion = match self.search_bar.motion.take() {
            Some(mut m) if !fresh => {
                if m.hits_version != shown.hits_version {
                    m.from = (0..line.totals.len())
                        .map(|i| m.hit_height(i, now))
                        .collect();
                    m.to = targets();
                    m.changed = now;
                    m.hits_version = shown.hits_version;
                }
                m
            }
            _ => BandMotion {
                shown: key,
                opened: now,
                hits_version: shown.hits_version,
                from: Vec::new(),
                to: targets(),
                changed: now,
            },
        };
        let still = cx.reduce_motion();
        if open && !still && motion.moving(now) {
            window.request_animation_frame();
        }
        let at = if still {
            now + Duration::from_secs(9)
        } else {
            now
        };
        let heights = line
            .totals
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let total = if *n == 0 { 1.0 } else { scale(*n, 3.0) };
                (
                    total * motion.total_progress(i, at),
                    motion.hit_height(i, at),
                )
            })
            .collect();
        self.search_bar.motion = Some(motion);
        heights
    }

    /// 検索欄。窓全体の最後に、ほかの物の上へ重ねて描く。
    pub(super) fn render_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let slot = self.search_bar.slot?;
        let shown = self.shown(cx);
        let window_w = window.viewport_size().width / px(1.);
        let size = self.search_sizes(slot, window);
        let open = self.search_open(window, cx);
        let has_query = !shown.query.is_empty();
        let wide = open && size.wide;
        let field_w = if open { size.open } else { size.closed };
        let field_left = window_w - slot.right - field_w;
        // 1 行のときの上端。伸ばすと、広い窓では上下に 2px ずつ、狭い窓では下へ広がる
        let line_top = slot.middle - LINE_H / 2.0;
        let open_top = if size.wide { line_top - 2.0 } else { line_top };
        let field_bottom = open_top + size.open_h;

        // ---- 右側: 件数とボタン ----
        // 縮めた欄が狭いときは、キーをしまって「コミットを検索」を最後まで見せる
        let width = |s: &'static str, size, weight| text_width(&s.into(), px(size), weight, window);
        let shows_key = open
            || INPUT_X
                + width(text::SEARCH_PLACEHOLDER, 14., FontWeight::NORMAL)
                + width(text::SEARCH_KEY, 12., FontWeight::SEMIBOLD)
                + 20.0
                <= size.closed;
        let count: SharedString = match (&shown.current, shown.hits) {
            _ if !has_query && !shows_key => "".into(),
            _ if !has_query => text::SEARCH_KEY.into(),
            (_, 0) if !shown.loaded => "".into(),
            (_, 0) => text::SEARCH_NONE.into(),
            (Some((n, ..)), all) => {
                format!("{} / {}", text::thousands(n + 1), text::thousands(all)).into()
            }
            (None, all) => format!("– / {}", text::thousands(all)).into(),
        };
        let count_w = match count.is_empty() {
            true => 0.0,
            false => text_width(&count, px(12.), FontWeight::SEMIBOLD, window) + 12.0,
        };
        let buttons = match (has_query, shown.hits) {
            (false, _) => 0.0,
            (true, 0) => 1.0,
            (true, _) => 3.0,
        };
        // 右に何も出さないときは、その分も文字に使う（いちばん狭い窓で、薄い文字の最後が欠けない）
        let right_w = match count_w + buttons * (BUTTON + 2.0) {
            0.0 => -2.0,
            w => w + 4.0,
        };
        let none = has_query && shown.loaded && shown.hits == 0;
        let right = div()
            .absolute()
            .right(px(4. - BORDER))
            .top(px((LINE_H - BUTTON) / 2.0 - BORDER))
            .h(px(BUTTON))
            .flex()
            .items_center()
            .gap(px(2.))
            .text_size(px(12.))
            .child(
                div()
                    .w(px(count_w))
                    .flex()
                    .justify_center()
                    .whitespace_nowrap()
                    .text_color(hex(match (has_query, none) {
                        (false, _) => Palette::TEXT_FAINT,
                        (true, true) => Palette::DANGER,
                        _ => Palette::TEXT_DIM,
                    }))
                    .when(none, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(match count.find(" / ") {
                        // 今の番号だけを濃くする
                        Some(at) if has_query => StyledText::new(count)
                            .with_highlights([(
                                0..at,
                                HighlightStyle {
                                    color: Some(hex(Palette::TEXT)),
                                    font_weight: Some(FontWeight::SEMIBOLD),
                                    ..Default::default()
                                },
                            )])
                            .into_any_element(),
                        _ => count.into_any_element(),
                    }),
            )
            .when(has_query && shown.hits > 0, |d| {
                let step = |id, icon, tip, forward| {
                    icon_button(id, icon, tip).on_click(cx.listener(move |this, _, window, cx| {
                        this.with_active(cx, |t, cx| t.next_match(forward, cx));
                        this.focus_search(window, cx);
                    }))
                };
                d.child(step(
                    "search-prev",
                    IconName::ChevronUp,
                    text::SEARCH_PREV,
                    false,
                ))
                .child(step(
                    "search-next",
                    IconName::ChevronDown,
                    text::SEARCH_NEXT,
                    true,
                ))
            })
            .when(has_query, |d| {
                d.child(
                    icon_button("search-clear", IconName::X, text::SEARCH_CLEAR).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.clear_search(window, cx);
                            this.focus_search(window, cx);
                        }),
                    ),
                )
            });

        // ---- 帯 ----
        let band = if wide {
            let left = INPUT_X + INPUT_W + MONTH_W + 4.0;
            left..field_w - right_w - MONTH_W - 14.0
        } else {
            12.0..size.open - 12.0
        };
        let band_w = (band.end - band.start).max(60.0);
        let band_h = if size.wide { 20.0 } else { 24.0 };
        let band_top = if size.wide { 8.0 } else { 42.0 };
        let heights = self.band_heights(&shown, open, band_h, window, cx);
        let bars = Bars::new(band_w, heights.len());
        #[cfg(test)]
        {
            let y = open_top + band_top + band_h / 2.0;
            self.search_bar.band = open.then_some((field_left + band.start, y, bars));
        }
        let marker = shown.current.clone().filter(|_| open);
        let band_view = open.then(|| {
            self.render_band(&shown, &band, band_top, band_w, band_h, bars, heights, cx)
                .when_some(marker.as_ref(), |d, (_, bin, _)| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(-3.))
                            .w(px(bars.bar_w() + 5.0))
                            .h(px(band_h + 6.0))
                            .rounded(px(4.))
                            .bg(hexa(Palette::ACCENT, 0.18))
                            .border(px(1.5))
                            .border_color(hex(Palette::ACCENT))
                            .with_spring(
                                "search-marker",
                                SpringAnimation::new(MARKER_SPRING).to(px(bars.x(*bin) - 2.5)),
                                |d, x| d.left(x),
                            ),
                    )
                })
                .with_animation("search-band-in", fade_in(), |d, t| d.opacity(t))
        });
        let months = wide.then(|| {
            shown
                .ends
                .map(|ends| render_months(ends, &band, shown.commits, shown.has_more))
        });

        // ---- 欄 ----
        let input_w = if wide {
            INPUT_W
        } else {
            field_w - INPUT_X - right_w - 4.0
        };
        let line = div()
            .absolute()
            .left(px(-BORDER))
            .top(px(-BORDER))
            .when(wide, |d| d.top(px(2. - BORDER)))
            .h(px(LINE_H))
            .child(
                div()
                    .absolute()
                    .left(px(9.))
                    .top(px(8.))
                    .text_color(hex(if open {
                        Palette::ACCENT
                    } else {
                        Palette::TEXT_FAINT
                    }))
                    .child(Icon::new(IconName::Search).size(px(16.))),
            )
            .child(
                div()
                    .absolute()
                    .left(px(INPUT_X))
                    .top_0()
                    .w(px(input_w.max(20.)))
                    .h(px(LINE_H))
                    .child(
                        Input::new(&self.search)
                            .appearance(false)
                            .aria_label(text::SEARCH_PLACEHOLDER)
                            .px_0()
                            .text_size(px(14.)),
                    ),
            );
        let (closed_w, open_w, open_h) = (size.closed, size.open, size.open_h);
        let field = div()
            .id("search-field")
            .absolute()
            .right(px(slot.right))
            .occlude()
            .overflow_hidden()
            .rounded(px(6.))
            .border(px(BORDER))
            .cursor_text()
            .map(|d| {
                if open {
                    d.bg(hex(Palette::PANEL))
                        .border_color(hex(Palette::ACCENT))
                        .shadow(vec![BoxShadow {
                            color: hexa(Palette::ACCENT, 0.24),
                            offset: point(px(0.), px(3.)),
                            blur_radius: px(14.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                } else {
                    d.bg(hex(Palette::QUIET))
                        .border_color(transparent_black())
                        .hover(|s| s.bg(hex(Palette::QUIET_HOVER)))
                        .tooltip(|window, cx| Tooltip::new(text::SEARCH_TARGETS).build(window, cx))
                }
            })
            // 文字の所のほか、欄のどこを押しても打てるようにする
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.focus_search(window, cx);
                    window.prevent_default();
                }),
            )
            .child(line)
            .children(band_view)
            .children(months.flatten())
            .child(right.when(wide, |d| d.mt(px(2.))))
            .with_spring(
                "search-open",
                SpringAnimation::new(OPEN_SPRING).to(if open { 1.0_f32 } else { 0.0 }),
                move |d, t| {
                    let settled = t.clamp(0.0, 1.0);
                    d.w(px(closed_w + (open_w - closed_w) * t))
                        .h(px(LINE_H + (open_h - LINE_H) * settled))
                        .top(px(line_top + (open_top - line_top) * settled))
                },
            );

        let tip = marker.map(|(_, bin, tip)| {
            let middle = field_left + band.start + bars.middle(bin);
            render_tip(tip, middle, field_bottom + 7.0, window_w, window)
        });
        let note = none.then(|| {
            let w = (window_w - 20.0).min(380.0);
            div()
                .absolute()
                .right(px(slot.right.min(window_w - w - 8.0)))
                .top(px(field_bottom + if size.wide { 4.0 } else { 8.0 }))
                .w(px(w))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(6.))
                .bg(hex(Palette::PANEL))
                .border_1()
                .border_color(hex(Palette::FLOAT_BORDER))
                .shadow_lg()
                .text_size(px(13.))
                .text_color(hex(Palette::TEXT_DIM))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hex(Palette::TEXT))
                        .child(text::search_not_found(&shown.query)),
                )
                .child(text::search_scope(
                    shown.commits,
                    shown.has_more,
                    shown.filtered,
                ))
                .with_animation("search-note-in", fade_in(), |d, t| d.opacity(t))
        });

        // 変換中の Enter・Esc・↑↓ は、入力欄にも一覧にも渡さない（IME が使う）
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h_0()
                .capture_action(cx.listener(|this, _: &Enter, _, cx| this.keep_composing(cx)))
                .capture_action(cx.listener(|this, _: &Escape, _, cx| this.keep_composing(cx)))
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.keep_composing(cx)))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.keep_composing(cx)))
                .children(note)
                .child(field)
                .children(tip),
        )
    }

    fn keep_composing(&self, cx: &mut Context<Self>) {
        if self.composing(cx) {
            cx.stop_propagation();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_band(
        &self,
        shown: &Shown,
        band: &Range<f32>,
        top: f32,
        width: f32,
        height: f32,
        bars: Bars,
        heights: Vec<(f32, f32)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let heights = Rc::new(heights);
        let mut view = div()
            .absolute()
            .left(px(band.start - BORDER))
            .top(px(top - BORDER))
            .w(px(width))
            .h(px(height))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let radii = Corners {
                            top_left: px(1.5),
                            top_right: px(1.5),
                            bottom_right: px(0.),
                            bottom_left: px(0.),
                        };
                        let mut bar = |i: usize, h: f32, color: Hsla| {
                            if h <= 0.0 {
                                return;
                            }
                            let x = bounds.left() + px(bars.x(i));
                            let area = Bounds::from_corners(
                                point(x, bounds.bottom() - px(h)),
                                point(x + px(bars.bar_w()), bounds.bottom()),
                            );
                            window.paint_quad(fill(area, color).corner_radii(radii));
                        };
                        let (total, hit) = (shade(0.22), hex(Palette::ACCENT));
                        for (i, (h, _)) in heights.iter().enumerate() {
                            bar(i, *h, total);
                        }
                        for (i, (_, h)) in heights.iter().enumerate() {
                            bar(i, *h, hit);
                        }
                    },
                )
                .size_full(),
            );
        // 青い棒は低いことがあるので、帯の上から下までを押せるようにする
        for &bin in &shown.bins {
            view = view.child(
                div()
                    .id(("search-bar", bin))
                    .absolute()
                    .left(px(bars.x(bin)))
                    .w(px(bars.pitch))
                    .top(px(-4.))
                    .h(px(height + 8.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(hexa(Palette::ACCENT, 0.12)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.with_active(cx, |t, cx| t.go_to_bin(bin, cx));
                        this.focus_search(window, cx);
                    })),
            );
        }
        view
    }
}

fn fade_in() -> Animation {
    Animation::new(Duration::from_millis(160))
}

/// 帯の両端の年月。読み込んだ分だけの帯なら、左端に「…」を付ける。
fn render_months(
    (start, end): (i64, i64),
    band: &Range<f32>,
    commits: usize,
    has_more: bool,
) -> Div {
    let month = |left: f32| {
        div()
            .absolute()
            .left(px(left - BORDER))
            .top(px(14. - BORDER))
            .w(px(MONTH_W))
            .whitespace_nowrap()
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(hex(Palette::TEXT_FAINT))
    };
    let first = text::format_month(start);
    let first = if has_more {
        format!("…{first}")
    } else {
        first
    };
    div()
        .child(
            month(band.start - MONTH_W - 6.0)
                .id("search-band-start")
                .text_right()
                .when(has_more, |d| {
                    d.tooltip(move |window, cx| {
                        Tooltip::new(text::search_band_partial(commits)).build(window, cx)
                    })
                })
                .child(first),
        )
        .child(month(band.end + 8.0).child(text::format_month(end)))
}

/// 今いる当たりの日付と作者の吹き出し。`middle` は指す棒の真ん中（窓の座標）。
fn render_tip(
    tip: SharedString,
    middle: f32,
    top: f32,
    window_w: f32,
    window: &Window,
) -> impl IntoElement {
    const MAX_W: f32 = 320.0;
    let w = (text_width(&tip, px(12.), FontWeight::NORMAL, window) + 19.0).min(MAX_W);
    let arrow = canvas(
        |_, _, _| (),
        |b, _, window, _| {
            let mut path = PathBuilder::fill();
            path.move_to(point(b.left(), b.bottom()));
            path.line_to(point(b.center().x, b.top()));
            path.line_to(point(b.right(), b.bottom()));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, hex(Palette::ACCENT));
            }
        },
    );
    div()
        .absolute()
        .top(px(top))
        .w(px(w))
        .child(
            div()
                .px(px(9.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(hex(Palette::ACCENT))
                .text_color(hex(Palette::ON_ACCENT))
                .text_size(px(12.))
                .line_height(px(18.))
                .truncate()
                .child(tip),
        )
        .with_spring(
            "search-tip",
            SpringAnimation::new(MARKER_SPRING).to(px(middle)),
            move |d, x| {
                let x = x / px(1.);
                // 窓の端では中へ寄せ、三角だけは棒を指したままにする
                let left = (x - w / 2.0).clamp(8.0, (window_w - w - 8.0).max(8.0));
                d.left(px(left)).child(
                    arrow
                        .absolute()
                        .left(px(x - left - 6.0))
                        .top(px(-5.))
                        .w(px(12.))
                        .h(px(6.)),
                )
            },
        )
}

fn text_width(s: &SharedString, size: Pixels, weight: FontWeight, window: &Window) -> f32 {
    let style = TextStyle {
        font_weight: weight,
        ..window.text_style()
    };
    let style = TextStyle {
        font_family: crate::ui::theme::ui_font().family,
        font_fallbacks: crate::ui::theme::ui_font().fallbacks,
        ..style
    };
    let run = style.to_run(s.len());
    let line = window
        .text_system()
        .shape_line(s.clone(), size, &[run], None);
    (line.width / px(1.)).ceil()
}

/// 検索の入力欄を作る。
pub(super) fn new_input(window: &mut Window, cx: &mut Context<FerrolineApp>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(text::SEARCH_PLACEHOLDER))
}

#[cfg(test)]
mod tests {
    use super::{Bars, CLOSED_W, MAX_PITCH, TOOLS_W, bar_progress, sizes};
    use crate::search::MAX_BINS;

    #[test]
    fn field_opens_to_the_left_or_downwards() {
        let wide = sizes(765.0);
        assert!(wide.wide && wide.open == 765.0 && wide.closed == CLOSED_W);
        assert!(!wide.covers_tools);
        // 自分の場所で足りなければ、真ん中のボタンの左端まで伸びる
        let over = sizes(300.0);
        assert!(over.wide && over.covers_tools && over.open == 300.0 + TOOLS_W);
        // 狭い窓でもボタンは全部隠し、帯は下の段に出す
        let narrow = sizes(120.0);
        assert!(narrow.covers_tools && narrow.open == 120.0 + TOOLS_W);
        assert!(!narrow.wide && narrow.open_h > wide.open_h);
        // 縮めたときは場所に収める
        assert_eq!(narrow.closed, 120.0);
    }

    #[test]
    fn bars_fill_the_band_without_overlapping() {
        for (w, n) in [(510.0, 37), (256.0, MAX_BINS), (60.0, 1), (400.0, 2)] {
            let b = Bars::new(w, n);
            assert!(b.bar_w() < b.pitch, "{w} {n}");
            assert!(b.x(0) >= 0.0 && b.x(n - 1) + b.bar_w() <= w + 0.01);
        }
        // 1 本だけなら細いまま真ん中に置く
        let one = Bars::new(500.0, 1);
        assert_eq!((one.pitch, one.left), (MAX_PITCH, 238.0));
    }

    #[test]
    fn bars_rise_from_the_left_and_stop() {
        assert_eq!(bar_progress(0.0, 0, 0.004, 0.0), 0.0);
        assert!(bar_progress(0.05, 0, 0.004, 0.0) > bar_progress(0.05, 10, 0.004, 0.0));
        assert_eq!(bar_progress(9.0, MAX_BINS, 0.005, 0.04), 1.0);
    }
}
