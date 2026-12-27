//! ツールバーの並びを、本物の画面で確かめるテスト。`file_list_ui_tests` からまとめて呼ぶ。
//!
//! 件数・札・ブランチ名・窓の幅・画面の拡大率を変えて、ボタンが動かないこと、はみ出さないこと、
//! 重ならないことを、並べ終えた位置（`toolbar::probe`）で見る。

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::*;

use crate::git::pull_all::{BranchResult, FetchFailure, Hold, Outcome, PullAllReport};
use crate::text;
use crate::ui::repo_view::RepoView;
use crate::ui::search_ui_tests::{Ui, git, new, repo};
use crate::ui::toolbar::probe;
use crate::ui::undo_ui_tests::{closes_without_running, dialog_open, wait_dialog};

const LONG: &str = "feature/checkout-coupon-expiry-notice-mail-for-members-and-guests";
const TOOLS: [&str; 7] = [
    "fetch",
    "pull",
    "pull-menu",
    "push",
    "branch",
    "stash",
    "undo",
];

type Places = HashMap<&'static str, Bounds<Pixels>>;

/// 並べ直して、位置を取る。検索欄の場所は次の描画で決まるので、2 回描く。
async fn places(ui: &mut Ui) -> Places {
    ui.draw();
    ui.sleep(5).await;
    probe::take();
    ui.draw();
    probe::take()
}

/// 画面の拡大率を変える。OS から届くのと同じ知らせを、このスレッドの窓に送る。
mod dpi {
    use std::ffi::c_void;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    type Found = unsafe extern "system" fn(*mut c_void, isize) -> i32;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumThreadWindows(thread: u32, f: Found, arg: isize) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn GetWindowTextLengthW(hwnd: *mut c_void) -> i32;
        fn SendMessageW(hwnd: *mut c_void, message: u32, w: usize, l: isize) -> isize;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    const WM_DPICHANGED: u32 = 0x02E0;

    unsafe extern "system" fn send(hwnd: *mut c_void, dpi: isize) -> i32 {
        unsafe {
            let mut rect = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // 題名のない、裏方の窓には送らない
            if GetWindowTextLengthW(hwnd) > 0 && GetWindowRect(hwnd, &mut rect) != 0 {
                let dpi = dpi as usize;
                SendMessageW(
                    hwnd,
                    WM_DPICHANGED,
                    dpi | dpi << 16,
                    &raw const rect as isize,
                );
            }
        }
        1
    }

    pub(super) fn set(scale: f32) {
        unsafe { EnumThreadWindows(GetCurrentThreadId(), send, (scale * 96.) as isize) };
    }
}

async fn resize(ui: &mut Ui, w: f32, scale: f32) -> Result<()> {
    dpi::set(scale);
    ui.with(|win, _| win.resize(size(px(w), px(600.))));
    ui.sleep(30).await;
    ui.sleep(30).await;
    let (now, got) = ui.with(|win, _| (win.scale_factor(), win.viewport_size().width));
    ensure!(now == scale, "拡大率が {now}");
    ensure!((got - px(w)).abs() <= px(1.), "幅が {got}（{w} のはず）");
    Ok(())
}

/// はみ出しと重なりがなく、真ん中にあること。
fn check(at: &Places, w: f32) -> Result<()> {
    let get = |name: &str| {
        at.get(name)
            .copied()
            .with_context(|| format!("{name} がない"))
    };
    let slack = px(0.6);
    let (left, center, right) = (get("left")?, get("center")?, get("right")?);
    ensure!(
        left.left() >= px(10.) - slack,
        "左が窓からはみ出す: {left:?}"
    );
    ensure!(left.right() <= center.left() + slack, "左と真ん中が重なる");
    ensure!(center.right() <= right.left() + slack, "真ん中と右が重なる");
    ensure!(
        right.right() <= px(w) - px(10.) + slack,
        "右が窓からはみ出す: {right:?}"
    );
    ensure!(
        (center.center().x - px(w / 2.)).abs() <= px(1.),
        "真ん中からずれる: {center:?}"
    );
    ensure!(
        get("search")?.size.width >= px(110.) - slack,
        "検索欄が狭い"
    );
    let mut before = center.left();
    for name in TOOLS {
        let b = get(name)?;
        ensure!(b.left() >= before - slack, "{name} が左のものに重なる");
        ensure!(b.size.height >= px(46.), "{name} の押せる高さ: {b:?}");
        before = b.right();
    }
    ensure!(before <= center.right() + slack);
    // 左の札とブランチ名。札の右端のボタンも切れない
    let mut before = left.left();
    for name in ["branch-name", "busy", "result"] {
        if let Some(b) = at.get(name) {
            ensure!(b.left() >= before - slack, "{name} が左のものに重なる");
            ensure!(b.right() <= left.right() - px(11.), "{name} がはみ出す");
            ensure!(b.size.width >= px(40.), "{name} がつぶれる: {b:?}");
            before = b.right();
        }
    }
    if let Some(stop) = at.get("stop-busy") {
        ensure!(stop.right() <= get("busy")?.right(), "やめるボタンが切れる");
        ensure!(stop.size.width >= px(20.), "やめるボタンがつぶれる");
    }
    Ok(())
}

fn set_track(t: &mut RepoView, track: &str) {
    let current = t.refs.head_branch.clone();
    for l in t.refs.labels.iter_mut() {
        if Some(&l.name) == current.as_ref() && l.full_name.starts_with("refs/heads/") {
            l.track = track.into();
        }
    }
}

fn report(pulled: usize, held: usize, failed: bool) -> Option<Rc<PullAllReport>> {
    let branch = |outcome| BranchResult {
        name: LONG.into(),
        ahead: 1,
        behind: 2,
        outcome,
    };
    let mut branches: Vec<_> = (0..pulled).map(|_| branch(Outcome::Pulled)).collect();
    branches.extend((0..held).map(|_| branch(Outcome::Hold(Hold::Diverged))));
    branches.push(branch(Outcome::UpToDate));
    let failure = FetchFailure {
        remote: "origin".into(),
        message: "x".into(),
    };
    Some(Rc::new(PullAllReport {
        branches,
        fetch_failures: failed.then_some(failure).into_iter().collect(),
    }))
}

/// `main` と長い名前のブランチがあり、手元のフォルダを `origin` にしたもの。
fn sample() -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = repo(&(0..12).map(|i| new(format!("c{i}"), i)).collect::<Vec<_>>());
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["branch", LONG]);
    let url = remote.path().to_str().unwrap();
    git(p, &["remote", "add", "origin", url]);
    git(p, &["push", "-q", "-u", "origin", "main", LONG]);
    (dir, remote)
}

const SIZES: [(f32, f32); 7] = [
    (900., 1.),
    (900., 1.25),
    (900., 1.5),
    (1200., 1.),
    (1201., 1.25),
    // 大きすぎると、画面に合わせて OS が縮める
    (1200., 1.5),
    (1920., 1.),
];

/// 件数・札・ブランチ名・パネルの開け閉めで、真ん中のボタンが少しも動かず、何もはみ出さない。
pub(super) async fn toolbar_buttons_never_move(cx: &AsyncApp) -> Result<()> {
    let (dir, _remote) = sample();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    type Change = (&'static str, fn(&mut RepoView));
    let changes: [Change; 9] = [
        ("ふだん", |_| ()),
        ("件数あり", |t| set_track(t, "[ahead 2, behind 3]")),
        ("件数が多い", |t| {
            set_track(t, "[ahead 47, behind 1284]")
        }),
        ("実行中", |t| {
            set_track(t, "[ahead 2, behind 3]");
            t.busy = Some(text::running(text::PULL_ALL_OP).into());
        }),
        ("長い名前で実行中、やめられる", |t| {
            t.busy = Some(text::running(&format!("{LONG} のプッシュ")).into());
            t.busy_stop = Some(Arc::default());
        }),
        ("すべて最新", |t| t.pull_report = report(0, 0, false)),
        ("要確認あり", |t| t.pull_report = report(4, 2, false)),
        ("要確認と失敗", |t| {
            t.pull_report = report(124, 38, true)
        }),
        ("detached HEAD と要確認", |t| {
            t.refs.head_branch = None;
            t.pull_report = report(4, 2, true);
        }),
    ];
    for (w, scale) in SIZES {
        resize(&mut ui, w, scale).await?;
        let mut first: Option<Places> = None;
        for branch in ["main", LONG] {
            for (sidebar, detail) in [(false, false), (true, false), (true, true)] {
                for (name, change) in changes {
                    let old = ui.tab(|t, _| (t.refs.clone(), t.sidebar_hidden, t.detail_hidden));
                    ui.tab(|t, cx| {
                        t.refs.head_branch = Some(branch.into());
                        (t.sidebar_hidden, t.detail_hidden) = (sidebar, detail);
                        change(t);
                        cx.notify();
                    });
                    let at = places(&mut ui).await;
                    let what = format!(
                        "{w}×{scale} {name} {branch} サイドバーを隠す {sidebar} 右を隠す {detail}"
                    );
                    check(&at, w).with_context(|| what.clone())?;
                    ensure!(
                        at.contains_key("branch-name") == (sidebar || name.starts_with("detached")),
                        "{what}: ブランチ名"
                    );
                    let first = first.get_or_insert_with(|| at.clone());
                    for b in TOOLS.iter().chain(&["search", "right"]) {
                        ensure!(first[b] == at[b], "{what}: {b} が {:?} へ動いた", at[b]);
                    }
                    ui.tab(|t, cx| {
                        (t.refs, t.sidebar_hidden, t.detail_hidden) = old;
                        (t.busy, t.busy_stop, t.pull_report) = (None, None, None);
                        cx.notify();
                    });
                }
            }
        }
        // リポジトリを開いていないときも、同じ所に並ぶ
        let tabs = ui.app(|app, _, cx| {
            cx.notify();
            std::mem::take(&mut app.tabs)
        });
        let at = places(&mut ui).await;
        ui.app(|app, _, cx| {
            app.tabs = tabs;
            cx.notify();
        });
        check(&at, w).with_context(|| format!("{w}×{scale} リポジトリなし"))?;
        let first = first.unwrap();
        for b in TOOLS {
            ensure!(
                first[b] == at[b],
                "{w}×{scale} リポジトリなし: {b} が動いた"
            );
        }
    }
    Ok(())
}

/// ボタンは、見えている面の外側（上端と下端）を押しても動く。押せないときは何も起きない。
pub(super) async fn toolbar_buttons_work(cx: &AsyncApp) -> Result<()> {
    let (dir, _remote) = sample();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    let at = places(&mut ui).await;
    let top = |name| point(at[name].center().x, at[name].top() + px(1.));
    let bottom = |name| point(at[name].center().x, at[name].bottom() - px(1.));

    for (name, title) in [
        ("pull", text::TITLE_PULL),
        ("push", text::TITLE_PUSH),
        ("branch", text::TITLE_CREATE_BRANCH),
        ("stash", text::TITLE_STASH),
    ] {
        for at in [top(name), bottom(name)] {
            ui.click(at);
            (opened(&mut ui, title).await).with_context(|| format!("{name} の {at:?}"))?;
            closes_without_running(&mut ui, "escape").await?;
            // 消える動きが終わるまでは、うしろのボタンに届かない
            ui.sleep(300).await;
        }
    }
    ui.click(top("undo"));
    ensure!(ui.tab(|t, _| t.undo_open), "最近の操作が開かない");
    ui.press("escape");
    ensure!(!ui.tab(|t, _| t.undo_open), "最近の操作が閉じない");

    ui.click(bottom("fetch"));
    let running = ui.tab(|t, _| t.busy.clone());
    ensure!(
        running == Some(text::running(text::FETCH).into()),
        "{running:?}"
    );
    let start = std::time::Instant::now();
    while ui.tab(|t, _| t.busy.is_some()) {
        ensure!(
            start.elapsed() < Duration::from_secs(30),
            "フェッチが終わらない"
        );
        ui.sleep(20).await;
    }

    ui.tab(|t, cx| {
        t.busy = Some("x".into());
        cx.notify();
    });
    ui.draw();
    for name in TOOLS {
        ui.click(at[name].center());
        ui.sleep(20).await;
        ensure!(!dialog_open(&mut ui), "実行中なのに {name} が押せる");
        ensure!(!ui.tab(|t, _| t.undo_open), "実行中なのに {name} が押せる");
    }
    ui.tab(|t, _| t.busy = None);
    Ok(())
}

async fn opened(ui: &mut Ui, title: &str) -> Result<()> {
    ui.sleep(60).await;
    wait_dialog(ui, title).await.map(drop)
}

/// 伸びた検索欄は、狭い窓では真ん中のボタンの左端まで使い、その間ボタンは押せない。
/// 広い窓では、ボタンを隠さない。
pub(super) async fn search_hides_buttons_only_when_it_needs_room(cx: &AsyncApp) -> Result<()> {
    let (dir, _remote) = sample();
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    for (w, covers) in [(900., true), (980., true), (1440., true), (1920., false)] {
        resize(&mut ui, w, 1.).await?;
        let at = places(&mut ui).await;
        ui.search("c1");
        ui.sleep(400).await;
        let hidden = ui.app(|app, window, cx| app.search_covers_tools(window, cx));
        ensure!(hidden == covers, "{w}: 隠れる {hidden}");
        // 欄の上と下に少し残る所を押す
        let edge = point(at["stash"].center().x, at["stash"].top() + px(1.));
        ui.click(edge);
        ui.sleep(60).await;
        ensure!(dialog_open(&mut ui) != covers, "{w}: 押せる {}", !covers);
        if !covers {
            closes_without_running(&mut ui, "escape").await?;
        }
        ui.press("ctrl-f");
        ui.press("escape");
        ui.sleep(300).await;
        ensure!(!ui.app(|app, window, cx| app.search_covers_tools(window, cx)));
        ui.click(edge);
        opened(&mut ui, text::TITLE_STASH).await?;
        closes_without_running(&mut ui, "escape").await?;
    }
    Ok(())
}
