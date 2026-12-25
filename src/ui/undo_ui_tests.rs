//! 「元に戻す」を、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::path::Path;

use anyhow::{Result, bail, ensure};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use crate::git::ops::MergeOptions;
use crate::git::undo::Kind;
use crate::ui::repo_view::Selection;

pub(super) fn text_of(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// 確認が出るまで待つ。
pub(super) async fn wait_dialog(ui: &mut Ui) -> Result<()> {
    for _ in 0..600 {
        ui.sleep(20).await;
        if ui.with(|w, cx| w.has_active_dialog(cx)) {
            return Ok(());
        }
    }
    let log = ui.tab(|t, _| format!("{:?} {:?}", t.busy, t.undo_log.records));
    bail!("確認が出ない: {log}")
}

/// 操作と、そのあとの読み直しが終わるまで待つ。
pub(super) async fn wait_done(ui: &mut Ui) -> Result<()> {
    for _ in 0..1500 {
        ui.sleep(20).await;
        if ui.tab(|t, _| t.busy.is_none() && !t.loading) {
            return ui.reload().await;
        }
    }
    bail!("操作が終わらない")
}

/// 「キャンセル」の次の「決定」を、キーで押す。
pub(super) async fn agree(ui: &mut Ui) -> Result<()> {
    ui.sleep(100).await;
    ui.press("tab");
    ui.press("enter");
    ui.sleep(50).await;
    ensure!(!ui.with(|w, cx| w.has_active_dialog(cx)), "決定が効かない");
    wait_done(ui).await
}

/// a.txt を持つ main と、b.txt を足した topic。
fn two_branches() -> tempfile::TempDir {
    let dir = repo(&[new("base", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    fs::write(p.join("a.txt"), "1\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "a"]);
    git(p, &["switch", "-qc", "topic"]);
    fs::write(p.join("b.txt"), "b\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "b"]);
    git(p, &["switch", "-q", "main"]);
    dir
}

pub(super) async fn undo_takes_a_commit_back(cx: &AsyncApp) -> Result<()> {
    let dir = two_branches();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ensure!(ui.tab(|t, _| t.undo_log.records.is_empty()));
    fs::write(p.join("a.txt"), "2\n").unwrap();
    git(p, &["add", "."]);
    fs::write(p.join("a.txt"), "3\n").unwrap();
    ui.reload().await?;
    let before = text_of(p, &["status", "--porcelain=v2"]);
    ui.app(|app, window, cx| {
        app.active_tab().unwrap().clone().update(cx, |t, cx| {
            let message = "-- 件名\n\n本文 1\n本文 2";
            t.commit_message
                .update(cx, |s, cx| s.set_value(message, window, cx));
            t.commit(window, cx);
        })
    });
    wait_done(&mut ui).await?;
    ensure!(ui.tab(|t, _| t.undo_log.next().is_some()), "記録がない");

    ui.tab(|t, cx| t.set_undo_open(true, cx));
    ui.sleep(100).await;
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_undo(window, cx))
    });
    wait_dialog(&mut ui).await?;
    ensure!(!ui.tab(|t, _| t.undo_open), "一覧が閉じない");
    // キャンセルでは何も変わらない
    let committed = text_of(p, &["rev-parse", "HEAD"]);
    ui.press("escape");
    ui.sleep(100).await;
    ensure!(text_of(p, &["rev-parse", "HEAD"]) == committed);

    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_undo(window, cx))
    });
    wait_dialog(&mut ui).await?;
    agree(&mut ui).await?;
    ensure!(text_of(p, &["status", "--porcelain=v2"]) == before);
    ensure!(text_of(p, &["log", "-1", "--format=%s"]) == "a\n");
    let (message, shown) = ui.tab(|t, cx| {
        let shown = t.selection == Some(Selection::Uncommitted);
        (t.commit_message.read(cx).value().to_string(), shown)
    });
    ensure!(message == "-- 件名\n\n本文 1\n本文 2", "{message:?}");
    ensure!(shown, "未コミットの変更を選んでいない");
    ensure!(ui.tab(|t, _| t.undo_log.next().is_none()), "記録が残った");
    Ok(())
}

pub(super) async fn undo_stops_before_losing_changes(cx: &AsyncApp) -> Result<()> {
    let dir = two_branches();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let merge = |ui: &mut Ui| {
        ui.tab(|t, _| {
            let what = Kind::Merge {
                source: "topic".into(),
                target: "main".into(),
                squash: false,
            };
            t.repo
                .recorded(what, |r| r.merge("topic", MergeOptions::default()))
        })
    };
    merge(&mut ui)?;
    fs::write(p.join("b.txt"), "書きかけ\n").unwrap();
    ui.reload().await?;
    let ask = |ui: &mut Ui| {
        ui.app(|app, window, cx| {
            let tab = app.active_tab().unwrap().clone();
            tab.update(cx, |t, cx| t.ask_undo(window, cx))
        })
    };
    let head = text_of(p, &["rev-parse", "HEAD"]);
    ask(&mut ui);
    wait_dialog(&mut ui).await?;
    ensure!(text_of(p, &["rev-parse", "HEAD"]) == head, "先に戻した");
    // 「スタッシュしてから元に戻す」
    agree(&mut ui).await?;
    ensure!(text_of(p, &["log", "-1", "--format=%s"]) == "a\n");
    ensure!(!p.join("b.txt").exists());
    ensure!(text_of(p, &["show", "stash@{0}:b.txt"]) == "書きかけ\n");

    // 外で動いたあとは、古い記録のまま戻さない
    git(p, &["stash", "drop", "-q"]);
    merge(&mut ui)?;
    git(p, &["commit", "-q", "--allow-empty", "-m", "外で足した"]);
    ui.reload().await?;
    let head = text_of(p, &["rev-parse", "HEAD"]);
    ask(&mut ui);
    wait_dialog(&mut ui).await?;
    ui.press("enter");
    ui.sleep(300).await;
    ensure!(
        text_of(p, &["rev-parse", "HEAD"]) == head,
        "外の変更を消した"
    );
    Ok(())
}
