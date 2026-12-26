//! プルリクエスト。サイドバーの一覧と、右パネルの確認、手元で開く操作。
//!
//! 設定（`remote.pullRequests`）がオフの間は、`gh` を起動しない。`gh` を動かすのは
//! `check_pulls` と `load_pull` だけで、どちらも先に設定を見る。GitHub 側を変えることはせず、
//! 承認やマージには GitHub の画面を開く。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::avatar::GitHubRepo;
use crate::git::ops::github_repo_url;
use crate::git::pull_request::{Opening, plan_opening};
use crate::pulls::{self, Check, Detail, Failure, Listing, Pull, State, Trouble, Verdict};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::details::meta_row;
use crate::ui::dialogs::{self, Confirm, icon_button, marked_line};
use crate::ui::file_list::FileGroup;
use crate::ui::menus;
use crate::ui::places::Stopper;
use crate::ui::repo_view::{RepoView, Selection};
use crate::ui::sidebar::{ROW_GROUP, mark_current, sidebar_row};
use crate::ui::theme::{Palette, Tone, hex};

/// タブを開いたときなどに、これより新しければ読み直さない（秒）
const FRESH: i64 = 5 * 60;

/// テストで使う、`gh` の代わりの場所。
#[cfg(test)]
pub struct GhAt(pub PathBuf);

#[cfg(test)]
impl Global for GhAt {}

fn chosen_gh(_cx: &App) -> Option<PathBuf> {
    #[cfg(test)]
    return Some(
        _cx.try_global::<GhAt>()
            .map_or("none".into(), |g| g.0.clone()),
    );
    #[cfg(not(test))]
    None
}

#[derive(Default)]
pub struct Pulls {
    /// 見るリモートを選んだとき、その名前
    remote: Option<String>,
    /// 今の一覧を読んだリポジトリ
    from: Option<GitHubRepo>,
    list: Option<Listing>,
    /// 一覧を読んだ時刻
    at: i64,
    trouble: Option<Failure>,
    /// 最後に読もうとした時刻
    tried: i64,
    loading: Option<Stopper>,
    stopped: bool,
    generation: u64,
    shown: Option<Shown>,
}

/// 右パネルに出している 1 件。
#[derive(Default)]
struct Shown {
    number: u64,
    detail: Option<Detail>,
    at: i64,
    trouble: Option<Failure>,
    loading: Option<Stopper>,
    stopped: bool,
    /// コミットが手元にない
    missing: bool,
    /// 中身（コミットと変更ファイル）を求めている
    reading: bool,
    /// 中身を求めた、先頭のコミット
    contents_of: Option<String>,
}

/// サイドバーに出す、一覧のほかの行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Note {
    NotGitHub,
    Account,
    Trouble,
    Loading,
    Stopped,
    Empty,
    More(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PullItem {
    Note(Note),
    /// 一覧の添字
    Pull(usize),
}

impl RepoView {
    pub(super) fn pulls_on(&self, cx: &App) -> bool {
        cx.global::<SettingsGlobal>().0.remote.pull_requests
    }

    /// GitHub のリモートと、そのリポジトリ。同じリポジトリは 1 つにまとめる。フォークで作業して
    /// いるときは、プルリクエストは元のリポジトリ（ふつう upstream と呼ぶ）にあるので先に置く。
    pub(super) fn pull_sources(&self) -> Vec<(String, GitHubRepo)> {
        let mut all: Vec<(String, GitHubRepo)> = Vec::new();
        let mut urls: Vec<&(String, String)> = self.refs.remote_urls.iter().collect();
        urls.sort_by_key(|(name, _)| match name.as_str() {
            n if self.pulls.remote.as_deref() == Some(n) => 0,
            "upstream" => 1,
            "origin" => 2,
            _ => 3,
        });
        for (name, url) in urls {
            let repo = github_repo_url(url).and_then(|u| GitHubRepo::from_page_url(&u));
            let Some(repo) = repo.filter(pulls::is_plain_name) else {
                continue;
            };
            if !all.iter().any(|(_, r)| *r == repo) {
                all.push((name.clone(), repo));
            }
        }
        all
    }

    fn pull_source(&self) -> Option<(String, GitHubRepo)> {
        self.pull_sources().into_iter().next()
    }

    /// 見るリモートを選び直す。
    pub(super) fn choose_pull_source(&mut self, remote: String, cx: &mut Context<Self>) {
        self.pulls.remote = Some(remote);
        self.check_pulls(true, cx);
    }

    /// 一覧を忘れ、動いている `gh` も止める。
    fn drop_pulls(&mut self, cx: &mut Context<Self>) {
        if self.pulls.from.is_none() {
            return;
        }
        self.pulls = Pulls {
            remote: self.pulls.remote.take(),
            generation: self.pulls.generation + 1,
            ..Pulls::default()
        };
        if matches!(self.selection, Some(Selection::Pull { .. })) {
            self.clear_commit_selection(cx);
        }
        cx.notify();
    }

    /// 一覧を読む。設定がオフなら、何もせずに忘れる。`force` でなければ、読んだばかりのときや、
    /// さっき失敗したときは読み直さない。
    pub(super) fn check_pulls(&mut self, force: bool, cx: &mut Context<Self>) {
        if !self.pulls_on(cx) {
            self.drop_pulls(cx);
            return;
        }
        if !self.loaded_once {
            return;
        }
        let Some((_, repo)) = self.pull_source() else {
            self.drop_pulls(cx);
            return;
        };
        if self.pulls.from.as_ref() != Some(&repo) {
            self.drop_pulls(cx);
        } else if self.pulls.loading.is_some()
            || (!force && text::now_unix() - self.pulls.tried < FRESH)
        {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let p = &mut self.pulls;
        p.generation += 1;
        p.from = Some(repo.clone());
        p.tried = text::now_unix();
        p.stopped = false;
        p.loading = Some(Stopper(cancel.clone()));
        let (generation, gh) = (p.generation, chosen_gh(cx));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move {
                    match gh.or_else(pulls::find_gh) {
                        Some(gh) => pulls::list(&gh, &repo, &cancel),
                        None => Err(Trouble::NoGh.into()),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                let p = &mut this.pulls;
                if p.generation != generation {
                    return;
                }
                p.loading = None;
                p.trouble = None;
                match answer {
                    Ok(Some(list)) => {
                        // 見ているものが新しくなっていたら、そちらも読み直す
                        let old = p.shown.as_ref().and_then(|s| s.detail.as_ref());
                        let stale = old.is_some_and(|d| {
                            let now = list.pulls.iter().find(|p| p.number == d.pull.number);
                            now != Some(&d.pull)
                        });
                        p.list = Some(list);
                        p.at = text::now_unix();
                        if stale {
                            this.load_pull(cx);
                        }
                    }
                    Ok(None) => p.stopped = true,
                    Err(e) => p.trouble = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 見出しの ×。読むのをやめる。
    fn stop_pulls(&mut self, cx: &mut Context<Self>) {
        let p = &mut self.pulls;
        if p.loading.take().is_some() {
            p.generation += 1;
            p.stopped = true;
            cx.notify();
        }
    }

    /// 番号の分かっているプルリクエスト。詳しく読んだものがあれば、そちらが新しい。
    fn pull(&self, number: u64) -> Option<&Pull> {
        let shown = self.pulls.shown.as_ref().filter(|s| s.number == number);
        let detail = shown.and_then(|s| s.detail.as_ref()).map(|d| &d.pull);
        let list = self.pulls.list.iter().flat_map(|l| &l.pulls);
        detail.or_else(|| list.into_iter().find(|p| p.number == number))
    }

    /// 一覧から選ぶ。
    pub(super) fn show_pull(&mut self, number: u64, cx: &mut Context<Self>) {
        let again =
            matches!(&self.selection, Some(Selection::Pull { number: n, .. }) if *n == number);
        if !again {
            let head = self.pull(number).map(|p| p.head_commit.clone());
            self.current_hit = None;
            self.clear_commit_selection(cx);
            self.selection = Some(Selection::Pull {
                number,
                hashes: HashSet::new(),
                head: head.unwrap_or_default(),
            });
            self.pulls.shown = Some(Shown {
                number,
                ..Shown::default()
            });
            self.load_pull_contents(cx);
        }
        self.load_pull(cx);
        cx.notify();
    }

    /// 選んでいるプルリクエストを、GitHub から詳しく読む。
    fn load_pull(&mut self, cx: &mut Context<Self>) {
        if !self.pulls_on(cx) {
            return;
        }
        let Some((_, repo)) = self.pull_source() else {
            return;
        };
        let gh = chosen_gh(cx);
        let Some(s) = &mut self.pulls.shown else {
            return;
        };
        if s.loading.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        s.loading = Some(Stopper(cancel.clone()));
        s.stopped = false;
        let number = s.number;
        let mine = cancel.clone();
        cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move {
                    match gh.or_else(pulls::find_gh) {
                        Some(gh) => pulls::detail(&gh, &repo, number, &cancel),
                        None => Err(Trouble::NoGh.into()),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                // 別のものを選んだか、やめたあとに届いた返事は使わない
                let shown = this.pulls.shown.as_mut();
                let Some(s) = shown.filter(|s| s.waits_for(&mine)) else {
                    return;
                };
                s.loading = None;
                s.trouble = None;
                match answer {
                    Ok(Some(d)) => {
                        s.at = text::now_unix();
                        let moved = s.contents_of.as_ref() != Some(&d.pull.head_commit);
                        s.detail = Some(d);
                        if moved || s.missing {
                            this.load_pull_contents(cx);
                        }
                    }
                    Ok(None) => s.stopped = true,
                    Err(e) => s.trouble = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn stop_pull(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.pulls.shown
            && s.loading.take().is_some()
        {
            s.stopped = true;
            cx.notify();
        }
    }

    /// 手元のコミットから、変更ファイルと、一覧で色を付ける行を求める。通信はしない。
    fn load_pull_contents(&mut self, cx: &mut Context<Self>) {
        let Some(Selection::Pull { number, .. }) = &self.selection else {
            return;
        };
        let number = *number;
        let (Some(pull), Some((remote, _))) = (self.pull(number).cloned(), self.pull_source())
        else {
            return;
        };
        let repo = self.repo.clone();
        self.detail_gen += 1;
        let generation = self.detail_gen;
        if let Some(s) = &mut self.pulls.shown {
            s.contents_of = Some(pull.head_commit.clone());
            s.reading = true;
        }
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { repo.pull_contents(&pull, &remote) })
                .await;
            this.update(cx, |this, cx| {
                if this.detail_gen != generation {
                    return;
                }
                // 調べられなかったときも、取得すれば見られるようにする
                let found = found.ok().flatten();
                if let Some(s) = &mut this.pulls.shown {
                    s.missing = found.is_none();
                    s.reading = false;
                }
                if let Some(c) = found
                    && let Some(Selection::Pull { hashes, head, .. }) = &mut this.selection
                {
                    *hashes = c.commits.into_iter().collect();
                    head.clone_from(&c.detail.hash);
                    this.comparison_base = Some(c.from);
                    this.detail = Some(c.detail);
                    if let Some(row) = this.row_index_of_selection() {
                        this.list_scroll.scroll_to_item(row, ScrollStrategy::Center);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 読み直したあと。届いていなかったコミットが、届いているかもしれない。
    pub(super) fn recheck_pull_contents(&mut self, cx: &mut Context<Self>) {
        let reading = self.pulls.shown.as_ref().is_some_and(|s| s.reading);
        let lacks = self.pull_missing() || (self.detail.is_none() && !reading);
        if lacks && matches!(self.selection, Some(Selection::Pull { .. })) {
            self.load_pull_contents(cx);
        }
    }

    /// 取得が済んだ。中身はこのあとの読み直しで求めるので、それまで「手元にない」と出さない。
    fn pull_arrived(&mut self, number: u64) {
        if let Some(s) = self.pulls.shown.as_mut().filter(|s| s.number == number) {
            s.missing = false;
        }
    }

    /// 見ているもののコミットが、手元にないか。
    pub(super) fn pull_missing(&self) -> bool {
        self.pulls.shown.as_ref().is_some_and(|s| s.missing)
    }

    // ---------------------------------------------------------------
    // 操作
    // ---------------------------------------------------------------

    /// GitHub の画面を開く。`number` がなければ一覧。
    pub(super) fn open_pull_page(&self, number: Option<u64>, cx: &mut Context<Self>) {
        if let Some((_, repo)) = self.pull_source() {
            cx.open_url(&pulls::page_url(&repo, number));
        }
    }

    pub(super) fn pull_link(&self, number: u64) -> Option<String> {
        let (_, repo) = self.pull_source()?;
        Some(pulls::page_url(&repo, Some(number)))
    }

    /// コミットだけを取得して、変更ファイルを見られるようにする。
    pub(super) fn fetch_shown_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.pulls.shown.as_ref().map(|s| s.number);
        let (Some(pull), Some((remote, _))) = (
            shown.and_then(|n| self.pull(n)).cloned(),
            self.pull_source(),
        ) else {
            return;
        };
        let number = pull.number;
        let settle = self.after_auto_fetch(|_| Ok(()));
        // 終わったあとの読み直しで、中身も求め直す
        self.run_stoppable(
            text::PULL_FETCH_OP,
            window,
            cx,
            move |r, cancel| {
                settle(r)?;
                r.fetch_pull(&pull, &remote, cancel)
            },
            move |this, _, _, _| this.pull_arrived(number),
        );
    }

    /// プルリクエストのブランチに切り替える。何をするかと、つなぐ先を先に見せる。
    pub(super) fn ask_open_pull(
        &mut self,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let (Some(pull), Some((remote, _))) = (self.pull(number).cloned(), self.pull_source())
        else {
            return;
        };
        let how = plan_opening(&pull, &remote, &self.refs);
        if self.current_branch() == Some(how.branch()) {
            dialogs::notify_success(window, cx, text::PULL_ALREADY_HERE);
            return;
        }
        if matches!(how, Opening::Switch { .. })
            && self.stops_for_worktree(how.branch(), window, cx)
        {
            return;
        }
        // 新しいブランチを作るだけで、コミットが手元にあるなら、つながない
        let here = self.pulls.shown.as_ref();
        let here = here.is_some_and(|s| s.number == number && !s.missing && self.detail.is_some());
        let connects = match how {
            Opening::New { .. } => !here,
            _ => how.connects(),
        };
        let url = connects.then(|| self.shown_url(&remote));
        let run = Self::with_self(cx);
        Confirm::new(text::PULL_CHECK_OUT, text::pull_opening(&how))
            .width(520.)
            .target(format!("#{number} {}", pull.title))
            .note(text::PULL_OPEN_NOTE)
            .details(text::pull_opening_details(url))
            .ok(text::OPEN)
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, window, cx| {
                    let (pull, remote, how) = (pull.clone(), remote.clone(), how.clone());
                    let settle = this.after_auto_fetch(|_| Ok(()));
                    this.run_stoppable(
                        text::PULL_OPEN_OP,
                        window,
                        cx,
                        move |r, cancel| {
                            settle(r)?;
                            r.open_pull(&pull, &remote, &how, cancel)
                        },
                        move |this, _, _, _| this.pull_arrived(number),
                    );
                });
                true
            });
    }

    fn explain_trouble(&self, of: &Failure, window: &mut Window, cx: &mut Context<Self>) {
        let repo = self.pulls.from.as_ref();
        let repo = repo.map(|r| format!("{}/{}", r.owner, r.repo));
        let account = of.account.as_deref().or(self.account());
        let (_, message) = text::pull_trouble(&of.why, &repo.unwrap_or_default(), account);
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_PULL_TROUBLE, message)
            .width(520.)
            .ok(text::TRY_AGAIN)
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, _, cx| this.check_pulls(true, cx));
                true
            });
    }

    fn account(&self) -> Option<&str> {
        self.pulls.list.as_ref().map(|l| l.account.as_str())
    }

    // ---------------------------------------------------------------
    // サイドバー
    // ---------------------------------------------------------------

    pub(super) fn pull_count(&self) -> usize {
        self.pulls.list.as_ref().map_or(0, |l| l.total)
    }

    /// 一覧を一度でも読めたか。
    pub(super) fn pulls_known(&self) -> bool {
        self.pulls.list.is_some()
    }

    pub(super) fn pull_items(&self) -> Vec<PullItem> {
        let p = &self.pulls;
        let mut items = Vec::new();
        let mut note = |n: Note| items.push(PullItem::Note(n));
        if p.from.is_none() {
            if self.loaded_once {
                note(Note::NotGitHub);
            }
            return items;
        }
        if p.list.is_some() {
            note(Note::Account);
        }
        if p.trouble.is_some() {
            note(Note::Trouble);
        } else if p.list.is_none() {
            note(if p.stopped {
                Note::Stopped
            } else {
                Note::Loading
            });
        }
        if let Some(l) = &p.list {
            if l.pulls.is_empty() {
                note(Note::Empty);
            }
            items.extend((0..l.pulls.len()).map(PullItem::Pull));
            if l.total > l.pulls.len() {
                items.push(PullItem::Note(Note::More(l.total - l.pulls.len())));
            }
        }
        items
    }

    /// 見出しの右の、読み直すボタン。読んでいる間は、やめるボタンになる。
    pub(super) fn pulls_button(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.pulls.from.as_ref()?;
        let loading = self.pulls.loading.is_some();
        let (icon, tip) = if loading {
            (IconName::X, text::PULLS_STOP)
        } else {
            (IconName::RefreshCw, text::PULLS_REFRESH)
        };
        let button = icon_button("refresh-pulls", icon, tip).xsmall();
        let button = button.on_click(cx.listener(move |this, _, _, cx| {
            // 見出しのクリック（畳む）には渡さない
            cx.stop_propagation();
            if loading {
                this.stop_pulls(cx);
            } else {
                this.check_pulls(true, cx);
            }
        }));
        let show = |d: Div| d.invisible().group_hover(ROW_GROUP, |s| s.visible());
        Some(
            div()
                .flex_shrink_0()
                .text_color(hex(Palette::ACCENT))
                .when(!loading, show)
                .child(button),
        )
    }

    pub(super) fn pull_item(
        &self,
        item: PullItem,
        view: &WeakEntity<RepoView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match item {
            PullItem::Note(n) => self.pull_note(n, cx),
            PullItem::Pull(i) => self.pull_row(i, view, cx),
        }
    }

    fn pull_note(&self, note: Note, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.pulls;
        let from = p.from.as_ref();
        let repo = from.map(|r| format!("{}/{}", r.owner, r.repo));
        let repo = repo.unwrap_or_default();
        let account = self.account().unwrap_or_default().to_string();
        let mut tone = Palette::TEXT_DIM;
        let (icon, label, tip) = match note {
            Note::NotGitHub => (
                IconName::Info,
                text::PULLS_NOT_GITHUB.to_string(),
                Some(text::PULLS_NOT_GITHUB_TIP.to_string()),
            ),
            Note::Account => (
                IconName::User,
                text::pulls_seen_by(&account),
                Some(text::pulls_seen_by_tip(
                    &repo,
                    &account,
                    &text::at_clock(p.at),
                )),
            ),
            Note::Trouble => {
                tone = Palette::WARNING;
                let why = p.trouble.as_ref().map(|t| &t.why);
                let why = why.unwrap_or(&Trouble::Server);
                let (short, long) = text::pull_trouble(why, &repo, None);
                (IconName::TriangleAlert, short.to_string(), Some(long))
            }
            Note::Loading => (IconName::Clock, text::PULLS_LOADING.to_string(), None),
            Note::Stopped => (IconName::Info, text::PULLS_STOPPED.to_string(), None),
            Note::Empty => (IconName::Check, text::PULLS_NONE.to_string(), None),
            Note::More(n) => (IconName::ExternalLink, text::pulls_more(n), None),
        };
        let clicks = matches!(note, Note::Trouble | Note::More(_));
        sidebar_row(("pull-note", note.id()), 1)
            .text_xs()
            .text_color(hex(tone))
            .when(!clicks, |d| d.cursor_default())
            .child(div().flex_shrink_0().child(Icon::new(icon).small()))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when_some(tip, |d, tip| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| match note {
                Note::Trouble => {
                    if let Some(t) = this.pulls.trouble.clone() {
                        this.explain_trouble(&t, window, cx);
                    }
                }
                Note::More(_) => this.open_pull_page(None, cx),
                _ => {}
            }))
            .into_any_element()
    }

    fn pull_row(
        &self,
        i: usize,
        view: &WeakEntity<RepoView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(p) = self.pulls.list.as_ref().and_then(|l| l.pulls.get(i)) else {
            return div().into_any_element();
        };
        let number = p.number;
        let picked =
            matches!(&self.selection, Some(Selection::Pull { number: n, .. }) if *n == number);
        let (icon, tone) = check_mark(p.check);
        let tip = SharedString::from(format!(
            "#{number} {}\n{}  {}\n{}",
            p.title,
            p.author,
            branches(p),
            text::check_tip(p.check),
        ));
        let v = view.clone();
        sidebar_row(("pull", number as usize), 1)
            .when(picked, mark_current)
            .child(
                div()
                    .id("mark")
                    .flex_shrink_0()
                    .text_color(hex(tone))
                    .child(icon)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("#{number} {}", p.title)),
            )
            .when(p.draft, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(text::PULL_DRAFT),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.show_pull(number, cx)))
            .context_menu(move |m, _w, cx| menus::pull_menu(m, &v, number, cx))
            .into_any_element()
    }

    // ---------------------------------------------------------------
    // 右パネル
    // ---------------------------------------------------------------

    pub(super) fn render_pull(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let files = self.commit_rows(window, cx);
        let col = div().flex().flex_col().gap_2().px(px(14.)).py(px(14.));
        let Some(s) = &self.pulls.shown else {
            return col.into_any_element();
        };
        let Some(p) = self.pull(s.number).cloned() else {
            return col.into_any_element();
        };
        let number = s.number;
        let state = s.detail.as_ref().map_or(State::Open, |d| d.state);
        let (tone, label) = match state {
            State::Open if p.draft => (Palette::TEXT_DIM, text::PULL_DRAFT),
            State::Open => (Palette::ADDED, text::PULL_OPEN),
            State::Merged => (Palette::ACCENT, text::PULL_MERGED),
            State::Closed => (Palette::DANGER, text::PULL_CLOSED),
        };
        let mut col = col
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(chip(tone, label, Some(IconName::GitPullRequest)))
                    .child(div().flex_shrink_0().child(format!("#{number}")))
                    .child(div().min_w_0().child(branches(&p))),
            )
            .child(
                div()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(p.title.clone()),
            );
        let updated = text::pull_updated(p.updated, text::now_unix());
        let mut meta = div()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .child(meta_row(text::AUTHOR, format!("{}　{updated}", p.author)));
        if let Some(d) = &s.detail {
            meta = meta
                .child(reviewers_row(&d.reviewers))
                .child(tests_row(&d.checks));
        }
        col = col.child(meta);

        if let Some(d) = &s.detail {
            let empty = d.body.is_empty();
            let body = if empty {
                text::PULL_NO_BODY.to_string()
            } else {
                d.body.clone()
            };
            col = col.child(
                div()
                    .mt_1()
                    .p_3()
                    .rounded_md()
                    .bg(hex(Palette::SUBTLE))
                    .text_sm()
                    .when(empty, |d| d.text_color(hex(Palette::TEXT_DIM)))
                    .child(body)
                    .when(d.cut, |b| {
                        b.child(
                            div()
                                .mt_2()
                                .text_xs()
                                .text_color(hex(Palette::TEXT_DIM))
                                .child(text::PULL_BODY_CUT),
                        )
                    }),
            );
        }
        let failed = s.trouble.clone();
        if let Some(t) = failed {
            let repo = self.pulls.from.as_ref();
            let repo = repo.map(|r| format!("{}/{}", r.owner, r.repo));
            let account = t.account.as_deref().or(self.account());
            let (_, long) = text::pull_trouble(&t.why, &repo.unwrap_or_default(), account);
            col = col.child(marked_line(IconName::TriangleAlert, Palette::WARNING, long));
        }
        let row = || div().flex().flex_row().flex_wrap().items_center().gap_2();
        if s.loading.is_some() && s.detail.is_none() {
            col = col.child(
                row()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::PULLS_LOADING)
                    .child(
                        Button::new("stop-pull")
                            .label(text::PULLS_STOP)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.stop_pull(cx))),
                    ),
            );
        } else if s.loading.is_none() && (s.trouble.is_some() || s.stopped) {
            col = col.child(
                row()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .when(s.stopped, |d| d.child(text::PULLS_STOPPED))
                    .child(
                        Button::new("retry-pull")
                            .label(text::TRY_AGAIN)
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_pull(cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        let busy = self.busy.is_some();
        col = col.child(
            row()
                .mt_1()
                .child(
                    Button::new("open-pull")
                        .icon(IconName::Download)
                        .label(text::PULL_CHECK_OUT)
                        .primary()
                        .small()
                        .disabled(busy)
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.ask_open_pull(number, w, cx)),
                        ),
                )
                .child(
                    Button::new("pull-page")
                        .icon(IconName::ExternalLink)
                        .label(text::PULL_ON_GITHUB)
                        .small()
                        .on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.open_pull_page(Some(number), cx)
                            }),
                        ),
                ),
        );
        let (missing, reading) = (s.missing, s.reading);
        let at = (s.detail.as_ref()).map(|d| (text::at_clock(s.at), d.account.clone()));
        if missing {
            col = col.child(
                div()
                    .mt_2()
                    .p_3()
                    .rounded_md()
                    .bg(hex(Palette::SUBTLE))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::PULL_NOT_HERE)
                    .child(
                        Button::new("fetch-pull")
                            .label(text::PULL_FETCH)
                            .small()
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, w, cx| this.fetch_shown_pull(w, cx))),
                    ),
            );
        } else if self.detail.is_some() {
            let title = format!("{}（{}）", text::CHANGED_FILES, files.len());
            col = col.child(self.files_header(&title, cx));
            col = col.child(self.render_file_list(FileGroup::Commit, files, cx));
        } else if reading {
            col = col.child(
                div()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::PULLS_LOADING),
            );
        }
        if let Some((at, account)) = at {
            col = col.child(
                div()
                    .mt_2()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::pull_footer(&at, &account)),
            );
        }
        col.into_any_element()
    }
}

impl Note {
    fn id(self) -> usize {
        match self {
            Note::NotGitHub => 0,
            Note::Account => 1,
            Note::Trouble => 2,
            Note::Loading => 3,
            Note::Stopped => 4,
            Note::Empty => 5,
            Note::More(_) => 6,
        }
    }
}

impl Shown {
    /// `cancel` で始めた読み込みの返事を待っているか。
    fn waits_for(&self, cancel: &Arc<AtomicBool>) -> bool {
        self.loading
            .as_ref()
            .is_some_and(|l| Arc::ptr_eq(&l.0, cancel))
    }
}

/// `取り込むブランチ → 取り込む先`。ほかの人のリポジトリからなら、持ち主を付ける。
fn branches(p: &Pull) -> String {
    match &p.fork {
        Some(owner) => format!("{owner}:{} → {}", p.head, p.base),
        None => format!("{} → {}", p.head, p.base),
    }
}

fn check_mark(c: Option<Check>) -> (IconName, Tone) {
    match c {
        Some(Check::Passed) => (IconName::CircleCheck, Palette::ADDED),
        Some(Check::Failed) => (IconName::CircleX, Palette::DANGER),
        Some(Check::Waiting) => (IconName::Clock, Palette::WARNING),
        None => (IconName::GitPullRequest, Palette::TEXT_DIM),
    }
}

/// 色の枠で囲んだ短い言葉。
fn chip(tone: Tone, label: &'static str, icon: Option<IconName>) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .px(px(6.))
        .rounded(px(4.))
        .border_1()
        .border_color(hex(tone))
        .text_color(hex(tone))
        .children(icon.map(|i| Icon::new(i).xsmall()))
        .child(label)
}

fn labeled(label: &'static str) -> Div {
    div().flex().gap_2().child(
        div()
            .w(px(64.))
            .flex_shrink_0()
            .text_color(hex(Palette::TEXT_DIM))
            .child(label),
    )
}

fn reviewers_row(all: &[(String, Verdict)]) -> Div {
    let list = div()
        .flex()
        .flex_wrap()
        .flex_1()
        .min_w_0()
        .gap_x_4()
        .gap_y_1();
    let list = if all.is_empty() {
        list.child(text::NO_REVIEWERS)
    } else {
        list.children(all.iter().map(|(who, v)| {
            let tone = match v {
                Verdict::Approved => Palette::ADDED,
                Verdict::Changes => Palette::DANGER,
                Verdict::Commented => Palette::TEXT_DIM,
                Verdict::Waiting => Palette::WARNING,
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().min_w_0().truncate().child(who.clone()))
                .child(chip(tone, text::verdict(*v), None))
        }))
    };
    labeled(text::REVIEWERS).items_start().child(list)
}

fn tests_row(c: &pulls::Checks) -> Div {
    let row = labeled(text::AUTO_TESTS);
    if c.total == 0 {
        return row.child(text::NO_TESTS);
    }
    let all = match (c.failed, c.waiting) {
        (0, 0) => Check::Passed,
        (0, _) => Check::Waiting,
        _ => Check::Failed,
    };
    let (icon, tone) = check_mark(Some(all));
    row.child(
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .child(
                div()
                    .flex_shrink_0()
                    .mt(px(1.))
                    .text_color(hex(tone))
                    .child(Icon::new(icon).small()),
            )
            .child(div().min_w_0().child(text::test_result(c))),
    )
}

/// 設定でオンにするときの確認。ここでは `gh` があるかを見るだけで、起動はしない。
pub(super) fn ask_turn_on(
    repos: Vec<String>,
    window: &mut Window,
    cx: &mut App,
    on: impl Fn(&mut App) + 'static,
) {
    let found = chosen_gh(cx).or_else(pulls::find_gh).is_some();
    let login = move |_: &App| {
        let (icon, tone, says) = if found {
            (IconName::Check, Palette::ADDED, text::GH_FOUND)
        } else {
            (
                IconName::TriangleAlert,
                Palette::WARNING,
                text::GH_NOT_FOUND_YET,
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::LOGIN),
            )
            .child(
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(hex(Palette::BORDER))
                    .bg(hex(Palette::RAISED))
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hex(Palette::TEXT))
                            .child(text::PULLS_LOGIN),
                    )
                    .child(text::PULLS_LOGIN_ABOUT)
                    .child(
                        div()
                            .mt_1()
                            .text_color(hex(tone))
                            .child(marked_line(icon, tone, says.to_string()).text_xs()),
                    ),
            )
            .into_any_element()
    };
    Confirm::new(text::SETTING_PULLS, text::PULLS_ON_MESSAGE)
        .width(540.)
        .details(text::pulls_details(&repos))
        .promise(text::PULLS_PROMISE)
        .last(login)
        .ok(text::TURN_ON)
        .open(window, cx, move |_, cx| {
            on(cx);
            true
        });
}
