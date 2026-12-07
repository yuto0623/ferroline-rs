//! タブの中身の配置: サイドバー | コミット一覧（＋差分ビュー） | 右パネル。
//! 境目をドラッグして幅・高さを変えられる（仕様書 4 章）。

use gpui_kit::*;

use crate::settings::Column;
use crate::ui::SettingsGlobal;
use crate::ui::repo_view::{RepoView, Resizing};
use crate::ui::theme::{Palette, hex, hexa};

fn f(p: Pixels) -> f32 {
    p / px(1.0)
}

fn handle(id: &'static str, vertical: bool) -> Stateful<Div> {
    let d = div()
        .id(id)
        .flex_shrink_0()
        .bg(hex(Palette::BORDER))
        .hover(|s| s.bg(hexa(Palette::ACCENT, 0.8)));
    if vertical {
        d.w(px(3.)).h_full().cursor_col_resize()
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
                    this.resizing = None;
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
                        col,
                        start_x,
                        start_w,
                    } => {
                        // ブランチ・タグの列は右の境目、作者より右の列は左の境目をつかむ
                        let dx = f(ev.position.x) - start_x;
                        let w = if col == Column::Labels {
                            start_w + dx
                        } else {
                            start_w - dx
                        };
                        cx.global_mut::<SettingsGlobal>()
                            .0
                            .commit_list
                            .columns
                            .set(col, w);
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if matches!(this.resizing, Some(Resizing::Column { .. })) {
                        // 列の幅は全部のタブで共通の設定なので、離したときに保存する
                        let _ = cx.global::<SettingsGlobal>().0.save();
                        cx.refresh_windows();
                    }
                    this.resizing = None;
                }),
            );

        if !self.sidebar_hidden {
            root = root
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
                ));
        }
        root = root.child(center);
        if !self.detail_hidden {
            root = root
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
                );
        }
        root
    }
}
