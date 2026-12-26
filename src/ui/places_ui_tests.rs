//! worktree とサブモジュールを、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Result, ensure};
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use super::undo_ui_tests::{agree, closes_without_running, text_of, wait_dialog, wait_done};
use crate::git::worktree::same_path;
use crate::text;
use crate::ui::repo_view::RepoView;

pub(super) fn act(ui: &mut Ui, f: impl FnOnce(&mut RepoView, &mut Window, &mut Context<RepoView>)) {
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| f(t, window, cx))
    });
}

/// 裏の確かめが終わるまで待つ。
pub(super) async fn wait_for(ui: &mut Ui, what: &str, f: impl Fn(&RepoView) -> bool) -> Result<()> {
    for _ in 0..600 {
        if ui.tab(|t, _| f(t)) {
            return Ok(());
        }
        ui.sleep(50).await;
    }
    anyhow::bail!("{what} にならない")
}

/// テストの間だけある、リポジトリの隣のフォルダ。
struct Beside(PathBuf);

impl Drop for Beside {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) async fn worktrees_open_beside_and_go_away(cx: &AsyncApp) -> Result<()> {
    let dir = repo(&[new("c0", 0), new("c1", 1)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["branch", "fix/hot"]);
    let name = format!("{}-hot", p.file_name().unwrap().to_string_lossy());
    let beside = Beside(p.with_file_name(name));
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    // 使っていないリポジトリには出ない
    ensure!(ui.tab(|t, _| t.places.worktrees.is_empty()));

    // キャンセルでは作らない。もう一度開いて、候補の場所のまま作る
    act(&mut ui, |t, w, cx| {
        t.ask_add_worktree("fix/hot".into(), w, cx)
    });
    wait_dialog(&mut ui, text::TITLE_ADD_WORKTREE).await?;
    ui.sleep(300).await;
    closes_without_running(&mut ui, "escape").await?;
    ensure!(!beside.0.exists());
    act(&mut ui, |t, w, cx| {
        t.ask_add_worktree("fix/hot".into(), w, cx)
    });
    wait_dialog(&mut ui, text::TITLE_ADD_WORKTREE).await?;
    ui.sleep(300).await;
    // 場所の欄で Enter
    ui.press("enter");
    ensure!(ui.tab(|t, _| t.busy.is_some()), "作り始めない");
    for _ in 0..600 {
        if ui.app(|app, _, _| app.tab_count()) == 2 {
            break;
        }
        ui.sleep(50).await;
    }
    ensure!(ui.app(|app, _, _| app.tab_count()) == 2, "タブで開かれない");
    ui.settle().await?;
    ensure!(ui.tab(|t, _| same_path(t.repo.root(), &beside.0)));
    ensure!(ui.tab(|t, _| t.current_branch() == Some("fix/hot")));
    // 自分のいるフォルダは、自分からは消せない
    let here = ui.tab(|t, _| t.repo.root().to_path_buf());
    act(&mut ui, |t, w, cx| t.ask_remove_worktree(here, w, cx));
    let why = wait_dialog(&mut ui, text::TITLE_CANNOT_REMOVE_WORKTREE).await?;
    ensure!(why.contains("今このタブで"), "{why}");
    closes_without_running(&mut ui, "escape").await?;

    // もとのタブに戻る。別のタブで開いている間も消せない
    ui.app(|app, w, cx| app.activate(0, w, cx));
    ui.reload().await?;
    ensure!(ui.tab(|t, _| t.places.worktrees.len()) == 2);
    let ask = |ui: &mut Ui| {
        let path = beside.0.clone();
        act(ui, |t, w, cx| t.ask_remove_worktree(path, w, cx));
    };
    ask(&mut ui);
    let why = wait_dialog(&mut ui, text::TITLE_CANNOT_REMOVE_WORKTREE).await?;
    ensure!(why == text::OPEN_IN_ANOTHER_TAB, "{why}");
    closes_without_running(&mut ui, "escape").await?;

    // そこで開いているブランチは、切り替えも削除も止める
    let label = ui.tab(|t, _| t.refs.find("refs/heads/fix/hot").unwrap().clone());
    act(&mut ui, |t, w, cx| t.ask_checkout(&label, w, cx));
    wait_dialog(&mut ui, text::TITLE_OPEN_ELSEWHERE).await?;
    closes_without_running(&mut ui, "escape").await?;
    act(&mut ui, |t, w, cx| {
        t.ask_delete_branch("fix/hot".into(), w, cx)
    });
    let why = wait_dialog(&mut ui, text::TITLE_OPEN_ELSEWHERE).await?;
    ensure!(why == text::NOT_WHILE_OPEN_ELSEWHERE);
    closes_without_running(&mut ui, "escape").await?;

    // 追加していないファイルが残っていれば、一覧に印が付き、消せない
    ui.app(|app, w, cx| app.close_tab(1, w, cx));
    fs::write(beside.0.join("memo.txt"), "x")?;
    ui.reload().await?;
    let dirty = |t: &RepoView| t.places.is_dirty(&t.places.worktrees[1]);
    wait_for(&mut ui, "変更あり", dirty).await?;
    ask(&mut ui);
    let why = wait_dialog(&mut ui, text::TITLE_CANNOT_REMOVE_WORKTREE).await?;
    ensure!(why.contains("残っています"), "{why}");
    closes_without_running(&mut ui, "escape").await?;
    ensure!(beside.0.join("memo.txt").exists());

    fs::remove_file(beside.0.join("memo.txt"))?;
    ask(&mut ui);
    wait_dialog(&mut ui, text::TITLE_REMOVE_WORKTREE).await?;
    agree(&mut ui).await?;
    ui.reload().await?;
    ensure!(!beside.0.exists() && ui.tab(|t, _| t.places.worktrees.is_empty()));
    ensure!(!text_of(p, &["branch", "--list", "fix/hot"]).is_empty());
    Ok(())
}

/// 処理中の札の × で、待っている操作をやめられること。
pub(super) async fn waiting_can_be_stopped(cx: &AsyncApp) -> Result<()> {
    let dir = repo(&[new("c0", 0)]);
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    act(&mut ui, |t, w, cx| {
        t.run_stoppable(
            text::ADD_WORKTREE_OP,
            w,
            cx,
            |_, stop| {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(None::<()>)
            },
            |_, _, _, _| panic!("やめたのに、終わったことになった"),
        )
    });
    ui.sleep(100).await;
    ensure!(ui.tab(|t, _| t.busy.is_some() && t.busy_stop.is_some()));
    ui.tab(|t, cx| t.stop_busy(cx));
    wait_done(&mut ui).await?;
    ensure!(ui.tab(|t, _| t.busy.is_none() && t.busy_stop.is_none()));
    Ok(())
}

pub(super) async fn submodules_are_put_back_after_asking(cx: &AsyncApp) -> Result<()> {
    let (dir, sub) = (repo(&[new("c0", 0)]), repo(&[new("s0", 0), new("s1", 1)]));
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(sub.path(), &["reset", "-q", "--hard"]);
    let from = sub.path().to_string_lossy().replace('\\', "/");
    let local = "protocol.file.allow=always";
    git(p, &["-c", local, "submodule", "add", "-q", &from, "ui"]);
    git(p, &["commit", "-qm", "add ui"]);
    let inner = p.join("ui");
    let on = |at: &Path| {
        text_of(at, &["log", "-1", "--format=%s"])
            .trim()
            .to_string()
    };
    git(&inner, &["checkout", "-q", "HEAD~1"]);
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ensure!(ui.tab(|t, _| t.places.submodules.len()) == 1);
    wait_for(&mut ui, "位置がちがう", |t| {
        t.places.drift_of("ui").moved
    })
    .await?;

    let ask = |ui: &mut Ui| act(ui, |t, w, cx| t.ask_align_submodule("ui".into(), w, cx));
    // 中に書きかけがあれば止まる
    let mut file = fs::read_dir(&inner)?.flatten().map(|e| e.path());
    let file = file.find(|p| p.is_file() && !p.ends_with(".git"));
    if let Some(file) = &file {
        let before = fs::read(file)?;
        fs::write(file, "mine")?;
        ask(&mut ui);
        wait_dialog(&mut ui, text::TITLE_CANNOT_ALIGN).await?;
        closes_without_running(&mut ui, "escape").await?;
        ensure!(fs::read_to_string(file)? == "mine" && on(&inner) == "s0");
        fs::write(file, before)?;
    }
    git(&inner, &["reset", "-q", "--hard"]);
    ask(&mut ui);
    wait_dialog(&mut ui, text::TITLE_ALIGN_SUBMODULE).await?;
    ui.sleep(300).await;
    closes_without_running(&mut ui, "escape").await?;
    ensure!(on(&inner) == "s0");
    ask(&mut ui);
    wait_dialog(&mut ui, text::TITLE_ALIGN_SUBMODULE).await?;
    agree(&mut ui).await?;
    ensure!(on(&inner) == "s1");
    ui.reload().await?;
    wait_for(&mut ui, "もとの位置", |t| {
        !t.places.drift_of("ui").moved
    })
    .await?;
    // タブで開ける
    let at = inner.clone();
    ui.tab(|t, cx| t.open_in_tab(at, cx));
    ui.settle().await?;
    ensure!(ui.tab(|t, _| same_path(t.repo.root(), &inner)));
    Ok(())
}
