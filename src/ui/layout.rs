//! タブの中身の配置: サイドバー | コミット一覧（＋差分ビュー） | 右パネル。
//! 境目をドラッグして幅・高さを変えられる（仕様書 4 章）。

use gpui_kit::*;

use crate::settings::ColumnWidths;
use crate::ui::SettingsGlobal;
use crate::ui::repo_view::{RepoView, Resizing};
use crate::ui::theme::{Palette, hex, hexa};

/// 境目のドラッグを終える。列の幅は全部のタブで共通の設定なので、ここで保存する。
fn finish_resizing(this: &mut RepoView, cx: &mut Context<RepoView>) {
    if matches!(this.resizing, Some(Resizing::Column { .. })) {
        let _ = cx.global::<SettingsGlobal>().0.save();
        cx.refresh_windows();
    }
    this.resizing = None;
}

fn f(p: Pixels) -> f32 {
    p / px(1.0)
}

const HANDLE_W: f32 = 3.0;

/// パネルの開き具合（0 = 閉じている、1 = 開いている）を動かすばね。
/// 減衰比 1（行き過ぎない）で、0.2 秒ほどで止まる。
fn panel_spring(open: bool) -> SpringAnimation<f32> {
    SpringAnimation::new(SpringConfig::new(700., 53., 1.))
        .to(if open { 1. } else { 0. })
        .with_epsilon(0.001)
}

fn handle(id: &'static str, vertical: bool) -> Stateful<Div> {
    let d = div()
        .id(id)
        .flex_shrink_0()
        .bg(hex(Palette::BORDER))
        .hover(|s| s.bg(hexa(Palette::ACCENT, 0.8)));
    if vertical {
        d.w(px(HANDLE_W)).h_full().cursor_col_resize()
    } else {
        d.h(px(3.)).w_full().cursor_row_resize()
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_diff = self.open_file.is_some();
        let mut center = div().flex().flex_col().flex_1().min_w_0().h_full().child(
            div()
                .flex_1()
                .min_h_0()
                .child(self.render_commit_list(window, cx)),
        );
        if show_diff {
            center = center
                .child(handle("diff-handle", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, _, _| {
                        this.resizing = Some(Resizing::Diff {
                            start_y: f(ev.position.y),
                            start_h: this.diff_height,
                        });
                    }),
                ))
                .child(
                    div()
                        .h(px(self.diff_height))
                        .flex_shrink_0()
                        .child(self.render_diff_view(window, cx)),
                );
        }

        let mut root = div()
            .flex()
            .flex_row()
            .size_full()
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
                match r {
                    Resizing::Sidebar { start_x, start_w } => {
                        this.sidebar_width =
                            (start_w + f(ev.position.x) - start_x).clamp(140.0, 520.0);
                    }
                    Resizing::Detail { start_x, start_w } => {
                        this.detail_width = (start_w - (f(ev.position.x) - start_x))
                            .clamp(240.0, f(size.width) * 0.6);
                    }
                    Resizing::Diff { start_y, start_h } => {
                        this.diff_height = (start_h - (f(ev.position.y) - start_y))
                            .clamp(120.0, f(size.height) * 0.8);
                    }
                    Resizing::Column {
                        boundary,
                        start_x,
                        start,
                    } => {
                        let dx = f(ev.position.x) - start_x;
                        cx.global_mut::<SettingsGlobal>().0.commit_list.columns =
                            ColumnWidths::dragged(start, boundary, dx);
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
        let sidebar_w = self.sidebar_width + HANDLE_W;
        root = root.child(
            div()
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .flex()
                .flex_row()
                .child(
                    div()
                        .w(px(self.sidebar_width))
                        .h_full()
                        .flex_shrink_0()
                        .child(self.render_sidebar(window, cx)),
                )
                .child(handle("sidebar-handle", true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, _, _| {
                        this.resizing = Some(Resizing::Sidebar {
                            start_x: f(ev.position.x),
                            start_w: this.sidebar_width,
                        });
                    }),
                ))
                .with_spring(
                    "sidebar-open",
                    panel_spring(!self.sidebar_hidden),
                    move |d, open| d.w(px(sidebar_w * open)),
                ),
        );
        root = root.child(center);
        let detail_w = self.detail_width + HANDLE_W;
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
                    cx.listener(|this, ev: &MouseDownEvent, _, _| {
                        this.resizing = Some(Resizing::Detail {
                            start_x: f(ev.position.x),
                            start_w: this.detail_width,
                        });
                    }),
                ))
                .child(
                    div()
                        .w(px(self.detail_width))
                        .h_full()
                        .flex_shrink_0()
                        .child(self.render_details(window, cx)),
                )
                .with_spring(
                    "detail-open",
                    panel_spring(!self.detail_hidden),
                    move |d, open| d.w(px(detail_w * open)),
                ),
        );
        root
    }
}
