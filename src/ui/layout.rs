//! タブの中身の配置: サイドバー | コミット一覧 | 右パネル（詳細と、その下に差分）。
//!
//! 差分は次のときだけ、コミット一覧の下に広く出す: 右パネルを隠しているとき、窓が狭くて
//! 右パネルに入らないとき、コンフリクトの解決画面のとき（自分と相手を左右に並べるため）。
//! 境目をドラッグして幅・高さを変えられる（仕様書 4 章）。

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::ops::DiffTarget;
use crate::settings::ColumnWidths;
use crate::ui::SettingsGlobal;
use crate::ui::repo_view::{RepoView, Resizing};
use crate::ui::theme::{Palette, card, hex};

/// 境目のドラッグを終える。列の幅は全部のタブで共通の設定なので、ここで保存する。
fn finish_resizing(this: &mut RepoView, cx: &mut Context<RepoView>) {
    if matches!(this.resizing, Some(Resizing::Column { .. })) {
        crate::ui::save_settings(cx);
        cx.refresh_windows();
    }
    this.resizing = None;
}

fn f(p: Pixels) -> f32 {
    p / px(1.0)
}

/// 面と面の間のすき間。ここをつかんで幅・高さを変える。
const GAP: f32 = 10.0;
/// タブ列（42）とツールバー（48）の高さ
const TOP_H: f32 = 90.0;
/// コミット一覧に残す幅。足りなければ右パネルを狭める
const MIN_LIST_W: f32 = 420.0;
const MIN_RIGHT_W: f32 = 260.0;
/// サイドバーが窓に占める割合の上限
const MAX_SIDEBAR_RATIO: f32 = 0.24;
/// 右パネルに差分を出すのに要る幅
const MIN_DIFF_W: f32 = 380.0;

/// 窓の大きさに合わせて決めた、各パネルの大きさ。
struct Sizes {
    sidebar: f32,
    right: f32,
    list: f32,
    diff: f32,
    /// 差分を右パネルに出す（false なら一覧の下）
    diff_on_right: bool,
}

/// サイドバーをドラッグで広げられる限り。一覧に `min_list` を残す。
/// `right` は右パネルに使いたい幅（隠していれば None）。
fn sidebar_limit(w: f32, right: Option<f32>, min_list: f32) -> f32 {
    let right = match right {
        // 一覧が `MIN_LIST_W` より広い間は、右パネルは縮まない
        Some(right) if min_list > MIN_LIST_W => right.max(MIN_RIGHT_W) + GAP,
        Some(_) => MIN_RIGHT_W + GAP,
        None => 0.0,
    };
    (w - GAP * 2.0 - right - min_list).min(w * MAX_SIDEBAR_RATIO)
}

/// 右パネルをドラッグで広げられる限り。`sidebar` はサイドバーに使っている幅。
fn right_limit(w: f32, sidebar: f32, min_list: f32) -> f32 {
    (w - sidebar - GAP * 3.0 - min_list.max(MIN_LIST_W)).min(w * 0.6)
}

impl RepoView {
    /// 右パネルに使いたい幅（一覧が狭くなりすぎるときは、これより縮める）。
    fn wanted_right(&self, w: f32) -> f32 {
        self.right_width.unwrap_or((w * 0.31).clamp(340.0, 640.0))
    }

    /// いま出ている列を隠さずに済む、コミット一覧の幅。隠れる列がなければ 0。
    fn min_list_width(&self, list_w: f32, cx: &App) -> f32 {
        let graph_w = self.graph_width();
        let shown = self.settings(cx).commit_list.shown.fitted(list_w, graph_w);
        if shown.right_columns().is_empty() {
            0.0
        } else {
            shown.min_list_width(graph_w)
        }
    }

    fn sizes(&self, window: &Window) -> Sizes {
        let view = window.viewport_size();
        let (w, h) = (f(view.width), f(view.height));
        let sidebar = self.sidebar_width.min(w * MAX_SIDEBAR_RATIO);
        let sidebar_used = if self.sidebar_hidden { 0.0 } else { sidebar };
        // 左右の端とサイドバーの右のすき間、一覧と右パネルの間のすき間
        let wanted = self.wanted_right(w);
        let room = w - sidebar_used - GAP * 3.0 - MIN_LIST_W;
        let right = wanted.min(room).max(MIN_RIGHT_W);
        let list =
            w - sidebar_used - GAP * 2.0 - if self.detail_hidden { 0.0 } else { right + GAP };
        let body = h - TOP_H - GAP * 2.0;
        // 行ごとの作者と画像は幅が要るので、いつも一覧の下に出す
        let wide = self.is_conflict_open() || self.blame.is_some() || self.shows_pictures();
        let diff_on_right = !self.detail_hidden && right >= MIN_DIFF_W && !wide;
        let diff = self
            .diff_height
            .unwrap_or(if diff_on_right {
                body * 0.54
            } else {
                (body * 0.45).min(340.0)
            })
            .min(body - 140.0)
            .max(120.0);
        Sizes {
            sidebar,
            right,
            list,
            diff,
            diff_on_right,
        }
    }

    fn is_conflict_open(&self) -> bool {
        self.open_file
            .as_ref()
            .is_some_and(|f| f.target == DiffTarget::Conflict)
    }

    /// 差分を右パネルに出しているか（並べ方の設定は、出す場所ごとに覚える）。
    pub fn diff_on_right(&self, window: &Window) -> bool {
        self.sizes(window).diff_on_right
    }
}

/// パネルの開き具合（0 = 閉じている、1 = 開いている）を動かすばね。
/// 減衰比 1（行き過ぎない）で、0.2 秒ほどで止まる。
fn panel_spring(open: bool) -> SpringAnimation<f32> {
    SpringAnimation::new(SpringConfig::new(700., 53., 1.))
        .to(if open { 1. } else { 0. })
        .with_epsilon(0.001)
}

/// 面の間のすき間。マウスを乗せると、つかめることが分かる線を出す。
fn handle(id: &'static str, vertical: bool) -> Stateful<Div> {
    let line = div()
        .rounded_full()
        .group_hover(id, |s| s.bg(hex(Palette::ACCENT)));
    let d = div()
        .id(id)
        .group(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0();
    if vertical {
        d.w(px(GAP))
            .h_full()
            .cursor_col_resize()
            .child(line.w(px(2.)).h_full())
    } else {
        d.h(px(GAP))
            .w_full()
            .cursor_row_resize()
            .child(line.h(px(2.)).w_full())
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sizes = self.sizes(window);
        let min_list = self.min_list_width(sizes.list, cx);
        let show_diff = self.open_file.is_some();
        let (sidebar_now, right_now, diff_now) = (sizes.sidebar, sizes.right, sizes.diff);

        // 差分は、右パネルの下か一覧の下のどちらか一方に出す
        let diff = show_diff.then(|| {
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .child(handle("diff-handle", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                        this.resizing = Some(Resizing::Diff {
                            start_y: f(ev.position.y),
                            start_h: diff_now,
                        });
                    }),
                ))
                .child(card().h(px(sizes.diff)).child(self.render_diff_view(
                    sizes.diff_on_right,
                    window,
                    cx,
                )))
        });
        let (diff_right, diff_below) = if sizes.diff_on_right {
            (diff, None)
        } else {
            (None, diff)
        };

        let center = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                card()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_commit_list(sizes.list, window, cx)),
            )
            .children(diff_below);

        let mut root = div()
            .flex()
            .flex_row()
            .size_full()
            .py(px(GAP))
            .pr(px(GAP))
            .key_context("RepoView")
            .track_focus(&self.focus)
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                let Some(r) = this.resizing else { return };
                if ev.pressed_button != Some(MouseButton::Left) {
                    // 一覧の外でボタンを離したとき（離したことはここで初めてわかる）
                    finish_resizing(this, cx);
                    return;
                }
                let size = window.viewport_size();
                let w = f(size.width);
                match r {
                    Resizing::Sidebar {
                        start_x,
                        start_w,
                        min_list,
                    } => {
                        let right = (!this.detail_hidden).then(|| this.wanted_right(w));
                        this.sidebar_width = (start_w + f(ev.position.x) - start_x)
                            .min(sidebar_limit(w, right, min_list))
                            .clamp(140.0, 520.0);
                    }
                    Resizing::Detail {
                        start_x,
                        start_w,
                        min_list,
                    } => {
                        let sidebar = if this.sidebar_hidden {
                            0.0
                        } else {
                            this.sizes(window).sidebar
                        };
                        this.right_width = Some(
                            (start_w - (f(ev.position.x) - start_x))
                                .min(right_limit(w, sidebar, min_list))
                                .max(MIN_RIGHT_W),
                        );
                    }
                    Resizing::Diff { start_y, start_h } => {
                        this.diff_height = Some(
                            (start_h - (f(ev.position.y) - start_y))
                                .clamp(120.0, f(size.height) * 0.8),
                        );
                    }
                    Resizing::Swipe => this.drag_swipe(ev.position.x),
                    Resizing::Column {
                        boundary,
                        start_x,
                        start,
                        saved,
                        spare,
                    } => {
                        let dx = f(ev.position.x) - start_x;
                        let dragged = ColumnWidths::dragged(start, boundary, dx, spare);
                        // 押しただけ、または元の位置に戻したときは、保存してあった幅を変えない
                        cx.global_mut::<SettingsGlobal>().0.commit_list.columns =
                            if dragged == start { saved } else { dragged };
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| finish_resizing(this, cx)),
            );

        // サイドバーと右パネルは、開閉で幅を 0 まで縮める（中身は幅を保ったまま端へ隠れる）。
        // ばねで動かすのは開き具合（0〜1）だけにして、境目のドラッグにはそのまま追従させる
        // サイドバーを閉じても、一覧の左にはすき間を残す
        let sidebar_w = sizes.sidebar;
        root = root.child(
            div()
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .flex()
                .flex_row()
                .justify_end()
                .child(
                    div()
                        .w(px(sizes.sidebar))
                        .h_full()
                        .flex_shrink_0()
                        .child(self.render_sidebar(window, cx)),
                )
                .child(
                    handle("sidebar-handle", true).when(!self.sidebar_hidden, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                                this.resizing = Some(Resizing::Sidebar {
                                    start_x: f(ev.position.x),
                                    start_w: sidebar_now,
                                    min_list,
                                });
                            }),
                        )
                    }),
                )
                .with_spring(
                    "sidebar-open",
                    panel_spring(!self.sidebar_hidden),
                    move |d, open| d.w(px(sidebar_w * open + GAP)),
                ),
        );
        root = root.child(center);
        let right_w = sizes.right + GAP;
        root = root.child(
            div()
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .flex()
                .flex_row()
                // 右端に寄せて、閉じるときは右へ隠れる
                .justify_end()
                .child(handle("detail-handle", true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                        this.resizing = Some(Resizing::Detail {
                            start_x: f(ev.position.x),
                            start_w: right_now,
                            min_list,
                        });
                    }),
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(sizes.right))
                        .h_full()
                        .flex_shrink_0()
                        .child(
                            card()
                                .flex_1()
                                .min_h_0()
                                .child(self.render_details(window, cx)),
                        )
                        .children(diff_right),
                )
                .with_spring(
                    "detail-open",
                    panel_spring(!self.detail_hidden),
                    move |d, open| d.w(px(right_w * open)),
                ),
        );
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{GAP, MIN_LIST_W, right_limit, sidebar_limit};

    #[test]
    fn panels_stop_before_the_list_gets_too_narrow() {
        let (w, min_list) = (1400.0, 578.0);
        // 右パネル: 一覧に min_list が残る所で止まる
        let right = right_limit(w, 240.0, min_list);
        assert_eq!(w - 240.0 - GAP * 3.0 - right, min_list);
        // サイドバー: 右パネルの幅はそのままで、一覧に min_list が残る所で止まる
        let sidebar = sidebar_limit(w, Some(500.0), min_list);
        assert_eq!(w - sidebar - GAP * 3.0 - 500.0, min_list);
        // 隠れる列がなければ、これまでどおりの限りまで広げられる
        assert_eq!(right_limit(w, 240.0, 0.0), w - 240.0 - 30.0 - MIN_LIST_W);
        assert_eq!(sidebar_limit(w, Some(500.0), 0.0), w * 0.24);
        assert_eq!(sidebar_limit(w, None, min_list), w * 0.24);
    }
}
