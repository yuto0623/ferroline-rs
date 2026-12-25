//! 差分ビュー（仕様書 4 章・5.3）。「左右に並べる」と「1 列にまとめる」を切り替えられる。

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::diff::{DiffLine, DiffLineKind, FileDiff, Locked, changed_ranges, side_by_side};
use crate::git::ops::DiffTarget;
use crate::git::parse::short;
use crate::git::stage::{Picked, is_change};
use crate::settings::{DiffLayout, PanelDiffLayout};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::repo_view::{OpenFile, RepoView};
use crate::ui::theme::{Palette, hex, hexa, shade, ui_font};

/// 表示する 1 行。行は、差分の中の hunk と行の番号で指す。
#[derive(Clone, Copy)]
enum DiffRow {
    Hunk(usize),
    Inline(usize, usize),
    Pair(usize, Option<usize>, Option<usize>),
}

/// 差分を、並べ方に合わせて画面の行に直したもの。
pub(super) struct DiffRows {
    diff: Rc<FileDiff>,
    layout: DiffLayout,
    rows: Vec<DiffRow>,
    /// 書き換えた行の、変わった部分（バイト範囲）
    changed: HashMap<(usize, usize), Range<usize>>,
    /// いちばん長い行の、半角で数えた幅
    cells: usize,
}

impl DiffRows {
    fn new(diff: Rc<FileDiff>, layout: DiffLayout) -> DiffRows {
        let mut rows = Vec::new();
        let mut changed = HashMap::new();
        let mut cells = 0;
        for (h, hunk) in diff.hunks.iter().enumerate() {
            rows.push(DiffRow::Hunk(h));
            // 左右に並べたときに隣り合う行どうしを比べて、変わった部分を求める
            let pairs = side_by_side(hunk);
            for (l, r) in pairs.iter().filter_map(|p| Some((p.left?, p.right?))) {
                let (a, b) = (&hunk.lines[l], &hunk.lines[r]);
                if a.kind == DiffLineKind::Removed
                    && b.kind == DiffLineKind::Added
                    && let Some((x, y)) = changed_ranges(&a.text, &b.text)
                {
                    changed.insert((h, l), x);
                    changed.insert((h, r), y);
                }
            }
            match layout {
                DiffLayout::SideBySide => {
                    rows.extend(pairs.iter().map(|p| DiffRow::Pair(h, p.left, p.right)))
                }
                DiffLayout::Inline => {
                    rows.extend((0..hunk.lines.len()).map(|i| DiffRow::Inline(h, i)));
                    let widths = hunk.lines.iter().map(|l| cell_count(&l.text));
                    cells = widths.max().unwrap_or(0).max(cells);
                }
            }
        }
        DiffRows {
            diff,
            layout,
            rows,
            changed,
            cells,
        }
    }

    fn line(&self, hunk: usize, at: usize) -> Line<'_> {
        Line {
            line: &self.diff.hunks[hunk].lines[at],
            changed: self.changed.get(&(hunk, at)).cloned().unwrap_or(0..0),
            at: (hunk, at),
        }
    }
}

/// 差分の 1 行と、その中で変わった部分（バイト範囲）。
struct Line<'a> {
    line: &'a DiffLine,
    changed: Range<usize>,
    at: (usize, usize),
}

/// ステージするために選んでいる行。
#[derive(Debug, Default)]
pub(super) struct LinePicks {
    pub(super) lines: Picked,
    /// Shift で範囲を選ぶときの、もう一方の端
    anchor: Option<(usize, usize)>,
    /// 差分が変わって、選んでいた行が分からなくなった
    pub(super) lost: bool,
}

impl LinePicks {
    pub(super) fn none(lost: bool) -> LinePicks {
        LinePicks {
            lost,
            ..Default::default()
        }
    }
}

/// すべての行を同じ高さにする（uniform_list の条件）
pub(super) const LINE_H: f32 = 21.0;
pub(super) const NO_W: f32 = 40.0;
/// 行を選ぶ □ の列
const PICK_W: f32 = 28.0;

/// 行を選べる差分のときの、描くのに要るもの。
#[derive(Clone, Copy)]
struct Staging {
    staged: bool,
    /// 選んでいる行の数
    picked: usize,
}

impl RepoView {
    fn rows_for(&mut self, layout: DiffLayout) -> Option<Rc<DiffRows>> {
        let diff = self.diff.as_ref()?;
        let made = self.diff_rows.as_ref();
        if !made.is_some_and(|r| Rc::ptr_eq(&r.diff, diff) && r.layout == layout) {
            self.diff_rows = Some(Rc::new(DiffRows::new(diff.clone(), layout)));
        }
        self.diff_rows.clone()
    }

    /// 差分が変わる。選んでいた行は、同じ番号でも別の行かもしれないので外す。
    pub(super) fn lose_picks(&mut self) {
        let lost = !self.line_picks.lines.is_empty() || self.line_picks.lost;
        self.line_picks = LinePicks::none(lost);
    }

    pub(super) fn clear_line_picks(&mut self, cx: &mut Context<Self>) {
        self.line_picks = LinePicks::default();
        cx.notify();
    }

    /// 行の □ を押した。`range` なら、前に押した行からここまでを選ぶ。
    pub(super) fn pick_line(&mut self, at: (usize, usize), range: bool, cx: &mut Context<Self>) {
        let Some(diff) = &self.diff else { return };
        let picks = &mut self.line_picks;
        picks.lost = false;
        match picks.anchor.filter(|_| range) {
            Some(from) => {
                let (from, to) = (from.min(at), from.max(at));
                for (h, hunk) in diff.hunks.iter().enumerate().take(to.0 + 1).skip(from.0) {
                    let lines = hunk.lines.iter().enumerate();
                    let changed = lines
                        .filter(|(_, l)| is_change(l.kind))
                        .map(|(i, _)| (h, i));
                    picks
                        .lines
                        .extend(changed.filter(|at| (from..=to).contains(at)));
                }
            }
            None => {
                if !picks.lines.remove(&at) {
                    picks.lines.insert(at);
                }
                picks.anchor = Some(at);
            }
        }
        cx.notify();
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
        if let Some(blame) = self.render_blame(window, cx) {
            return blame;
        }
        if let Some(pictures) = self.render_pictures(&file, cx) {
            return pictures;
        }
        let can_stage = matches!(
            file.target,
            DiffTarget::Unstaged | DiffTarget::Staged | DiffTarget::Untracked
        );
        let locked = self.diff.as_ref().and_then(|d| d.locked);
        let staging = (can_stage && locked.is_none()).then(|| Staging {
            staged: file.target == DiffTarget::Staged,
            picked: self.line_picks.lines.len(),
        });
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
            .child(title_of_file(&file))
            .child(version_of(&file.target))
            .child(
                segments()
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
            .when(self.pictures.is_some(), |d| {
                d.child(
                    icon_button("as-image", IconName::Image, text::PICTURE_AS_IMAGE)
                        .on_click(cx.listener(|this, _, _, cx| this.pictures_as_text(false, cx))),
                )
            })
            .child(
                icon_button("open-blame", IconName::User, text::SHOW_BLAME)
                    .on_click(cx.listener(|this, _, _, cx| this.show_blame(cx))),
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
                let Some(rows) = self.rows_for(layout) else {
                    return div().into_any_element();
                };
                let count = rows.rows.len();
                // 上下に並べるときは、長い行を横スクロールで読めるようにする
                let inline = layout == DiffLayout::Inline;
                let min_w = if inline {
                    inline_width(rows.cells, staging.is_some(), window)
                } else {
                    px(0.)
                };
                let scroll = self.diff_scroll.clone();
                uniform_list(
                    "diff-lines",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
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
                                let picks = &this.line_picks.lines;
                                let row = render_diff_row(&rows, ix, staging, picks, cx);
                                let hunk = matches!(rows.rows[ix], DiffRow::Hunk(_));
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
            .children(self.render_pick_bar(staging, locked, cx))
            .into_any_element()
    }

    /// 差分の下の 1 行。行の選び方か、選んでいる数を出す。
    fn render_pick_bar(
        &self,
        staging: Option<Staging>,
        locked: Option<Locked>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(28.))
            .flex_shrink_0()
            .px(px(14.))
            .font(ui_font())
            .text_xs()
            .text_color(hex(Palette::TEXT_FAINT));
        let line = |s: &str| div().flex_1().min_w_0().truncate().child(s.to_string());
        if self.diff.as_ref().is_none_or(|d| d.hunks.is_empty()) {
            return None;
        }
        if let Some(why) = locked {
            return Some(bar.child(line(text::lines_locked(why))));
        }
        let Staging { staged, picked } = staging?;
        if picked == 0 {
            return Some(if self.line_picks.lost {
                bar.text_color(hex(Palette::WARNING))
                    .child(line(text::PICKS_LOST))
            } else {
                bar.child(line(text::PICK_LINES_HINT))
            });
        }
        // 長い差分では見出しのボタンが見えなくなるので、ここにも置く
        Some(
            bar.child(line(&text::picked_lines(picked)))
                .child(
                    Button::new("clear-picks")
                        .label(text::CLEAR_PICKS)
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.clear_line_picks(cx))),
                )
                .child(
                    Button::new("stage-picks")
                        .label(text::stage_picked(picked, staged))
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| this.stage_picked(window, cx))),
                ),
        )
    }
}

/// いちばん長い行が収まる幅。全部の行を測ると重いので、文字の種類ごとの数から見積もる。
pub(super) fn inline_width(cells: usize, picks: bool, window: &Window) -> Pixels {
    let size = px(13.);
    let ts = window.text_system();
    let cell = ts
        .ch_advance(ts.resolve_font(&font(MONO)), size)
        .unwrap_or(size * 0.6);
    let picks = if picks { PICK_W } else { 0. };
    px(NO_W * 2. + 16. + 12. + picks) + cell * cells as f32
}

/// 半角いくつ分の幅か。タブは 4、半角でない文字は 2 と数える。
pub(super) fn cell_count(s: &str) -> usize {
    s.chars()
        .map(|c| match c {
            '\t' => 4,
            c if c.is_ascii() => 1,
            _ => 2,
        })
        .sum()
}

/// 開いているファイルの、見出しの名前。
pub(super) fn title_of_file(file: &OpenFile) -> Stateful<Div> {
    let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    match &file.old_path {
        Some(o) => title_of(name, &format!("← {o}"), format!("{o} → {}", file.path)),
        None => title_of(name, dir, file.path.clone()),
    }
}

/// 見出しに出す、どの版の差分か。
pub(super) fn version_of(target: &DiffTarget) -> Div {
    let label = match target {
        DiffTarget::Staged => text::STAGED.to_string(),
        DiffTarget::Unstaged | DiffTarget::Untracked => text::UNSTAGED.to_string(),
        DiffTarget::Conflict => text::CONFLICTS.to_string(),
        DiffTarget::Commit { hash, .. } => short(hash).to_string(),
        DiffTarget::Range { from, to } => format!("{} … {}", short(from), short(to)),
    };
    div()
        .flex_shrink_0()
        .text_xs()
        .text_color(hex(Palette::TEXT_DIM))
        .child(label)
}

/// 見出しの、見せ方を切り替えるボタンの枠。
pub(super) fn segments() -> Div {
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .p(px(2.))
        .rounded(px(6.))
        .bg(hex(Palette::SUBTLE))
        .border_1()
        .border_color(hex(Palette::BORDER))
}

/// 枠の中の 1 つ。`on` は選んでいる側。
pub(super) fn segment(id: &'static str, label: &'static str, on: bool) -> Button {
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
}

/// 見出しのファイル名。フォルダはうすく添える（狭いときはフォルダから切れる）。
pub(super) fn title_of(name: &str, folder: &str, full: String) -> Stateful<Div> {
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
                .child(name.to_string()),
        )
        .child(
            div()
                .flex_shrink(20.)
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(hex(Palette::TEXT_DIM))
                .child(folder.to_string()),
        )
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
        })
}

pub(super) fn message(s: &'static str) -> AnyElement {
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
    segment(id, label, this == current).on_click(move |_, _, cx| set_layout(this, on_right, cx))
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
    rows: &DiffRows,
    ix: usize,
    staging: Option<Staging>,
    picks: &Picked,
    cx: &mut Context<RepoView>,
) -> AnyElement {
    match rows.rows[ix] {
        DiffRow::Hunk(index) => {
            // 選んだ行のある見出しでは、選んだ行（ほかの部分の分も含む）をまとめて扱う
            let here = (index, 0)..(index + 1, 0);
            let picked = picks.range(here).next().is_some();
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
                        .font_family(MONO)
                        .child(rows.diff.hunks[index].header.clone()),
                )
                .when_some(staging, |d, s| {
                    let label = if picked {
                        text::stage_picked(s.picked, s.staged).into()
                    } else if s.staged {
                        SharedString::from(text::UNSTAGE_HUNK)
                    } else {
                        text::STAGE_HUNK.into()
                    };
                    d.font(ui_font()).child(
                        Button::new(("hunk", ix))
                            .label(label)
                            .xsmall()
                            .ghost()
                            .when(picked, |b| {
                                b.font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hex(Palette::ACCENT))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if picked {
                                    this.stage_picked(window, cx)
                                } else {
                                    this.stage_hunk(index, window, cx)
                                }
                            })),
                    )
                })
                .into_any_element()
        }
        DiffRow::Inline(h, i) => {
            let l = rows.line(h, i);
            let picked = picks.contains(&l.at);
            div()
                .relative()
                .flex()
                .flex_row()
                .h(px(LINE_H))
                .w_full()
                .bg(line_bg(l.line.kind))
                .when(picked, |d| d.child(picked_mark()))
                .when(staging.is_some(), |d| d.child(pick_box(&l, picked, cx)))
                .child(line_no(l.line.old_no))
                .child(line_no(l.line.new_no))
                .child(line_text(&l))
                .into_any_element()
        }
        DiffRow::Pair(h, left, right) => {
            let half = |i: Option<usize>, left: bool, cx: &mut Context<RepoView>| {
                half(
                    i.map(|i| rows.line(h, i)),
                    left,
                    staging.is_some(),
                    picks,
                    cx,
                )
            };
            div()
                .flex()
                .flex_row()
                .h(px(LINE_H))
                .w_full()
                .child(half(left, true, cx))
                .child(div().w(px(1.)).h_full().bg(hex(Palette::BORDER)))
                .child(half(right, false, cx))
                .into_any_element()
        }
    }
}

fn half(
    l: Option<Line<'_>>,
    left: bool,
    can_pick: bool,
    picks: &Picked,
    cx: &mut Context<RepoView>,
) -> Div {
    let base = div()
        .relative()
        .flex()
        .flex_row()
        .flex_1()
        .min_w_0()
        .h_full();
    let Some(l) = l else {
        return base.bg(shade(0.02));
    };
    let picked = picks.contains(&l.at);
    base.bg(line_bg(l.line.kind))
        .when(picked, |d| d.child(picked_mark()))
        .when(can_pick, |d| d.child(pick_box(&l, picked, cx)))
        .child(line_no(if left { l.line.old_no } else { l.line.new_no }))
        .child(line_text(&l))
}

/// 選んだ行に重ねる色と、左端の線。
fn picked_mark() -> Div {
    div()
        .absolute()
        .inset_0()
        .bg(hexa(Palette::ACCENT, 0.13))
        .border_l_3()
        .border_color(hex(Palette::ACCENT))
}

/// 行を選ぶ □。小さいので、列のどこを押してもよいことにする。
fn pick_box(l: &Line<'_>, picked: bool, cx: &mut Context<RepoView>) -> AnyElement {
    let column = div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(PICK_W))
        .h_full()
        .flex_shrink_0();
    if !is_change(l.line.kind) {
        return column.into_any_element();
    }
    let at = l.at;
    column
        .id(SharedString::from(format!("pick-{}-{}", at.0, at.1)))
        .group("pick")
        .cursor_pointer()
        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
            this.pick_line(at, ev.modifiers().shift, cx)
        }))
        .child(
            div()
                .size(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .border_1()
                .map(|d| {
                    if picked {
                        d.bg(hex(Palette::ACCENT))
                            .border_color(hex(Palette::ACCENT))
                            .text_color(hex(Palette::ON_ACCENT))
                            .child(Icon::new(IconName::Check).size(px(11.)))
                    } else {
                        d.bg(hex(Palette::BG))
                            .border_color(hex(Palette::INPUT_BORDER))
                            .group_hover("pick", |s| s.border_color(hex(Palette::ACCENT)))
                    }
                }),
        )
        .into_any_element()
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

fn line_text(l: &Line<'_>) -> Div {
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
