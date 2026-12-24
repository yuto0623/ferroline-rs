//! 確認ダイアログ・入力ダイアログ・エラー表示（仕様書 5.5・6 章）。
//!
//! 取り返しのつかない操作では、対象の名前を見出しの下にはっきり出す。

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::GitError;
use crate::settings::Unreadable;
use crate::text;
use crate::ui::settings_view::action_button;
use crate::ui::theme::{Palette, dialog_bg, hex};

pub fn notify_error(window: &mut Window, cx: &mut App, message: &str) {
    window.push_notification(Notification::error(message.to_string()), cx);
}

pub fn notify_success(window: &mut Window, cx: &mut App, message: &str) {
    window.push_notification(Notification::success(message.to_string()), cx);
}

/// 設定ファイルについての通知。同じ種類は 1 つだけ出す（新しいものに置き換わる）。
struct SettingsFileNotice;

/// 設定ファイルを読めなかったことを知らせる。閉じるまで出しておく。
pub fn notify_unreadable_settings(window: &mut Window, cx: &mut App, u: &Unreadable) {
    let note = Notification::warning(text::settings_unreadable(u)).title(text::SETTINGS_UNREADABLE);
    window.push_notification(note.id::<SettingsFileNotice>().autohide(false), cx);
}

/// 読めなかった元のファイルを別の名前で残したことを知らせる。閉じるまで出しておく。
pub fn notify_settings_kept(window: &mut Window, cx: &mut App, kept: &Path) {
    let note = Notification::success(text::settings_kept(kept));
    window.push_notification(note.id::<SettingsFileNotice>().autohide(false), cx);
}

/// git のエラー文を、訳さずにそのまま見せる。
pub fn show_git_error(window: &mut Window, cx: &mut App, title: &str, err: &GitError) {
    let title: SharedString = title.to_string().into();
    let command: SharedString = err.command.clone().into();
    let message: SharedString = err.message.clone().into();
    window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog
            .title(title.clone())
            .w(px(620.))
            .bg(dialog_bg())
            .child(
                v_flex_gap()
                    .child(
                        div()
                            .text_xs()
                            .text_color(hex(Palette::TEXT_DIM))
                            .font_family(MONO)
                            .child(command.clone()),
                    )
                    .child(
                        div()
                            .id("git-error")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded_md()
                            .bg(hex(Palette::SUBTLE))
                            .font_family(MONO)
                            .text_sm()
                            .text_color(hex(Palette::DANGER))
                            .child(message.clone()),
                    ),
            )
            .footer(
                h_flex_end().child(
                    Button::new("close")
                        .label(text::CLOSE)
                        .primary()
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

pub const MONO: &str = crate::ui::platform::STYLE.mono_font;

pub fn v_flex_gap() -> Div {
    div().flex().flex_col().gap_2()
}

pub fn h_flex_end() -> Div {
    div().flex().flex_row().justify_end().gap_2().w_full()
}

/// ダイアログの中の選択肢（チェックボックス）。
#[derive(Clone)]
pub struct Opt {
    pub label: &'static str,
    pub value: Rc<Cell<bool>>,
}

impl Opt {
    pub fn new(label: &'static str, initial: bool) -> Opt {
        Opt {
            label,
            value: Rc::new(Cell::new(initial)),
        }
    }
    pub fn get(&self) -> bool {
        self.value.get()
    }
}

/// 入力欄。
#[derive(Clone)]
pub struct Field {
    pub label: &'static str,
    pub state: Entity<InputState>,
    /// 欄の右に置くボタン
    button: Option<(&'static str, Action)>,
}

type Action = Rc<dyn Fn(&mut Window, &mut App)>;
type Live = Box<dyn Fn(&App) -> AnyElement>;

impl Field {
    pub fn new(label: &'static str, initial: &str, window: &mut Window, cx: &mut App) -> Field {
        let initial = initial.to_string();
        let state = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        Field {
            label,
            state,
            button: None,
        }
    }
    pub fn button(
        mut self,
        label: &'static str,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Field {
        self.button = Some((label, Rc::new(f)));
        self
    }
    pub fn value(&self, cx: &App) -> String {
        self.state.read(cx).value().trim().to_string()
    }
}

/// 選択肢から 1 つ選ぶ（ラジオボタン相当）。
#[derive(Clone)]
pub struct Choice {
    pub labels: Vec<&'static str>,
    pub selected: Rc<Cell<usize>>,
}

impl Choice {
    pub fn new(labels: Vec<&'static str>, initial: usize) -> Choice {
        Choice {
            labels,
            selected: Rc::new(Cell::new(initial)),
        }
    }
    pub fn get(&self) -> usize {
        self.selected.get()
    }
}

/// 確認ダイアログの中身。
pub struct Confirm {
    pub title: &'static str,
    /// 何をするかの説明（対象の名前を含める）
    pub message: String,
    /// 対象の名前（大きく出す）。なくてもよい
    pub target: Option<String>,
    pub fields: Vec<Field>,
    pub choice: Option<Choice>,
    /// 入力に合わせて変わる補足。欄のすぐ下に出す
    live: Option<Live>,
    pub options: Vec<Opt>,
    /// 選択肢の下に出す補足
    pub note: Option<String>,
    /// 補足を、見出しの付いた段落で並べるとき
    pub details: Vec<(&'static str, String)>,
    /// 「これはしません」と約束すること
    pub promise: Option<&'static str>,
    pub ok_label: &'static str,
    pub danger: bool,
}

impl Confirm {
    pub fn new(title: &'static str, message: impl Into<String>) -> Confirm {
        Confirm {
            title,
            message: message.into(),
            target: None,
            fields: Vec::new(),
            choice: None,
            live: None,
            options: Vec::new(),
            note: None,
            details: Vec::new(),
            promise: None,
            ok_label: text::OK,
            danger: false,
        }
    }
    pub fn target(mut self, t: impl Into<String>) -> Self {
        self.target = Some(t.into());
        self
    }
    pub fn field(mut self, f: Field) -> Self {
        self.fields.push(f);
        self
    }
    pub fn choice(mut self, c: Choice) -> Self {
        self.choice = Some(c);
        self
    }
    pub fn live(mut self, f: impl Fn(&App) -> AnyElement + 'static) -> Self {
        self.live = Some(Box::new(f));
        self
    }
    pub fn option(mut self, o: Opt) -> Self {
        self.options.push(o);
        self
    }
    pub fn note(mut self, n: impl Into<String>) -> Self {
        self.note = Some(n.into());
        self
    }
    pub fn details(mut self, details: Vec<(&'static str, String)>) -> Self {
        self.details = details;
        self
    }
    pub fn promise(mut self, promise: &'static str) -> Self {
        self.promise = Some(promise);
        self
    }
    pub fn ok(mut self, label: &'static str) -> Self {
        self.ok_label = label;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// ダイアログを開く。`on_ok` が false を返したら閉じない（入力の不足など）。
    pub fn open(
        self,
        window: &mut Window,
        cx: &mut App,
        on_ok: impl Fn(&mut Window, &mut App) -> bool + 'static,
    ) {
        let this = Rc::new(self);
        let on_ok = Rc::new(on_ok);
        let first = Rc::new(Cell::new(true));
        // Enter はどこを選んでいてもダイアログの「決定」になる。「キャンセル」や閉じるボタンを
        // 選んでいるときに実行しないよう、入力欄と決定のボタンの範囲を覚えておく
        let (in_body, in_ok) = (cx.focus_handle(), cx.focus_handle());
        window.open_dialog(cx, move |dialog, window, cx| {
            let this = this.clone();
            if first.replace(false)
                && let Some(f) = this.fields.first()
            {
                f.state.update(cx, |s, cx| s.focus(window, cx));
            }
            let mut body = v_flex_gap().track_focus(&in_body).gap_3();
            if !this.message.is_empty() {
                body = body.child(
                    div()
                        .text_sm()
                        .text_color(hex(Palette::TEXT))
                        .child(this.message.clone()),
                );
            }
            if let Some(t) = &this.target {
                body = body.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(hex(Palette::SUBTLE))
                        .border_1()
                        .border_color(hex(if this.danger {
                            Palette::DANGER
                        } else {
                            Palette::BORDER
                        }))
                        .font_family(MONO)
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(t.clone()),
                );
            }
            for (i, f) in this.fields.iter().enumerate() {
                let input = div().flex_1().min_w_0().child(Input::new(&f.state));
                body = body.child(
                    v_flex_gap()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(hex(Palette::TEXT_DIM))
                                .child(f.label),
                        )
                        .child(div().flex().items_center().gap_2().child(input).children(
                            f.button.clone().map(|(label, f)| {
                                action_button(("field-button", i), label, true, move |w, cx| {
                                    f(w, cx)
                                })
                            }),
                        )),
                );
            }
            if let Some(c) = &this.choice {
                let mut col = v_flex_gap().gap_1();
                for (i, label) in c.labels.iter().enumerate() {
                    let sel = c.selected.clone();
                    let on = sel.get() == i;
                    col = col.child(
                        div()
                            .id(("choice", i))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .when(on, |d| d.bg(hex(Palette::RAISED)))
                            .hover(|s| s.bg(hex(Palette::RAISED)))
                            .on_click(move |_, window, _| {
                                sel.set(i);
                                window.refresh();
                            })
                            .child(
                                div()
                                    .size(px(12.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(hex(if on {
                                        Palette::ACCENT
                                    } else {
                                        Palette::TEXT_DIM
                                    }))
                                    .when(on, |d| d.bg(hex(Palette::ACCENT))),
                            )
                            .child(div().text_sm().child(*label)),
                    );
                }
                body = body.child(col);
            }
            if let Some(live) = &this.live {
                body = body.child(
                    div()
                        .p_3()
                        .rounded_md()
                        .bg(hex(Palette::SUBTLE))
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(live(cx)),
                );
            }
            for (i, o) in this.options.iter().enumerate() {
                let v = o.value.clone();
                body = body.child(
                    Checkbox::new(("opt", i))
                        .label(o.label)
                        .checked(v.get())
                        .on_click(move |checked, window, _| {
                            v.set(*checked);
                            window.refresh();
                        }),
                );
            }
            if let Some(n) = &this.note {
                body = body.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(hex(Palette::SUBTLE))
                        .text_xs()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(n.clone()),
                );
            }
            if !this.details.is_empty() {
                body = body.child(
                    v_flex_gap()
                        .gap_3()
                        .p_3()
                        .rounded_md()
                        .bg(hex(Palette::SUBTLE))
                        .text_xs()
                        .children(this.details.iter().map(|(title, text)| {
                            div()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(*title))
                                .child(div().text_color(hex(Palette::TEXT_DIM)).child(text.clone()))
                        })),
                );
            }
            if let Some(promise) = this.promise {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .text_color(hex(Palette::ACCENT))
                                .child(Icon::new(IconName::Check).small()),
                        )
                        .child(promise),
                );
            }
            let ok = on_ok.clone();
            let ok_button =
                Button::new("ok")
                    .label(this.ok_label)
                    .on_click(move |_, window, cx| {
                        if ok(window, cx) {
                            window.close_dialog(cx);
                        }
                    });
            let ok_button = if this.danger {
                ok_button.danger()
            } else {
                ok_button.primary()
            };
            let ok2 = on_ok.clone();
            let (in_body, in_ok2) = (in_body.clone(), in_ok.clone());
            dialog
                .title(this.title)
                .w(px(480.))
                .bg(dialog_bg())
                .on_ok(move |_, window, cx| {
                    let confirms =
                        in_body.contains_focused(window, cx) || in_ok2.contains_focused(window, cx);
                    // true を返すと、何もせずに閉じる
                    !confirms || ok2(window, cx)
                })
                .child(body)
                .footer(
                    h_flex_end()
                        .child(
                            Button::new("cancel")
                                .label(text::CANCEL)
                                .ghost()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(div().track_focus(&in_ok).child(ok_button)),
                )
        });
    }
}

/// 小さなアイコン付きボタン。
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<gpui_kit::component::Icon>,
    tooltip: &'static str,
) -> Button {
    Button::new(id).icon(icon).ghost().small().tooltip(tooltip)
}
