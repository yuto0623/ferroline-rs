//! クローンと新規作成。入力のダイアログと、クローン中・失敗したときのタブ。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::*;

use crate::git::create::{self, CloneError, CloneRequest, Cloned, Place, Progress};
use crate::git::remote;
use crate::text;
use crate::ui::app::FerrolineApp;
use crate::ui::dialogs::{self, Confirm, Field, MONO, Opt, v_flex_gap};
use crate::ui::remotes::accept;
use crate::ui::theme::{Palette, Tone, hex, shade};

/// 進み具合を画面に写す間隔。
const TICK: Duration = Duration::from_millis(100);
/// 打ち終わってから、場所の中を調べるまでの間。
const TYPING: Duration = Duration::from_millis(250);

/// クローン中か、失敗したクローンのタブ。終わるとリポジトリのタブに変わる。
pub(super) struct CloneTab {
    id: usize,
    pub(super) request: CloneRequest,
    cancel: Arc<AtomicBool>,
    state: CloneState,
}

enum CloneState {
    Running(Progress),
    Failed(CloneError),
}

impl CloneTab {
    pub(super) fn is_running(&self) -> bool {
        matches!(self.state, CloneState::Running(_))
    }

    #[cfg(test)]
    pub(super) fn error(&self) -> Option<&CloneError> {
        match &self.state {
            CloneState::Running(_) => None,
            CloneState::Failed(e) => Some(e),
        }
    }
}

/// 裏のクローンが書き、画面が読む。
#[derive(Default)]
struct Shared {
    progress: Progress,
    end: Option<Result<Cloned, CloneError>>,
}

impl FerrolineApp {
    // ---- 入力 ----

    /// 新しく作るものの置き場所の候補。前に使った所、開いているリポジトリの隣、ホームの順。
    fn default_parent(&self, cx: &App) -> PathBuf {
        let beside = |p: &Path| p.parent().map(Path::to_path_buf);
        let last = self.state.clone_parent.clone().filter(|p| p.is_dir());
        last.or_else(|| {
            self.active_tab()
                .and_then(|t| beside(t.read(cx).repo.root()))
        })
        .or_else(|| self.state.recent.iter().find_map(|p| beside(p)))
        .or_else(std::env::home_dir)
        // git から読んだ場所は「/」区切りなので、その OS の書き方にそろえる
        .map(|p| p.components().collect())
        .unwrap_or_default()
    }

    pub(super) fn ask_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = CloneRequest {
            url: String::new(),
            parent: self.default_parent(cx),
            name: String::new(),
            submodules: false,
        };
        self.ask_clone_with(request, None, window, cx);
    }

    /// `retry` は、失敗して入力に戻ってきたタブ。
    fn ask_clone_with(
        &mut self,
        request: CloneRequest,
        retry: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = Field::new(text::URL_FIELD, &request.url, window, cx);
        let parent = request.parent.display().to_string();
        let parent = Field::new(text::PARENT_FIELD, &parent, window, cx);
        let parent = with_folder_picker(parent, |_, _| {});
        let name = Field::new(text::FOLDER_NAME_FIELD, &request.name, window, cx);
        let submodules = Opt::new(text::WITH_SUBMODULES, request.submodules);

        // フォルダの名前は URL に合わせて変える。手で直したあとは変えない
        let made = RefCell::new(create::folder_name(&request.url));
        let n = name.state.clone();
        window
            .subscribe(&url.state, cx, move |url, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    let new = create::folder_name(&url.read(cx).value());
                    let old = made.replace(new.clone());
                    if *n.read(cx).value() == *old {
                        n.update(cx, |s, cx| s.set_value(new, window, cx));
                    }
                    window.refresh();
                }
            })
            .detach();
        for field in [&parent, &name] {
            redraw_on_change(&field.state, window, cx);
        }

        let (u, p, n, s) = (
            url.clone(),
            parent.clone(),
            name.clone(),
            submodules.clone(),
        );
        let (u2, p2, n2) = (url.clone(), parent.clone(), name.clone());
        let app = cx.entity().downgrade();
        Confirm::new(text::TITLE_CLONE, "")
            .field(url)
            .field(parent)
            .field(name)
            .live(move |cx| {
                let (url, parent, name) = (u2.value(cx), p2.value(cx), n2.value(cx));
                let mut notes = v_flex_gap().gap_1();
                if !parent.is_empty() && !name.is_empty() {
                    let target = Path::new(&parent).join(&name).display().to_string();
                    notes = notes.child(
                        div().child(text::CLONE_TARGET).child(
                            div()
                                .font_family(MONO)
                                .font_weight(FontWeight::BOLD)
                                .text_color(hex(Palette::TEXT))
                                .child(target),
                        ),
                    );
                }
                notes = notes.child(text::CLONE_LOGIN_NOTE);
                if remote::redact(&url) != url {
                    notes = notes.child(
                        div()
                            .text_color(hex(Palette::DANGER))
                            .child(text::CLONE_URL_HAS_LOGIN),
                    );
                }
                notes.into_any_element()
            })
            .option(submodules)
            .ok(text::CLONE)
            .open(window, cx, move |window, cx| {
                let request = CloneRequest {
                    url: u.value(cx),
                    parent: PathBuf::from(p.value(cx)),
                    name: n.value(cx),
                    submodules: s.get(),
                };
                if !accept(remote::check_url(&request.url), window, cx) {
                    return false;
                }
                let problem = if !create::is_folder_name(&request.name) {
                    Some(text::FOLDER_NAME_INVALID)
                } else if !request.parent.is_absolute() || !request.parent.is_dir() {
                    Some(text::PARENT_MISSING)
                } else if request.target().symlink_metadata().is_ok() {
                    Some(text::FOLDER_EXISTS)
                } else {
                    None
                };
                if let Some(problem) = problem {
                    dialogs::notify_error(window, cx, problem);
                    return false;
                }
                app.update(cx, |app, cx| app.start_clone(request, retry, window, cx))
                    .ok();
                true
            });
    }

    pub(super) fn ask_init(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 区切りまで入れておき、続けて名前を打てるようにする
        let mut place = self.default_parent(cx).display().to_string();
        if !place.ends_with(std::path::is_separator) {
            place.push(std::path::MAIN_SEPARATOR);
        }
        let dir = Field::new(text::PLACE_FIELD, &place, window, cx);
        dir.state.update(cx, |s, cx| {
            s.set_selected_range(place.len()..place.len(), cx)
        });
        let looked: Rc<RefCell<Option<Place>>> = Rc::default();
        let watch = {
            let (looked, state) = (looked.clone(), dir.state.clone());
            move |window: &mut Window, cx: &mut App| {
                look_later(looked.clone(), state.clone(), window, cx)
            }
        };
        let after_pick = watch.clone();
        let dir = with_folder_picker(dir, after_pick);
        window
            .subscribe(&dir.state, cx, move |_, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    watch(window, cx);
                }
            })
            .detach();
        let branch = Field::new(text::FIRST_BRANCH_FIELD, "main", window, cx);
        let (d, b) = (dir.clone(), branch.clone());
        let app = cx.entity().downgrade();
        Confirm::new(text::TITLE_INIT_DIALOG, "")
            .field(dir)
            .field(branch)
            .live(move |_| {
                div()
                    .child(text::init_note(looked.borrow().as_ref()))
                    .into_any_element()
            })
            .ok(text::CREATE)
            .open(window, cx, move |window, cx| {
                let (dir, branch) = (d.value(cx), b.value(cx));
                let path = PathBuf::from(&dir);
                let problem = if dir.ends_with(std::path::is_separator)
                    || !path.is_absolute()
                    || path.file_name().is_none()
                {
                    Some(text::PLACE_INCOMPLETE)
                } else if branch.is_empty() || branch.starts_with('-') {
                    Some(text::BRANCH_NAME_INVALID)
                } else {
                    match create::look_at(&path, 0) {
                        Place::New { .. } if !new_name_is_ok(&path) => {
                            Some(text::FOLDER_NAME_INVALID)
                        }
                        Place::New { .. } | Place::Folder { .. } => None,
                        Place::NoParent => Some(text::PARENT_MISSING),
                        Place::File => Some(text::PLACE_IS_A_FILE),
                        Place::Repository => Some(text::ALREADY_A_REPOSITORY),
                    }
                };
                if let Some(problem) = problem {
                    dialogs::notify_error(window, cx, problem);
                    return false;
                }
                app.update(cx, |app, cx| app.init_repo(path, branch, window, cx))
                    .ok();
                true
            });
    }

    fn init_repo(
        &mut self,
        path: PathBuf,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let at = path.clone();
            let made = cx
                .background_executor()
                .spawn(async move { create::init(&at, &branch) })
                .await;
            this.update_in(cx, |this, window, cx| match made {
                Ok(()) => this.open_path(&path, true, window, cx),
                Err(e) => {
                    let title = text::failed(text::TITLE_INIT);
                    dialogs::show_git_error(window, cx, &title, &e)
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- クローン ----

    /// 新しいタブでクローンを始める。`retry` があれば、そのタブでやり直す。
    pub(super) fn start_clone(
        &mut self,
        request: CloneRequest,
        retry: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.clone_parent = Some(request.parent.clone());
        self.save_state(cx);
        let id = retry.unwrap_or(self.next_clone);
        self.next_clone = self.next_clone.max(id + 1);
        let cancel = Arc::new(AtomicBool::new(false));
        let tab = CloneTab {
            id,
            request: request.clone(),
            cancel: cancel.clone(),
            state: CloneState::Running(Progress::default()),
        };
        let at = match self.clones.iter().position(|c| c.id == id) {
            Some(at) => {
                self.clones[at] = tab;
                at
            }
            None => {
                self.clones.push(tab);
                self.clones.len() - 1
            }
        };
        self.activate(self.tabs.len() + at, window, cx);

        // 長くかかるので、ほかの処理と分け合うスレッドは使わない
        let shared = Arc::new(Mutex::new(Shared::default()));
        let writer = shared.clone();
        std::thread::spawn(move || {
            let end = create::clone(&request, &cancel, |p| {
                writer.lock().unwrap().progress = p;
            });
            writer.lock().unwrap().end = Some(end);
        });
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let (progress, end) = {
                    let mut s = shared.lock().unwrap();
                    (s.progress.clone(), s.end.take())
                };
                let ended = end.is_some();
                let alive = this.update_in(cx, |this, window, cx| match end {
                    Some(end) => this.finish_clone(id, end, window, cx),
                    None => {
                        if let Some(c) = this.clones.iter_mut().find(|c| c.id == id)
                            && let CloneState::Running(shown) = &mut c.state
                            && *shown != progress
                        {
                            *shown = progress;
                            cx.notify();
                        }
                    }
                });
                if ended || alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish_clone(
        &mut self,
        id: usize,
        end: Result<Cloned, CloneError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.clones.iter().position(|c| c.id == id) else {
            return;
        };
        let viewing = self.active == self.tabs.len() + at;
        let (path, trouble) = match end {
            // やめるのと失敗するのが重なったときは、やめたことにする
            Err(e) if !self.clones[at].cancel.load(Ordering::Relaxed) => {
                self.clones[at].state = CloneState::Failed(e);
                self.close_if_waiting(window);
                cx.notify();
                return;
            }
            Err(CloneError { left, .. }) | Ok(Cloned::Cancelled { left }) => {
                self.remove_clone(at, window, cx);
                if let Some(left) = left {
                    dialogs::notify_error(window, cx, &text::folder_left(&left));
                }
                self.close_if_waiting(window);
                return;
            }
            Ok(Cloned::Done(path)) => (path, None),
            Ok(Cloned::Partial(path, e)) => (path, Some(e)),
        };
        let name = self.clones[at].request.name.clone();
        // ほかのタブを見ている間に終わったら、タブを足すだけで、見ているタブは変えない
        if viewing {
            // 開けなかったときも、見ているタブが残るように、先に取り除く
            self.remove_clone(at, window, cx);
            self.open_path(&path, true, window, cx);
        } else {
            self.remove_clone(at, window, cx);
            if self.add_tab(&path, true, window, cx).is_some() {
                self.apply_panel_state(cx);
                self.save_state(cx);
            }
        }
        match trouble {
            Some(e) => dialogs::show_git_error(window, cx, text::CLONE_INCOMPLETE, &e),
            None if !viewing => dialogs::notify_success(window, cx, &text::cloned(&name)),
            None => {}
        }
        self.close_if_waiting(window);
        cx.notify();
    }

    /// クローンのタブを取り除き、見ているタブがずれないようにする。
    fn remove_clone(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let i = self.tabs.len() + at;
        self.clones.remove(at);
        if i == self.active {
            self.after_tab_removed(i, window, cx);
        } else if i < self.active {
            self.active -= 1;
        }
        cx.notify();
    }

    /// クローンのタブの ×。動いていればやめる（片づけ終わるとタブが消える）。
    pub(super) fn close_clone(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.clones.get(at) else { return };
        if c.is_running() {
            c.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        } else {
            self.remove_clone(at, window, cx);
        }
    }

    /// 窓を閉じてよいか。クローン中なら確かめ、途中のフォルダを片づけてから閉じる。
    pub(super) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.clones.iter().any(CloneTab::is_running) {
            return true;
        }
        if self.closing || std::mem::replace(&mut self.asking_to_close, true) {
            return false;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            text::TITLE_CLOSE_WHILE_CLONING,
            Some(text::CLOSE_WHILE_CLONING),
            &[
                PromptButton::ok(text::STOP_AND_CLOSE),
                PromptButton::cancel(text::CANCEL),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let close = matches!(answer.await, Ok(0));
            this.update_in(cx, |this, window, cx| {
                this.asking_to_close = false;
                if close {
                    this.stop_clones_and_close(window, cx);
                }
            })
            .ok();
        })
        .detach();
        false
    }

    pub(super) fn stop_clones_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing = true;
        for c in &self.clones {
            c.cancel.store(true, Ordering::Relaxed);
        }
        // 確かめている間に終わっていれば、すぐ閉じる
        self.close_if_waiting(window);
        cx.notify();
    }

    fn close_if_waiting(&self, window: &mut Window) {
        if self.closing && !self.clones.iter().any(CloneTab::is_running) {
            window.remove_window();
        }
    }

    // ---- クローンのタブの中身 ----

    pub(super) fn render_clone(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(c) = self.clones.get(at) else {
            return div().into_any_element();
        };
        let column = match &c.state {
            CloneState::Running(p) => self.render_running(c, p, cx),
            CloneState::Failed(e) => self.render_failed(c, e, cx),
        };
        div()
            .id(("clone", c.id))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .min_h_full()
                    .p_6()
                    .child(column.w_full().max_w(px(560.))),
            )
            .into_any_element()
    }

    fn render_running(&self, c: &CloneTab, p: &Progress, cx: &mut Context<Self>) -> Div {
        let id = c.id;
        let stopping = c.cancel.load(Ordering::Relaxed);
        let stage = if stopping {
            text::CLEANING_UP
        } else {
            text::clone_stage(p.stage)
        };
        let percent = p.percent.filter(|_| !stopping);
        let title = text::cloning(&c.request.name);
        let url = remote::redact(&c.request.url);
        let target = c.request.target().display().to_string();
        v_flex_gap()
            .gap_4()
            .child(heading(IconName::CloudDownload, Palette::ACCENT, title))
            .child(
                div()
                    .font_family(MONO)
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(div().child(url))
                    .child(div().child(format!("→ {target}"))),
            )
            .child(
                v_flex_gap()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_sm()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(stage))
                            .children(percent.map(|n| format!("{n}%"))),
                    )
                    .child(
                        div()
                            .id("clone-progress")
                            .role(Role::ProgressIndicator)
                            .aria_label(stage)
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .overflow_hidden()
                            .bg(shade(0.12))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .w(relative(f32::from(percent.unwrap_or(0)) / 100.))
                                    .bg(hex(Palette::ACCENT)),
                            ),
                    )
                    // 件数が出る前から場所を取り、下のボタンを動かさない
                    .child(
                        div()
                            .h(px(18.))
                            .text_xs()
                            .text_color(hex(Palette::TEXT_DIM))
                            .children((!stopping).then(|| text::clone_amount(p))),
                    ),
            )
            .child(
                div().flex().child(
                    Button::new("stop-clone")
                        .label(text::STOP)
                        .disabled(stopping)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(at) = this.clones.iter().position(|c| c.id == id) {
                                this.close_clone(at, window, cx);
                            }
                        })),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(text::STOP_CLONE_NOTE),
            )
    }

    fn render_failed(&self, c: &CloneTab, e: &CloneError, cx: &mut Context<Self>) -> Div {
        let id = c.id;
        let (back, again) = (c.request.clone(), c.request.clone());
        let hints = text::clone_hints(&e.error.message);
        let folder = match &e.left {
            Some(left) => text::folder_left(left),
            None => text::NO_FOLDER_LEFT.to_string(),
        };
        let mut why = div().p_3().rounded_md().bg(hex(Palette::SUBTLE)).text_xs();
        if !hints.is_empty() {
            why = why.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text::POSSIBLE_CAUSES),
            );
        }
        let why = why
            .text_color(hex(Palette::TEXT_DIM))
            .children(hints.iter().map(|h| div().child(format!("・{h}"))))
            .child(folder);
        v_flex_gap()
            .gap_4()
            .child(heading(
                IconName::CircleAlert,
                Palette::DANGER,
                text::CLONE_FAILED.into(),
            ))
            .child(
                div()
                    .font_family(MONO)
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(e.error.command.clone()),
            )
            .child(
                div()
                    .id("clone-error")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .p_3()
                    .rounded_md()
                    .bg(hex(Palette::SUBTLE))
                    .font_family(MONO)
                    .text_sm()
                    .text_color(hex(Palette::DANGER))
                    .child(e.error.message.clone()),
            )
            .child(why)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("clone-back")
                            .label(text::BACK_TO_INPUT)
                            .primary()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_clone_with(back.clone(), Some(id), window, cx)
                            })),
                    )
                    .child(
                        Button::new("clone-again")
                            .label(text::TRY_AGAIN)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_clone(again.clone(), Some(id), window, cx)
                            })),
                    )
                    .child(
                        Button::new("clone-close")
                            .label(text::CLOSE_TAB)
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(at) = this.clones.iter().position(|c| c.id == id) {
                                    this.close_clone(at, window, cx);
                                }
                            })),
                    ),
            )
    }
}

fn heading(icon: IconName, color: Tone, title: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .text_lg()
        .font_weight(FontWeight::SEMIBOLD)
        .child(Icon::new(icon).size(px(22.)).text_color(hex(color)))
        .child(div().min_w_0().child(title))
}

pub(super) fn new_name_is_ok(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| create::is_folder_name(&n.to_string_lossy()))
}

fn redraw_on_change(state: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    window
        .subscribe(state, cx, |_, e: &InputEvent, window, _| {
            if matches!(e, InputEvent::Change) {
                window.refresh();
            }
        })
        .detach();
}

/// 入力欄の右に「選ぶ…」を付け、選んだフォルダを欄に入れる。
pub(super) fn with_folder_picker(
    field: Field,
    picked: impl Fn(&mut Window, &mut App) + 'static,
) -> Field {
    let state = field.state.clone();
    let picked = Rc::new(picked);
    field.button(text::CHOOSE, move |window, cx| {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(text::CHOOSE_FOLDER.into()),
        });
        let (state, picked) = (state.clone(), picked.clone());
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = rx.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                cx.update(|window, cx| {
                    let path = path.display().to_string();
                    state.update(cx, |s, cx| s.set_value(path, window, cx));
                    picked(window, cx);
                    window.refresh();
                })
                .ok();
            })
            .detach();
    })
}

/// 打ち終わるのを待ち、その場所に何があるかを裏で調べて `looked` に入れる。
fn look_later(
    looked: Rc<RefCell<Option<Place>>>,
    state: Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    looked.replace(None);
    window.refresh();
    let value = state.read(cx).value();
    let path = PathBuf::from(value.trim());
    if !path.is_absolute() || value.trim().ends_with(std::path::is_separator) {
        return;
    }
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(TYPING).await;
            let current = |cx: &mut AsyncWindowContext| {
                cx.update(|_, cx| state.read(cx).value() == value)
                    .unwrap_or(false)
            };
            if !current(cx) {
                return;
            }
            let place = cx
                .background_executor()
                .spawn(async move { create::look_at(&path, text::MANY_FILES) })
                .await;
            if current(cx) {
                looked.replace(Some(place));
                cx.update(|window, _| window.refresh()).ok();
            }
        })
        .detach();
}
