//! GPUI の画面。

pub mod commit_list;
pub mod details;
pub mod dialogs;
pub mod diff_view;
pub mod layout;
pub mod menus;
pub mod operations;
pub mod repo_view;
pub mod sidebar;
pub mod theme;

use gpui_kit::*;

use crate::settings::Settings;

/// アプリ全体で共有する設定。
pub struct SettingsGlobal(pub Settings);

impl Global for SettingsGlobal {}
