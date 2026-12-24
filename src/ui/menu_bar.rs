//! Mac の画面上端のメニューバー。Windows では使わない（操作はツールバーと右クリックで行う）。
//!
//! 項目の横のキーは、`app::bind_keys` の割り当てから GPUI が出す。

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;

use super::app::{
    About, CloneRepository, CloseTab, CreateBranch, CreateRepository, FetchRemote, FocusSearch,
    MoveTabLeft, MoveTabRight, NextTab, OpenRepository, OpenSettings, PrevTab, PullAllBranches,
    PullRemote, PushRemote, Reload, StashChanges, ToggleDetail, ToggleSidebar,
};
use crate::text;

gpui_kit::actions!(
    ferroline_menu,
    [
        Quit,
        HideApp,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        ToggleFullScreen
    ]
);

/// メニューバーを出し、アプリ全体の操作（終了・隠す・しまうなど）を受け付ける。
/// キーの表示を割り当てから作るので、`app::bind_keys` のあとに呼ぶ。
pub fn install(cx: &mut App) {
    cx.bind_keys(key_bindings());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| with_window(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_window(cx, |w| w.zoom_window()));
    cx.on_action(|_: &ToggleFullScreen, cx| with_window(cx, |w| w.toggle_fullscreen()));
    cx.set_menus(menus());
}

/// 操作の処理中はウィンドウが使用中のことがあるので、処理が終わってから動かす。
fn with_window(cx: &mut App, f: impl FnOnce(&mut Window) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            window.update(cx, |_, window, _| f(window)).ok();
        }
    });
}

fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]
}

fn menus() -> Vec<Menu> {
    let sep = MenuItem::separator;
    vec![
        // 先頭のメニューの名前は、OS がアプリの名前に置き換える
        Menu::new(text::MENU_APP).items([
            MenuItem::action(text::MENU_ABOUT, About),
            sep(),
            MenuItem::action(text::MENU_SETTINGS, OpenSettings),
            sep(),
            MenuItem::os_submenu(text::MENU_SERVICES, SystemMenuType::Services),
            sep(),
            MenuItem::action(text::MENU_HIDE, HideApp),
            MenuItem::action(text::MENU_HIDE_OTHERS, HideOthers),
            MenuItem::action(text::MENU_SHOW_ALL, ShowAll),
            sep(),
            MenuItem::action(text::MENU_QUIT, Quit),
        ]),
        Menu::new(text::MENU_FILE).items([
            MenuItem::action(text::MENU_OPEN, OpenRepository),
            MenuItem::action(text::CLONE_DOTS, CloneRepository),
            MenuItem::action(text::CREATE_DOTS, CreateRepository),
            sep(),
            MenuItem::action(text::CLOSE_TAB, CloseTab),
        ]),
        Menu::new(text::MENU_EDIT).items([
            MenuItem::os_action(text::MENU_UNDO, Undo, OsAction::Undo),
            MenuItem::os_action(text::MENU_REDO, Redo, OsAction::Redo),
            sep(),
            MenuItem::os_action(text::MENU_CUT, Cut, OsAction::Cut),
            MenuItem::os_action(text::MENU_COPY, Copy, OsAction::Copy),
            MenuItem::os_action(text::MENU_PASTE, Paste, OsAction::Paste),
            MenuItem::os_action(text::MENU_SELECT_ALL, SelectAll, OsAction::SelectAll),
            sep(),
            MenuItem::action(text::MENU_FIND, FocusSearch),
        ]),
        Menu::new(text::MENU_VIEW).items([
            MenuItem::action(text::RELOAD, Reload),
            sep(),
            MenuItem::action(text::TOGGLE_SIDEBAR, ToggleSidebar),
            MenuItem::action(text::TOGGLE_DETAIL, ToggleDetail),
            sep(),
            MenuItem::action(text::MENU_FULL_SCREEN, ToggleFullScreen),
        ]),
        Menu::new(text::MENU_REPOSITORY).items([
            MenuItem::action(text::FETCH, FetchRemote),
            MenuItem::action(text::PULL, PullRemote),
            MenuItem::action(text::PULL_ALL, PullAllBranches),
            MenuItem::action(text::PUSH, PushRemote),
            sep(),
            MenuItem::action(text::NEW_BRANCH, CreateBranch),
            MenuItem::action(text::STASH, StashChanges),
        ]),
        Menu::new(text::MENU_WINDOW).items([
            MenuItem::action(text::MENU_MINIMIZE, Minimize),
            MenuItem::action(text::MENU_ZOOM, Zoom),
            sep(),
            MenuItem::action(text::MENU_NEXT_TAB, NextTab),
            MenuItem::action(text::MENU_PREV_TAB, PrevTab),
            MenuItem::action(text::MOVE_TAB_LEFT, MoveTabLeft),
            MenuItem::action(text::MOVE_TAB_RIGHT, MoveTabRight),
        ]),
    ]
}

#[cfg(test)]
mod tests {
    use gpui_kit::{MenuItem, OsAction};

    #[test]
    fn menu_bar_has_standard_items() {
        let menus = super::menus();
        let names: Vec<_> = menus.iter().map(|m| m.name.to_string()).collect();
        assert_eq!(
            names,
            [
                "Ferroline",
                "ファイル",
                "編集",
                "表示",
                "リポジトリ",
                "ウインドウ"
            ]
        );
        // 終了はアプリのメニューの最後に置く
        assert!(matches!(
            menus[0].items.last(),
            Some(MenuItem::Action { action, .. }) if action.partial_eq(&super::Quit)
        ));
        let edit = |want: OsAction| {
            menus[2]
                .items
                .iter()
                .any(|i| matches!(i, MenuItem::Action { os_action: Some(a), .. } if *a == want))
        };
        assert!(edit(OsAction::Copy) && edit(OsAction::Paste) && edit(OsAction::SelectAll));
        // 割り当てたキーの書き方が正しいこと（誤りがあれば KeyBinding::new が止まる）
        assert!(!super::key_bindings().is_empty());
    }
}
