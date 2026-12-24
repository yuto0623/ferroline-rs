//! 表示するブランチの絞り込みを、本物の画面と git で動かすテスト。`file_list_ui_tests` から呼ぶ。

use std::path::Path;

use anyhow::{Result, ensure};
use gpui_kit::*;

use super::search_ui_tests::{Ui, git, new, repo};
use crate::git::RefLabel;
use crate::ui::repo_view::Selection;

fn commit(dir: &Path, subject: &str) {
    git(dir, &["commit", "-q", "--allow-empty", "-m", subject]);
}

/// 共通の 2 件から main・機能/予約・fix に分かれたリポジトリ。今いるのは main。
fn branches() -> tempfile::TempDir {
    let dir = repo(&[new("土台 1", 0), new("土台 2", 1)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    for (branch, subject) in [("機能/予約", "予約の画面"), ("fix", "直し")] {
        git(p, &["switch", "-q", "-c", branch, "main"]);
        commit(p, subject);
    }
    git(p, &["switch", "-q", "main"]);
    commit(p, "main の先頭");
    dir
}

fn label(ui: &mut Ui, name: &str) -> RefLabel {
    let full = format!("refs/heads/{name}");
    ui.tab(|t, _| t.refs.find(&full).cloned().unwrap())
}

async fn toggle(ui: &mut Ui, name: &str) -> Result<()> {
    let l = label(ui, name);
    ui.tab(|t, cx| {
        t.load_started = true;
        t.toggle_branch(&l, cx)
    });
    ui.settle().await
}

/// 一覧に出ている件名（並べ替えたもの）。
fn subjects(ui: &mut Ui) -> Vec<String> {
    let mut all = ui.tab(|t, _| {
        let all = t.commits.iter().map(|c| c.subject.clone());
        all.collect::<Vec<_>>()
    });
    all.sort();
    all
}

fn sorted(mut v: Vec<&str>) -> Vec<String> {
    v.sort();
    v.into_iter().map(str::to_string).collect()
}

fn refs_of(dir: &Path) -> Vec<u8> {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(["for-each-ref"])
        .output();
    out.unwrap().stdout
}

pub(super) async fn hiding_branches_changes_only_the_list(cx: &AsyncApp) -> Result<()> {
    let dir = branches();
    let before = refs_of(dir.path());
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let all = sorted(vec![
        "土台 1",
        "土台 2",
        "予約の画面",
        "直し",
        "main の先頭",
    ]);
    ensure!(subjects(&mut ui) == all);

    // 隠したブランチだけにあるコミットが消え、共通のコミットは残る。選択は変わらない
    toggle(&mut ui, "fix").await?;
    ensure!(subjects(&mut ui) == sorted(vec!["土台 1", "土台 2", "予約の画面", "main の先頭"]));
    ensure!(ui.selected().as_deref() == Some("main の先頭"));

    // 1 本だけ。見えなくなった選択は、そのブランチの先頭へ移る
    let l = label(&mut ui, "機能/予約");
    ui.tab(|t, cx| {
        t.load_started = true;
        t.show_only_branch(&l, cx)
    });
    ui.settle().await?;
    ensure!(subjects(&mut ui) == sorted(vec!["土台 1", "土台 2", "予約の画面"]));
    ensure!(
        ui.selected().as_deref() == Some("予約の画面"),
        "{:?}",
        ui.selected()
    );

    ui.tab(|t, cx| {
        t.load_started = true;
        t.show_all_branches(cx)
    });
    ui.settle().await?;
    ensure!(subjects(&mut ui) == all);
    ensure!(refs_of(dir.path()) == before, "ブランチが変わった");
    Ok(())
}

pub(super) async fn hiding_the_current_branch_keeps_the_app_usable(cx: &AsyncApp) -> Result<()> {
    let dir = branches();
    std::fs::write(dir.path().join("メモ.txt"), "x")?;
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    toggle(&mut ui, "main").await?;
    ensure!(!subjects(&mut ui).contains(&"main の先頭".to_string()));
    let head = ui.tab(|t, _| t.refs.head_branch.clone());
    ensure!(head.as_deref() == Some("main"));
    // 未コミットの変更の行は残る
    ui.tab(|t, cx| t.select_row(0, cx));
    ensure!(ui.tab(|t, _| matches!(t.selection, Some(Selection::Uncommitted))));
    // 全部隠しても落ちない
    toggle(&mut ui, "fix").await?;
    toggle(&mut ui, "機能/予約").await?;
    ensure!(subjects(&mut ui).is_empty(), "{:?}", subjects(&mut ui));
    // 隠したブランチへ飛ぶと、表示に戻して先頭を選ぶ
    ui.tab(|t, cx| {
        t.load_started = true;
        t.show_branch("fix", cx)
    });
    ui.settle().await?;
    ensure!(
        ui.selected().as_deref() == Some("直し"),
        "{:?}",
        ui.selected()
    );
    ensure!(ui.tab(|t, _| t.filter.hides_name("main") && !t.filter.hides_name("fix")));
    Ok(())
}

pub(super) async fn filter_follows_vanished_and_renamed_branches(cx: &AsyncApp) -> Result<()> {
    let dir = branches();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let l = label(&mut ui, "fix");
    ui.tab(|t, cx| {
        t.load_started = true;
        t.show_only_branch(&l, cx)
    });
    ui.settle().await?;
    // 外で消えたら、すべて表示に戻る
    git(dir.path(), &["branch", "-q", "-D", "fix"]);
    ui.reload().await?;
    ensure!(!ui.tab(|t, _| t.filter.is_active()));
    ensure!(subjects(&mut ui).len() == 4);
    // 隠したブランチが消えたら、同じ名前で作り直しても隠さない
    toggle(&mut ui, "機能/予約").await?;
    git(dir.path(), &["branch", "-q", "-D", "機能/予約"]);
    ui.reload().await?;
    git(dir.path(), &["branch", "機能/予約"]);
    ui.reload().await?;
    ensure!(!ui.tab(|t, _| t.filter.is_active()));
    Ok(())
}

pub(super) async fn search_skips_hidden_branches(cx: &AsyncApp) -> Result<()> {
    let dir = branches();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ui.search("直し");
    ensure!(ui.current().2 == 1);
    toggle(&mut ui, "fix").await?;
    ensure!(ui.current().2 == 0, "隠したコミットに当たった");
    // ブランチ名でも当てない
    ui.search("fix");
    ensure!(ui.current().2 == 0);
    toggle(&mut ui, "fix").await?;
    ensure!(ui.current().2 == 1, "表示に戻しても当たらない");
    Ok(())
}

pub(super) async fn filter_is_remembered_per_repository(cx: &AsyncApp) -> Result<()> {
    let (a, b) = (branches(), branches());
    {
        let mut ui = Ui::open(cx, &[&a], 1000).await?;
        toggle(&mut ui, "fix").await?;
        ui.sleep(100).await;
    }
    let mut ui = Ui::open(cx, &[&a], 1000).await?;
    ensure!(ui.tab(|t, _| t.filter.hides_name("fix")), "覚えていない");
    ensure!(!subjects(&mut ui).contains(&"直し".to_string()));
    let mut ui = Ui::open(cx, &[&b], 1000).await?;
    ensure!(
        !ui.tab(|t, _| t.filter.is_active()),
        "別のリポジトリにも効いた"
    );
    Ok(())
}
