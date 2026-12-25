//! 行ごとの作者を、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use gpui_kit::*;

use super::{Blame, State};
use crate::git::blame::At;
use crate::git::ops::DiffTarget;
use crate::ui::file_list::FileGroup;
use crate::ui::repo_view::Selection;
use crate::ui::search_ui_tests::{Ui, git, new, repo};
use crate::ui::undo_ui_tests::text_of;

fn commit(dir: &Path, name: &str, body: &str, message: &str) -> String {
    fs::write(dir.join(name), body).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", message]);
    text_of(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

/// a.txt の 1 行目を「first」、2 行目を「second」で変え、名前を b.txt に変えたリポジトリ。
fn written() -> (tempfile::TempDir, String, String) {
    let dir = repo(&[new("base", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["config", "core.autocrlf", "false"]);
    let first = commit(p, "a.txt", "1\n2\n3\n4\n5\n", "first");
    let second = commit(p, "a.txt", "1\ntwo\n3\n4\n5\n", "second");
    git(p, &["mv", "a.txt", "b.txt"]);
    commit(p, "b.txt", "1\ntwo\n3\n4\n5\nsix\n", "third");
    (dir, first, second)
}

/// 中身を変えないコミットを、まとめて積む。
fn pile_up(dir: &Path, n: usize) {
    let mut stream = String::new();
    for i in 0..n {
        let from = if i == 0 {
            "from refs/heads/main^0\n"
        } else {
            ""
        };
        let time = crate::text::now_unix();
        stream += &format!(
            "commit refs/heads/main\ncommitter t <t@example.com> {time} +0900\ndata 1\ne\n{from}\n"
        );
    }
    let path = dir.join(".git/pile");
    fs::write(&path, stream).unwrap();
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(["fast-import", "--quiet"])
        .stdin(fs::File::open(&path).unwrap())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

async fn until(ui: &mut Ui, what: &str, mut f: impl FnMut(&Blame) -> bool) -> Result<()> {
    let start = Instant::now();
    while !ui.tab(|t, _| t.blame.as_ref().is_some_and(&mut f)) {
        ensure!(start.elapsed() < Duration::from_secs(60), "{what}");
        ui.sleep(20).await;
    }
    Ok(())
}

async fn done(ui: &mut Ui) -> Result<()> {
    until(ui, "読み終わらない", |b| b.state == State::Done).await
}

/// 行ごとの件名。まだコミットしていない行は「-」。
fn subjects(ui: &mut Ui) -> Vec<String> {
    ui.tab(|t, _| {
        let b = t.blame.as_ref().unwrap();
        let subject = |l| match &b.part(l).unwrap().origin {
            Some(o) => o.subject.clone(),
            None => "-".into(),
        };
        (0..b.of_line.len()).map(subject).collect()
    })
}

fn shown(ui: &mut Ui) -> Option<(String, At)> {
    ui.tab(|t, _| {
        let b = t.blame.as_ref()?;
        Some((b.place.path.clone(), b.at().clone()))
    })
}

fn selected(ui: &mut Ui) -> Option<String> {
    ui.tab(|t, _| match &t.selection {
        Some(Selection::Commit(h)) => Some(h.clone()),
        _ => None,
    })
}

/// 選んでいるコミットの詳細が出るまで待つ。
async fn detail(ui: &mut Ui) -> Result<()> {
    let start = Instant::now();
    while ui.tab(|t, _| t.detail.is_none()) {
        ensure!(start.elapsed() < Duration::from_secs(60), "詳細が出ない");
        ui.sleep(20).await;
    }
    Ok(())
}

pub(crate) async fn blame_leads_to_commits(cx: &AsyncApp) -> Result<()> {
    let (dir, first, second) = written();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    detail(&mut ui).await?;
    ui.tab(|t, cx| t.open_blame(FileGroup::Commit, "b.txt", cx));
    done(&mut ui).await?;
    let all = ["first", "second", "first", "first", "first", "third"];
    ensure!(subjects(&mut ui) == all, "{:?}", subjects(&mut ui));
    ui.tab(|t, cx| t.set_blame_card(Some(1), cx));
    ui.draw();
    // Esc は、まずカードだけを閉じる
    ui.press("escape");
    ensure!(ui.tab(|t, _| t.blame.as_ref().is_some_and(|b| b.card.is_none())));

    // コミットへ移っても、見ている本文は閉じない
    let before = shown(&mut ui);
    ui.tab(|t, cx| t.go_to_blamed(&first, cx));
    ensure!(selected(&mut ui).as_deref() == Some(first.as_str()));
    ensure!(shown(&mut ui) == before && before.is_some());
    ui.reload().await?;
    ensure!(shown(&mut ui) == before && subjects(&mut ui) == all);

    // 前の版は、名前が変わる前のファイル
    ui.tab(|t, cx| t.blame_before(1, cx));
    done(&mut ui).await?;
    let old = At::Commit {
        hash: first.clone(),
        before: None,
    };
    ensure!(shown(&mut ui) == Some(("a.txt".into(), old)));
    ensure!(subjects(&mut ui) == ["first"; 5]);
    ui.tab(|t, cx| t.blame_back(cx));
    done(&mut ui).await?;
    ensure!(shown(&mut ui) == before);

    // ふつうに選び直したときは閉じる
    ui.tab(|t, cx| t.select_commit_hash(&second, cx));
    ensure!(ui.tab(|t, _| t.blame.is_none() && t.open_file.is_none()));
    Ok(())
}

pub(crate) async fn blame_reaches_hidden_and_unread_commits(cx: &AsyncApp) -> Result<()> {
    let (dir, first, second) = written();
    let p = dir.path();
    pile_up(p, 150);
    let last = commit(p, "b.txt", "1\ntwo\n3\n4\n5\nsix\nseven\n", "last");
    // まだ読み込んでいないコミットなら、続きを読んで移る
    let mut ui = Ui::open(cx, &[&dir], 10).await?;
    ensure!(!ui.tab(|t, _| t.index_of.contains_key(&second)));
    detail(&mut ui).await?;
    ui.tab(|t, cx| t.open_blame(FileGroup::Commit, "b.txt", cx));
    done(&mut ui).await?;
    ui.tab(|t, cx| t.go_to_blamed(&second, cx));
    for _ in 0..3000 {
        if selected(&mut ui).as_deref() == Some(second.as_str()) {
            break;
        }
        ui.sleep(20).await;
    }
    ensure!(selected(&mut ui).as_deref() == Some(second.as_str()));
    ensure!(ui.tab(|t, _| t.index_of.contains_key(&second)));
    ensure!(shown(&mut ui).is_some(), "本文が閉じた");
    drop(ui);

    // 絞り込みで隠れているコミットなら、絞り込みは変えず、右に詳細だけを出す
    git(p, &["branch", "topic", &last]);
    git(p, &["checkout", "-q", "--orphan", "alone"]);
    git(p, &["commit", "-q", "-m", "alone"]);
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ui.tab(|t, cx| t.select_commit_hash(&last, cx));
    detail(&mut ui).await?;
    ui.tab(|t, cx| {
        let alone = t.refs.find("refs/heads/alone").unwrap().clone();
        t.show_only_branch(&alone, cx)
    });
    ui.reload().await?;
    ensure!(!ui.tab(|t, _| t.index_of.contains_key(&first)));
    fs::write(p.join("b.txt"), "x\n1\n")?;
    ui.reload().await?;
    let rows = ui.tab(|t, _| t.rows.len());
    ui.tab(|t, cx| {
        let file = crate::ui::repo_view::OpenFile {
            target: DiffTarget::Commit {
                hash: last.clone(),
                parent: None,
            },
            path: "b.txt".into(),
            old_path: None,
        };
        t.open(file, cx);
        t.show_blame(cx);
    });
    done(&mut ui).await?;
    ui.tab(|t, cx| t.go_to_blamed(&first, cx));
    detail(&mut ui).await?;
    ensure!(selected(&mut ui).as_deref() == Some(first.as_str()));
    ensure!(ui.tab(|t, _| t.filter.is_active() && t.rows.len() == rows));
    ensure!(shown(&mut ui).is_some());
    Ok(())
}

pub(crate) async fn blame_follows_the_file(cx: &AsyncApp) -> Result<()> {
    let (dir, ..) = written();
    let p = dir.path();
    fs::write(p.join("b.txt"), "new\n1\ntwo\n3\n4\n5\nsix\n")?;
    // コミットしたあとも「未コミットの変更」の行が残るようにする
    fs::write(p.join("other.txt"), "other\n")?;
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ui.tab(|t, cx| t.open_blame(FileGroup::Unstaged, "b.txt", cx));
    done(&mut ui).await?;
    ensure!(subjects(&mut ui)[..3] == ["-", "first", "second"]);
    // 中身が同じなら、調べ直さない
    let cancel = ui.tab(|t, _| t.blame.as_ref().unwrap().cancel.clone());
    ui.reload().await?;
    ui.sleep(500).await;
    ensure!(ui.tab(|t, _| { std::sync::Arc::ptr_eq(&t.blame.as_ref().unwrap().cancel, &cancel) }));
    // 外で書き換わったら、読み直す
    fs::write(p.join("b.txt"), "new\nnew 2\n1\n")?;
    ui.tab(|t, cx| t.refresh_status(cx));
    until(&mut ui, "読み直さない", |b| b.of_line.len() == 3).await?;
    done(&mut ui).await?;
    ensure!(subjects(&mut ui) == ["-", "-", "first"]);
    // 中身は同じでも、コミットされたら調べ直す
    git(p, &["commit", "-qam", "fourth"]);
    ui.reload().await?;
    until(&mut ui, "調べ直さない", |b| {
        b.state == State::Done && b.part(0).is_some_and(|p| p.origin.is_some())
    })
    .await?;
    ensure!(subjects(&mut ui) == ["fourth", "fourth", "first"]);
    Ok(())
}

pub(crate) async fn blame_can_be_stopped(cx: &AsyncApp) -> Result<()> {
    let dir = repo(&[new("base", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    let body: String = (0..50_000).map(|i| format!("line {i}\n")).collect();
    commit(p, "a.txt", &body, "a");
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    detail(&mut ui).await?;
    ui.tab(|t, cx| t.open_blame(FileGroup::Commit, "a.txt", cx));
    // 本文は、作者を調べている間も読める
    until(&mut ui, "本文が出ない", |b| b.text.is_some()).await?;
    ensure!(ui.tab(|t, _| t.blame.as_ref().unwrap().state == State::Reading));
    ui.tab(|t, cx| t.stop_blame(cx));
    until(&mut ui, "止まらない", |b| b.state == State::Stopped).await?;
    ui.tab(|t, cx| t.retry_blame(cx));
    done(&mut ui).await?;
    ensure!(ui.tab(|t, _| t.blame.as_ref().unwrap().known == 50_000));
    // 閉じたら、裏の読み込みもやめる
    ui.tab(|t, cx| t.retry_blame(cx));
    let cancel = ui.tab(|t, _| t.blame.as_ref().unwrap().cancel.clone());
    ui.press("escape");
    ensure!(ui.tab(|t, _| t.blame.is_none()));
    ensure!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    Ok(())
}
