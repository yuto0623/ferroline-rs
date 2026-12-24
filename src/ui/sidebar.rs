//! サイドバー: ローカル・リモート・タグ・スタッシュの一覧（仕様書 4 章）。

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::parse::{ahead_behind, is_gone};
use crate::git::{RefKind, RefLabel};
use crate::text;
use crate::ui::commit_list::{DragPreview, DraggedBranch};
use crate::ui::dialogs::icon_button;
use crate::ui::menus;
use crate::ui::platform::STYLE;
use crate::ui::repo_view::{RepoView, Section};
use crate::ui::theme::{Palette, hex, hexa, shade};

/// サイドバーの 1 行。描画のたびに作るので、ラベル本体ではなく添字だけを持つ。
#[derive(Clone, Copy)]
enum Item {
    Header {
        section: Section,
        count: usize,
    },
    /// リモート名の見出し（`refs.remotes` の添字）
    Remote(usize),
    /// `refs.labels` の添字
    Ref {
        label: usize,
        depth: usize,
    },
    /// `refs.stashes` の添字
    Stash(usize),
}

/// すべての行を同じ高さにする（uniform_list の条件）
const ROW_H: f32 = 30.0;

impl RepoView {
    pub fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let items = self.sidebar_items();
        div()
            .flex()
            .flex_col()
            .size_full()
            .py(px(8.))
            .pl(px(6.))
            .text_size(px(13.))
            .child(
                uniform_list(
                    "sidebar",
                    items.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let view = cx.entity().downgrade();
                        let current = this.current_branch().map(str::to_string);
                        range
                            .map(|ix| this.sidebar_item(items[ix], current.as_deref(), &view, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
    }

    /// 畳んだ節の中身を除いた、サイドバーの行の並び。
    fn sidebar_items(&self) -> Vec<Item> {
        let refs = &self.refs;
        let mut items = Vec::new();
        let open = |s: Section| !self.collapsed_sections.contains(&s);
        let of_kind = |f: fn(&RefKind) -> bool| -> Vec<usize> {
            (0..refs.labels.len())
                .filter(|&i| f(&refs.labels[i].kind))
                .collect()
        };

        // ローカル
        let locals = of_kind(|k| *k == RefKind::Branch);
        items.push(Item::Header {
            section: Section::Local,
            count: locals.len(),
        });
        if open(Section::Local) {
            items.extend(
                locals
                    .into_iter()
                    .map(|label| Item::Ref { label, depth: 1 }),
            );
        }

        // リモート（リモートごとにまとめる）
        let remotes = of_kind(|k| matches!(k, RefKind::Remote { .. }));
        items.push(Item::Header {
            section: Section::Remote,
            count: remotes.len(),
        });
        if open(Section::Remote) {
            for (r, name) in refs.remotes.iter().enumerate() {
                items.push(Item::Remote(r));
                items.extend(
                    remotes
                        .iter()
                        .filter(|&&i| {
                            matches!(&refs.labels[i].kind, RefKind::Remote { remote } if remote == name)
                        })
                        .map(|&label| Item::Ref { label, depth: 2 }),
                );
            }
        }

        // タグ
        let tags = of_kind(|k| matches!(k, RefKind::Tag { .. }));
        items.push(Item::Header {
            section: Section::Tags,
            count: tags.len(),
        });
        if open(Section::Tags) {
            items.extend(tags.into_iter().map(|label| Item::Ref { label, depth: 1 }));
        }

        // スタッシュ
        items.push(Item::Header {
            section: Section::Stashes,
            count: refs.stashes.len(),
        });
        if open(Section::Stashes) {
            items.extend((0..refs.stashes.len()).map(Item::Stash));
        }
        items
    }

    fn sidebar_item(
        &self,
        item: Item,
        current: Option<&str>,
        view: &WeakEntity<RepoView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match item {
            Item::Header { section, count } => {
                let (title, icon) = match section {
                    Section::Local => (text::LOCAL, IconName::Monitor),
                    Section::Remote => (text::REMOTE, IconName::Globe),
                    Section::Tags => (text::TAGS, IconName::Tag),
                    Section::Stashes => (text::STASHES, IconName::Archive),
                };
                let header = self.section_header(section, title, icon, count, cx);
                if section == Section::Remote {
                    let v = view.clone();
                    header
                        .context_menu(move |m, _w, _cx| menus::remotes_menu(m, &v))
                        .into_any_element()
                } else {
                    header.into_any_element()
                }
            }
            Item::Remote(r) => self.remote_row(r, view).into_any_element(),
            Item::Ref { label, depth } => self
                .ref_row(
                    ("ref", label),
                    &self.refs.labels[label],
                    current,
                    depth,
                    view,
                    cx,
                )
                .into_any_element(),
            Item::Stash(i) => {
                let s = self.refs.stashes[i].clone();
                let v = view.clone();
                let text = format!("{}  {}", s.selector, s.message);
                sidebar_row(("stash", i), 1)
                    .child(
                        div()
                            .text_color(hex(Palette::TEXT_DIM))
                            .child(IconName::Archive),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(text),
                    )
                    .context_menu(move |m, _w, _cx| menus::stash_menu(m, &v, &s))
                    .into_any_element()
            }
        }
    }

    /// リモート名の行。乗せると URL を出す。
    fn remote_row(&self, r: usize, view: &WeakEntity<RepoView>) -> impl IntoElement {
        let name = self.refs.remotes[r].clone();
        let url: SharedString = self.shown_url(&name).into();
        let v = view.clone();
        div()
            .id(("remote", r))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .w_full()
            .h(px(ROW_H))
            .pl(px(12.))
            .pr_2()
            .rounded(px(STYLE.row_radius))
            .text_xs()
            .text_color(hex(Palette::TEXT_DIM))
            .hover(|s| s.bg(shade(0.05)))
            .child(IconName::Cloud)
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .when(!url.is_empty(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(url.clone()).build(window, cx))
            })
            .context_menu(move |m, _w, _cx| menus::remote_menu(m, &v, &name))
    }

    fn section_header(
        &self,
        section: Section,
        title: &'static str,
        icon: IconName,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let collapsed = self.collapsed_sections.contains(&section);
        div()
            .id(SharedString::from(format!("section-{title}")))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .w_full()
            .h(px(ROW_H))
            .px(px(12.))
            .rounded(px(4.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.bg(shade(0.04)))
            // 節の境目の線（先頭の節には引かない）
            .when(section != Section::Local, |d| {
                d.border_t_1().border_color(shade(0.10))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed_sections.remove(&section) {
                    this.collapsed_sections.insert(section);
                }
                cx.notify();
            }))
            .child(div().text_color(hex(Palette::TEXT_DIM)).child(icon))
            .child(title)
            .child(div().flex_1())
            .when(section == Section::Remote, |d| {
                // ふだんは見出しに乗せたときだけ出す。1 つもなければ、入口が分かるように出し続ける
                let add = icon_button("add-remote", IconName::Plus, text::TITLE_ADD_REMOTE)
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        // 見出しのクリック（畳む）には渡さない
                        cx.stop_propagation();
                        this.ask_add_remote(window, cx);
                    }));
                d.group(ROW_GROUP).child(
                    div()
                        .flex_shrink_0()
                        .text_color(hex(Palette::ACCENT))
                        .when(!self.refs.remotes.is_empty(), |d| {
                            d.invisible().group_hover(ROW_GROUP, |s| s.visible())
                        })
                        .child(add),
                )
            })
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(count.to_string()),
            )
            .child(
                div()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(if collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    }),
            )
    }

    fn ref_row(
        &self,
        id: (&'static str, usize),
        l: &RefLabel,
        current: Option<&str>,
        depth: usize,
        view: &WeakEntity<RepoView>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_current = l.kind == RefKind::Branch && current == Some(l.name.as_str());
        let name = match &l.kind {
            RefKind::Remote { .. } => l.remote_branch_name().unwrap_or(&l.name).to_string(),
            _ => l.name.clone(),
        };
        let icon = match l.kind {
            RefKind::Branch if is_current => IconName::Check,
            RefKind::Branch | RefKind::Remote { .. } => IconName::GitBranch,
            RefKind::Tag { .. } => IconName::Tag,
        };
        // upstream との差（例: ↑1 ↓2）
        let track = track_badge(&l.track);
        let target = l.target.clone();
        let label = l.clone();
        let label2 = l.clone();
        let v = view.clone();
        let current_s = current.map(str::to_string);
        let in_graph = self.index_of.contains_key(&l.target);
        let hidden = self.filter.hides(l);
        let eye = self.eye_button(id.1, l, hidden, cx);
        let mut row = sidebar_row(id, depth)
            .group(ROW_GROUP)
            .when(is_current, |d| {
                // 選択中の印は、Windows では行の左端の短い縦線、Mac では行を囲む角丸の面だけ
                d.bg(shade(0.06))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(STYLE.selection_bar, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px((ROW_H - 16.0) / 2.0))
                                .w(px(3.))
                                .h(px(16.))
                                .rounded_full()
                                .bg(hex(Palette::ACCENT)),
                        )
                    })
            })
            .when(!in_graph || hidden, |d| {
                d.text_color(hex(Palette::TEXT_FAINT))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(hex(if is_current {
                        Palette::ACCENT
                    } else {
                        Palette::TEXT_DIM
                    }))
                    .child(icon),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(name),
            )
            .children(eye)
            .when_some(track, |d, t| {
                d.child(div().text_xs().text_color(hex(Palette::TEXT_DIM)).child(t))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if ev.click_count() >= 2 && !matches!(label.kind, RefKind::Tag { .. }) {
                    if !(label.kind == RefKind::Branch
                        && this.current_branch() == Some(label.name.as_str()))
                    {
                        this.ask_checkout(&label, window, cx);
                    }
                } else {
                    this.select_commit_hash(&target, cx);
                }
            }));
        if l.kind == RefKind::Branch {
            let target_name = l.name.clone();
            row = row
                .on_drag(
                    DraggedBranch {
                        name: l.name.clone(),
                        color: 0,
                    },
                    |d: &DraggedBranch, _, _, cx| {
                        cx.new(|_| DragPreview::new(d.name.clone(), d.color))
                    },
                )
                .drag_over::<DraggedBranch>(|s, _, _, _| s.bg(hexa(Palette::ACCENT, 0.25)))
                .on_drop(cx.listener(move |this, d: &DraggedBranch, window, cx| {
                    this.ask_drop_branch(d.name.clone(), target_name.clone(), window, cx);
                }));
        }
        row.context_menu(move |m, _w, cx| {
            menus::ref_menu_items(m, &v, &label2, current_s.as_deref(), cx)
        })
    }
}

impl RepoView {
    /// 隠す・表示するを切り替える目の印。ふだんは行に乗せたときだけ出し、隠している間は
    /// 斜線の付いた目を出し続ける。同じ名前のブランチが手元にあるリモートブランチは一緒に
    /// 隠れるので、出し続けるのは手元の行だけにする。
    fn eye_button(
        &self,
        id: usize,
        l: &RefLabel,
        hidden: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let stays = match &l.kind {
            RefKind::Branch => hidden,
            RefKind::Remote { .. } => {
                let local = format!("refs/heads/{}", l.remote_branch_name()?);
                hidden && self.refs.find(&local).is_none()
            }
            RefKind::Tag { .. } => return None,
        };
        let (icon, tip) = if hidden {
            (IconName::EyeOff, text::SHOW_HIDDEN_BRANCH)
        } else {
            (IconName::Eye, text::HIDE_BRANCH)
        };
        let label = l.clone();
        Some(
            div()
                .flex_shrink_0()
                .text_color(hex(Palette::TEXT_DIM))
                .when(!stays, |d| {
                    d.invisible().group_hover(ROW_GROUP, |s| s.visible())
                })
                .child(
                    icon_button(("eye", id), icon, tip)
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // 行のクリック（コミットの選択）には渡さない
                            cx.stop_propagation();
                            this.toggle_branch(&label, cx);
                        })),
                ),
        )
    }
}

/// 行に乗せたときに、行の中の印を出すための名前。
const ROW_GROUP: &str = "sidebar-row";

fn sidebar_row(id: (&'static str, usize), depth: usize) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .w_full()
        .h(px(ROW_H))
        .rounded(px(STYLE.row_radius))
        .pl(px(4.0 + depth as f32 * 10.0))
        .pr_2()
        .text_color(hex(Palette::TEXT))
        .cursor_pointer()
        .hover(|s| s.bg(shade(0.05)))
}

/// `[ahead 1, behind 2]` → `↑1 ↓2`
fn track_badge(track: &str) -> Option<String> {
    if is_gone(track) {
        return Some("×".into());
    }
    let (ahead, behind) = ahead_behind(track);
    let mut out = Vec::new();
    if ahead > 0 {
        out.push(format!("↑{ahead}"));
    }
    if behind > 0 {
        out.push(format!("↓{behind}"));
    }
    (!out.is_empty()).then(|| out.join(" "))
}

#[cfg(test)]
mod tests {
    use super::track_badge;

    #[test]
    fn track() {
        assert_eq!(track_badge("[ahead 1, behind 2]").as_deref(), Some("↑1 ↓2"));
        assert_eq!(track_badge("[behind 3]").as_deref(), Some("↓3"));
        assert_eq!(track_badge(""), None);
        assert_eq!(track_badge("[gone]").as_deref(), Some("×"));
    }
}
