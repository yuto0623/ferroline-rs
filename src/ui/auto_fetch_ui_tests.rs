//! 自動フェッチを、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::path::Path;

use anyhow::{Result, bail, ensure};
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use crate::ui::SettingsGlobal;

/// 置き場と、それを origin にした手元のリポジトリ。
fn pair() -> (tempfile::TempDir, tempfile::TempDir) {
    let there = repo(&[new("base", 0)]);
    let here = repo(&[]);
    let url = there.path().to_str().unwrap();
    git(here.path(), &["remote", "add", "origin", url]);
    git(here.path(), &["fetch", "-q"]);
    git(here.path(), &["switch", "-q", "main"]);
    (there, here)
}

fn push_new(there: &Path) {
    git(there, &["reset", "-q", "--hard"]);
    git(there, &["commit", "-q", "--allow-empty", "-m", "new"]);
}

fn set_interval(ui: &mut Ui, minutes: u32) {
    ui.with(|_, cx| {
        cx.global_mut::<SettingsGlobal>()
            .0
            .remote
            .auto_fetch_minutes = minutes
    });
}

/// `i` 番目のタブで origin を確かめ終わるまで待つ。
async fn wait_checked(ui: &mut Ui, i: usize) -> Result<()> {
    for _ in 0..400 {
        ui.sleep(50).await;
        let done = ui.app(|app, _, cx| {
            let t = app.tabs[i].read(cx);
            t.auto_fetch.result("origin").is_some()
        });
        if done {
            return Ok(());
        }
    }
    bail!("{i} 番目のタブで確かめない")
}

pub(super) async fn auto_fetch_marks_other_tabs(cx: &AsyncApp) -> Result<()> {
    let ((there_a, a), (there_b, b)) = (pair(), pair());
    let mut ui = Ui::open(cx, &[&a, &b], 1000).await?;
    push_new(there_a.path());
    push_new(there_b.path());
    // 初めの設定では、何もしない
    ui.sleep(1200).await;
    let checked = ui.app(|app, _, cx| {
        let mut tabs = app.tabs.iter().map(|t| t.read(cx));
        tabs.any(|t| t.auto_fetch.result("origin").is_some() || t.auto_fetch.next().is_some())
    });
    ensure!(!checked, "オフなのに確かめた");

    ui.app(|app, _, cx| {
        for t in app.tabs.clone() {
            t.update(cx, |t, _| t.load_started = true);
        }
    });
    set_interval(&mut ui, 5);
    wait_checked(&mut ui, 0).await?;
    wait_checked(&mut ui, 1).await?;
    // 届いた変更は、見張りが読み直して数に出る
    for _ in 0..200 {
        ui.sleep(50).await;
        if ui.tab(|t, _| t.ahead_behind()) == (0, 1) {
            break;
        }
    }
    ensure!(ui.tab(|t, _| t.ahead_behind()) == (0, 1), "数が変わらない");
    let head = ui.tab(|t, _| t.refs.head_branch.clone());
    ensure!(head.as_deref() == Some("main"));
    ensure!(ui.app(|app, _, cx| app.tabs[0].read(cx).unseen), "印がない");
    // 開いたら消え、見ていたほうにも残らない
    ui.press("ctrl-tab");
    let unseen = ui.app(|app, _, cx| app.tabs.iter().any(|t| t.read(cx).unseen));
    ensure!(!unseen, "開いたのに印が残った");
    set_interval(&mut ui, 0);
    Ok(())
}

pub(super) async fn auto_fetch_waits_for_other_work(cx: &AsyncApp) -> Result<()> {
    let (there, here) = pair();
    let mut ui = Ui::open(cx, &[&here], 1000).await?;
    push_new(there.path());
    ui.tab(|t, _| t.busy = Some("操作中".into()));
    set_interval(&mut ui, 5);
    ui.sleep(1200).await;
    ensure!(ui.tab(|t, _| t.auto_fetch.result("origin").is_none()));
    // マージなどの途中
    ui.tab(|t, _| {
        t.busy = None;
        t.in_progress = Some(crate::git::ops::InProgress::Merge);
    });
    ui.sleep(1200).await;
    ensure!(ui.tab(|t, _| t.auto_fetch.result("origin").is_none()));
    ui.tab(|t, _| t.in_progress = None);
    wait_checked(&mut ui, 0).await?;

    // 失敗しても、通知は出さず、最後にできた時刻も残す
    let gone = there.path().join("ない").display().to_string();
    git(here.path(), &["remote", "set-url", "origin", &gone]);
    ui.tab(|t, _| t.auto_fetch.schedule(0, Some(300), false));
    for _ in 0..400 {
        ui.sleep(50).await;
        if ui.tab(|t, _| t.auto_fetch.result("origin").unwrap().failed.is_some()) {
            break;
        }
    }
    let r = ui.tab(|t, _| t.auto_fetch.result("origin").cloned().unwrap());
    ensure!(r.at.is_some() && r.failed.is_some(), "{r:?}");
    set_interval(&mut ui, 0);
    Ok(())
}
