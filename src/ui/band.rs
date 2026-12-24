//! コミット一覧の上に出す帯。いまの一覧がふだんと違う見え方をしていることと、戻し方を伝える。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::filter::BranchFilter;
use crate::text;
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, hex};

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

impl RepoView {
    /// 表示するブランチを絞り込んでいるときの帯。
    pub(super) fn render_filter_band(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.filter.is_active() {
            return None;
        }
        let current = self.current_branch().filter(|c| self.filter.hides_name(c));
        let (s, bold) = filter_text(&self.filter, current);
        let tip: SharedString = s.clone().into();
        let strong = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let body = div()
            .id("filter-text")
            .truncate()
            .child(StyledText::new(s).with_highlights([(0..bold, strong)]))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            });
        let show_all = Button::new("show-all-branches")
            .icon(IconName::Eye)
            .label(text::SHOW_ALL_BRANCHES)
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.show_all_branches(cx)));
        Some(band(IconName::Funnel, body, show_all).when(self.loading, |d| d.opacity(0.85)))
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
