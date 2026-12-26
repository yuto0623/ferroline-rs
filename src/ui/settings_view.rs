//! 設定画面。1 枚のカードに全部の設定を並べ、変えたらすぐに反映して保存する（仕様書 8 章）。
//!
//! ウィンドウが広いときは 2 列、狭いときは 1 列にして縦に流す。Tab で項目を移り、
//! 横に並んだ選択肢は矢印キーで選ぶ。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Confirm as Enter;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::settings::{
    CommitOrder, DateFormat, ListColumn, RowSpacing, Settings, ShownColumns, ThemeSetting,
};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::app::FerrolineApp;
use crate::ui::dialogs::{Confirm, h_flex_end, v_flex_gap};
use crate::ui::platform::STYLE;
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, Tone, dialog_bg, hex};

/// 2 列に並べるのに要るウィンドウの幅（px）
const TWO_COLUMNS: f32 = 960.0;
/// カードの外側（題名・余白・ウィンドウの端とのすき間）に使う高さ（px）
const AROUND_H: f32 = 100.0;

/// 設定画面を開く。`repo` は表示中のタブ（名前とメールの設定に使う）。
pub(super) fn open(
    app: WeakEntity<FerrolineApp>,
    repo: Option<WeakEntity<RepoView>>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| SettingsView {
        app,
        repo,
        scroll: ScrollHandle::new(),
        theme: cx.focus_handle(),
        rows: HashMap::new(),
        groups: HashMap::new(),
        revealed: Rc::default(),
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let wide = is_wide(window);
        dialog
            .title(text::SETTINGS_TITLE)
            .w(px(if wide { 880. } else { 570. }))
            .margin_top(px(if wide { 70. } else { 20. }))
            .p(px(20.))
            .pt(px(16.))
            .gap_2()
            .bg(dialog_bg())
            // 決定のボタンはないので、Enter では閉じない
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

fn is_wide(window: &Window) -> bool {
    window.viewport_size().width >= px(TWO_COLUMNS)
}

struct SettingsView {
    app: WeakEntity<FerrolineApp>,
    repo: Option<WeakEntity<RepoView>>,
    scroll: ScrollHandle,
    theme: FocusHandle,
    /// 項目の行。キーボードで移ったとき、行ごと見える位置まで流すのに使う
    rows: HashMap<&'static str, FocusHandle>,
    /// 横に並んだ選択肢。1 組で 1 つの Tab の行き先にする
    groups: HashMap<&'static str, FocusHandle>,
    /// 最後に見える位置まで流したもの（手で流したあとに引き戻さないため）
    revealed: Rc<RefCell<Option<FocusHandle>>>,
}

/// 設定を変えて保存し、画面を描き直す。
fn change(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    f(&mut cx.global_mut::<SettingsGlobal>().0);
    crate::ui::save_settings(cx);
    cx.refresh_windows();
}

/// 矢印キーで選ぶ、次の選択肢。端では止まる。何も選んでいなければ、進むと最初、戻ると最後。
/// 矢印でないキーは `None`。
fn arrow_target(key: &str, selected: Option<usize>, len: usize) -> Option<usize> {
    match key {
        "right" | "down" => Some(selected.map_or(0, |i| (i + 1).min(len - 1))),
        "left" | "up" => Some(selected.map_or(len - 1, |i| i.saturating_sub(1))),
        _ => None,
    }
}

/// キーボードで選んでいるものを囲む輪。差し色で塗った部品でも見えるよう、間を空ける。
/// 影で描くので、使う側には背景の色が要る（ないと中まで塗られて見える）。
fn focus_ring(s: StyleRefinement) -> StyleRefinement {
    let ring = |color: Tone, spread: f32| BoxShadow {
        color: hex(color),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset: false,
    };
    s.shadow(vec![ring(Palette::ACCENT, 4.), ring(Palette::BG, 2.)])
}

/// 押せるもの（スイッチ・リンク）。クリックと Space のほか、Enter でも動かす。
/// ダイアログの中では Enter が「決定」になるので、ここで先に受け取る。
fn pressable(d: Stateful<Div>, f: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    let f = Rc::new(f);
    let by_enter = f.clone();
    d.focusable()
        .tab_stop(true)
        .focus_visible(focus_ring)
        .cursor_pointer()
        .on_action(move |_: &Enter, window, cx| by_enter(window, cx))
        .on_click(move |_, window, cx| f(window, cx))
}

fn section(title: &'static str) -> Div {
    div()
        .mt_4()
        .mb(px(6.))
        .mx(px(2.))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hex(Palette::TEXT_DIM))
        .child(title)
}

/// 項目をまとめる枠。間に線を引く。
fn group(rows: Vec<AnyElement>) -> Div {
    let mut d = div()
        .flex()
        .flex_col()
        .rounded(px(STYLE.card_radius))
        .border_1()
        .border_color(hex(Palette::BORDER))
        .bg(hex(Palette::BG));
    for (i, row) in rows.into_iter().enumerate() {
        d = d.child(
            div()
                .when(i > 0, |d| d.border_t_1())
                .border_color(hex(Palette::BORDER))
                .child(row),
        );
    }
    d
}

fn hint(s: impl Into<SharedString>) -> Div {
    div()
        .mt(px(1.))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(hex(Palette::TEXT_FAINT))
        .child(s.into())
}

/// 項目の右に置くボタン。`pressable` と同じわけで、Enter を先に受け取る。
pub(super) fn action_button(
    id: impl Into<ElementId>,
    label: &'static str,
    enabled: bool,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let f = Rc::new(f);
    let by_enter = f.clone();
    div()
        .flex_shrink_0()
        .on_action(move |_: &Enter, window, cx| by_enter(window, cx))
        .child(
            Button::new(id)
                .label(label)
                .small()
                .disabled(!enabled)
                .on_click(move |_, window, cx| f(window, cx)),
        )
}

/// 切り替えスイッチ。オフのときも押せると分かるように枠を出す。
fn switch(
    id: &'static str,
    label: &'static str,
    on: bool,
    f: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let track = div()
        .id(id)
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex_shrink_0()
        .w(px(40.))
        .h(px(20.))
        .rounded(px(10.))
        .border_1()
        .border_color(hex(if on {
            Palette::ACCENT
        } else {
            Palette::INPUT_BORDER
        }))
        .bg(hex(if on { Palette::ACCENT } else { Palette::BG }))
        .child(
            div()
                .absolute()
                .top(px(3.))
                .left(px(if on { 23. } else { 3. }))
                .size(px(12.))
                .rounded_full()
                .bg(hex(if on {
                    Palette::ON_ACCENT
                } else {
                    Palette::INPUT_BORDER
                })),
        );
    pressable(track, move |window, cx| f(!on, window, cx))
}

/// 画面の明るさの見本。「OS に合わせる」は、左を明るく、右を暗くする。
fn preview(theme: ThemeSetting) -> Div {
    // 見本の色は、いまの明るさに関わらず同じにする
    fn picture(dark: bool) -> Div {
        let pick = |t: Tone| -> Hsla { rgb(if dark { t.dark } else { t.light }).into() };
        let text: Hsla = rgb(if dark { 0x6b727c } else { 0xc5ccd5 }).into();
        let line = |top: f32, width: f32, color: Hsla| {
            div()
                .absolute()
                .left(relative(0.34))
                .top(px(top))
                .w(relative(width))
                .h(px(5.))
                .rounded(px(3.))
                .bg(color)
        };
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .child(
                div()
                    .absolute()
                    .left(relative(0.28))
                    .top(px(9.))
                    .right(px(8.))
                    .bottom_0()
                    .rounded_t(px(3.))
                    .bg(pick(Palette::PANEL)),
            )
            .child(line(16., 0.46, text))
            .child(line(28., 0.34, text))
            .child(line(40., 0.26, rgb(0x3c8078).into()))
    }
    let base = |dark: bool| -> Hsla {
        rgb(if dark {
            Palette::BASE.dark
        } else {
            Palette::BASE.light
        })
        .into()
    };
    let r = px(5.);
    let frame = div()
        .relative()
        .flex()
        .h(px(58.))
        .rounded(px(6.))
        .border_1()
        .border_color(hex(Palette::INPUT_BORDER));
    // GPUI は四角くしか切り抜かないので、角は地の色を置く側で丸める
    match theme {
        ThemeSetting::System => frame
            .child(
                div()
                    .relative()
                    .overflow_hidden()
                    .w_1_2()
                    .h_full()
                    .rounded_l(r)
                    .bg(base(false))
                    .child(picture(false).left_0().w(relative(2.))),
            )
            .child(
                div()
                    .relative()
                    .overflow_hidden()
                    .w_1_2()
                    .h_full()
                    .rounded_r(r)
                    .bg(base(true))
                    .child(picture(true).right_0().w(relative(2.))),
            ),
        _ => {
            let dark = theme == ThemeSetting::Dark;
            frame.child(
                div()
                    .relative()
                    .size_full()
                    .rounded(r)
                    .bg(base(dark))
                    .child(picture(dark).left_0().w_full()),
            )
        }
    }
}

/// GitHub に送る内容を見せる。
fn show_avatars_detail(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, _| {
        dialog
            .title(text::TITLE_AVATARS_DETAIL)
            .w(px(480.))
            .bg(dialog_bg())
            .child(
                v_flex_gap()
                    .text_sm()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::avatars_note()),
            )
            .footer(
                h_flex_end().child(
                    Button::new("close")
                        .label(text::CLOSE)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

fn set_theme(theme: ThemeSetting, window: &mut Window, cx: &mut App) {
    if cx.global::<SettingsGlobal>().0.appearance.theme != theme {
        change(cx, |s| s.appearance.theme = theme);
        crate::ui::apply_appearance(window, cx);
    }
}

/// アイコンの取得を切り替える。オンにするときは、送る内容を見せて確かめる。
fn set_avatars(on: bool, window: &mut Window, cx: &mut App) {
    if !on {
        change(cx, |s| s.avatars.enabled = false);
        return;
    }
    Confirm::new(text::TITLE_AVATARS_ON, text::AVATARS_ON_MESSAGE)
        .note(text::avatars_note())
        .ok(text::TURN_ON)
        .open(window, cx, |_, cx| {
            change(cx, |s| s.avatars.enabled = true);
            true
        });
}

/// 自動フェッチの間隔（分）の選択肢。0 は「しない」。
const AUTO_FETCH: [u32; 4] = [0, 5, 15, 60];

/// 自動フェッチの間隔を変える。オンにするときは、つなぐ先と送る内容を見せて確かめる。
fn set_auto_fetch(app: &WeakEntity<FerrolineApp>, minutes: u32, window: &mut Window, cx: &mut App) {
    let on = cx.global::<SettingsGlobal>().0.remote.auto_fetch_minutes > 0;
    if on || minutes == 0 {
        change(cx, |s| s.remote.auto_fetch_minutes = minutes);
        return;
    }
    let remotes = app
        .read_with(cx, |app, cx| app.open_remotes(cx))
        .unwrap_or_default();
    Confirm::new(text::SETTING_AUTO_FETCH, text::confirm_auto_fetch(minutes))
        .details(text::auto_fetch_details(&remotes))
        .promise(text::AUTO_FETCH_PROMISE)
        .ok(text::TURN_ON)
        .open(window, cx, move |_, cx| {
            change(cx, |s| s.remote.auto_fetch_minutes = minutes);
            true
        });
}

/// プルリクエストを出すかを切り替える。オンにするときは、つなぐ先と送る内容を見せて確かめる。
fn set_pulls(app: &WeakEntity<FerrolineApp>, on: bool, window: &mut Window, cx: &mut App) {
    let repos = app.read_with(cx, |app, cx| app.open_github_repos(cx));
    let app = app.clone();
    let set = move |on: bool, cx: &mut App| {
        change(cx, |s| s.remote.pull_requests = on);
        app.update(cx, |app, cx| app.pulls_changed(cx)).ok();
    };
    if !on {
        set(false, cx);
        return;
    }
    crate::ui::pulls::ask_turn_on(repos.unwrap_or_default(), window, cx, move |cx| {
        set(true, cx)
    });
}

/// コミットを読み直す設定（並べ方・リモートブランチ）を変える。同じ値なら読み直さない。
fn change_and_reload(app: &WeakEntity<FerrolineApp>, cx: &mut App, f: impl FnOnce(&mut Settings)) {
    let before = cx.global::<SettingsGlobal>().0.graph.clone();
    change(cx, f);
    let after = &cx.global::<SettingsGlobal>().0.graph;
    if (before.order, before.show_remote_branches) != (after.order, after.show_remote_branches) {
        app.update(cx, |app, cx| app.reload_tabs(cx)).ok();
    }
}

fn reset(app: &WeakEntity<FerrolineApp>, window: &mut Window, cx: &mut App) {
    let app = app.clone();
    Confirm::new(text::SETTING_RESET, text::RESET_MESSAGE)
        .note(text::RESET_NOTE)
        .ok(text::RESET_OK)
        .danger()
        .open(window, cx, move |window, cx| {
            change_and_reload(&app, cx, |s| *s = Settings::default());
            app.update(cx, |app, cx| app.pulls_changed(cx)).ok();
            crate::ui::apply_appearance(window, cx);
            true
        });
}

impl SettingsView {
    /// 項目の行。`below` のときは、部品を名前の下に置く。
    fn row(
        &mut self,
        id: &'static str,
        label: &'static str,
        sub: Option<Div>,
        below: bool,
        control: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = self
            .rows
            .entry(id)
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let (scroll, revealed) = (self.scroll.clone(), self.revealed.clone());
        let row = handle.clone();
        let me = cx.entity_id();
        // キーボードで移った先が隠れていたら、その行が全部見えるところまで流す
        let reveal = canvas(
            move |bounds, window, cx| {
                if !window.last_input_was_keyboard() || !row.contains_focused(window, cx) {
                    return;
                }
                let focused = window.focused(cx);
                if *revealed.borrow() == focused {
                    return;
                }
                *revealed.borrow_mut() = focused;
                let view = scroll.bounds();
                let margin = px(8.);
                let dy = if bounds.top() < view.top() {
                    view.top() - bounds.top() + margin
                } else if bounds.bottom() > view.bottom() {
                    view.bottom() - bounds.bottom() - margin
                } else {
                    return;
                };
                let mut offset = scroll.offset();
                offset.y = (offset.y + dy).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                cx.defer(move |cx| cx.notify(me));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let name = div()
            .min_w_0()
            .when(!below, |d| d.flex_1())
            .child(label)
            .children(sub);
        div()
            .track_focus(&handle)
            .relative()
            .flex()
            .gap_x_4()
            .gap_y(px(8.))
            .px(px(14.))
            .py(px(9.))
            .min_h(px(50.))
            .map(|d| {
                if below {
                    d.flex_col()
                } else {
                    d.flex_row().items_center()
                }
            })
            .child(reveal)
            .child(name)
            .child(control)
            .into_any_element()
    }

    /// 横に並んだ選択肢。
    fn segments(
        &mut self,
        id: &'static str,
        label: &'static str,
        labels: Vec<SharedString>,
        selected: Option<usize>,
        cx: &mut Context<Self>,
        pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let handle = self
            .groups
            .entry(id)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let pick = Rc::new(pick);
        let by_key = pick.clone();
        let len = labels.len();
        div()
            .id(id)
            .role(Role::RadioGroup)
            .aria_label(label)
            .track_focus(&handle)
            .focus_visible(focus_ring)
            .flex()
            .flex_shrink_0()
            // 縦に積む行の中でも、幅いっぱいには広げない
            .self_start()
            .p(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(hex(Palette::BORDER))
            .bg(hex(Palette::RAISED))
            .on_key_down(move |ev, window, cx| {
                if let Some(i) = arrow_target(&ev.keystroke.key, selected, len) {
                    cx.stop_propagation();
                    if selected != Some(i) {
                        by_key(i, window, cx);
                    }
                }
            })
            .children(labels.into_iter().enumerate().map(|(i, label)| {
                let on = selected == Some(i);
                let pick = pick.clone();
                div()
                    .id(i)
                    .role(Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .px(px(11.))
                    .py(px(3.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(transparent_black())
                    .text_size(px(13.))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .text_color(hex(Palette::TEXT_DIM))
                    .when(on, |d| {
                        d.bg(hex(Palette::TOGGLE_ON))
                            .border_color(hex(Palette::BORDER))
                            .text_color(hex(Palette::TEXT))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!on, |d| d.hover(|s| s.text_color(hex(Palette::TEXT))))
                    .on_click(move |_, window, cx| {
                        if !on {
                            pick(i, window, cx)
                        }
                    })
                    .child(label)
            }))
            .into_any_element()
    }

    /// 画面の明るさ。見本の絵から選ぶ。
    fn theme_cards(&self, current: ThemeSetting) -> AnyElement {
        const THEMES: [(ThemeSetting, &str); 3] = [
            (ThemeSetting::System, text::THEME_SYSTEM),
            (ThemeSetting::Light, text::THEME_LIGHT),
            (ThemeSetting::Dark, text::THEME_DARK),
        ];
        let selected = THEMES.iter().position(|(t, _)| *t == current);
        div()
            .id("theme")
            .role(Role::RadioGroup)
            .aria_label(text::SETTING_THEME)
            .track_focus(&self.theme.clone().tab_stop(true))
            .focus_visible(focus_ring)
            .rounded(px(8.))
            .bg(hex(Palette::BG))
            .flex()
            .gap(px(2.))
            // 選んだ印の枠の分だけ外へ広げ、絵の端をほかの項目とそろえる
            .mx(px(-4.))
            .on_key_down(move |ev, window, cx| {
                if let Some(i) = arrow_target(&ev.keystroke.key, selected, THEMES.len()) {
                    cx.stop_propagation();
                    set_theme(THEMES[i].0, window, cx);
                }
            })
            .children(THEMES.into_iter().enumerate().map(|(i, (theme, label))| {
                let on = theme == current;
                div()
                    .id(i)
                    .role(Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .flex_1()
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .child(
                        div()
                            .p(px(2.))
                            .rounded(px(9.))
                            .border_2()
                            .border_color(if on {
                                hex(Palette::ACCENT)
                            } else {
                                transparent_black()
                            })
                            .child(preview(theme)),
                    )
                    .child(
                        div()
                            .mt(px(1.))
                            .text_center()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(hex(Palette::TEXT_DIM))
                            .when(on, |d| {
                                d.text_color(hex(Palette::TEXT))
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(label),
                    )
                    .on_click(move |_, window, cx| set_theme(theme, window, cx))
            }))
            .into_any_element()
    }

    fn appearance(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme_cards(s.appearance.theme);
        let translucent = switch(
            "translucent",
            text::SETTING_TRANSLUCENT,
            s.appearance.translucent,
            |on, window, cx| {
                change(cx, |s| s.appearance.translucent = on);
                crate::ui::apply_appearance(window, cx);
            },
        );
        let spacing = self.segments(
            "row-spacing",
            text::SETTING_ROW_SPACING,
            vec![
                text::ROW_NARROW.into(),
                text::ROW_NORMAL.into(),
                text::ROW_WIDE.into(),
            ],
            RowSpacing::of(s.graph.row_height)
                .and_then(|r| RowSpacing::ALL.iter().position(|a| *a == r)),
            cx,
            |i, _, cx| change(cx, |s| s.graph.row_height = RowSpacing::ALL[i].height()),
        );
        let rows = vec![
            self.row("theme", text::SETTING_THEME, None, true, theme, cx),
            self.row(
                "translucent",
                text::SETTING_TRANSLUCENT,
                Some(hint(text::SETTING_TRANSLUCENT_HINT)),
                false,
                translucent,
                cx,
            ),
            self.row(
                "row-spacing",
                text::SETTING_ROW_SPACING,
                None,
                false,
                div().flex_shrink_0().child(spacing),
                cx,
            ),
        ];
        div()
            .child(section(text::SECTION_APPEARANCE))
            .child(group(rows))
    }

    fn commit_list(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        // 同じ時刻を 2 つの書き方で見せる
        let now = text::now_unix();
        let sample = now - 3 * 3600;
        let date = self.segments(
            "date-format",
            text::SETTING_DATE_FORMAT,
            vec![
                text::format_date(sample).into(),
                text::format_relative(sample, now).into(),
            ],
            Some((s.commit_list.date_format == DateFormat::Relative) as usize),
            cx,
            |i, _, cx| {
                change(cx, |s| {
                    s.commit_list.date_format = [DateFormat::Absolute, DateFormat::Relative][i]
                })
            },
        );
        let app = self.app.clone();
        let order = self.segments(
            "order",
            text::SETTING_ORDER,
            vec![text::ORDER_TOPO.into(), text::ORDER_DATE.into()],
            Some((s.graph.order == CommitOrder::Date) as usize),
            cx,
            move |i, _, cx| {
                change_and_reload(&app, cx, |s| {
                    s.graph.order = [CommitOrder::Topo, CommitOrder::Date][i]
                })
            },
        );
        let app = self.app.clone();
        let remotes = switch(
            "remotes",
            text::SETTING_SHOW_REMOTES,
            s.graph.show_remote_branches,
            move |on, _, cx| change_and_reload(&app, cx, |s| s.graph.show_remote_branches = on),
        );
        let columns = columns(s.commit_list.shown);
        let rows = vec![
            self.row(
                "date-format",
                text::SETTING_DATE_FORMAT,
                None,
                true,
                date,
                cx,
            ),
            self.row("order", text::SETTING_ORDER, None, true, order, cx),
            self.row(
                "remotes",
                text::SETTING_SHOW_REMOTES,
                None,
                false,
                remotes,
                cx,
            ),
            self.row("columns", text::SETTING_COLUMNS, None, true, columns, cx),
        ];
        div()
            .child(section(text::SECTION_COMMIT_LIST))
            .child(group(rows))
    }

    fn remote(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let app = self.app.clone();
        let now = s.remote.auto_fetch_minutes;
        let interval = self.segments(
            "auto-fetch",
            text::SETTING_AUTO_FETCH,
            AUTO_FETCH
                .map(|m| text::auto_fetch_every(m).into())
                .to_vec(),
            AUTO_FETCH.iter().position(|m| *m == now),
            cx,
            move |i, window, cx| set_auto_fetch(&app, AUTO_FETCH[i], window, cx),
        );
        let row = self.row(
            "auto-fetch",
            text::SETTING_AUTO_FETCH,
            Some(hint(text::SETTING_AUTO_FETCH_HINT)),
            true,
            interval,
            cx,
        );
        let app = self.app.clone();
        let pulls = switch(
            "pulls",
            text::SETTING_PULLS,
            s.remote.pull_requests,
            move |on, window, cx| set_pulls(&app, on, window, cx),
        );
        let pulls = self.row(
            "pulls",
            text::SETTING_PULLS,
            Some(hint(text::SETTING_PULLS_HINT)),
            false,
            pulls,
            cx,
        );
        div()
            .child(section(text::REMOTE))
            .child(group(vec![row, pulls]))
    }

    fn author(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let avatars = switch(
            "avatars",
            text::SETTING_AVATARS,
            s.avatars.enabled,
            set_avatars,
        );
        let sub = hint(text::SETTING_AVATARS_HINT).child(pressable(
            div()
                .id("avatars-detail")
                .role(Role::Link)
                .aria_label(text::AVATARS_DETAIL)
                .self_start()
                .rounded(px(2.))
                .bg(hex(Palette::BG))
                .text_color(hex(Palette::ACCENT))
                .hover(|s| s.underline())
                .child(text::AVATARS_DETAIL),
            show_avatars_detail,
        ));
        let repo = self.repo.as_ref().and_then(|r| r.upgrade());
        let name = repo.as_ref().map(|r| r.read(cx).repo.name());
        let identity = action_button(
            "repo-author",
            text::CHANGE,
            repo.is_some(),
            move |window, cx| {
                if let Some(r) = &repo {
                    r.update(cx, |r, cx| r.ask_repo_author(window, cx));
                }
            },
        );
        let rows = vec![
            self.row(
                "avatars",
                text::SETTING_AVATARS,
                Some(sub.flex().flex_col()),
                false,
                avatars,
                cx,
            ),
            self.row(
                "repo-author",
                text::SETTING_REPO_AUTHOR,
                Some(hint(text::repo_author_scope(name.as_deref()))),
                false,
                identity,
                cx,
            ),
        ];
        div()
            .child(section(text::SECTION_AUTHOR))
            .child(group(rows))
    }

    fn this_app(&mut self, cx: &mut Context<Self>) -> Div {
        let open = action_button("open-file", text::OPEN, true, |_, cx| {
            let path = Settings::path();
            // 一度も変えていなければファイルがまだ無いので、今の設定で作る
            if !path.exists() {
                crate::ui::save_settings(cx);
            }
            cx.open_with_system(&path);
        });
        let app = self.app.clone();
        let reset = action_button("reset", text::RESET, true, move |window, cx| {
            reset(&app, window, cx)
        });
        let rows = vec![
            self.row(
                "file",
                text::SETTING_FILE,
                Some(hint(text::SETTING_FILE_HINT)),
                false,
                open,
                cx,
            ),
            self.row("reset", text::SETTING_RESET, None, false, reset, cx),
        ];
        div().child(section(text::SECTION_APP)).child(group(rows))
    }
}

/// 表示する列のチェック。見出しの右クリックと同じ設定を変える。
fn columns(shown: ShownColumns) -> impl IntoElement {
    div().flex().flex_wrap().gap_x_4().gap_y(px(6.)).children(
        ListColumn::ALL.into_iter().enumerate().map(|(i, col)| {
            let toggle = move |cx: &mut App| change(cx, |s| s.commit_list.shown.toggle(col));
            let checkbox = Checkbox::new(("column", i))
                .label(match col {
                    ListColumn::Labels => text::COL_LABELS,
                    ListColumn::Graph => text::COL_GRAPH,
                    ListColumn::Author => text::COL_AUTHOR,
                    ListColumn::Date => text::COL_DATE,
                    ListColumn::Hash => text::COL_HASH,
                })
                .small()
                .checked(shown.is_shown(col))
                .on_click(move |_, _, cx| toggle(cx));
            // `pressable` と同じわけで、Enter を先に受け取る
            div()
                .on_action(move |_: &Enter, _, cx| toggle(cx))
                .child(checkbox)
        }),
    )
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = cx.global::<SettingsGlobal>().0.clone();
        let appearance = self.appearance(&s, cx);
        let commit_list = self.commit_list(&s, cx);
        let remote = self.remote(&s, cx);
        let author = self.author(&s, cx);
        let this_app = self.this_app(cx);
        let body = if is_wide(window) {
            let column = || div().flex_1().min_w_0();
            div()
                .flex()
                .items_start()
                .gap(px(18.))
                .child(column().child(appearance).child(this_app))
                .child(column().child(commit_list).child(remote).child(author))
        } else {
            div()
                .child(appearance)
                .child(commit_list)
                .child(remote)
                .child(author)
                .child(this_app)
        };
        // 収まらない分は、題名と閉じるボタンを残して中だけを縦に流す
        let max_h = (window.viewport_size().height - px(AROUND_H)).max(px(200.));
        div()
            .relative()
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(hex(Palette::TEXT))
            .child(
                div()
                    .id("settings-body")
                    .max_h(max_h)
                    // 輪が端で切れないように、少しだけ内側に置く
                    .px(px(3.))
                    .mx(px(-3.))
                    .pb(px(3.))
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(body.mt(px(-10.))),
            )
            .vertical_scrollbar(&self.scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::arrow_target;

    #[test]
    fn arrows_move_within_the_choices() {
        assert_eq!(arrow_target("right", Some(0), 3), Some(1));
        assert_eq!(arrow_target("down", Some(2), 3), Some(2));
        assert_eq!(arrow_target("left", Some(2), 3), Some(1));
        assert_eq!(arrow_target("up", Some(0), 3), Some(0));
        // 行の間隔がどれにも当てはまらないとき
        assert_eq!(arrow_target("right", None, 3), Some(0));
        assert_eq!(arrow_target("left", None, 3), Some(2));
        assert_eq!(arrow_target("tab", Some(0), 3), None);
    }
}
