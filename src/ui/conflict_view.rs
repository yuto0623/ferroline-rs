//! コンフリクトの解決画面（仕様書 5.5）。差分ビューと同じ場所に出す。
//!
//! コンフリクトごとに「自分」と「相手」を左右に並べ、どちらを使うか（両方も可）を選ぶ。
//! すべて選んだら、選んだとおりにファイルを書き直して解決済みにする。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::conflict::{ConflictFile, Segment};
use crate::git::{ConflictKind, Pick, Side};
use crate::text;
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::repo_view::{ConflictState, RepoView};
use crate::ui::theme::{Palette, hex, hexa, shade, ui_font};

/// すべての行を同じ高さにする（uniform_list の条件）
const LINE_H: f32 = 22.0;
const NO_W: f32 = 44.0;
/// コンフリクトの前後に残す共通の行の数
const CONTEXT: usize = 3;

/// 表示する 1 行。
#[derive(Clone)]
enum Row {
    /// 左右の見出し
    Columns { ours: String, theirs: String },
    /// コンフリクトしていない行
    Common { no: usize, text: SharedString },
    /// 畳んだ共通の行
    Fold { count: usize },
    /// コンフリクトの見出しと選ぶボタン
    Head {
        index: usize,
        total: usize,
        pick: Option<Pick>,
    },
    /// コンフリクトの中の 1 行（左が自分、右が相手）
    Pair {
        pick: Option<Pick>,
        left: Option<(usize, SharedString)>,
        right: Option<(usize, SharedString)>,
    },
}

fn clean(line: &str) -> SharedString {
    line.trim_end_matches(['\n', '\r'])
        .replace('\t', "    ")
        .into()
}

/// 行の並びを作る。共通の部分はコンフリクトの前後 `CONTEXT` 行だけ出し、残りは畳む。
fn build_rows(file: &ConflictFile, picks: &[Option<Pick>]) -> Vec<Row> {
    let mut rows = Vec::new();
    let total = file.conflict_count();
    if let Some(b) = file.blocks().next() {
        rows.push(Row::Columns {
            ours: b.ours_label.clone(),
            theirs: b.theirs_label.clone(),
        });
    }
    let last = file.segments.len().saturating_sub(1);
    let mut index = 0;
    for (si, seg) in file.segments.iter().enumerate() {
        match seg {
            Segment::Common { lines, first_line } => {
                let n = lines.len();
                // 前にコンフリクトがあれば頭を、後ろにあれば尻を見せる
                let head = if si > 0 { CONTEXT.min(n) } else { 0 };
                let tail = if si < last { CONTEXT.min(n - head) } else { 0 };
                let hidden = n - head - tail;
                let common = |i: usize| Row::Common {
                    no: first_line + i + 1,
                    text: clean(&lines[i]),
                };
                if hidden <= 1 {
                    rows.extend((0..n).map(common));
                } else {
                    rows.extend((0..head).map(common));
                    rows.push(Row::Fold { count: hidden });
                    rows.extend((n - tail..n).map(common));
                }
            }
            Segment::Conflict(b) => {
                let pick = picks.get(index).copied().flatten();
                rows.push(Row::Head { index, total, pick });
                let (o0, t0) = (b.ours_first_line(), b.theirs_first_line());
                for i in 0..b.ours.len().max(b.theirs.len()) {
                    rows.push(Row::Pair {
                        pick,
                        left: b.ours.get(i).map(|l| (o0 + i + 1, clean(l))),
                        right: b.theirs.get(i).map(|l| (t0 + i + 1, clean(l))),
                    });
                }
                index += 1;
            }
        }
    }
    rows
}

/// その側が選んだ結果に入るか。None は未選択。
fn side_used(pick: Option<Pick>, ours: bool) -> Option<bool> {
    pick.map(|p| match p {
        Pick::Ours => ours,
        Pick::Theirs => !ours,
        Pick::OursThenTheirs | Pick::TheirsThenOurs => true,
    })
}

impl RepoView {
    pub fn render_conflict_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(c) = self.conflict.clone() else {
            return div().into_any_element();
        };
        let idle = self.busy.is_none();
        let text_mode = !c.binary
            && c.kind.is_none_or(ConflictKind::has_both_sides)
            && c.file.as_ref().is_some_and(|f| f.conflict_count() > 0);

        let path = c.path.clone();
        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(42.))
            .pl(px(14.))
            .pr_2()
            .flex_shrink_0()
            .border_b_1()
            .border_color(hex(Palette::BORDER))
            .font(ui_font())
            .child(
                div()
                    .text_color(hex(Palette::WARNING))
                    .child(IconName::TriangleAlert),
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
                    .child(path.clone()),
            );
        if text_mode {
            header = header
                .child(
                    div()
                        .text_xs()
                        .text_color(hex(if c.all_picked() {
                            Palette::ADDED
                        } else {
                            Palette::TEXT_DIM
                        }))
                        .child(text::conflicts_picked(c.picked(), c.picks.len())),
                )
                .child(
                    Button::new("all-ours")
                        .label(text::ALL_OURS)
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.set_all_picks(Pick::Ours, cx))),
                )
                .child(
                    Button::new("all-theirs")
                        .label(text::ALL_THEIRS)
                        .xsmall()
                        .ghost()
                        .on_click(
                            cx.listener(|this, _, _, cx| this.set_all_picks(Pick::Theirs, cx)),
                        ),
                );
        }
        let p_edit = path.clone();
        header = header
            .child(
                icon_button("reload-conflict", IconName::RotateCw, text::RELOAD_FILE)
                    .on_click(cx.listener(|this, _, _, cx| this.reload_conflict(cx))),
            )
            .child(
                icon_button("open-editor", IconName::ExternalLink, text::OPEN_IN_EDITOR).on_click(
                    cx.listener(move |this, _, _, cx| this.open_in_editor(p_edit.clone(), cx)),
                ),
            )
            .when(text_mode, |h| {
                h.child(
                    Button::new("save-conflict")
                        .label(text::SAVE_AND_RESOLVE)
                        .xsmall()
                        .primary()
                        .disabled(!c.all_picked() || !idle)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.save_conflict(window, cx)),
                        ),
                )
            })
            .child(
                icon_button("close-conflict", IconName::X, text::CLOSE)
                    .on_click(cx.listener(|this, _, _, cx| this.close_diff(cx))),
            );

        let body = match &c.file {
            None => message_body(text::LOADING),
            Some(_) if !text_mode => self.render_side_choice(&c, idle, cx),
            Some(file) => {
                let rows = build_rows(file, &c.picks);
                let count = rows.len();
                uniform_list(
                    "conflict-lines",
                    count,
                    cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                        range
                            .map(|ix| render_row(&rows[ix], cx))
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
            .font_family(MONO)
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// 行ごとに選べないとき（片方で削除・バイナリ・印が残っていない）の画面。
    fn render_side_choice(
        &self,
        c: &ConflictState,
        idle: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (desc, ours_note, theirs_note) = match c.kind {
            Some(ConflictKind::DeletedByUs) => (
                text::CONFLICT_DELETED_BY_US,
                text::DELETE_FILE,
                text::KEEP_FILE,
            ),
            Some(ConflictKind::DeletedByThem) => (
                text::CONFLICT_DELETED_BY_THEM,
                text::KEEP_FILE,
                text::DELETE_FILE,
            ),
            Some(ConflictKind::BothDeleted) => (
                text::CONFLICT_BOTH_DELETED,
                text::DELETE_FILE,
                text::DELETE_FILE,
            ),
            Some(ConflictKind::AddedByUs) => (
                text::CONFLICT_ADDED_BY_US,
                text::KEEP_FILE,
                text::DELETE_FILE,
            ),
            Some(ConflictKind::AddedByThem) => (
                text::CONFLICT_ADDED_BY_THEM,
                text::DELETE_FILE,
                text::KEEP_FILE,
            ),
            _ if c.binary => (text::BINARY_CONFLICT, "", ""),
            _ => (text::NO_MARKERS_LEFT, "", ""),
        };
        let (p1, p2, p3) = (c.path.clone(), c.path.clone(), c.path.clone());
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .child(
                div()
                    .text_sm()
                    .text_color(hex(Palette::TEXT))
                    .whitespace_normal()
                    .child(desc),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .child(
                        Button::new("side-ours")
                            .label(format!("{}{ours_note}", text::USE_OURS))
                            .small()
                            .disabled(!idle)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_resolve_with_side(p1.clone(), Side::Ours, window, cx)
                            })),
                    )
                    .child(
                        Button::new("side-theirs")
                            .label(format!("{}{theirs_note}", text::USE_THEIRS))
                            .small()
                            .disabled(!idle)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_resolve_with_side(p2.clone(), Side::Theirs, window, cx)
                            })),
                    )
                    .child(
                        Button::new("side-resolved")
                            .label(text::MARK_RESOLVED)
                            .small()
                            .primary()
                            .disabled(!idle)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_mark_resolved(p3.clone(), window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn message_body(s: &'static str) -> AnyElement {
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

fn render_row(row: &Row, cx: &mut Context<RepoView>) -> AnyElement {
    let base = div()
        .flex()
        .flex_row()
        .items_center()
        .h(px(LINE_H))
        .w_full();
    match row {
        Row::Columns { ours, theirs } => base
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(hex(Palette::TEXT_DIM))
            .bg(hex(Palette::SUBTLE))
            .child(column_title(text::OURS, ours))
            .child(div().w(px(1.)).h_full().bg(hex(Palette::BORDER)))
            .child(column_title(text::THEIRS, theirs))
            .into_any_element(),
        Row::Common { no, text } => base
            .child(line_no(Some(*no)))
            .child(line_text(text.clone(), hex(Palette::TEXT_DIM), false))
            .into_any_element(),
        Row::Fold { count } => base
            .pl(px(NO_W))
            .text_xs()
            .text_color(hex(Palette::TEXT_FAINT))
            .bg(shade(0.02))
            .child(text::fold_lines(*count))
            .into_any_element(),
        Row::Head { index, total, pick } => {
            let i = *index;
            let pick = *pick;
            let status = match pick {
                None => text::NOT_PICKED,
                Some(Pick::Ours) => text::PICK_OURS,
                Some(Pick::Theirs) => text::PICK_THEIRS,
                Some(Pick::OursThenTheirs) => text::PICK_OURS_THEN_THEIRS,
                Some(Pick::TheirsThenOurs) => text::PICK_THEIRS_THEN_OURS,
            };
            let button = |id: &'static str, label: &'static str, p: Pick| {
                Button::new((id, i))
                    .label(label)
                    .xsmall()
                    .ghost()
                    .selected(pick == Some(p))
                    .toggled(pick == Some(p))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_pick(i, p, cx)))
            };
            base.px_2()
                .gap_2()
                .bg(if pick.is_none() {
                    hexa(Palette::WARNING, 0.14)
                } else {
                    hexa(Palette::ACCENT, 0.10)
                })
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hex(Palette::TEXT))
                        .child(text::conflict_title(i + 1, *total)),
                )
                .child(
                    div()
                        .flex_1()
                        .text_color(hex(if pick.is_none() {
                            Palette::WARNING
                        } else {
                            Palette::ADDED
                        }))
                        .child(status),
                )
                .child(button("pick-ours", text::PICK_OURS, Pick::Ours))
                .child(button("pick-theirs", text::PICK_THEIRS, Pick::Theirs))
                .child(button(
                    "pick-ours-theirs",
                    text::PICK_OURS_THEN_THEIRS,
                    Pick::OursThenTheirs,
                ))
                .child(button(
                    "pick-theirs-ours",
                    text::PICK_THEIRS_THEN_OURS,
                    Pick::TheirsThenOurs,
                ))
                .into_any_element()
        }
        Row::Pair { pick, left, right } => base
            .child(half(left.as_ref(), side_used(*pick, true)))
            .child(div().w(px(1.)).h_full().bg(hex(Palette::BORDER)))
            .child(half(right.as_ref(), side_used(*pick, false)))
            .into_any_element(),
    }
}

fn column_title(side: &'static str, label: &str) -> Div {
    let mut d = div().flex_1().min_w_0().pl(px(NO_W)).child(side);
    if !label.is_empty() {
        d = d.child(
            div()
                .ml_2()
                .font_weight(FontWeight::NORMAL)
                .text_color(hex(Palette::TEXT_FAINT))
                .child(label.to_string()),
        );
    }
    d.flex().flex_row().items_center()
}

/// 左右の片側。`used` は選んだ結果に入るか（None は未選択）。
fn half(line: Option<&(usize, SharedString)>, used: Option<bool>) -> Div {
    let base = div().flex().flex_row().flex_1().min_w_0().h_full();
    let Some((no, text)) = line else {
        return base.bg(shade(0.02));
    };
    let (background, color, strike) = match used {
        None => (hexa(Palette::WARNING, 0.06), hex(Palette::TEXT), false),
        Some(true) => (hex(Palette::ADDED_BG), hex(Palette::TEXT), false),
        Some(false) => (transparent_black(), hex(Palette::TEXT_FAINT), true),
    };
    base.bg(background)
        .child(line_no(Some(*no)))
        .child(line_text(text.clone(), color, strike))
}

fn line_no(n: Option<usize>) -> Div {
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

fn line_text(text: SharedString, color: Hsla, strike: bool) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_sm()
        .line_height(px(LINE_H))
        .text_color(color)
        .when(strike, |d| d.line_through())
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::{Row, build_rows};
    use crate::git::Pick;
    use crate::git::conflict::parse_conflicts;

    #[test]
    fn folds_long_common_parts() {
        let mut t = String::new();
        for i in 0..20 {
            t.push_str(&format!("l{i}\n"));
        }
        t.push_str("<<<<<<< HEAD\na\nb\n=======\nc\n>>>>>>> x\n");
        for i in 0..20 {
            t.push_str(&format!("m{i}\n"));
        }
        let f = parse_conflicts(&t);
        let rows = build_rows(&f, &[Some(Pick::Ours)]);
        let kinds: Vec<&str> = rows
            .iter()
            .map(|r| match r {
                Row::Columns { .. } => "cols",
                Row::Common { .. } => "c",
                Row::Fold { .. } => "fold",
                Row::Head { .. } => "head",
                Row::Pair { .. } => "pair",
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                "cols", "fold", "c", "c", "c", "head", "pair", "pair", "c", "c", "c", "fold"
            ]
        );
        // 行番号はファイルの中の位置（1 始まり）
        match &rows[2] {
            Row::Common { no, .. } => assert_eq!(*no, 18),
            _ => panic!(),
        }
        match &rows[7] {
            Row::Pair { left, right, .. } => {
                assert_eq!(left.as_ref().map(|l| l.0), Some(23));
                assert!(right.is_none());
            }
            _ => panic!(),
        }
    }
}
