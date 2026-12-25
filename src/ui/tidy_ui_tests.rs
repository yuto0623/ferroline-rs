//! コミットの整理の画面を、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use super::Act;
use crate::git::ops::InProgress;
use crate::git::tidy::TidyAt;
use crate::git::undo::Kind;
use crate::ui::repo_view::Selection;
use crate::ui::search_ui_tests::{Ui, git, new, repo};
use crate::ui::undo_ui_tests::{agree, text_of, wait_dialog, wait_done};

/// 「最初」の上に、別々のファイルを足す 1〜4 を積む。4 だけは 3 のファイルも変える。
fn four() -> tempfile::TempDir {
    let dir = repo(&[new("最初", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    for n in ["1", "2", "3", "4"] {
        fs::write(p.join(format!("{n}.txt")), "a\n").unwrap();
        if n == "4" {
            fs::write(p.join("3.txt"), "b\n").unwrap();
        }
        git(p, &["add", "."]);
        git(p, &["commit", "-qm", n]);
    }
    dir
}

fn subjects(p: &Path) -> String {
    text_of(p, &["log", "--format=%s"]).replace('\n', " ")
}

/// `rev` から上を整理する画面を開く。
async fn open(ui: &mut Ui, p: &Path, rev: &str) -> Result<()> {
    let hash = text_of(p, &["rev-parse", rev]).trim().to_string();
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_tidy(hash, window, cx))
    });
    wait_done(ui).await?;
    ui.sleep(50).await;
    ensure!(ui.tab(|t, _| t.is_tidying()), "整理の画面が開かない");
    Ok(())
}

/// 画面の上から順の件名。
fn order(ui: &mut Ui) -> String {
    ui.tab(|t, _| {
        let rows = &t.tidy.as_ref().unwrap().rows;
        rows.iter().map(|r| r.commit.subject.as_str()).collect()
    })
}

fn act(ui: &mut Ui, row: usize, act: Act) {
    ui.app(|app, window, cx| {
        app.active_tab().unwrap().clone().update(cx, |t, cx| {
            let hash = t.tidy.as_ref().unwrap().rows[row].commit.hash.clone();
            t.set_act(&hash, act, window, cx)
        })
    });
    ui.draw();
}

fn mouse(ui: &mut Ui, event: PlatformInput) {
    ui.with(|w, cx| w.dispatch_event(event, cx));
    ui.draw();
}

/// `from` 行目のつまみを、`to` 行目の真ん中を少し過ぎるまで動かして放す。
fn drag(ui: &mut Ui, from: usize, to: usize) -> Result<()> {
    let row = |ui: &mut Ui, i| ui.tab(|t, _| t.tidy.as_ref().unwrap().row_bounds(i));
    let a = row(ui, from).context("行がない")?;
    let b = row(ui, to).context("行がない")?;
    let x = a.left() + px(22.);
    let past = if to < from { px(-4.) } else { px(4.) };
    let (start, end) = (a.center().y, b.center().y + past);
    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
    mouse(
        ui,
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: point(x, start),
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
    );
    for step in 1..=10 {
        let y = start + (end - start) * (step as f32 / 10.);
        mouse(
            ui,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(x, y),
                pressed_button: Some(button),
                modifiers,
            }),
        );
    }
    mouse(
        ui,
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: point(x, end),
            modifiers,
            click_count: 1,
        }),
    );
    Ok(())
}

async fn confirm(ui: &mut Ui) -> Result<()> {
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.confirm_tidy(window, cx))
    });
    wait_dialog(ui).await
}

pub(in crate::ui) async fn tidying_rearranges_and_can_be_undone(cx: &AsyncApp) -> Result<()> {
    let dir = four();
    let p = dir.path();
    fs::write(p.join("1.txt"), "書きかけ\n").unwrap();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let before = text_of(p, &["rev-parse", "HEAD"]);
    open(&mut ui, p, "HEAD~3").await?;
    ensure!(order(&mut ui) == "4321");

    // つまみで動かす。放したあとの動きでは変わらない
    drag(&mut ui, 3, 1)?;
    ensure!(order(&mut ui) == "4132", "{}", order(&mut ui));
    drag(&mut ui, 1, 3)?;
    ensure!(order(&mut ui) == "4321", "{}", order(&mut ui));
    ensure!(ui.tab(|t, _| t.tidy.as_ref().unwrap().grabbed.is_none()));

    // いちばん下は、まとめる先がないので「そのまま」に戻る
    act(&mut ui, 3, Act::Fold);
    ensure!(ui.tab(|t, _| t.tidy.as_ref().unwrap().rows[3].act) == Act::Keep);

    // 3 を 2 にまとめ、4 のメッセージを直し、1 を消す
    act(&mut ui, 1, Act::Fold);
    act(&mut ui, 3, Act::Drop);
    act(&mut ui, 0, Act::Reword);
    let message = "-- 直した件名\n\n本文 1\n本文 2";
    ui.app(|app, window, cx| {
        app.active_tab().unwrap().clone().update(cx, |t, cx| {
            let m = t.tidy.as_ref().unwrap().rows[0].message.clone().unwrap();
            m.update(cx, |m, cx| m.set_value(message, window, cx));
        })
    });
    // 変えたものがあるときの Esc では、消さない
    ui.tab(|t, cx| t.dismiss(cx));
    ensure!(ui.tab(|t, _| t.is_tidying()), "Esc で消えた");
    // ほかの操作は始めない
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.fetch(window, cx))
    });
    ensure!(ui.tab(|t, _| t.busy.is_none()), "ほかの操作が動いた");

    // キャンセルすると、何も変わらず編集に戻る
    confirm(&mut ui).await?;
    ui.press("escape");
    ui.sleep(100).await;
    ensure!(ui.tab(|t, _| t.is_tidying()) && text_of(p, &["rev-parse", "HEAD"]) == before);
    // 1.txt の書きかけは、1 を消すとぶつかるので、消さない並びにする
    act(&mut ui, 3, Act::Keep);
    confirm(&mut ui).await?;
    agree(&mut ui).await?;
    ensure!(!ui.tab(|t, _| t.is_tidying()), "終わっても閉じない");
    ensure!(subjects(p) == "-- 直した件名 2 1 最初 ", "{}", subjects(p));
    ensure!(text_of(p, &["log", "-1", "--format=%B"]).trim() == message);
    ensure!(fs::read_to_string(p.join("1.txt"))? == "書きかけ\n");

    // 「元に戻す」で、整理する前に戻る
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_undo(window, cx))
    });
    wait_dialog(&mut ui).await?;
    agree(&mut ui).await?;
    ensure!(
        text_of(p, &["rev-parse", "HEAD"]) == before,
        "整理する前に戻らない"
    );
    ensure!(fs::read_to_string(p.join("1.txt"))? == "書きかけ\n");
    Ok(())
}

pub(in crate::ui) async fn stopped_tidy_offers_a_way_out(cx: &AsyncApp) -> Result<()> {
    let dir = four();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let before = text_of(p, &["rev-parse", "HEAD"]);
    // 4 は 3 のファイルを変えているので、3 の下へ動かすとぶつかる
    let stop = async |ui: &mut Ui| -> Result<()> {
        open(ui, p, "HEAD~3").await?;
        drag(ui, 0, 1)?;
        ensure!(order(ui) == "3421", "{}", order(ui));
        confirm(ui).await?;
        agree(ui).await?;
        let (at, going, selected) = ui.tab(|t, _| {
            let at = t.tidy_progress.as_ref().map(|t| t.at.clone());
            (at, t.in_progress, t.selection.clone())
        });
        ensure!(
            matches!(&at, Some(TidyAt::Stopped { subject, .. }) if subject == "4"),
            "{at:?}"
        );
        ensure!(going == Some(InProgress::Rebase) && selected == Some(Selection::Uncommitted));
        Ok(())
    };
    stop(&mut ui).await?;
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_abort_in_progress(window, cx))
    });
    wait_dialog(&mut ui).await?;
    agree(&mut ui).await?;
    ensure!(text_of(p, &["rev-parse", "HEAD"]) == before, "戻らない");
    ensure!(text_of(p, &["status", "--porcelain"]).is_empty());
    ensure!(ui.tab(|t, _| t.tidy_progress.is_none() && t.in_progress.is_none()));

    // 解決して続ける
    stop(&mut ui).await?;
    fs::write(p.join("3.txt"), "a\n").unwrap();
    git(p, &["add", "."]);
    ui.reload().await?;
    for _ in 0..2 {
        ui.app(|app, window, cx| {
            let tab = app.active_tab().unwrap().clone();
            tab.update(cx, |t, cx| t.continue_in_progress(window, cx))
        });
        wait_done(&mut ui).await?;
        if ui.tab(|t, _| t.tidy_progress.is_none()) {
            break;
        }
        fs::write(p.join("3.txt"), "a\n").unwrap();
        git(p, &["add", "."]);
        ui.reload().await?;
    }
    ensure!(ui.tab(|t, _| t.tidy_progress.is_none()), "終わらない");
    ensure!(subjects(p) == "3 4 2 1 最初 ", "{}", subjects(p));
    Ok(())
}

pub(in crate::ui) async fn tidying_guards_published_and_moved(cx: &AsyncApp) -> Result<()> {
    let dir = four();
    let p = dir.path();
    // 2 までをプッシュしたことにする
    git(p, &["update-ref", "refs/remotes/origin/main", "HEAD~2"]);
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    open(&mut ui, p, "HEAD~3").await?;
    ensure!(order(&mut ui) == "43", "プッシュ済みまで触れる");
    ui.tab(|t, cx| t.open_published(cx));
    ensure!(order(&mut ui) == "4321");
    act(&mut ui, 3, Act::Drop);
    let before = text_of(p, &["rev-parse", "HEAD"]);
    confirm(&mut ui).await?;
    // 「ほかの人に影響することを確かめました」を選ぶまで、始まらない
    ui.sleep(100).await;
    for _ in 0..4 {
        ui.press("enter");
    }
    ui.sleep(300).await;
    ensure!(
        text_of(p, &["rev-parse", "HEAD"]) == before,
        "確かめずに始まった"
    );
    ui.press("escape");
    ui.sleep(100).await;
    ensure!(!ui.with(|w, cx| w.has_active_dialog(cx)));

    // 外でブランチが動いたら、古い並びのまま始めない
    git(p, &["commit", "-q", "--allow-empty", "-m", "外で足した"]);
    ui.reload().await?;
    let (open_now, told) = ui.tab(|t, _| (t.is_tidying(), t.tidy_closed));
    if open_now || !told {
        bail!("外の変更に気づかない: {open_now} {told}");
    }
    ensure!(subjects(p).starts_with("外で足した 4 3"));
    Ok(())
}

async fn ask_undo(ui: &mut Ui) -> Result<()> {
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_undo(window, cx))
    });
    wait_dialog(ui).await?;
    agree(ui).await
}

/// 絞り込んだまま「元に戻す」と「コミットの整理」をしても、絞り込みと表示が食い違わない。
pub(in crate::ui) async fn filter_stays_through_undo_and_tidy(cx: &AsyncApp) -> Result<()> {
    // main ← 予約（1 から 3）← 予約-色 と、main ← 地図。今いるのは予約
    let dir = repo(&[new("土台", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    let commit = |subject: &str| {
        fs::write(p.join(format!("{subject}.txt")), "a\n").unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-qm", subject]);
    };
    git(p, &["switch", "-qc", "地図"]);
    commit("地図の作業");
    git(p, &["switch", "-qc", "予約", "main"]);
    for n in ["1", "2", "3"] {
        commit(n);
    }
    git(p, &["switch", "-qc", "予約-色"]);
    commit("色の作業");
    git(p, &["switch", "-q", "予約"]);
    let head = |p: &Path| text_of(p, &["rev-parse", "HEAD"]);
    let before = head(p);

    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let label = |ui: &mut Ui, name: &str| {
        ui.tab(|t, _| t.refs.branches().find(|l| l.name == name).cloned().unwrap())
    };
    let shown = |ui: &mut Ui| -> Vec<String> {
        ui.tab(|t, _| {
            let view = t.filter.view().expect("絞り込みの結果がない");
            view.shown.into_iter().map(|e| e.name).collect()
        })
    };
    let has =
        |ui: &mut Ui, subject: &str| ui.tab(|t, _| t.commits.iter().any(|c| c.subject == subject));
    let base = label(&mut ui, "予約");
    ui.tab(|t, cx| t.show_related_branches(&base, cx));
    ui.reload().await?;
    let family = ["main", "予約", "予約-色"];
    ensure!(shown(&mut ui) == family, "{:?}", shown(&mut ui));

    // 整理。隠れているブランチは出てこず、整理したコミットが一覧に出る
    open(&mut ui, p, "HEAD~2").await?;
    ensure!(order(&mut ui) == "321");
    act(&mut ui, 1, Act::Fold);
    confirm(&mut ui).await?;
    agree(&mut ui).await?;
    ensure!(subjects(p) == "3 1 土台 ", "{}", subjects(p));
    let tidied = head(p);
    ensure!(shown(&mut ui) == family, "{:?}", shown(&mut ui));
    ensure!(!has(&mut ui, "地図の作業") && has(&mut ui, "色の作業"));
    let listed = |ui: &mut Ui, hash: &str| ui.tab(|t, _| t.index_of.contains_key(hash.trim()));
    ensure!(listed(&mut ui, &tidied), "整理したコミットが出ない");

    // 元に戻す
    ask_undo(&mut ui).await?;
    ensure!(head(p) == before && listed(&mut ui, &before) && !listed(&mut ui, &tidied));
    ensure!(shown(&mut ui) == family && !has(&mut ui, "地図の作業"));

    // 見ている系統のブランチを消して戻すと、元どおり一覧に出る
    ui.tab(|t, _| {
        let what = Kind::DeleteBranch {
            name: "予約-色".into(),
        };
        t.repo
            .recorded(what, |r| r.run(["branch", "-qD", "予約-色"]).map(drop))
    })?;
    ui.reload().await?;
    ensure!(shown(&mut ui) == ["main", "予約"], "{:?}", shown(&mut ui));
    ask_undo(&mut ui).await?;
    ensure!(shown(&mut ui) == family, "{:?}", shown(&mut ui));

    // 今のブランチを隠しているとき。見えているのは別のブランチなので、そこからは整理できない
    let map = label(&mut ui, "地図");
    ui.tab(|t, cx| t.show_only_branch(&map, cx));
    ui.reload().await?;
    ensure!(!listed(&mut ui, &before) && has(&mut ui, "地図の作業"));
    let hash = map.target.clone();
    ui.app(|app, window, cx| {
        let tab = app.active_tab().unwrap().clone();
        tab.update(cx, |t, cx| t.ask_tidy(hash, window, cx))
    });
    wait_dialog(&mut ui).await?;
    ensure!(!ui.tab(|t, _| t.is_tidying()));
    ui.press("escape");
    ui.sleep(100).await;

    // 隠れたブランチでの操作も、絞り込みを変えずに戻せる
    let what = Kind::Commit {
        subject: "隠れたまま".into(),
    };
    fs::write(p.join("x.txt"), "x\n")?;
    git(p, &["add", "."]);
    ui.tab(|t, _| {
        t.repo
            .recorded(what, |r| r.run(["commit", "-qm", "隠れたまま"]).map(drop))
    })?;
    ui.reload().await?;
    ask_undo(&mut ui).await?;
    ensure!(head(p) == before, "隠れたブランチが戻らない");
    ensure!(text_of(p, &["diff", "--cached", "--name-only"]) == "x.txt\n");
    ensure!(ui.tab(|t, _| t.filter.only() == Some("地図")));
    ensure!(!listed(&mut ui, &before) && has(&mut ui, "地図の作業"));
    Ok(())
}
