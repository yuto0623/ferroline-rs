//! サイドバー: ローカル・リモート・タグ・スタッシュの一覧（仕様書 4 章）。worktree と
//! サブモジュールの行は `places` にある。

use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::filter::{Rule, View};
use crate::git::parse::{ahead_behind, is_gone};
use crate::git::{RefKind, RefLabel};
use crate::related::{Group, Left, Why};
use crate::text;
use crate::ui::commit_list::{DragPreview, DraggedBranch};
use crate::ui::dialogs::icon_button;
use crate::ui::menus;
use crate::ui::platform::STYLE;
use crate::ui::pulls::PullItem;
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
    /// 絞り込みで残ったブランチの区分の見出し
    Group(Group),
    /// 絞り込みの結果の中のブランチ
    Picked {
        label: usize,
        depth: usize,
        note: Note,
    },
    /// 隠しているブランチの数。押すと並びを開く
    Hidden(Hidden),
    /// 隠しているブランチの数の見出し。下に理由ごとの `Hidden` が続く
    HiddenTotal(usize),
    /// `refs.stashes` の添字
    Stash(usize),
    /// `places.worktrees` の添字
    Worktree(usize),
    /// `places.submodules` の添字
    Submodule(usize),
    Pull(PullItem),
}

/// 隠しているブランチの 1 つの並び。
#[derive(Clone, Copy)]
struct Hidden {
    left: Left,
    count: usize,
    /// 上に `HiddenTotal` があるか
    nested: bool,
}

/// 絞り込みの結果の行に添えるもの。
#[derive(Clone, Copy, PartialEq)]
enum Note {
    Why(Why),
    /// 最後に動いた日時
    Moved(i64),
    /// 条件に合わず隠れている
    LeftOut,
    ByHand,
}

/// すべての行を同じ高さにする（uniform_list の条件）
const ROW_H: f32 = 30.0;

impl RepoView {
    pub fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let items = self.sidebar_items(self.pulls_on(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .py(px(8.))
            .pl(px(6.))
            .text_size(px(13.))
            .children((self.branch_count > 0).then(|| self.render_view_picker(cx)))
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
    /// `pulls` なら、プルリクエストの区分も出す（設定でオンにしたとき）。
    fn sidebar_items(&self, pulls: bool) -> Vec<Item> {
        let refs = &self.refs;
        let mut items = Vec::new();
        let open = |s: Section| !self.collapsed_sections.contains(&s);
        let of_kind = |f: fn(&RefKind) -> bool| -> Vec<usize> {
            (0..refs.labels.len())
                .filter(|&i| f(&refs.labels[i].kind))
                .collect()
        };

        if let Some(view) = self.filter.view() {
            self.picked_items(view, &mut items);
            self.other_items(true, pulls, &mut items);
            return items;
        }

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

        self.other_items(false, pulls, &mut items);
        items
    }

    /// 絞り込みで残ったブランチを、残った理由ごとに並べる。続けて、隠しているブランチの数。
    fn picked_items(&self, view: View<'_>, items: &mut Vec<Item>) {
        // 手元のブランチがあればそれを、なければリモートブランチを出す
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        for (i, l) in self.refs.labels.iter().enumerate() {
            if let Some(name) = l.branch_key() {
                let at = by_name.entry(name).or_insert(i);
                if l.kind == RefKind::Branch {
                    *at = i;
                }
            }
        }
        let mut last = None;
        for e in &view.shown {
            let Some(&label) = by_name.get(e.name.as_str()) else {
                continue;
            };
            if last.replace(e.group) != Some(e.group) {
                items.push(Item::Group(e.group));
            }
            items.push(Item::Picked {
                label,
                depth: e.depth + 1,
                note: match e.group {
                    Group::Active => Note::Moved(e.time),
                    _ => Note::Why(e.why),
                },
            });
        }
        if view.hidden.is_empty() {
            return;
        }
        // つながりは 1 つにまとめ、今動いているものは理由ごとに分ける
        let nested = matches!(self.filter.rule(), Some(Rule::Active { .. }));
        let lists: &[Left] = if nested {
            items.push(Item::HiddenTotal(view.hidden.len()));
            &[Left::ByHand, Left::Merged, Left::Quiet, Left::Others]
        } else {
            &[Left::Unrelated]
        };
        for &left in lists {
            let here = (view.hidden.iter()).filter(|(_, why)| !nested || *why == left);
            let count = here.clone().count();
            if count == 0 {
                continue;
            }
            items.push(Item::Hidden(Hidden {
                left,
                count,
                nested,
            }));
            if self.hidden_open.contains(&left) {
                items.extend(here.filter_map(|(name, why)| {
                    Some(Item::Picked {
                        label: *by_name.get(name)?,
                        depth: 1 + usize::from(nested),
                        note: match why {
                            Left::ByHand => Note::ByHand,
                            _ => Note::LeftOut,
                        },
                    })
                }));
            }
        }
    }

    /// 今動いているとみなす日数。
    fn active_days(&self) -> u32 {
        match self.filter.rule() {
            Some(Rule::Active { days, .. }) => *days,
            _ => 0,
        }
    }

    fn group_title(&self, group: Group) -> SharedString {
        match group {
            Group::Origin => text::GROUP_ORIGIN.into(),
            Group::Base => text::GROUP_BASE.into(),
            Group::Child => text::GROUP_CHILD.into(),
            Group::Unsure => text::GROUP_UNSURE.into(),
            Group::Added => text::GROUP_ADDED.into(),
            Group::Always => text::GROUP_ALWAYS.into(),
            Group::Active => text::group_active(self.active_days()).into(),
        }
    }

    /// リモート・タグ・スタッシュ。`names_only` なら、リモートはリモート名だけを並べる
    /// （リモートブランチは、絞り込みの結果のほうに出ている）。
    fn other_items(&self, names_only: bool, pulls: bool, items: &mut Vec<Item>) {
        let refs = &self.refs;
        let open = |s: Section| !self.collapsed_sections.contains(&s);
        let of_kind = |f: fn(&RefKind) -> bool| -> Vec<usize> {
            (0..refs.labels.len())
                .filter(|&i| f(&refs.labels[i].kind))
                .collect()
        };
        // worktree とサブモジュールは、使っているリポジトリでだけ出す
        let trees = self.places.worktrees.len();
        if trees > 0 {
            items.push(Item::Header {
                section: Section::Worktrees,
                count: trees,
            });
            if open(Section::Worktrees) {
                items.extend((0..trees).map(Item::Worktree));
            }
        }

        // リモート（リモートごとにまとめる）
        let remotes = of_kind(|k| matches!(k, RefKind::Remote { .. }));
        items.push(Item::Header {
            section: Section::Remote,
            count: if names_only {
                refs.remotes.len()
            } else {
                remotes.len()
            },
        });
        if open(Section::Remote) {
            for (r, name) in refs.remotes.iter().enumerate() {
                items.push(Item::Remote(r));
                if names_only {
                    continue;
                }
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

        let submodules = self.places.submodules.len();
        if submodules > 0 {
            items.push(Item::Header {
                section: Section::Submodules,
                count: submodules,
            });
            if open(Section::Submodules) {
                items.extend((0..submodules).map(Item::Submodule));
            }
        }

        if pulls {
            items.push(Item::Header {
                section: Section::Pulls,
                count: self.pull_count(),
            });
            if open(Section::Pulls) {
                items.extend(self.pull_items().into_iter().map(Item::Pull));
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
                    Section::Worktrees => (text::WORKTREES, IconName::FolderTree),
                    Section::Remote => (text::REMOTE, IconName::Globe),
                    Section::Submodules => (text::SUBMODULES, IconName::Boxes),
                    Section::Pulls => (text::PULLS, IconName::GitPullRequest),
                    Section::Tags => (text::TAGS, IconName::Tag),
                    Section::Stashes => (text::STASHES, IconName::Archive),
                };
                let header = self.section_header(section, title, icon, count, cx);
                if section == Section::Remote {
                    let v = view.clone();
                    header
                        .context_menu(move |m, _w, _cx| menus::remotes_menu(m, &v))
                        .into_any_element()
                } else if section == Section::Pulls {
                    let v = view.clone();
                    header
                        .context_menu(move |m, _w, cx| menus::pulls_menu(m, &v, cx))
                        .into_any_element()
                } else {
                    header.into_any_element()
                }
            }
            Item::Worktree(i) => self.worktree_row(i, view, cx),
            Item::Submodule(i) => self.submodule_row(i, view, cx),
            Item::Pull(item) => self.pull_item(item, view, cx),
            Item::Remote(r) => self.remote_row(r, view, cx).into_any_element(),
            Item::Ref { label, depth } => self
                .ref_row(
                    ("ref", label),
                    &self.refs.labels[label],
                    current,
                    depth,
                    None,
                    view,
                    cx,
                )
                .into_any_element(),
            Item::Picked { label, depth, note } => {
                let l = &self.refs.labels[label];
                self.ref_row(("ref", label), l, current, depth, Some(note), view, cx)
                    .into_any_element()
            }
            Item::Group(group) => div()
                .flex()
                .items_end()
                .w_full()
                .h(px(ROW_H))
                .pl(px(12.))
                .pb(px(4.))
                .text_xs()
                .text_color(hex(Palette::TEXT_DIM))
                .child(self.group_title(group))
                .into_any_element(),
            Item::HiddenTotal(count) => div()
                .flex()
                .items_center()
                .w_full()
                .h(px(ROW_H))
                .pl(px(12.))
                .pr(px(10.))
                .border_t_1()
                .border_color(shade(0.10))
                .text_xs()
                .text_color(hex(Palette::TEXT_DIM))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(text::HIDDEN_BRANCHES),
                )
                .child(text::branches_hidden(count))
                .into_any_element(),
            Item::Hidden(hidden) => self.hidden_row(hidden, cx).into_any_element(),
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

    /// 隠しているブランチの数の行。
    fn hidden_row(&self, hidden: Hidden, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Hidden {
            left,
            count,
            nested,
        } = hidden;
        let title: SharedString = match left {
            Left::Unrelated => text::HIDDEN_BRANCHES.into(),
            Left::ByHand => text::HIDDEN_BY_HAND.into(),
            Left::Merged => text::LEFT_MERGED.into(),
            Left::Quiet => text::left_quiet(self.active_days()).into(),
            Left::Others => text::LEFT_OTHERS.into(),
        };
        let icon = if self.hidden_open.contains(&left) {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        sidebar_row(("hidden-branches", left as usize), 1)
            .when(!nested, |d| d.border_t_1().border_color(shade(0.10)))
            .text_xs()
            .text_color(hex(Palette::TEXT_DIM))
            .child(Icon::new(icon).xsmall())
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(text::branches_hidden(count))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.hidden_open.remove(&left) {
                    this.hidden_open.insert(left);
                }
                cx.notify();
            }))
    }

    /// リモート名の行。乗せると URL と、自動フェッチの結果を出す。
    fn remote_row(
        &self,
        r: usize,
        view: &WeakEntity<RepoView>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let name = self.refs.remotes[r].clone();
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
            .children(self.remote_check(&name, cx))
            .tooltip(self.remote_tooltip(&name, cx))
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
            .when(section == Section::Pulls, |d| {
                d.group(ROW_GROUP).children(self.pulls_button(cx))
            })
            // まだ読めていないものを「0」と出すと、ないように見える
            .when(section != Section::Pulls || self.pulls_known(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(count.to_string()),
                )
            })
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

    #[allow(clippy::too_many_arguments)]
    fn ref_row(
        &self,
        id: (&'static str, usize),
        l: &RefLabel,
        current: Option<&str>,
        depth: usize,
        note: Option<Note>,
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
            // 手元とリモートを混ぜて並べるときは、リモートにしかないことを印で示す
            RefKind::Remote { .. } if note.is_some() => IconName::Globe,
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
        let eye = self.eye_button(id.1, l, hidden, note, cx);
        let unsure = (note == Some(Note::Why(Why::Unsure)))
            .then(|| self.unsure_mark(id.1, l.branch_key().unwrap_or_default(), cx));
        let moved = match note {
            Some(Note::Moved(time)) => Some(text::moved_on(time, text::now_unix())),
            _ => None,
        };
        let why = match note {
            Some(Note::Why(Why::Fixed)) => Some(text::WHY_FIXED),
            Some(Note::Why(Why::Record)) => Some(text::WHY_RECORD),
            Some(Note::Why(Why::OnTop)) => Some(text::WHY_ON_TOP),
            Some(Note::Why(Why::Trunk)) => Some(text::WHY_TRUNK),
            _ => None,
        };
        // 日付や印で名前が短く切れるので、名前も全部出す
        let tip = note.map(|_| match why {
            Some(why) => SharedString::from(format!("{}\n{why}", l.name)),
            None => l.name.clone().into(),
        });
        let mut row = sidebar_row(id, depth)
            .group(ROW_GROUP)
            .when(is_current, mark_current)
            .when(!in_graph || hidden, |d| {
                d.text_color(hex(Palette::TEXT_FAINT))
            })
            .child(
                div()
                    .id("mark")
                    .flex_shrink_0()
                    .text_color(hex(if is_current {
                        Palette::ACCENT
                    } else {
                        Palette::TEXT_DIM
                    }))
                    .child(icon)
                    // 行全体に付けると、すぐ右クリックしたときにメニューの上に残る
                    .when_some(tip, |d, tip| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    }),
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
            .children(unsure)
            .when_some(moved, |d, moved| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(moved),
                )
            })
            .when(note == Some(Note::ByHand), |d| {
                d.child(div().flex_shrink_0().text_xs().child(text::HIDDEN_BY_HAND))
            })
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
        note: Option<Note>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let stays = match &l.kind {
            // 条件で隠れているものは「隠しているブランチ」にまとまっているので、印は要らない
            _ if note == Some(Note::LeftOut) => false,
            RefKind::Branch => hidden,
            RefKind::Remote { .. } => {
                let local = format!("refs/heads/{}", l.remote_branch_name()?);
                hidden && self.refs.find(&local).is_none()
            }
            RefKind::Tag { .. } => return None,
        };
        let (icon, tip) = if note == Some(Note::LeftOut) {
            (IconName::Eye, text::ADD_TO_VIEW)
        } else if hidden {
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

/// 選んでいる行の印。Windows では行の左端の短い縦線、Mac では行を囲む角丸の面だけ。
pub(super) fn mark_current(row: Stateful<Div>) -> Stateful<Div> {
    row.bg(shade(0.06))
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
}

/// 行に乗せたときに、行の中の印を出すための名前。
pub(super) const ROW_GROUP: &str = "sidebar-row";

pub(super) fn sidebar_row(id: (&'static str, usize), depth: usize) -> Stateful<Div> {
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
