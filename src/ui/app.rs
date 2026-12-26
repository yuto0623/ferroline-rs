//! アプリ全体: ツールバー・タブ・キーボード操作（仕様書 4・6 章）。

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::Repo;
use crate::settings::{AppState, ThemeSetting};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::dialogs::{self, icon_button};
use crate::ui::new_repo::CloneTab;
use crate::ui::picture_view;
use crate::ui::places::OpenTabs;
use crate::ui::pull_all;
use crate::ui::repo_view::{RepoView, RepoViewEvent};
use crate::ui::search_bar::{self, SearchBar};
use crate::ui::theme::{Palette, chrome, hex, hexa, root_bg, shade, ui_font};
use crate::ui::undo;

gpui_kit::actions!(
    ferroline,
    [
        FocusSearch,
        Reload,
        SelectPrev,
        SelectNext,
        Dismiss,
        OpenRepository,
        CloneRepository,
        CreateRepository,
        CloseTab,
        NextTab,
        PrevTab,
        MoveTabLeft,
        MoveTabRight,
        // ここから下は Mac のメニューバーから使う
        About,
        OpenSettings,
        FetchRemote,
        PullRemote,
        PullAllBranches,
        PushRemote,
        CreateBranch,
        StashChanges,
        ToggleSidebar,
        ToggleDetail,
    ]
);

const CONTEXT: &str = "Ferroline";

/// キーの割り当て（独自）。検索・再読み込み・上下移動・Esc は最初の版から入れる。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(if cfg!(target_os = "macos") {
        mac_keys()
    } else {
        windows_keys()
    });
    cx.bind_keys([
        KeyBinding::new("f5", Reload, Some(CONTEXT)),
        KeyBinding::new("up", SelectPrev, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("ctrl-tab", NextTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-pageup", MoveTabLeft, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-pagedown", MoveTabRight, Some(CONTEXT)),
    ]);
}

fn windows_keys() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("ctrl-f", FocusSearch, Some(CONTEXT)),
        KeyBinding::new("ctrl-r", Reload, Some(CONTEXT)),
        KeyBinding::new("ctrl-o", OpenRepository, Some(CONTEXT)),
        KeyBinding::new("ctrl-w", CloseTab, Some(CONTEXT)),
    ]
}

/// メニューバーには先に割り当てたキーが出るので、共通のキー（F5 など）より前に割り当てる。
fn mac_keys() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-f", FocusSearch, Some(CONTEXT)),
        KeyBinding::new("cmd-r", Reload, Some(CONTEXT)),
        KeyBinding::new("cmd-o", OpenRepository, Some(CONTEXT)),
        KeyBinding::new("cmd-w", CloseTab, Some(CONTEXT)),
        KeyBinding::new("cmd-,", OpenSettings, Some(CONTEXT)),
    ]
}

/// ドラッグ中のタブ（並べ替え）。
#[derive(Clone)]
struct DraggedTab {
    index: usize,
    name: SharedString,
}

struct TabDragPreview {
    name: SharedString,
}

impl Render for TabDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // タブの上に重ねると入る位置の縦線が隠れるので、少し下にずらして出す
        div()
            .mt(px(28.))
            .flex()
            .items_center()
            .gap_2()
            .h(px(26.))
            .opacity(0.9)
            .px_3()
            .rounded_md()
            .bg(hex(Palette::PANEL))
            .border_1()
            .border_color(hex(Palette::ACCENT))
            .text_sm()
            .text_color(hex(Palette::TEXT))
            .font(ui_font())
            .child(IconName::FolderGit2)
            .child(self.name.clone())
    }
}

/// `from` の要素を、並べ替え前の位置で数えた `slot`（その要素の前、`len` なら末尾）へ動かす。
/// 動かしたあとの位置を返す。
fn move_item<T>(items: &mut Vec<T>, from: usize, slot: usize) -> usize {
    let to = if slot > from { slot - 1 } else { slot }.min(items.len() - 1);
    let item = items.remove(from);
    items.insert(to, item);
    to
}

pub struct FerrolineApp {
    pub(super) tabs: Vec<Entity<RepoView>>,
    /// クローン中か、失敗したクローン。タブ列では `tabs` の後ろに並べる
    pub(super) clones: Vec<CloneTab>,
    pub(super) next_clone: usize,
    /// クローンの片づけが終わったら窓を閉じる
    pub(super) closing: bool,
    /// 閉じてよいかを確かめている
    pub(super) asking_to_close: bool,
    /// 見ているタブ。`tabs` の数以上なら、`clones` のほう
    pub(super) active: usize,
    /// タブのドラッグ中に、落とすと入る位置（そのタブの前。末尾ならタブの数）
    tab_drop_slot: Option<usize>,
    /// タブ列の横スクロール
    tabs_scroll: ScrollHandle,
    /// タブ列のスクロールバーのつまみをドラッグ中（押した位置の x と、そのときのずらし量）
    tabs_scrollbar_drag: Option<(Pixels, Pixels)>,
    /// 起動して前回のタブを開いている途中。タブを開いても読み込みと保存はしない
    starting: bool,
    /// 表示中のタブを読み終えたら、ほかのタブを読み込む
    load_others_pending: bool,
    pub(super) state: AppState,
    pub(super) search: Entity<InputState>,
    pub(super) search_bar: SearchBar,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl FerrolineApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = search_bar::new_input(window, cx);
        // 起動中に OS の明るさが変わったら、「OS に合わせる」のときだけ付いていく
        let theme_sub = cx.observe_window_appearance(window, |_, _, cx| {
            let appearance = cx.global::<SettingsGlobal>().0.appearance.clone();
            if appearance.theme == ThemeSetting::System {
                crate::ui::apply_theme(&appearance, cx);
                cx.refresh_windows();
            }
        });
        let sub = cx.subscribe_in(
            &search,
            window,
            |this, state, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    let q = state.read(cx).value().to_string();
                    if let Some(t) = this.active_tab() {
                        t.update(cx, |t, cx| t.set_search(q, cx));
                    }
                }
                InputEvent::PressEnter { shift, .. } => {
                    let forward = !*shift;
                    this.with_active(cx, |t, cx| t.enter_search(forward, cx));
                }
                // 欄を伸ばす・縮める
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            },
        );
        // ほかのアプリで作業して戻ってきたら、ほかの worktree の「変更あり」を調べ直す
        let back_sub = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.with_active(cx, |t, cx| {
                    t.check_places(cx);
                    t.check_pulls(false, cx);
                });
            }
        });
        let me = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            me.update(cx, |app, cx| app.may_close(window, cx))
                .unwrap_or(true)
        });
        let state = AppState::load();
        let mut app = FerrolineApp {
            tabs: Vec::new(),
            clones: Vec::new(),
            next_clone: 0,
            closing: false,
            asking_to_close: false,
            tab_drop_slot: None,
            tabs_scroll: ScrollHandle::new(),
            tabs_scrollbar_drag: None,
            starting: true,
            load_others_pending: false,
            active: 0,
            state,
            search,
            search_bar: SearchBar::default(),
            focus: cx.focus_handle(),
            _subscriptions: vec![sub, theme_sub, back_sub],
        };

        // 起動時に開くもの: 確認用の環境変数 → 前回のタブ
        let debug_open = debug_env("FERROLINE_DEBUG_OPEN");
        let to_open: Vec<PathBuf> = match &debug_open {
            Some(v) => v
                .split(';')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect(),
            None => app.state.open_tabs.clone(),
        };
        let active = app.state.active_tab;
        for p in to_open {
            app.open_path(&p, false, window, cx);
        }
        if debug_open.is_none() && active < app.tabs.len() {
            app.active = active;
            // 開くたびに最後のタブを見せようとしているので、選んでいるタブに向け直す
            app.tabs_scroll.scroll_to_item(active);
        }
        app.starting = false;
        // 表示中のタブを先に読み、ほかのタブはそれを読み終えてから読む（git の取り合いを避ける）
        if let Some(t) = app.active_tab().cloned() {
            t.update(cx, |t, cx| t.ensure_loaded(cx));
            app.load_others_pending = app.tabs.len() > 1;
        }
        app.apply_panel_state(cx);
        app.check_git_version(window, cx);
        app.focus.focus(window, cx);
        app.schedule_debug_hooks(window, cx);
        app
    }

    pub(super) fn active_tab(&self) -> Option<&Entity<RepoView>> {
        self.tabs.get(self.active)
    }

    /// クローンのタブも入れた、タブの数。
    pub(super) fn tab_count(&self) -> usize {
        self.tabs.len() + self.clones.len()
    }

    /// 見ているクローンの番号。
    fn active_clone(&self) -> Option<usize> {
        let at = self.active.checked_sub(self.tabs.len())?;
        (at < self.clones.len()).then_some(at)
    }

    /// git の有無と版を確かめる。git の起動を待つと画面が出るのが遅れるので、裏で調べる。
    fn check_git_version(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |_this, cx| {
            let version = cx
                .background_executor()
                .spawn(async { crate::git::version() })
                .await;
            cx.update(|window, cx| match version {
                None => dialogs::notify_error(window, cx, text::GIT_NOT_FOUND),
                Some(v) if v < (2, 30, 0) => {
                    dialogs::notify_error(window, cx, &text::git_too_old(v))
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// 起動時、表示中のタブを読み終えたら、残りのタブを読み込む。
    fn load_others_if_ready(&mut self, cx: &mut Context<Self>) {
        if !self.load_others_pending {
            return;
        }
        let Some(active) = self.active_tab() else {
            self.load_others_pending = false;
            return;
        };
        let a = active.read(cx);
        if !a.load_started || a.loading {
            return;
        }
        self.load_others_pending = false;
        for t in self.tabs.clone() {
            t.update(cx, |t, cx| t.ensure_loaded(cx));
        }
    }

    /// 「変更あり」の印が付くとタブの幅が広がり、選んでいるタブが列の外へ押し出されることがある。
    /// 見えていたときだけ見え続けるようにし、利用者が列を流して外したものは動かさない。
    fn keep_active_tab_visible(&self) {
        let scroll = &self.tabs_scroll;
        let visible = scroll
            .bounds_for_item(self.active)
            .is_some_and(|tab| tab_is_visible(tab, scroll.bounds(), scroll.offset().x));
        if visible {
            scroll.scroll_to_item(self.active);
        }
    }

    /// フォルダを開いてタブに加える（すでに開いていればそのタブへ移る）。
    pub fn open_path(
        &mut self,
        path: &Path,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self.add_tab(path, save, window, cx) {
            self.activate(i, window, cx);
            if save {
                self.save_state(cx);
            }
        }
    }

    /// タブに加え、その番号を返す（すでに開いていれば、そのタブの番号）。見ているタブは変えない。
    pub(super) fn add_tab(
        &mut self,
        path: &Path,
        tell: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let repo = match Repo::open(path) {
            Ok(r) => r,
            Err(e) => {
                if tell {
                    dialogs::show_git_error(window, cx, text::OPEN_REPO_FAILED, &e);
                }
                return None;
            }
        };
        if let Some(i) = self.tabs.iter().position(|t| t.read(cx).repo == repo) {
            return Some(i);
        }
        let root = repo.root().to_path_buf();
        let filter = self.state.branch_filters.get(&root).cloned();
        let view = cx.new(|cx| {
            let mut view = RepoView::new(repo, window, cx);
            view.filter = filter.unwrap_or_default();
            view
        });
        self._subscriptions.push(cx.subscribe_in(
            &view,
            window,
            |this, tab, e: &RepoViewEvent, window, cx| {
                if let RepoViewEvent::OpenPath(path) = e {
                    this.open_path(path, true, window, cx);
                }
                if matches!(e, RepoViewEvent::FilterChanged) {
                    let t = tab.read(cx);
                    let (root, filter) = (t.repo.root().to_path_buf(), t.filter.clone());
                    if this.state.set_branch_filter(&root, &filter) {
                        this.save_state(cx);
                    }
                }
                // 見ているタブだけ。読み終えたところで始まり、読んだばかりなら何もしない
                if this.active_tab() == Some(tab) {
                    tab.update(cx, |t, cx| t.check_pulls(false, cx));
                }
                this.load_others_if_ready(cx);
                this.keep_active_tab_visible();
                cx.notify()
            },
        ));
        // 後ろに並ぶクローンのタブは、1 つ右へずれる
        if self.active_clone().is_some() {
            self.active += 1;
        }
        self.tabs.push(view);
        self.state.touch_recent(&root);
        self.note_open_tabs(cx);
        Some(self.tabs.len() - 1)
    }

    /// 開いているフォルダを、どのタブからも分かるようにする。
    fn note_open_tabs(&self, cx: &mut Context<Self>) {
        let all = self.tabs.iter();
        let all = all.map(|t| t.read(cx).repo.root().to_path_buf()).collect();
        cx.set_global(OpenTabs(all));
    }

    pub(super) fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tab_count() {
            return;
        }
        // 青い点は、見ていないタブだけに付ける
        for seen in [self.active, i] {
            if let Some(t) = self.tabs.get(seen) {
                t.update(cx, |t, _| t.unseen = false);
            }
        }
        self.active = i;
        // 選んだタブがタブ列からはみ出していたら、見える位置までずらす
        self.tabs_scroll.scroll_to_item(i);
        // 検索欄はタブごとの検索語に合わせる
        let tab = self.tabs.get(i).cloned();
        let q = tab.as_ref().map(|t| t.read(cx).search.clone());
        self.search
            .update(cx, |s, cx| s.set_value(q.unwrap_or_default(), window, cx));
        self.apply_panel_state(cx);
        if !self.starting {
            if let Some(t) = tab {
                t.update(cx, |t, cx| {
                    t.ensure_loaded(cx);
                    t.check_places(cx);
                    t.check_pulls(false, cx);
                });
            }
            self.save_state(cx);
        }
        cx.notify();
    }

    pub(super) fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            self.close_clone(i - self.tabs.len(), window, cx);
            return;
        }
        let t = self.tabs.remove(i);
        let root = t.read(cx).repo.root().to_path_buf();
        self.state.touch_recent(&root);
        self.note_open_tabs(cx);
        self.after_tab_removed(i, window, cx);
    }

    /// `i` 番目のタブを取り除いたあと、見ているタブを合わせる。
    pub(super) fn after_tab_removed(
        &mut self,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 閉じたタブが左にあるか、右端のタブを閉じたときは 1 つ左へ
        if (i < self.active || self.active >= self.tab_count()) && self.active > 0 {
            self.active -= 1;
        }
        self.activate(self.active, window, cx);
        self.save_state(cx);
        cx.notify();
    }

    /// タブを `slot`（並べ替え前の位置で数えた、そのタブの前。末尾ならタブの数）へ動かす。
    /// 選択中のタブは、動いても選択したまま。
    fn move_tab(&mut self, from: usize, slot: usize, cx: &mut Context<Self>) {
        self.tab_drop_slot = None;
        if from >= self.tabs.len() || slot > self.tabs.len() {
            cx.notify();
            return;
        }
        let active = self.tabs.get(self.active).cloned();
        move_item(&mut self.tabs, from, slot);
        if let Some(active) = active {
            self.active = self.tabs.iter().position(|t| *t == active).unwrap_or(0);
        }
        self.tabs_scroll.scroll_to_item(self.active);
        self.save_state(cx);
        cx.notify();
    }

    /// 選択中のタブを左右に 1 つ動かす（端では動かさない）。
    fn move_active_tab(&mut self, right: bool, cx: &mut Context<Self>) {
        let i = self.active;
        if right && i + 1 < self.tabs.len() {
            self.move_tab(i, i + 2, cx);
        } else if !right && i > 0 && i < self.tabs.len() {
            self.move_tab(i, i - 1, cx);
        }
    }

    fn close_other_tabs(&mut self, keep: usize, window: &mut Window, cx: &mut Context<Self>) {
        if keep >= self.tabs.len() {
            return;
        }
        let kept = self.tabs[keep].clone();
        for t in &self.tabs {
            if *t != kept {
                let root = t.read(cx).repo.root().to_path_buf();
                self.state.touch_recent(&root);
            }
        }
        self.state.touch_recent(kept.read(cx).repo.root());
        self.tabs = vec![kept];
        self.note_open_tabs(cx);
        // クローン中のものは、途中でやめさせない
        self.clones.retain(CloneTab::is_running);
        self.activate(0, window, cx);
    }

    pub(super) fn save_state(&mut self, cx: &mut Context<Self>) {
        self.state.open_tabs = self
            .tabs
            .iter()
            .map(|t| t.read(cx).repo.root().to_path_buf())
            .collect();
        self.state.active_tab = self.active;
        if let Some(t) = self.active_tab() {
            let t = t.read(cx);
            self.state.sidebar_width = Some(t.sidebar_width);
            self.state.right_width = t.right_width;
            self.state.sidebar_hidden = t.sidebar_hidden;
            self.state.detail_hidden = t.detail_hidden;
        }
        if debug_env("FERROLINE_DEBUG_OPEN").is_none() {
            let _ = self.state.save();
        }
    }

    /// サイドバー・右パネルの幅と表示を、どのタブでも同じにする。
    pub(super) fn apply_panel_state(&mut self, cx: &mut Context<Self>) {
        let s = self.state.clone();
        for t in &self.tabs {
            t.update(cx, |t, cx| {
                if let Some(w) = s.sidebar_width {
                    t.sidebar_width = w;
                }
                t.right_width = s.saved_right_width();
                t.sidebar_hidden = s.sidebar_hidden;
                t.detail_hidden = s.detail_hidden;
                cx.notify();
            });
        }
    }

    fn prompt_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(text::OPEN_REPO.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(p) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| this.open_path(&p, true, window, cx))
                .ok();
        })
        .detach();
    }

    pub(super) fn with_active(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut RepoView, &mut Context<RepoView>),
    ) {
        if let Some(t) = self.active_tab() {
            t.update(cx, f);
        }
    }

    fn with_active_window(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut RepoView, &mut Window, &mut Context<RepoView>),
    ) {
        if let Some(t) = self.active_tab().cloned() {
            t.update(cx, |t, cx| f(t, window, cx));
        }
    }

    /// ↑↓。検索欄で打っている間は当たりの前後へ、ほかでは 1 行ずつ動く。
    fn move_in_list(&mut self, down: bool, window: &Window, cx: &mut Context<Self>) {
        let searching = self.search_focused(window, cx);
        self.with_active(cx, |t, cx| {
            if searching && !t.hits.is_empty() {
                t.next_match(down, cx)
            } else {
                t.move_selection(if down { 1 } else { -1 }, cx)
            }
        });
    }

    fn toggle_panel(&mut self, sidebar: bool, cx: &mut Context<Self>) {
        if sidebar {
            self.state.sidebar_hidden = !self.state.sidebar_hidden;
        } else {
            self.state.detail_hidden = !self.state.detail_hidden;
        }
        self.apply_panel_state(cx);
        let _ = self.state.save();
        cx.notify();
    }

    // ---- 設定画面 ----

    /// 開いているタブのリモート（リポジトリの名前・リモートの名前・見せてよい URL）。
    pub(super) fn open_remotes(&self, cx: &App) -> Vec<(String, String, String)> {
        let mut all = Vec::new();
        for t in self.tabs.iter().map(|t| t.read(cx)) {
            for name in &t.refs.remotes {
                all.push((t.repo.name(), name.clone(), t.shown_url(name)));
            }
        }
        all
    }

    /// 開いているタブの、GitHub のリポジトリ（owner/repo）。
    pub(super) fn open_github_repos(&self, cx: &App) -> Vec<String> {
        let mut all = Vec::new();
        for t in &self.tabs {
            for (_, r) in t.read(cx).pull_sources().into_iter().take(1) {
                let name = format!("{}/{}", r.owner, r.repo);
                if !all.contains(&name) {
                    all.push(name);
                }
            }
        }
        all
    }

    /// プルリクエストの設定が変わった。オフなら、どのタブからも消して、動いている `gh` も止める。
    pub(super) fn pulls_changed(&mut self, cx: &mut Context<Self>) {
        for (i, t) in self.tabs.clone().into_iter().enumerate() {
            t.update(cx, |t, cx| {
                if i == self.active || !t.pulls_on(cx) {
                    t.check_pulls(true, cx);
                }
            });
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.entity().downgrade();
        let repo = self.active_tab().map(|t| t.downgrade());
        crate::ui::settings_view::open(app, repo, window, cx);
    }

    /// 開いているタブのコミットを読み直す（まだ読んでいないタブは、開いたときに読む）。
    pub(super) fn reload_tabs(&mut self, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.update(cx, |t, cx| {
                if t.load_started {
                    t.reload(cx);
                }
            });
        }
    }

    // ---- 確認用フック（デバッグビルドのみ） ----

    /// 環境変数で操作を再現し、画面を撮って確かめるためのフック（仕様書 11 章）。
    /// - `FERROLINE_DEBUG_OPEN`   開くリポジトリ（`;` 区切り）
    /// - `FERROLINE_DEBUG_SELECT` 選ぶ行の番号
    /// - `FERROLINE_DEBUG_COMPARE` 選んだ行からこの行までを選び、両端を比べる
    /// - `FERROLINE_DEBUG_FILE`   開く変更ファイルの番号
    /// - `FERROLINE_DEBUG_SEARCH` 検索語
    /// - `FERROLINE_DEBUG_DIALOG` 開くダイアログ（`settings` / `branch` / `push` / `discard` / `error` / `history` / `author` / `clone` / `init` / `undo` / `ask-undo` / `tidy`）
    /// - `FERROLINE_DEBUG_BUSY`   処理中の表示に出す操作名（例: `フェッチ`）。表示だけで、操作は実行しない
    fn schedule_debug_hooks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if debug_env("FERROLINE_DEBUG_OPEN").is_none() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            this.update_in(cx, |this, window, cx| {
                if let Some(q) = debug_env("FERROLINE_DEBUG_SEARCH") {
                    this.search
                        .update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                    this.with_active(cx, |t, cx| t.set_search(q, cx));
                }
                if let Some(row) =
                    debug_env("FERROLINE_DEBUG_SELECT").and_then(|s| s.parse::<usize>().ok())
                {
                    this.with_active(cx, |t, cx| t.select_row(row, cx));
                }
                if let Some(row) =
                    debug_env("FERROLINE_DEBUG_COMPARE").and_then(|s| s.parse::<usize>().ok())
                {
                    let shift = Modifiers::shift();
                    this.with_active(cx, |t, cx| t.click_commit_row(row, shift, cx));
                }
            })
            .ok();
            cx.background_executor()
                .timer(std::time::Duration::from_millis(800))
                .await;
            this.update_in(cx, |this, window, cx| {
                if let Some(n) =
                    debug_env("FERROLINE_DEBUG_FILE").and_then(|s| s.parse::<usize>().ok())
                {
                    this.with_active(cx, |t, cx| t.debug_open_file(n, cx));
                }
                if let Some(what) = debug_env("FERROLINE_DEBUG_BUSY") {
                    this.with_active(cx, |t, cx| {
                        t.busy = Some(text::running(&what).into());
                        cx.notify();
                    });
                }
                match debug_env("FERROLINE_DEBUG_DIALOG").as_deref() {
                    Some("settings") => this.open_settings(window, cx),
                    Some("clone") => this.ask_clone(window, cx),
                    Some("init") => this.ask_init(window, cx),
                    Some("branch") => this.with_active_window(window, cx, |t, w, cx| {
                        t.ask_create_branch("HEAD".into(), w, cx)
                    }),
                    Some("undo") => this.with_active(cx, |t, cx| t.set_undo_open(true, cx)),
                    Some("ask-undo") => {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_undo(w, cx))
                    }
                    Some("tidy") => this.with_active_window(window, cx, |t, w, cx| {
                        if let Some(crate::ui::repo_view::Selection::Commit(h)) = &t.selection {
                            t.ask_tidy(h.clone(), w, cx)
                        }
                    }),
                    Some("bisect") => this.with_active_window(window, cx, |t, w, cx| {
                        if let Some(crate::ui::repo_view::Selection::Commit(h)) = &t.selection {
                            t.ask_bisect(h.clone(), w, cx)
                        }
                    }),
                    Some("history") => this.with_active_window(window, cx, |t, w, cx| {
                        t.show_file_history("README.md".into(), w, cx)
                    }),
                    Some("author") => {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_repo_author(w, cx))
                    }
                    Some("push") => {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_push(None, w, cx))
                    }
                    Some("discard") => this.with_active_window(window, cx, |t, w, cx| {
                        let p: Vec<String> = t
                            .status
                            .unstaged
                            .iter()
                            .map(|e| e.change.path.clone())
                            .collect();
                        t.ask_discard(p, w, cx)
                    }),
                    Some("error") => dialogs::show_git_error(
                        window,
                        cx,
                        &text::failed(text::PUSH),
                        &crate::git::GitError {
                            command: "git push origin main".into(),
                            message: "error: failed to push some refs to 'origin'".into(),
                        },
                    ),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }
}

/// macOS の信号機ボタン（閉じる・しまう・拡大）を置く位置（ウィンドウの左上から）。
/// タブは高さ 42px の列の下側 34px に置くので、列ではなくタブの縦の真ん中（上から 25px）に
/// ボタン（高さ 14px）の真ん中をそろえる。
pub(super) fn traffic_light_position() -> Point<Pixels> {
    point(px(14.), px(18.))
}

/// macOS で信号機ボタンのために、タブ列の左に空けておく幅。
const TRAFFIC_LIGHT_INSET: Pixels = px(84.);

/// つかむとウィンドウを動かせる所。
///
/// Windows では `window_control_area` を見て OS が動かす。macOS ではアプリが自分で動かす
/// 決まり（`TitleBar::window_options` の `app_owns_titlebar_drag`）なので、押したときに
/// `start_window_move` を呼び、ダブルクリックはシステムの設定どおり（拡大など）にする。
fn drag_area(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .window_control_area(WindowControlArea::Drag)
        .when(cfg!(target_os = "macos"), |d| {
            d.on_mouse_down(MouseButton::Left, |ev, window, _| {
                if ev.click_count >= 2 {
                    window.titlebar_double_click();
                } else {
                    window.start_window_move();
                }
            })
        })
}

/// 最小化・最大化（元に戻す）・閉じるのボタン。macOS では信号機ボタンがあるので出さない。
///
/// Windows では押したときの処理を OS に任せる（`window_control_area` の範囲を押すと、
/// OS が最小化などを行う）。幅は Windows の標準に近い 46px にする。
fn window_controls(window: &Window) -> impl IntoElement {
    let control = |id: &'static str, icon: IconName, area: WindowControlArea, close: bool| {
        div()
            .id(id)
            .window_control_area(area)
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.))
            .h_full()
            .text_color(hex(Palette::TEXT_DIM))
            .when(close, |d| {
                d.hover(|s| s.bg(hex(Palette::CLOSE)).text_color(hex(Palette::ON_CLOSE)))
            })
            .when(!close, |d| {
                d.hover(|s| s.bg(shade(0.06)).text_color(hex(Palette::TEXT)))
            })
            .child(icon)
    };
    let maximized = window.is_maximized();
    div()
        .flex()
        .flex_row()
        .h_full()
        .flex_shrink_0()
        .child(control(
            "window-min",
            IconName::WindowMinimize,
            WindowControlArea::Min,
            false,
        ))
        .child(control(
            "window-max",
            if maximized {
                IconName::WindowRestore
            } else {
                IconName::WindowMaximize
            },
            WindowControlArea::Max,
            false,
        ))
        .child(control(
            "window-close",
            IconName::WindowClose,
            WindowControlArea::Close,
            true,
        ))
}

fn debug_env(name: &str) -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var(name).ok().filter(|s| !s.is_empty())
    } else {
        None
    }
}

impl Render for FerrolineApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        picture_view::drop_used(cx);
        let title = match self.active_tab() {
            Some(t) => format!("{} — {}", t.read(cx).repo.name(), text::APP_TITLE),
            None => match self.active_clone() {
                Some(i) => format!("{} — {}", self.clones[i].request.name, text::APP_TITLE),
                None => text::APP_TITLE.to_string(),
            },
        };
        window.set_window_title(&title);

        let body = match self.active_tab() {
            Some(t) => div().flex_1().min_h_0().child(t.clone()).into_any_element(),
            None => match self.active_clone() {
                Some(i) => self.render_clone(i, cx),
                None => self.render_welcome(cx).into_any_element(),
            },
        };

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search.update(cx, |s, cx| s.focus(window, cx));
            }))
            .on_action(
                cx.listener(|this, _: &Reload, _, cx| this.with_active(cx, |t, cx| t.reload(cx))),
            )
            .on_action(
                cx.listener(|this, _: &SelectPrev, window, cx| {
                    this.move_in_list(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SelectNext, window, cx| this.move_in_list(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.search_focused(window, cx) {
                    this.clear_search(window, cx);
                    this.focus.focus(window, cx);
                } else {
                    this.with_active(cx, |t, cx| t.dismiss(cx));
                }
            }))
            .on_action(
                cx.listener(|this, _: &OpenRepository, window, cx| this.prompt_open(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CloneRepository, window, cx| this.ask_clone(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CreateRepository, window, cx| this.ask_init(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                let i = this.active;
                this.close_tab(i, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                let n = this.tab_count();
                if n > 0 {
                    let i = (this.active + 1) % n;
                    this.activate(i, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.move_active_tab(false, cx)))
            .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.move_active_tab(true, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| {
                let n = this.tab_count();
                if n > 0 {
                    let i = (this.active + n - 1) % n;
                    this.activate(i, window, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &About, window, cx| {
                let version = concat!("バージョン ", env!("CARGO_PKG_VERSION"));
                // 閉じるだけの案内なので、返事は待たない
                drop(window.prompt(
                    PromptLevel::Info,
                    text::APP_TITLE,
                    Some(version),
                    &[text::OK],
                    cx,
                ));
            }))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &FetchRemote, window, cx| {
                this.with_active_window(window, cx, |t, w, cx| t.fetch(w, cx))
            }))
            .on_action(cx.listener(|this, _: &PullRemote, window, cx| {
                this.with_active_window(window, cx, |t, w, cx| t.ask_pull(w, cx))
            }))
            .on_action(cx.listener(|this, _: &PullAllBranches, window, cx| {
                this.with_active_window(window, cx, |t, w, cx| t.pull_all(w, cx))
            }))
            .on_action(cx.listener(|this, _: &PushRemote, window, cx| {
                this.with_active_window(window, cx, |t, w, cx| t.ask_push(None, w, cx))
            }))
            .on_action(cx.listener(|this, _: &CreateBranch, window, cx| {
                this.with_active_window(window, cx, |t, w, cx| {
                    t.ask_create_branch("HEAD".into(), w, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &StashChanges, window, cx| {
                this.with_active_window(window, cx, |t, w, cx| t.ask_stash(w, cx))
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_panel(true, cx)))
            .on_action(cx.listener(|this, _: &ToggleDetail, _, cx| this.toggle_panel(false, cx)))
            // タブ列のスクロールバーのつまみは、窓のどこまで動かしても追従させる
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some((start_x, start_offset)) = this.tabs_scrollbar_drag else {
                    return;
                };
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.tabs_scrollbar_drag = None;
                    return;
                }
                if let Some(bar) = tab_scrollbar(&this.tabs_scroll) {
                    let x = start_offset - (ev.position.x - start_x) * bar.ratio;
                    this.tabs_scroll
                        .set_offset(point(x.clamp(-bar.max, px(0.)), px(0.)));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.tabs_scrollbar_drag = None),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(root_bg())
            .text_color(hex(Palette::TEXT))
            .font(ui_font())
            .child(self.render_tabs(window, cx))
            .child(self.render_toolbar(window, cx))
            .child(body)
            .children(self.render_search(window, cx))
    }
}

impl FerrolineApp {
    /// タブの下の操作の列。よく使う git の操作・検索・表示の切り替えを置く。
    fn render_toolbar(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (branch, busy, ahead, behind) = match self.active_tab() {
            Some(t) => {
                let t = t.read(cx);
                let (ahead, behind) = t.ahead_behind();
                // ブランチ名はふだんサイドバーで分かるので、隠しているときと、
                // ブランチにいないとき（detached HEAD）だけここにも出す
                let branch = match t.current_branch() {
                    Some(b) => t.sidebar_hidden.then(|| b.to_string()),
                    None => t.loaded_once.then(|| text::DETACHED_HEAD.to_string()),
                };
                (branch, t.busy.is_some() || t.is_tidying(), ahead, behind)
            }
            None => (None, false, 0, 0),
        };
        let has_repo = self.active_tab().is_some();
        let enabled = has_repo && !busy;
        let tool = |id: &'static str, icon: IconName, label: &'static str| {
            let icon = Icon::new(icon);
            Button::new(id)
                .icon(if enabled {
                    icon.text_color(hex(Palette::ACCENT))
                } else {
                    icon
                })
                .label(label)
                .ghost()
                .disabled(!enabled)
        };

        div()
            .id("toolbar")
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(48.))
            .flex_shrink_0()
            .px(px(10.))
            .bg(chrome())
            .border_b_1()
            .border_color(hex(Palette::BORDER))
            .child(
                tool("fetch", IconName::CloudDownload, text::FETCH).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| t.fetch(w, cx))
                    },
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .child(
                        tool("pull", IconName::ArrowDownToLine, text::PULL)
                            .when(behind > 0, |b| b.child(count_badge(behind.to_string())))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.with_active_window(window, cx, |t, w, cx| t.ask_pull(w, cx))
                            })),
                    )
                    .child(self.render_pull_menu_button(enabled)),
            )
            .child(
                tool("push", IconName::ArrowUpFromLine, text::PUSH)
                    .when(ahead > 0, |b| b.child(count_badge(ahead.to_string())))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_push(None, w, cx))
                    })),
            )
            .child(toolbar_line())
            .child(
                tool("branch", IconName::GitBranchPlus, text::NEW_BRANCH).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| {
                            t.ask_create_branch("HEAD".into(), w, cx)
                        })
                    },
                )),
            )
            .child(
                tool("stash", IconName::Archive, text::STASH).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_stash(w, cx))
                    },
                )),
            )
            .child(undo::render_button(self.active_tab(), enabled, window, cx))
            .when_some(branch, |d, b| {
                d.child(toolbar_line()).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .max_w(px(260.))
                        .text_sm()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(IconName::GitBranch)
                        .child(div().min_w_0().truncate().child(b)),
                )
            })
            .child(self.render_busy(cx))
            .children(
                self.active_tab()
                    .and_then(|t| pull_all::render_result(t, window, cx)),
            )
            .child(self.search_slot(cx))
            .child(
                icon_button("reload", IconName::RefreshCw, text::RELOAD)
                    .disabled(!has_repo)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.with_active(cx, |t, cx| t.reload(cx))),
                    ),
            )
            .child(
                icon_button("toggle-sidebar", IconName::PanelLeft, text::TOGGLE_SIDEBAR)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(true, cx))),
            )
            .child(
                icon_button("toggle-detail", IconName::PanelRight, text::TOGGLE_DETAIL)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(false, cx))),
            )
            .child(
                icon_button("settings", IconName::Settings, text::SETTINGS)
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
    }

    /// プルの右の「▼」。今のブランチだけか、すべてのブランチかを選ぶ。
    fn render_pull_menu_button(&self, enabled: bool) -> impl IntoElement {
        let tab = self.active_tab().cloned();
        Button::new("pull-menu")
            .icon(Icon::new(IconName::ChevronDown).size(px(14.)))
            .ghost()
            .w(px(22.))
            .px_0()
            .tooltip(text::PULL_MENU)
            .disabled(!enabled)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, window, cx| match &tab {
                Some(t) => pull_all::pull_menu(menu, t, window, cx),
                None => menu,
            })
    }

    /// git の処理中は、ツールバーのボタンの右に進行状況を出す（仕様書 6 章）。
    /// もともと空いている所に出すので、出たり消えたりしても画面はずれない。
    fn render_busy(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.active_tab().map(|t| t.read(cx));
        let busy = tab.and_then(|t| t.busy.clone());
        let stops = tab.is_some_and(|t| t.busy_stop.is_some());
        div().when_some(busy, |d, label| {
            d.flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .ml_2()
                .px_2()
                .min_w_0()
                .max_w(px(280.))
                .flex_shrink(1.)
                .rounded_md()
                .bg(hexa(Palette::ACCENT, 0.18))
                .border_1()
                .border_color(hexa(Palette::ACCENT, 0.6))
                .text_xs()
                .child(
                    gpui_kit::component::spinner::Spinner::new()
                        .small()
                        .color(hex(Palette::ACCENT)),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                )
                .when(stops, |d| {
                    d.child(
                        icon_button("stop-busy", IconName::X, text::STOP)
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.with_active(cx, |t, cx| t.stop_busy(cx))
                            })),
                    )
                })
        })
    }

    /// いちばん上の列。タブ・タブの一覧・「＋」と、窓のボタンを置く。空いている所をつかむと窓を動かせる。
    fn render_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let traffic_lights = cfg!(target_os = "macos") && !window.is_fullscreen();
        // スクロールする列にはタブだけを入れる（`scroll_to_item` の番号をタブの番号とそろえる）
        let mut row = div()
            .id("tabs")
            .flex()
            .flex_row()
            .items_end()
            .h_full()
            .max_w_full()
            .gap(px(2.))
            .track_scroll(&self.tabs_scroll)
            .overflow_x_scroll()
            // ずらし量が変わったら、はみ出しの影とスクロールバーを描き直す
            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()));
        let me = cx.entity().downgrade();
        let count = self.tabs.len();
        let dragging = cx.has_active_drag();
        let drop_slot = self.tab_drop_slot.filter(|_| dragging);
        for (i, t) in self.tabs.iter().enumerate() {
            let tr = t.read(cx);
            let active = i == self.active;
            let name = tr.repo.name();
            let path = tr.repo.root().to_path_buf();
            let dirty = !tr.status.is_clean();
            let unseen = tr.unseen && !active;
            let me2 = me.clone();
            let dragged = DraggedTab {
                index: i,
                name: name.clone().into(),
            };
            row = row.child(
                div()
                    .id(("tab", i))
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(34.))
                    .flex_shrink_0()
                    .pl_3()
                    .pr_1()
                    .rounded_t(px(8.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(chrome()))
                    .when(!active, |d| {
                        d.text_color(hex(Palette::TEXT_DIM))
                            .hover(|s| s.bg(shade(0.04)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
                    // ドラッグで並べ替える。タブの左半分なら前、右半分なら後ろに入れる
                    .on_drag(dragged, |d: &DraggedTab, _, _, cx| {
                        cx.new(|_| TabDragPreview {
                            name: d.name.clone(),
                        })
                    })
                    .on_drag_move(cx.listener(
                        move |this, ev: &DragMoveEvent<DraggedTab>, _, cx| {
                            let b = ev.bounds;
                            if !b.contains(&ev.event.position) {
                                return;
                            }
                            let slot = if ev.event.position.x < b.center().x {
                                i
                            } else {
                                i + 1
                            };
                            if this.tab_drop_slot != Some(slot) {
                                this.tab_drop_slot = Some(slot);
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(cx.listener(move |this, d: &DraggedTab, _, cx| {
                        let slot = this.tab_drop_slot.unwrap_or(i);
                        this.move_tab(d.index, slot, cx);
                    }))
                    // 入る位置に縦線を出す
                    .when(drop_slot == Some(i), |d| {
                        d.child(drop_marker().left(px(-2.)))
                    })
                    .when(drop_slot == Some(i + 1) && i + 1 == count, |d| {
                        d.child(drop_marker().right(px(-2.)))
                    })
                    .child(
                        div()
                            .text_color(hex(if active {
                                Palette::ACCENT
                            } else {
                                Palette::TEXT_DIM
                            }))
                            .child(IconName::FolderGit2),
                    )
                    // 長い名前は途中で切る（全部の名前は、タブの一覧と窓の題名で分かる）
                    .child(div().max_w(px(220.)).truncate().child(name))
                    .when(dirty, |d| {
                        d.child(div().size(px(6.)).rounded_full().bg(hex(Palette::WARNING)))
                    })
                    // 自動フェッチで、新しい変更が届いた
                    .when(unseen, |d| {
                        d.child(
                            div()
                                .id("unseen")
                                .size(px(7.))
                                .rounded_full()
                                .bg(hex(Palette::ACCENT))
                                .tooltip(|window, cx| {
                                    Tooltip::new(text::NEW_CHANGES).build(window, cx)
                                }),
                        )
                    })
                    .child(
                        icon_button(("close-tab", i), IconName::X, text::CLOSE_TAB)
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(i, window, cx)
                            })),
                    )
                    .context_menu(move |menu, _w, _cx| {
                        let (m1, m2, m3) = (me2.clone(), me2.clone(), me2.clone());
                        let (m4, m5) = (me2.clone(), me2.clone());
                        let p = path.clone();
                        menu.item(
                            PopupMenuItem::new(text::MOVE_TAB_LEFT)
                                .disabled(i == 0)
                                .on_click(move |_, _, cx| {
                                    m4.update(cx, |this, cx| this.move_tab(i, i - 1, cx)).ok();
                                }),
                        )
                        .item(
                            PopupMenuItem::new(text::MOVE_TAB_RIGHT)
                                .disabled(i + 1 >= count)
                                .on_click(move |_, _, cx| {
                                    m5.update(cx, |this, cx| this.move_tab(i, i + 2, cx)).ok();
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(text::CLOSE_TAB).on_click(move |_, window, cx| {
                                m1.update(cx, |this, cx| this.close_tab(i, window, cx)).ok();
                            }),
                        )
                        .item(PopupMenuItem::new(text::CLOSE_OTHER_TABS).on_click(
                            move |_, window, cx| {
                                m2.update(cx, |this, cx| this.close_other_tabs(i, window, cx))
                                    .ok();
                            },
                        ))
                        .separator()
                        .item(PopupMenuItem::new(text::REPO_AUTHOR).on_click(
                            move |_, window, cx| {
                                m3.update(cx, |this, cx| {
                                    if let Some(t) = this.tabs.get(i).cloned() {
                                        t.update(cx, |t, cx| t.ask_repo_author(window, cx));
                                    }
                                })
                                .ok();
                            },
                        ))
                        .item(
                            PopupMenuItem::new(text::SHOW_IN_FILE_MANAGER).on_click(
                                move |_, _, cx| {
                                    cx.open_with_system(&p);
                                },
                            ),
                        )
                    }),
            );
        }
        for (at, c) in self.clones.iter().enumerate() {
            row = row.child(self.render_clone_tab(count + at, c, cx));
        }
        // はみ出しの影とスクロールバーは、スクロールする列の上に重ねる
        let drawn = tab_scrollbar(&self.tabs_scroll);
        let scroll = self.tabs_scroll.clone();
        let me2 = me.clone();
        let mut area = div()
            .relative()
            .flex_shrink(1.)
            .min_w_0()
            .h_full()
            // `scroll_to_item` や窓の幅の変更は、この列を並べるときに初めてずらし量に反映される。
            // 影とスクロールバーを古い位置で描いていたら、次のフレームで描き直す
            .on_children_prepainted(move |_, window, _| {
                if TabScrollbar::moved(drawn.as_ref(), tab_scrollbar(&scroll).as_ref()) {
                    let me = me2.clone();
                    window.on_next_frame(move |_, cx| {
                        me.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            })
            .child(row);
        if let Some(bar) = drawn {
            let fade = |left: bool| {
                let base = hex(Palette::BASE);
                let (from, to) = (base, base.opacity(0.));
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(28.))
                    .when(left, |d| {
                        d.left_0().bg(linear_gradient(
                            90.,
                            linear_color_stop(from, 0.),
                            linear_color_stop(to, 1.),
                        ))
                    })
                    .when(!left, |d| {
                        d.right_0().bg(linear_gradient(
                            270.,
                            linear_color_stop(from, 0.),
                            linear_color_stop(to, 1.),
                        ))
                    })
            };
            let dragging = self.tabs_scrollbar_drag.is_some();
            area = area
                .when(bar.offset < px(-0.5), |d| d.child(fade(true)))
                .when(bar.offset > -bar.max + px(0.5), |d| d.child(fade(false)))
                .child(
                    // 下端の細い帯。つまみはドラッグ、帯の空いたところを押すとそこへ移る
                    div()
                        .id("tabs-scrollbar")
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(6.))
                        .group("tabs-scrollbar")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let Some(bar) = tab_scrollbar(&this.tabs_scroll) else {
                                    return;
                                };
                                let x = ev.position.x - bar.left;
                                if x < bar.thumb_x || x > bar.thumb_x + bar.thumb_w {
                                    // つまみの中心が押した位置に来るようにずらす
                                    let offset = -(x - bar.thumb_w / 2.) * bar.ratio;
                                    this.tabs_scroll
                                        .set_offset(point(offset.clamp(-bar.max, px(0.)), px(0.)));
                                }
                                let offset = this.tabs_scroll.offset().x;
                                this.tabs_scrollbar_drag = Some((ev.position.x, offset));
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom(px(1.))
                                .left(bar.thumb_x)
                                .w(bar.thumb_w)
                                .h(px(3.))
                                .rounded_full()
                                .bg(shade(if dragging { 0.45 } else { 0.26 }))
                                .group_hover("tabs-scrollbar", |s| s.h(px(5.)).bg(shade(0.4))),
                        ),
                );
        }
        let me = cx.entity().downgrade();
        let me3 = me.clone();
        div()
            .flex()
            .flex_row()
            .items_end()
            .h(px(42.))
            .flex_shrink_0()
            .child(
                // macOS では左上に信号機ボタンが乗るので、その分を空ける
                // （全画面のときはボタンが隠れるので空けない）
                drag_area("drag-left")
                    .h_full()
                    .flex_shrink_0()
                    .w(if traffic_lights {
                        TRAFFIC_LIGHT_INSET
                    } else {
                        px(10.)
                    }),
            )
            .child(area)
            // 一覧と「＋」はタブのすぐ右に置く。タブが多くて列を流すときも、押し出されずに残る
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(34.))
                    .pl_1()
                    .pr_1()
                    .gap_1()
                    .flex_shrink_0()
                    .child(
                        icon_button("tab-list", IconName::ChevronDown, text::ALL_TABS)
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
                                let Some(app) = me.upgrade() else { return menu };
                                let (names, active) = {
                                    let a = app.read(cx);
                                    let tabs = a.tabs.iter().map(|t| t.read(cx).repo.name());
                                    let clones = a.clones.iter().map(|c| c.request.name.clone());
                                    let names: Vec<String> = tabs.chain(clones).collect();
                                    (names, a.active)
                                };
                                for (i, name) in names.into_iter().enumerate() {
                                    let app = app.downgrade();
                                    menu = menu.item(
                                        PopupMenuItem::new(name).checked(i == active).on_click(
                                            move |_, window, cx| {
                                                app.update(cx, |this, cx| {
                                                    this.activate(i, window, cx)
                                                })
                                                .ok();
                                            },
                                        ),
                                    );
                                }
                                menu
                            }),
                    )
                    .child(
                        icon_button("add-tab", IconName::Plus, text::ADD_TAB)
                            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                                add_menu(menu, &me3)
                            }),
                    ),
            )
            // 空いている所をつかんでウィンドウを動かす。
            // （ボタンの上まで掴む範囲にすると、Windows がクリックを奪ってボタンが押せなくなる）
            .child(drag_area("drag-middle").flex_1().min_w(px(40.)).h_full())
            .when(!cfg!(target_os = "macos"), |d| {
                d.child(window_controls(window))
            })
    }

    /// クローンのタブ。並べ替えと右クリックのメニューは、リポジトリになってから使える。
    fn render_clone_tab(&self, i: usize, c: &CloneTab, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = i == self.active;
        let (icon, color) = if !c.is_running() {
            (IconName::CircleAlert, Palette::DANGER)
        } else if active {
            (IconName::CloudDownload, Palette::ACCENT)
        } else {
            (IconName::CloudDownload, Palette::TEXT_DIM)
        };
        let name = c.request.name.clone();
        div()
            .id(("clone-tab", i))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(34.))
            .flex_shrink_0()
            .pl_3()
            .pr_1()
            .rounded_t(px(8.))
            .text_size(px(13.))
            .cursor_pointer()
            .when(active, |d| d.bg(chrome()))
            .when(!active, |d| {
                d.text_color(hex(Palette::TEXT_DIM))
                    .hover(|s| s.bg(shade(0.04)))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
            .child(div().text_color(hex(color)).child(icon))
            .child(div().max_w(px(220.)).truncate().child(name))
            .child(
                icon_button(("close-clone", i), IconName::X, text::CLOSE_TAB)
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab(i, window, cx)
                    })),
            )
    }

    fn render_welcome(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut recent = div().flex().flex_col().gap_1().w(px(520.));
        let open: Vec<PathBuf> = self
            .tabs
            .iter()
            .map(|t| t.read(cx).repo.root().to_path_buf())
            .collect();
        let items: Vec<PathBuf> = self
            .state
            .recent
            .iter()
            .filter(|p| !open.contains(p))
            .cloned()
            .collect();
        if !items.is_empty() {
            recent = recent.child(
                div()
                    .mt_6()
                    .mb_1()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::RECENT_REPOS),
            );
        }
        for (i, p) in items.into_iter().enumerate() {
            let (p1, p2) = (p.clone(), p.clone());
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            recent =
                recent.child(
                    div()
                        .id(("recent", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(hex(Palette::BG))
                        .border_1()
                        .border_color(hex(Palette::BORDER))
                        .hover(|s| s.bg(hex(Palette::SUBTLE)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_path(&p1, true, window, cx)
                        }))
                        .child(
                            div()
                                .text_color(hex(Palette::ACCENT))
                                .child(IconName::FolderGit2),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().child(name))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(dialogs::MONO)
                                        .text_color(hex(Palette::TEXT_DIM))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(p.display().to_string()),
                                ),
                        )
                        .child(
                            icon_button(("forget", i), IconName::X, text::REMOVE_FROM_RECENT)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.state.recent.retain(|r| *r != p2);
                                    let _ = this.state.save();
                                    cx.notify();
                                })),
                        ),
                );
        }
        div()
            .id("welcome")
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .pt(px(90.))
            .overflow_y_scroll()
            .child(
                div()
                    .text_color(hex(Palette::ACCENT))
                    .text_size(px(40.))
                    .child(IconName::GitCommitHorizontal),
            )
            .child(
                div()
                    .mt_2()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child(text::APP_TITLE),
            )
            .child(div().mt_6().text_base().child(text::NO_REPO_TITLE))
            .child(
                div()
                    .mt_1()
                    .text_sm()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::NO_REPO_HINT),
            )
            .child(
                div()
                    .mt_4()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("open-repo")
                            .icon(IconName::FolderOpen)
                            .label(text::OPEN_FOLDER_DOTS)
                            .primary()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.prompt_open(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("clone-repo")
                            .icon(IconName::CloudDownload)
                            .label(text::CLONE_DOTS)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.ask_clone(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("create-repo")
                            .icon(IconName::FolderPlus)
                            .label(text::CREATE_DOTS)
                            .on_click(cx.listener(|this, _, window, cx| this.ask_init(window, cx))),
                    ),
            )
            .child(recent)
    }
}

impl RepoView {
    /// 確認用: n 番目の変更ファイルを開く。
    pub fn debug_open_file(&mut self, n: usize, cx: &mut Context<Self>) {
        use crate::git::ops::DiffTarget;
        use crate::ui::repo_view::{OpenFile, Selection};
        match self.selection {
            Some(Selection::Uncommitted) => {
                // 画面と同じ順（コンフリクト → 未ステージ → ステージ済み）
                let all: Vec<(DiffTarget, crate::git::FileChange)> = self
                    .status
                    .conflicts()
                    .map(|e| (DiffTarget::Conflict, e.change.clone()))
                    .chain(
                        self.status
                            .unstaged
                            .iter()
                            .filter(|e| e.conflict.is_none())
                            .map(|e| {
                                let t = if e.change.kind == crate::git::ChangeKind::Untracked {
                                    DiffTarget::Untracked
                                } else {
                                    DiffTarget::Unstaged
                                };
                                (t, e.change.clone())
                            }),
                    )
                    .chain(
                        self.status
                            .staged
                            .iter()
                            .map(|e| (DiffTarget::Staged, e.change.clone())),
                    )
                    .collect();
                if let Some((t, f)) = all.get(n).cloned() {
                    self.open(
                        OpenFile {
                            target: t,
                            path: f.path,
                            old_path: f.old_path,
                        },
                        cx,
                    );
                }
            }
            _ => {
                if let Some(f) = self.detail.as_ref().and_then(|d| d.files.get(n)).cloned() {
                    self.open_commit_file(&f, cx);
                }
            }
        }
    }
}

/// 「＋」のメニュー。
fn add_menu(menu: PopupMenu, app: &WeakEntity<FerrolineApp>) -> PopupMenu {
    type Run = fn(&mut FerrolineApp, &mut Window, &mut Context<FerrolineApp>);
    let item = |label, icon, run: Run| {
        let app = app.clone();
        PopupMenuItem::new(label)
            .icon(icon)
            .on_click(move |_, window, cx| {
                app.update(cx, |app, cx| run(app, window, cx)).ok();
            })
    };
    menu.min_w(px(230.))
        .item(
            // 割り当てたキーも右に出す
            item(text::OPEN_FOLDER_DOTS, IconName::FolderOpen, |a, w, cx| {
                a.prompt_open(w, cx)
            })
            .action(Box::new(OpenRepository)),
        )
        .item(item(
            text::CLONE_DOTS,
            IconName::CloudDownload,
            |a, w, cx| a.ask_clone(w, cx),
        ))
        .item(item(text::CREATE_DOTS, IconName::FolderPlus, |a, w, cx| {
            a.ask_init(w, cx)
        }))
}

/// ツールバーの区切りの縦線。
fn toolbar_line() -> Div {
    div()
        .w(px(1.))
        .h(px(20.))
        .mx_1()
        .flex_shrink_0()
        .bg(hex(Palette::BORDER))
}

/// プル・プッシュのボタンに出す、取り込んでいない／送っていないコミットの数。
pub(super) fn count_badge(n: String) -> Div {
    div()
        .px(px(6.))
        .rounded_full()
        .bg(hex(Palette::ACCENT))
        .text_color(hex(Palette::ON_ACCENT))
        .text_size(px(11.))
        .line_height(px(16.))
        .child(n)
}

/// タブを落とすと入る位置の縦線。
fn drop_marker() -> Div {
    div()
        .absolute()
        .top(px(4.))
        .bottom(px(4.))
        .w(px(3.))
        .rounded_full()
        .bg(hex(Palette::ACCENT))
}

/// タブ（ずらす前の位置）が、列の中に端まで見えているか。
fn tab_is_visible(tab: Bounds<Pixels>, view: Bounds<Pixels>, offset: Pixels) -> bool {
    let slack = px(0.5);
    tab.left() + offset >= view.left() - slack && tab.right() + offset <= view.right() + slack
}

/// タブ列のスクロールバーの寸法。
#[derive(Clone, Copy)]
struct TabScrollbar {
    /// 列の左端（窓の座標）
    left: Pixels,
    /// 今のずらし量（0 から -max）
    offset: Pixels,
    max: Pixels,
    thumb_x: Pixels,
    thumb_w: Pixels,
    /// つまみを 1 px 動かしたときの、列のずらし量
    ratio: f32,
}

impl TabScrollbar {
    /// 描いたときの寸法と今の寸法が、見て分かるほど違うか。
    fn moved(drawn: Option<&Self>, now: Option<&Self>) -> bool {
        let differs = |a: Pixels, b: Pixels| (a - b).abs() > px(0.5);
        match (drawn, now) {
            (None, None) => false,
            (Some(a), Some(b)) => {
                differs(a.offset, b.offset)
                    || differs(a.max, b.max)
                    || differs(a.thumb_x, b.thumb_x)
                    || differs(a.thumb_w, b.thumb_w)
            }
            _ => true,
        }
    }
}

/// 今のタブ列のスクロールバー。はみ出していなければ None。
fn tab_scrollbar(scroll: &ScrollHandle) -> Option<TabScrollbar> {
    tab_scrollbar_at(scroll.bounds(), scroll.max_offset().x, scroll.offset().x)
}

fn tab_scrollbar_at(bounds: Bounds<Pixels>, max: Pixels, offset: Pixels) -> Option<TabScrollbar> {
    let view = bounds.size.width;
    if max <= px(0.5) || view <= px(0.) {
        return None;
    }
    let offset = offset.clamp(-max, px(0.));
    let thumb_w = (view * (view / (view + max))).max(px(32.)).min(view);
    let track = view - thumb_w;
    let thumb_x = if track > px(0.) {
        track * (-offset / max)
    } else {
        px(0.)
    };
    Some(TabScrollbar {
        left: bounds.origin.x,
        offset,
        max,
        thumb_x,
        thumb_w,
        ratio: if track > px(0.) { max / track } else { 0. },
    })
}

#[cfg(test)]
mod tests {
    use super::{TabScrollbar, move_item, tab_is_visible, tab_scrollbar_at};
    use gpui_kit::{Bounds, point, px, size};

    /// 幅 100 の列から 100 はみ出しているときの、ずらし量ごとのスクロールバー。
    fn bar(offset: f32) -> Option<TabScrollbar> {
        let bounds = Bounds::new(point(px(84.), px(0.)), size(px(100.), px(42.)));
        tab_scrollbar_at(bounds, px(100.), px(offset))
    }

    #[test]
    fn tab_scrollbar_follows_the_offset() {
        let at = |offset| bar(offset).unwrap();
        assert_eq!((at(0.).thumb_x, at(0.).thumb_w), (px(0.), px(50.)));
        assert_eq!(at(-50.).thumb_x, px(25.));
        assert_eq!(at(-100.).thumb_x, px(50.));
        // 行き過ぎたずらし量でも、つまみは列の中に収まる
        assert_eq!(at(-500.).thumb_x, px(50.));
        // はみ出していなければ出さない
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(42.)));
        assert!(tab_scrollbar_at(bounds, px(0.), px(0.)).is_none());
    }

    #[test]
    fn tab_visibility_counts_the_offset() {
        let view = Bounds::new(point(px(84.), px(0.)), size(px(100.), px(42.)));
        let tab = |x: f32| Bounds::new(point(px(x), px(8.)), size(px(40.), px(34.)));
        assert!(tab_is_visible(tab(84.), view, px(0.)));
        assert!(tab_is_visible(tab(144.), view, px(0.)));
        // 一部でもはみ出していれば、見えているとは数えない
        assert!(!tab_is_visible(tab(150.), view, px(0.)));
        assert!(tab_is_visible(tab(150.), view, px(-10.)));
        assert!(!tab_is_visible(tab(84.), view, px(-10.)));
    }

    #[test]
    fn tab_scrollbar_is_redrawn_only_when_it_moved() {
        let (start, end) = (bar(0.), bar(-100.));
        assert!(TabScrollbar::moved(end.as_ref(), start.as_ref()));
        assert!(TabScrollbar::moved(None, start.as_ref()));
        assert!(TabScrollbar::moved(start.as_ref(), None));
        // 同じ位置なら描き直さない（描き直しが続かないこと）
        assert!(!TabScrollbar::moved(start.as_ref(), bar(0.).as_ref()));
        assert!(!TabScrollbar::moved(None, None));
    }

    fn moved(from: usize, slot: usize) -> (Vec<char>, usize) {
        let mut v = vec!['a', 'b', 'c', 'd'];
        let at = move_item(&mut v, from, slot);
        (v, at)
    }

    #[test]
    fn move_item_to_slot() {
        assert_eq!(moved(0, 2), (vec!['b', 'a', 'c', 'd'], 1));
        assert_eq!(moved(0, 4), (vec!['b', 'c', 'd', 'a'], 3));
        assert_eq!(moved(3, 0), (vec!['d', 'a', 'b', 'c'], 0));
        assert_eq!(moved(2, 1), (vec!['a', 'c', 'b', 'd'], 1));
        // 自分の前後に落としても動かない
        assert_eq!(moved(1, 1), (vec!['a', 'b', 'c', 'd'], 1));
        assert_eq!(moved(1, 2), (vec!['a', 'b', 'c', 'd'], 1));
    }
}
