//! 画像の差分を、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use gpui_kit::*;
use image::{ImageFormat, Rgba, RgbaImage};

use super::{Mode, Pictures, Shown, State, USED};
use crate::git::ops::DiffTarget;
use crate::picture::Unreadable;
use crate::ui::repo_view::{OpenFile, Selection};
use crate::ui::search_ui_tests::{Ui, git, new, repo};
use crate::ui::undo_ui_tests::{text_of, wait_done};

fn png(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let image = RgbaImage::from_pixel(w, h, Rgba(color));
    image.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn svg(color: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30\" height=\"20\">\n\
         <rect width=\"30\" height=\"20\" fill=\"{color}\"/>\n</svg>\n"
    )
}

/// 大きさの変わった a.png、消した gone.png、足した new.png、壊れた bad.png、色の変わった s.svg。
fn drawn() -> tempfile::TempDir {
    let dir = repo(&[new("base", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["config", "core.autocrlf", "false"]);
    let red = [200, 0, 0, 255];
    for name in ["a.png", "gone.png", "bad.png"] {
        fs::write(p.join(name), png(400, 200, red)).unwrap();
    }
    fs::write(p.join("s.svg"), svg("red")).unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "pictures"]);
    fs::write(p.join("a.png"), png(900, 300, [0, 0, 200, 128])).unwrap();
    fs::remove_file(p.join("gone.png")).unwrap();
    fs::write(p.join("new.png"), png(10, 10, red)).unwrap();
    fs::write(p.join("bad.png"), b"\x89PNG\r\n\x1a\nbroken").unwrap();
    fs::write(p.join("s.svg"), svg("blue")).unwrap();
    dir
}

async fn until(ui: &mut Ui, what: &str, mut f: impl FnMut(&Pictures) -> bool) -> Result<()> {
    let start = Instant::now();
    while !ui.tab(|t, _| t.pictures.as_ref().is_some_and(&mut f)) {
        ensure!(start.elapsed() < Duration::from_secs(60), "{what}");
        ui.sleep(20).await;
    }
    Ok(())
}

async fn open(ui: &mut Ui, target: DiffTarget, path: &str) -> Result<()> {
    let file = OpenFile {
        target,
        path: path.into(),
        old_path: None,
    };
    ui.tab(|t, cx| {
        t.selection = Some(Selection::Uncommitted);
        t.open(file, cx)
    });
    let ready = |p: &Pictures| !matches!(p.state, State::Reading);
    until(ui, "画像が出ない", ready).await
}

type Seen = [Option<Result<(u32, u32), Unreadable>>; 2];

/// 前と後の大きさか、出せない理由。
fn seen(ui: &mut Ui) -> Seen {
    ui.tab(|t, _| {
        let State::Ready(sides) = &t.pictures.as_ref().unwrap().state else {
            return [None, None];
        };
        [0, 1].map(|i| {
            let side = sides[i].as_ref()?;
            Some(match &side.shown {
                Ok(s) => Ok((s.width, s.height)),
                Err(e) => Err(*e),
            })
        })
    })
}

fn after(ui: &mut Ui) -> Rc<Shown> {
    ui.tab(|t, _| t.pictures.as_ref().unwrap().both().unwrap()[1].clone())
}

fn split(ui: &mut Ui) -> f32 {
    ui.tab(|t, _| t.pictures.as_ref().unwrap().split)
}

pub(crate) async fn pictures_show_both_sides(cx: &AsyncApp) -> Result<()> {
    let dir = drawn();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let (unstaged, untracked) = (DiffTarget::Unstaged, DiffTarget::Untracked);
    open(&mut ui, unstaged.clone(), "gone.png").await?;
    ensure!(seen(&mut ui) == [Some(Ok((400, 200))), None]);
    open(&mut ui, untracked, "new.png").await?;
    ensure!(seen(&mut ui) == [None, Some(Ok((10, 10)))]);
    open(&mut ui, unstaged.clone(), "bad.png").await?;
    let bad = Some(Err(Unreadable::Broken));
    ensure!(seen(&mut ui) == [Some(Ok((400, 200))), bad]);
    open(&mut ui, unstaged, "a.png").await?;
    ensure!(seen(&mut ui) == [Some(Ok((400, 200))), Some(Ok((900, 300)))]);
    for mode in [Mode::Fade, Mode::Side, Mode::Swipe] {
        ui.tab(|t, cx| t.set_picture_mode(mode, cx));
        ui.draw();
    }

    // 境目は、押した所と、押したまま動かした所へ動く。画像の外までは行かない
    let area = ui.tab(|t, _| t.pictures.as_ref().unwrap().area.get());
    let ratio = area.size.width / area.size.height;
    ensure!((ratio - 3.).abs() < 0.05, "縦横の比が違う: {area:?}");
    let at = |x: f32| point(area.left() + area.size.width * x, area.center().y);
    ui.click(at(0.25));
    ensure!((split(&mut ui) - 0.25).abs() < 0.01, "{}", split(&mut ui));
    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
    ui.with(|w, cx| {
        let down = MouseDownEvent {
            button,
            position: at(0.25),
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        w.dispatch_event(PlatformInput::MouseDown(down), cx);
    });
    for (to, split_at) in [(0.6, 0.6), (1.4, 1.0), (-0.3, 0.0), (0.8, 0.8)] {
        ui.draw();
        ui.with(|w, cx| {
            let to = MouseMoveEvent {
                position: at(to),
                pressed_button: Some(button),
                modifiers,
            };
            w.dispatch_event(PlatformInput::MouseMove(to), cx);
        });
        let now = split(&mut ui);
        ensure!((now - split_at).abs() < 0.01, "{to}: {now}");
    }
    ui.with(|w, cx| {
        let up = MouseUpEvent {
            button,
            position: at(0.8),
            modifiers,
            click_count: 1,
        };
        w.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
    ui.draw();
    ensure!(ui.tab(|t, _| t.resizing.is_none()), "離しても動く");

    // 見せ方は、ほかの画像を開いても変わらない。閉じたら GPU から外す
    open(&mut ui, DiffTarget::Unstaged, "a.png").await?;
    ensure!(ui.tab(|t, _| t.picture_mode == Mode::Swipe));
    ui.press("escape");
    ensure!(ui.tab(|t, _| t.pictures.is_none() && t.open_file.is_none()));
    ui.sleep(50).await;
    ensure!(USED.lock().unwrap().is_empty());
    Ok(())
}

pub(crate) async fn pictures_follow_the_file(cx: &AsyncApp) -> Result<()> {
    let dir = drawn();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    open(&mut ui, DiffTarget::Unstaged, "a.png").await?;
    // 中身が同じなら、読み直しても同じ画像のまま（ちらつかない）
    let first = after(&mut ui);
    ui.reload().await?;
    ui.sleep(500).await;
    ensure!(Rc::ptr_eq(&first, &after(&mut ui)));
    // 外で書き換わったら読み直す
    fs::write(p.join("a.png"), png(50, 60, [0, 200, 0, 255]))?;
    ui.tab(|t, cx| t.refresh_status(cx));
    until(&mut ui, "読み直さない", |p| {
        p.both().is_some_and(|b| b[1].height == 60)
    })
    .await?;
    // 続けて別の画像を開いても、前の画像が後から出ることはない
    let target = DiffTarget::Unstaged;
    for path in ["a.png", "bad.png", "a.png", "gone.png"] {
        let file = OpenFile {
            target: target.clone(),
            path: path.into(),
            old_path: None,
        };
        ui.tab(|t, cx| t.open(file, cx));
    }
    ui.sleep(1500).await;
    until(&mut ui, "出ない", |p| matches!(p.state, State::Ready(_))).await?;
    ensure!(seen(&mut ui) == [Some(Ok((400, 200))), None]);
    Ok(())
}

/// SVG は文字でも見られ、行を選んでステージできる。
pub(crate) async fn svg_can_be_read_as_text(cx: &AsyncApp) -> Result<()> {
    let dir = drawn();
    let p: &Path = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    open(&mut ui, DiffTarget::Unstaged, "s.svg").await?;
    ensure!(seen(&mut ui) == [Some(Ok((30, 20))); 2]);
    ensure!(ui.tab(|t, _| t.shows_pictures()));
    ui.tab(|t, cx| t.pictures_as_text(true, cx));
    ui.draw();
    ensure!(ui.tab(|t, _| !t.shows_pictures()));
    for _ in 0..3000 {
        if ui.tab(|t, _| t.diff.is_some()) {
            break;
        }
        ui.sleep(20).await;
    }
    ui.tab(|t, cx| {
        t.pick_line((0, 1), false, cx);
        t.pick_line((0, 2), false, cx);
    });
    ensure!(ui.tab(|t, _| t.line_picks.lines.len()) == 2);
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.stage_picked(window, cx))
    });
    wait_done(&mut ui).await?;
    ensure!(text_of(p, &["show", ":s.svg"]) == svg("blue"));
    Ok(())
}
