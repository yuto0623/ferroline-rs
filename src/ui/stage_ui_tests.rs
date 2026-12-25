//! 行を選んでステージする画面を、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use super::undo_ui_tests::{agree, ask_undo, text_of, wait_dialog, wait_done};
use crate::git::ops::DiffTarget;
use crate::git::stage::is_change;
use crate::settings::{DiffLayout, PanelDiffLayout};
use crate::text;
use crate::ui::SettingsGlobal;
use crate::ui::repo_view::{OpenFile, Selection};

/// 1 行目と 3 行目を書き換え、末尾に 1 行足した a.txt。
fn edited() -> tempfile::TempDir {
    let dir = repo(&[new("base", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["config", "core.autocrlf", "false"]);
    fs::write(p.join("a.txt"), "1\n2\n3\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "a"]);
    fs::write(p.join("a.txt"), "one\n2\nthree\n4\n").unwrap();
    dir
}

async fn until(ui: &mut Ui, what: &str, mut f: impl FnMut(&mut Ui) -> bool) -> Result<()> {
    let start = Instant::now();
    while !f(ui) {
        ensure!(start.elapsed() < Duration::from_secs(60), "{what}");
        ui.sleep(20).await;
    }
    Ok(())
}

async fn open(ui: &mut Ui, target: DiffTarget, path: &str) -> Result<()> {
    ui.tab(|t, cx| {
        t.selection = Some(Selection::Uncommitted);
        let path = path.to_string();
        t.open(
            OpenFile {
                target,
                path,
                old_path: None,
            },
            cx,
        )
    });
    until(ui, "差分が出ない", |ui| {
        ui.tab(|t, _| t.diff.is_some())
    })
    .await
}

/// 変わった行の番号と文。
fn changed(ui: &mut Ui) -> Vec<((usize, usize), String)> {
    ui.tab(|t, _| {
        let hunks = t.diff.as_ref().unwrap().hunks.iter().enumerate();
        let lines = hunks.flat_map(|(h, hunk)| {
            let lines = hunk.lines.iter().enumerate();
            lines
                .filter(|(_, l)| is_change(l.kind))
                .map(move |(i, l)| ((h, i), l.text.clone()))
        });
        lines.collect()
    })
}

fn pick(ui: &mut Ui, text: &str, range: bool) {
    let at = changed(ui).into_iter().find(|(_, t)| t == text).unwrap().0;
    ui.tab(|t, cx| t.pick_line(at, range, cx));
    ui.draw();
}

fn picked(ui: &mut Ui) -> usize {
    ui.tab(|t, _| t.line_picks.lines.len())
}

fn stage(ui: &mut Ui) {
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.stage_picked(window, cx))
    });
}

fn index(dir: &Path) -> String {
    text_of(dir, &["show", ":a.txt"])
}

pub(super) async fn picked_lines_are_staged(cx: &AsyncApp) -> Result<()> {
    let dir = edited();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    open(&mut ui, DiffTarget::Unstaged, "a.txt").await?;
    pick(&mut ui, "1", false);
    pick(&mut ui, "one", false);
    ensure!(picked(&mut ui) == 2);
    // もう一度押すと外れ、Shift なら間の行がすべて入る
    pick(&mut ui, "one", false);
    ensure!(picked(&mut ui) == 1);
    pick(&mut ui, "4", true);
    ensure!(picked(&mut ui) == 5, "{}", picked(&mut ui));
    // 並べ方を変えても、同じ行を選んだまま
    for layout in [DiffLayout::SideBySide, DiffLayout::Inline] {
        ui.with(|_, cx| {
            let diff = &mut cx.global_mut::<SettingsGlobal>().0.diff;
            diff.layout = layout;
            diff.panel_layout = PanelDiffLayout(layout);
        });
        ui.draw();
        ensure!(picked(&mut ui) == 5);
    }
    // Esc は、まず選択を外す
    ui.press("escape");
    ensure!(picked(&mut ui) == 0 && ui.tab(|t, _| t.open_file.is_some()));

    pick(&mut ui, "1", false);
    pick(&mut ui, "one", false);
    stage(&mut ui);
    wait_done(&mut ui).await?;
    ensure!(index(p) == "one\n2\n3\n", "{:?}", index(p));
    ensure!(fs::read_to_string(p.join("a.txt"))? == "one\n2\nthree\n4\n");
    until(&mut ui, "差分が変わらない", |ui| {
        changed(ui).len() == 3
    })
    .await?;
    ensure!(picked(&mut ui) == 0 && !ui.tab(|t, _| t.line_picks.lost));
    ensure!(ui.tab(|t, _| (t.status.staged.len(), t.status.unstaged.len())) == (1, 1));

    // ステージ済みの側から外す
    open(&mut ui, DiffTarget::Staged, "a.txt").await?;
    pick(&mut ui, "one", false);
    stage(&mut ui);
    wait_done(&mut ui).await?;
    ensure!(index(p) == "2\n3\n", "{:?}", index(p));

    // 追加していないファイルは、一部をステージしたあとも、残りを続けて選べる
    fs::write(p.join("n.txt"), "x\ny\n")?;
    ui.reload().await?;
    open(&mut ui, DiffTarget::Untracked, "n.txt").await?;
    pick(&mut ui, "x", false);
    stage(&mut ui);
    wait_done(&mut ui).await?;
    ensure!(text_of(p, &["show", ":n.txt"]) == "x\n");
    until(&mut ui, "残りの差分にならない", |ui| {
        changed(ui) == [((0, 1), "y".to_string())]
    })
    .await?;
    ensure!(ui.tab(|t, _| t.open_file.as_ref().unwrap().target == DiffTarget::Unstaged));
    Ok(())
}

pub(super) async fn picks_never_hit_other_lines(cx: &AsyncApp) -> Result<()> {
    let dir = edited();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    open(&mut ui, DiffTarget::Unstaged, "a.txt").await?;
    pick(&mut ui, "4", false);
    // 差分が同じなら、読み直しても選択は残る
    ui.reload().await?;
    ui.sleep(300).await;
    ensure!(picked(&mut ui) == 1);

    // 気づく前に外で変わっていたら、何もステージせずに読み直す
    let before = text_of(p, &["ls-files", "-s"]);
    fs::write(p.join("a.txt"), "new\none\n2\nthree\n4\n")?;
    stage(&mut ui);
    ensure!(ui.tab(|t, _| t.busy.is_some()), "始まらない");
    until(&mut ui, "差分を読み直さない", |ui| {
        ui.tab(|t, _| t.busy.is_none()) && changed(ui).len() == 6
    })
    .await?;
    ensure!(text_of(p, &["ls-files", "-s"]) == before, "ステージされた");
    ensure!(picked(&mut ui) == 0 && ui.tab(|t, _| t.line_picks.lost));

    // 監視で気づいたときも、選択を外して知らせる。一覧の中身が同じでも読み直す
    pick(&mut ui, "4", false);
    ensure!(!ui.tab(|t, _| t.line_picks.lost));
    fs::write(p.join("a.txt"), "one\n2\n3\n4\n")?;
    ui.tab(|t, cx| t.refresh_status(cx));
    until(&mut ui, "外の変更に気づかない", |ui| {
        changed(ui).len() == 3
    })
    .await?;
    ensure!(picked(&mut ui) == 0 && ui.tab(|t, _| t.line_picks.lost));
    Ok(())
}

pub(super) async fn picked_lines_come_back_with_undo(cx: &AsyncApp) -> Result<()> {
    let dir = edited();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    open(&mut ui, DiffTarget::Unstaged, "a.txt").await?;
    pick(&mut ui, "3", false);
    pick(&mut ui, "three", false);
    stage(&mut ui);
    wait_done(&mut ui).await?;
    ensure!(index(p) == "1\n2\nthree\n");
    ensure!(
        ui.tab(|t, _| t.undo_log.records.is_empty()),
        "ステージは記録しない"
    );
    let before = text_of(p, &["status", "--porcelain=v2"]);
    ui.app(|app, window, cx| {
        app.active_tab().unwrap().clone().update(cx, |t, cx| {
            t.commit_message
                .update(cx, |s, cx| s.set_value("part", window, cx));
            t.commit(window, cx);
        })
    });
    wait_done(&mut ui).await?;
    ensure!(text_of(p, &["show", "HEAD:a.txt"]) == "1\n2\nthree\n");
    ask_undo(&mut ui);
    wait_dialog(&mut ui, text::TITLE_UNDO).await?;
    agree(&mut ui).await?;
    ensure!(text_of(p, &["status", "--porcelain=v2"]) == before);
    ensure!(index(p) == "1\n2\nthree\n");
    ensure!(fs::read_to_string(p.join("a.txt"))? == "one\n2\nthree\n4\n");
    Ok(())
}
