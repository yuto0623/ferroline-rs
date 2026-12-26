//! 不具合探しを、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::path::Path;

use anyhow::{Result, ensure};
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use super::undo_ui_tests::{
    agree, closes_without_running, dialog_open, text_of, wait_dialog, wait_done,
};
use crate::git::bisect::{At, BisectRefusal, Mark};
use crate::text;
use crate::ui::dialogs::last_shown;
use crate::ui::repo_view::{RepoView, Selection};

/// 件名が c0〜c12 の 1 列。`first` にタグ v1 を付ける。
fn thirteen(tag: usize) -> tempfile::TempDir {
    let commits: Vec<_> = (0..13).map(|i| new(format!("c{i}"), i)).collect();
    let dir = repo(&commits);
    git(dir.path(), &["reset", "-q", "--hard"]);
    git(dir.path(), &["tag", "v1", &format!("HEAD~{}", 12 - tag)]);
    dir
}

fn act(ui: &mut Ui, f: impl FnOnce(&mut RepoView, &mut Window, &mut Context<RepoView>)) {
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| f(t, window, cx))
    });
}

fn subject_of(t: &RepoView, hash: &str) -> String {
    t.commits[t.index_of[hash]].subject.clone()
}

/// 調べているコミットの件名と、疑わしいコミットの数。
fn testing(ui: &mut Ui) -> Result<(String, usize)> {
    ui.tab(|t, _| match t.bisect.as_ref().map(|b| &b.at) {
        Some(At::Testing {
            commit,
            suspects,
            away: false,
        }) => Ok((subject_of(t, commit), suspects.len())),
        at => anyhow::bail!("調べている途中ではない: {at:?}"),
    })
}

fn head(p: &Path) -> String {
    text_of(p, &["log", "-1", "--format=%s"]).trim().to_string()
}
fn branch(p: &Path) -> String {
    text_of(p, &["branch", "--show-current"]).trim().to_string()
}

fn ask(ui: &mut Ui, subject: &str) {
    let hash = ui.tab(|t, _| {
        let c = t.commits.iter().find(|c| c.subject == subject);
        c.unwrap().hash.clone()
    });
    act(ui, |t, w, cx| t.ask_bisect(hash, w, cx));
}

pub(super) async fn bisect_finds_and_returns(cx: &AsyncApp) -> Result<()> {
    let dir = thirteen(2);
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    // キャンセルでは何も始まらない
    ask(&mut ui, "c12");
    wait_dialog(&mut ui, text::TITLE_BISECT).await?;
    ui.sleep(300).await;
    closes_without_running(&mut ui, "escape").await?;
    ensure!((branch(p).as_str(), ui.tab(|t, _| t.bisect.is_none())) == ("main", true));

    ask(&mut ui, "c12");
    wait_dialog(&mut ui, text::TITLE_BISECT).await?;
    // 数え終わるまでは始められない。タグ v1 がはじめから入っている
    for _ in 0..40 {
        ui.sleep(250).await;
        // まだ数えていれば始まらず、エラーになる。始まったかは状態で見る
        let _ = start(&mut ui).await;
        if ui.tab(|t, _| t.bisect.is_some()) {
            break;
        }
    }
    let (first, left) = testing(&mut ui)?;
    ensure!(left == 10 && first == head(p), "{first} {left}");
    ensure!(ui.selected() == Some(first), "調べるコミットを選んでいない");
    ensure!(branch(p).is_empty());

    // 帯のボタンと同じ操作で、c5 から不具合があることにする
    for _ in 0..5 {
        let Ok((subject, _)) = testing(&mut ui) else {
            break;
        };
        let n: usize = subject[1..].parse()?;
        let mark = if n >= 5 { Mark::Bad } else { Mark::Good };
        act(&mut ui, |t, w, cx| t.mark_bisect(mark, w, cx));
        wait_done(&mut ui).await?;
    }
    let (found, marks, dim) = ui.tab(|t, _| {
        let b = t.bisect.as_ref().unwrap();
        let mark = |s: &str| {
            let c = t.commits.iter().find(|c| c.subject == s).unwrap();
            (b.mark(&c.hash).map(|m| m.2), b.clears(&c.hash))
        };
        let found = match &b.at {
            At::Found(h) => subject_of(t, h),
            at => format!("{at:?}"),
        };
        (
            found,
            [mark("c12").0, mark("c2").0],
            [mark("c5").1, mark("c6").1],
        )
    });
    ensure!(found == "c5", "{found}");
    ensure!(ui.selected().as_deref() == Some("c5"));
    ensure!(marks == [Some(text::BISECT_MARK_BAD), Some(text::BISECT_MARK_GOOD)]);
    ensure!(dim == [false, true]);
    act(&mut ui, |t, w, cx| t.end_bisect(false, w, cx));
    wait_done(&mut ui).await?;
    ensure!((branch(p), head(p)) == ("main".into(), "c12".into()));
    ensure!(ui.tab(|t, _| t.bisect.is_none() && t.undo_log.records.is_empty()));
    Ok(())
}

/// 「始める」を押して、終わるまで待つ。
async fn start(ui: &mut Ui) -> Result<()> {
    // 開いた直後は、キーの行き先が「不具合がない」の欄の手前にある
    ui.sleep(100).await;
    for _ in 0..6 {
        ui.press("tab");
        if ui.tab(|t, _| t.busy.is_some()) {
            break;
        }
        let on_ok = ui.with(|w, cx| crate::ui::dialogs::ok_focused(w, cx));
        if on_ok {
            ui.press("enter");
            break;
        }
    }
    wait_done(ui).await
}

pub(super) async fn bisect_guards_unfinished_work(cx: &AsyncApp) -> Result<()> {
    let dir = thirteen(0);
    let p = dir.path();
    let file = p.join("w.txt");
    fs::write(&file, "1\n")?;
    git(p, &["add", "."]);
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ask(&mut ui, "c12");
    let told = wait_dialog(&mut ui, text::TITLE_CANNOT_BISECT).await?;
    let why = BisectRefusal::Changed(Vec::new());
    ensure!(told == text::bisect_refused(&why), "{told}");
    closes_without_running(&mut ui, "enter").await?;
    ensure!(fs::read_to_string(&file)? == "1\n" && branch(p) == "main");
    git(p, &["reset", "-q", "--hard"]);

    // ターミナルで始めたものも、開いたらすぐ途中として出す
    git(p, &["bisect", "start", "HEAD", "v1"]);
    ui.reload().await?;
    let (now, left) = testing(&mut ui)?;
    ensure!((now, left) == (head(p), 12));
    // 今いるコミットを動かす操作は、確認の前に止める
    let ways: [fn(&mut RepoView, &mut Window, &mut Context<RepoView>); 4] = [
        |t, w, cx| t.commit(w, cx),
        |t, w, cx| t.ask_checkout_commit(t.commits[0].hash.clone(), w, cx),
        |t, w, cx| t.ask_reset(t.commits[0].hash.clone(), w, cx),
        |t, w, cx| t.ask_merge("main".into(), "main".into(), w, cx),
    ];
    for way in ways {
        act(&mut ui, way);
        ui.sleep(50).await;
        ensure!(dialog_open(&mut ui) && last_shown::get().1 == text::BISECT_FIRST);
        closes_without_running(&mut ui, "escape").await?;
    }
    // 途中でやめるときは確かめる
    act(&mut ui, |t, w, cx| t.ask_end_bisect(w, cx));
    wait_dialog(&mut ui, text::TITLE_END_BISECT).await?;
    agree(&mut ui).await?;
    ensure!(branch(p) == "main" && ui.tab(|t, _| t.bisect.is_none()));

    // 外で進んだときは、古い画面の答えを使わない
    git(p, &["bisect", "start", "HEAD", "v1"]);
    ui.reload().await?;
    git(p, &["bisect", "good"]);
    let now = head(p);
    act(&mut ui, |t, w, cx| t.mark_bisect(Mark::Bad, w, cx));
    wait_dialog(&mut ui, text::TITLE_CANNOT_MOVE).await?;
    closes_without_running(&mut ui, "enter").await?;
    ensure!(head(p) == now, "古い画面の答えで動いた");
    // 外で終えた
    git(p, &["bisect", "reset"]);
    ui.reload().await?;
    ensure!(ui.tab(|t, _| t.bisect.is_none()));
    // どのブランチにもないコミットから始めても、範囲が一覧に出る
    git(p, &["switch", "-q", "--detach"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "loose"]);
    git(p, &["bisect", "start", "HEAD", "v1"]);
    ui.reload().await?;
    ensure!(ui.tab(|t, _| t.commits.iter().any(|c| c.subject == "loose")));
    ui.tab(|t, cx| t.select_row(0, cx));
    ensure!(ui.tab(|t, _| matches!(t.selection, Some(Selection::Commit(_)))));
    Ok(())
}
