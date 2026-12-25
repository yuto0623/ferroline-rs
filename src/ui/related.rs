//! つながりのあるブランチだけの表示: サイドバーの上の「表示」、残った理由ごとの並び、分かれ元の直し方。
//! 一覧の上の帯は `band` にある。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::filter::{OriginFix, Rule};
use crate::git::RefLabel;
use crate::related::Why;
use crate::text;
use crate::ui::dialogs::{Choice, Confirm};
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, hex, hexa};

const MENU_WIDTH: Pixels = px(330.);

impl RepoView {
    /// サイドバーのいちばん上の「表示」。今の見え方と本数を出し、押すと選べる。
    pub(super) fn render_view_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filter = &self.filter;
        let active = filter.is_active();
        let title = match (filter.rule(), filter.only()) {
            (Some(Rule::Related { .. }), _) => text::VIEW_RELATED,
            (Some(Rule::Active { .. }), _) => text::VIEW_ACTIVE,
            (None, Some(_)) => text::VIEW_ONLY,
            (None, None) if active => text::VIEW_SOME_HIDDEN,
            (None, None) => text::VIEW_ALL,
        };
        let total = self.branch_count;
        let shown = match filter.counts() {
            Some((shown, _)) => shown,
            None if filter.rule().is_some() => total,
            None if filter.only().is_some() => 1,
            None => total - filter.hidden().len().min(total),
        };
        let count = text::shown_of(shown, total);
        let view = cx.entity().downgrade();
        let icon = if active {
            IconName::Funnel
        } else {
            IconName::Eye
        };
        let tone = if active {
            Palette::ACCENT
        } else {
            Palette::TEXT_DIM
        };
        div()
            .pl(px(4.))
            .pr(px(6.))
            .pb(px(4.))
            .flex_shrink_0()
            .child(
                Button::new("branch-view")
                    .w_full()
                    .h(px(32.))
                    .px(px(9.))
                    .bg(hex(Palette::BG))
                    .border_1()
                    .border_color(hex(if active {
                        Palette::ACCENT
                    } else {
                        Palette::BORDER
                    }))
                    .tooltip(text::VIEW_TOOLTIP)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(7.))
                            .text_size(px(13.))
                            .text_color(hex(Palette::TEXT))
                            .child(Icon::new(icon).small().text_color(hex(tone)))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(hex(Palette::TEXT_DIM))
                                    .child(count),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .xsmall()
                                    .text_color(hex(Palette::TEXT_DIM)),
                            ),
                    )
                    .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, cx| {
                        view_menu(menu, &view, cx)
                    }),
            )
    }

    /// 分かれ元を直すダイアログ。
    pub fn ask_origin(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Rule::Related { base, .. }) = self.filter.rule() else {
            return;
        };
        let shown = self.filter.view().map(|v| v.shown).unwrap_or_default();
        let why = shown.iter().find(|e| e.name == name).map(|e| e.why);
        let message = match why {
            Some(Why::Unsure) => text::origin_is_unsure(base),
            _ => text::origin_question(base),
        };
        const FIXES: [(OriginFix, &str); 4] = [
            (OriginFix::Child, text::ORIGIN_CHILD),
            (OriginFix::Origin, text::ORIGIN_ORIGIN),
            (OriginFix::Unrelated, text::ORIGIN_UNRELATED),
            (OriginFix::Auto, text::ORIGIN_AUTO),
        ];
        let choice = Choice::new(FIXES.iter().map(|f| f.1).collect(), 0);
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_FIX_ORIGIN, message)
            .target(name.clone())
            .choice(choice.clone())
            .promise(text::ORIGIN_PROMISE)
            .ok(text::DECIDE)
            .open(window, cx, move |window, cx| {
                let fix = FIXES[choice.get()].0;
                run(window, cx, &|this, _, cx| {
                    let mut filter = this.filter.clone();
                    filter.fix_origin(&name, fix);
                    this.set_filter(filter, cx);
                });
                true
            });
    }

    /// 「元が不明」の印。押すと自分で決められる。
    pub(super) fn unsure_mark(&self, id: usize, name: &str, cx: &mut Context<Self>) -> Button {
        let name = name.to_string();
        Button::new(("unsure", id))
            .xsmall()
            .flex_shrink_0()
            .px(px(6.))
            .border_color(transparent_black())
            .bg(hexa(Palette::WARNING, 0.14))
            .tooltip(text::UNSURE_TOOLTIP)
            .child(
                div()
                    .text_xs()
                    .text_color(hex(Palette::WARNING))
                    .child(text::UNSURE_MARK),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                // 行のクリック（コミットの選択）には渡さない
                cx.stop_propagation();
                this.ask_origin(name.clone(), window, cx);
            }))
    }
}

/// 「表示」から開くメニュー。
fn view_menu(menu: PopupMenu, view: &WeakEntity<RepoView>, cx: &App) -> PopupMenu {
    let Some(v) = view.upgrade() else { return menu };
    let v = v.read(cx);
    let rule = v.filter.rule();
    // つながりは、もう見ていればそのブランチ、なければ今いるブランチから
    let base: Option<RefLabel> = v.current_label().cloned();
    let related = matches!(rule, Some(Rule::Related { .. }));
    let hint = match &base {
        Some(l) => text::view_related_hint(&l.name),
        None => text::VIEW_RELATED_NO_BRANCH.to_string(),
    };
    let all = !v.filter.is_active();
    menu.min_w(MENU_WIDTH)
        .max_w(MENU_WIDTH)
        .item(choice(
            view,
            IconName::Eye,
            text::VIEW_ALL,
            text::view_all_hint(v.branch_count),
            all,
            true,
            |this, cx| this.show_all_branches(cx),
        ))
        .separator()
        .item(choice(
            view,
            IconName::GitBranch,
            text::VIEW_RELATED,
            hint,
            related,
            base.is_some(),
            move |this, cx| {
                if let Some(l) = &base {
                    this.show_related_branches(l, cx)
                }
            },
        ))
        .item(choice(
            view,
            IconName::Clock,
            text::VIEW_ACTIVE,
            text::VIEW_ACTIVE_HINT.to_string(),
            matches!(rule, Some(Rule::Active { .. })),
            true,
            |this, cx| this.show_active_branches(cx),
        ))
}

/// 名前と説明を 2 段に書いた項目。
fn choice(
    view: &WeakEntity<RepoView>,
    icon: IconName,
    title: &'static str,
    hint: String,
    on: bool,
    enabled: bool,
    pick: impl Fn(&mut RepoView, &mut Context<RepoView>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::element(move |_, _| {
        let tone = |c| hex(if enabled { c } else { Palette::TEXT_FAINT });
        div()
            .flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(px(9.))
            .py(px(5.))
            .child(
                div()
                    .pt(px(2.))
                    .child(Icon::new(icon).small().text_color(tone(Palette::ACCENT))),
            )
            .child(
                div()
                    // 決めた幅で折り返す（決めないと、長い名前で枠からはみ出す）
                    .w(MENU_WIDTH - px(76.))
                    .min_w_0()
                    .whitespace_normal()
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(tone(Palette::TEXT))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(tone(Palette::TEXT_DIM))
                            .child(hint.clone()),
                    ),
            )
            .when(on, |d| {
                d.child(
                    Icon::new(IconName::Check)
                        .small()
                        .text_color(hex(Palette::ACCENT)),
                )
            })
    })
    .accessibility_label(title)
    .disabled(!enabled)
    .on_click(move |_, _, cx| {
        view.update(cx, |this, cx| pick(this, cx)).ok();
    })
}
