//! 右パネル: コミットの詳細・変更ファイル・ステージングとコミット（仕様書 5.3・5.4）。

use std::collections::{BTreeMap, HashSet};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::ops::{DiffTarget, InProgress};
use crate::git::{ChangeKind, FileChange, Side, parse::short};
use crate::settings::FileView;
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::menus;
use crate::ui::repo_view::{OpenFile, RepoView, Selection};
use crate::ui::theme::{Palette, Tone, hex, hexa, shade};

/// ツリー表示の 1 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRow {
    Dir {
        path: String,
        name: String,
        depth: usize,
    },
    File {
        index: usize,
        name: String,
        depth: usize,
    },
}

/// パスの一覧をフォルダごとにまとめ、表示する行の並びにする（畳んだフォルダの中は出さない）。
pub fn build_tree(paths: &[&str], collapsed: &HashSet<String>) -> Vec<TreeRow> {
    #[derive(Default)]
    struct Node {
        dirs: BTreeMap<String, Node>,
        files: Vec<(String, usize)>,
    }
    let mut root = Node::default();
    for (i, p) in paths.iter().enumerate() {
        let parts: Vec<&str> = p.split('/').collect();
        let mut node = &mut root;
        for d in &parts[..parts.len() - 1] {
            node = node.dirs.entry(d.to_string()).or_default();
        }
        node.files.push((parts[parts.len() - 1].to_string(), i));
    }
    fn walk(
        node: &Node,
        prefix: &str,
        depth: usize,
        collapsed: &HashSet<String>,
        out: &mut Vec<TreeRow>,
    ) {
        for (name, child) in &node.dirs {
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            out.push(TreeRow::Dir {
                path: path.clone(),
                name: name.clone(),
                depth,
            });
            if !collapsed.contains(&path) {
                walk(child, &path, depth + 1, collapsed, out);
            }
        }
        let mut files = node.files.clone();
        files.sort();
        for (name, index) in files {
            out.push(TreeRow::File { index, name, depth });
        }
    }
    let mut out = Vec::new();
    walk(&root, "", 0, collapsed, &mut out);
    out
}

fn kind_color(kind: ChangeKind) -> Tone {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => Palette::ADDED,
        ChangeKind::Deleted => Palette::DANGER,
        ChangeKind::Conflicted => Palette::WARNING,
        ChangeKind::Renamed | ChangeKind::Copied => Palette::RENAMED,
        _ => Palette::WARNING,
    }
}

/// ステージング画面のファイル 1 件の「ボタン」の種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileGroup {
    Commit,
    Staged,
    Unstaged,
    Conflict,
}

impl RepoView {
    pub fn render_details(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let panel = div()
            .id("details")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll();
        match self.selection.as_ref() {
            None => panel
                .items_center()
                .justify_center()
                .text_color(hex(Palette::TEXT_DIM))
                .child(text::SELECT_COMMIT)
                .into_any_element(),
            Some(Selection::Uncommitted) => panel
                .child(self.render_staging(window, cx))
                .into_any_element(),
            Some(Selection::Commit(_) | Selection::Commits { .. }) => panel
                .child(self.render_commit_detail(cx))
                .into_any_element(),
        }
    }

    fn render_commit_detail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.detail.clone() else {
            return div()
                .p_3()
                .text_color(hex(Palette::TEXT_DIM))
                .child(text::LOADING)
                .into_any_element();
        };
        let (subject, body) = match d.message.split_once('\n') {
            Some((s, b)) => (s.to_string(), b.trim().to_string()),
            None => (d.message.clone(), String::new()),
        };
        let mut col = div().flex().flex_col().gap_2().px(px(14.)).py(px(14.));

        if let Some(from) = &self.comparison_base {
            col = col.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(hexa(Palette::ACCENT, 0.08))
                    .text_sm()
                    .child(format!(
                        "{}  {} → {}",
                        text::COMPARING,
                        short(from),
                        short(&d.hash)
                    )),
            );
        }

        col = col
            .child(
                div()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(Palette::TEXT))
                    .child(subject),
            )
            .when(!body.is_empty(), |c| {
                c.child(
                    div()
                        .text_sm()
                        .text_color(hex(Palette::TEXT_DIM))
                        .whitespace_normal()
                        .child(body),
                )
            });

        let hash = d.hash.clone();
        let meta = div()
            .flex()
            .flex_col()
            .gap_1()
            .mt_1()
            .text_xs()
            .child(meta_row(
                text::AUTHOR,
                format!(
                    "{} <{}>  {}",
                    d.author_name,
                    d.author_email,
                    text::format_date(d.author_time)
                ),
            ))
            .when(
                d.committer_email != d.author_email || d.commit_time != d.author_time,
                |m| {
                    m.child(meta_row(
                        text::COMMITTER,
                        format!(
                            "{} <{}>  {}",
                            d.committer_name,
                            d.committer_email,
                            text::format_date(d.commit_time)
                        ),
                    ))
                },
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_color(hex(Palette::TEXT_DIM))
                            .child(text::COL_HASH),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(MONO)
                            .child(hash.clone()),
                    )
                    .child(
                        icon_button("copy-hash", IconName::Copy, text::COPY_HASH).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()));
                            },
                        ),
                    ),
            );
        let mut parents = div().flex().flex_row().gap_2().child(
            div()
                .w(px(64.))
                .text_color(hex(Palette::TEXT_DIM))
                .child(text::PARENTS),
        );
        for (i, p) in d.parents.iter().enumerate() {
            let p2 = p.clone();
            parents = parents.child(
                div()
                    .id(("parent", i))
                    .font_family(MONO)
                    .text_color(hex(Palette::ACCENT))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(cx.listener(move |this, _, _, cx| this.select_commit_hash(&p2, cx)))
                    .child(short(p).to_string()),
            );
        }
        col = col.child(meta.child(parents));

        // 変更ファイル
        let files = d.files.clone();
        col = col.child(
            self.files_header(&format!("{}（{}）", text::CHANGED_FILES, files.len()), cx)
                .child(
                    icon_button("export", IconName::FolderOutput, text::EXPORT_FILES)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_export(window, cx))),
                ),
        );
        col = col.child(self.render_file_list("commit-files", &files, FileGroup::Commit, cx));
        col.into_any_element()
    }

    fn files_header(&self, title: &str, cx: &mut Context<Self>) -> Div {
        let view = cx.global::<SettingsGlobal>().0.files.view;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .mt_2()
            .pb_1()
            .border_b_1()
            .border_color(hex(Palette::BORDER))
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_string()),
            )
            .child(
                Button::new("tree-view")
                    .icon(IconName::ListTree)
                    .ghost()
                    .xsmall()
                    .selected(view == FileView::Tree)
                    .toggled(view == FileView::Tree)
                    .tooltip(text::TREE_VIEW)
                    .on_click(|_, _, cx| set_file_view(FileView::Tree, cx)),
            )
            .child(
                Button::new("list-view")
                    .icon(IconName::List)
                    .ghost()
                    .xsmall()
                    .selected(view == FileView::List)
                    .toggled(view == FileView::List)
                    .tooltip(text::LIST_VIEW)
                    .on_click(|_, _, cx| set_file_view(FileView::List, cx)),
            )
    }

    fn render_file_list(
        &self,
        id: &'static str,
        files: &[FileChange],
        group: FileGroup,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = cx.global::<SettingsGlobal>().0.files.view;
        let mut col = div().flex().flex_col();
        if files.is_empty() {
            return col.child(
                div()
                    .py_1()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_FAINT))
                    .child(text::NO_CHANGES),
            );
        }
        match view {
            FileView::List => {
                for (i, f) in files.iter().enumerate() {
                    col = col.child(self.file_row(id, i, f, None, 0, group, cx));
                }
            }
            FileView::Tree => {
                let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
                let prefix = format!("{id}:");
                let collapsed: HashSet<String> = self
                    .collapsed_dirs
                    .iter()
                    .filter_map(|d| d.strip_prefix(&prefix).map(str::to_string))
                    .collect();
                for (k, row) in build_tree(&paths, &collapsed).into_iter().enumerate() {
                    match row {
                        TreeRow::Dir { path, name, depth } => {
                            let key = format!("{prefix}{path}");
                            let is_collapsed = collapsed.contains(&path);
                            col = col.child(
                                div()
                                    .id(SharedString::from(format!("{id}-dir-{k}")))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .h(px(22.))
                                    .pl(px(4.0 + depth as f32 * 14.0))
                                    .text_sm()
                                    .text_color(hex(Palette::TEXT_DIM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(shade(0.05)))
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
                                    .child(name),
                            );
                        }
                        TreeRow::File { index, name, depth } => {
                            col = col.child(self.file_row(
                                id,
                                index,
                                &files[index],
                                Some(name),
                                depth,
                                group,
                                cx,
                            ));
                        }
                    }
                }
            }
        }
        col
    }

    #[allow(clippy::too_many_arguments)]
    fn file_row(
        &self,
        id: &'static str,
        index: usize,
        f: &FileChange,
        // ツリー表示での名前。None（リスト表示）なら、ファイル名の右にフォルダを添える
        tree_name: Option<String>,
        depth: usize,
        group: FileGroup,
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
        let (name, folder) = match tree_name {
            Some(n) => (n, None),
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
        let mut row = div()
            .id(SharedString::from(format!("{id}-{index}")))
            .group("file-row")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .pl(px(6.0 + depth as f32 * 14.0))
            .pr_1()
            .rounded(px(4.))
            .text_size(px(13.))
            .cursor_pointer()
            .when(is_open, |d| d.bg(hex(Palette::RAISED)))
            .hover(|s| s.bg(shade(0.05)))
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

        // 行の中のボタンは、押しても行のクリック（ファイルを開く）には渡さない
        match group {
            FileGroup::Commit => {}
            FileGroup::Conflict => {
                let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
                row = row
                    .child(
                        icon_button(
                            SharedString::from(format!("ours-{index}")),
                            IconName::ArrowLeft,
                            text::USE_OURS,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_resolve_with_side(p1.clone(), Side::Ours, window, cx)
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            SharedString::from(format!("theirs-{index}")),
                            IconName::ArrowRight,
                            text::USE_THEIRS,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_resolve_with_side(p2.clone(), Side::Theirs, window, cx)
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            SharedString::from(format!("resolved-{index}")),
                            IconName::Check,
                            text::MARK_RESOLVED,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_mark_resolved(p3.clone(), window, cx)
                            },
                        )),
                    );
                let p = path.clone();
                let view = cx.entity().downgrade();
                return row
                    .context_menu(move |m, _w, _cx| menus::conflict_menu(m, &view, &p))
                    .into_any_element();
            }
            FileGroup::Staged => {
                let p = path.clone();
                row = row.child(
                    icon_button(
                        SharedString::from(format!("unstage-{index}")),
                        IconName::Minus,
                        text::UNSTAGE,
                    )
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
                        icon_button(
                            SharedString::from(format!("discard-{index}")),
                            IconName::Undo2,
                            text::DISCARD,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_discard(vec![p1.clone()], window, cx)
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            SharedString::from(format!("stage-{index}")),
                            IconName::Plus,
                            text::STAGE,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.stage_paths(vec![p2.clone()], window, cx)
                            },
                        )),
                    );
            }
        }
        let p = path.clone();
        let view = cx.entity().downgrade();
        row.context_menu(move |m, _w, _cx| menus::file_menu(m, &view, &p))
            .into_any_element()
    }

    fn render_staging(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let staged: Vec<FileChange> = self
            .status
            .staged
            .iter()
            .map(|e| e.change.clone())
            .collect();
        let unstaged: Vec<FileChange> = self
            .status
            .unstaged
            .iter()
            .filter(|e| e.conflict.is_none())
            .map(|e| e.change.clone())
            .collect();
        let conflicts: Vec<FileChange> =
            self.status.conflicts().map(|e| e.change.clone()).collect();
        let unstaged_paths: Vec<String> = unstaged.iter().map(|f| f.path.clone()).collect();

        let mut col = div().flex().flex_col().gap_1().px(px(14.)).py(px(12.));

        // 途中で止まっている操作
        if let Some(ip) = self.in_progress {
            let msg = match ip {
                InProgress::Merge => text::MERGE_IN_PROGRESS,
                InProgress::Rebase => text::REBASE_IN_PROGRESS,
                InProgress::CherryPick => text::CHERRY_PICK_IN_PROGRESS,
                InProgress::Revert => text::REVERT_IN_PROGRESS,
            };
            let detail = if conflicts.is_empty() {
                text::ALL_CONFLICTS_RESOLVED.to_string()
            } else {
                text::conflicts_remaining(conflicts.len())
            };
            let idle = self.busy.is_none();
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(hexa(Palette::WARNING, 0.15))
                    .border_1()
                    .border_color(hex(Palette::WARNING))
                    .text_sm()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(
                                div()
                                    .text_color(hex(Palette::WARNING))
                                    .child(IconName::TriangleAlert),
                            )
                            .child(msg),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(hex(Palette::TEXT_DIM))
                            .whitespace_normal()
                            .child(detail),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("continue")
                                    .label(text::CONTINUE)
                                    .small()
                                    .primary()
                                    .disabled(!conflicts.is_empty() || !idle)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.continue_in_progress(window, cx)
                                    })),
                            )
                            .when(ip.can_skip(), |d| {
                                d.child(
                                    Button::new("skip")
                                        .label(text::SKIP_COMMIT)
                                        .small()
                                        .ghost()
                                        .disabled(!idle)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.ask_skip_in_progress(window, cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new("abort")
                                    .label(text::ABORT)
                                    .small()
                                    .danger()
                                    .disabled(!idle)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.ask_abort_in_progress(window, cx)
                                    })),
                            ),
                    ),
            );
        }

        // コンフリクト
        if !conflicts.is_empty() {
            col = col.child(
                self.files_header(&format!("{}（{}）", text::CONFLICTS, conflicts.len()), cx),
            );
            col =
                col.child(self.render_file_list("conflicts", &conflicts, FileGroup::Conflict, cx));
        }

        // 未ステージ
        col = col.child(
            self.files_header(&format!("{}（{}）", text::UNSTAGED, unstaged.len()), cx)
                .when(!unstaged.is_empty(), |h| {
                    h.child(
                        icon_button("discard-all", IconName::Undo2, text::DISCARD_ALL).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.ask_discard(unstaged_paths.clone(), window, cx)
                            }),
                        ),
                    )
                    .child(
                        icon_button("stage-all", IconName::ChevronsDown, text::STAGE_ALL).on_click(
                            cx.listener(|this, _, window, cx| this.stage_all(window, cx)),
                        ),
                    )
                }),
        );
        col = col.child(self.render_file_list("unstaged", &unstaged, FileGroup::Unstaged, cx));

        // ステージ済み
        col = col.child(
            self.files_header(&format!("{}（{}）", text::STAGED, staged.len()), cx)
                .when(!staged.is_empty(), |h| {
                    h.child(
                        icon_button("unstage-all", IconName::ChevronsUp, text::UNSTAGE_ALL)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.unstage_all(window, cx)),
                            ),
                    )
                }),
        );
        col = col.child(self.render_file_list("staged", &staged, FileGroup::Staged, cx));

        // コミット
        let amend = self.amend;
        let can_commit = !self.commit_message.read(cx).value().trim().is_empty()
            && (!staged.is_empty() || amend)
            && self.busy.is_none();
        col = col
            .child(div().h(px(8.)))
            .child(Textarea::new(&self.commit_message).h(px(110.)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mt_1()
                    .child(
                        Checkbox::new("amend")
                            .label(text::AMEND)
                            .checked(amend)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.toggle_amend(*checked, window, cx)
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("commit")
                            .label(text::COMMIT)
                            .primary()
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
                    ),
            );
        col
    }
}

fn meta_row(label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .gap_2()
        .child(
            div()
                .w(px(64.))
                .flex_shrink_0()
                .text_color(hex(Palette::TEXT_DIM))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(hex(Palette::TEXT))
                .child(value),
        )
}

fn set_file_view(view: FileView, cx: &mut App) {
    let g = cx.global_mut::<SettingsGlobal>();
    g.0.files.view = view;
    crate::ui::save_settings(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    // gpui の `test` マクロと衝突しないよう、必要なものだけを読み込む
    use super::{TreeRow, build_tree};
    use std::collections::HashSet;

    #[test]
    fn tree_groups_by_folder() {
        let paths = ["src/a.rs", "README.md", "src/ui/b.rs", "src/c.rs"];
        let rows = build_tree(&paths, &HashSet::new());
        let names: Vec<String> = rows
            .iter()
            .map(|r| match r {
                TreeRow::Dir { name, depth, .. } => format!("{}{}/", " ".repeat(*depth), name),
                TreeRow::File { name, depth, .. } => format!("{}{}", " ".repeat(*depth), name),
            })
            .collect();
        assert_eq!(
            names,
            vec!["src/", " ui/", "  b.rs", " a.rs", " c.rs", "README.md"]
        );

        let mut collapsed = HashSet::new();
        collapsed.insert("src/ui".to_string());
        let rows = build_tree(&paths, &collapsed);
        assert_eq!(rows.len(), 5);
    }
}
