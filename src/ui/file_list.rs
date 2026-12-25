//! 右パネルの変更ファイルの一覧（リスト・ツリー）。
//!
//! 右パネルは全体で 1 つのスクロールなので、一覧は全部の行の高さを場所として取り、
//! 見えている行だけを作る。行とボタンの ID は番号ではなくパスで決める。番号で決めると、
//! 押している間に読み直して行がずれたとき、別のファイルのボタンを押したことになるため。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::ops::DiffTarget;
use crate::git::{ChangeKind, FileChange, Side};
use crate::settings::FileView;
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::details::{TreeRow, build_tree};
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::menus;
use crate::ui::repo_view::{OpenFile, RepoView};
use crate::ui::theme::{Palette, Tone, hex, shade};

/// ファイルの行の高さ。
const FILE_H: f32 = 28.0;
/// フォルダの行の高さ。
const DIR_H: f32 = 22.0;
/// 見える範囲の外側に余分に作る幅（ボタンのフォーカスの枠が行からはみ出す分）。
const MARGIN: f32 = 4.0;

fn kind_color(kind: ChangeKind) -> Tone {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => Palette::ADDED,
        ChangeKind::Deleted => Palette::DANGER,
        ChangeKind::Conflicted => Palette::WARNING,
        ChangeKind::Renamed | ChangeKind::Copied => Palette::RENAMED,
        _ => Palette::WARNING,
    }
}

/// どの一覧か。行の「ボタン」の種類もこれで決まる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum FileGroup {
    Commit,
    Staged,
    Unstaged,
    Conflict,
}

impl FileGroup {
    fn id(self) -> &'static str {
        match self {
            FileGroup::Commit => "commit-files",
            FileGroup::Staged => "staged",
            FileGroup::Unstaged => "unstaged",
            FileGroup::Conflict => "conflicts",
        }
    }
}

/// 一覧 1 つ分の行の並びと、行の位置。
pub(super) struct FileRows {
    files: Vec<FileChange>,
    /// ツリー表示の行。None ならリスト表示（行の番号 = `files` の番号）
    tree: Option<Vec<TreeRow>>,
    /// 畳んでいるフォルダ（ツリー表示のときだけ）
    collapsed: HashSet<String>,
    /// 行の上端。最後に全体の高さを足してある。
    /// 行の高さは画面の点の数に丸められるので、誤差がたまらないよう点の数で持つ
    tops: Vec<u32>,
    scale: f32,
}

impl FileRows {
    fn new(files: Vec<FileChange>, collapsed: Option<HashSet<String>>, scale: f32) -> FileRows {
        let tree = collapsed.as_ref().map(|collapsed| {
            let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
            build_tree(&paths, collapsed)
        });
        // GPUI と同じく、ちょうど半分は小さい方に丸める
        let dots = |h: f32| (h * scale - 0.5).ceil() as u32;
        let (file_h, dir_h) = (dots(FILE_H), dots(DIR_H));
        let count = tree.as_ref().map_or(files.len(), Vec::len);
        let mut tops = Vec::with_capacity(count + 1);
        let mut y = 0;
        tops.push(y);
        for ix in 0..count {
            y += match tree.as_ref().map(|t| &t[ix]) {
                Some(TreeRow::Dir { .. }) => dir_h,
                _ => file_h,
            };
            tops.push(y);
        }
        FileRows {
            files,
            tree,
            collapsed: collapsed.unwrap_or_default(),
            tops,
            scale,
        }
    }

    /// 前に作ったものが同じ内容なら、そのまま使う（描くたびに作り直さない）。
    fn reuse(
        old: Option<&Rc<FileRows>>,
        files: Vec<&FileChange>,
        collapsed: Option<HashSet<String>>,
        scale: f32,
    ) -> Rc<FileRows> {
        if let Some(old) = old
            && old.scale == scale
            && old.tree.is_some() == collapsed.is_some()
            && collapsed.as_ref().is_none_or(|c| *c == old.collapsed)
            && files.iter().copied().eq(&old.files)
        {
            return old.clone();
        }
        Rc::new(FileRows::new(
            files.into_iter().cloned().collect(),
            collapsed,
            scale,
        ))
    }

    /// ファイルの数。
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn paths(&self) -> Vec<String> {
        self.files.iter().map(|f| f.path.clone()).collect()
    }

    fn row_count(&self) -> usize {
        self.tops.len() - 1
    }

    fn top(&self, row: usize) -> f32 {
        self.tops[row] as f32 / self.scale
    }

    fn height(&self) -> f32 {
        self.top(self.row_count())
    }

    /// その行のファイル（フォルダの行なら None）。
    fn file_index(&self, row: usize) -> Option<usize> {
        match &self.tree {
            None => Some(row),
            Some(tree) => match &tree[row] {
                TreeRow::File { index, .. } => Some(*index),
                TreeRow::Dir { .. } => None,
            },
        }
    }

    /// 一覧の上端から測って `from`〜`to` に少しでもかかる行。
    fn visible(&self, from: f32, to: f32) -> Range<usize> {
        let end = self.tops[..self.row_count()].partition_point(|&t| (t as f32) < to * self.scale);
        let start = self.tops[1..].partition_point(|&b| b as f32 <= from * self.scale);
        start.min(end)..end
    }

    /// そのファイルの行。畳んだフォルダの中なら None。
    fn row_of(&self, path: &str) -> Option<usize> {
        let file = self.files.iter().position(|f| f.path == path)?;
        (0..self.row_count()).find(|&row| self.file_index(row) == Some(file))
    }

    /// `row` より前で、いちばん近いファイルの行。
    fn file_before(&self, row: usize) -> Option<usize> {
        (0..row.min(self.row_count()))
            .rev()
            .find(|&r| self.file_index(r).is_some())
    }

    /// `row` 以降で、いちばん近いファイルの行。
    fn file_from(&self, row: usize) -> Option<usize> {
        (row..self.row_count()).find(|&r| self.file_index(r).is_some())
    }
}

/// 最後にフォーカスのあったボタンの行。
struct FocusedRow {
    group: FileGroup,
    path: String,
    row: usize,
}

/// フォーカスのあった行が一覧から消えたとき、代わりにフォーカスを置く場所。
/// 次の行のボタンへ移すと、続けて Enter を押したときに別のファイルに効いてしまう。
/// ここなら何も起きず、Tab を押すと消えた場所の次のボタンへ進む。
struct Gap {
    group: FileGroup,
    row: usize,
    focus: FocusHandle,
}

/// 変更ファイルの一覧について、描画をまたいで覚えておくもの。
#[derive(Default)]
pub(super) struct FileLists {
    rows: HashMap<FileGroup, Rc<FileRows>>,
    /// 作ってある行のボタンのフォーカス（一覧・パス・ボタンごと）
    focus: HashMap<(FileGroup, String, &'static str), FocusHandle>,
    focused: Option<FocusedRow>,
    gap: Option<Gap>,
    /// 右ボタンを押したファイル
    menu_target: Option<String>,
    /// 描いた行の場所と、見えている範囲（テストで押す場所を決めるため）
    #[cfg(test)]
    drawn: HashMap<(FileGroup, String), (Bounds<Pixels>, Bounds<Pixels>)>,
}

impl RepoView {
    fn file_rows(
        &self,
        group: FileGroup,
        files: Vec<&FileChange>,
        window: &Window,
        cx: &App,
    ) -> Rc<FileRows> {
        let tree = cx.global::<SettingsGlobal>().0.files.view == FileView::Tree;
        let collapsed = tree.then(|| {
            let prefix = format!("{}:", group.id());
            self.collapsed_dirs
                .iter()
                .filter_map(|d| d.strip_prefix(&prefix).map(str::to_string))
                .collect()
        });
        let old = self.file_lists.rows.get(&group);
        FileRows::reuse(old, files, collapsed, window.scale_factor())
    }

    /// 選んでいるコミットの変更ファイル。
    pub(super) fn commit_rows(&mut self, window: &Window, cx: &App) -> Rc<FileRows> {
        let files = self.detail.iter().flat_map(|d| &d.files).collect();
        let rows = self.file_rows(FileGroup::Commit, files, window, cx);
        self.file_lists.rows.insert(FileGroup::Commit, rows.clone());
        rows
    }

    /// 未コミットの変更（コンフリクト・未ステージ・ステージ済み）。
    pub(super) fn staging_rows(&mut self, window: &mut Window, cx: &mut App) -> [Rc<FileRows>; 3] {
        let status = &self.status;
        let conflicts = status.conflicts().map(|e| &e.change).collect();
        let unstaged = status.unstaged.iter().filter(|e| e.conflict.is_none());
        let unstaged = unstaged.map(|e| &e.change).collect();
        let staged = status.staged.iter().map(|e| &e.change).collect();
        let lists = [
            (FileGroup::Conflict, conflicts),
            (FileGroup::Unstaged, unstaged),
            (FileGroup::Staged, staged),
        ]
        .map(|(group, files)| (group, self.file_rows(group, files, window, cx)));
        for (group, rows) in &lists {
            self.file_lists.rows.insert(*group, rows.clone());
            self.follow_focus(*group, rows, window, cx);
        }
        lists.map(|(_, rows)| rows)
    }

    /// フォーカスのある行を覚える。その行が消えていたら、消えた場所にフォーカスを残す。
    fn follow_focus(
        &mut self,
        group: FileGroup,
        rows: &FileRows,
        window: &mut Window,
        cx: &mut App,
    ) {
        let lists = &mut self.file_lists;
        if rows.is_empty() {
            lists.focus.retain(|(g, ..), _| *g != group);
        }
        let Some(focused) = window.focused(cx) else {
            return;
        };
        let Some((_, path, _)) = lists
            .focus
            .iter()
            .find_map(|(key, handle)| (key.0 == group && *handle == focused).then_some(key))
        else {
            return;
        };
        if let Some(row) = rows.row_of(path) {
            lists.focused = Some(FocusedRow {
                group,
                path: path.clone(),
                row,
            });
            return;
        }
        let row = lists
            .focused
            .as_ref()
            .filter(|f| f.group == group && f.path == *path)
            .map_or(0, |f| f.row);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        lists.focused = None;
        lists.gap = Some(Gap { group, row, focus });
    }

    pub(super) fn render_file_list(
        &self,
        group: FileGroup,
        rows: Rc<FileRows>,
        cx: &Context<Self>,
    ) -> AnyElement {
        if rows.is_empty() {
            return div()
                .py_1()
                .text_xs()
                .text_color(hex(Palette::TEXT_FAINT))
                .child(text::NO_CHANGES)
                .into_any_element();
        }
        let height = px(rows.height());
        let (view, menu_view) = (cx.entity(), cx.entity().downgrade());
        div()
            .id(group.id())
            .flex()
            .flex_col()
            .child(
                canvas(
                    move |bounds, window, cx| {
                        // 右パネルの見えている範囲。スクロールした後の位置なので、遅れて出る行はない
                        let mask = window.content_mask().bounds;
                        let from = f32::from(mask.top() - bounds.top()) - MARGIN;
                        let to = f32::from(mask.bottom() - bounds.top()) + MARGIN;
                        let mut items = view.update(cx, |this, cx| {
                            this.build_rows(group, &rows, rows.visible(from, to), window, cx)
                        });
                        // 上に 1 行分あけて配置し、その分を上へ戻す。行の上端が 0 だと、行から
                        // はみ出す文字の位置が負になり、点の数に丸める向きが逆になって 1 点ずれる
                        let above = window.pixel_snap(px(FILE_H));
                        for (top, item) in &mut items {
                            // 行を右パネルの幅いっぱいに広げる
                            let mut row = div()
                                .flex()
                                .flex_col()
                                .w(bounds.size.width)
                                .pt(above)
                                .child(std::mem::replace(item, Empty.into_any_element()))
                                .into_any_element();
                            row.layout_as_root(bounds.size.into(), window, cx);
                            row.prepaint_at(
                                bounds.origin + point(px(0.), px(*top) - above),
                                window,
                                cx,
                            );
                            *item = row;
                        }
                        items
                    },
                    |_, mut items, window, cx| {
                        for (_, item) in &mut items {
                            item.paint(window, cx);
                        }
                    },
                )
                .w_full()
                .h(height)
                .flex_shrink_0(),
            )
            // 右クリックのメニューは一覧に 1 つ。開いている間に行が動いても閉じない
            .context_menu(move |m, _, cx| {
                let target = menu_view.update(cx, |this, _| this.file_lists.menu_target.take());
                match target {
                    Ok(Some(path)) => row_menu(m, group, &menu_view, &path),
                    _ => m,
                }
            })
            .into_any_element()
    }

    /// 見える行を作る。見えなくても、Tab で移る先とフォーカスのある行は作る
    /// （作らないと、フォーカスが外れたり、Tab が行を飛ばしたりする）。
    fn build_rows(
        &mut self,
        group: FileGroup,
        rows: &FileRows,
        visible: Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<(f32, AnyElement)> {
        let mut wanted: BTreeSet<usize> = visible.collect();
        wanted.extend(rows.file_from(0));
        wanted.extend(rows.file_before(rows.row_count()));
        let focused = self.file_lists.focused.as_ref();
        let focused = focused
            .filter(|f| f.group == group)
            .and_then(|f| rows.row_of(&f.path));
        if let Some(row) = focused {
            wanted.insert(row);
            wanted.extend(rows.file_before(row));
            wanted.extend(rows.file_from(row + 1));
        }
        self.file_lists.gap.take_if(|g| !g.focus.is_focused(window));
        let gap = self.file_lists.gap.as_ref().filter(|g| g.group == group);
        let mut gap = gap.map(|g| (g.row.min(rows.row_count()), g.focus.clone()));
        if let Some((row, _)) = gap {
            wanted.extend(rows.file_before(row));
            wanted.extend(rows.file_from(row));
        }

        // 作らない行のフォーカスは手放す
        let paths: HashSet<&str> = wanted
            .iter()
            .filter_map(|&row| rows.file_index(row))
            .map(|i| rows.files[i].path.as_str())
            .collect();
        self.file_lists
            .focus
            .retain(|(g, path, _), _| *g != group || paths.contains(path.as_str()));

        #[cfg(test)]
        self.file_lists.drawn.retain(|(g, _), _| *g != group);
        let mut items = Vec::with_capacity(wanted.len() + 1);
        for row in wanted {
            // Tab の順は描いた順なので、消えた行のあった場所にはさむ
            if let Some((at, focus)) = gap.take_if(|(at, _)| *at <= row) {
                items.push((rows.top(at), div().track_focus(&focus).into_any_element()));
            }
            let item = match rows.tree.as_ref().map(|t| &t[row]) {
                Some(TreeRow::Dir { path, name, depth }) => {
                    self.dir_row(group, path, name, *depth, rows.collapsed.contains(path), cx)
                }
                Some(TreeRow::File { index, name, depth }) => {
                    let tree = Some((name.clone(), *depth));
                    self.file_row(group, &rows.files[*index], tree, focused == Some(row), cx)
                }
                None => self.file_row(group, &rows.files[row], None, focused == Some(row), cx),
            };
            items.push((rows.top(row), item));
        }
        if let Some((at, focus)) = gap {
            items.push((rows.top(at), div().track_focus(&focus).into_any_element()));
        }
        items
    }

    fn dir_row(
        &self,
        group: FileGroup,
        path: &str,
        name: &str,
        depth: usize,
        is_collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("{}:{path}", group.id());
        div()
            .id(SharedString::from(format!("dir:{path}")))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(DIR_H))
            .pl(px(4.0 + depth as f32 * 14.0))
            .text_sm()
            .text_color(hex(Palette::TEXT_DIM))
            .cursor_pointer()
            .hover(|s| s.bg(shade(0.05)))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.file_lists.menu_target = None;
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed_dirs.remove(&key) {
                    this.collapsed_dirs.insert(key.clone());
                }
                cx.notify();
            }))
            .child(if is_collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .child(if is_collapsed {
                IconName::FolderClosed
            } else {
                IconName::FolderOpen
            })
            .child(name.to_string())
            .into_any_element()
    }

    /// 行の中のボタン。
    fn row_button(
        &mut self,
        group: FileGroup,
        path: &str,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Button {
        let focus = self
            .file_lists
            .focus
            .entry((group, path.to_string(), id))
            .or_insert_with(|| cx.focus_handle());
        icon_button(id, icon, label).track_focus(focus)
    }

    fn file_row(
        &mut self,
        group: FileGroup,
        f: &FileChange,
        // ツリー表示での名前と深さ。None（リスト表示）なら、ファイル名の右にフォルダを添える
        tree: Option<(String, usize)>,
        // 最後にフォーカスのあった行。Shift+F10 のメニューを行の位置に出す
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = match group {
            FileGroup::Commit => None,
            FileGroup::Conflict => Some(DiffTarget::Conflict),
            FileGroup::Staged => Some(DiffTarget::Staged),
            FileGroup::Unstaged => Some(if f.kind == ChangeKind::Untracked {
                DiffTarget::Untracked
            } else {
                DiffTarget::Unstaged
            }),
        };
        let is_open = match (&self.open_file, &target) {
            (Some(o), Some(t)) => o.path == f.path && o.target == *t,
            (Some(o), None) => {
                o.path == f.path
                    && matches!(
                        o.target,
                        DiffTarget::Commit { .. } | DiffTarget::Range { .. }
                    )
            }
            _ => false,
        };
        let depth = tree.as_ref().map_or(0, |(_, depth)| *depth);
        let (name, folder) = match tree {
            Some((n, _)) => (n, None),
            None => match f.path.rsplit_once('/') {
                Some((dir, n)) => (n.to_string(), Some(dir.to_string())),
                None => (f.path.clone(), None),
            },
        };
        let f2 = f.clone();
        let path = f.path.clone();
        let tooltip_path = match &f.old_path {
            Some(o) => format!("{o} → {}", f.path),
            None => f.path.clone(),
        };
        let menu_path = (!focused).then(|| path.clone());
        let mut row = div()
            .id(SharedString::from(format!("file:{path}")))
            .group("file-row")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .h(px(FILE_H))
            .pl(px(6.0 + depth as f32 * 14.0))
            .pr_1()
            .rounded(px(4.))
            .text_size(px(13.))
            .cursor_pointer()
            .when(is_open, |d| d.bg(hex(Palette::RAISED)))
            .hover(|s| s.bg(shade(0.05)))
            .capture_any_mouse_down(cx.listener(move |this, _, _, _| {
                this.file_lists.menu_target.clone_from(&menu_path);
            }))
            .on_click(cx.listener(move |this, _, _, cx| match &target {
                None => this.open_commit_file(&f2, cx),
                Some(t) => this.open(
                    OpenFile {
                        target: t.clone(),
                        path: f2.path.clone(),
                        old_path: f2.old_path.clone(),
                    },
                    cx,
                ),
            }))
            .child(
                div()
                    .w(px(14.))
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .font_family(MONO)
                    .text_color(hex(kind_color(f.kind)))
                    .child(f.kind.letter()),
            )
            .child(
                div()
                    // 狭いときは、ファイル名よりフォルダを先に切り詰める
                    .flex_shrink(1.)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(hex(if f.kind == ChangeKind::Deleted {
                        Palette::TEXT_DIM
                    } else {
                        Palette::TEXT
                    }))
                    .when(f.kind == ChangeKind::Deleted, |d| d.line_through())
                    .child(name),
            )
            .child(
                div()
                    .flex_grow(1.)
                    .flex_shrink(20.)
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(folder.unwrap_or_default()),
            )
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip_path.clone()).build(window, cx)
            });

        #[cfg(test)]
        {
            let (view, key) = (cx.entity(), (group, path.clone()));
            let note = move |bounds, window: &mut Window, cx: &mut App| {
                let mask = window.content_mask().bounds;
                view.update(cx, |this, _| {
                    this.file_lists.drawn.insert(key, (bounds, mask))
                });
            };
            row = row.child(canvas(note, |_, _, _, _| ()).absolute().inset_0());
        }

        // 行の中のボタンは、押しても行のクリック（ファイルを開く）には渡さない
        match group {
            FileGroup::Commit => {}
            FileGroup::Conflict => {
                let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
                let ours = (IconName::ArrowLeft, text::USE_OURS);
                let theirs = (IconName::ArrowRight, text::USE_THEIRS);
                let resolved = (IconName::Check, text::MARK_RESOLVED);
                row = row
                    .child(
                        self.row_button(group, &path, "ours", ours.0, ours.1, cx)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_resolve_with_side(p1.clone(), Side::Ours, window, cx)
                            })),
                    )
                    .child(
                        self.row_button(group, &path, "theirs", theirs.0, theirs.1, cx)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_resolve_with_side(p2.clone(), Side::Theirs, window, cx)
                            })),
                    )
                    .child(
                        self.row_button(group, &path, "resolved", resolved.0, resolved.1, cx)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_mark_resolved(p3.clone(), window, cx)
                            })),
                    );
            }
            FileGroup::Staged => {
                let p = path.clone();
                row = row.child(
                    self.row_button(group, &path, "unstage", IconName::Minus, text::UNSTAGE, cx)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.unstage_paths(vec![p.clone()], window, cx)
                        })),
                );
            }
            FileGroup::Unstaged => {
                let (p1, p2) = (path.clone(), path.clone());
                row = row
                    .child(
                        self.row_button(
                            group,
                            &path,
                            "discard",
                            IconName::Undo2,
                            text::DISCARD,
                            cx,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_discard(vec![p1.clone()], window, cx)
                            },
                        )),
                    )
                    .child(
                        self.row_button(group, &path, "stage", IconName::Plus, text::STAGE, cx)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.stage_paths(vec![p2.clone()], window, cx)
                            })),
                    );
            }
        }
        if !focused {
            return row.into_any_element();
        }
        let view = cx.entity().downgrade();
        row.context_menu(move |m, _, _| row_menu(m, group, &view, &path))
            .into_any_element()
    }
}

fn row_menu(
    m: gpui_kit::component::menu::PopupMenu,
    group: FileGroup,
    view: &WeakEntity<RepoView>,
    path: &str,
) -> gpui_kit::component::menu::PopupMenu {
    match group {
        FileGroup::Conflict => menus::conflict_menu(m, view, path),
        _ => menus::file_menu(m, view, group, path),
    }
}

#[cfg(all(test, windows))]
#[path = "file_list_ui_tests.rs"]
mod ui_tests;

#[cfg(test)]
mod tests {
    // gpui の `test` マクロと衝突しないよう、必要なものだけを読み込む
    use super::FileRows;
    use crate::git::{ChangeKind, FileChange};
    use std::collections::HashSet;

    fn change(path: &str) -> FileChange {
        FileChange {
            path: path.into(),
            old_path: None,
            kind: ChangeKind::Untracked,
        }
    }

    fn rows(paths: &[&str], collapsed: Option<&[&str]>, scale: f32) -> FileRows {
        let collapsed = collapsed.map(|c| c.iter().map(|s| s.to_string()).collect());
        FileRows::new(paths.iter().map(|p| change(p)).collect(), collapsed, scale)
    }

    #[test]
    fn visible_rows_of_a_plain_list() {
        let r = rows(&["a", "b", "c", "d"], None, 1.0);
        assert_eq!(r.height(), 112.0);
        assert_eq!(r.visible(0.0, 56.0), 0..2);
        // 1 点でもかかっていれば作る
        assert_eq!(r.visible(27.0, 57.0), 0..3);
        assert_eq!(r.visible(28.0, 56.0), 1..2);
        assert_eq!(r.visible(-500.0, 9999.0), 0..4);
        // 一覧が画面の上や下に外れている
        assert!(r.visible(-90.0, -10.0).is_empty());
        assert!(r.visible(200.0, 300.0).is_empty());
    }

    #[test]
    fn tree_rows_have_two_heights() {
        // src/ , src/ui/ , b.rs , a.rs , README
        let paths = ["src/a.rs", "README", "src/ui/b.rs"];
        let r = rows(&paths, Some(&[]), 1.0);
        assert_eq!(r.tops, [0, 22, 44, 72, 100, 128]);
        assert_eq!(r.visible(0.0, 23.0), 0..2);
        assert_eq!(r.visible(44.0, 72.0), 2..3);
        assert_eq!(r.row_of("src/a.rs"), Some(3));
        assert_eq!((r.file_from(0), r.file_before(3)), (Some(2), Some(2)));
        assert_eq!(r.file_before(2), None);
        // 畳んだフォルダの中の行はない
        let r = rows(&paths, Some(&["src"]), 1.0);
        assert_eq!(r.row_count(), 2);
        assert_eq!(r.row_of("src/a.rs"), None);
        // 125%: 22 × 1.25 = 27.5 は 27 点に丸められる
        assert_eq!(rows(&paths, Some(&[]), 1.25).tops[..3], [0, 27, 54]);
    }

    #[test]
    fn unchanged_files_keep_their_rows() {
        let old = std::rc::Rc::new(rows(&["a", "b"], None, 1.0));
        let reuse = |files: &[FileChange], collapsed: Option<HashSet<String>>| {
            FileRows::reuse(Some(&old), files.iter().collect(), collapsed, 1.0)
        };
        let same = [change("a"), change("b")];
        assert!(std::rc::Rc::ptr_eq(&old, &reuse(&same, None)));
        assert!(!std::rc::Rc::ptr_eq(&old, &reuse(&same[..1], None)));
        assert!(reuse(&same, Some(HashSet::new())).tree.is_some());
    }
}
