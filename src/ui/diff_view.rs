//! 差分ビュー（仕様書 4 章・5.3）。「左右に並べる」と「1 列にまとめる」を切り替えられる。

use std::collections::HashMap;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::diff::{DiffLine, DiffLineKind, changed_ranges, side_by_side};
use crate::git::ops::DiffTarget;
use crate::settings::{DiffLayout, PanelDiffLayout};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, hex, shade, ui_font};

/// 表示する 1 行。
#[derive(Clone)]
enum DiffRow {
    Hunk { index: usize, header: SharedString },
    Inline(Line),
    Pair(Option<Line>, Option<Line>),
}

/// 差分の 1 行と、その中で変わった部分（バイト範囲）。
#[derive(Clone)]
struct Line {
    line: DiffLine,
    changed: Range<usize>,
}

/// すべての行を同じ高さにする（uniform_list の条件）
const LINE_H: f32 = 21.0;
const NO_W: f32 = 40.0;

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
            // 左右に並べたときに隣り合う行どうしを比べて、変わった部分を求める
            let pairs = side_by_side(h).into_iter().map(|r| {
                let ranges = match (&r.left, &r.right) {
                    (Some(a), Some(b))
                        if a.kind == DiffLineKind::Removed && b.kind == DiffLineKind::Added =>
                    {
                        changed_ranges(&a.text, &b.text)
                    }
                    _ => None,
                };
                let (a, b) = ranges.unwrap_or((0..0, 0..0));
                let with =
                    |line: Option<DiffLine>, changed| line.map(|line| Line { line, changed });
                (with(r.left, a), with(r.right, b))
            });
            match layout {
                DiffLayout::SideBySide => rows.extend(pairs.map(|(l, r)| DiffRow::Pair(l, r))),
                DiffLayout::Inline => {
                    // 並びは git の出力どおり。変わった部分だけを行番号で引いて付ける
                    let mut changed = HashMap::new();
                    for l in pairs.flat_map(|(l, r)| [l, r]).flatten() {
                        changed.insert((l.line.old_no, l.line.new_no), l.changed);
                    }
                    rows.extend(h.lines.iter().map(|line| {
                        DiffRow::Inline(Line {
                            line: line.clone(),
                            changed: changed
                                .remove(&(line.old_no, line.new_no))
                                .unwrap_or_default(),
                        })
                    }));
                }
            }
        }
        rows
    }

    pub fn render_diff_view(
        &mut self,
        on_right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let setting = &cx.global::<SettingsGlobal>().0.diff;
        let layout = if on_right {
            setting.panel_layout.0
        } else {
            setting.layout
        };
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
        let (dir, file_name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let folder = match &file.old_path {
            Some(o) => format!("← {o}"),
            None => dir.to_string(),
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
            .h(px(42.))
            .pl(px(14.))
            .pr_2()
            .flex_shrink_0()
            .font(ui_font())
            .child(
                // ファイル名を先に、フォルダはうすく添える（狭いときはフォルダから切れる）
                div()
                    .id("diff-title")
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink(1.)
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(file_name.to_string()),
                    )
                    .child(
                        div()
                            .flex_shrink(20.)
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(hex(Palette::TEXT_DIM))
                            .child(folder),
                    )
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(window, cx)
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(target_label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .p(px(2.))
                    .rounded(px(6.))
                    .bg(hex(Palette::SUBTLE))
                    .border_1()
                    .border_color(hex(Palette::BORDER))
                    .child(layout_button(
                        "layout-sbs",
                        text::SIDE_BY_SIDE,
                        DiffLayout::SideBySide,
                        layout,
                        on_right,
                    ))
                    .child(layout_button(
                        "layout-inline",
                        text::INLINE,
                        DiffLayout::Inline,
                        layout,
                        on_right,
                    )),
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
                // 上下に並べるときは、長い行を横スクロールで読めるようにする
                let inline = layout == DiffLayout::Inline;
                let min_w = if inline {
                    inline_width(&rows, window)
                } else {
                    px(0.)
                };
                let scroll = self.diff_scroll.clone();
                uniform_list(
                    "diff-lines",
                    count,
                    cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                        // 区切りの行だけは、横にずらしてもボタンが見える位置に置く
                        let (view_w, shift) = {
                            let s = scroll.0.borrow();
                            (
                                s.last_item_size.map(|z| z.item.width),
                                -s.base_handle.offset().x,
                            )
                        };
                        range
                            .map(|ix| {
                                let row = render_diff_row(&rows[ix], ix, can_stage, staged, cx);
                                let hunk = matches!(rows[ix], DiffRow::Hunk { .. });
                                div()
                                    .w_full()
                                    .min_w(min_w)
                                    .when(hunk, |d| d.bg(hex(Palette::SUBTLE)))
                                    .child(match view_w {
                                        Some(w) if hunk => {
                                            div().ml(shift).w(w).child(row).into_any_element()
                                        }
                                        _ => row,
                                    })
                                    .into_any_element()
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.diff_scroll)
                .when(inline, |l| {
                    l.with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                })
                .flex_1()
                .into_any_element()
            }
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .font_family(MONO)
            .child(header)
            .child(body)
            .into_any_element()
    }
}

/// いちばん長い行が収まる幅。全部の行を測ると重いので、文字の種類ごとの数から見積もる。
fn inline_width(rows: &[DiffRow], window: &Window) -> Pixels {
    let cells = rows
        .iter()
        .map(|r| match r {
            DiffRow::Inline(l) => cell_count(&l.line.text),
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    let size = px(13.);
    let ts = window.text_system();
    let cell = ts
        .ch_advance(ts.resolve_font(&font(MONO)), size)
        .unwrap_or(size * 0.6);
    px(NO_W * 2. + 16. + 12.) + cell * cells as f32
}

/// 半角いくつ分の幅か。タブは 4、半角でない文字は 2 と数える。
fn cell_count(s: &str) -> usize {
    s.chars()
        .map(|c| match c {
            '\t' => 4,
            c if c.is_ascii() => 1,
            _ => 2,
        })
        .sum()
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

fn layout_button(
    id: &'static str,
    label: &'static str,
    this: DiffLayout,
    current: DiffLayout,
    on_right: bool,
) -> Button {
    let on = this == current;
    Button::new(id)
        .label(label)
        .xsmall()
        .ghost()
        .selected(on)
        .toggled(on)
        .when(on, |b| {
            b.bg(hex(Palette::TOGGLE_ON))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .on_click(move |_, _, cx| set_layout(this, on_right, cx))
}

/// 並べ方は、右パネルと一覧の下とで別々に覚える。
fn set_layout(layout: DiffLayout, on_right: bool, cx: &mut App) {
    let g = cx.global_mut::<SettingsGlobal>();
    if on_right {
        g.0.diff.panel_layout = PanelDiffLayout(layout);
    } else {
        g.0.diff.layout = layout;
    }
    crate::ui::save_settings(cx);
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
                .w_full()
                .h(px(LINE_H))
                .pl(px(14.))
                .pr_2()
                .gap_2()
                .bg(hex(Palette::SUBTLE))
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
            .bg(line_bg(l.line.kind))
            .child(line_no(l.line.old_no))
            .child(line_no(l.line.new_no))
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

fn half(l: Option<&Line>, left: bool) -> Div {
    let base = div().flex().flex_row().flex_1().min_w_0().h_full();
    match l {
        None => base.bg(shade(0.02)),
        Some(l) => base
            .bg(line_bg(l.line.kind))
            .child(line_no(if left { l.line.old_no } else { l.line.new_no }))
            .child(line_text(l)),
    }
}

fn line_bg(kind: DiffLineKind) -> Hsla {
    match kind {
        DiffLineKind::Added => hex(Palette::ADDED_BG),
        DiffLineKind::Removed => hex(Palette::REMOVED_BG),
        _ => transparent_black(),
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

fn line_text(l: &Line) -> Div {
    let (sign, color, word) = match l.line.kind {
        DiffLineKind::Added => ("+", Palette::ADDED, Palette::ADDED_WORD),
        DiffLineKind::Removed => ("-", Palette::REMOVED, Palette::REMOVED_WORD),
        DiffLineKind::NoNewline => ("", Palette::TEXT_FAINT, Palette::BG),
        DiffLineKind::Context => (" ", Palette::TEXT_DIM, Palette::BG),
    };
    // タブを空白に広げた分だけ、変わった部分の位置もずらす
    let widen = |at: usize| at + l.line.text[..at].matches('\t').count() * 3;
    let changed = widen(l.changed.start)..widen(l.changed.end);
    let text = StyledText::new(l.line.text.replace('\t', "    "));
    let text = if changed.is_empty() {
        text
    } else {
        text.with_highlights([(
            changed,
            HighlightStyle {
                background_color: Some(hex(word)),
                ..Default::default()
            },
        )])
    };
    div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(13.))
        .line_height(px(LINE_H))
        .child(
            div()
                .w(px(16.))
                .flex_shrink_0()
                .text_color(hex(color))
                .child(sign),
        )
        .child(
            div()
                .text_color(hex(if l.line.kind == DiffLineKind::NoNewline {
                    Palette::TEXT_FAINT
                } else {
                    Palette::TEXT
                }))
                .child(text),
        )
}
