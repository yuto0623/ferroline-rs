//! プルリクエストを、本物の画面と git、身代わりの `gh` で動かすテスト。`file_list_ui_tests` から
//! 呼ぶ。GitHub にはつながず、本物の `gh` も動かさない。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::*;
use serde_json::{Value, json};

use super::places_ui_tests::{act, wait_for};
use super::search_ui_tests::{Ui, git, new, repo};
use super::undo_ui_tests::{agree, closes_without_running, dialog_open, text_of};
use crate::ui::SettingsGlobal;
use crate::ui::pulls::{GhAt, Note, PullItem, ask_turn_on};
use crate::ui::repo_view::Selection;

/// 一時フォルダに置いた、身代わりの `gh`。
struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    fn new(cx: &AsyncApp) -> Result<Fake> {
        let exe = std::env::current_exe()?;
        let mut above = exe.ancestors().map(|d| d.join("examples/fake_gh.exe"));
        let built = above.find(|p| p.is_file());
        let built = built.context("先に cargo build --example fake_gh")?;
        let dir = tempfile::tempdir()?;
        let gh = dir.path().join("gh.exe");
        fs::copy(built, &gh)?;
        fs::create_dir(dir.path().join("fake_gh"))?;
        cx.update(|cx| cx.set_global(GhAt(gh)));
        Ok(Fake { dir })
    }
    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join("fake_gh").join(name)
    }
    fn put(&self, name: &str, body: impl ToString) {
        fs::write(self.at(name), body.to_string()).unwrap();
    }
    fn calls(&self) -> usize {
        fs::read_to_string(self.at("calls.log")).map_or(0, |s| s.lines().count())
    }
}

/// GitHub の代わりの、手元のフォルダ。main が 3 件、feature/x（#24）が 2 件進んでいて、
/// #21 はほかの人のリポジトリから来ている。
struct Site {
    dir: tempfile::TempDir,
    _server: tempfile::TempDir,
    head: String,
    base: String,
    forked: String,
}

fn hash(p: &Path, rev: &str) -> String {
    text_of(p, &["rev-parse", rev]).trim().to_string()
}

fn site() -> Site {
    let dir = repo(&[new("c0", 0), new("c1", 1), new("c2", 2)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    let base = hash(p, "HEAD");
    let commit = |name: &str| {
        fs::write(p.join(name), name).unwrap();
        git(p, &["add", "-A"]);
        git(p, &["commit", "-qm", name]);
    };
    git(p, &["switch", "-qc", "feature/x"]);
    commit("x1.txt");
    commit("x2.txt");
    let head = hash(p, "HEAD");
    git(p, &["switch", "-q", "main"]);
    let server = tempfile::tempdir().unwrap();
    let s = server.path().to_str().unwrap().replace('\\', "/");
    git(p, &["clone", "-q", "--bare", ".", &s]);
    // ほかの人のコミットは、手元には置かない
    git(p, &["switch", "-qc", "tmp"]);
    commit("fork.txt");
    let forked = hash(p, "HEAD");
    git(p, &["push", "-q", &s, "HEAD:refs/pull/21/head"]);
    git(p, &["switch", "-q", "main"]);
    git(p, &["branch", "-qD", "tmp"]);
    git(p, &["reflog", "expire", "--expire=now", "--all"]);
    git(p, &["prune", "--expire=now"]);
    let url = "https://github.com/example-org/yoyaku-site.git";
    git(p, &["remote", "add", "origin", url]);
    git(p, &["config", &format!("url.{s}.insteadOf"), url]);
    git(p, &["fetch", "-q", "origin"]);
    Site {
        dir,
        _server: server,
        head,
        base,
        forked,
    }
}

fn node(number: u64, title: &str, head: &str, commit: &str, base: &str, fork: bool) -> Value {
    json!({
        "number": number, "title": title, "isDraft": false,
        "updatedAt": "2026-06-21T00:00:00Z", "headRefName": head, "headRefOid": commit,
        "baseRefName": "main", "baseRefOid": base, "isCrossRepository": fork,
        "headRepositoryOwner": {"login": "someone"},
        "author": {"login": "lina-demo", "name": "Lina Berg"},
        "statusCheckRollup": {"state": "SUCCESS", "contexts": {"totalCount": 1, "nodes": [
            {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "SUCCESS"}]}}
    })
}

fn answer(fake: &Fake, s: &Site) {
    let all = [
        node(24, "x を足す", "feature/x", &s.head, &s.base, false),
        node(21, "$(calc) を直す", "main", &s.forked, &s.base, true),
    ];
    let viewer = json!({"login": "aoki-demo"});
    fake.put(
        "list.json",
        json!({"data": {"viewer": viewer, "repository": {"pullRequests": {"totalCount": 2, "nodes": all}}}}),
    );
    for mut one in all {
        one["bodyText"] = json!("説明");
        one["state"] = json!("OPEN");
        let name = format!("{}.json", one["number"]);
        fake.put(
            &name,
            json!({"data": {"viewer": viewer, "repository": {"pullRequest": one}}}),
        );
    }
}

fn turn(ui: &mut Ui, on: bool) {
    ui.with(|_, cx| cx.global_mut::<SettingsGlobal>().0.remote.pull_requests = on);
    ui.app(|app, _, cx| app.pulls_changed(cx));
}

fn items(ui: &mut Ui) -> Vec<PullItem> {
    ui.tab(|t, _| t.pull_items())
}

async fn wait_list(ui: &mut Ui) -> Result<()> {
    wait_for(ui, "一覧を読んだ状態", |t| t.pull_count() == 2).await
}

pub(super) async fn pulls_are_silent_until_turned_on(cx: &AsyncApp) -> Result<()> {
    let fake = Fake::new(cx)?;
    let s = site();
    answer(&fake, &s);
    let mut ui = Ui::open(cx, &[&s.dir], 1000).await?;
    ensure!(
        !ui.with(|_, cx| cx.global::<SettingsGlobal>().0.remote.pull_requests),
        "初めからオンになっている"
    );
    // 読み直しても、タブを選び直しても、確認を出しても、オンにするまでは起動しない
    ui.reload().await?;
    ui.app(|app, w, cx| app.activate(0, w, cx));
    ui.tab(|t, cx| t.check_pulls(true, cx));
    let ask = |w: &mut Window, cx: &mut App| {
        ask_turn_on(vec!["example-org/yoyaku-site".into()], w, cx, |cx| {
            cx.global_mut::<SettingsGlobal>().0.remote.pull_requests = true;
        })
    };
    ui.with(ask);
    ui.sleep(200).await;
    ensure!(dialog_open(&mut ui));
    closes_without_running(&mut ui, "escape").await?;
    ui.sleep(300).await;
    ensure!(fake.calls() == 0, "オフなのに gh を起動した");
    ensure!(!ui.with(|_, cx| cx.global::<SettingsGlobal>().0.remote.pull_requests));

    ui.with(ask);
    ui.sleep(200).await;
    ui.press("tab");
    ui.press("enter");
    ensure!(ui.with(|_, cx| cx.global::<SettingsGlobal>().0.remote.pull_requests));
    ui.app(|app, _, cx| app.pulls_changed(cx));
    wait_list(&mut ui).await?;
    ensure!(fake.calls() == 1);
    // 読んだばかりなら、読み直しやタブの切り替えでは問い合わせない
    ui.reload().await?;
    ui.app(|app, w, cx| app.activate(0, w, cx));
    ui.sleep(200).await;
    ensure!(fake.calls() == 1, "何度も問い合わせている");

    // オフにすると、選んでいたものも、読んだものも消える
    ui.tab(|t, cx| t.show_pull(24, cx));
    turn(&mut ui, false);
    ensure!(ui.tab(|t, _| t.selection.is_none() && t.pull_count() == 0));
    let before = fake.calls();
    ui.tab(|t, cx| {
        t.check_pulls(true, cx);
        t.show_pull(24, cx);
    });
    ui.sleep(300).await;
    ensure!(fake.calls() == before, "オフにしたあとに gh を起動した");
    Ok(())
}

pub(super) async fn pulls_show_and_open(cx: &AsyncApp) -> Result<()> {
    let fake = Fake::new(cx)?;
    let s = site();
    answer(&fake, &s);
    let p = s.dir.path();
    let mut ui = Ui::open(cx, &[&s.dir], 1000).await?;
    turn(&mut ui, true);
    wait_list(&mut ui).await?;
    ensure!(
        items(&mut ui)
            == [
                PullItem::Note(Note::Account),
                PullItem::Pull(0),
                PullItem::Pull(1)
            ]
    );
    // 選ぶと、含まれるコミットに色が付き、変更ファイルが出る。差分も開ける
    ui.tab(|t, cx| t.show_pull(24, cx));
    wait_for(&mut ui, "変更ファイルが出た状態", |t| {
        t.detail.is_some()
    })
    .await?;
    let (picked, files) = ui.tab(|t, cx| {
        let Some(Selection::Pull { hashes, .. }) = &t.selection else {
            return (0, Vec::new());
        };
        let picked = hashes.len();
        let files = t.detail.as_ref().unwrap().files.clone();
        t.open_commit_file(&files[0], cx);
        (picked, files)
    });
    let names: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
    ensure!(
        picked == 2 && names == ["x1.txt", "x2.txt"],
        "{picked} {names:?}"
    );
    wait_for(&mut ui, "差分が出た状態", |t| t.diff.is_some()).await?;
    // 読み直しても選んだまま。ふつうのコミットを選ぶと外れる
    ui.reload().await?;
    ensure!(ui.tab(|t, _| matches!(t.selection, Some(Selection::Pull { number: 24, .. }))));
    ui.tab(|t, cx| t.select_row(0, cx));
    ensure!(ui.tab(|t, _| matches!(t.selection, Some(Selection::Commit(_)))));

    // 手元にないコミットは、取得するまで変更ファイルを出さない
    ui.tab(|t, cx| t.show_pull(21, cx));
    ui.sleep(800).await;
    ensure!(
        ui.tab(|t, _| t.detail.is_none() && t.pull_missing()),
        "ないはずのものが出ている"
    );
    act(&mut ui, |t, w, cx| t.fetch_shown_pull(w, cx));
    ensure!(ui.tab(|t, _| t.busy.is_some()));
    wait_for(&mut ui, "取得した状態", |t| t.busy.is_none()).await?;
    ensure!(
        !ui.tab(|t, _| t.pull_missing()),
        "取得したのに「ない」と出ている"
    );
    wait_for(&mut ui, "変更ファイルが出た状態", |t| {
        t.detail.is_some()
    })
    .await?;
    ensure!(!text_of(p, &["for-each-ref"]).contains("pr-21"));

    // キャンセルでは何も起きない。「開く」で、名前のぶつからないブランチに切り替わる
    wait_for(&mut ui, "落ち着いた状態", |t| {
        t.busy.is_none() && !t.loading
    })
    .await?;
    act(&mut ui, |t, w, cx| t.ask_open_pull(21, w, cx));
    ui.sleep(100).await;
    closes_without_running(&mut ui, "escape").await?;
    act(&mut ui, |t, w, cx| t.ask_open_pull(21, w, cx));
    ui.sleep(100).await;
    ensure!(dialog_open(&mut ui));
    agree(&mut ui).await?;
    let now = text_of(p, &["branch", "--show-current"]);
    ensure!(now.trim() == "pr-21", "{now}");
    ensure!(hash(p, "HEAD") == s.forked && hash(p, "main") == s.base);
    // 「元に戻す」で戻れる
    ensure!(ui.tab(|t, _| t.undo_log.records.len()) == 1);
    Ok(())
}

pub(super) async fn pulls_say_what_is_wrong(cx: &AsyncApp) -> Result<()> {
    let fake = Fake::new(cx)?;
    let s = site();
    answer(&fake, &s);
    fake.put("error.txt", "4\nplease run:  gh auth login");
    let mut ui = Ui::open(cx, &[&s.dir], 1000).await?;
    turn(&mut ui, true);
    let trouble = PullItem::Note(Note::Trouble);
    for _ in 0..200 {
        if items(&mut ui) == [trouble] {
            break;
        }
        ui.sleep(50).await;
    }
    ensure!(items(&mut ui) == [trouble]);
    // 失敗したまま、くり返し問い合わせない
    ui.reload().await?;
    ui.sleep(200).await;
    ensure!(fake.calls() == 1, "{} 回", fake.calls());
    // 直ってから、もう一度試せる
    fs::remove_file(fake.at("error.txt"))?;
    ui.tab(|t, cx| t.check_pulls(true, cx));
    wait_list(&mut ui).await?;
    // 読めなくなっても、前に読んだものは残す
    fake.put("error.txt", "1\nerror connecting to api.github.com");
    ui.tab(|t, cx| t.check_pulls(true, cx));
    for _ in 0..200 {
        if items(&mut ui).contains(&trouble) {
            break;
        }
        ui.sleep(50).await;
    }
    ensure!(items(&mut ui).len() == 4, "{:?}", items(&mut ui));

    // 待っている間に、オフにすれば止まる
    fs::remove_file(fake.at("error.txt"))?;
    fake.put("wait.txt", 60_000);
    let before = fake.calls();
    ui.tab(|t, cx| t.check_pulls(true, cx));
    for _ in 0..200 {
        if fake.calls() > before {
            break;
        }
        ui.sleep(50).await;
    }
    turn(&mut ui, false);
    let gh = fake.dir.path().join("gh.exe");
    let mut gone = false;
    for _ in 0..100 {
        ui.sleep(50).await;
        gone = fs::remove_file(&gh).is_ok();
        if gone {
            break;
        }
    }
    ensure!(gone, "gh が動いたまま");

    // GitHub でなければ、そう出す。gh は起動しない
    turn(&mut ui, true);
    let p = s.dir.path();
    git(
        p,
        &[
            "remote",
            "set-url",
            "origin",
            "https://gitlab.example.com/a/b.git",
        ],
    );
    ui.reload().await?;
    ui.app(|app, _, cx| app.pulls_changed(cx));
    ensure!(items(&mut ui) == [PullItem::Note(Note::NotGitHub)]);
    turn(&mut ui, false);
    Ok(())
}
