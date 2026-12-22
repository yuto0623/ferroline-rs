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

/// 明るいテーマを当てる。すりガラスのときは、ウィンドウ全体の土台を透明にする
/// （gpui-component は土台をテーマの背景色で不透明に塗るため）。
pub fn apply_theme(translucent: bool, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode};
    use theme::{Palette, hex};
    Theme::change(ThemeMode::Light, None, cx);
    // 主なボタン・チェックボックス・入力欄の枠を、差し色にそろえる
    Theme::update(cx, |t| {
        let accent = hex(Palette::ACCENT);
        let (hover, active) = (hex(Palette::ACCENT_HOVER), hex(Palette::ACCENT_ACTIVE));
        t.primary = accent;
        t.primary_hover = hover;
        t.primary_active = active;
        t.button_primary = accent;
        t.button_primary_hover = hover;
        t.button_primary_active = active;
        t.button_primary_foreground = hex(0xffffff);
        t.primary_foreground = hex(0xffffff);
        let danger = hex(Palette::DANGER);
        t.danger = danger;
        t.danger_hover = danger.opacity(0.9);
        t.danger_active = danger;
        t.danger_foreground = hex(0xffffff);
        t.button_danger = danger;
        t.button_danger_hover = danger.opacity(0.9);
        t.button_danger_active = danger;
        t.button_danger_foreground = hex(0xffffff);
        t.ring = accent;
        t.input = hex(Palette::INPUT_BORDER);
        t.foreground = hex(Palette::TEXT);
        t.muted_foreground = hex(Palette::TEXT_DIM);
        t.radius = px(4.);
    });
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

        // 一覧と差分を横に並べるので、画面に収まる範囲で広めに開く
        let screen = cx
            .primary_display()
            .map_or(size(px(1440.), px(900.)), |d| d.bounds().size);
        let initial = size(
            (screen.width * 0.92).clamp(px(900.), px(1600.)),
            (screen.height * 0.88).clamp(px(560.), px(1000.)),
        );
        let bounds = Bounds::centered(None, initial, cx);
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
