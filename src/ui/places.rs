//! worktree とサブモジュール。サイドバーの行と、作成・削除・位置合わせの確認。
//!
//! 使っているリポジトリでだけ区分が出る。使っていなければ git も起動しない。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Position;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::parse::short;
use crate::git::submodule::{Drift, Held, Plan, Submodule};
use crate::git::worktree::{self, Added, Removal, Removed, Stays, Worktree, same_path};
use crate::git::{GitResult, RefKind, Repo, remote};
use crate::text;
use crate::ui::dialogs::{self, Confirm, Field, MONO, Opt};
use crate::ui::menus;
use crate::ui::new_repo::{new_name_is_ok, with_folder_picker};
use crate::ui::repo_view::{RepoView, RepoViewEvent};
use crate::ui::sidebar::sidebar_row;
use crate::ui::theme::{Palette, hex};

/// タブで開いているフォルダ。worktree を消してよいかを確かめるのに使う。
pub struct OpenTabs(pub Vec<PathBuf>);

impl Global for OpenTabs {}

/// ほかの作業フォルダとサブモジュール。
#[derive(Default)]
pub struct Places {
    pub worktrees: Vec<Worktree>,
    pub submodules: Vec<Submodule>,
    /// 変更の残っている worktree
    dirty: Vec<PathBuf>,
    /// 位置がずれているか、中に変更のあるサブモジュール
    drift: Vec<(String, Drift)>,
    /// 調べている最中なら、やめさせるための印
    checking: Option<Stopper>,
    /// 調べている間に、また変わった
    again: bool,
}

/// 手放すと、裏で調べている git を止める（タブを閉じたとき）。
pub(super) struct Stopper(pub(super) Arc<AtomicBool>);

impl Drop for Stopper {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Places {
    pub(super) fn read(repo: &Repo) -> (Vec<Worktree>, Vec<Submodule>) {
        std::thread::scope(|s| {
            let trees = s.spawn(|| repo.worktrees().unwrap_or_default());
            let subs = repo.submodules().unwrap_or_default();
            (trees.join().unwrap_or_default(), subs)
        })
    }

    pub(super) fn is_dirty(&self, w: &Worktree) -> bool {
        self.dirty.contains(&w.path)
    }

    pub(super) fn drift_of(&self, path: &str) -> Drift {
        let found = self.drift.iter().find(|(p, _)| p == path);
        found.map(|(_, d)| *d).unwrap_or_default()
    }
}

/// worktree を作る場所の候補。もとのフォルダの隣に、ブランチの名前の終わりを付けて置く。
fn suggested_place(main: &Path, branch: &str) -> PathBuf {
    let name = main.file_name().unwrap_or_default().to_string_lossy();
    let last = branch.rsplit('/').next().unwrap_or(branch);
    let last: String = last
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' => '-',
            c => c,
        })
        .collect();
    let parent = main.parent().unwrap_or(main);
    let place = |n: usize| match n {
        1 => parent.join(format!("{name}-{last}")),
        n => parent.join(format!("{name}-{last}-{n}")),
    };
    let free = (1..100).map(place).find(|p| p.symlink_metadata().is_err());
    // git から読んだ場所は「/」区切りなので、その OS の書き方にそろえる
    free.unwrap_or_else(|| place(1)).components().collect()
}

impl RepoView {
    /// ほかの worktree とサブモジュールに変更があるかを、裏で調べ直す。
    pub(super) fn check_places(&mut self, cx: &mut Context<Self>) {
        let p = &mut self.places;
        if p.worktrees.is_empty() && p.submodules.is_empty() {
            p.dirty.clear();
            p.drift.clear();
            return;
        }
        if p.checking.is_some() {
            p.again = true;
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        p.checking = Some(Stopper(cancel.clone()));
        let repo = self.repo.clone();
        let trees = p.worktrees.iter();
        let trees = trees.filter(|w| !w.missing && !w.bare && !same_path(&w.path, repo.root()));
        let trees: Vec<PathBuf> = trees.map(|w| w.path.clone()).collect();
        let subs = p.submodules.iter().filter(|s| s.fetched);
        let subs: Vec<String> = subs.map(|s| s.path.clone()).collect();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let drift = repo.submodule_drift(&subs, &cancel).ok().flatten();
                    let changed =
                        |p: &PathBuf| matches!(worktree::has_changes(p, &cancel), Ok(Some(true)));
                    let dirty: Vec<PathBuf> = trees.into_iter().filter(changed).collect();
                    (dirty, drift.unwrap_or_default())
                })
                .await;
            this.update(cx, |this, cx| {
                let p = &mut this.places;
                p.checking = None;
                if (&p.dirty, &p.drift) != (&found.0, &found.1) {
                    (p.dirty, p.drift) = found;
                    cx.notify();
                }
                if std::mem::take(&mut this.places.again) {
                    this.check_places(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `run_op` と同じだが、処理中の札の × で途中でやめられる。`op` は、やめたら None を返す。
    pub(super) fn run_stoppable<T, F, D>(
        &mut self,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: F,
        done: D,
    ) where
        T: Send + 'static,
        F: FnOnce(&Repo, &AtomicBool) -> GitResult<Option<T>> + Send + 'static,
        D: FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    {
        let free = self.busy.is_none();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        self.run_op(
            what,
            window,
            cx,
            move |r| op(r, &cancel),
            move |this, end, window, cx| match end {
                Some(v) => done(this, v, window, cx),
                None => dialogs::notify_success(window, cx, &text::stopped_midway(what)),
            },
        );
        if free && self.busy.is_some() {
            self.busy_stop = Some(stop);
        }
    }

    /// 処理中の札の ×。
    pub(super) fn stop_busy(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = self.busy_stop.take() {
            stop.store(true, Ordering::Relaxed);
            self.busy = Some(text::STOPPING.into());
            cx.emit(RepoViewEvent::Changed);
            cx.notify();
        }
    }

    pub(super) fn open_in_tab(&self, path: PathBuf, cx: &mut Context<Self>) {
        cx.emit(RepoViewEvent::OpenPath(path));
    }

    // ---------------------------------------------------------------
    // worktree
    // ---------------------------------------------------------------

    /// `branch` を開いている、ほかの worktree。
    pub(super) fn worktree_of(&self, branch: &str) -> Option<&Worktree> {
        let mut all = self.places.worktrees.iter();
        all.find(|w| w.branch.as_deref() == Some(branch) && !same_path(&w.path, self.repo.root()))
    }

    /// ほかの worktree で開いているブランチなら、切り替える操作を止めて、そこを開けるようにする。
    pub(super) fn stops_for_worktree(
        &self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(w) = self.worktree_of(branch) else {
            return false;
        };
        let (path, missing) = (w.path.clone(), w.missing);
        let mut dialog = Confirm::new(text::TITLE_OPEN_ELSEWHERE, text::DROP_OPEN_ELSEWHERE)
            .target(path.display().to_string())
            .ok(text::OPEN_IN_TAB);
        if missing {
            dialog = dialog.note(text::WORKTREE_IS_MISSING).only_close();
        }
        let run = Self::with_self(cx);
        dialog.open(window, cx, move |window, cx| {
            run(window, cx, &|this, _, cx| {
                this.open_in_tab(path.clone(), cx)
            });
            true
        });
        true
    }

    /// ほかの worktree で開いているブランチなら、消す操作を止める。
    pub(super) fn keeps_worktree_branch(
        &self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(w) = self.worktree_of(branch) else {
            return false;
        };
        Confirm::new(text::TITLE_OPEN_ELSEWHERE, text::NOT_WHILE_OPEN_ELSEWHERE)
            .target(w.path.display().to_string())
            .only_close()
            .open(window, cx, |_, _| true);
        true
    }

    pub fn ask_add_worktree(
        &mut self,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let main = self.places.worktrees.first().filter(|w| !w.bare);
        let main = main.map_or(self.repo.root(), |w| w.path.as_path());
        let place = suggested_place(main, &branch);
        let field = Field::new(text::PLACE_FIELD, &place.display().to_string(), window, cx);
        // 長い場所でも、作るフォルダの名前が見えるようにする
        field.state.update(cx, |s, cx| {
            let end = s.value().encode_utf16().count() as u32;
            s.set_cursor_position(Position::new(0, end), window, cx)
        });
        // 選んだフォルダがもうあるなら、その中に作る
        let (state, name) = (field.state.clone(), place.file_name().map(PathBuf::from));
        let field = with_folder_picker(field, move |window, cx| {
            let picked = PathBuf::from(state.read(cx).value().to_string());
            if let Some(name) = &name
                && picked.is_dir()
            {
                let inside = picked.join(name).display().to_string();
                state.update(cx, |s, cx| s.set_value(inside, window, cx));
            }
        });
        let open = Opt::new(text::OPEN_AFTER_ADD, true);
        let (f, o) = (field.clone(), open.clone());
        let repo = self.repo.clone();
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_ADD_WORKTREE, text::ADD_WORKTREE_ABOUT)
            .width(560.)
            .target(branch.clone())
            .field(field)
            .option(open)
            .note(text::ADD_WORKTREE_NOTE)
            .ok(text::MAKE)
            .open(window, cx, move |window, cx| {
                let typed = f.value(cx);
                let path = PathBuf::from(&typed);
                let problem = if typed.ends_with(std::path::is_separator)
                    || !path.is_absolute()
                    || path.file_name().is_none()
                {
                    Some(text::PLACE_INCOMPLETE)
                } else if !new_name_is_ok(&path) {
                    Some(text::FOLDER_NAME_INVALID)
                } else if path.symlink_metadata().is_ok() {
                    Some(text::FOLDER_EXISTS)
                } else if !path.parent().is_some_and(Path::is_dir) {
                    Some(text::PARENT_MISSING)
                } else if repo.shows_inside(&path) {
                    Some(text::WORKTREE_INSIDE_REPO)
                } else {
                    None
                };
                if let Some(problem) = problem {
                    dialogs::notify_error(window, cx, problem);
                    return false;
                }
                let open = o.get();
                run(window, cx, &|this, window, cx| {
                    this.add_worktree(path.clone(), branch.clone(), open, window, cx)
                });
                true
            });
    }

    pub(super) fn add_worktree(
        &mut self,
        path: PathBuf,
        branch: String,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (at, b) = (path.clone(), branch.clone());
        self.run_stoppable(
            text::ADD_WORKTREE_OP,
            window,
            cx,
            move |r, cancel| r.add_worktree(&at, &b, cancel),
            move |this, added, window, cx| {
                match added {
                    Added::Done => {
                        dialogs::notify_success(window, cx, &text::worktree_added(&branch))
                    }
                    // できてはいるので、開けるようにしたうえで、何が起きたかを見せる
                    Added::Trouble(e) => {
                        dialogs::show_git_error(window, cx, text::WORKTREE_WITH_TROUBLE, &e)
                    }
                }
                if open {
                    this.open_in_tab(path, cx);
                }
            },
        );
    }

    /// worktree を消してよいかを調べてから、確認を出す。
    pub fn ask_remove_worktree(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_stoppable(
            text::CHECK_WORKTREE_OP,
            window,
            cx,
            move |r, cancel| r.worktree_removal(&path, cancel),
            |_, found, window, cx| Self::show_removal(found, None, window, cx),
        );
    }

    /// 消す前に分かったことを出す。消せるなら、確認にする。
    fn show_removal(
        found: Removal,
        before: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let w = &found.worktree;
        let shown = w.path.display().to_string();
        let tabs = cx.try_global::<OpenTabs>();
        let in_tab = tabs.is_some_and(|t| t.0.iter().any(|p| same_path(p, &w.path)));
        let why = match &found.stays {
            Some(why) => Some(text::worktree_stays(why)),
            None if in_tab => Some(text::OPEN_IN_ANOTHER_TAB.to_string()),
            None => None,
        };
        if let Some(why) = why {
            let mut dialog = Confirm::new(text::TITLE_CANNOT_REMOVE_WORKTREE, why)
                .width(520.)
                .target(shown);
            if let Some(Stays::Changed(files) | Stays::Submodules(files)) = &found.stays {
                dialog = dialog.figure(file_box(files)).danger_target();
            }
            let dialog = dialog.note(text::NOTHING_REMOVED).only_close();
            dialog.open(window, cx, |_, _| true);
            return;
        }
        let (title, about, ok) = if w.missing {
            let about = text::CONFIRM_FORGET_WORKTREE.to_string();
            (text::TITLE_FORGET_WORKTREE, about, text::FORGET)
        } else {
            let about = text::confirm_remove_worktree(w.branch.as_deref());
            (text::TITLE_REMOVE_WORKTREE, about, text::DELETE)
        };
        let mut dialog = Confirm::new(title, about)
            .width(520.)
            .target(shown)
            .ok(ok)
            .danger();
        if !found.ignored.is_empty() {
            dialog = dialog
                .figure(file_box(&found.ignored))
                .warning(text::ignored_leftovers(found.ignored.len()))
                .agree(Opt::new(text::AGREE_REMOVE_IGNORED, false));
        }
        if let Some(before) = before {
            dialog = dialog.note(before);
        }
        let run = Self::with_self(cx);
        dialog.open(window, cx, move |window, cx| {
            let (path, agreed) = (found.worktree.path.clone(), found.ignored.clone());
            run(window, cx, &|this, window, cx| {
                this.remove_worktree(path.clone(), agreed.clone(), window, cx)
            });
            true
        });
    }

    fn remove_worktree(
        &mut self,
        path: PathBuf,
        agreed: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        self.run_stoppable(
            text::REMOVE_WORKTREE_OP,
            window,
            cx,
            move |r, cancel| r.remove_worktree(&path, &agreed, cancel),
            move |_, end, window, cx| match end {
                Removed::Done => {
                    dialogs::notify_success(window, cx, &text::worktree_removed(&name))
                }
                Removed::Left(path) => {
                    Confirm::new(text::TITLE_WORKTREE_LEFT, text::worktree_left(&path))
                        .width(520.)
                        .only_close()
                        .open(window, cx, |_, _| true)
                }
                Removed::Changed(now) => {
                    Self::show_removal(*now, Some(text::WORKTREE_CHANGED), window, cx)
                }
            },
        );
    }

    // ---------------------------------------------------------------
    // サブモジュール
    // ---------------------------------------------------------------

    /// 記録された位置に合わせる（取得していなければ、取得する）。つなぐ先を見せてから始める。
    pub fn ask_align_submodule(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_op(
            text::CHECK_SUBMODULE_OP,
            window,
            cx,
            move |r| r.submodule_plan(&path),
            |_, plan, window, cx| Self::show_plan(plan, window, cx),
        );
    }

    fn show_plan(plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(why) = &plan.held {
            return show_held(&plan.path, why, window, cx);
        }
        if plan.from.as_ref() == Some(&plan.to) {
            return dialogs::notify_success(window, cx, text::ALREADY_THERE);
        }
        let to = short(&plan.to);
        let (title, about, ok, place) = match &plan.from {
            Some(from) => (
                text::TITLE_ALIGN_SUBMODULE,
                text::ALIGN_ABOUT,
                text::ALIGN,
                format!("{} → {to}", short(from)),
            ),
            None => (
                text::TITLE_GET_SUBMODULE,
                text::GET_ABOUT,
                text::GET,
                to.to_string(),
            ),
        };
        let connects = if plan.connects {
            remote::redact(&plan.url)
        } else {
            text::NO_CONNECTION.to_string()
        };
        let run = Self::with_self(cx);
        Confirm::new(title, about)
            .width(520.)
            .target(plan.path.clone())
            .details(vec![(text::POSITION, place), (text::CONNECTS_TO, connects)])
            .ok(ok)
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, window, cx| {
                    this.align_submodule(plan.clone(), window, cx)
                });
                true
            });
    }

    fn align_submodule(&mut self, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        let path = plan.path.clone();
        self.run_stoppable(
            text::ALIGN_OP,
            window,
            cx,
            move |r, cancel| r.submodule_update(&plan, cancel),
            move |_, end, window, cx| match end {
                Ok(()) => {
                    let name = path.rsplit('/').next().unwrap_or(&path);
                    dialogs::notify_success(window, cx, &text::submodule_aligned(name))
                }
                Err(why) => show_held(&path, &why, window, cx),
            },
        );
    }

    // ---------------------------------------------------------------
    // サイドバーの行
    // ---------------------------------------------------------------

    pub(super) fn worktree_row(
        &self,
        i: usize,
        view: &WeakEntity<RepoView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let w = self.places.worktrees[i].clone();
        let here = same_path(&w.path, self.repo.root());
        let known = self.index_of.contains_key(&w.head);
        let note = if here {
            Some(quiet(text::HERE_NOW))
        } else if w.missing {
            Some(quiet(text::FOLDER_MISSING).text_color(hex(Palette::WARNING)))
        } else if self.places.is_dirty(&w) {
            Some(with_dot(text::HAS_CHANGES))
        } else {
            None
        };
        let mut tip = w.path.display().to_string();
        match &w.branch {
            Some(b) => tip.push_str(&format!("\n{b}")),
            None if !w.bare => tip.push_str(&format!("\n{}", short(&w.head))),
            None => {}
        }
        if let Some(why) = &w.locked {
            tip.push_str(&format!("\n{}", text::WORKTREE_LOCKED));
            if !why.trim().is_empty() {
                tip.push_str(&format!(": {}", why.trim()));
            }
        }
        let opens = !here && !w.missing && !w.bare;
        let (v, for_menu) = (view.clone(), w.clone());
        sidebar_row(("worktree", i), 1)
            .when(w.missing, |d| d.text_color(hex(Palette::TEXT_FAINT)))
            .child(mark(IconName::FolderGit2, tip))
            .child(name(w.name()))
            .when(w.locked.is_some(), |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(Icon::new(IconName::Lock).xsmall()),
                )
            })
            .children(note)
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    if opens {
                        this.open_in_tab(w.path.clone(), cx);
                    }
                } else if known {
                    this.select_commit_hash(&w.head, cx);
                }
            }))
            .context_menu(move |m, _w, _cx| menus::worktree_menu(m, &v, &for_menu, here))
            .into_any_element()
    }

    pub(super) fn submodule_row(
        &self,
        i: usize,
        view: &WeakEntity<RepoView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = self.places.submodules[i].clone();
        let drift = self.places.drift_of(&s.path);
        let note = if !s.fetched {
            Some(quiet(text::SUBMODULE_NOT_FETCHED))
        } else if drift.moved {
            Some(quiet(text::SUBMODULE_MOVED_AWAY).text_color(hex(Palette::WARNING)))
        } else if drift.dirty {
            Some(with_dot(text::HAS_CHANGES))
        } else {
            None
        };
        let tip = format!("{}\n{}", s.path, remote::redact(&s.url));
        let dir = self.repo.submodule_dir(&s.path);
        let (v, moved, for_menu) = (view.clone(), drift.moved, s.clone());
        sidebar_row(("submodule", i), 1)
            .when(!s.fetched, |d| d.text_color(hex(Palette::TEXT_FAINT)))
            .child(mark(IconName::Package, tip))
            .child(name(s.title().to_string()))
            .children(note)
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.click_count() >= 2 && s.fetched {
                    this.open_in_tab(dir.clone(), cx);
                }
            }))
            .context_menu(move |m, _w, _cx| menus::submodule_menu(m, &v, &for_menu, moved))
            .into_any_element()
    }

    /// 手元のブランチの行か。右クリックで worktree を作れるかの判断に使う。
    pub(super) fn can_open_beside(&self, l: &crate::git::RefLabel) -> bool {
        l.kind == RefKind::Branch
            && !l.other_worktree
            && self.current_branch() != Some(l.name.as_str())
    }
}

fn show_held(path: &str, why: &Held, window: &mut Window, cx: &mut App) {
    let mut dialog = Confirm::new(text::TITLE_CANNOT_ALIGN, text::submodule_held(why))
        .width(520.)
        .target(path.to_string());
    if let Held::Changed(files) | Held::InTheWay(files) = why {
        dialog = dialog.figure(file_box(files)).danger_target();
    }
    let dialog = dialog.note(text::NOTHING_CHANGED).only_close();
    dialog.open(window, cx, |_, _| true);
}

/// 残っているファイルの一覧。
fn file_box(files: &[String]) -> impl Fn(&App) -> AnyElement + 'static {
    let files = text::some_files(files);
    move |_| {
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(hex(Palette::SUBTLE))
            .font_family(MONO)
            .text_xs()
            .child(files.clone())
            .into_any_element()
    }
}

/// 行の頭の印。行全体に説明を付けると、すぐ右クリックしたときにメニューの上に残る。
fn mark(icon: IconName, tip: String) -> Stateful<Div> {
    let tip = SharedString::from(tip);
    div()
        .id("mark")
        .flex_shrink_0()
        .text_color(hex(Palette::TEXT_DIM))
        .child(icon)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
}

fn name(name: String) -> Div {
    div().flex_1().min_w_0().truncate().child(name)
}

fn quiet(note: &'static str) -> Div {
    div()
        .flex_shrink_0()
        .text_xs()
        .text_color(hex(Palette::TEXT_DIM))
        .child(note)
}

fn with_dot(note: &'static str) -> Div {
    let dot = div().size(px(6.)).rounded_full().bg(hex(Palette::WARNING));
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(5.))
        .child(dot)
        .child(quiet(note))
}

#[cfg(test)]
mod tests {
    use super::suggested_place;

    #[test]
    fn places_beside_the_main_folder() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("site");
        let name = |b: &str| {
            let p = suggested_place(&main, b);
            assert_eq!(p.parent(), Some(dir.path()));
            p.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!(name("fix/mail"), "site-mail");
        assert_eq!(name("a|b"), "site-a-b");
        std::fs::create_dir(dir.path().join("site-mail")).unwrap();
        assert_eq!(name("fix/mail"), "site-mail-2");
    }
}
