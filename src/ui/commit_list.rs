//! コミット一覧とグラフの描画（仕様書 4.1・5.2・7 章）。
//!
//! 1 行は「ラベル列 | グラフ | メッセージ | 作者 | 日時 | ハッシュ」。
//! グラフは行ごとに canvas で線を描き、コミットの丸は div を重ねて描く。

use std::ops::Range;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::{RefKind, RefLabel};
use crate::graph::Row as GraphRow;
use crate::search::{find_ranges, fold};
use crate::settings::{Boundary, Column, ColumnWidths, DateFormat, ShownColumns};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::menus;
use crate::ui::repo_view::{DisplayRow, RepoView, Resizing, Selection};
use crate::ui::theme::{JP_FONT, Palette, hex, hexa, lane_color, lane_color_alpha, shade};

pub const LANE_W: f32 = 24.0;
pub const GRAPH_PAD: f32 = 8.0;
pub const MAX_LANES_SHOWN: usize = 14;

const LABEL_FONT_SIZE: f32 = 0.75;
const LABEL_GAP: f32 = 0.25;
const LABEL_PADDING: f32 = 6.0;
const LABEL_CONNECTOR: f32 = 6.0;

/// ドラッグ中のブランチ（ラベルのドラッグ＆ドロップでマージ／リベース）。
#[derive(Clone)]
pub struct DraggedBranch {
    pub name: String,
    pub color: usize,
}

pub struct DragPreview {
    name: SharedString,
    color: usize,
}

impl DragPreview {
    pub fn new(name: String, color: usize) -> DragPreview {
        DragPreview {
            name: name.into(),
            color,
        }
    }
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        pill_base(self.color, true)
            .child(IconName::GitBranch)
            .child(self.name.clone())
    }
}

fn pill_base(color: usize, strong: bool) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(rems(LABEL_GAP))
        .flex_shrink_0()
        .h(px(19.))
        .px(px(LABEL_PADDING))
        .rounded(px(5.))
        .bg(lane_color_alpha(color, if strong { 0.45 } else { 0.22 }))
        .border_1()
        .border_color(lane_color(color))
        .text_size(rems(LABEL_FONT_SIZE))
        .text_color(hex(Palette::TEXT))
        .whitespace_nowrap()
        .overflow_hidden()
}

pub fn lane_x(lane: usize) -> f32 {
    GRAPH_PAD + lane as f32 * LANE_W + LANE_W / 2.0
}

impl RepoView {
    pub fn graph_width(&self) -> f32 {
        // 見出しが折り返さないよう、レーン 2 本分は確保する
        let lanes = self.graph.max_width.clamp(2, MAX_LANES_SHOWN);
        GRAPH_PAD * 2.0 + lanes as f32 * LANE_W
    }

    pub fn render_commit_list(
        &mut self,
        list_w: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(list) = self.render_tidy_list(list_w, cx) {
            return list.into_any_element();
        }
        let row_h = self.settings(cx).graph.row_height.clamp(20.0, 60.0);
        let (dim, dimming) = dim_amount(self.dimmed_at, cx.reduce_motion());
        if dimming {
            window.request_animation_frame();
        }
        let marks = Marks {
            query: fold(self.search.trim()),
            dim,
        };
        let count = self.rows.len();
        let graph_w = self.graph_width();
        let saved = self.settings(cx).commit_list.columns;
        let setting = self.settings(cx).commit_list.shown;
        let shown = setting.fitted(list_w, graph_w);
        let cols = saved.fitted(&shown, list_w, graph_w);
        let spare = cols.spare(&shown, list_w, graph_w);
        let header = |this: &Self, col: Column, label, cx: &mut Context<Self>| {
            let boundary = match col {
                Column::Labels => Boundary::Grow(Column::Labels),
                _ => shown.left_boundary(col),
            };
            let resizing = move |start_x| Resizing::Column {
                boundary,
                start_x,
                start: cols,
                saved,
                spare,
            };
            this.header_cell(col, label, cols.get(col), boundary, resizing, cx)
        };
        let view = cx.entity().downgrade();

        let header = div()
            .id("commit-list-header")
            .flex()
            .flex_row()
            .items_center()
            .h(px(32.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(hex(Palette::BORDER))
            .text_xs()
            .text_color(hex(Palette::TEXT_DIM))
            .when(shown.labels, |d| {
                d.child(header(self, Column::Labels, text::COL_LABELS, cx))
            })
            .when(shown.graph, |d| {
                d.child(div().w(px(graph_w)).px_2().child(text::COL_GRAPH))
            })
            .child(div().flex_1().min_w_0().px_2().child(text::COL_MESSAGE))
            .when(shown.author, |d| {
                d.child(header(self, Column::Author, text::COL_AUTHOR, cx))
            })
            .when(shown.date, |d| {
                d.child(header(self, Column::Date, text::COL_DATE, cx))
            })
            .when(shown.hash, |d| {
                d.child(header(self, Column::Hash, text::COL_HASH, cx))
            })
            // 見出しを右クリックすると、出す列を切り替えるメニューを出す
            .context_menu(move |menu, _w, _cx| menus::column_menu(menu, &view, setting));

        let band = self
            .render_undo_band(cx)
            .or_else(|| self.render_tidy_band(cx))
            .or_else(|| self.render_filter_band(cx));
        let body = if count == 0 {
            let msg = if self.loaded_once {
                let empty = if self.filter.is_active() && !self.refs.labels.is_empty() {
                    text::ALL_BRANCHES_HIDDEN
                } else {
                    text::NO_COMMITS
                };
                self.load_error.clone().unwrap_or_else(|| empty.to_string())
            } else {
                text::LOADING.to_string()
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(hex(Palette::TEXT_DIM))
                .child(msg)
                .into_any_element()
        } else {
            uniform_list(
                "commit-list",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    let end = range.end;
                    let items: Vec<AnyElement> = range
                        .map(|ix| {
                            this.render_row(ix, row_h, graph_w, shown, cols, &marks, window, cx)
                        })
                        .collect();
                    if this.has_more {
                        cx.defer_in(window, move |this, _w, cx| this.maybe_load_more(end, cx));
                    }
                    items
                }),
            )
            .track_scroll(&self.list_scroll)
            .flex_1()
            .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .children(self.render_bisect_band(cx))
            .children(band)
            .child(header)
            .child(body)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &mut self,
        ix: usize,
        row_h: f32,
        graph_w: f32,
        shown: ShownColumns,
        cols: ColumnWidths,
        marks: &Marks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(kind) = self.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let grow = self.graph.rows[ix].clone();
        let color = grow.color;
        let selected = match (&self.selection, kind) {
            (Some(Selection::Uncommitted), DisplayRow::Uncommitted) => true,
            (Some(Selection::Commit(h)), DisplayRow::Commit(i)) => self.commits[i].hash == *h,
            (
                Some(Selection::Commits { hashes, .. } | Selection::Pull { hashes, .. }),
                DisplayRow::Commit(i),
            ) => hashes.contains(&self.commits[i].hash),
            _ => false,
        };
        let compared = match (&self.compare_with, kind) {
            (Some(h), DisplayRow::Commit(i)) => self.commits[i].hash == *h,
            _ => false,
        };
        let is_match = matches!(kind, DisplayRow::Commit(i) if self.hits.contains(i));
        // 印を付ける言葉。当たりでない行には付けない
        let query = if is_match { marks.query.as_str() } else { "" };
        // 当たりがあるときは、ほかの行の文字を薄くする。不具合探しでは、もう疑っていない行も
        let bisect = match (&self.bisect, kind) {
            (Some(b), DisplayRow::Commit(i)) => {
                let hash = self.commits[i].hash.as_str();
                (b.clears(hash), b.mark(hash))
            }
            _ => (false, None),
        };
        let fade = match bisect.0 {
            _ if is_match => 1.0,
            true => marks.dim.min(DIMMED),
            false => marks.dim,
        };
        // 帯は選んだ行だけはっきり色を付け、ほかは一覧が色に染まらないよう薄くする
        let band_alpha = if selected || compared {
            0.28
        } else if is_match {
            0.14
        } else {
            0.035
        };
        let view = cx.entity().downgrade();
        // ---- ラベル列 ----
        let labels: Vec<RefLabel> = match kind {
            DisplayRow::Commit(i) => sorted_labels(self, &self.commits[i].hash),
            DisplayRow::Uncommitted => Vec::new(),
        };
        let current = self.current_branch().map(str::to_string);

        // ---- グラフ ----
        let is_merge = matches!(kind, DisplayRow::Commit(i) if self.commits[i].parents.len() > 1);
        let uncommitted = kind == DisplayRow::Uncommitted;
        let initials = match kind {
            DisplayRow::Commit(i) => text::initials(&self.commits[i].author_name),
            DisplayRow::Uncommitted => String::new(),
        };
        let avatar = match kind {
            DisplayRow::Commit(i) if !is_merge_row(&self.commits[i]) => {
                let c = &self.commits[i];
                crate::ui::avatars::lookup(&c.author_email, &c.hash, self.github.as_ref(), cx)
            }
            _ => None,
        };
        // ラベルの列を隠したときは、グラフ側にもラベルへの線を描かない
        let has_labels = shown.labels && !labels.is_empty();
        let graph_cell = render_graph_cell(
            grow,
            row_h,
            graph_w,
            band_alpha,
            has_labels,
            uncommitted,
            is_merge,
            initials,
            avatar,
        );

        // ---- 文字の列 ----
        let date_format = self.settings(cx).commit_list.date_format;
        let now = text::now_unix();
        let (message, author, date, hash): (
            SharedString,
            SharedString,
            SharedString,
            SharedString,
        ) = match kind {
            DisplayRow::Uncommitted => {
                let n = self.status.staged.len() + self.status.unstaged.len();
                (
                    format!("{}（{} 件）", text::UNCOMMITTED, n).into(),
                    "".into(),
                    "".into(),
                    "*".into(),
                )
            }
            DisplayRow::Commit(i) => {
                let c = &self.commits[i];
                let date = match date_format {
                    DateFormat::Absolute => text::format_date(c.author_time),
                    DateFormat::Relative => text::format_relative(c.author_time, now),
                };
                (
                    c.subject.clone().into(),
                    c.author_name.clone().into(),
                    date.into(),
                    c.short_hash().to_string().into(),
                )
            }
        };
        let found = match kind {
            DisplayRow::Commit(i) if is_match => {
                let c = &self.commits[i];
                let hidden_labels = !shown.labels;
                Found::new(c, &labels, query, shown.author, shown.hash, hidden_labels)
            }
            _ => Found::default(),
        };
        let is_head = matches!(kind, DisplayRow::Commit(i) if self.refs.head.as_deref() == Some(self.commits[i].hash.as_str()));
        let text_color = if uncommitted {
            hex(Palette::TEXT_DIM)
        } else {
            hex(Palette::TEXT)
        };
        let rest = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(lane_color_alpha(color, band_alpha))
            .border_r_4()
            .border_color(if selected {
                lane_color(color)
            } else {
                transparent_black()
            })
            .children(bisect.1.map(|(icon, tone, tip)| {
                div()
                    .id(("bisect-mark", ix))
                    .flex_shrink_0()
                    .pl_2()
                    .opacity(fade.max(0.6))
                    .child(Icon::new(icon).small().text_color(hex(tone)))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                    })
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .text_color(text_color)
                    .when(is_head, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .when(uncommitted, |d| d.italic())
                    .opacity(fade)
                    .child(marked(message, found.message, selected)),
            )
            // 当たった場所の列を出していないときは、その中身をここに出す
            .when_some(found.unseen, |d, (what, ranges)| {
                d.child(
                    div()
                        .flex_shrink(1.)
                        .max_w(relative(0.45))
                        .min_w_0()
                        .mr_2()
                        .px(px(5.))
                        .rounded(px(4.))
                        .bg(shade(0.05))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(marked(what, ranges, selected)),
                )
            })
            .when(shown.author, |d| {
                let author = marked(author, found.author, selected);
                d.child(cell(cols.get(Column::Author), author).opacity(fade))
            })
            .when(shown.date, |d| {
                d.child(cell(cols.get(Column::Date), date.into_any_element()).opacity(fade))
            })
            .when(shown.hash, |d| {
                let hash = marked(hash, found.hash, selected);
                d.child(
                    cell(cols.get(Column::Hash), hash)
                        .font_family(crate::ui::dialogs::MONO)
                        .opacity(fade),
                )
            });

        // ---- 行 ----
        let row = div()
            .id(("row", ix))
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(px(row_h))
            .cursor_default()
            .hover(|s| s.bg(shade(0.03)))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.click_commit_row(ix, ev.modifiers(), cx);
                window.focus(&this.focus, cx);
            }))
            .when(shown.labels, |d| {
                d.child(self.render_label_cell(
                    &labels,
                    current.as_deref(),
                    color,
                    cols,
                    query,
                    window,
                    cx,
                ))
            })
            .when(shown.graph, |d| d.child(graph_cell))
            .child(rest);

        match kind {
            DisplayRow::Uncommitted => row.into_any_element(),
            DisplayRow::Commit(i) => {
                let c = &self.commits[i];
                let hash = c.hash.clone();
                let subject = c.subject.clone();
                let selected_other =
                    matches!(&self.selection, Some(Selection::Commit(h)) if *h != hash);
                row.context_menu(move |menu, window, cx| {
                    menus::commit_menu(
                        menu,
                        &view,
                        &hash,
                        &subject,
                        &labels,
                        current.as_deref(),
                        selected_other,
                        window,
                        cx,
                    )
                })
                .into_any_element()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_label_cell(
        &self,
        labels: &[RefLabel],
        current: Option<&str>,
        color: usize,
        cols: ColumnWidths,
        query: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let column_width = px(cols.get(Column::Labels));
        let gap = window.rem_size() * LABEL_GAP;
        let cellv = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w(column_width)
            .h_full()
            .flex_shrink_0()
            .pl(gap)
            .gap(gap)
            .overflow_hidden();
        if labels.is_empty() {
            return cellv;
        }
        let font_size = window.rem_size() * LABEL_FONT_SIZE;
        let normal_style = window.text_style();
        let bold_style = TextStyle {
            font_weight: FontWeight::BOLD,
            ..normal_style.clone()
        };
        let pill_width = |name: SharedString, style: &TextStyle| {
            let run = style.to_run(name.len());
            let line = window
                .text_system()
                .shape_line(name, font_size, &[run], None);
            // 左右のパディングと 1px ずつの枠線。
            line.width.ceil() + px(2. * (LABEL_PADDING + 1.))
        };
        let badge_width = |hidden| pill_width(format!("+{hidden}").into(), &normal_style);
        let available = column_width - px(LABEL_CONNECTOR) - gap * 2.;
        let icon_width = font_size + gap;
        let mut used = px(0.);
        let mut shown = 0;
        let mut group_width = px(0.);
        for (i, label) in labels.iter().enumerate() {
            let style = if label_is_current(label, current) {
                &bold_style
            } else {
                &normal_style
            };
            used += pill_width(label.name.clone().into(), style) + icon_width;
            if used > available {
                break;
            }
            let hidden = labels.len() - i - 1;
            let width = if hidden == 0 {
                used
            } else {
                used + gap + badge_width(hidden)
            };
            if width <= available {
                shown = i + 1;
                group_width = width;
            }
            used += gap;
        }
        // 先頭の名前が長い場合も、+N の幅を残して先頭を表示する。
        let mut max_width = available;
        if shown == 0 {
            if labels.len() > 1 {
                max_width -= gap + badge_width(labels.len() - 1);
            }
            if max_width > icon_width + px(2. * (LABEL_PADDING + 1.)) {
                shown = 1;
                group_width = available;
            } else {
                group_width = badge_width(labels.len());
            }
        }
        let mut pills = div()
            .relative()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(gap);
        for (k, label) in labels.iter().take(shown).enumerate() {
            pills =
                pills.child(self.render_pill(label, current, color, k, Some(max_width), query, cx));
        }
        if labels.len() > shown {
            pills = pills.child(self.render_more_badge(labels, shown, current, color, query, cx));
        }
        // 列幅はドラッグに追従させ、ラベルの組み合わせが変わったときの横位置を補間する。
        let spring = SpringAnimation::new(SpringConfig::new(1600., 80., 1.))
            .to(group_width)
            .with_epsilon(0.5);
        let travel = px(18.);
        let left_space = (available - group_width).clamp(px(0.), travel);
        cellv
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_end()
                    .overflow_hidden()
                    .child(pills.with_spring(
                        SharedString::from(format!("label-motion-{}", labels[0].target)),
                        spring,
                        move |pills, width| {
                            let offset = group_width - width;
                            let displacement = offset / (offset.abs() + travel);
                            let distance = if offset < px(0.) { left_space } else { travel };
                            pills
                                .left(distance * displacement)
                                .opacity(1. - 0.22 * displacement.abs())
                        },
                    )),
            )
            // グラフ側と同じ高さに、ラベルとコミットをつなぐ線を描く。
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        paint_connector(window, bounds, bounds.origin.x + bounds.size.width, color)
                    },
                )
                .w(px(LABEL_CONNECTOR))
                .h_full()
                .flex_shrink_0(),
            )
    }

    /// 列の見出し。境目には線を引き、ドラッグすると幅を変え、ダブルクリックで初期の幅に戻す。
    /// ブランチ・タグの列は右の境目、作者より右の列は左の境目を持つ。
    /// 2 つの列の間の境目は、両隣の列の間で幅をやりとりする（`ColumnWidths::dragged`）。
    fn header_cell(
        &self,
        col: Column,
        label: &'static str,
        w: f32,
        boundary: Boundary,
        // ドラッグを始めた位置（x）から、ドラッグ中の状態を作る
        resizing: impl Fn(f32) -> Resizing + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let handle = div()
            .id(SharedString::from(format!("col-handle-{col:?}")))
            .absolute()
            .top_0()
            .h_full()
            .w(px(7.))
            .when(col == Column::Labels, |d| d.right(px(-4.)))
            .when(col != Column::Labels, |d| d.left(px(-4.)))
            .cursor_col_resize()
            .hover(|s| s.bg(hexa(Palette::ACCENT, 0.5)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        let g = cx.global_mut::<SettingsGlobal>();
                        g.0.commit_list.columns.reset(boundary);
                        crate::ui::save_settings(cx);
                        cx.refresh_windows();
                        this.resizing = None;
                        return;
                    }
                    this.resizing = Some(resizing(ev.position.x / px(1.0)));
                }),
            );
        div()
            .relative()
            .w(px(w))
            .flex_shrink_0()
            .h_full()
            // 動かせる境目には線を引いて、幅を変えられることが見て分かるようにする
            .border_color(hex(Palette::BORDER))
            .when(col == Column::Labels, |d| d.border_r_1())
            .when(col != Column::Labels, |d| d.border_l_1())
            .flex()
            .items_center()
            .px_2()
            .whitespace_nowrap()
            .child(label)
            .child(handle)
    }

    /// 省いたラベルの「+N」。マウスを乗せると名前を出し、クリックで全部のラベルを縦に並べたポップアップを開く。
    fn render_more_badge(
        &self,
        labels: &[RefLabel],
        shown: usize,
        current: Option<&str>,
        color: usize,
        query: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 当たったラベルが隠れているときは、「+N」に印を付ける
        let found = labels[shown..]
            .iter()
            .any(|l| !find_ranges(&l.name, query).is_empty());
        let key = labels[0].target.clone();
        let open = self.label_popup.as_deref() == Some(key.as_str());
        let mut badge = div()
            .id(SharedString::from(format!("more-{key}")))
            .relative()
            .flex_shrink_0()
            .cursor_pointer()
            .child(
                pill_base(color, open)
                    .text_color(hex(if open {
                        Palette::TEXT
                    } else {
                        Palette::TEXT_DIM
                    }))
                    .hover(|s| s.text_color(hex(Palette::TEXT)))
                    .when(found, |d| {
                        d.bg(hex(Palette::MARK))
                            .text_color(hex(Palette::TEXT))
                            .border_color(hex(Palette::WARNING))
                    })
                    .child(format!("+{}", labels.len() - shown)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let key = key.clone();
                    move |this, ev: &MouseDownEvent, _, cx| {
                        // 行のクリック（コミットの選択）には渡さない
                        cx.stop_propagation();
                        // 開いているときに押すと、先に外側のクリックとして閉じている。開き直さない
                        if this.label_popup_closed_at.take() == Some(ev.position) {
                            cx.notify();
                            return;
                        }
                        this.label_popup = match this.label_popup.as_deref() {
                            Some(k) if k == key => None,
                            _ => Some(key.clone()),
                        };
                        cx.notify();
                    }
                }),
            );
        if open {
            badge = badge.child(
                div().absolute().right_0().top(relative(1.)).child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopRight)
                            .snap_to_window_with_margin(px(8.))
                            .child(self.render_label_popup(labels, current, color, query, cx)),
                    )
                    .with_priority(1),
                ),
            );
        } else {
            // 開いている間は、ポップアップと同じ内容のツールチップを出さない
            let tip: SharedString = labels[shown..]
                .iter()
                .map(label_line)
                .collect::<Vec<_>>()
                .join("\n")
                .into();
            badge = badge.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            });
        }
        badge.into_any_element()
    }

    /// コミットの全ラベルを縦に並べる。一覧のラベルと同じく、ドラッグ・ダブルクリック・右クリックが使える。
    fn render_label_popup(
        &self,
        labels: &[RefLabel],
        current: Option<&str>,
        color: usize,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = cx.entity().downgrade();
        let mut list = div()
            .id(SharedString::from(format!(
                "label-popup-{}",
                labels[0].target
            )))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .max_h(px(360.))
            .overflow_y_scroll();
        for (k, label) in labels.iter().enumerate() {
            let pill = self.render_pill(label, current, color, 1000 + k, None, query, cx);
            let (view, label) = (view.clone(), label.clone());
            let current = current.map(str::to_string);
            list = list.child(
                div()
                    .id(SharedString::from(format!("label-popup-item-{k}")))
                    .child(pill)
                    .context_menu(move |menu, _window, cx| {
                        menus::ref_menu_items(menu, &view, &label, current.as_deref(), cx)
                    }),
            );
        }
        div()
            .occlude()
            .mt(px(4.))
            .p(px(6.))
            .rounded(px(6.))
            .bg(hex(Palette::PANEL))
            .border_1()
            .border_color(hex(Palette::BORDER))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                if this.label_popup.take().is_some() {
                    this.label_popup_closed_at = Some(ev.position);
                    cx.notify();
                }
            }))
            .child(list)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_pill(
        &self,
        l: &RefLabel,
        current: Option<&str>,
        color: usize,
        k: usize,
        max_width: Option<Pixels>,
        query: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_current = label_is_current(l, current);
        let icon = match &l.kind {
            RefKind::Branch => {
                if is_current {
                    IconName::Check
                } else {
                    IconName::GitBranch
                }
            }
            RefKind::Remote { .. } => IconName::Globe,
            RefKind::Tag { .. } => IconName::Tag,
        };
        let name: SharedString = l.name.clone().into();
        let pill = pill_base(color, is_current)
            .when_some(max_width, |d, w| d.max_w(w))
            .when(is_current, |d| d.font_weight(FontWeight::BOLD))
            .child(div().flex_shrink_0().child(icon))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(marked(name, find_ranges(&l.name, query), false)),
            );
        let id = SharedString::from(format!("pill-{}-{k}", l.full_name));
        // 長い名前は途中で切れるので、マウスを乗せると全部の名前を出す
        let tip: SharedString = label_line(l).into();
        // 幅の上限がない（ポップアップの中）なら名前は切れないので、ツールチップは出さない
        let mut el = div()
            .id(id)
            .when(max_width.is_some(), |d| {
                d.tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
            })
            .flex_shrink_0()
            .child(pill);
        // ローカルブランチはドラッグでき、ドロップ先にもなる
        if matches!(l.kind, RefKind::Branch | RefKind::Remote { .. }) {
            let dragged = DraggedBranch {
                name: l.name.clone(),
                color,
            };
            let target = l.name.clone();
            el = el
                .when(l.kind == RefKind::Branch, |d| {
                    d.on_drag(dragged, |d: &DraggedBranch, _, _, cx| {
                        cx.new(|_| DragPreview {
                            name: d.name.clone().into(),
                            color: d.color,
                        })
                    })
                })
                .drag_over::<DraggedBranch>(|s, _, _, _| {
                    s.opacity(0.6).border_2().border_color(hex(Palette::ACCENT))
                })
                .on_drop(cx.listener(move |this, d: &DraggedBranch, window, cx| {
                    this.ask_drop_branch(d.name.clone(), target.clone(), window, cx);
                }));
        }
        if l.kind == RefKind::Branch && !is_current {
            let label = l.clone();
            el = el.on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if ev.click_count() >= 2 && ev.modifiers() == Modifiers::default() {
                    this.ask_checkout(&label, window, cx);
                }
            }));
        }
        el.into_any_element()
    }
}

fn label_is_current(label: &RefLabel, current: Option<&str>) -> bool {
    label.kind == RefKind::Branch && current == Some(label.name.as_str())
}

fn is_merge_row(c: &crate::git::Commit) -> bool {
    c.parents.len() > 1
}

fn cell(w: f32, content: AnyElement) -> Div {
    div()
        .w(px(w))
        .flex_shrink_0()
        .px_2()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_xs()
        .text_color(hex(Palette::TEXT_DIM))
        .child(content)
}

/// 一覧を描くときの、検索の印と薄さ。
struct Marks {
    /// 小文字にした検索語
    query: String,
    /// 当たりでない行の文字の濃さ（1 ならそのまま）
    dim: f32,
}

/// 薄くした行の、文字の濃さ。
const DIMMED: f32 = 0.42;

/// 当たりでない行の文字の濃さと、まだ変わっている途中か。
fn dim_amount(since: Option<Instant>, still: bool) -> (f32, bool) {
    const FADE: f32 = 0.16;
    let Some(since) = since else {
        return (1.0, false);
    };
    let t = if still {
        1.0
    } else {
        (since.elapsed().as_secs_f32() / FADE).min(1.0)
    };
    (1.0 - (1.0 - DIMMED) * t, t < 1.0)
}

/// 当たった行の、どこに印を付けるか。
#[derive(Default)]
struct Found {
    message: Vec<Range<usize>>,
    author: Vec<Range<usize>>,
    hash: Vec<Range<usize>>,
    /// 印を付ける所がどこにも見えていないときに、代わりに出す文字と印
    unseen: Option<(SharedString, Vec<Range<usize>>)>,
}

impl Found {
    fn new(
        c: &crate::git::Commit,
        labels: &[RefLabel],
        query: &str,
        author_shown: bool,
        hash_shown: bool,
        labels_hidden: bool,
    ) -> Found {
        let message = find_ranges(&c.subject, query);
        let mut author = find_ranges(&c.author_name, query);
        if author.is_empty() && !find_ranges(&c.author_email, query).is_empty() {
            // メールは一覧に出ないので、その人の名前全体に付ける
            author.push(0..c.author_name.len());
        }
        let hash = if c.hash.starts_with(query) {
            std::iter::once(0..query.len().min(c.short_hash().len())).collect()
        } else {
            Vec::new()
        };
        let label = labels.iter().find_map(|l| {
            let ranges = find_ranges(&l.name, query);
            (!ranges.is_empty()).then(|| (SharedString::from(l.name.clone()), ranges))
        });
        let seen = !message.is_empty()
            || (author_shown && !author.is_empty())
            || (hash_shown && !hash.is_empty())
            || (!labels_hidden && label.is_some());
        let unseen = if seen {
            None
        } else if !hash.is_empty() {
            Some((c.short_hash().to_string().into(), hash.clone()))
        } else if label.is_some() {
            label
        } else if !author.is_empty() {
            Some((c.author_name.clone().into(), author.clone()))
        } else {
            None
        };
        Found {
            message,
            author,
            hash,
            unseen,
        }
    }
}

/// `ranges` の文字に、検索で当たった印を付ける。`outline` は選んでいる行の印を囲む。
///
/// 文字の後ろの色（`HighlightStyle::background_color`）は角を丸められず、囲めもしないので、
/// 文字を並べ終えてから、その後ろに自分で描く。
/// 印の所だけ文字の色を変えることもしない。色を分けると GPUI が文字の形を作り直し、
/// 打つたびに見える行の多くを作り直すことになる。
fn marked(text: SharedString, ranges: Vec<Range<usize>>, outline: bool) -> AnyElement {
    if ranges.is_empty() {
        return text.into_any_element();
    }
    let text = StyledText::new(text);
    let layout = text.layout().clone();
    let boxes = canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let shown = layout.text().len();
            for r in &ranges {
                // 幅が足りずに省かれた分には付けない
                let (Some(from), Some(to)) = (
                    layout.position_for_index(r.start),
                    layout.position_for_index(r.end.min(shown)),
                ) else {
                    continue;
                };
                if to.x <= from.x {
                    continue;
                }
                let area = Bounds::from_corners(
                    point(from.x - px(1.), from.y + px(1.)),
                    point(to.x + px(1.), from.y + layout.line_height() - px(1.)),
                );
                let (width, line) = if outline {
                    (px(1.5), hex(Palette::WARNING))
                } else {
                    (px(0.), transparent_black())
                };
                window.paint_quad(quad(
                    area,
                    px(3.),
                    hex(Palette::MARK),
                    width,
                    line,
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .size_full();
    // 薄い色の列（作者やハッシュ）でも、印の上で読めるようにする
    div()
        .relative()
        .text_color(hex(Palette::TEXT))
        .child(boxes)
        .child(text)
        .into_any_element()
}

/// ラベルを並べる順番: チェックアウト中のブランチ → ローカル → リモート → タグ。
/// ツールチップに出す、ラベル 1 つ分の行（例: 「タグ: v1.0」）。
fn label_line(l: &RefLabel) -> String {
    let kind = match l.kind {
        RefKind::Branch => text::LABEL_BRANCH,
        RefKind::Remote { .. } => text::LABEL_REMOTE,
        RefKind::Tag { .. } => text::LABEL_TAG,
    };
    format!("{kind}: {}", l.name)
}

fn sorted_labels(view: &RepoView, hash: &str) -> Vec<RefLabel> {
    let current = view.current_branch();
    // 隠しているブランチは、ほかのブランチと共通のコミットにもラベルを出さない
    let shown = view.refs.labels_for(hash).filter(|l| !view.filter.hides(l));
    let mut v: Vec<RefLabel> = shown.cloned().collect();
    v.sort_by_key(|l| {
        let rank = match &l.kind {
            RefKind::Branch if Some(l.name.as_str()) == current => 0,
            RefKind::Branch => 1,
            RefKind::Remote { .. } => 2,
            RefKind::Tag { .. } => 3,
        };
        (rank, l.name.clone())
    });
    v
}

#[allow(clippy::too_many_arguments)]
fn render_graph_cell(
    grow: GraphRow,
    row_h: f32,
    graph_w: f32,
    band_alpha: f32,
    has_labels: bool,
    uncommitted: bool,
    is_merge: bool,
    initials: String,
    avatar: Option<std::path::PathBuf>,
) -> Div {
    let lane = grow.lane.min(MAX_LANES_SHOWN - 1);
    let color = grow.color;
    let cx_node = lane_x(lane);
    let cy = row_h / 2.0;

    let (diam, show_initials) = if uncommitted {
        (11.0, false)
    } else if is_merge {
        (10.0, false)
    } else {
        ((row_h - 6.0).min(22.0), true)
    };

    let lines = canvas(
        move |_, _, _| (),
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let top = o.y;
            let mid = o.y + px(cy);
            let bottom = o.y + bounds.size.height;
            // 丸から右へ敷く帯
            let band_left = o.x + px(cx_node);
            window.paint_quad(fill(
                Bounds::from_corners(
                    point(band_left, top),
                    point(o.x + bounds.size.width, bottom),
                ),
                lane_color_alpha(color, band_alpha),
            ));
            // ラベル列から丸までの線
            if has_labels {
                paint_connector(window, bounds, o.x + px(cx_node), color);
            }
            let x = |l: usize| o.x + px(lane_x(l.min(MAX_LANES_SHOWN - 1)));
            let dashed_lower = uncommitted;
            for l in &grow.upper {
                paint_segment(window, x(l.from), top, x(l.to), mid, l.color, false, true);
            }
            for l in &grow.lower {
                paint_segment(
                    window,
                    x(l.from),
                    mid,
                    x(l.to),
                    bottom,
                    l.color,
                    dashed_lower,
                    false,
                );
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    let node = div()
        .absolute()
        .left(px(cx_node - diam / 2.0))
        .top(px(cy - diam / 2.0))
        .size(px(diam))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when(uncommitted, |d| {
            d.border_2()
                .border_dashed()
                .border_color(hex(Palette::TEXT_DIM))
                .bg(hex(Palette::BG))
        })
        .when(is_merge && !uncommitted, |d| d.bg(lane_color(color)))
        .when(show_initials, |d| {
            let d = d
                .border_2()
                .border_color(lane_color(color))
                .bg(hex(Palette::NODE));
            match avatar {
                // アイコンはレーン色の輪の内側に丸く切り抜いて出す
                Some(path) => d.overflow_hidden().child(
                    img(path)
                        .size(px(diam - 4.0))
                        .rounded_full()
                        .object_fit(ObjectFit::Cover),
                ),
                None => d
                    .font_family(JP_FONT)
                    .text_size(px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(lane_color(color))
                    .child(initials),
            }
        });

    div()
        .relative()
        .w(px(graph_w))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .child(lines)
        .child(node)
}

/// ラベルから丸への横線。行の上端からの位置で決め、ラベル列とグラフで同じ高さになるようにする。
fn paint_connector(window: &mut Window, bounds: Bounds<Pixels>, right: Pixels, color: usize) {
    let mid = bounds.origin.y + bounds.size.height / 2.0;
    window.paint_quad(fill(
        Bounds::from_corners(
            point(bounds.origin.x, mid - px(1.)),
            point(right, mid + px(1.)),
        ),
        lane_color(color),
    ));
}

/// 1 本の線を描く。縦の線はまっすぐ、レーンをまたぐ線は角を 1/4 円で丸めた線にする。
#[allow(clippy::too_many_arguments)]
fn paint_segment(
    window: &mut Window,
    x1: Pixels,
    y1: Pixels,
    x2: Pixels,
    y2: Pixels,
    color: usize,
    dashed: bool,
    upper: bool,
) {
    if dashed && x1 == x2 {
        // 点線は小さな四角を並べて描く
        let mut y = y1;
        while y < y2 {
            let end = (y + px(3.)).min(y2);
            window.paint_quad(fill(
                Bounds::from_corners(point(x1 - px(1.), y), point(x1 + px(1.), end)),
                hex(Palette::TEXT_DIM),
            ));
            y += px(6.);
        }
        return;
    }
    // 線幅はラベルからの横線（paint_connector）とそろえる
    let mut b = PathBuilder::stroke(px(2.));
    b.move_to(point(x1, y1));
    if x1 == x2 {
        b.line_to(point(x2, y2));
    } else {
        // 角は 1/4 円で丸める。半径は横と縦の短いほう（半行に収まる大きさ）にし、
        // 残りはまっすぐな線でつなぐ。制御点を角に重ねると曲がりが急に見えるため、
        // 円弧に近づける定数 K で角から離して置く。
        const K: f32 = 0.552_284_8;
        let dx = x2 - x1;
        let dir = if dx > px(0.) { 1.0 } else { -1.0 };
        let r = dx.abs().min(y2 - y1);
        let k = r * K;
        if upper {
            // 上から来て丸へ: 縦に下りてから横に曲がる
            b.line_to(point(x1, y2 - r));
            b.cubic_bezier_to(
                point(x1 + r * dir, y2),
                point(x1, y2 - r + k),
                point(x1 + (r - k) * dir, y2),
            );
        } else {
            // 丸から出て下へ: 横に出てから縦に曲がる
            b.line_to(point(x2 - r * dir, y1));
            b.cubic_bezier_to(
                point(x2, y1 + r),
                point(x2 - (r - k) * dir, y1),
                point(x2, y1 + k),
            );
        }
        b.line_to(point(x2, y2));
    }
    if let Ok(p) = b.build() {
        window.paint_path(p, lane_color(color));
    }
}
