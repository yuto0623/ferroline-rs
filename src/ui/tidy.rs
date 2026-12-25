//! コミットの整理: 一覧の場所に出す並べ替えの画面、右に出す「整理したあと」、始める前の確認、
//! 途中で止まったときの続け方。

use std::cell::Cell;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::tidy::{
    Below, Step, TidyAt, TidyBack, TidyCommit, TidyEnd, TidyPlan, TidyRange, TidyRefusal,
};
use crate::git::{GitResult, RefKind, RefLabel, Repo};
use crate::text;
use crate::ui::band::band;
use crate::ui::dialogs::{self, Confirm, Opt};
use crate::ui::repo_view::{RepoView, Selection};
use crate::ui::theme::{Palette, hex, hexa, lane_color};
use crate::ui::undo::node;

const ROW: f32 = 46.;
const ACTION_WIDTH: f32 = 142.;
/// 一覧がこれより狭ければ、日時を出さない
const NARROW: f32 = 620.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Keep,
    Reword,
    Fold,
    Drop,
}

impl Act {
    const ALL: [Act; 4] = [Act::Keep, Act::Reword, Act::Fold, Act::Drop];

    fn label(self) -> &'static str {
        match self {
            Act::Keep => text::TIDY_KEEP,
            Act::Reword => text::TIDY_REWORD,
            Act::Fold => text::TIDY_FOLD,
            Act::Drop => text::TIDY_DROP,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Act::Keep => IconName::Check,
            Act::Reword => IconName::Pencil,
            Act::Fold => IconName::GitMerge,
            Act::Drop => IconName::X,
        }
    }
}

struct Row {
    commit: TidyCommit,
    act: Act,
    /// 直したメッセージ。書き直しを選ぶと作り、ほかを選んでも残しておく
    message: Option<Entity<TextareaState>>,
    _changed: Option<Subscription>,
}

impl Row {
    fn new(commit: TidyCommit) -> Row {
        Row {
            commit,
            act: Act::Keep,
            message: None,
            _changed: None,
        }
    }

    fn text(&self, cx: &App) -> String {
        match (&self.message, self.act) {
            (Some(m), Act::Reword) => m.read(cx).value().trim().to_string(),
            _ => self.commit.message.clone(),
        }
    }

    fn step(&self, cx: &App) -> Step {
        match self.act {
            Act::Keep => Step::Keep,
            Act::Fold => Step::Fold,
            Act::Drop => Step::Drop,
            Act::Reword => {
                let text = self.text(cx);
                match text == self.commit.message.trim() {
                    true => Step::Keep,
                    false => Step::Reword(text),
                }
            }
        }
    }
}

/// 整理している途中の並び。確認で決めるまで、リポジトリは何も変わらない。
pub struct Tidy {
    range: TidyRange,
    /// 並べ替えられる行。新しい順
    rows: Vec<Row>,
    /// プッシュ済みのコミットも並べ替えられるようにした
    open: bool,
    /// つまんでいる行のハッシュ
    grabbed: Option<String>,
    scroll: ScrollHandle,
    /// 並べ替えてから、まだ描き直していない（`scroll` が覚えている行の位置が古い）
    stale: Cell<bool>,
}

/// 整理したあとの 1 件。`rows` の番号で持つ。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    row: usize,
    /// まとめて入る行
    folded: usize,
}

/// 整理したあとの並び（新しい順）。
fn outcome(acts: &[Act]) -> Vec<Outcome> {
    let mut out: Vec<Outcome> = Vec::new();
    for (row, act) in acts.iter().enumerate().rev() {
        match (act, out.last_mut()) {
            (Act::Drop, _) => {}
            (Act::Fold, Some(below)) => below.folded += 1,
            _ => out.push(Outcome { row, folded: 0 }),
        }
    }
    out.reverse();
    out
}

/// まとめる先が下にないものは「そのまま」にする。
fn settle(acts: &mut [Act]) {
    for act in acts.iter_mut().rev() {
        match act {
            Act::Drop => {}
            Act::Fold => {
                *act = Act::Keep;
                break;
            }
            _ => break,
        }
    }
}

impl Tidy {
    fn new(range: TidyRange) -> Tidy {
        let rows = range.commits[..range.published].iter().cloned();
        Tidy {
            rows: rows.map(Row::new).collect(),
            // 全部がプッシュ済みでも、初めは鍵をかけておく
            open: false,
            grabbed: None,
            scroll: ScrollHandle::new(),
            stale: Cell::new(false),
            range,
        }
    }

    fn acts(&self) -> Vec<Act> {
        self.rows.iter().map(|r| r.act).collect()
    }

    fn settle(&mut self) {
        let mut acts = self.acts();
        settle(&mut acts);
        for (row, act) in self.rows.iter_mut().zip(acts) {
            row.act = act;
        }
    }

    fn steps(&self, cx: &App) -> Vec<(String, Step)> {
        let steps = self.rows.iter();
        steps.map(|r| (r.commit.hash.clone(), r.step(cx))).collect()
    }

    /// 書き換わるコミットのうち、いちばん古いものまでの数。0 なら何も変わらない。
    fn changed(&self, cx: &App) -> usize {
        let steps = self.steps(cx);
        let changed = steps
            .iter()
            .zip(&self.range.commits)
            .rposition(|((hash, step), was)| *step != Step::Keep || *hash != was.hash)
            .map_or(0, |i| i + 1);
        // いちばん下がまとまる先も変わる
        let next = match steps.get(changed.wrapping_sub(1)) {
            Some((_, Step::Fold)) => 1,
            Some((_, Step::Drop)) => {
                let above = steps[..changed].iter().rev().find(|s| s.1 != Step::Drop);
                usize::from(above.is_some_and(|s| s.1 == Step::Fold))
            }
            _ => 0,
        };
        (changed + next).min(steps.len())
    }

    /// 書き換わる、プッシュ済みのコミットの数。
    fn published(&self, cx: &App) -> usize {
        self.changed(cx).saturating_sub(self.range.published)
    }

    fn dropped(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.act == Act::Drop)
    }

    pub(super) fn matches(&self, head: Option<&str>, branch: Option<&str>) -> bool {
        head == Some(&self.range.head) && branch == Some(&self.range.branch)
    }

    /// `from` の行を `to` の位置へ動かす。
    fn move_row(&mut self, from: usize, to: usize) {
        let row = self.rows.remove(from);
        self.rows.insert(to, row);
        self.settle();
    }

    /// 前に描いたときの、窓の中での行の位置。
    fn row_bounds(&self, row: usize) -> Option<Bounds<Pixels>> {
        let mut bounds = self.scroll.bounds_for_item(row)?;
        bounds.origin += self.scroll.offset();
        Some(bounds)
    }

    /// つまんだ行を、今の指の高さに合わせて動かす。1 行ずつ入れ替える。
    fn drag_to(&mut self, y: Pixels) -> bool {
        let Some(from) = self
            .grabbed
            .as_ref()
            .and_then(|h| self.rows.iter().position(|r| r.commit.hash == *h))
        else {
            return false;
        };
        if self.stale.get() {
            return false;
        }
        let past = |i: usize| self.row_bounds(i).map(|b| b.center().y);
        let to = if from > 0 && past(from - 1).is_some_and(|mid| y < mid) {
            from - 1
        } else if from + 1 < self.rows.len() && past(from + 1).is_some_and(|mid| y > mid) {
            from + 1
        } else {
            return false;
        };
        self.move_row(from, to);
        self.stale.set(true);
        true
    }
}

impl RepoView {
    // ---------------------------------------------------------------
    // 始める・やめる
    // ---------------------------------------------------------------

    /// `hash` から上のコミットを整理する画面を開く。
    pub fn ask_tidy(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op(
            text::TIDY_CHECK,
            window,
            cx,
            move |r| r.tidy_range(&hash),
            |this, range, window, cx| match range {
                Ok(range) => {
                    this.close_diff(cx);
                    this.tidy = Some(Tidy::new(range));
                    this.tidy_closed = false;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
                Err(why) => refuse(&why, window, cx),
            },
        );
    }

    pub fn close_tidy(&mut self, cx: &mut Context<Self>) {
        self.tidy = None;
        cx.emit(crate::ui::repo_view::RepoViewEvent::Changed);
        cx.notify();
    }

    /// Esc を押したとき。並べ替えなどをしたあとは、うっかり消さないよう閉じない。
    pub fn dismiss_tidy(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(t) = &self.tidy else { return false };
        if t.changed(cx) == 0 {
            self.close_tidy(cx);
        }
        true
    }

    /// 読み直したら、ブランチが外で動いていた。古い並びのまま整理しない。
    pub(super) fn close_stale_tidy(&mut self) {
        // 整理を実行している間は、この整理がブランチを動かしている
        if self.busy.is_some() {
            return;
        }
        let (head, branch) = (self.refs.head.as_deref(), self.refs.head_branch.as_deref());
        let stale = |t: &Tidy| !t.matches(head, branch) || self.in_progress.is_some();
        if self.tidy.as_ref().is_some_and(stale) {
            self.tidy = None;
            self.tidy_closed = true;
        }
    }

    fn set_act(&mut self, hash: &str, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &mut self.tidy else { return };
        let Some(row) = t.rows.iter_mut().find(|r| r.commit.hash == hash) else {
            return;
        };
        row.act = act;
        if act == Act::Reword {
            if row.message.is_none() {
                let text = row.commit.message.clone();
                let state = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 8)
                        .default_value(text)
                });
                row._changed = Some(cx.subscribe(&state, |_, _, _: &InputEvent, cx| cx.notify()));
                row.message = Some(state);
            }
            if let Some(m) = &row.message {
                m.update(cx, |m, cx| m.focus(window, cx));
            }
        }
        t.settle();
        cx.notify();
    }

    fn shift_row(&mut self, hash: &str, down: bool, cx: &mut Context<Self>) {
        let Some(t) = &mut self.tidy else { return };
        let Some(from) = t.rows.iter().position(|r| r.commit.hash == hash) else {
            return;
        };
        let to = if down { from + 1 } else { from.wrapping_sub(1) };
        if to < t.rows.len() {
            t.move_row(from, to);
            cx.notify();
        }
    }

    /// プッシュ済みのコミットの鍵を外す。
    fn open_published(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &mut self.tidy else { return };
        t.open = true;
        let more = t.range.commits[t.range.published..].iter().cloned();
        t.rows.extend(more.map(Row::new));
        cx.notify();
    }

    fn confirm_tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.tidy else { return };
        let (from, to) = (t.rows.len(), outcome(&t.acts()).len());
        let plan = TidyPlan {
            head: t.range.head.clone(),
            items: t.steps(cx),
            published_ok: t.published(cx) > 0,
        };
        let empty = |r: &Row| r.act != Act::Drop && r.text(cx).trim().is_empty();
        if t.rows.iter().any(empty) {
            return refuse(&TidyRefusal::EmptyMessage, window, cx);
        }
        let (published, dropped) = (t.published(cx), t.dropped().count());
        let mut facts = Vec::new();
        if published == 0 {
            facts.push(text::TIDY_ONLY_MINE.to_string());
        }
        facts.push(text::TIDY_CAN_UNDO.to_string());
        let mut dialog = Confirm::new(
            text::TITLE_TIDY,
            text::confirm_tidy(&t.range.branch, from, to),
        )
        .width(520.)
        .facts(facts)
        .ok(text::TIDY_RUN);
        if dropped > 0 {
            dialog = dialog.warning(text::tidy_drops(dropped));
        }
        if published > 0 {
            dialog = dialog
                .target(text::tidy_published_target(&t.range.branch, published))
                .figure(|_| {
                    let why = text::TIDY_REWRITES_WHY.map(|s| div().child(s));
                    warn_note(text::TIDY_REWRITES.into())
                        .mt_0()
                        .children(why)
                        .into_any_element()
                })
                .agree(Opt::new(text::TIDY_AGREE, false))
                .danger();
        }
        let run = Self::with_self(cx);
        dialog.open(window, cx, move |window, cx| {
            let plan = plan.clone();
            run(window, cx, &|this, window, cx| {
                let plan = plan.clone();
                this.run_tidy(text::TIDY_OP, window, cx, move |r| r.tidy(&plan));
            });
            true
        });
    }

    fn run_tidy<F>(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>, op: F)
    where
        F: FnOnce(&Repo) -> GitResult<Result<TidyEnd, TidyRefusal>> + Send + 'static,
    {
        let op = self.after_auto_fetch(op);
        if self.busy.is_some() {
            return dialogs::notify_error(window, cx, text::BUSY);
        }
        self.run_op_now(what, window, cx, op, |this, end, window, cx| match end {
            Err(why) => refuse(&why, window, cx),
            Ok(TidyEnd::Done {
                from,
                to,
                left_in_stash,
                ..
            }) => {
                this.tidy = None;
                let detail = match left_in_stash {
                    true => format!("{}\n{}", text::TIDY_DONE, text::TIDY_LEFT_IN_STASH),
                    false => text::TIDY_DONE.to_string(),
                };
                dialogs::notify_done(window, cx, text::tidied(from, to), detail);
            }
            Ok(TidyEnd::Stopped(why)) => {
                this.tidy = None;
                this.selection = Some(Selection::Uncommitted);
                this.detail = None;
                this.compare_with = None;
                this.comparison_base = None;
                this.close_diff(cx);
                match why {
                    Some(e) => dialogs::show_git_error(window, cx, text::TIDY_STOPPED, &e),
                    None => dialogs::notify_error(window, cx, text::TIDY_CONFLICTED),
                }
            }
        });
    }

    // ---------------------------------------------------------------
    // 止まったあと
    // ---------------------------------------------------------------

    pub(super) fn continue_tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_tidy(text::TIDY_CONTINUE_OP, window, cx, |r| r.tidy_continue());
    }

    pub(super) fn ask_skip_tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TidyAt::Stopped { subject, .. }) = self.tidy_progress.as_ref().map(|t| &t.at)
        else {
            return;
        };
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_SKIP, text::TIDY_CONFIRM_SKIP)
            .target(subject.clone())
            .ok(text::SKIP_COMMIT)
            .danger()
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, window, cx| {
                    this.run_tidy(text::SKIP_COMMIT, window, cx, |r| r.tidy_skip());
                });
                true
            });
    }

    pub(super) fn ask_abort_tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_ABORT_TIDY, text::TIDY_CONFIRM_ABORT)
            .ok(text::TIDY_ABORT)
            .danger()
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, window, cx| this.abort_tidy(window, cx));
                true
            });
    }

    fn abort_tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let op = self.after_auto_fetch(|r| r.tidy_abort());
        self.run_op(
            text::TIDY_ABORT_OP,
            window,
            cx,
            op,
            |_, back, window, cx| {
                let (title, stash) = match back {
                    TidyBack::Restored { left_in_stash } => (text::TIDY_RESTORED, left_in_stash),
                    TidyBack::LeftAsIs { left_in_stash } => (text::TIDY_LEFT_AS_IS, left_in_stash),
                };
                match stash {
                    true => dialogs::notify_done(
                        window,
                        cx,
                        title.into(),
                        text::TIDY_CHANGES_IN_STASH.into(),
                    ),
                    false => dialogs::notify_success(window, cx, title),
                }
            },
        );
    }

    /// 整理の途中でアプリが閉じたときと、整理の画面を閉じたことを知らせる帯。
    pub(super) fn render_tidy_band(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.tidy_closed {
            let close = Button::new("tidy-closed")
                .label(text::CLOSE)
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tidy_closed = false;
                    cx.notify();
                }));
            return Some(band(IconName::Info, text::TIDY_CLOSED, close));
        }
        let p = self
            .tidy_progress
            .as_ref()
            .filter(|_| self.busy.is_none())?;
        let TidyAt::Broken { can_continue } = p.at else {
            return None;
        };
        let abort = Button::new("tidy-abort")
            .label(text::TIDY_ABORT)
            .small()
            .on_click(cx.listener(|this, _, window, cx| this.ask_abort_tidy(window, cx)));
        let actions = div()
            .flex()
            .gap_2()
            .child(match can_continue {
                true => abort,
                false => abort.primary(),
            })
            .when(can_continue, |d| {
                d.child(
                    Button::new("tidy-continue")
                        .label(text::UNDO_FINISH)
                        .small()
                        .primary()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.continue_tidy(window, cx)),
                        ),
                )
            });
        let message = text::tidy_interrupted(&p.branch);
        Some(band(IconName::TriangleAlert, message, actions))
    }

    // ---------------------------------------------------------------
    // 画面
    // ---------------------------------------------------------------

    /// 整理の画面を開いているか（その間は、ほかの操作を始められない）。
    pub fn is_tidying(&self) -> bool {
        self.tidy.is_some()
    }

    pub(super) fn render_tidy_list(&self, width: f32, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.tidy.as_ref()?;
        let narrow = width < NARROW;
        let idle = self.busy.is_none();
        let ready = idle && t.changed(cx) > 0 && !outcome(&t.acts()).is_empty();
        let title = text::tidying(&t.range.branch);
        let bold = title.len();
        let strong = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let hint = HighlightStyle {
            color: Some(hex(Palette::TEXT_DIM)),
            ..Default::default()
        };
        let full = format!("{title}　{}", text::TIDY_HINT);
        let all = full.len();
        let body = div()
            .truncate()
            .child(StyledText::new(full).with_highlights([(0..bold, strong), (bold..all, hint)]));
        let actions = div()
            .flex()
            .gap_2()
            .child(
                Button::new("tidy-close")
                    .label(text::TIDY_CLOSE)
                    .small()
                    .ghost()
                    .disabled(!idle)
                    .on_click(cx.listener(|this, _, _, cx| this.close_tidy(cx))),
            )
            .child(
                Button::new("tidy-ask")
                    .label(text::TIDY_ASK)
                    .small()
                    .primary()
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_tidy(window, cx))),
            );

        t.stale.set(false);
        let rows: Vec<AnyElement> = (0..t.rows.len())
            .map(|i| self.render_tidy_row(t, i, narrow, idle, cx))
            .collect();
        let locked = &t.range.commits[t.range.published..];
        let list = div()
            .id("tidy-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&t.scroll)
            .children(rows)
            .when(!t.open && !locked.is_empty(), |d| {
                d.child(self.render_published_line(idle, cx))
                    .children(locked.iter().map(|c| render_locked(c, narrow)))
            })
            .child(render_end(t.range.below));
        let list = div()
            .flex()
            .flex_col()
            .size_full()
            .child(band(IconName::ListTree, body, actions).min_h(px(48.)))
            .child(list)
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some(t) = &mut this.tidy else { return };
                if t.grabbed.is_none() {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    t.grabbed = None;
                    return cx.notify();
                }
                // 端まで来たら、続きが見えるように流す
                let view = t.scroll.bounds();
                let step = if ev.position.y < view.top() + px(24.) {
                    px(12.)
                } else if ev.position.y > view.bottom() - px(24.) {
                    px(-12.)
                } else {
                    px(0.)
                };
                if step != px(0.) {
                    let mut at = t.scroll.offset();
                    at.y = (at.y + step).clamp(-t.scroll.max_offset().y, px(0.));
                    t.scroll.set_offset(at);
                }
                if t.drag_to(ev.position.y) || step != px(0.) {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(t) = &mut this.tidy
                        && t.grabbed.take().is_some()
                    {
                        cx.notify();
                    }
                }),
            );
        Some(list)
    }

    fn render_tidy_row(
        &self,
        t: &Tidy,
        i: usize,
        narrow: bool,
        idle: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = &t.rows[i];
        let hash = row.commit.hash.clone();
        let id = |name: &str| SharedString::from(format!("{name}-{hash}"));
        let grabbed = t.grabbed.as_ref() == Some(&hash);
        let grip = div()
            .id(id("tidy-grip"))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .w(px(20.))
            .h(px(30.))
            .rounded(px(4.))
            .text_color(hex(Palette::TEXT_FAINT))
            .cursor(match grabbed {
                true => CursorStyle::ClosedHand,
                false => CursorStyle::OpenHand,
            })
            .hover(|s| s.bg(hex(Palette::RAISED)).text_color(hex(Palette::TEXT)))
            .child(Icon::new(IconName::GripVertical).small())
            .when(idle, |d| {
                let hash = hash.clone();
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(t) = &mut this.tidy {
                            t.grabbed = Some(hash.clone());
                            cx.notify();
                        }
                    }),
                )
            });

        let act = row.act;
        let tone = match act {
            Act::Keep => Palette::TEXT,
            Act::Drop => Palette::DANGER,
            _ => Palette::ACCENT,
        };
        let below = &t.rows[i + 1..];
        let can_fold = below.iter().any(|r| r.act != Act::Drop);
        let (up, down) = (i > 0, i + 1 < t.rows.len());
        let view = cx.entity().downgrade();
        let menu_hash = hash.clone();
        let choose = Button::new(id("tidy-act"))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(6.))
                    .text_color(hex(tone))
                    .child(Icon::new(act.icon()).xsmall())
                    .child(act.label()),
            )
            .child(Icon::new(IconName::ChevronDown).xsmall())
            .small()
            .outline()
            .w(px(ACTION_WIDTH))
            .disabled(!idle)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                act_menu(menu, &view, &menu_hash, act, can_fold, up, down)
            });

        let color = lane_color(0);
        let subject = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .when(act == Act::Drop, |d| {
                d.line_through().text_color(hex(Palette::TEXT_FAINT))
            })
            .when(act == Act::Fold, |d| d.text_color(hex(Palette::TEXT_DIM)))
            .child(row.commit.subject.clone());
        let message = match (&row.message, act) {
            (Some(m), Act::Reword) => div()
                .flex_1()
                .min_w_0()
                .py(px(6.))
                .child(Textarea::new(m).disabled(!idle))
                .into_any_element(),
            (_, Act::Fold) => div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .pl(px(18.))
                .child(
                    Icon::new(IconName::CornerDownLeft)
                        .xsmall()
                        .text_color(hex(Palette::ACCENT)),
                )
                .child(subject)
                .into_any_element(),
            _ => subject.into_any_element(),
        };
        line_base()
            .id(id("tidy-row"))
            .bg(match grabbed {
                true => hexa(Palette::ACCENT, 0.12),
                false => hex(Palette::BG),
            })
            .child(grip)
            .child(choose)
            .child(author_circle(&row.commit.author, color))
            .child(message)
            .when(!narrow, |d| d.child(date(row.commit.time)))
            .into_any_element()
    }

    /// 「ここから下はプッシュ済み」の行。
    fn render_published_line(&self, idle: bool, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .min_h(px(40.))
            .px(px(12.))
            .py(px(5.))
            .bg(hex(Palette::SUBTLE))
            .border_b_1()
            .border_color(hex(Palette::BORDER))
            .text_size(px(13.))
            .text_color(hex(Palette::TEXT_DIM))
            .child(Icon::new(IconName::ArrowUpFromLine).xsmall())
            .child(div().flex_1().min_w(px(240.)).child(text::TIDY_PUBLISHED))
            .child(
                Button::new("tidy-open-published")
                    .label(text::TIDY_OPEN_PUBLISHED)
                    .link()
                    .small()
                    .px_0()
                    .text_color(hex(Palette::ACCENT))
                    .disabled(!idle)
                    .on_click(cx.listener(|this, _, _, cx| this.open_published(cx))),
            )
    }

    /// 整理できる範囲のすぐ下のコミット。
    fn commit_below(&self, t: &Tidy) -> Option<&str> {
        let last = &self.commits[*self.index_of.get(&t.range.commits.last()?.hash)?];
        let below = self.index_of.get(last.parents.first()?)?;
        Some(&self.commits[*below].subject)
    }

    /// 右パネルに出す「整理したあと」。
    pub(super) fn render_tidy_preview(&self, cx: &App) -> Option<Div> {
        let t = self.tidy.as_ref()?;
        let out = outcome(&t.acts());
        let row = |o: &Outcome| {
            let r = &t.rows[o.row];
            let text = r.text(cx);
            let subject = text.lines().next().unwrap_or_default().to_string();
            let reworded = matches!(r.step(cx), Step::Reword(_));
            preview_line(subject, true)
                .when(o.folded > 0, |d| {
                    d.child(chip(text::tidy_folded(o.folded), true))
                })
                .when(reworded, |d| {
                    d.child(chip(text::TIDY_REWORDED.into(), false))
                })
        };
        // 変わらないコミットのうち、いちばん上のもの
        let base = match t.range.commits.get(t.rows.len()) {
            Some(c) => {
                let mut labels = self.refs.labels_for(&c.hash);
                let remote = labels.find(|l| is_remote(l));
                let name = remote.map_or_else(|| c.subject.clone(), |l| l.name.clone());
                Some(text::tidy_unchanged_below(&name))
            }
            None => self.commit_below(t).map(str::to_string),
        };
        let dropped: Vec<&str> = t.dropped().map(|r| r.commit.subject.as_str()).collect();
        // ほかのブランチやタグは、元のコミットを指したままになる
        let touched = &t.range.commits[..t.changed(cx)];
        let others: Vec<String> = touched
            .iter()
            .flat_map(|c| self.refs.labels_for(&c.hash))
            .filter(|l| !is_remote(l) && Some(l.name.as_str()) != self.current_branch())
            .map(|l| l.name.clone())
            .collect();
        let mut notes = Vec::new();
        if !dropped.is_empty() {
            let what = text::tidy_dropping_what(&dropped);
            notes.push(warn_note(text::tidy_dropping(dropped.len())).child(what));
        }
        if !t.rows.is_empty() && out.is_empty() {
            notes.push(note().child(text::TIDY_NOT_ALL));
        }
        if t.published(cx) > 0 {
            let note = warn_note(text::TIDY_HAS_PUBLISHED.into());
            notes.push(note.child(text::TIDY_HAS_PUBLISHED_WHY));
        }
        let mut rest = Vec::new();
        if t.range.uncommitted > 0 {
            rest.push(text::tidy_sets_aside(t.range.uncommitted));
        }
        if !others.is_empty() {
            rest.push(text::tidy_other_refs(&others));
        }
        rest.push(text::TIDY_UNDO_LATER.to_string());
        notes.push(note().children(rest.into_iter().map(|s| div().child(s))));
        let lines = div()
            .flex()
            .flex_col()
            .mt(px(8.))
            .children(out.iter().map(row))
            .children(base.map(|s| preview_line(s, false).text_color(hex(Palette::TEXT_FAINT))));
        if t.rows.is_empty() {
            let nothing = div().text_sm().text_color(hex(Palette::TEXT_DIM));
            return Some(nothing.p(px(14.)).child(text::TIDY_NOTHING_MINE));
        }
        Some(
            div()
                .flex()
                .flex_col()
                .px(px(14.))
                .py(px(12.))
                .child(
                    div()
                        .pb(px(6.))
                        .border_b_1()
                        .border_color(hex(Palette::BORDER))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(text::tidy_after(t.rows.len(), out.len())),
                )
                .child(lines)
                .children(notes),
        )
    }
}

fn is_remote(l: &RefLabel) -> bool {
    matches!(l.kind, RefKind::Remote { .. })
}

fn refuse(why: &TidyRefusal, window: &mut Window, cx: &mut App) {
    Confirm::new(text::TITLE_CANNOT_TIDY, text::tidy_refused(why))
        .width(520.)
        .note(text::NOTHING_CHANGED)
        .only_close()
        .open(window, cx, |_, _| true);
}

/// しかたを選ぶメニュー。
fn act_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    hash: &str,
    now: Act,
    can_fold: bool,
    up: bool,
    down: bool,
) -> PopupMenu {
    for act in Act::ALL {
        let (view, hash) = (view.clone(), hash.to_string());
        let item = PopupMenuItem::new(act.label())
            .icon(act.icon())
            .checked(act == now)
            .disabled(act == Act::Fold && !can_fold)
            .on_click(move |_, window, cx| {
                view.update(cx, |v, cx| v.set_act(&hash, act, window, cx))
                    .ok();
            });
        menu = menu.item(if act == Act::Drop {
            item.danger()
        } else {
            item
        });
    }
    menu = menu.separator();
    for (label, icon, on, is_down) in [
        (text::TIDY_UP, IconName::ArrowUp, up, false),
        (text::TIDY_DOWN, IconName::ArrowDown, down, true),
    ] {
        let (view, hash) = (view.clone(), hash.to_string());
        menu = menu.item(PopupMenuItem::new(label).icon(icon).disabled(!on).on_click(
            move |_, _, cx| {
                view.update(cx, |v, cx| v.shift_row(&hash, is_down, cx))
                    .ok();
            },
        ));
    }
    menu
}

fn line_base() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .min_h(px(ROW))
        .px(px(12.))
        .border_b_1()
        .border_color(hex(Palette::BORDER))
        .text_sm()
}

fn author_circle(name: &str, color: Hsla) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded_full()
        .border_2()
        .border_color(color)
        .text_color(color)
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .child(text::initials(name))
}

fn date(time: i64) -> Div {
    div()
        .flex_shrink_0()
        .text_xs()
        .text_color(hex(Palette::TEXT_DIM))
        .child(text::format_date(time))
}

/// 鍵のかかった、プッシュ済みの行。
fn render_locked(c: &TidyCommit, narrow: bool) -> Div {
    let faint = hex(Palette::TEXT_FAINT);
    line_base()
        .bg(hex(Palette::SUBTLE))
        .text_color(faint)
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .justify_center()
                .w(px(20.))
                .child(Icon::new(IconName::Lock).xsmall()),
        )
        .child(
            div()
                .flex_shrink_0()
                .w(px(ACTION_WIDTH))
                .text_xs()
                .child(text::TIDY_LOCKED),
        )
        .child(author_circle(&c.author, faint))
        .child(div().flex_1().min_w_0().truncate().child(c.subject.clone()))
        .when(!narrow, |d| d.child(date(c.time)))
}

/// 並びの下の端が、なぜそこなのか。
fn render_end(below: Below) -> Div {
    let icon = match below {
        Below::Merge => IconName::GitMerge,
        Below::Signed => IconName::Lock,
        _ => IconName::GitCommitHorizontal,
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(36.))
        .px(px(12.))
        .py(px(6.))
        .text_xs()
        .text_color(hex(Palette::TEXT_FAINT))
        .child(Icon::new(icon).xsmall())
        .child(div().flex_1().min_w_0().child(text::tidy_end(below)))
}

fn preview_line(subject: String, line_below: bool) -> Div {
    const H: f32 = 32.;
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(H))
        .text_sm()
        .child(node(false, line_below, H))
        .child(div().flex_1().min_w_0().truncate().child(subject))
}

fn chip(label: String, accent: bool) -> Div {
    let color = hex(if accent {
        Palette::ACCENT
    } else {
        Palette::TEXT_DIM
    });
    div()
        .flex_shrink_0()
        .px(px(7.))
        .py(px(1.))
        .rounded(px(5.))
        .border_1()
        .border_color(hex(Palette::FLOAT_BORDER))
        .text_xs()
        .text_color(color)
        .child(label)
}

fn note() -> Div {
    div()
        .mt(px(10.))
        .p(px(10.))
        .rounded(px(6.))
        .bg(hex(Palette::SUBTLE))
        .text_xs()
        .text_color(hex(Palette::TEXT_DIM))
}

fn warn_note(title: String) -> Div {
    note()
        .bg(hexa(Palette::WARNING, 0.12))
        .text_color(hex(Palette::TEXT))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

#[cfg(test)]
mod tests {
    use super::{Act, Outcome, outcome, settle};

    #[test]
    fn folds_go_to_the_next_kept_row_below() {
        use Act::*;
        let o = |row, folded| Outcome { row, folded };
        assert_eq!(outcome(&[Reword, Fold, Keep, Drop]), [o(0, 0), o(2, 1)]);
        assert_eq!(outcome(&[Fold, Fold, Drop, Keep]), [o(3, 2)]);
        assert_eq!(outcome(&[Drop, Drop]), []);
        let settled = |acts: &[Act]| {
            let mut v = acts.to_vec();
            settle(&mut v);
            v
        };
        // いちばん下には、まとめる先がない
        assert_eq!(settled(&[Keep, Fold]), [Keep, Keep]);
        assert_eq!(settled(&[Fold, Fold, Drop]), [Fold, Keep, Drop]);
        assert_eq!(settled(&[Fold, Reword]), [Fold, Reword]);
    }
}

#[cfg(test)]
#[path = "tidy_ui_tests.rs"]
pub(super) mod ui_tests;
