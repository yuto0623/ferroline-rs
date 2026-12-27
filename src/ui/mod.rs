//! GPUI の画面。

pub mod app;
mod auto_fetch;
#[cfg(all(test, windows))]
mod auto_fetch_ui_tests;
pub mod avatars;
mod band;
mod bisect;
#[cfg(all(test, windows))]
mod bisect_ui_tests;
mod blame_view;
pub mod commit_list;
pub mod conflict_view;
pub mod details;
pub mod dialogs;
pub mod diff_view;
mod file_list;
#[cfg(all(test, windows))]
mod filter_ui_tests;
pub mod layout;
mod menu_bar;
pub mod menus;
mod new_repo;
#[cfg(all(test, windows))]
mod new_repo_ui_tests;
pub mod operations;
mod picture_view;
mod places;
#[cfg(all(test, windows))]
mod places_ui_tests;
mod platform;
mod pull_all;
mod pulls;
#[cfg(all(test, windows))]
mod pulls_ui_tests;
mod related;
#[cfg(all(test, windows))]
mod related_ui_tests;
mod remotes;
pub mod repo_view;
mod search_bar;
#[cfg(all(test, windows))]
mod search_ui_tests;
mod settings_view;
pub mod sidebar;
#[cfg(all(test, windows))]
mod stage_ui_tests;
pub mod theme;
mod tidy;
mod toolbar;
#[cfg(all(test, windows))]
mod toolbar_ui_tests;
mod undo;
#[cfg(all(test, windows))]
mod undo_ui_tests;

use std::borrow::Cow;

use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::*;

use crate::settings::{AppearanceSettings, Settings, ThemeSetting};
use crate::text;

/// アプリ全体で共有する設定。
pub struct SettingsGlobal(pub Settings);

impl Global for SettingsGlobal {}

/// 設定を保存する。保存できなかったときと、読めなかった元のファイルを別の名前で残したときは知らせる。
pub fn save_settings(cx: &mut App) {
    let result = cx.global::<SettingsGlobal>().0.save();
    if matches!(result, Ok(None)) {
        return;
    }
    // 描画や操作の途中で呼ばれるので、終わってから出す
    cx.defer(move |cx| {
        let Some(window) = cx.windows().into_iter().next() else {
            return;
        };
        window
            .update(cx, |_, window, cx| match result {
                Ok(None) => {}
                Ok(Some(kept)) => dialogs::notify_settings_kept(window, cx, &kept),
                Err(e) => {
                    let message = text::settings_not_saved(&e.to_string());
                    dialogs::notify_error(window, cx, &message)
                }
            })
            .ok();
    });
}

/// 見た目の設定を画面に当てる。
pub fn apply_appearance(window: &mut Window, cx: &mut App) {
    let appearance = cx.global::<SettingsGlobal>().0.appearance.clone();
    follow_os_appearance(&appearance, cx);
    apply_theme(&appearance, cx);
    window.set_background_appearance(background_appearance(appearance.translucent));
}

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
        Pencil,
        ListTree,
        List,
        ChevronsDown,
        ChevronsUp,
        FolderOutput,
        FileDiff,
        FolderGit2,
        FolderPlus,
        GitMerge,
        Lock,
        Funnel,
        GripVertical,
        CornerDownLeft,
        Layers,
        X,
        User,
        ArrowLeft,
        ChevronsLeftRight,
        Image,
        FileText,
        Bug,
        CirclePlay,
        SkipForward,
        FolderTree,
        Boxes,
        Package,
        GitPullRequest,
        Clock,
        Download,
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

/// 設定に合う明るさのテーマを当てる。すりガラスのときは、ウィンドウ全体の土台を透明にする
/// （gpui-component は土台をテーマの背景色で不透明に塗るため）。
pub fn apply_theme(appearance: &AppearanceSettings, cx: &mut App) {
    let translucent = appearance.translucent;
    let dark = wants_dark(appearance.theme, os_appearance(cx));
    theme::set_dark(dark);
    use gpui_kit::component::{Theme, ThemeMode};
    use theme::{Palette, hex, hexa};
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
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
        t.button_primary_foreground = hex(Palette::ON_ACCENT);
        t.primary_foreground = hex(Palette::ON_ACCENT);
        let danger = hex(Palette::DANGER);
        t.danger = danger;
        t.danger_hover = danger.opacity(0.9);
        t.danger_active = danger;
        t.danger_foreground = hex(Palette::ON_DANGER);
        t.button_danger = danger;
        t.button_danger_hover = danger.opacity(0.9);
        t.button_danger_active = danger;
        t.button_danger_foreground = hex(Palette::ON_DANGER);
        t.ring = accent;
        t.input = hex(Palette::INPUT_BORDER);
        t.foreground = hex(Palette::TEXT);
        t.muted_foreground = hex(Palette::TEXT_DIM);
        t.radius = px(platform::STYLE.control_radius);
        if dark {
            // 部品の暗い配色はほぼ黒なので、メニュー・ツールチップ・ボタンなどを Ferroline の面の色にする
            t.background = hex(Palette::BG);
            // 浮かぶ面の枠。後ろのカードと見分けられるよう、カードの枠より明るくする
            t.border = hex(Palette::FLOAT_BORDER);
            t.popover = hex(Palette::PANEL);
            t.popover_foreground = hex(Palette::TEXT);
            t.accent = hex(Palette::TOGGLE_ON);
            t.accent_foreground = hex(Palette::TEXT);
            t.muted = hex(Palette::SUBTLE);
            t.secondary = hex(Palette::SUBTLE);
            t.secondary_hover = hex(Palette::TOGGLE_ON);
            t.secondary_active = hex(Palette::TOGGLE_ON);
            t.secondary_foreground = hex(Palette::TEXT);
            t.caret = hex(Palette::TEXT);
            t.selection = hexa(Palette::ACCENT, 0.35);
        }
    });
    theme::set_translucent(translucent);
    if translucent {
        Theme::global_mut(cx).tokens.background = transparent_black().into();
    }
}

fn wants_dark(setting: ThemeSetting, os: WindowAppearance) -> bool {
    match setting {
        ThemeSetting::Light => false,
        ThemeSetting::Dark => true,
        ThemeSetting::System => {
            matches!(os, WindowAppearance::Dark | WindowAppearance::VibrantDark)
        }
    }
}

/// OS の明るさ。デバッグビルドでは `FERROLINE_DEBUG_OS_THEME`（`light` / `dark`）で置き換えられる。
fn os_appearance(cx: &App) -> WindowAppearance {
    if cfg!(debug_assertions) {
        match std::env::var("FERROLINE_DEBUG_OS_THEME").as_deref() {
            Ok("light") => return WindowAppearance::Light,
            Ok("dark") => return WindowAppearance::Dark,
            _ => {}
        }
    }
    cx.window_appearance()
}

/// macOS では、OS が描く窓の枠もアプリの明るさに合わせる（ほかの OS では何もしない）。
/// 「OS に合わせる」では上書きを外し、OS の設定が変わったことを受け取れるようにする。
pub fn follow_os_appearance(appearance: &AppearanceSettings, cx: &App) {
    cx.set_window_appearance(match appearance.theme {
        ThemeSetting::System => None,
        ThemeSetting::Light => Some(WindowAppearance::Light),
        ThemeSetting::Dark => Some(WindowAppearance::Dark),
    });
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
        let (settings, unreadable) = Settings::load();
        let translucent = settings.appearance.translucent;
        follow_os_appearance(&settings.appearance, cx);
        apply_theme(&settings.appearance, cx);
        cx.set_global(SettingsGlobal(settings));
        avatars::AvatarStore::init(cx);
        app::bind_keys(cx);
        if cfg!(target_os = "macos") {
            menu_bar::install(cx);
        }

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
            if let Some(u) = unreadable {
                // 通知はウィンドウの土台ができてから出す
                window.defer(cx, move |window, cx| {
                    dialogs::notify_unreadable_settings(window, cx, &u)
                });
            }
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

#[cfg(test)]
mod tests {
    use super::{ThemeSetting, WindowAppearance, wants_dark};

    #[test]
    fn theme_setting_decides_brightness() {
        use WindowAppearance::{Dark, Light, VibrantDark};
        assert!(wants_dark(ThemeSetting::System, Dark));
        assert!(wants_dark(ThemeSetting::System, VibrantDark));
        assert!(!wants_dark(ThemeSetting::System, Light));
        assert!(wants_dark(ThemeSetting::Dark, Light));
        assert!(!wants_dark(ThemeSetting::Light, Dark));
    }
}
