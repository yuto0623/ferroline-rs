//! 元に戻す: ツールバーの矢印と最近の操作の一覧、戻す前の確認、途中で止まったときの帯。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::parse::short;
use crate::git::undo::{Kind, Lock, Log, Plan, Record, RefMove, Refusal, Reset, Settled, Undone};
use crate::git::{GitResult, Repo};
use crate::text;
use crate::ui::band::band;
use crate::ui::dialogs::{self, Confirm, MONO};
use crate::ui::repo_view::{RepoView, Selection};
use crate::ui::theme::{Palette, hex, hexa, lane_color};

const LIST_WIDTH: Pixels = px(400.);
const DIALOG_WIDTH: f32 = 560.;

impl RepoView {
    pub(super) fn set_undo_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.undo_open = open;
        cx.notify();
    }

    /// 次に戻せる操作を調べて、確認を出す。
    pub fn ask_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_undo_open(false, cx);
        let Some(record) = self.undo_log.next().cloned() else {
            return;
        };
        let id = record.id;
        self.run_op(
            text::UNDO_CHECK,
            window,
            cx,
            move |r| r.undo_plan(id),
            move |this, plan, window, cx| match plan {
                Ok(plan) => this.confirm_undo(plan, window, cx),
                Err(why) => this.refuse_undo(&record, why, window, cx),
            },
        );
    }

    fn confirm_undo(&mut self, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        let run = Self::with_self(cx);
        let id = plan.record.id;
        let what = plan.record.what.clone();
        let draft = matches!(what, Kind::Commit { .. })
            && !self.commit_message.read(cx).value().trim().is_empty();
        let mut dialog = Confirm::new(text::TITLE_UNDO, text::confirm_undo(&what))
            .width(DIALOG_WIDTH)
            .facts(text::undo_facts(&plan, draft))
            .ok(text::UNDO);
        if !plan.record.lost.is_empty() {
            dialog = dialog.warning(text::undo_lost(&plan.record.lost));
        }
        let (now, then) = sides(&plan);
        dialog
            .figure(move |_| compare(&now, &then).into_any_element())
            .open(window, cx, move |window, cx| {
                let what = what.clone();
                run(window, cx, &|this, window, cx| {
                    this.undo(&what, window, cx, move |r| r.undo(id));
                });
                true
            });
    }

    /// 戻せない理由を出す。スタッシュにしまえば戻せるなら、そのボタンを付ける。
    fn refuse_undo(
        &mut self,
        record: &Record,
        why: Refusal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = record.what.clone();
        let dialog =
            Confirm::new(text::TITLE_CANNOT_UNDO, text::undo_refused(&what, &why)).width(520.);
        let Refusal::WouldLose(loss) = &why else {
            let dialog = dialog.note(text::NOTHING_CHANGED);
            // プッシュしたあとは、打ち消すコミットを作る方法がある
            if let (Refusal::Published(_), Some(head)) = (&why, self.revertable_head()) {
                let run = Self::with_self(cx);
                return dialog
                    .ok(text::MAKE_REVERT)
                    .open(window, cx, move |window, cx| {
                        let (run, head) = (run.clone(), head.clone());
                        window.defer(cx, move |window, cx| {
                            run(window, cx, &|this, window, cx| {
                                this.ask_revert(head.clone(), window, cx)
                            })
                        });
                        true
                    });
            }
            return dialog.only_close().open(window, cx, |_, _| true);
        };
        let dialog = dialog.target(text::some_files(&loss.files)).danger_target();
        if !loss.can_stash {
            return dialog.note(text::UNDO_MOVE_FILES_HINT).only_close().open(
                window,
                cx,
                |_, _| true,
            );
        }
        let run = Self::with_self(cx);
        let id = record.id;
        dialog
            .note(text::UNDO_STASH_HINT)
            .ok(text::STASH_THEN_UNDO)
            .open(window, cx, move |window, cx| {
                let what = what.clone();
                run(window, cx, &|this, window, cx| {
                    this.undo(&what, window, cx, move |r| {
                        r.undo_with_stash(id, text::STASH_BEFORE_UNDO)
                    });
                });
                true
            });
    }

    fn undo<F>(&mut self, what: &Kind, window: &mut Window, cx: &mut Context<Self>, op: F)
    where
        F: FnOnce(&Repo) -> GitResult<Result<Undone, Refusal>> + Send + 'static,
    {
        let op = self.after_auto_fetch(op);
        let record = self.undo_log.next().cloned();
        self.run_op(
            &text::undo_op(what),
            window,
            cx,
            op,
            move |this, result, window, cx| match result {
                Ok(undone) => this.after_undo(undone, window, cx),
                // 確認を出している間に、外で変わったとき
                Err(why) => {
                    if let Some(record) = record {
                        this.refuse_undo(&record, why, window, cx);
                    }
                }
            },
        );
    }

    fn after_undo(&mut self, undone: Undone, window: &mut Window, cx: &mut Context<Self>) {
        let mut message_back = false;
        if let Some(message) = &undone.message
            && self.commit_message.read(cx).value().trim().is_empty()
        {
            message_back = true;
            self.commit_message
                .update(cx, |s, cx| s.set_value(message.clone(), window, cx));
            self.amend = matches!(undone.what, Kind::Amend { .. });
        }
        if matches!(undone.what, Kind::Commit { .. } | Kind::Amend { .. }) {
            self.selection = Some(Selection::Uncommitted);
            self.detail = None;
            self.comparison_base = None;
            self.compare_with = None;
            self.close_diff(cx);
        }
        if let Kind::RenameBranch { old, new } = &undone.what {
            let mut filter = self.filter.clone();
            filter.rename(new, old);
            self.set_filter(filter, cx);
        }
        let (title, detail) = text::undone(&undone, message_back);
        dialogs::notify_done(window, cx, title, detail);
    }

    /// 打ち消すコミットを作れる、今のコミット。マージのコミットは、どちらの側を残すかを
    /// 決めないと打ち消せないので除く。
    fn revertable_head(&self) -> Option<String> {
        let head = self.refs.head.as_ref()?;
        let commit = &self.commits[*self.index_of.get(head)?];
        (commit.parents.len() == 1).then(|| head.clone())
    }

    // ---- 途中で止まったとき ----

    pub(super) fn render_undo_band(&self, cx: &mut Context<Self>) -> Option<Div> {
        let record = self
            .undo_log
            .interrupted()
            .filter(|_| self.busy.is_none())?;
        let actions = div()
            .flex()
            .gap_2()
            .child(
                Button::new("undo-rollback")
                    .label(text::UNDO_ROLLBACK)
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.roll_back_undo(window, cx))),
            )
            .child(
                Button::new("undo-finish")
                    .label(text::UNDO_FINISH)
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(r) = this.undo_log.interrupted() {
                            let what = r.what.clone();
                            this.undo(&what, window, cx, |r| r.undo_finish());
                        }
                    })),
            );
        Some(band(
            IconName::TriangleAlert,
            text::undo_interrupted(&record.what),
            actions,
        ))
    }

    fn roll_back_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let op = self.after_auto_fetch(|r| r.undo_rollback());
        self.run_op(text::UNDO, window, cx, op, |_, settled, window, cx| {
            let message = match settled {
                Settled::Restored => text::UNDO_ROLLED_BACK,
                Settled::LeftAsIs => text::UNDO_LEFT_AS_IS,
            };
            dialogs::notify_success(window, cx, message);
        });
    }
}

// ---- ツールバーの矢印と一覧 ----

pub(super) fn render_button(
    view: Option<&Entity<RepoView>>,
    enabled: bool,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let icon = Icon::new(IconName::Undo2);
    let button = Button::new("undo")
        .icon(if enabled {
            icon.text_color(hex(Palette::ACCENT))
        } else {
            icon
        })
        .ghost()
        .disabled(!enabled)
        .tooltip(text::UNDO);
    let Some(view) = view else {
        return button.into_any_element();
    };
    let v = view.read(cx);
    let log = v.undo_log.clone();
    let can_revert = v.revertable_head().is_some();
    let (weak, on_open) = (view.downgrade(), view.downgrade());
    let max_height = window.viewport_size().height - px(200.);
    Popover::new("undo-popover")
        .trigger(button)
        .open(v.undo_open && enabled)
        .on_open_change(move |open, _, cx| {
            on_open.update(cx, |v, cx| v.set_undo_open(*open, cx)).ok();
        })
        .p_0()
        .content(move |_, _, _| log_list(&log, &weak, can_revert, max_height))
        .into_any_element()
}

fn log_list(log: &Log, view: &WeakEntity<RepoView>, can_revert: bool, max_height: Pixels) -> Div {
    let next = log.next().map(|r| r.id);
    let sent = log
        .records
        .iter()
        .position(|r| r.what.lock() == Some(Lock::Sent));
    let now = text::now_unix();
    let rows = log.records.iter().enumerate().map(|(i, r)| {
        let past = sent.is_some_and(|s| i > s);
        let (name, detail) = (text::undo_name(&r.what), text::undo_detail(&r.what));
        let action = if r.what.lock().is_some() {
            Some(locked_chip().into_any_element())
        } else if Some(r.id) == next {
            let view = view.clone();
            let ask = Button::new("ask-undo")
                .label(text::UNDO_ASK)
                .small()
                .primary()
                .on_click(move |_, window, cx| {
                    view.update(cx, |v, cx| v.ask_undo(window, cx)).ok();
                });
            Some(ask.into_any_element())
        } else {
            None
        };
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(5.))
            .when(i == 0, |d| d.bg(hexa(Palette::TEXT, 0.06)))
            .when(past, |d| d.opacity(0.5))
            .child(
                Icon::new(icon_of(&r.what))
                    .small()
                    .text_color(hex(if Some(r.id) == next {
                        Palette::ACCENT
                    } else {
                        Palette::TEXT_DIM
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .text_sm()
                            .child(div().font_weight(FontWeight::BOLD).child(name))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(hex(Palette::TEXT_FAINT))
                                    .child(text::format_relative(r.time, now)),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(hex(Palette::TEXT_DIM))
                            .child(detail),
                    ),
            )
            .children(action)
    });
    let list = div()
        .id("undo-list")
        .flex()
        .flex_col()
        .max_h(max_height)
        .overflow_y_scroll()
        .children(rows);
    let hint = |s: &'static str| {
        div()
            .px(px(10.))
            .pt(px(6.))
            .pb(px(4.))
            .text_xs()
            .text_color(hex(Palette::TEXT_FAINT))
            .child(s)
    };
    let foot = if log.records.is_empty() {
        hint(text::UNDO_EMPTY)
    } else if next.is_none() && sent.is_some() {
        let view = view.clone();
        div()
            .mt(px(6.))
            .mx(px(4.))
            .mb(px(4.))
            .p(px(10.))
            .rounded(px(6.))
            .bg(hex(Palette::SUBTLE))
            .text_xs()
            .text_color(hex(Palette::TEXT_DIM))
            .child(text::UNDO_SENT)
            .when(can_revert, |d| {
                d.child(
                    // ボタンは幅いっぱいに広がると字が真ん中に寄るので、中身の幅のまま左に置く
                    div().flex().child(
                        Button::new("undo-revert")
                            .label(text::MAKE_REVERT)
                            .link()
                            .xsmall()
                            .px_0()
                            .text_color(hex(Palette::ACCENT))
                            .on_click(move |_, window, cx| {
                                view.update(cx, |v, cx| {
                                    v.set_undo_open(false, cx);
                                    if let Some(head) = v.revertable_head() {
                                        v.ask_revert(head, window, cx);
                                    }
                                })
                                .ok();
                            }),
                    ),
                )
            })
    } else {
        hint(text::UNDO_ONE_BY_ONE)
    };
    div()
        .w(LIST_WIDTH)
        .p(px(6.))
        .child(
            div()
                .px(px(10.))
                .pt(px(4.))
                .pb(px(6.))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hex(Palette::TEXT_DIM))
                .child(text::UNDO_HEADING),
        )
        .child(list)
        .child(foot)
}

fn locked_chip() -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(5.))
        .border_1()
        .border_color(hex(Palette::FLOAT_BORDER))
        .text_xs()
        .text_color(hex(Palette::TEXT_DIM))
        .child(Icon::new(IconName::Lock).xsmall())
        .child(text::UNDO_LOCKED)
}

fn icon_of(k: &Kind) -> IconName {
    match k {
        Kind::Commit { .. }
        | Kind::Amend { .. }
        | Kind::CherryPick { .. }
        | Kind::Revert { .. }
        | Kind::Reset { .. } => IconName::GitCommitHorizontal,
        Kind::Merge { .. } | Kind::Rebase { .. } => IconName::GitMerge,
        Kind::Pull { .. } | Kind::PullAll => IconName::ArrowDownToLine,
        Kind::Push { .. } | Kind::PushTag { .. } | Kind::DeleteRemoteBranch { .. } => {
            IconName::ArrowUpFromLine
        }
        Kind::Checkout { .. }
        | Kind::CreateBranch { .. }
        | Kind::RenameBranch { .. }
        | Kind::DeleteBranch { .. } => IconName::GitBranch,
        Kind::CreateTag { .. } | Kind::DeleteTag { .. } => IconName::Tag,
        Kind::Stash { .. } | Kind::DropStash { .. } | Kind::ApplyStash { .. } => IconName::Archive,
        Kind::Discard { .. } => IconName::X,
        Kind::Tidy { .. } => IconName::ListTree,
    }
}

// ---- 「今」と「戻したあと」の図 ----

/// 図の 1 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Line {
    Commit(String),
    /// ステージ済みの内容（点線の丸）
    Staged(String),
    Named {
        icon: IconName,
        name: String,
        hash: String,
    },
    Text(String),
}

/// 確認の図に出す「今」と「戻したあと」。
fn sides(p: &Plan) -> (Vec<Line>, Vec<Line>) {
    let r = &p.record;
    let named = |icon: IconName, name: &str, hash: &str| Line::Named {
        icon,
        name: name.into(),
        hash: short(hash).into(),
    };
    let gone = |name: &str| Line::Text(text::does_not_exist(name));
    let only_ref = r.refs.first();
    let hash = |f: fn(&RefMove) -> &Option<String>| {
        only_ref.and_then(|m| f(m).clone()).unwrap_or_default()
    };
    let (before, after) = (hash(|m| &m.before), hash(|m| &m.after));
    let branch = IconName::GitBranch;
    let place = |p: &crate::git::undo::Place| match (&p.branch, &p.commit) {
        (Some(b), c) => named(
            IconName::GitBranch,
            b.strip_prefix("refs/heads/").unwrap_or(b),
            c.as_deref().unwrap_or_default(),
        ),
        (None, c) => named(
            IconName::GitCommitHorizontal,
            "HEAD",
            c.as_deref().unwrap_or_default(),
        ),
    };
    match &r.what {
        Kind::DeleteBranch { name } => (vec![gone(name)], vec![named(branch, name, &before)]),
        Kind::DeleteTag { name } => (vec![gone(name)], vec![named(IconName::Tag, name, &before)]),
        Kind::CreateBranch { name } => {
            let then = match r.before.branch == r.after.branch {
                true => gone(name),
                false => place(&r.before),
            };
            (vec![named(branch, name, &after)], vec![then])
        }
        Kind::CreateTag { name } => (vec![named(IconName::Tag, name, &after)], vec![gone(name)]),
        Kind::RenameBranch { old, new } => (
            vec![named(IconName::GitBranch, new, "")],
            vec![named(IconName::GitBranch, old, "")],
        ),
        Kind::Checkout { .. } => (vec![place(&r.after)], vec![place(&r.before)]),
        Kind::Stash { message } => (
            vec![Line::Text(text::in_stash(message))],
            vec![Line::Text(text::BACK_IN_FILES.into())],
        ),
        Kind::DropStash { message } => (
            vec![Line::Text(text::not_in_stash(message))],
            vec![Line::Text(text::in_stash(message))],
        ),
        Kind::PullAll => {
            let of = |f: fn(&RefMove) -> &Option<String>| {
                let mut v: Vec<Line> = r
                    .refs
                    .iter()
                    .take(3)
                    .map(|m| {
                        let name = m.name.strip_prefix("refs/heads/").unwrap_or(&m.name);
                        named(
                            IconName::GitBranch,
                            name,
                            f(m).as_deref().unwrap_or_default(),
                        )
                    })
                    .collect();
                if r.refs.len() > 3 {
                    v.push(Line::Text(text::and_more(r.refs.len() - 3)));
                }
                v
            };
            (of(|m| &m.after), of(|m| &m.before))
        }
        what => {
            // 違うコミットを 2 件までと、その下の 1 件を出す
            let list = |all: &[crate::git::undo::PlanCommit], n: usize| -> Vec<Line> {
                let shown = all.iter().take(n.min(2) + 1);
                shown.map(|c| Line::Commit(c.subject.clone())).collect()
            };
            let (mut now, mut then) = (list(&p.now, p.leaving), list(&p.then, p.returning));
            if matches!(what, Kind::Merge { squash: true, .. }) {
                now.insert(0, Line::Staged(text::MERGED_STAGED.into()));
            }
            if !p.staged.is_empty() {
                then.insert(0, Line::Staged(text::staged_again(&p.staged)));
            }
            if matches!(
                what,
                Kind::Reset {
                    mode: Reset::Mixed | Reset::Hard,
                    ..
                }
            ) && p.leaving == 0
                && p.returning == 0
            {
                now = vec![Line::Text(text::AFTER_RESET.into())];
                then = vec![Line::Text(text::BACK_IN_FILES.into())];
            }
            if then.is_empty() {
                then.push(Line::Text(text::NO_COMMITS.into()));
            }
            (now, then)
        }
    }
}

fn compare(now: &[Line], then: &[Line]) -> Div {
    let side = |title: &'static str, lines: &[Line]| {
        div()
            .flex_1()
            .min_w_0()
            .p(px(12.))
            .rounded(px(6.))
            .border_1()
            .border_color(hex(Palette::BORDER))
            .child(
                div()
                    .pb(px(6.))
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(title),
            )
            .children(mini_graph(lines))
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(side(text::UNDO_NOW, now))
        .child(
            Icon::new(IconName::ArrowRight)
                .small()
                .text_color(hex(Palette::TEXT_DIM)),
        )
        .child(side(text::UNDO_THEN, then))
}

/// 小さなグラフ。上が新しい。
fn mini_graph(lines: &[Line]) -> Vec<Div> {
    const ROW: f32 = 28.;
    let is_node = |l: Option<&Line>| matches!(l, Some(Line::Commit(_) | Line::Staged(_)));
    let row = |i: usize, l: &Line| {
        let base = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(ROW))
            .text_sm();
        let name = |s: &str| div().flex_1().min_w_0().truncate().child(s.to_string());
        match l {
            Line::Commit(s) | Line::Staged(s) => {
                let staged = matches!(l, Line::Staged(_));
                base.child(node(staged, is_node(lines.get(i + 1)), ROW))
                    .child(name(s).when(staged, |d| d.text_color(hex(Palette::TEXT_DIM))))
            }
            Line::Named {
                icon,
                name: n,
                hash,
            } => base
                .gap(px(7.))
                .child(Icon::new(*icon).xsmall())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::BOLD)
                        .child(n.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(MONO)
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(hash.clone()),
                ),
            Line::Text(s) => base.child(name(s).text_color(hex(Palette::TEXT_DIM))),
        }
    };
    lines.iter().enumerate().map(|(i, l)| row(i, l)).collect()
}

/// グラフの丸と、下の丸へつなぐ線。
pub(super) fn node(dashed: bool, line_below: bool, row: f32) -> Div {
    const R: f32 = 14.;
    let color = lane_color(0);
    div()
        .relative()
        .flex_shrink_0()
        .size(px(R))
        .child(
            div()
                .size_full()
                .rounded_full()
                .border_2()
                .map(|d| match dashed {
                    true => d.border_dashed().border_color(hex(Palette::TEXT_DIM)),
                    false => d.border_color(color),
                }),
        )
        .when(line_below, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(R / 2. - 1.))
                    .top(px(R))
                    .w(px(2.))
                    .h(px(row - R))
                    .bg(color),
            )
        })
}
