//! 「元に戻す」を、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use crate::git::ops::MergeOptions;
use crate::git::undo::{Kind, Loss, Refusal};
use crate::text;
use crate::ui::dialogs::last_shown;
use crate::ui::repo_view::Selection;

pub(super) fn text_of(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// 動いている操作が、止まったままになったと見なすまでの時間。
///
/// git の起動が遅いだけの PC で諦めないよう、長くしてある。終わったかどうかは時間ではなく
/// `busy` で見分けるので、起きるはずのことが起きなかったときは、ここまで待たずに失敗する。
const STUCK: Duration = Duration::from_secs(120);

fn busy(ui: &mut Ui) -> Option<String> {
    ui.tab(|t, _| t.busy.as_ref().map(|b| b.to_string()))
}

pub(super) fn dialog_open(ui: &mut Ui) -> bool {
    ui.with(|w, cx| w.has_active_dialog(cx))
}

/// `title` のダイアログが出るまで待ち、その文を返す。
///
/// 出す前の確かめが動いている間だけ待つ。何も出さずに終わったときと、別のダイアログ（git の
/// エラーなど）が出たときは失敗にする。
pub(super) async fn wait_dialog(ui: &mut Ui, title: &str) -> Result<String> {
    let start = Instant::now();
    loop {
        ui.sleep(20).await;
        // 操作が終わるのとダイアログが出るのは同時なので、どちらでもない間はない
        let busy = busy(ui);
        if dialog_open(ui) {
            let (shown, message) = last_shown::get();
            ensure!(shown == title, "「{title}」ではなく「{shown}」: {message}");
            return Ok(message);
        }
        let log = ui.tab(|t, _| format!("{:?}", t.undo_log.records));
        ensure!(busy.is_some(), "「{title}」を出さずに終わった: {log}");
        ensure!(start.elapsed() < STUCK, "{busy:?} が終わらない: {log}");
    }
}

/// 始めた操作と、そのあとの読み直しが終わるまで待つ。呼ぶ直前に始まっていなければ失敗にする。
pub(super) async fn wait_done(ui: &mut Ui) -> Result<()> {
    ensure!(busy(ui).is_some(), "操作が始まっていない");
    let start = Instant::now();
    while ui.tab(|t, _| t.busy.is_some() || t.loading) {
        ensure!(start.elapsed() < STUCK, "{:?} が終わらない", busy(ui));
        ui.sleep(20).await;
    }
    ui.reload().await
}

/// ダイアログが閉じるまで待つ。
async fn wait_closed(ui: &mut Ui) -> Result<()> {
    let start = Instant::now();
    while dialog_open(ui) {
        ensure!(start.elapsed() < Duration::from_secs(10), "閉じない");
        ui.sleep(20).await;
    }
    Ok(())
}

/// 「キャンセル」の次の「決定」を、キーで押して、終わるまで待つ。
pub(super) async fn agree(ui: &mut Ui) -> Result<()> {
    // 出た直後の描画で、キーの行き先がダイアログに移る
    ui.sleep(100).await;
    ui.press("tab");
    ui.press("enter");
    // 操作は、キーを押したその場で始まる
    ensure!(busy(ui).is_some(), "決定が効かない");
    wait_closed(ui).await?;
    wait_done(ui).await
}

/// ダイアログで `key` を押しても、操作が始まらずに閉じる。
///
/// 始まるなら押したその場で `busy` になる（`agree` で確かめている）。しばらく待って何も
/// 起きていないことを見るのだと、遅い PC で「まだ起きていないだけ」と区別できない。
pub(super) async fn closes_without_running(ui: &mut Ui, key: &'static str) -> Result<()> {
    ensure!(dialog_open(ui) && busy(ui).is_none());
    // `agree` と同じだけ待ち、キーが届く状態で押す
    ui.sleep(100).await;
    ui.press(key);
    ensure!(busy(ui).is_none(), "{key} で {:?} が始まった", busy(ui));
    wait_closed(ui).await?;
    ensure!(busy(ui).is_none(), "閉じたあとに {:?} が始まった", busy(ui));
    Ok(())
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

/// 「戻す…」を押したのと同じように、戻す前の確かめを始める。
pub(super) fn ask_undo(ui: &mut Ui) {
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_undo(window, cx))
    });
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
    let committed = text_of(p, &["rev-parse", "HEAD"]);
    ask_undo(&mut ui);
    wait_dialog(&mut ui, text::TITLE_UNDO).await?;
    ensure!(!ui.tab(|t, _| t.undo_open), "一覧が閉じない");
    // キャンセルでは何も変わらない
    closes_without_running(&mut ui, "escape").await?;
    ensure!(text_of(p, &["rev-parse", "HEAD"]) == committed);

    ask_undo(&mut ui);
    wait_dialog(&mut ui, text::TITLE_UNDO).await?;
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
    let what = Kind::Merge {
        source: "topic".into(),
        target: "main".into(),
        squash: false,
    };
    let merge = |ui: &mut Ui| {
        let what = what.clone();
        ui.tab(|t, _| {
            t.repo
                .recorded(what, |r| r.merge("topic", MergeOptions::default()))
        })
    };
    let head = || text_of(p, &["rev-parse", "HEAD"]);
    merge(&mut ui)?;
    fs::write(p.join("b.txt"), "書きかけ\n").unwrap();
    ui.reload().await?;
    let merged = head();
    ask_undo(&mut ui);
    let told = wait_dialog(&mut ui, text::TITLE_CANNOT_UNDO).await?;
    let why = Refusal::WouldLose(Loss::default());
    ensure!(told == text::undo_refused(&what, &why), "{told}");
    ensure!(head() == merged, "先に戻した");
    // 閉じるだけなら、書きかけもそのまま
    closes_without_running(&mut ui, "escape").await?;
    ensure!(head() == merged && fs::read_to_string(p.join("b.txt"))? == "書きかけ\n");
    ensure!(text_of(p, &["stash", "list"]).is_empty(), "先にしまった");
    ask_undo(&mut ui);
    wait_dialog(&mut ui, text::TITLE_CANNOT_UNDO).await?;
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
    let outside = head();
    ask_undo(&mut ui);
    // 「元に戻す」の確認が出ていないことを見る。HEAD が動かないだけでは、その確認で
    // 「キャンセル」を押したのと区別できない
    let told = wait_dialog(&mut ui, text::TITLE_CANNOT_UNDO).await?;
    let why = Refusal::Moved("main".into());
    ensure!(told == text::undo_refused(&what, &why), "{told}");
    closes_without_running(&mut ui, "enter").await?;
    ensure!(head() == outside, "外の変更を消した");
    Ok(())
}
