//! 不具合の入ったコミットを探す画面: 始めるダイアログ、一覧の上の帯、行の印。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{Disableable as _, Icon, IndexPath, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::bisect::{At, Bisect, BisectRefusal, Candidate, Choices, Mark};
use crate::git::parse::short;
use crate::git::{GitResult, Repo};
use crate::text;
use crate::ui::band::toned_band;
use crate::ui::dialogs::{self, Confirm, MONO};
use crate::ui::repo_view::{RepoView, Selection};
use crate::ui::theme::{Palette, Tone, hex, hexa};

type Outcome<T> = GitResult<Result<T, BisectRefusal>>;

// ---------------------------------------------------------------
// 始めるダイアログ
// ---------------------------------------------------------------

/// 「不具合がない」の一覧の 1 行。
#[derive(Clone)]
struct Good(Candidate);

impl Good {
    /// タグの名前か、短いハッシュ。
    fn name(&self) -> String {
        let c = &self.0;
        c.tag.clone().unwrap_or_else(|| short(&c.hash).to_string())
    }
}

impl SearchableListItem for Good {
    type Value = String;

    fn title(&self) -> SharedString {
        format!("{} {}", self.name(), self.0.subject).into()
    }
    fn display_title(&self) -> Option<AnyElement> {
        let mark = Some((IconName::CircleCheck, Palette::ADDED));
        Some(commit_line(mark, self.name(), &self.0.subject).into_any_element())
    }
    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tag = self
            .0
            .tag
            .as_ref()
            .map(|_| (IconName::Tag, Palette::TEXT_DIM));
        commit_line(tag, self.name(), &self.0.subject)
    }
    fn value(&self) -> &String {
        &self.0.hash
    }
    fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        self.0.hash.starts_with(&query) || self.title().to_lowercase().contains(&query)
    }
}

/// 印・名前・件名を 1 行に並べる。
fn commit_line(mark: Option<(IconName, Tone)>, name: String, subject: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .text_sm()
        .children(mark.map(|(icon, tone)| {
            let icon = Icon::new(icon).small().text_color(hex(tone));
            div().flex_shrink_0().child(icon)
        }))
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(220.))
                .truncate()
                .font_family(MONO)
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(div().min_w_0().truncate().child(subject.to_string()))
}

/// 間のコミットを数えた結果。
enum Count {
    NotPicked,
    Counting,
    Commits(usize),
    Refused(String),
}

struct StartForm {
    repo: Repo,
    choices: Choices,
    good: Entity<SelectState<SearchableVec<Good>>>,
    picked: Option<String>,
    count: Count,
    generation: u64,
    _changed: Subscription,
}

impl StartForm {
    /// `first` は、はじめに選んでおくコミット。
    fn new(
        repo: Repo,
        choices: Choices,
        first: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let goods = choices.good.iter();
        let first = goods.clone().position(|c| Some(&c.hash) == first.as_ref());
        // 選んでいなければ、いちばん新しいタグ（出したもの）を入れておく
        let first = first.or_else(|| goods.clone().position(|c| c.tag.is_some()));
        let picked = first.map(|i| choices.good[i].hash.clone());
        let items: Vec<Good> = goods.cloned().map(Good).collect();
        let at = first.map(|i| IndexPath::default().row(i));
        let good = cx
            .new(|cx| SelectState::new(SearchableVec::new(items), at, window, cx).searchable(true));
        let _changed = cx.subscribe(&good, |this, _, e: &SelectEvent<_>, cx| {
            let SelectEvent::Confirm(hash) = e;
            this.picked = hash.clone();
            this.recount(cx);
        });
        let mut form = StartForm {
            repo,
            choices,
            good,
            picked,
            count: Count::NotPicked,
            generation: 0,
            _changed,
        };
        form.recount(cx);
        form
    }

    fn recount(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        cx.notify();
        let Some(good) = self.picked.clone() else {
            self.count = Count::NotPicked;
            return;
        };
        self.count = Count::Counting;
        let (repo, bad, generation) = (
            self.repo.clone(),
            self.choices.bad.hash.clone(),
            self.generation,
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { repo.bisect_count(&bad, &good) })
                .await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.count = match result {
                        Ok(Ok(n)) => Count::Commits(n),
                        Ok(Err(why)) => Count::Refused(text::bisect_refused(&why)),
                        Err(e) => Count::Refused(e.message),
                    };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 始められるなら、「ある」と「ない」のコミット。
    fn ready(&self) -> Option<(String, String)> {
        let good = self.picked.clone()?;
        matches!(self.count, Count::Commits(_)).then(|| (self.choices.bad.hash.clone(), good))
    }

    fn render_count(&self) -> AnyElement {
        let message = match &self.count {
            Count::NotPicked => text::BISECT_NOT_PICKED.to_string(),
            Count::Counting => text::BISECT_COUNTING.to_string(),
            Count::Refused(why) => why.clone(),
            Count::Commits(n) => {
                let [commits, times] = text::bisect_range(*n);
                let mut s = String::from("間のコミットは ");
                let mut bold = Vec::new();
                for (part, after) in [(commits, "。約 "), (times, "の確認で見つかります。")]
                {
                    bold.push(s.len()..s.len() + part.len());
                    s = s + &part + after;
                }
                let strong = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                };
                let bold = bold.into_iter().map(|r| (r, strong));
                return StyledText::new(s).with_highlights(bold).into_any_element();
            }
        };
        let refused = matches!(self.count, Count::Refused(_));
        div()
            .when(refused, |d| d.text_color(hex(Palette::DANGER)))
            .child(message)
            .into_any_element()
    }
}

impl Render for StartForm {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let label = |s: &'static str| div().text_xs().text_color(hex(Palette::TEXT_DIM)).child(s);
        let bad = &self.choices.bad;
        let mark = Some((IconName::CircleX, Palette::DANGER));
        let bad = commit_line(mark, short(&bad.hash).to_string(), &bad.subject);
        dialogs::v_flex_gap()
            .gap_3()
            .child(
                dialogs::v_flex_gap()
                    .gap_1()
                    .child(label(text::BISECT_BAD_FIELD))
                    .child(
                        bad.h(px(32.))
                            .px_3()
                            .rounded_md()
                            .border_1()
                            .border_color(hex(Palette::BORDER))
                            .bg(hex(Palette::SUBTLE)),
                    ),
            )
            .child(
                dialogs::v_flex_gap()
                    .gap_1()
                    .child(label(text::BISECT_GOOD_FIELD))
                    .child(
                        Select::new(&self.good)
                            .placeholder(text::BISECT_PICK_GOOD)
                            .accessibility_label(text::BISECT_GOOD_FIELD)
                            .search_placeholder(text::BISECT_SEARCH)
                            .empty(|_, _| div().p_3().text_sm().child(text::BISECT_NO_MATCH)),
                    ),
            )
            .child(
                dialogs::v_flex_gap()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .bg(hex(Palette::SUBTLE))
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(self.render_count())
                    .child(text::bisect_moves_files(&self.choices.back)),
            )
    }
}

/// 止めた理由を出す。何も変えていない。
fn refuse(title: &'static str, why: &BisectRefusal, window: &mut Window, cx: &mut App) {
    let mut dialog = Confirm::new(title, text::bisect_refused(why)).width(520.);
    if let BisectRefusal::Changed(files) | BisectRefusal::InTheWay(files) = why {
        dialog = dialog.target(text::some_files(files)).danger_target();
    }
    let dialog = dialog.note(text::NOTHING_CHANGED).only_close();
    dialog.open(window, cx, |_, _| true);
}

impl RepoView {
    /// `bad` のコミットから、不具合の入ったコミットを探し始める。
    pub fn ask_bisect(&mut self, bad: String, window: &mut Window, cx: &mut Context<Self>) {
        // 一覧で別のコミットを選んでいれば、それを「不具合がない」の候補にする
        let other = match &self.selection {
            Some(Selection::Commit(h)) if *h != bad => Some(h.clone()),
            _ => None,
        };
        self.run_op(
            text::BISECT_CHECK,
            window,
            cx,
            move |r| r.bisect_choices(&bad),
            move |this, choices, window, cx| match choices {
                Ok(choices) => this.open_bisect_form(choices, other, window, cx),
                Err(why) => refuse(text::TITLE_CANNOT_BISECT, &why, window, cx),
            },
        );
    }

    fn open_bisect_form(
        &mut self,
        choices: Choices,
        first: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo = self.repo.clone();
        let form = cx.new(|cx| StartForm::new(repo, choices, first, window, cx));
        let shown = form.clone();
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_BISECT, text::BISECT_ABOUT)
            .width(520.)
            .figure(move |_| shown.clone().into_any_element())
            .ok(text::BISECT_BEGIN)
            .open(window, cx, move |window, cx| {
                let Some((bad, good)) = form.read(cx).ready() else {
                    return false;
                };
                run(window, cx, &|this, window, cx| {
                    let (bad, good) = (bad.clone(), good.clone());
                    this.move_bisect(
                        text::BISECT_START_OP,
                        text::TITLE_CANNOT_BISECT,
                        window,
                        cx,
                        move |r| r.bisect_start(&bad, &good),
                    );
                });
                true
            });
    }

    // ---------------------------------------------------------------
    // 調べている間
    // ---------------------------------------------------------------

    /// 次に調べるコミットへ移る操作をして、移った先を一覧に出す。
    fn move_bisect<F>(
        &mut self,
        what: &str,
        refused: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: F,
    ) where
        F: FnOnce(&Repo) -> Outcome<()> + Send + 'static,
    {
        let op = self.after_auto_fetch(move |r: &Repo| {
            let done = op(r)?;
            // 移った先は、読めなくても移ったこと自体は変わらない
            let now = r.bisect().ok().flatten();
            Ok(done.map(|()| now.and_then(|b| b.place().map(str::to_string))))
        });
        self.run_op(what, window, cx, op, move |this, moved, window, cx| {
            match moved {
                // 読み直してから選ぶ
                Ok(place) => this.pending_reveal = place,
                Err(why) => refuse(refused, &why, window, cx),
            }
        });
    }

    pub(super) fn mark_bisect(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        let Some(At::Testing { commit, .. }) = self.bisect.as_ref().map(|b| &b.at) else {
            return;
        };
        let commit = commit.clone();
        self.move_bisect(
            text::BISECT_MARK_OP,
            text::TITLE_CANNOT_MOVE,
            window,
            cx,
            move |r| r.bisect_mark(&commit, mark),
        );
    }

    fn return_to_bisect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.move_bisect(
            text::BISECT_MARK_OP,
            text::TITLE_CANNOT_MOVE,
            window,
            cx,
            |r| r.bisect_return(),
        );
    }

    /// 答えの途中でやめるとき。ここまでの答えは残らないので、確かめる。
    pub(super) fn ask_end_bisect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = &self.bisect else { return };
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_END_BISECT, text::confirm_end_bisect(&b.back()))
            .ok(text::BISECT_END)
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, window, cx| {
                    this.end_bisect(false, window, cx)
                });
                true
            });
    }

    pub(super) fn end_bisect(&mut self, stay: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = &self.bisect else { return };
        let back = b.back();
        let op = self.after_auto_fetch(move |r| r.bisect_end(stay));
        self.run_op(
            text::BISECT_END_OP,
            window,
            cx,
            op,
            move |_, ended, window, cx| match ended {
                Ok(()) if stay => {}
                Ok(()) => dialogs::notify_success(window, cx, &text::bisect_ended(&back)),
                Err(why @ BisectRefusal::StartGone(_)) => {
                    let run = Self::with_self(cx);
                    Confirm::new(text::TITLE_BISECT_STAY, text::bisect_refused(&why))
                        .width(520.)
                        .ok(text::BISECT_STAY)
                        .open(window, cx, move |window, cx| {
                            run(window, cx, &|this, window, cx| {
                                this.end_bisect(true, window, cx)
                            });
                            true
                        });
                }
                Err(why) => refuse(text::TITLE_CANNOT_MOVE, &why, window, cx),
            },
        );
    }

    /// 不具合探しの途中なら、今いるコミットを動かす操作を止めて知らせる。
    pub(super) fn stops_for_bisect(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.bisect.is_none() {
            return false;
        }
        Confirm::new(text::BISECT_WAITING, text::BISECT_FIRST)
            .only_close()
            .open(window, cx, |_, _| true);
        true
    }

    // ---------------------------------------------------------------
    // 帯と、行の印
    // ---------------------------------------------------------------

    pub(super) fn render_bisect_band(&self, cx: &mut Context<Self>) -> Option<Div> {
        let b = self.bisect.as_ref()?;
        let busy = self.busy.is_some();
        let button = |id: &'static str, label: &str| {
            Button::new(id)
                .label(label.to_string())
                .small()
                .disabled(busy)
        };
        let end = |cx: &mut Context<Self>| {
            button("bisect-end", text::BISECT_END)
                .ghost()
                .on_click(cx.listener(|this, _, w, cx| this.ask_end_bisect(w, cx)))
        };
        let back = |cx: &mut Context<Self>| {
            button("bisect-back", &text::back_to(&b.back()))
                .primary()
                .on_click(cx.listener(|this, _, w, cx| this.end_bisect(false, w, cx)))
        };
        let row = div().flex().flex_shrink_0().items_center().gap(px(6.));
        let (tone, icon, title, rest, actions) = match &b.at {
            At::Waiting => (
                Palette::WARNING,
                IconName::Bug,
                text::BISECT_WAITING,
                text::BISECT_WAITING_HINT.to_string(),
                row.child(end(cx)),
            ),
            At::Testing { away: true, .. } => {
                let go = button("bisect-return", text::BISECT_RETURN)
                    .primary()
                    .on_click(cx.listener(|this, _, w, cx| this.return_to_bisect(w, cx)));
                (
                    Palette::WARNING,
                    IconName::Bug,
                    text::BISECT_AWAY,
                    String::new(),
                    row.child(go).child(end(cx)),
                )
            }
            At::Testing { suspects, .. } => {
                let mark = |id, label: &str, mark, cx: &mut Context<Self>| {
                    button(id, label)
                        .on_click(cx.listener(move |this, _, w, cx| this.mark_bisect(mark, w, cx)))
                };
                let [no, yes] = match (b.terms.0.as_str(), b.terms.1.as_str()) {
                    ("bad", "good") => [text::BISECT_NO, text::BISECT_YES],
                    (bad, good) => [good, bad],
                };
                let actions = row
                    .child(mark("bisect-good", no, Mark::Good, cx).icon(IconName::Check))
                    .child(mark("bisect-bad", yes, Mark::Bad, cx).icon(IconName::X))
                    .child(
                        mark("bisect-skip", text::BISECT_SKIP, Mark::Skip, cx)
                            .ghost()
                            .tooltip(text::BISECT_SKIP_TIP),
                    )
                    .child(end(cx));
                (
                    Palette::ACCENT,
                    IconName::Bug,
                    text::BISECT_ASK,
                    text::bisect_left(suspects.len()),
                    actions,
                )
            }
            At::Found(hash) => (
                Palette::WARNING,
                IconName::Bug,
                text::BISECT_FOUND,
                text::bisect_found(short(hash)),
                row.child(back(cx)),
            ),
            At::Unsure(suspects) => (
                Palette::WARNING,
                IconName::Bug,
                text::BISECT_NARROWED,
                text::bisect_unsure(suspects.len()),
                row.child(back(cx)),
            ),
        };
        let body = div()
            .flex()
            .flex_wrap()
            .gap_x(px(12.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_color(hex(Palette::TEXT_DIM)).child(rest));
        let warns = tone == Palette::WARNING;
        Some(
            toned_band(icon, tone, body, actions)
                .when(warns, |d| d.bg(hexa(Palette::WARNING, 0.12))),
        )
    }
}

impl Bisect {
    /// 終わると戻るところの名前。
    fn back(&self) -> String {
        match self.start.is_branch {
            true => self.start.name.clone(),
            false => short(&self.start.name).to_string(),
        }
    }

    /// 今見るべきコミット。
    pub(super) fn place(&self) -> Option<&str> {
        match &self.at {
            At::Testing { commit, .. } => Some(commit),
            At::Found(hash) => Some(hash),
            At::Unsure(_) => self.bad.as_deref(),
            At::Waiting => None,
        }
    }

    /// もう疑っていないコミットか（一覧で薄くする）。
    pub(super) fn clears(&self, hash: &str) -> bool {
        match &self.at {
            At::Waiting => false,
            At::Found(found) => found != hash,
            At::Testing {
                suspects, commit, ..
            } => !suspects.contains(hash) && commit != hash,
            At::Unsure(suspects) => !suspects.contains(hash),
        }
    }

    /// 一覧の行に付ける印と、その説明。
    pub(super) fn mark(&self, hash: &str) -> Option<(IconName, Tone, &'static str)> {
        let is = |all: &[String]| all.iter().any(|h| h == hash);
        let bad = self.bad.as_deref() == Some(hash) || is(&self.was_bad);
        if bad {
            Some((IconName::CircleX, Palette::DANGER, text::BISECT_MARK_BAD))
        } else if is(&self.good) {
            Some((
                IconName::CircleCheck,
                Palette::ADDED,
                text::BISECT_MARK_GOOD,
            ))
        } else if matches!(&self.at, At::Testing { commit, .. } if commit == hash) {
            Some((IconName::CirclePlay, Palette::ACCENT, text::BISECT_MARK_NOW))
        } else if is(&self.skipped) {
            let icon = IconName::SkipForward;
            Some((icon, Palette::TEXT_DIM, text::BISECT_MARK_SKIPPED))
        } else {
            None
        }
    }
}
