//! 右パネル: コミットの詳細・変更ファイル・ステージングとコミット（仕様書 5.3・5.4）。

use std::collections::{BTreeMap, HashSet};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::ops::InProgress;
use crate::git::parse::short;
use crate::git::tidy::TidyAt;
use crate::settings::FileView;
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::file_list::FileGroup;
use crate::ui::repo_view::{RepoView, Selection};
use crate::ui::theme::{Palette, hex, hexa};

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

impl RepoView {
    pub fn render_details(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let panel = div()
            .id("details")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll();
        if let Some(after) = self.render_tidy_preview(cx) {
            return panel.child(after).into_any_element();
        }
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
                .child(self.render_commit_detail(window, cx))
                .into_any_element(),
            Some(Selection::Pull { .. }) => {
                panel.child(self.render_pull(window, cx)).into_any_element()
            }
        }
    }

    fn render_commit_detail(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let files = self.commit_rows(window, cx);
        let Some(d) = &self.detail else {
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
        col = col.child(
            self.files_header(&format!("{}（{}）", text::CHANGED_FILES, files.len()), cx)
                .child(
                    icon_button("export", IconName::FolderOutput, text::EXPORT_FILES)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_export(window, cx))),
                ),
        );
        col = col.child(self.render_file_list(FileGroup::Commit, files, cx));
        col.into_any_element()
    }

    pub(super) fn files_header(&self, title: &str, cx: &mut Context<Self>) -> Div {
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

    fn render_staging(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let [conflicts, unstaged, staged] = self.staging_rows(window, cx);

        let mut col = div().flex().flex_col().gap_1().px(px(14.)).py(px(12.));

        // 途中で止まっている操作
        let tidy = self.tidy_progress.as_ref().map(|t| &t.at);
        // 整理の途中でアプリが閉じたときは、一覧の上の帯で選ぶ
        let broken = matches!(tidy, Some(TidyAt::Broken { .. }));
        if let Some(ip) = self.in_progress.filter(|_| !broken) {
            let msg = match ip {
                InProgress::Merge => text::MERGE_IN_PROGRESS,
                InProgress::Rebase => text::REBASE_IN_PROGRESS,
                InProgress::CherryPick => text::CHERRY_PICK_IN_PROGRESS,
                InProgress::Revert => text::REVERT_IN_PROGRESS,
            };
            let (msg, detail, abort) = if let Some(TidyAt::Stopped {
                done,
                total,
                subject,
                fold,
            }) = tidy
            {
                (
                    text::tidy_in_progress(*done, *total),
                    text::tidy_stopped_at(subject, *fold, conflicts.len()),
                    text::TIDY_ABORT,
                )
            } else if conflicts.is_empty() {
                (
                    msg.into(),
                    text::ALL_CONFLICTS_RESOLVED.to_string(),
                    text::ABORT,
                )
            } else {
                (
                    msg.into(),
                    text::conflicts_remaining(conflicts.len()),
                    text::ABORT,
                )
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
                                    .label(abort)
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
            col = col.child(self.render_file_list(FileGroup::Conflict, conflicts, cx));
        }

        // 未ステージ
        let all_unstaged = unstaged.clone();
        col = col.child(
            self.files_header(&format!("{}（{}）", text::UNSTAGED, unstaged.len()), cx)
                .when(!unstaged.is_empty(), |h| {
                    h.child(
                        icon_button("discard-all", IconName::Undo2, text::DISCARD_ALL).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.ask_discard(all_unstaged.paths(), window, cx)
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
        col = col.child(self.render_file_list(FileGroup::Unstaged, unstaged, cx));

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
        let has_staged = !staged.is_empty();
        col = col.child(self.render_file_list(FileGroup::Staged, staged, cx));

        // コミット
        let amend = self.amend;
        let can_commit = !self.commit_message.read(cx).value().trim().is_empty()
            && (has_staged || amend)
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

pub(super) fn meta_row(label: &'static str, value: String) -> impl IntoElement {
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
