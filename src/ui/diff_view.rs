//! 差分ビュー（仕様書 4 章・5.3）。「左右に並べる」と「1 列にまとめる」を切り替えられる。

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::diff::{DiffLine, DiffLineKind, side_by_side};
use crate::git::ops::DiffTarget;
use crate::settings::DiffLayout;
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, bg, hex, hexa, panel};

/// 表示する 1 行。
#[derive(Clone)]
enum DiffRow {
    Hunk { index: usize, header: SharedString },
    Inline(DiffLine),
    Pair(Option<DiffLine>, Option<DiffLine>),
}

/// すべての行を同じ高さにする（uniform_list の条件）
const LINE_H: f32 = 20.0;
const NO_W: f32 = 44.0;

impl RepoView {
    fn diff_rows(&self, layout: DiffLayout) -> Vec<DiffRow> {
        let Some(diff) = &self.diff else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for (i, h) in diff.hunks.iter().enumerate() {
            rows.push(DiffRow::Hunk {
                index: i,
                header: h.header.clone().into(),
            });
            match layout {
                DiffLayout::Inline => rows.extend(h.lines.iter().cloned().map(DiffRow::Inline)),
                DiffLayout::SideBySide => rows.extend(
                    side_by_side(h)
                        .into_iter()
                        .map(|r| DiffRow::Pair(r.left, r.right)),
                ),
            }
        }
        rows
    }

    pub fn render_diff_view(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let layout = cx.global::<SettingsGlobal>().0.diff.layout;
        let Some(file) = self.open_file.clone() else {
            return div().into_any_element();
        };
        if file.target == DiffTarget::Conflict {
            return self.render_conflict_view(cx);
        }
        let can_stage = matches!(file.target, DiffTarget::Unstaged | DiffTarget::Staged);
        let staged = file.target == DiffTarget::Staged;
        let title = match &file.old_path {
            Some(o) => format!("{o} → {}", file.path),
            None => file.path.clone(),
        };
        let target_label = match &file.target {
            DiffTarget::Staged => text::STAGED.to_string(),
            DiffTarget::Unstaged | DiffTarget::Untracked => text::UNSTAGED.to_string(),
            DiffTarget::Conflict => text::CONFLICTS.to_string(),
            DiffTarget::Commit { hash, .. } => crate::git::parse::short(hash).to_string(),
            DiffTarget::Range { from, to } => format!(
                "{} … {}",
                crate::git::parse::short(from),
                crate::git::parse::short(to)
            ),
        };

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(32.))
            .px_2()
            .flex_shrink_0()
            .border_b_1()
            .border_color(hex(Palette::BORDER))
            .bg(panel())
            .child(
                div()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(IconName::FileDiff),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .font_family(MONO)
                    .child(title),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(target_label),
            )
            .child(
                Button::new("layout-sbs")
                    .label(text::SIDE_BY_SIDE)
                    .xsmall()
                    .ghost()
                    .toggled(layout == DiffLayout::SideBySide)
                    .on_click(|_, _, cx| set_layout(DiffLayout::SideBySide, cx)),
            )
            .child(
                Button::new("layout-inline")
                    .label(text::INLINE)
                    .xsmall()
                    .ghost()
                    .toggled(layout == DiffLayout::Inline)
                    .on_click(|_, _, cx| set_layout(DiffLayout::Inline, cx)),
            )
            .child(
                icon_button("close-diff", IconName::X, text::CLOSE)
                    .on_click(cx.listener(|this, _, _, cx| this.close_diff(cx))),
            );

        let body: AnyElement = match &self.diff {
            None => message(text::LOADING),
            Some(d) if d.binary => message(text::BINARY_FILE),
            Some(d) if d.hunks.is_empty() => message(text::NO_DIFF),
            Some(_) => {
                let rows = self.diff_rows(layout);
                let count = rows.len();
                uniform_list(
                    "diff-lines",
                    count,
                    cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                        range
                            .map(|ix| render_diff_row(&rows[ix], ix, can_stage, staged, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.diff_scroll)
                .flex_1()
                .into_any_element()
            }
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg())
            .font_family(MONO)
            .child(header)
            .child(body)
            .into_any_element()
    }
}

fn message(s: &'static str) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(hex(Palette::TEXT_DIM))
        .child(s)
        .into_any_element()
}

fn set_layout(layout: DiffLayout, cx: &mut App) {
    let g = cx.global_mut::<SettingsGlobal>();
    g.0.diff.layout = layout;
    let _ = g.0.save();
    cx.refresh_windows();
}

fn render_diff_row(
    row: &DiffRow,
    ix: usize,
    can_stage: bool,
    staged: bool,
    cx: &mut Context<RepoView>,
) -> AnyElement {
    match row {
        DiffRow::Hunk { index, header } => {
            let index = *index;
            div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(LINE_H))
                .px_2()
                .gap_2()
                .bg(hexa(Palette::ACCENT, 0.10))
                .text_xs()
                .text_color(hex(Palette::TEXT_DIM))
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(header.clone()),
                )
                .when(can_stage, |d| {
                    d.child(
                        Button::new(("hunk", ix))
                            .label(if staged {
                                text::UNSTAGE_HUNK
                            } else {
                                text::STAGE_HUNK
                            })
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.stage_hunk(index, window, cx)
                            })),
                    )
                })
                .into_any_element()
        }
        DiffRow::Inline(l) => div()
            .flex()
            .flex_row()
            .h(px(LINE_H))
            .w_full()
            .bg(line_bg(l.kind))
            .child(line_no(l.old_no))
            .child(line_no(l.new_no))
            .child(line_text(l))
            .into_any_element(),
        DiffRow::Pair(left, right) => div()
            .flex()
            .flex_row()
            .h(px(LINE_H))
            .w_full()
            .child(half(left.as_ref(), true))
            .child(div().w(px(1.)).h_full().bg(hex(Palette::BORDER)))
            .child(half(right.as_ref(), false))
            .into_any_element(),
    }
}

fn half(l: Option<&DiffLine>, left: bool) -> Div {
    let base = div().flex().flex_row().flex_1().min_w_0().h_full();
    match l {
        None => base.bg(hexa(0xffffff, 0.02)),
        Some(l) => base
            .bg(line_bg(l.kind))
            .child(line_no(if left { l.old_no } else { l.new_no }))
            .child(line_text(l)),
    }
}

fn line_bg(kind: DiffLineKind) -> Hsla {
    match kind {
        DiffLineKind::Added => hex(Palette::ADDED_BG),
        DiffLineKind::Removed => hex(Palette::REMOVED_BG),
        _ => hexa(0, 0.0),
    }
}

fn line_no(n: Option<u32>) -> Div {
    div()
        .w(px(NO_W))
        .flex_shrink_0()
        .pr_2()
        .text_right()
        .text_xs()
        .line_height(px(LINE_H))
        .text_color(hex(Palette::TEXT_FAINT))
        .child(n.map(|n| n.to_string()).unwrap_or_default())
}

fn line_text(l: &DiffLine) -> Div {
    let (sign, color) = match l.kind {
        DiffLineKind::Added => ("+", hex(Palette::ADDED)),
        DiffLineKind::Removed => ("-", hex(Palette::REMOVED)),
        DiffLineKind::NoNewline => ("", hex(Palette::TEXT_FAINT)),
        DiffLineKind::Context => (" ", hex(Palette::TEXT_DIM)),
    };
    let text = l.text.replace('\t', "    ");
    div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_sm()
        .line_height(px(LINE_H))
        .child(
            div()
                .w(px(14.))
                .flex_shrink_0()
                .text_color(color)
                .child(sign),
        )
        .child(
            div()
                .text_color(if l.kind == DiffLineKind::Context {
                    hex(Palette::TEXT)
                } else {
                    color.opacity(1.0)
                })
                .when(
                    matches!(l.kind, DiffLineKind::Added | DiffLineKind::Removed),
                    |d| d.text_color(hex(Palette::TEXT)),
                )
                .child(text),
        )
}
