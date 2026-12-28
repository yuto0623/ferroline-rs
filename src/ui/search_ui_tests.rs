//! 検索欄と「履歴の帯」を、本物の画面と git で動かすテスト。
//!
//! 見えない窓でアプリ全体を開く。動かし方は `file_list_ui_tests` と同じで、そこからまとめて呼ぶ。

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use gpui_kit::*;

use crate::git::ops::DiffTarget;
use crate::settings::{DiffLayout, PanelDiffLayout, Settings};
use crate::ui::SettingsGlobal;
use crate::ui::app::{FerrolineApp, bind_keys};
use crate::ui::repo_view::{OpenFile, RepoView, Selection};

const DAY: i64 = 86_400;
/// 2026-01-01 00:00 UTC
const START: i64 = 1_767_225_600;

/// 作るコミット。古い順に並べる。
#[derive(Clone)]
pub(super) struct New {
    subject: String,
    author: &'static str,
    /// 作者の日時。一覧の順（コミットした順）とは別に決められる
    time: i64,
    /// もう 1 つの親（何番目のコミットか）
    merge: Option<usize>,
}

pub(super) fn new(subject: impl Into<String>, day: i64) -> New {
    New {
        subject: subject.into(),
        author: "青木 みなと",
        time: START + day * DAY,
        merge: None,
    }
}

pub(super) fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// コミットをまとめて作る。`git commit` を 1 回ずつ呼ぶと数万件は作れない。
pub(super) fn repo(commits: &[New]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "t"), ("user.email", "t@example.com")] {
        git(dir.path(), &["config", key, value]);
    }
    let mut stream = String::new();
    for (i, c) in commits.iter().enumerate() {
        let New {
            subject,
            author,
            time,
            merge,
        } = c;
        let committed = START + i as i64;
        stream += &format!(
            "commit refs/heads/main\nmark :{}\nauthor {author} <dev@example.com> {time} +0900\n\
             committer {author} <dev@example.com> {committed} +0900\ndata {}\n{subject}\n",
            i + 1,
            subject.len(),
        );
        if i > 0 {
            stream += &format!("from :{i}\n");
        }
        if let Some(m) = merge {
            stream += &format!("merge :{}\n", m + 1);
        }
    }
    if !commits.is_empty() {
        let mut child = Command::new("git")
            .current_dir(dir.path())
            .args(["fast-import", "--quiet"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stream.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    dir
}

pub(super) struct Ui {
    window: AnyWindowHandle,
    pub(super) app: Entity<FerrolineApp>,
    cx: AsyncApp,
}

impl Ui {
    pub(super) async fn open(
        cx: &AsyncApp,
        dirs: &[&tempfile::TempDir],
        page: usize,
    ) -> Result<Ui> {
        let cx = cx.clone();
        let (window, app) = cx.update(|cx| {
            let mut settings = Settings::default();
            settings.commit_list.page_size = page;
            cx.set_global(SettingsGlobal(settings));
            bind_keys(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Point::default(),
                    size(px(1400.), px(800.)),
                ))),
                show: false,
                focus: false,
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| FerrolineApp::new(window, cx))
            })
        })?;
        let mut ui = Ui { window, app, cx };
        ui.with(|w, _| w.resize(size(px(1420.), px(810.))));
        for d in dirs {
            ui.app(|app, window, cx| app.open_path(d.path(), false, window, cx));
            ui.settle().await?;
        }
        ui.sleep(400).await;
        Ok(ui)
    }

    pub(super) fn with<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let window = self.window;
        self.cx
            .update_window(window, |_, w, cx| f(w, cx))
            .expect("窓が閉じている")
    }

    pub(super) fn app<R>(
        &mut self,
        f: impl FnOnce(&mut FerrolineApp, &mut Window, &mut Context<FerrolineApp>) -> R,
    ) -> R {
        let app = self.app.clone();
        self.with(|w, cx| app.update(cx, |app, cx| f(app, w, cx)))
    }

    pub(super) fn tab<R>(
        &mut self,
        f: impl FnOnce(&mut RepoView, &mut Context<RepoView>) -> R,
    ) -> R {
        self.app(|app, _, cx| app.active_tab().unwrap().clone().update(cx, f))
    }

    pub(super) fn draw(&mut self) {
        self.with(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    pub(super) async fn sleep(&mut self, ms: u64) {
        let timer = self
            .cx
            .background_executor()
            .timer(Duration::from_millis(ms));
        timer.await;
        self.draw();
    }

    /// 読み込みが終わるまで待つ。そのあとはファイルの監視で勝手に読み直さないようにする。
    pub(super) async fn settle(&mut self) -> Result<()> {
        for _ in 0..2000 {
            self.sleep(10).await;
            if self.tab(|t, _| t.loaded_once && !t.loading) {
                self.tab(|t, _| t.load_started = false);
                return Ok(());
            }
        }
        anyhow::bail!("読み込みが終わらない")
    }

    pub(super) async fn reload(&mut self) -> Result<()> {
        self.tab(|t, cx| t.reload(cx));
        self.settle().await
    }

    pub(super) fn press(&mut self, key: &'static str) {
        self.key_down(key, false);
    }

    /// `held` は、押し続けている間に OS が送ってくるくり返し。
    pub(super) fn key_down(&mut self, key: &'static str, held: bool) {
        let keystroke = Keystroke::parse(key).unwrap();
        self.with(|w, cx| {
            let down = PlatformInput::KeyDown(KeyDownEvent {
                keystroke,
                is_held: held,
                prefer_character_input: false,
            });
            w.dispatch_event(down, cx);
        });
        self.draw();
    }

    pub(super) fn click(&mut self, position: Point<Pixels>) {
        self.with(|w, cx| {
            let (button, modifiers) = (MouseButton::Left, Modifiers::default());
            let down = MouseDownEvent {
                button,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            w.dispatch_event(PlatformInput::MouseDown(down), cx);
            let up = MouseUpEvent {
                button,
                position,
                modifiers,
                click_count: 1,
            };
            w.dispatch_event(PlatformInput::MouseUp(up), cx);
        });
        self.draw();
    }

    /// OS から文字が届いたのと同じように入れる。
    pub(super) fn input(&mut self, text: &str, composing: bool) {
        let input = self.app(|app, _, _| app.search.clone());
        self.with(|w, cx| {
            input.update(cx, |s, cx| match composing {
                true => s.replace_and_mark_text_in_range(None, text, None, w, cx),
                false => s.replace_text_in_range(None, text, w, cx),
            })
        });
        self.draw();
    }

    /// 検索欄を開いて、`query` だけが入った状態にする。
    pub(super) fn search(&mut self, query: &str) {
        self.press("ctrl-f");
        self.press("ctrl-a");
        self.input(query, false);
    }

    pub(super) fn value(&mut self) -> String {
        self.app(|app, _, cx| app.search.read(cx).value().to_string())
    }

    pub(super) fn focused(&mut self) -> bool {
        self.app(|app, window, cx| app.search_focused(window, cx))
    }

    /// 選んでいるコミットの件名。
    pub(super) fn selected(&mut self) -> Option<String> {
        self.tab(|t, _| match &t.selection {
            Some(Selection::Commit(h)) => Some(t.commits[t.index_of[h]].subject.clone()),
            _ => None,
        })
    }

    /// 今いる当たりの件名と、「6 / 12」の数。
    pub(super) fn current(&mut self) -> (Option<String>, Option<usize>, usize) {
        self.tab(|t, _| {
            let subject = t.current_hit_commit().map(|i| t.commits[i].subject.clone());
            let n = t.current_hit_position().map(|n| n + 1);
            (subject, n, t.hits.len())
        })
    }

    pub(super) fn expect(&mut self, subject: &str, n: usize, all: usize) -> Result<()> {
        let now = (self.selected(), self.current());
        let subject = Some(subject.to_string());
        ensure!(
            now == (subject.clone(), (subject.clone(), Some(n), all)),
            "{subject:?} {n}/{all} のはずが {now:?}"
        );
        Ok(())
    }
}

/// 40 件。10・20・30 番目だけが「mail」に当たる。
fn plain() -> Vec<New> {
    (0..40)
        .map(|i| match i {
            10 | 20 | 30 => new(format!("mail {i}"), i),
            _ => new(format!("other {i}"), i),
        })
        .collect()
}

pub(super) async fn search_keys_move_between_hits(cx: &AsyncApp) -> Result<()> {
    let dir = repo(&plain());
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ensure!(ui.selected().as_deref() == Some("other 39"));
    ui.press("ctrl-f");
    ensure!(ui.focused(), "Ctrl+F で検索欄に入らない");
    ui.input("MAIL", false);
    // 打っただけでは選択を変えない
    ensure!(ui.selected().as_deref() == Some("other 39"));
    ensure!(ui.current() == (Some("mail 30".into()), Some(1), 3));
    for (key, subject, n) in [
        ("enter", "mail 30", 1),
        ("enter", "mail 20", 2),
        ("enter", "mail 10", 3),
        ("enter", "mail 30", 1),
        ("shift-enter", "mail 10", 3),
        ("shift-enter", "mail 20", 2),
        ("down", "mail 10", 3),
        ("up", "mail 20", 2),
    ] {
        ui.press(key);
        ui.expect(subject, n, 3)?;
    }
    // 当たりでない行を選ぶと、そこから見て次へ移る
    ui.tab(|t, cx| t.select_row(35, cx));
    ensure!(ui.current().1.is_none());
    ui.press("shift-enter");
    ui.expect("mail 10", 3, 3)?;
    ui.press("escape");
    ensure!(!ui.focused() && ui.value().is_empty() && ui.current().2 == 0);
    ensure!(
        ui.selected().as_deref() == Some("mail 10"),
        "Esc で選択が変わった"
    );
    // 検索していないときの ↑↓ は 1 行ずつ
    ui.press("down");
    ensure!(ui.selected().as_deref() == Some("other 9"));
    Ok(())
}

pub(super) async fn search_ignores_keys_while_composing(cx: &AsyncApp) -> Result<()> {
    let mut commits = plain();
    commits[5].subject = "確認のメールを送る".into();
    let dir = repo(&commits);
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ui.press("ctrl-f");
    for text in ["めーる", "メール"] {
        ui.input(text, true);
        for key in ["enter", "shift-enter", "escape", "up", "down"] {
            ui.press(key);
            let now = (ui.value(), ui.focused(), ui.selected(), ui.current().2);
            ensure!(
                now == (text.into(), true, Some("other 39".into()), 0),
                "変換中の {key}: {now:?}"
            );
            ensure!(
                ui.app(|app, _, cx| app.composing(cx)),
                "{key} で変換が切れた"
            );
        }
    }
    ui.input("メール", false);
    ensure!(ui.current() == (Some("確認のメールを送る".into()), Some(1), 1));
    ensure!(ui.selected().as_deref() == Some("other 39"));
    ui.press("enter");
    ui.expect("確認のメールを送る", 1, 1)?;
    // 当たりがあるときに変換を始めても、同じ
    ui.input("を", true);
    ui.press("enter");
    ui.press("escape");
    ensure!(ui.focused() && ui.value() == "メールを");
    ui.expect("確認のメールを送る", 1, 1)
}

pub(super) async fn search_survives_reloads(cx: &AsyncApp) -> Result<()> {
    let dir = repo(&plain());
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    ui.search("mail");
    ui.press("enter");
    ui.press("enter");
    ui.expect("mail 20", 2, 3)?;
    // 上に当たりが増えても、いる所は変わらない
    git(
        dir.path(),
        &["commit", "-q", "--allow-empty", "-m", "mail new"],
    );
    ui.reload().await?;
    ui.expect("mail 20", 3, 4)?;
    // 「未コミットの変更」の行が出入りして行がずれても、次の当たりへ正しく移る
    std::fs::write(dir.path().join("a.txt"), "a")?;
    let rows = ui.tab(|t, _| t.rows.len());
    ui.tab(|t, cx| t.refresh_status(cx));
    for _ in 0..300 {
        ui.sleep(10).await;
        if ui.tab(|t, _| t.rows.len()) > rows {
            break;
        }
    }
    ensure!(ui.tab(|t, _| t.rows.len()) == rows + 1, "行が増えない");
    ui.expect("mail 20", 3, 4)?;
    ui.press("enter");
    ui.expect("mail 10", 4, 4)?;
    // 打っただけで選んでいない当たりも、読み直しで変わらない
    ui.search("mail 2");
    ensure!(ui.current() == (Some("mail 20".into()), Some(1), 1));
    ui.reload().await?;
    ensure!(ui.selected().as_deref() == Some("mail 10"));
    ensure!(ui.current() == (Some("mail 20".into()), Some(1), 1));
    // いた当たりが履歴から消えたら、どこにもいないことにする
    ui.search("mail new");
    ui.press("enter");
    git(dir.path(), &["reset", "-q", "--soft", "HEAD~1"]);
    ui.reload().await?;
    ensure!(ui.current() == (None, None, 0), "{:?}", ui.current());
    ensure!(ui.focused());
    Ok(())
}

pub(super) async fn search_is_kept_per_tab(cx: &AsyncApp) -> Result<()> {
    let (a, b) = (repo(&plain()), repo(&[new("fix b", 0), new("mail b", 1)]));
    let mut ui = Ui::open(cx, &[&a, &b], 1000).await?;
    ui.press("ctrl-tab");
    ui.search("mail");
    ui.press("enter");
    ui.press("enter");
    ui.expect("mail 20", 2, 3)?;
    ui.press("ctrl-tab");
    ensure!(ui.value().is_empty() && ui.selected().as_deref() == Some("mail b"));
    ui.search("fix");
    ui.press("enter");
    ui.expect("fix b", 1, 1)?;
    ui.press("ctrl-tab");
    ensure!(ui.value() == "mail");
    ui.expect("mail 20", 2, 3)?;
    ui.press("enter");
    ui.expect("mail 10", 3, 3)?;
    // 裏のタブを読み直しても、表示中のタブは変わらない
    ui.app(|app, _, cx| app.reload_tabs(cx));
    ui.sleep(300).await;
    ui.expect("mail 10", 3, 3)?;
    ui.press("ctrl-tab");
    ui.expect("fix b", 1, 1)
}

/// どの棒を押しても、その時期の当たりのうち一覧でいちばん上のものへ移る。
pub(super) async fn band_bars_lead_to_their_commits(cx: &AsyncApp) -> Result<()> {
    let one_day: Vec<New> = (0..30)
        .map(|i| New {
            time: START + i * 1200,
            ..new(format!("mail {i}"), 0)
        })
        .collect();
    // 日付が行ったり来たりする
    let mixed: Vec<New> = (0..60)
        .map(|i| {
            new(
                format!("{} {i}", ["mail", "other"][i % 2]),
                (i as i64 * 37) % 300,
            )
        })
        .collect();
    let merges: Vec<New> = (0..60)
        .map(|i| New {
            merge: (i > 3 && i % 3 == 0).then(|| i - 3),
            ..new(format!("mail {i}"), i as i64 * 5)
        })
        .collect();
    let cases = [
        ("0 件", Vec::new()),
        ("1 件", vec![new("mail", 0)]),
        ("同じ日", one_day),
        ("日付が前後", mixed),
        ("合流が多い", merges),
    ];
    for (name, commits) in cases {
        let dir = repo(&commits);
        let mut ui = Ui::open(cx, &[&dir], 1000).await?;
        ui.search("mail");
        ui.sleep(700).await;
        let expected = commits.iter().filter(|c| c.subject.starts_with("mail"));
        let expected = expected.count();
        ensure!(ui.current().2 == expected, "{name}: {:?}", ui.current());
        let bars: Vec<(usize, u32, u32)> = ui.tab(|t, _| {
            let totals = &t.search_index.timeline.totals;
            let hits = t.hits.counts.iter().zip(totals).enumerate();
            hits.map(|(i, (h, n))| (i, *h, *n)).collect()
        });
        ensure!(bars.iter().map(|b| b.1).sum::<u32>() as usize == expected);
        ensure!(bars.iter().map(|b| b.2).sum::<u32>() as usize == commits.len());
        for (bin, hits, _) in bars {
            let before = ui.selected();
            let at = ui.app(|app, _, _| app.search_bar.bar_at(bin));
            ui.click(at.expect("帯が出ていない"));
            ensure!(ui.focused(), "{name}: 棒を押すと打てなくなる");
            if hits == 0 {
                ensure!(ui.selected() == before, "{name}: 当たりのない棒で動いた");
                continue;
            }
            let (now, first) = ui.tab(|t, _| {
                let bin_of = |i: usize| t.search_index.timeline.bin(t.commits[i].author_time);
                let first = t.hits.commits.iter().copied().find(|i| bin_of(*i) == bin);
                (t.current_hit_commit(), first)
            });
            ensure!(
                now.is_some() && now == first,
                "{name} {bin}: {now:?} {first:?}"
            );
            ensure!(ui.selected() == ui.current().0);
        }
    }
    Ok(())
}

pub(super) async fn search_never_loads_the_whole_history(cx: &AsyncApp) -> Result<()> {
    let commits: Vec<New> = (0..350)
        .map(|i| {
            new(
                if i == 0 {
                    "oldest".into()
                } else {
                    format!("c {i}")
                },
                i,
            )
        })
        .collect();
    let dir = repo(&commits);
    let mut ui = Ui::open(cx, &[&dir], 100).await?;
    ui.search("oldest");
    ui.press("enter");
    ui.sleep(500).await;
    let state = ui.tab(|t, _| (t.commits.len(), t.has_more, t.loading));
    ensure!(state == (100, true, false), "{state:?}");
    ensure!(ui.current() == (None, None, 0));
    ensure!(crate::text::search_scope(100, true, false).contains("読み込んだ"));
    Ok(())
}

pub(super) async fn search_field_opens_and_closes(cx: &AsyncApp) -> Result<()> {
    let dir = repo(&plain());
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    // 窓の幅ごとに: 押すと開き、欄の外を押すと閉じる。言葉があれば開いたまま
    for w in [1420., 1000., 900.] {
        ui.with(|win, _| win.resize(size(px(w), px(600.))));
        ui.sleep(100).await;
        ui.sleep(100).await;
        let at = ui.app(|app, _, _| app.search_bar.middle(w)).unwrap();
        ui.click(at);
        ensure!(ui.focused(), "{w}: 押しても入れない");
        ui.sleep(500).await;
        let bar = |ui: &mut Ui| ui.app(|app, _, _| app.search_bar.bar_at(0));
        ensure!(bar(&mut ui).is_some_and(|p| p.x > px(0.) && p.x < px(w)));
        let outside = point(px(w / 2.), px(590.));
        ui.click(outside);
        ensure!(!ui.focused() && bar(&mut ui).is_none(), "{w}: 閉じない");
        ui.search("mail");
        ui.click(outside);
        ensure!(
            !ui.focused() && bar(&mut ui).is_some(),
            "{w}: 言葉があるのに閉じた"
        );
        ui.press("ctrl-f");
        ui.press("escape");
        ensure!(bar(&mut ui).is_none());
    }
    Ok(())
}

/// 速さを測る。`PERF=1` のときだけ動かし、数を出す。
pub(super) async fn search_speed(cx: &AsyncApp) -> Result<()> {
    if std::env::var_os("PERF").is_none() {
        return Ok(());
    }
    for n in [1_000, 50_000] {
        let words = ["mail", "calendar", "login", "form"];
        let commits: Vec<New> = (0..n)
            .map(|i| New {
                author: ["青木 みなと", "早瀬 そら", "Lina Berg"][i % 3],
                time: START + i as i64 * 1800,
                ..new(format!("feat({}): 予約の確認を直す {i}", words[i % 4]), 0)
            })
            .collect();
        let dir = repo(&commits);
        let mut ui = Ui::open(cx, &[&dir], n + 1).await?;
        let measure = |ui: &mut Ui, what: &str, f: &mut dyn FnMut(&mut Ui, usize)| {
            let mut times: Vec<f64> = (0..60)
                .map(|i| {
                    let t = Instant::now();
                    f(ui, i);
                    t.elapsed().as_secs_f64() * 1000.
                })
                .collect();
            times.sort_by(f64::total_cmp);
            println!(
                "{n:>6} {what}: 中央 {:.2} ms / 最大 {:.2} ms",
                times[30], times[59]
            );
        };
        measure(&mut ui, "描画（検索していない）", &mut |ui, _| ui.draw());
        measure(
            &mut ui,
            "基準: 検索なしで知らない行へ飛んで描く",
            &mut |ui, i| {
                ui.tab(|t, cx| t.select_row((i * 797) % n, cx));
                ui.draw();
            },
        );
        ui.tab(|t, cx| t.select_row(0, cx));
        ui.press("ctrl-f");
        ui.sleep(600).await;
        let queries = ["m", "ma", "mai", "mail", "予約", "見つからない言葉"];
        measure(&mut ui, "1 文字打つ（探すだけ）", &mut |ui, i| {
            ui.tab(|t, cx| t.set_search(queries[i % 6].into(), cx))
        });
        // 前の言葉を選んでおく分は、測る時間に入れない
        let input = ui.app(|app, _, _| app.search.clone());
        let mut typed: Vec<(f64, f64)> = Vec::new();
        for i in 0..60 {
            ui.press("ctrl-a");
            let t = Instant::now();
            ui.with(|w, cx| {
                input.update(cx, |s, cx| {
                    s.replace_text_in_range(None, queries[i % 6], w, cx)
                })
            });
            let searched = t.elapsed().as_secs_f64() * 1000.;
            ui.draw();
            typed.push((t.elapsed().as_secs_f64() * 1000., searched));
        }
        typed.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mid, max) = (typed[30], typed[59]);
        println!(
            "{n:>6} 1 文字打つ（探して描く）: 中央 {:.2} ms（うち描く前 {:.2}）/ 最大 {:.2} ms（{:.2}）",
            mid.0, mid.1, max.0, max.1
        );
        ui.search("mail");
        measure(&mut ui, "描画（棒が動いている間）", &mut |ui, _| ui.draw());
        ui.sleep(700).await;
        measure(
            &mut ui,
            "描画（検索中、止まっている）",
            &mut |ui, _| ui.draw(),
        );
        measure(&mut ui, "Enter で次へ移って描く", &mut |ui, _| {
            ui.press("enter")
        });
    }
    Ok(())
}

/// 差分を流して描く速さを測る。`PERF=1` のときだけ動かし、数を出す。
pub(super) async fn diff_speed(cx: &AsyncApp) -> Result<()> {
    if std::env::var_os("PERF").is_none() {
        return Ok(());
    }
    let dir = repo(&[new("base", 0)]);
    let p = dir.path();
    git(p, &["reset", "-q", "--hard"]);
    git(p, &["config", "core.autocrlf", "false"]);
    let body = |edit: usize| -> String {
        let line = |i: usize| match i % 4 {
            0 => format!("    let 人数_{i} = check(form, {});\n", i * edit),
            _ => format!("    errors.push(\"line {i}\");\n"),
        };
        (0..20_000).map(line).collect()
    };
    std::fs::write(p.join("a.rs"), body(1))?;
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "a"]);
    std::fs::write(p.join("a.rs"), body(3))?;
    let mut ui = Ui::open(cx, &[&dir], 1000).await?;
    for (layout, name) in [
        (DiffLayout::Inline, "1 列"),
        (DiffLayout::SideBySide, "左右"),
    ] {
        ui.with(|_, cx| {
            let diff = &mut cx.global_mut::<SettingsGlobal>().0.diff;
            diff.layout = layout;
            diff.panel_layout = PanelDiffLayout(layout);
        });
        ui.tab(|t, cx| {
            t.selection = Some(Selection::Uncommitted);
            t.open(
                OpenFile {
                    target: DiffTarget::Unstaged,
                    path: "a.rs".into(),
                    old_path: None,
                },
                cx,
            )
        });
        while ui.tab(|t, _| t.diff.is_none()) {
            ui.sleep(20).await;
        }
        ui.sleep(300).await;
        let mut times: Vec<f64> = (0..60)
            .map(|i| {
                let to = (i * 797) % 24_000;
                ui.tab(|t, _| t.diff_scroll.scroll_to_item(to, ScrollStrategy::Top));
                let t = Instant::now();
                ui.draw();
                t.elapsed().as_secs_f64() * 1000.
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "差分 25,000 行を流して描く（{name}）: 中央 {:.2} ms / 最大 {:.2} ms",
            times[30], times[59]
        );
    }
    Ok(())
}
