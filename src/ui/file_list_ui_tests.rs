//! 変更ファイルの一覧を、本物の画面と git で動かすテスト。
//!
//! 見えない窓を 1 つ開き、マウスとキーの入力を GPUI に直接渡す。ほかの窓やマウス、
//! クリップボードには触らない。GPUI のテスト用の機能（`test-support`）は、必要なクレートが
//! 公開されていないため使えない。

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use super::FileGroup;
use crate::git::Repo;
use crate::git::ops::DiffTarget;
use crate::settings::{FileView, Settings};
use crate::ui::auto_fetch_ui_tests::*;
use crate::ui::avatars::AvatarStore;
use crate::ui::bisect_ui_tests::*;
use crate::ui::blame_view::ui_tests::*;
use crate::ui::filter_ui_tests::*;
use crate::ui::new_repo_ui_tests::*;
use crate::ui::picture_view::ui_tests::*;
use crate::ui::places_ui_tests::*;
use crate::ui::pulls_ui_tests::*;
use crate::ui::related_ui_tests::*;
use crate::ui::repo_view::{RepoView, Selection};
use crate::ui::search_ui_tests::*;
use crate::ui::stage_ui_tests::*;
use crate::ui::tidy::ui_tests::*;
use crate::ui::toolbar_ui_tests::*;
use crate::ui::undo_ui_tests::*;
use crate::ui::{AppAssets, SettingsGlobal};

const UNSTAGED: FileGroup = FileGroup::Unstaged;

struct Ui {
    dir: tempfile::TempDir,
    window: AnyWindowHandle,
    view: Entity<RepoView>,
    cx: AsyncApp,
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn write(dir: &Path, name: &str) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, name).unwrap();
}

fn names(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("work/f{i:03}.txt")).collect()
}

/// 行の中の場所（右端から）。ボタンは 24px 四方、間は 6px、右の余白は 4px。
#[derive(Clone, Copy, PartialEq, Debug)]
enum At {
    Name,
    /// 右端のボタン（ステージ／ステージの取り消し）
    Last,
    /// その左のボタン（破棄）
    Discard,
}

impl Ui {
    /// `files` だけがある、コミットのないリポジトリを開く。
    async fn open(cx: &AsyncApp, view: FileView, files: &[String]) -> Result<Ui> {
        let dir = tempfile::tempdir()?;
        git(dir.path(), &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("core.autocrlf", "false"),
            ("user.name", "t"),
            ("user.email", "t@example.com"),
        ] {
            git(dir.path(), &["config", key, value]);
        }
        files.iter().for_each(|f| write(dir.path(), f));
        let repo = Repo::open(dir.path())?;
        let cx = cx.clone();
        let (window, view) = cx.update(|cx| {
            let mut settings = Settings::default();
            settings.files.view = view;
            cx.set_global(SettingsGlobal(settings));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Point::default(),
                    size(px(1400.), px(800.)),
                ))),
                show: false,
                focus: false,
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| RepoView::new(repo, window, cx))
            })
        })?;
        let mut ui = Ui {
            dir,
            window,
            view,
            cx,
        };
        // 見せずに開いた窓は、大きさを決め直すまで中身の大きさが入らない
        ui.with(|w, _| w.resize(size(px(1380.), px(790.))));
        ui.reload().await?;
        ui.sleep(500).await; // 右パネルが開くばねが止まるまで
        Ok(ui)
    }

    async fn sleep(&mut self, ms: u64) {
        let timer = self
            .cx
            .background_executor()
            .timer(Duration::from_millis(ms));
        timer.await;
        self.draw();
    }

    fn with<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let window = self.window;
        self.cx
            .update_window(window, |_, w, cx| f(w, cx))
            .expect("窓が閉じている")
    }

    fn view<R>(&mut self, f: impl FnOnce(&mut RepoView, &mut Context<RepoView>) -> R) -> R {
        let view = self.view.clone();
        self.with(|_, cx| view.update(cx, f))
    }

    fn draw(&mut self) {
        self.with(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    fn send(&mut self, event: PlatformInput) {
        self.with(|w, cx| {
            w.dispatch_event(event, cx);
        });
        self.draw();
    }

    /// git と読み直しが終わるまで待つ。そのあとはファイルの監視で勝手に読み直さないようにする。
    async fn settle(&mut self) -> Result<()> {
        for _ in 0..1000 {
            self.sleep(10).await;
            if self.view(|v, _| v.busy.is_none() && !v.loading) {
                self.view(|v, _| v.load_started = false);
                return Ok(());
            }
        }
        anyhow::bail!("読み込みが終わらない")
    }

    async fn reload(&mut self) -> Result<()> {
        self.view(|v, cx| v.reload(cx));
        self.settle().await
    }

    fn row(&mut self, group: FileGroup, path: &str) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let key = (group, path.to_string());
        self.view(|v, _| v.file_lists.drawn.get(&key).copied())
    }

    fn at(&mut self, group: FileGroup, path: &str, at: At) -> Result<Point<Pixels>> {
        let (row, _) = self
            .row(group, path)
            .with_context(|| format!("{path} の行がない"))?;
        let from_right = match at {
            At::Name => 90.,
            At::Last => 16.,
            At::Discard => 46.,
        };
        Ok(point(row.right() - px(from_right), row.center().y))
    }

    fn made(&mut self, group: FileGroup) -> usize {
        self.view(|v, _| v.file_lists.drawn.keys().filter(|k| k.0 == group).count())
    }

    /// 全体が見えている行を、上から順に。
    fn shown(&mut self, group: FileGroup) -> Vec<(Pixels, String)> {
        self.view(|v, _| {
            let mut rows: Vec<_> = v
                .file_lists
                .drawn
                .iter()
                .filter(|((g, _), (row, mask))| {
                    *g == group && row.top() >= mask.top() && row.bottom() <= mask.bottom()
                })
                .map(|((_, path), (row, _))| (row.top(), path.clone()))
                .collect();
            rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            rows
        })
    }

    fn wheel(&mut self, at: Point<Pixels>, dy: f32) {
        self.send(PlatformInput::Scroll(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        }));
    }

    fn move_to(&mut self, position: Point<Pixels>) {
        self.send(PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }));
    }

    fn down(&mut self, position: Point<Pixels>, button: MouseButton) {
        self.send(PlatformInput::MouseDown(MouseDownEvent {
            button,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }));
    }

    fn up(&mut self, position: Point<Pixels>, button: MouseButton) {
        self.send(PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        }));
    }

    fn click(&mut self, at: Point<Pixels>) {
        self.down(at, MouseButton::Left);
        self.up(at, MouseButton::Left);
    }

    fn press(&mut self, key: &'static str) {
        let keystroke = Keystroke::parse(key).unwrap();
        self.send(PlatformInput::KeyDown(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }));
        self.send(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
    }

    fn dialog_open(&mut self) -> bool {
        self.with(|w, cx| w.has_active_dialog(cx))
    }

    /// 確認のダイアログで「決定」を押し、git が終わるまで待つ。
    async fn accept(&mut self) -> Result<()> {
        ensure!(self.dialog_open(), "確認のダイアログが出ない");
        self.sleep(400).await;
        // 開くと「キャンセル」にフォーカスがあり、その次が「決定」
        self.press("tab");
        self.press("enter");
        self.settle().await?;
        self.sleep(400).await;
        ensure!(!self.dialog_open(), "ダイアログが閉じない");
        Ok(())
    }

    /// なくなった（破棄された）ファイル。
    fn missing(&self, files: &[String]) -> Vec<String> {
        let gone = |f: &&String| !self.dir.path().join(f).exists();
        files.iter().filter(gone).cloned().collect()
    }

    fn staged(&mut self) -> Vec<String> {
        self.view(|v, _| {
            let staged = v.status.staged.iter();
            staged.map(|e| e.change.path.clone()).collect()
        })
    }

    /// 未ステージの最後の行のボタンにフォーカスを置く。
    /// 最初の Tab はサイドバーの「リモートを追加」に、次の Tab はいちばん下の見出しのボタンに入る
    /// （2 つの見出しのボタンの ID が同じため）。
    fn focus_last_row(&mut self) {
        self.press("tab");
        self.press("tab");
        self.press("shift-tab");
    }

    /// フォーカスのある、行の中のボタン。
    fn focused(&mut self) -> Option<(String, &'static str)> {
        let view = self.view.clone();
        self.with(|w, cx| {
            let focus = &view.read(cx).file_lists.focus;
            focus
                .iter()
                .find(|(_, handle)| handle.is_focused(w))
                .map(|((_, path, button), _)| (path.clone(), *button))
        })
    }
}

async fn only_visible_rows_are_made(cx: &AsyncApp) -> Result<()> {
    for view in [FileView::List, FileView::Tree] {
        let files = names(400);
        let mut ui = Ui::open(cx, view, &files).await?;
        let first = ui.shown(UNSTAGED);
        ensure!(first[0].1 == files[0], "{first:?}");
        ensure!((10..40).contains(&first.len()), "{}", first.len());
        // 見える行のほかは、端にかかる行と、最後の行だけ
        let made = ui.made(UNSTAGED);
        ensure!(made <= first.len() + 3, "{made} / {}", first.len());

        // スクロールしても、行は続きから 28px ずつ並ぶ
        let at = ui.at(UNSTAGED, &files[3], At::Name)?;
        ui.wheel(at, -3000.);
        let shown = ui.shown(UNSTAGED);
        ensure!(shown.len() >= first.len());
        let start = files.iter().position(|f| *f == shown[0].1).unwrap();
        ensure!(start > 90, "{start}");
        for (i, (top, path)) in shown.iter().enumerate() {
            let expected = shown[0].0 + px(28. * i as f32);
            ensure!((*top - expected).abs() < px(0.1) && *path == files[start + i]);
        }

        // いちばん下まで行けば、最後の行が見える
        ui.wheel(at, -99999.);
        ensure!(ui.shown(UNSTAGED).last().map(|r| &r.1) == files.last());
        ui.wheel(at, 99999.);
        ensure!(ui.shown(UNSTAGED) == first);
    }
    Ok(())
}

async fn discard_right_after_scrolling_hits_the_shown_file(cx: &AsyncApp) -> Result<()> {
    let files = names(300);
    let mut ui = Ui::open(cx, FileView::List, &files).await?;
    let at = ui.at(UNSTAGED, &files[5], At::Discard)?;
    ui.move_to(at);
    // 押す前にスクロールしただけで、マウスは動かさない
    for rows in [-100., -37., 60.] {
        ui.wheel(at, 28. * rows);
    }
    ensure!(ui.at(UNSTAGED, &files[5 + 77], At::Discard)?.y == at.y);
    ui.click(at);
    ui.accept().await?;
    ensure!(ui.missing(&files) == [files[5 + 77].clone()]);

    // 押している間にスクロールしたら、どのファイルにも効かない
    ui.down(at, MouseButton::Left);
    ui.wheel(at, -28. * 3.);
    ui.up(at, MouseButton::Left);
    ensure!(!ui.dialog_open() && ui.missing(&files).len() == 1);
    Ok(())
}

async fn reload_during_a_press_never_hits_another_file(cx: &AsyncApp) -> Result<()> {
    let files = names(100);
    let mut ui = Ui::open(cx, FileView::List, &files).await?;
    for (added, button) in [("a1.txt", At::Discard), ("a2.txt", At::Last)] {
        let at = ui.at(UNSTAGED, &files[5], button)?;
        ui.move_to(at);
        ui.down(at, MouseButton::Left);
        // 押している間に、前に 1 件増えて行がずれる
        write(ui.dir.path(), added);
        ui.reload().await?;
        ensure!(ui.at(UNSTAGED, &files[4], button)?.y == at.y);
        ui.up(at, MouseButton::Left);
        ui.settle().await?;
        ensure!(!ui.dialog_open() && ui.staged().is_empty(), "{button:?}");
    }
    ensure!(ui.missing(&files).is_empty());

    // 読み直した直後に押すと、いま見えているファイルに効く
    let at = ui.at(UNSTAGED, &files[8], At::Discard)?;
    ui.move_to(at);
    std::fs::remove_file(ui.dir.path().join("a1.txt"))?;
    ui.reload().await?;
    ui.click(at);
    ui.accept().await?;
    ensure!(ui.missing(&files) == [files[9].clone()]);
    Ok(())
}

async fn focus_stays_on_its_file_and_never_moves_to_another(cx: &AsyncApp) -> Result<()> {
    let files = names(120);
    let mut ui = Ui::open(cx, FileView::List, &files).await?;
    ui.focus_last_row();
    // 見えている範囲の先まで、Tab は 1 つも飛ばさない
    for f in files[60..].iter().rev() {
        for button in ["stage", "discard"] {
            let now = ui.focused();
            ensure!(now == Some((f.clone(), button)), "{f}: {now:?}");
            ui.press("shift-tab");
        }
    }
    ui.press("tab");
    ui.press("tab");
    let expected = Some((files[60].clone(), "stage"));
    ensure!(ui.focused() == expected);

    // 見えない所にあっても、読み直しても、フォーカスは同じファイルに残る
    write(ui.dir.path(), "a.txt");
    ui.reload().await?;
    ensure!(!ui.shown(UNSTAGED).iter().any(|r| r.1 == files[60]));
    ensure!(ui.focused() == expected);

    // Enter でそのファイルをステージすると行が消える。続けて Enter を押しても何も起きない
    for _ in 0..2 {
        ui.press("enter");
        ui.settle().await?;
        ensure!(ui.staged() == [files[60].clone()], "{:?}", ui.staged());
        ensure!(ui.focused().is_none());
    }
    // Tab を押すと、消えた場所の次のファイルへ進む
    ui.press("tab");
    ensure!(ui.focused() == Some((files[61].clone(), "discard")));
    Ok(())
}

async fn right_click_menu_survives_a_reload(cx: &AsyncApp) -> Result<()> {
    let files = names(100);
    let mut ui = Ui::open(cx, FileView::Tree, &files).await?;
    let at = ui.at(UNSTAGED, &files[5], At::Name)?;
    ui.move_to(at);
    let view = ui.view.clone();
    ui.with(|w, cx| view.read(cx).focus.clone().focus(w, cx));
    let target = ui.with(|w, cx| {
        let down = MouseDownEvent {
            button: MouseButton::Right,
            position: at,
            ..Default::default()
        };
        w.dispatch_event(PlatformInput::MouseDown(down), cx);
        view.read(cx).file_lists.menu_target.clone()
    });
    ensure!(target.as_ref() == Some(&files[5]), "{target:?}");
    ui.up(at, MouseButton::Right);
    let menu = ui.with(|w, cx| w.focused(cx)).context("メニューがない")?;
    // 開いている間に行がずれても、メニューは出たまま（Esc が届いて閉じる）
    write(ui.dir.path(), "a/a.txt");
    ui.reload().await?;
    ensure!(ui.with(|w, _| menu.is_focused(w)));
    ui.press("escape");
    ensure!(!ui.with(|w, _| menu.is_focused(w)));

    // フォルダの行にはメニューがない
    let first = ui.at(UNSTAGED, &files[0], At::Name)?;
    let folder = first - point(px(0.), px(25.));
    ui.down(folder, MouseButton::Right);
    ui.up(folder, MouseButton::Right);
    ensure!(ui.view(|v, _| v.file_lists.menu_target.is_none()));

    // Shift+F10 は、フォーカスのあるボタンの行のメニューを開く
    ui.focus_last_row();
    let button = ui.with(|w, cx| w.focused(cx)).context("フォーカス")?;
    ui.press("shift-f10");
    ensure!(!ui.with(|w, _| button.is_focused(w)), "メニューが開かない");
    ui.press("escape");
    ensure!(ui.with(|w, _| button.is_focused(w)), "フォーカスが戻らない");
    Ok(())
}

async fn scroll_position_survives_a_reload(cx: &AsyncApp) -> Result<()> {
    let files = names(200);
    let mut ui = Ui::open(cx, FileView::List, &files).await?;
    let at = ui.at(UNSTAGED, &files[3], At::Name)?;
    ui.wheel(at, -28. * 50.);
    let before = ui.shown(UNSTAGED);
    ui.reload().await?;
    ensure!(ui.shown(UNSTAGED) == before);
    // 下の方の 1 件が消えても、見えている行は動かない
    std::fs::remove_file(ui.dir.path().join(&files[199]))?;
    ui.reload().await?;
    ensure!(ui.shown(UNSTAGED) == before);
    Ok(())
}

async fn rows_open_files_and_folders_fold(cx: &AsyncApp) -> Result<()> {
    let files = names(100);
    let mut ui = Ui::open(cx, FileView::Tree, &files).await?;
    let first = ui.shown(UNSTAGED);
    // フォルダの行は、1 件目のすぐ上
    let folder = ui.at(UNSTAGED, &files[0], At::Name)? - point(px(0.), px(25.));
    ui.click(folder);
    ensure!(ui.made(UNSTAGED) == 0);
    ui.click(folder);
    ensure!(ui.shown(UNSTAGED) == first);

    let at = ui.at(UNSTAGED, &files[2], At::Name)?;
    ui.click(at);
    let open = ui.view(|v, _| v.open_file.clone()).context("開かない")?;
    ensure!((open.target, open.path) == (DiffTarget::Untracked, files[2].clone()));
    Ok(())
}

async fn staged_and_commit_lists_are_short_too(cx: &AsyncApp) -> Result<()> {
    let files = names(300);
    let mut ui = Ui::open(cx, FileView::List, &files).await?;
    git(ui.dir.path(), &["add", "-A"]);
    ui.reload().await?;
    let made = ui.made(FileGroup::Staged);
    ensure!((10..40).contains(&made), "{made}");
    let at = ui.at(FileGroup::Staged, &files[4], At::Last)?;
    ui.move_to(at);
    ui.wheel(at, -28. * 200.);
    ui.click(at);
    ui.settle().await?;
    let staged = ui.staged();
    ensure!(staged.len() == 299 && !staged.contains(&files[204]));

    git(ui.dir.path(), &["add", "-A"]);
    git(ui.dir.path(), &["commit", "-q", "-m", "x"]);
    ui.reload().await?;
    ui.view(|v, cx| v.select_row(0, cx));
    ensure!(ui.view(|v, _| matches!(v.selection, Some(Selection::Commit(_)))));
    for _ in 0..500 {
        ui.sleep(10).await;
        if ui.made(FileGroup::Commit) > 0 {
            break;
        }
    }
    let made = ui.made(FileGroup::Commit);
    ensure!((10..40).contains(&made), "{made}");
    let at = ui.at(FileGroup::Commit, &files[4], At::Name)?;
    ui.move_to(at);
    ui.wheel(at, -28. * 100.);
    ui.click(at);
    let open = ui.view(|v, _| v.open_file.clone()).context("開かない")?;
    ensure!(open.path == files[104], "{}", open.path);
    Ok(())
}

async fn conflict_buttons_hit_their_file(cx: &AsyncApp) -> Result<()> {
    let files = names(60);
    let mut ui = Ui::open(cx, FileView::List, &files).await?;
    let dir = ui.dir.path().to_path_buf();
    let all = |body: &str| {
        files
            .iter()
            .for_each(|f| std::fs::write(dir.join(f), body).unwrap())
    };
    let commit = || {
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "x"]);
    };
    all("base\n");
    commit();
    git(&dir, &["checkout", "-q", "-b", "theirs"]);
    all("theirs\n");
    commit();
    git(&dir, &["checkout", "-q", "main"]);
    all("ours\n");
    commit();
    let merge = Command::new("git")
        .current_dir(&dir)
        .args(["merge", "-q", "theirs"])
        .output()?;
    ensure!(!merge.status.success(), "コンフリクトしない");
    ui.view(|v, cx| {
        v.selection = Some(Selection::Uncommitted);
        cx.notify();
    });
    ui.reload().await?;
    let made = ui.made(FileGroup::Conflict);
    ensure!((10..40).contains(&made), "{made}");
    // 右から 2 番目のボタンは「相手の版を使う」
    let at = ui.at(FileGroup::Conflict, &files[4], At::Discard)?;
    ui.move_to(at);
    ui.wheel(at, -28. * 20.);
    ui.click(at);
    ui.accept().await?;
    for (i, f) in files.iter().enumerate() {
        let body = std::fs::read_to_string(dir.join(f))?;
        ensure!((body == "theirs\n") == (i == 24), "{f}: {body}");
    }
    Ok(())
}

/// 速さを測る。`PERF=1` のときだけ動かし、数を出す。
async fn file_list_speed(cx: &AsyncApp) -> Result<()> {
    if std::env::var_os("PERF").is_none() {
        return Ok(());
    }
    let files = names(5000);
    let mut ui = Ui::open(cx, FileView::List, &files).await?;
    let at = ui.at(UNSTAGED, &files[3], At::Name)?;
    let mut times: Vec<f64> = (0..100)
        .map(|_| {
            let t = std::time::Instant::now();
            ui.wheel(at, -300.);
            t.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!(
        "変更ファイル 5,000 件を流して描く: 中央 {:.2} ms / 最大 {:.2} ms",
        times[50], times[99]
    );
    Ok(())
}

/// GPUI のアプリは 1 つのプロセスで 1 つなので、まとめて 1 つのテストにする。
// `gpui_kit::*` の `test` マクロではなく、標準のもの
#[core::prelude::v1::test]
fn views_in_a_real_window() {
    // 検索のテストはアプリ全体を開くので、使っている人の設定とタブに触らないようにする
    let config = tempfile::tempdir().unwrap();
    // SAFETY: Windows では、ほかのスレッドが環境変数を読んでいても安全に変えられる
    unsafe { std::env::set_var("FERROLINE_CONFIG_DIR", config.path()) };
    let failed = Arc::new(Mutex::new(vec!["最後まで動かなかった".to_string()]));
    let out = failed.clone();
    gpui_kit::application().with_assets(AppAssets).run(|cx| {
        gpui_kit::init(cx);
        cx.set_global(SettingsGlobal(Settings::default()));
        AvatarStore::init(cx);
        cx.spawn(async move |cx| {
            let mut errors = Vec::new();
            macro_rules! run {
                ($($name:ident),* $(,)?) => {$(
                    if std::env::var("ONLY").is_ok_and(|o| !stringify!($name).contains(&o)) {
                    } else if let Err(e) = $name(cx).await {
                        errors.push(format!("{}: {e:#}", stringify!($name)));
                    }
                )*};
            }
            run!(
                only_visible_rows_are_made,
                discard_right_after_scrolling_hits_the_shown_file,
                reload_during_a_press_never_hits_another_file,
                focus_stays_on_its_file_and_never_moves_to_another,
                right_click_menu_survives_a_reload,
                scroll_position_survives_a_reload,
                rows_open_files_and_folders_fold,
                staged_and_commit_lists_are_short_too,
                conflict_buttons_hit_their_file,
                file_list_speed,
                search_keys_move_between_hits,
                search_ignores_keys_while_composing,
                search_survives_reloads,
                search_is_kept_per_tab,
                band_bars_lead_to_their_commits,
                search_never_loads_the_whole_history,
                search_field_opens_and_closes,
                search_speed,
                diff_speed,
                hiding_branches_changes_only_the_list,
                hiding_the_current_branch_keeps_the_app_usable,
                filter_follows_vanished_and_renamed_branches,
                search_skips_hidden_branches,
                filter_is_remembered_per_repository,
                related_branches_only,
                related_view_works_with_the_rest,
                related_view_is_remembered,
                detached_head_keeps_the_view,
                active_branches_only,
                auto_fetch_marks_other_tabs,
                auto_fetch_waits_for_other_work,
                cloning_runs_in_its_own_tab,
                failed_clones_can_be_retried,
                clone_and_create_forms,
                undo_takes_a_commit_back,
                undo_stops_before_losing_changes,
                tidying_rearranges_and_can_be_undone,
                stopped_tidy_offers_a_way_out,
                tidying_guards_published_and_moved,
                filter_stays_through_undo_and_tidy,
                picked_lines_are_staged,
                picks_never_hit_other_lines,
                picked_lines_come_back_with_undo,
                blame_leads_to_commits,
                blame_reaches_hidden_and_unread_commits,
                blame_follows_the_file,
                blame_can_be_stopped,
                pictures_show_both_sides,
                pictures_follow_the_file,
                svg_can_be_read_as_text,
                bisect_finds_and_returns,
                bisect_guards_unfinished_work,
                worktrees_open_beside_and_go_away,
                waiting_can_be_stopped,
                submodules_are_put_back_after_asking,
                pulls_are_silent_until_turned_on,
                pulls_show_and_open,
                pulls_say_what_is_wrong,
                toolbar_buttons_never_move,
                toolbar_buttons_work,
                search_hides_buttons_only_when_it_needs_room,
                panels_open_and_close_at_one_place,
                ctrl_b_opens_and_closes_the_sidebar,
                holding_ctrl_b_moves_the_sidebar_once,
            );
            *out.lock().unwrap() = errors;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    let failed = failed.lock().unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
