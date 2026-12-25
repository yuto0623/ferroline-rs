//! つながりのあるブランチだけの表示を、本物の画面と git で動かすテスト。
//! `file_list_ui_tests` から呼ぶ。

use std::path::Path;

use anyhow::{Result, ensure};
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use crate::filter::OriginFix;
use crate::git::RefLabel;

fn commit(dir: &Path, subject: &str) {
    git(dir, &["commit", "-q", "--allow-empty", "-m", subject]);
}

/// main ← 予約 ← 予約-色 と、main ← 地図。今いるのは予約。
fn family() -> tempfile::TempDir {
    let dir = repo(&[new("土台", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    for (branch, from) in [("予約", "main"), ("予約-色", "予約"), ("地図", "main")] {
        git(p, &["switch", "-q", "-c", branch, from]);
        commit(p, &format!("{branch}の作業"));
    }
    git(p, &["switch", "-q", "予約"]);
    dir
}

fn label(ui: &mut Ui, name: &str) -> RefLabel {
    ui.tab(|t, _| {
        let mut all = t.refs.labels.iter();
        all.find(|l| l.branch_key() == Some(name)).cloned().unwrap()
    })
}

/// 絞り込みを変えて、読み直しが終わるまで待つ。
async fn change(
    ui: &mut Ui,
    f: impl FnOnce(&mut super::repo_view::RepoView, &mut Context<super::repo_view::RepoView>),
) -> Result<()> {
    ui.tab(|t, cx| {
        t.load_started = true;
        f(t, cx)
    });
    ui.settle().await
}

async fn relate(ui: &mut Ui, name: &str) -> Result<()> {
    let l = label(ui, name);
    change(ui, |t, cx| t.show_related_branches(&l, cx)).await
}

/// 残っているブランチ。サイドバーに並ぶ順。
fn shown(ui: &mut Ui) -> Vec<String> {
    ui.tab(|t, _| {
        let view = t.filter.view().expect("結果がない");
        view.shown.into_iter().map(|e| e.name).collect()
    })
}

fn has(ui: &mut Ui, subject: &str) -> bool {
    ui.tab(|t, _| t.commits.iter().any(|c| c.subject == subject))
}

pub(super) async fn related_branches_only(cx: &AsyncApp) -> Result<()> {
    let dir = family();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    relate(&mut ui, "予約").await?;
    ensure!(
        shown(&mut ui) == ["main", "予約", "予約-色"],
        "{:?}",
        shown(&mut ui)
    );
    ensure!(has(&mut ui, "予約-色の作業") && !has(&mut ui, "地図の作業"));

    // 分かれたものを出さない
    change(&mut ui, |t, cx| t.set_related_children(false, cx)).await?;
    ensure!(shown(&mut ui) == ["main", "予約"]);
    ensure!(!has(&mut ui, "予約-色の作業"));
    change(&mut ui, |t, cx| t.set_related_children(true, cx)).await?;

    // 手で隠した分は、条件とは別に数える。条件で隠れているものは加えられる
    let (color, map) = (label(&mut ui, "予約-色"), label(&mut ui, "地図"));
    change(&mut ui, |t, cx| t.toggle_branch(&color, cx)).await?;
    let hidden = ui.tab(|t, _| {
        let v = t.filter.view().unwrap();
        (v.hidden.len(), v.hidden_by_hand())
    });
    ensure!(hidden == (2, 1), "{hidden:?}");
    change(&mut ui, |t, cx| t.toggle_branch(&map, cx)).await?;
    ensure!(shown(&mut ui) == ["main", "予約", "地図"]);
    ensure!(has(&mut ui, "地図の作業"));

    // 分かれ元を直すと、すぐ変わる。すべて表示に戻しても、直した内容は残る
    change(&mut ui, |t, cx| t.show_all_branches(cx)).await?;
    ensure!(has(&mut ui, "予約-色の作業") && has(&mut ui, "地図の作業"));
    relate(&mut ui, "予約").await?;
    change(&mut ui, |t, cx| {
        let mut f = t.filter.clone();
        f.fix_origin("地図", OriginFix::Child);
        t.set_filter(f, cx)
    })
    .await?;
    ensure!(
        shown(&mut ui) == ["main", "予約", "予約-色", "地図"],
        "{:?}",
        shown(&mut ui)
    );
    change(&mut ui, |t, cx| t.show_all_branches(cx)).await?;
    relate(&mut ui, "地図").await?;
    ensure!(
        shown(&mut ui) == ["main", "予約", "地図"],
        "{:?}",
        shown(&mut ui)
    );
    Ok(())
}

pub(super) async fn related_view_works_with_the_rest(cx: &AsyncApp) -> Result<()> {
    let dir = family();
    let p = dir.path();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;

    // 見ているブランチの先頭を選ぶ。今のブランチが隠れることもある
    relate(&mut ui, "地図").await?;
    ensure!(
        ui.selected().as_deref() == Some("地図の作業"),
        "{:?}",
        ui.selected()
    );
    ensure!(ui.tab(|t, _| t.filter.hides_name("予約")));

    // 検索と、その帯は、残したコミットだけを見る
    ui.search("作業");
    ensure!(ui.current().2 == 1, "{:?}", ui.current());
    relate(&mut ui, "予約").await?;
    ensure!(ui.current().2 == 2, "{:?}", ui.current());

    // 外で変わったら（フェッチやプルのあとと同じ読み直し）、関係を求め直す
    git(p, &["switch", "-q", "-c", "予約-文言", "予約"]);
    commit(p, "文言の作業");
    ui.reload().await?;
    ensure!(
        shown(&mut ui) == ["main", "予約", "予約-文言", "予約-色"],
        "{:?}",
        shown(&mut ui)
    );
    ensure!(has(&mut ui, "文言の作業"));

    // 隠れているブランチへ飛ぶ（「すべてのブランチをプル」の結果から）と、加えて見せる
    change(&mut ui, |t, cx| t.show_branch("地図", cx)).await?;
    ensure!(ui.selected().as_deref() == Some("地図の作業"));
    ensure!(shown(&mut ui).last().is_some_and(|n| n == "地図"));

    // 見ていたブランチが消えたら、すべて表示に戻る
    git(p, &["branch", "-q", "-D", "予約"]);
    ui.reload().await?;
    ensure!(!ui.tab(|t, _| t.filter.is_active()));
    ensure!(has(&mut ui, "地図の作業"));
    Ok(())
}

pub(super) async fn related_view_is_remembered(cx: &AsyncApp) -> Result<()> {
    let dir = family();
    {
        let mut ui = Ui::open(cx, &[&dir], 1000).await?;
        relate(&mut ui, "予約").await?;
        change(&mut ui, |t, cx| t.set_related_children(false, cx)).await?;
        ui.sleep(100).await;
    }
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ensure!(shown(&mut ui) == ["main", "予約"], "{:?}", shown(&mut ui));
    // 隠しているブランチの並びを開いても描ける
    ui.tab(|t, cx| {
        t.hidden_open.insert(crate::related::Left::Unrelated);
        cx.notify();
    });
    ui.draw();
    Ok(())
}

pub(super) async fn detached_head_keeps_the_view(cx: &AsyncApp) -> Result<()> {
    let dir = family();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    relate(&mut ui, "予約").await?;
    git(dir.path(), &["switch", "-q", "--detach", "地図"]);
    ui.reload().await?;
    ensure!(ui.tab(|t, _| t.current_label().is_none()));
    ensure!(shown(&mut ui) == ["main", "予約", "予約-色"]);
    // 切り離した HEAD のコミットは、絞り込んでも見失わない
    ensure!(has(&mut ui, "地図の作業"));
    Ok(())
}

pub(super) async fn active_branches_only(cx: &AsyncApp) -> Result<()> {
    let dir = family();
    let p = dir.path();
    // 「地図」を squash で取り込む
    git(p, &["switch", "-q", "地図"]);
    std::fs::write(p.join("地図.txt"), "x")?;
    git(p, &["add", "."]);
    git(p, &["commit", "-q", "-m", "地図のファイル"]);
    git(p, &["switch", "-q", "main"]);
    git(p, &["merge", "-q", "--squash", "地図"]);
    git(p, &["commit", "-q", "-m", "地図をまとめて取り込む"]);
    git(p, &["switch", "-q", "予約"]);
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    change(&mut ui, |t, cx| t.show_active_branches(cx)).await?;
    // 取り込み済みと分かるのは少しあと。それまでも画面は使える
    for _ in 0..200 {
        ui.sleep(50).await;
        if ui.tab(|t, _| !t.loading && t.filter.hides_name("地図")) {
            break;
        }
    }
    ensure!(
        shown(&mut ui).len() == 3 && !shown(&mut ui).contains(&"地図".into()),
        "{:?}",
        shown(&mut ui)
    );
    ensure!(!has(&mut ui, "地図の作業") && has(&mut ui, "地図をまとめて取り込む"));

    // 自分の分だけ。だれのものでもないメールアドレスなら、main と今のブランチだけが残る
    git(p, &["config", "user.email", "nobody@example.com"]);
    change(&mut ui, |t, cx| t.set_active(14, true, cx)).await?;
    ensure!(shown(&mut ui) == ["main", "予約"], "{:?}", shown(&mut ui));
    for left in [crate::related::Left::Merged, crate::related::Left::Others] {
        ui.tab(|t, _| t.hidden_open.insert(left));
    }
    ui.draw();
    change(&mut ui, |t, cx| t.show_all_branches(cx)).await?;
    ensure!(has(&mut ui, "地図の作業"));
    Ok(())
}
