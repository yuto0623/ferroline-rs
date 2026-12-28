//! タブの下の操作の列（ツールバー）。左に今の状態、真ん中に操作、右に検索を置く。
//! 左右の端には、その側の欄（サイドバー・右の欄）を開け閉めするボタンを置く。
//!
//! 真ん中のボタンは幅を決めてあるので、件数や札が出たり消えたりしても動かない。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable, Icon, Selectable, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::text;
use crate::ui::app::{FerrolineApp, SIDEBAR_KEY, ToggleSidebar};
use crate::ui::dialogs::icon_button;
use crate::ui::theme::{Palette, chrome, hex, hexa};
use crate::ui::{pull_all, undo};

const HEIGHT: f32 = 48.0;
/// 下の罫線を除いた高さ。真ん中のボタンは、この高さいっぱいを押せるようにする
const BUTTON_H: f32 = HEIGHT - 1.0;
/// ボタンの面（マウスを乗せたときに色が付く所）は、押せる範囲より上下左右に少し小さくする
const FACE_H: f32 = 39.0;
const FACE_INSET: f32 = 2.0;

const FETCH_W: f32 = 56.0;
const PULL_W: f32 = 60.0;
const PULL_MENU_W: f32 = 24.0;
const PUSH_W: f32 = 64.0;
const BRANCH_W: f32 = 70.0;
const STASH_W: f32 = 62.0;
const UNDO_W: f32 = 56.0;
/// 左右の端のボタン。窓の端まで押せるようにし、見える面は端から少し離す
const EDGE_W: f32 = 38.0;
const EDGE_FACE: f32 = 30.0;
/// 左右の端のボタンと、その隣との間
const EDGE_GAP: f32 = 4.0;
/// 区切りの縦線と、その左右の余白
const LINE_W: f32 = 9.0;

/// 真ん中のボタンの列の幅。検索欄がどこまで伸びられるかを決めるのにも使う
pub(super) const CENTER_W: f32 =
    FETCH_W + PULL_W + PULL_MENU_W + PUSH_W + LINE_W + BRANCH_W + STASH_W + UNDO_W;
/// 検索欄と真ん中のボタンの間
pub(super) const SEARCH_GAP: f32 = 10.0;

/// 真ん中に並べるボタン。アイコンの下に小さな名前を置き、幅は中身によらず決まっている。
///
/// メニューや一覧が開いている間（[`Selectable::open`]）は、押したときの色のままにする。
#[derive(IntoElement)]
pub(super) struct ToolButton {
    button: Button,
    id: &'static str,
    icon: IconName,
    /// 下に出す名前。読み上げの名前にもなる
    label: Option<&'static str>,
    /// 左右の端に置く、アイコンだけのボタン
    edge: bool,
    width: f32,
    count: usize,
    disabled: bool,
}

impl ToolButton {
    pub(super) fn new(id: &'static str, icon: IconName, width: f32) -> Self {
        ToolButton {
            button: Button::new(id),
            id,
            icon,
            label: None,
            edge: false,
            width,
            count: 0,
            disabled: false,
        }
    }

    /// 左右の端に置くボタン。`name` は乗せたときの説明と、読み上げの名前になる。
    fn edge(id: &'static str, icon: IconName, name: &'static str) -> Self {
        let mut this = Self::new(id, icon, EDGE_W).tooltip(name);
        this.button = this.button.accessibility_label(name);
        this.edge = true;
        this
    }

    fn label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }

    /// アイコンの右上に出す件数。0 なら出さない。
    fn count(mut self, count: usize) -> Self {
        self.count = count;
        self
    }

    fn tooltip(mut self, tooltip: &'static str) -> Self {
        self.button = self.button.tooltip(tooltip);
        self
    }

    /// 説明の横に、今の割り当てのキーも出す。
    fn tooltip_with_key(mut self, tooltip: &'static str, action: &dyn Action) -> Self {
        self.button = (self.button).tooltip_with_action(tooltip, action, Some(SIDEBAR_KEY));
        self
    }

    fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.button = self.button.on_click(f);
        self
    }
}

impl Disableable for ToolButton {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for ToolButton {
    fn selected(mut self, selected: bool) -> Self {
        self.button = self.button.selected(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.button.is_selected()
    }

    fn open(mut self, open: bool) -> Self {
        self.button = self.button.open(open);
        self
    }

    fn is_open(&self) -> bool {
        self.button.is_open()
    }
}

impl Styled for ToolButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.button.style()
    }
}

impl InteractiveElement for ToolButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.button.interactivity()
    }
}

impl DropdownMenu for ToolButton {}

impl RenderOnce for ToolButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ToolButton {
            button,
            id,
            icon,
            label,
            edge,
            width,
            count,
            disabled,
        } = self;
        let held = button.is_open() || button.is_selected();
        let tokens = &cx.theme().tokens;
        // 色は、ほかのツールバーのボタン（ghost）と同じにする
        let mut hover: Background = tokens.accent.into();
        if cx.theme().mode.is_dark() {
            hover = hover.opacity(0.5);
        }
        let pressed: Background = tokens.secondary_active.into();

        let glyph = match label {
            Some(_) => Icon::new(icon)
                .size(px(18.))
                .when(!disabled, |i| i.text_color(hex(Palette::ACCENT))),
            None => Icon::new(icon).size(px(if edge { 16. } else { 14. })),
        };
        let (face_w, face_h) = match label {
            _ if edge => (EDGE_FACE, EDGE_FACE),
            Some(_) => (width - FACE_INSET * 2., FACE_H),
            None => (width - FACE_INSET, FACE_H),
        };
        let face = div()
            .id("face")
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .gap(px(2.))
            .w(px(face_w))
            .h(px(face_h))
            .rounded(px(6.))
            .when(held && !disabled, |d| d.bg(pressed))
            .when(!held && !disabled, |d| {
                d.group_hover(id, |s| s.bg(hover))
                    .group_active(id, |s| s.bg(pressed))
            })
            .child(
                div()
                    .relative()
                    .child(glyph)
                    .when(count > 0, |d| d.child(count_mark(count))),
            )
            .when_some(label, |d, label| {
                d.child(
                    div()
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .whitespace_nowrap()
                        .when(!disabled, |d| d.text_color(hex(Palette::TEXT_DIM)))
                        .child(label),
                )
            });

        // 面だけに色を付けるので、押せる範囲のほうはいつも透明にする
        button
            .custom(ButtonCustomVariant::new(cx))
            .group(id)
            .when_some(label, |b, label| b.accessibility_label(label))
            .disabled(disabled)
            .w(px(width))
            .h(px(BUTTON_H))
            .px_0()
            .child(face)
            .debug_probe(id)
    }
}

/// アイコンの右上に重ねる件数。ボタンの幅を変えないよう、桁が多いほど詰める。
/// 100 以上の正しい数は、サイドバーのブランチの横に出ている。
fn count_mark(count: usize) -> Div {
    let (label, pad, left) = match count {
        0..=9 => (count.to_string(), 5., 1.),
        10..=99 => (count.to_string(), 3., 1.),
        _ => ("99+".to_string(), 2., -3.),
    };
    count_badge(label)
        .absolute()
        .top(px(-4.))
        .left(relative(1.))
        .ml(px(left))
        .px(px(pad))
        .line_height(px(15.))
}

/// 取り込んでいない／送っていないコミットやブランチの数。
pub(super) fn count_badge(n: String) -> Div {
    div()
        .px(px(6.))
        .rounded_full()
        .bg(hex(Palette::ACCENT))
        .text_color(hex(Palette::ON_ACCENT))
        .text_size(px(11.))
        .line_height(px(16.))
        .child(n)
}

/// 真ん中の列の、区切りの縦線。
fn line() -> Div {
    div()
        .w(px(1.))
        .h(px(20.))
        .mx(px((LINE_W - 1.) / 2.))
        .flex_shrink_0()
        .bg(hex(Palette::BORDER))
}

impl FerrolineApp {
    /// 左・真ん中・右の 3 つに分ける。左右を同じ幅にして、真ん中を窓の真ん中に置く。
    /// 端のボタンが窓の端まで押せるように、左右に余白は付けない。
    pub(super) fn render_toolbar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("toolbar")
            .flex()
            .flex_row()
            .items_center()
            .h(px(HEIGHT))
            .flex_shrink_0()
            .bg(chrome())
            .border_b_1()
            .border_color(hex(Palette::BORDER))
            .child(self.render_status(window, cx))
            .child(self.render_operations(window, cx))
            .child(self.render_tools(cx))
    }

    /// 左: サイドバーのボタン、今いるブランチ（ほかの所に出ていないとき）と、進行状況か結果の札。
    /// 長いものは途中で切り、真ん中のボタンを押し出さない。
    fn render_status(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // ブランチ名はふだんサイドバーで分かるので、隠しているときと、
        // ブランチにいないとき（detached HEAD）だけここにも出す
        let branch = self.active_tab().and_then(|t| {
            let t = t.read(cx);
            match t.current_branch() {
                Some(b) => t.sidebar_hidden.then(|| SharedString::from(b.to_string())),
                None => t.loaded_once.then(|| text::DETACHED_HEAD.into()),
            }
        });
        let result = self
            .active_tab()
            .and_then(|t| pull_all::render_result(t, window, cx));
        let status = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .pl(px(EDGE_GAP))
            .pr(px(12.))
            .when_some(branch, |d, b| {
                let full = b.clone();
                d.child(
                    div()
                        .id("toolbar-branch")
                        .flex()
                        .items_center()
                        .gap_1()
                        // 札と並ぶときは、こちらを先に縮める（全部の名前は、乗せると分かる）
                        .flex_shrink(9.)
                        .min_w(px(52.))
                        .max_w(px(260.))
                        .text_sm()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(Icon::new(IconName::GitBranch).flex_shrink_0())
                        .child(div().min_w_0().truncate().child(b))
                        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                        .debug_probe("branch-name"),
                )
            })
            .children(self.render_busy(cx))
            .children(result);
        // 余白は内側に付ける。外側に付けると右より広くなり、真ん中のボタンがずれる
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .child(self.render_sidebar_button(cx))
            .child(status)
            .debug_probe("left")
    }

    /// 左端: サイドバーの開け閉め。閉じても同じ所に残るので、同じ所を押せばまた開く。
    fn render_sidebar_button(&self, cx: &mut Context<Self>) -> ToolButton {
        let (icon, name) = if self.state.sidebar_hidden {
            (IconName::PanelLeftOpen, text::OPEN_SIDEBAR)
        } else {
            (IconName::PanelLeftClose, text::CLOSE_SIDEBAR)
        };
        ToolButton::edge("toggle-sidebar", icon, name)
            .tooltip_with_key(name, &ToggleSidebar)
            .disabled(self.active_tab().is_none())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(true, cx)))
    }

    /// 右端: 右の欄の開け閉め。
    fn render_detail_button(&self, cx: &mut Context<Self>) -> ToolButton {
        let (icon, name) = if self.state.detail_hidden {
            (IconName::PanelRightOpen, text::OPEN_DETAIL)
        } else {
            (IconName::PanelRightClose, text::CLOSE_DETAIL)
        };
        ToolButton::edge("toggle-detail", icon, name)
            .disabled(self.active_tab().is_none())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(false, cx)))
    }

    /// 真ん中: よく使う git の操作。
    fn render_operations(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (busy, ahead, behind) = match self.active_tab() {
            Some(t) => {
                let t = t.read(cx);
                let (ahead, behind) = t.ahead_behind();
                (t.busy.is_some() || t.is_tidying(), ahead, behind)
            }
            None => (false, 0, 0),
        };
        let enabled = self.active_tab().is_some() && !busy;
        let tool = |id, icon, label, width| {
            ToolButton::new(id, icon, width)
                .label(label)
                .disabled(!enabled)
        };
        let tab = self.active_tab().cloned();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            // 開いた検索欄が重なる間は、下からはみ出して見えないように隠す（押せなくもなる）
            .when(self.search_covers_tools(window, cx), |d| d.invisible())
            .child(
                tool("fetch", IconName::CloudDownload, text::FETCH, FETCH_W).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| t.fetch(w, cx))
                    },
                )),
            )
            .child(
                tool("pull", IconName::ArrowDownToLine, text::PULL, PULL_W)
                    .count(behind as usize)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_pull(w, cx))
                    })),
            )
            // プルの右の「▼」。今のブランチだけか、すべてのブランチかを選ぶ
            .child(
                ToolButton::new("pull-menu", IconName::ChevronDown, PULL_MENU_W)
                    .tooltip(text::PULL_MENU)
                    .disabled(!enabled)
                    .dropdown_menu_with_anchor(
                        Anchor::TopLeft,
                        move |menu, window, cx| match &tab {
                            Some(t) => pull_all::pull_menu(menu, t, window, cx),
                            None => menu,
                        },
                    ),
            )
            .child(
                tool("push", IconName::ArrowUpFromLine, text::PUSH, PUSH_W)
                    .count(ahead as usize)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_push(None, w, cx))
                    })),
            )
            .child(line())
            .child(
                tool(
                    "branch",
                    IconName::GitBranchPlus,
                    text::NEW_BRANCH,
                    BRANCH_W,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.with_active_window(window, cx, |t, w, cx| {
                        t.ask_create_branch("HEAD".into(), w, cx)
                    })
                })),
            )
            .child(
                tool("stash", IconName::Archive, text::STASH, STASH_W).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.with_active_window(window, cx, |t, w, cx| t.ask_stash(w, cx))
                    },
                )),
            )
            .child(undo::render_list(
                tool("undo", IconName::Undo2, text::UNDO, UNDO_W).tooltip(text::UNDO),
                self.active_tab(),
                enabled,
                window,
                cx,
            ))
            .debug_probe("center")
    }

    /// 右: 検索欄の場所と小さなボタン、右の欄のボタン。
    fn render_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            // 狭すぎる窓では縮めない（右端の設定などを、窓の外へ押し出さない）
            .flex_1()
            .items_center()
            .gap_1()
            .child(self.search_slot(cx))
            .child(
                icon_button("reload", IconName::RefreshCw, text::RELOAD)
                    .disabled(self.active_tab().is_none())
                    .on_click(
                        cx.listener(|this, _, _, cx| this.with_active(cx, |t, cx| t.reload(cx))),
                    ),
            )
            .child(
                icon_button("settings", IconName::Settings, text::SETTINGS)
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
            .child(self.render_detail_button(cx))
            .debug_probe("right")
    }

    /// git の処理中は、ツールバーの左に進行状況を出す（仕様書 6 章）。
    /// もともと空いている所に出すので、出たり消えたりしても画面はずれない。
    fn render_busy(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let tab = self.active_tab()?.read(cx);
        let label = tab.busy.clone()?;
        let stops = tab.busy_stop.is_some();
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px_2()
                .min_w_0()
                .max_w(px(280.))
                .flex_shrink(1.)
                .rounded_md()
                .bg(hexa(Palette::ACCENT, 0.18))
                .border_1()
                .border_color(hexa(Palette::ACCENT, 0.6))
                .text_xs()
                .child(
                    div().flex_shrink_0().child(
                        gpui_kit::component::spinner::Spinner::new()
                            .small()
                            .color(hex(Palette::ACCENT)),
                    ),
                )
                .child(div().min_w_0().truncate().child(label))
                .when(stops, |d| {
                    let stop = icon_button("stop-busy", IconName::X, text::STOP)
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.with_active(cx, |t, cx| t.stop_busy(cx))
                        }));
                    // 文字が長くても、やめるボタンは切れないようにする
                    d.child(div().flex_shrink_0().child(stop).debug_probe("stop-busy"))
                })
                .debug_probe("busy"),
        )
    }
}

/// 画面テストで、並べ終えた位置を調べるための印。ふだんのビルドでは何もしない。
pub(super) trait DebugProbe: ParentElement + Sized {
    fn debug_probe(self, _name: &'static str) -> Self {
        #[cfg(test)]
        let this = self.child(probe::mark(_name));
        #[cfg(not(test))]
        let this = self;
        this
    }
}

impl<T: ParentElement + Sized> DebugProbe for T {}

#[cfg(test)]
pub(super) mod probe {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use gpui_kit::*;

    thread_local! {
        static SEEN: RefCell<HashMap<&'static str, Bounds<Pixels>>> = RefCell::default();
    }

    pub(super) fn mark(name: &'static str) -> impl IntoElement {
        canvas(
            move |bounds, _, _| {
                SEEN.with_borrow_mut(|s| s.insert(name, bounds));
            },
            |_, _, _, _| (),
        )
        .absolute()
        .inset_0()
        .size_full()
    }

    /// 前に呼んだあとに並べたものの位置。
    pub(in crate::ui) fn take() -> HashMap<&'static str, Bounds<Pixels>> {
        SEEN.take()
    }
}
