//! サイドバー: ローカル・リモート・タグ・スタッシュの一覧（仕様書 4 章）。

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::{RefKind, RefLabel};
use crate::text;
use crate::ui::commit_list::{DragPreview, DraggedBranch};
use crate::ui::menus;
use crate::ui::repo_view::{RepoView, Section};
use crate::ui::theme::{Palette, hex, hexa};

impl RepoView {
    pub fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let current = self.current_branch().map(str::to_string);
        let mut col = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .py_1()
            .bg(hex(Palette::PANEL))
            .text_sm();

        // ローカル
        let locals: Vec<RefLabel> = self.refs.branches().cloned().collect();
        col = col.child(self.section_header(
            Section::Local,
            text::LOCAL,
            IconName::Monitor,
            locals.len(),
            cx,
        ));
        if !self.collapsed_sections.contains(&Section::Local) {
            for (i, l) in locals.iter().enumerate() {
                col = col.child(self.ref_row(("local", i), l, current.as_deref(), 1, &view, cx));
            }
        }

        // リモート（リモートごとにまとめる）
        let remotes: Vec<RefLabel> = self.refs.remote_branches().cloned().collect();
        col = col.child(self.section_header(
            Section::Remote,
            text::REMOTE,
            IconName::Globe,
            remotes.len(),
            cx,
        ));
        if !self.collapsed_sections.contains(&Section::Remote) {
            let mut k = 0;
            for remote in self.refs.remotes.clone() {
                col = col.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .pl(px(20.))
                        .py(px(2.))
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(IconName::Cloud)
                        .child(remote.clone()),
                );
                for l in remotes
                    .iter()
                    .filter(|l| matches!(&l.kind, RefKind::Remote { remote: r } if *r == remote))
                {
                    col =
                        col.child(self.ref_row(("remote", k), l, current.as_deref(), 2, &view, cx));
                    k += 1;
                }
            }
        }

        // タグ
        let tags: Vec<RefLabel> = self.refs.tags().cloned().collect();
        col = col.child(self.section_header(
            Section::Tags,
            text::TAGS,
            IconName::Tag,
            tags.len(),
            cx,
        ));
        if !self.collapsed_sections.contains(&Section::Tags) {
            for (i, l) in tags.iter().enumerate() {
                col = col.child(self.ref_row(("tag", i), l, current.as_deref(), 1, &view, cx));
            }
        }

        // スタッシュ
        let stashes = self.refs.stashes.clone();
        col = col.child(self.section_header(
            Section::Stashes,
            text::STASHES,
            IconName::Archive,
            stashes.len(),
            cx,
        ));
        if !self.collapsed_sections.contains(&Section::Stashes) {
            for (i, s) in stashes.into_iter().enumerate() {
                let v = view.clone();
                let s2 = s.clone();
                col = col.child(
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
                                .child(format!("{}  {}", s.selector, s.message)),
                        )
                        .context_menu(move |m, _w, _cx| menus::stash_menu(m, &v, &s2)),
                );
            }
        }
        col
    }

    fn section_header(
        &self,
        section: Section,
        title: &'static str,
        icon: IconName,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let collapsed = self.collapsed_sections.contains(&section);
        div()
            .id(SharedString::from(format!("section-{title}")))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .pt_2()
            .pb_1()
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(hex(Palette::TEXT_DIM))
            .cursor_pointer()
            .hover(|s| s.text_color(hex(Palette::TEXT)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed_sections.remove(&section) {
                    this.collapsed_sections.insert(section);
                }
                cx.notify();
            }))
            .child(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .child(icon)
            .child(title)
            .child(div().flex_1())
            .child(
                div()
                    .font_weight(FontWeight::NORMAL)
                    .child(count.to_string()),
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
        let mut row = sidebar_row(id, depth)
            .when(is_current, |d| {
                d.bg(hexa(Palette::ACCENT, 0.14))
                    .font_weight(FontWeight::BOLD)
            })
            .when(!in_graph, |d| d.text_color(hex(Palette::TEXT_FAINT)))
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
        row.context_menu(move |m, _w, _cx| {
            menus::ref_menu_items(m, &v, &label2, current_s.as_deref())
        })
    }
}

fn sidebar_row(id: (&'static str, usize), depth: usize) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .pl(px(8.0 + depth as f32 * 12.0))
        .pr_2()
        .text_color(hex(Palette::TEXT))
        .cursor_pointer()
        .hover(|s| s.bg(hexa(0xffffff, 0.05)))
}

/// `[ahead 1, behind 2]` → `↑1 ↓2`
fn track_badge(track: &str) -> Option<String> {
    let t = track.trim_matches(|c| c == '[' || c == ']');
    if t.is_empty() {
        return None;
    }
    if t == "gone" {
        return Some("×".into());
    }
    let mut out = Vec::new();
    for part in t.split(',') {
        let part = part.trim();
        if let Some(n) = part.strip_prefix("ahead ") {
            out.push(format!("↑{n}"));
        } else if let Some(n) = part.strip_prefix("behind ") {
            out.push(format!("↓{n}"));
        }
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
