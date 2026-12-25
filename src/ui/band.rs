//! コミット一覧の上に出す帯。いまの一覧がふだんと違う見え方をしていることと、戻し方を伝える。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::filter::{BranchFilter, Rule};
use crate::text;
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, Tone, hex};

/// 帯の土台。`body` は入りきらなければ後ろを省き、`actions` は右端にいつも見せる。
pub fn band(icon: IconName, body: impl IntoElement, actions: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .min_h(px(40.))
        .flex_shrink_0()
        .px(px(12.))
        .py(px(5.))
        .bg(hex(Palette::SUBTLE))
        .border_b_1()
        .border_color(hex(Palette::BORDER))
        .text_size(px(13.))
        .child(
            div()
                .flex_shrink_0()
                .text_color(hex(Palette::ACCENT))
                .child(Icon::new(icon).small()),
        )
        .child(div().flex_1().min_w_0().truncate().child(body))
        .child(div().flex_shrink_0().child(actions))
}

impl RepoView {
    /// 日数と「自分の分だけ」の切り替え。
    fn active_controls(&self, row: Div, days: u32, mine: bool, cx: &mut Context<Self>) -> Div {
        const DAYS: [u32; 3] = [14, 30, 90];
        let choices = DAYS.map(|d| {
            Button::new(("active-days", d as usize))
                .label(text::within_days(d))
                .xsmall()
                .ghost()
                .selected(d == days)
                .on_click(cx.listener(move |this, _, _, cx| this.set_active(d, mine, cx)))
        });
        row.child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(6.))
                .border_1()
                .border_color(hex(Palette::BORDER))
                .child(
                    div()
                        .px(px(6.))
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(text::ACTIVE_DAYS),
                )
                .children(choices),
        )
        .child(
            Checkbox::new("active-mine")
                .label(text::ACTIVE_MINE)
                .checked(mine)
                .small()
                .on_click(
                    cx.listener(move |this, on: &bool, _, cx| this.set_active(days, *on, cx)),
                ),
        )
    }
}

/// 部品の多い帯。狭いときは文を折り返し、部品を次の段に送って、どちらも省かない。
fn wrapping_band(icon: IconName, body: impl IntoElement, actions: impl IntoElement) -> Div {
    toned_band(icon, Palette::ACCENT, body, actions)
}

/// 印の色を選べる、`wrapping_band`。
pub(super) fn toned_band(
    icon: IconName,
    tone: Tone,
    body: impl IntoElement,
    actions: impl IntoElement,
) -> Div {
    let icon = Icon::new(icon).small().text_color(hex(tone));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(px(12.))
        .gap_y(px(4.))
        .min_h(px(40.))
        .flex_shrink_0()
        .px(px(12.))
        .py(px(5.))
        .bg(hex(Palette::SUBTLE))
        .border_b_1()
        .border_color(hex(Palette::BORDER))
        .text_size(px(13.))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(260.))
                .items_center()
                .gap(px(10.))
                .child(icon)
                .child(div().flex_1().min_w_0().child(body)),
        )
        .child(actions)
}

/// 帯に出す文と、太字にする範囲。`current` は隠しているいまのブランチ。
fn filter_text(filter: &BranchFilter, current: Option<&str>) -> (String, usize) {
    let (mut s, bold) = match filter.only() {
        Some(only) => (text::showing_only(only), only.len()),
        None => {
            let n = filter.hidden().len();
            (
                text::hiding(filter.hidden()),
                text::branches_hidden(n).len(),
            )
        }
    };
    if let Some(current) = current {
        s.push_str(&text::current_is_hidden(current));
    }
    (s, bold)
}

/// 条件で絞り込んでいるときに帯に出す文と、太字にする範囲。
fn rule_text(filter: &BranchFilter, current: Option<&str>) -> Option<(String, usize)> {
    let rule = filter.rule()?;
    let bold = match rule {
        Rule::Related { base, .. } => base.len(),
        Rule::Active { .. } => 0,
    };
    let Some(view) = filter.view() else {
        let s = match rule {
            Rule::Related { base, .. } => text::finding_related(base),
            Rule::Active { .. } => text::FINDING_ACTIVE.to_string(),
        };
        return Some((s, bold));
    };
    let mut s = match rule {
        Rule::Related { base, .. } => text::related_to(base, view.shown.len()),
        Rule::Active { .. } => text::active_only(view.shown.len()),
    };
    s += &text::hiding_count(view.hidden.len(), view.hidden_by_hand());
    if view.narrowed {
        s += text::NARROWED;
    }
    if let Some(current) = current {
        s += &text::current_is_hidden(current);
    }
    Some((s, bold))
}

impl RepoView {
    /// 表示するブランチを絞り込んでいるときの帯。
    pub(super) fn render_filter_band(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.filter.is_active() {
            return None;
        }
        let current = self.current_branch().filter(|c| self.filter.hides_name(c));
        let by_rule = rule_text(&self.filter, current);
        let wraps = by_rule.is_some();
        let (s, bold) = by_rule.unwrap_or_else(|| filter_text(&self.filter, current));
        let tip: SharedString = s.clone().into();
        let strong = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let body = div()
            .id("filter-text")
            .when(!wraps, |d| d.truncate())
            .child(StyledText::new(s).with_highlights((bold > 0).then_some((0..bold, strong))))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            });
        let show_all = Button::new("show-all-branches")
            .icon(IconName::Eye)
            .label(text::SHOW_ALL_BRANCHES)
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.show_all_branches(cx)));
        let band = match self.filter.rule() {
            Some(rule) => {
                let controls = self.rule_controls(rule, cx).child(show_all);
                wrapping_band(IconName::Funnel, body, controls)
            }
            None => band(IconName::Funnel, body, show_all),
        };
        Some(band.when(self.loading, |d| d.opacity(0.85)))
    }

    /// 条件を変える部品。帯の右に置く。
    fn rule_controls(&self, rule: &Rule, cx: &mut Context<Self>) -> Div {
        let row = div().flex().flex_wrap().items_center().gap(px(10.));
        let (base, children) = match rule {
            Rule::Related { base, children } => (base, children),
            Rule::Active { days, mine } => return self.active_controls(row, *days, *mine, cx),
        };
        // 見ているブランチと今いるブランチが違うときだけ出す
        let current = self.current_label().filter(|l| l.name != *base).cloned();
        row.child(
            Checkbox::new("related-children")
                .label(text::SHOW_CHILDREN)
                .checked(*children)
                .small()
                .on_click(cx.listener(|this, on: &bool, _, cx| this.set_related_children(*on, cx))),
        )
        .children(current.map(|l| {
            Button::new("related-current")
                .label(text::FOLLOW_CURRENT)
                .small()
                .on_click(cx.listener(move |this, _, _, cx| this.show_related_branches(&l, cx)))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::filter_text;
    use crate::filter::BranchFilter;
    use crate::git::Refs;
    use crate::git::parse::parse_refs;

    #[test]
    fn the_band_says_what_is_hidden() {
        let labels =
            "1\x1frefs/heads/main\x1f\x1f\x1f\x1f\x1f\n2\x1frefs/heads/b\x1f\x1f\x1f\x1f\x1f";
        let refs = Refs {
            labels: parse_refs(labels, &[]),
            ..Default::default()
        };
        let mut f = BranchFilter::default();
        f.show_only(&refs.labels[1]);
        let (s, bold) = filter_text(&f, Some("main"));
        assert_eq!(
            s,
            "b だけを表示しています（今のブランチ main は隠れています）"
        );
        assert_eq!(&s[..bold], "b");
        f.toggle(&refs.labels[1], &refs);
        let (s, bold) = filter_text(&f, None);
        assert_eq!(s, "2 本を隠しています（b、main）");
        assert_eq!(&s[..bold], "2 本");
    }
}
