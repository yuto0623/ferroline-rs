//! クローンと新規作成を、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::net::TcpListener;
use std::path::Path;

use anyhow::{Result, bail, ensure};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::*;

use super::search_ui_tests::{Ui, new, repo};
use crate::git::create::CloneRequest;

fn request(url: &str, parent: &Path, name: &str) -> CloneRequest {
    CloneRequest {
        url: url.into(),
        parent: parent.into(),
        name: name.into(),
        submodules: false,
    }
}

/// 開いているタブの名前（クローンのタブも）と、見ている番号。
fn tabs(ui: &mut Ui) -> (Vec<String>, usize) {
    ui.app(|app, _, cx| {
        let tabs = app.tabs.iter().map(|t| t.read(cx).repo.name());
        let clones = app.clones.iter().map(|c| c.request.name.clone());
        (tabs.chain(clones).collect(), app.active)
    })
}

/// 動いているクローンがなくなるまで待つ。
async fn wait_clones(ui: &mut Ui) -> Result<()> {
    for _ in 0..600 {
        ui.sleep(50).await;
        if !ui.app(|app, _, _| app.clones.iter().any(|c| c.is_running())) {
            return Ok(());
        }
    }
    bail!("クローンが終わらない")
}

/// 前のテストで保存したタブを開き直さないようにする。
fn forget_tabs() {
    let config = std::env::var("FERROLINE_CONFIG_DIR").unwrap();
    std::fs::remove_file(Path::new(&config).join("state.json")).ok();
}

/// 選んでいる入力欄に打つ。
fn type_in(ui: &mut Ui, text: &str) {
    ui.with(|w, cx| {
        let Some(AnyInputState::Input(input)) = w.focused_input(cx) else {
            panic!("入力欄を選んでいない")
        };
        input.update(cx, |s, cx| s.replace_text_in_range(None, text, w, cx));
    });
    ui.draw();
}

pub(super) async fn cloning_runs_in_its_own_tab(cx: &AsyncApp) -> Result<()> {
    forget_tabs();
    let (here, from) = (repo(&[new("here", 0)]), repo(&[new("there", 0)]));
    let place = tempfile::tempdir()?;
    let mut ui = Ui::open(cx, &[&here], 1000).await?;
    let first = tabs(&mut ui).0.remove(0);

    // つながるが、何も答えないサーバー。いつまでも終わらない
    let silent = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/x.git", silent.local_addr()?);
    let slow = request(&url, place.path(), "遅い");
    ui.app(|app, w, cx| app.start_clone(slow.clone(), None, w, cx));
    ui.sleep(300).await;
    ensure!(tabs(&mut ui) == (vec![first.clone(), "遅い".into()], 1));
    ensure!(slow.target().exists());
    // リポジトリへの操作は、クローンのタブでは何もしない
    for key in ["f5", "down", "escape"] {
        ui.press(key);
    }

    // 見ている間に終わったら、そのままリポジトリのタブになる
    let url = from.path().display().to_string();
    let quick = request(&url, place.path(), "速い");
    ui.app(|app, w, cx| app.start_clone(quick.clone(), None, w, cx));
    ensure!(tabs(&mut ui).1 == 2);
    for _ in 0..600 {
        ui.sleep(50).await;
        if ui.app(|app, _, _| app.tabs.len()) == 2 {
            break;
        }
    }
    let names = vec![first.clone(), "速い".into(), "遅い".into()];
    ensure!(tabs(&mut ui) == (names, 1), "{:?}", tabs(&mut ui));
    ui.settle().await?;
    ensure!(ui.selected().as_deref() == Some("there"));

    // ほかのタブを見ている間に終わったら、見ているタブは変わらない
    let other = request(&url, place.path(), "別");
    ui.app(|app, w, cx| app.start_clone(other, None, w, cx));
    ui.press("ctrl-tab");
    ensure!(tabs(&mut ui).1 == 0);
    ui.app(|app, w, cx| app.activate(2, w, cx));
    for _ in 0..600 {
        ui.sleep(50).await;
        if ui.app(|app, _, _| app.tabs.len()) == 3 {
            break;
        }
    }
    // 前にタブが増えても、見ていたクローンのまま
    let (names, active) = tabs(&mut ui);
    ensure!(names[active] == "遅い" && active == 3, "{names:?} {active}");

    // 閉じるとやめて、途中のフォルダを片づける
    ui.press("ctrl-w");
    wait_clones(&mut ui).await?;
    ensure!(!slow.target().exists(), "途中のフォルダが残った");
    ensure!(tabs(&mut ui).0.len() == 3);
    ensure!(quick.target().exists());
    Ok(())
}

pub(super) async fn failed_clones_can_be_retried(cx: &AsyncApp) -> Result<()> {
    forget_tabs();
    let place = tempfile::tempdir()?;
    let from = repo(&[new("there", 0)]);
    let mut ui = Ui::open(cx, &[], 1000).await?;
    ensure!(ui.app(|app, w, cx| app.may_close(w, cx)));
    let later = place.path().join("あとで.git");
    let r = request(&later.display().to_string(), place.path(), "あ");
    ui.app(|app, w, cx| app.start_clone(r.clone(), None, w, cx));
    wait_clones(&mut ui).await?;
    let failed = ui.app(|app, _, _| app.clones[0].error().cloned());
    let failed = failed.expect("失敗したのにタブが消えた");
    ensure!(failed.left.is_none() && !r.target().exists());
    // 失敗したタブがあるだけなら、窓はすぐ閉じられる
    ensure!(ui.app(|app, w, cx| app.may_close(w, cx)));

    // 同じタブでやり直す
    std::process::Command::new("git")
        .args(["clone", "-q", "--bare"])
        .args([from.path(), &later])
        .status()?;
    ui.app(|app, w, cx| app.start_clone(r.clone(), Some(0), w, cx));
    ensure!(tabs(&mut ui).0.len() == 1);
    wait_clones(&mut ui).await?;
    ui.settle().await?;
    ensure!(tabs(&mut ui) == (vec!["あ".into()], 0));
    ensure!(ui.selected().as_deref() == Some("there"));
    Ok(())
}

pub(super) async fn clone_and_create_forms(cx: &AsyncApp) -> Result<()> {
    forget_tabs();
    let place = tempfile::tempdir()?;
    let from = repo(&[new("there", 0)]);
    let source = from.path().file_name().unwrap().to_str().unwrap();
    let source = source.trim_start_matches('.').to_string();
    let bare = place.path().join(format!("{source}.git"));
    std::process::Command::new("git")
        .args(["clone", "-q", "--bare"])
        .args([from.path(), &bare])
        .status()?;
    let mut ui = Ui::open(cx, &[], 1000).await?;
    ui.app(|app, w, cx| {
        app.state.clone_parent = Some(place.path().into());
        app.ask_clone(w, cx)
    });
    ui.sleep(300).await;
    // 空のままでは始まらない
    ui.press("enter");
    ensure!(ui.app(|app, _, _| app.clones.is_empty()));
    // フォルダの名前は URL から決まる
    type_in(&mut ui, &bare.display().to_string());
    ui.press("enter");
    wait_clones(&mut ui).await?;
    ui.settle().await?;
    ensure!(tabs(&mut ui).0 == [source.clone()], "{:?}", tabs(&mut ui));

    // 新しく作る。置き場所は、前に使った所が入っている
    ui.app(|app, w, cx| app.ask_init(w, cx));
    ui.sleep(300).await;
    type_in(&mut ui, &source);
    ui.sleep(600).await;
    // すでにあるリポジトリには作らない
    ui.press("enter");
    ui.sleep(300).await;
    ensure!(tabs(&mut ui).0.len() == 1);
    type_in(&mut ui, " 献立");
    ui.press("enter");
    for _ in 0..200 {
        ui.sleep(50).await;
        if tabs(&mut ui).0.len() == 2 {
            break;
        }
    }
    let made = format!("{source} 献立");
    ensure!(tabs(&mut ui) == (vec![source, made.clone()], 1));
    ui.settle().await?;
    ensure!(place.path().join(made).join(".git").is_dir());
    Ok(())
}
