//! 「すべてのブランチをプル」: プルの ▼ のメニューと、結果の札・一覧（仕様書 6 章）。

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::parse::ahead_behind;
use crate::git::pull_all::{Hold, PullAllReport, hold_reason};
use crate::git::undo::Kind;
use crate::text;
use crate::ui::dialogs::icon_button;
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, hex, hexa, shade};
use crate::ui::toolbar::{DebugProbe as _, count_badge};

const MENU_WIDTH: Pixels = px(360.);
const RESULT_WIDTH: Pixels = px(370.);

impl RepoView {
    /// 手元の全ブランチのうち、先に進めるだけのものをプルする。
    /// ブランチの位置を進めるだけで失うものがないので、確認は出さない。
    pub fn pull_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            self.clear_pull_report(cx);
        }
        let op = self.after_auto_fetch(|r| r.recorded(Kind::PullAll, |r| r.pull_all_branches()));
        self.run_op(text::PULL_ALL_OP, window, cx, op, |this, report, _, _| {
            // フェッチの失敗は見落とすと「最新になった」と思い込むので、すぐに理由を見せる
            this.pull_report_open = !report.fetch_failures.is_empty();
            this.pull_report = Some(Rc::new(report));
        });
    }

    pub fn clear_pull_report(&mut self, cx: &mut Context<Self>) {
        self.pull_report = None;
        self.pull_report_open = false;
        cx.notify();
    }

    fn set_pull_report_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.pull_report_open = open;
        cx.notify();
    }
}

/// プルの ▼ から開くメニューの中身。
pub fn pull_menu(menu: PopupMenu, view: &Entity<RepoView>, window: &Window, cx: &App) -> PopupMenu {
    let v = view.read(cx);
    let current = v.current_branch().map(str::to_string);
    // 今のブランチを先頭に、あとは名前の順
    let mut behind: Vec<_> = v
        .refs
        .branches()
        .filter_map(|l| {
            let (ahead, n) = ahead_behind(&l.track);
            let is_current = current.as_deref() == Some(l.name.as_str());
            (n > 0).then(|| {
                let hold = hold_reason(l, is_current, &v.status, &v.pull_blockers, v.in_progress);
                (!is_current, l.name.clone(), ahead, n, hold)
            })
        })
        .collect();
    behind.sort_by_key(|b| b.0);
    let ready = behind.iter().filter(|b| b.4.is_none()).count();
    let current_behind = v.ahead_behind().1;

    let mut menu = menu
        .min_w(MENU_WIDTH)
        .max_w(MENU_WIDTH)
        .max_h(window.viewport_size().height - px(110.))
        .scrollable(true);
    let this_label: SharedString = match &current {
        Some(b) => text::pull_this_branch(b),
        None => text::PULL_THIS_BRANCH.to_string(),
    }
    .into();
    let pull_view = view.downgrade();
    menu = menu.item(
        PopupMenuItem::element({
            let label = this_label.clone();
            let detached = current.is_none();
            move |_, _| {
                row()
                    .h(px(28.))
                    .when(detached, |d| d.text_color(hex(Palette::TEXT_FAINT)))
                    .child(Icon::new(IconName::ArrowDownToLine).small())
                    .child(name(label.clone()))
                    .when(current_behind > 0, |d| d.child(track(0, current_behind)))
            }
        })
        .accessibility_label(this_label)
        .disabled(current.is_none())
        .on_click(move |_, window, cx| {
            pull_view.update(cx, |v, cx| v.ask_pull(window, cx)).ok();
        }),
    );
    let all_view = view.downgrade();
    menu = menu.item(
        PopupMenuItem::element(move |_, _| {
            row()
                .h(px(28.))
                .child(
                    Icon::new(IconName::Layers)
                        .small()
                        .text_color(hex(Palette::ACCENT)),
                )
                .child(name(text::PULL_ALL.into()).font_weight(FontWeight::BOLD))
                .when(ready > 0, |d| {
                    d.child(count_badge(text::branches_count(ready)))
                })
        })
        .accessibility_label(text::PULL_ALL)
        .on_click(move |_, window, cx| {
            all_view.update(cx, |v, cx| v.pull_all(window, cx)).ok();
        }),
    );
    if behind.is_empty() {
        return menu;
    }
    menu = menu.separator().item(info_item(
        text::behind_heading(behind.len()).into(),
        |label| heading(label).h(px(26.)),
    ));
    for (_, branch, ahead, n, hold) in behind {
        menu = menu.item(info_item(branch.into(), move |label| {
            row()
                .h(px(24.))
                .text_color(hex(Palette::TEXT))
                .child(name(label))
                .when_some(hold.as_ref(), |d, h| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(hex(Palette::WARNING))
                            .child(text::pull_hold_short(h)),
                    )
                })
                .child(track(ahead, n))
        }));
    }
    menu
}

/// 押せない、見るだけの行。
fn info_item(label: SharedString, render: impl Fn(SharedString) -> Div + 'static) -> PopupMenuItem {
    PopupMenuItem::element({
        let label = label.clone();
        move |_, _| render(label.clone())
    })
    .accessibility_label(label)
    .disabled(true)
}

/// 終わったあとの札。押すと結果の一覧を開く。
pub fn render_result(view: &Entity<RepoView>, window: &Window, cx: &App) -> Option<AnyElement> {
    let v = view.read(cx);
    if v.busy.is_some() {
        return None;
    }
    let report = v.pull_report.clone()?;
    let open = v.pull_report_open;
    let attention = report.held().next().is_some() || !report.fetch_failures.is_empty();
    let (tone, icon) = if attention {
        (Palette::WARNING, IconName::TriangleAlert)
    } else {
        (Palette::ACCENT, IconName::Check)
    };
    let chip = Button::new("pull-result")
        .ghost()
        .xsmall()
        .h(px(24.))
        .max_w_full()
        .px_2()
        .rounded(px(6.))
        .bg(hexa(tone, 0.15))
        .border_1()
        .border_color(hex(tone))
        .child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(6.))
                .text_xs()
                .text_color(hex(Palette::TEXT))
                .child(
                    Icon::new(icon)
                        .xsmall()
                        .flex_shrink_0()
                        .text_color(hex(tone)),
                )
                // 場所が足りないときは途中で切る（押せば、一覧で全部が分かる）
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(text::pull_all_summary(&report)),
                )
                .child(
                    Icon::new(IconName::ChevronDown)
                        .xsmall()
                        .flex_shrink_0()
                        .text_color(hex(Palette::TEXT_DIM)),
                ),
        );
    let weak = view.downgrade();
    let on_open = weak.clone();
    let max_height = window.viewport_size().height - px(110.);
    Some(
        div()
            .min_w_0()
            .debug_probe("result")
            .child(
                Popover::new("pull-result-popover")
                    .trigger(chip)
                    .open(open)
                    .on_open_change(move |open, _, cx| {
                        on_open
                            .update(cx, |v, cx| v.set_pull_report_open(*open, cx))
                            .ok();
                    })
                    .p_0()
                    .content(move |_, _, _| result_list(&report, &weak, max_height)),
            )
            .into_any_element(),
    )
}

fn result_list(report: &PullAllReport, view: &WeakEntity<RepoView>, max_height: Pixels) -> Div {
    let mut sections: Vec<Div> = Vec::new();
    if !report.fetch_failures.is_empty() {
        let mut s = section(text::PULL_FETCH_FAILED);
        for f in &report.fetch_failures {
            s = s.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .px(px(10.))
                    .py(px(4.))
                    .child(warning_icon().mt(px(2.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(div().font_weight(FontWeight::BOLD).child(f.remote.clone()))
                            // git の文は訳さず、そのまま見せる
                            .children(f.message.lines().filter(|l| !l.trim().is_empty()).map(
                                |l| {
                                    div()
                                        .text_xs()
                                        .text_color(hex(Palette::TEXT_DIM))
                                        .child(l.trim().to_string())
                                },
                            )),
                    ),
            );
        }
        sections.push(s);
    }
    if report.unknown().next().is_some() {
        let mut s = section(text::PULL_UNKNOWN);
        for (b, remote) in report.unknown() {
            s = s.child(plain_row(&b.name, text::fetch_failed_from(remote)));
        }
        sections.push(s);
    }
    if report.held().next().is_some() {
        let mut s = section(text::PULL_HELD);
        for (i, (b, hold)) in report.held().enumerate() {
            s = s.child(held_row(i, &b.name, b.ahead, b.behind, hold, view));
        }
        sections.push(s);
    }
    if report.pulled().next().is_some() {
        let mut s = section(text::PULLED_BRANCHES);
        for b in report.pulled() {
            s = s.child(
                row()
                    .h(px(26.))
                    .px(px(10.))
                    .child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(hex(Palette::ADDED)),
                    )
                    .child(name(b.name.clone().into()))
                    .child(note(text::commits_count(b.behind))),
            );
        }
        sections.push(s);
    }
    if report.skipped().next().is_some() {
        let mut s = section(text::PULL_SKIPPED);
        for (b, skip) in report.skipped() {
            s = s.child(
                plain_row(&b.name, text::pull_skip(skip).to_string())
                    .text_color(hex(Palette::TEXT_DIM)),
            );
        }
        sections.push(s);
    }
    if sections.is_empty() {
        sections.push(section(text::PULL_NOTHING));
    }
    let close = view.clone();
    let mut list = div()
        .id("pull-result-list")
        .flex()
        .flex_col()
        .max_h(max_height)
        .overflow_y_scroll();
    for (i, s) in sections.into_iter().enumerate() {
        list = list.child(s.when(i > 0, |d| {
            d.border_t_1().border_color(hex(Palette::FLOAT_BORDER))
        }));
    }
    div().relative().w(RESULT_WIDTH).child(list).child(
        div().absolute().top(px(5.)).right(px(6.)).child(
            icon_button("pull-result-clear", IconName::X, text::CLEAR_PULL_RESULT)
                .xsmall()
                .on_click(move |_, _, cx| {
                    close.update(cx, |v, cx| v.clear_pull_report(cx)).ok();
                }),
        ),
    )
}

/// 要確認の 1 行。押すとそのブランチのコミットへ飛ぶ。
fn held_row(
    i: usize,
    branch: &str,
    ahead: u32,
    behind: u32,
    hold: &Hold,
    view: &WeakEntity<RepoView>,
) -> impl IntoElement {
    let view = view.clone();
    let target = branch.to_string();
    div()
        .id(("pull-held", i))
        .focusable()
        .tab_stop(true)
        .flex()
        .items_center()
        .gap(px(10.))
        .min_h(px(46.))
        .px(px(10.))
        .py(px(4.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(shade(0.06)))
        .focus_visible(|s| s.bg(shade(0.06)))
        .on_click(move |_, _, cx| {
            view.update(cx, |v, cx| {
                v.set_pull_report_open(false, cx);
                v.show_branch(&target, cx);
            })
            .ok();
        })
        .child(warning_icon())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .child(branch.to_string()),
                        )
                        .child(note(track_text(ahead, behind))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(text::pull_hold(hold)),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(hex(Palette::ACCENT))
                .child(text::SHOW_BRANCH),
        )
}

fn warning_icon() -> Div {
    div().flex_shrink_0().child(
        Icon::new(IconName::TriangleAlert)
            .small()
            .text_color(hex(Palette::WARNING)),
    )
}

fn section(title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(5.))
        .child(heading(title.into()).h(px(26.)).px(px(10.)))
}

fn heading(label: SharedString) -> Div {
    div()
        .flex()
        .items_center()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(hex(Palette::TEXT_DIM))
        .child(label)
}

fn plain_row(branch: &str, reason: String) -> Div {
    row()
        .h(px(26.))
        .px(px(10.))
        .child(name(branch.to_string().into()))
        .child(note(reason))
}

fn row() -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(10.))
        .text_sm()
}

/// ブランチ名など。入りきらないときは後ろを省く。
fn name(label: SharedString) -> Div {
    div().flex_1().min_w_0().truncate().child(label)
}

fn note(s: String) -> Div {
    div()
        .flex_shrink_0()
        .text_xs()
        .text_color(hex(Palette::TEXT_DIM))
        .child(s)
}

/// `↑2 ↓4`。取り込む側（↓）を目立たせる。
fn track(ahead: u32, behind: u32) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .justify_end()
        .gap(px(4.))
        .min_w(px(40.))
        .text_xs()
        .when(ahead > 0, |d| {
            d.child(
                div()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(format!("↑{ahead}")),
            )
        })
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(hex(Palette::ACCENT))
                .child(format!("↓{behind}")),
        )
}

fn track_text(ahead: u32, behind: u32) -> String {
    if ahead > 0 {
        format!("↑{ahead} ↓{behind}")
    } else {
        format!("↓{behind}")
    }
}
