//! GPUI の画面。

pub mod app;
pub mod avatars;
pub mod commit_list;
pub mod conflict_view;
pub mod details;
pub mod dialogs;
pub mod diff_view;
pub mod layout;
pub mod menus;
pub mod operations;
pub mod repo_view;
pub mod sidebar;
pub mod theme;

use std::borrow::Cow;

use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::*;

use crate::settings::Settings;
use crate::text;

/// アプリ全体で共有する設定。
pub struct SettingsGlobal(pub Settings);

impl Global for SettingsGlobal {}

// 既定のアイコン以外に使うもの（Lucide、ISC ライセンス）
icon_assets!(
    ExtraIcons,
    [
        GitBranch,
        GitBranchPlus,
        GitCommitHorizontal,
        Tag,
        Archive,
        Cloud,
        CloudDownload,
        ArrowDownToLine,
        ArrowUpFromLine,
        Monitor,
        ListTree,
        List,
        ChevronsDown,
        ChevronsUp,
        FolderOutput,
        FileDiff,
        FolderGit2,
        X,
    ]
);

/// 既定のアイコンと追加のアイコンをまとめて渡す。
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(data) = ExtraIcons.load(path)? {
            return Ok(Some(data));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut v = Assets.list(path)?;
        v.extend(ExtraIcons.list(path)?);
        v.sort();
        v.dedup();
        Ok(v)
    }
}

/// 暗いテーマを当てる。すりガラスのときは、ウィンドウ全体の土台を透明にする
/// （gpui-component は土台をテーマの背景色で不透明に塗るため）。
pub fn apply_theme(translucent: bool, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode};
    Theme::change(ThemeMode::Dark, None, cx);
    theme::set_translucent(translucent);
    if translucent {
        Theme::global_mut(cx).tokens.background = transparent_black().into();
    }
}

/// すりガラスにするときは、後ろをぼかして透かす（Windows のアクリル）。
pub fn background_appearance(translucent: bool) -> WindowBackgroundAppearance {
    if translucent {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

/// アプリを起動する。
pub fn run() {
    gpui_kit::application().with_assets(AppAssets).run(|cx| {
        gpui_kit::init(cx);
        let settings = Settings::load();
        let translucent = settings.appearance.translucent;
        apply_theme(translucent, cx);
        cx.set_global(SettingsGlobal(settings));
        avatars::AvatarStore::init(cx);
        app::bind_keys(cx);

        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        // タイトルバーはアプリ側で描く（ツールバーと一体にする）
        let base = gpui_kit::component::TitleBar::window_options();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(text::APP_TITLE.into()),
                // macOS の信号機ボタンをツールバーの高さにあわせる（ほかの OS では使われない）
                traffic_light_position: Some(app::traffic_light_position()),
                ..gpui_kit::component::TitleBar::title_bar_options()
            }),
            window_min_size: Some(size(px(900.), px(560.))),
            window_background: background_appearance(translucent),
            ..base
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| app::FerrolineApp::new(window, cx))
        })
        .expect("failed to open window");
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
