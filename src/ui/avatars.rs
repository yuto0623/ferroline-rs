//! 作者のアイコンの置き場所（画面側）。設定でオンにしたときだけ取りに行く。
//!
//! 描画中に見つからない作者があれば依頼を積み、背景で 1 人ずつ取ってくる。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui_kit::*;

use crate::avatar::{Cache, Fetcher, GitHubRepo, Outcome, Request};
use crate::text;
use crate::ui::SettingsGlobal;

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Pending,
    Found(PathBuf),
    Missing,
}

pub struct AvatarStore {
    states: HashMap<String, State>,
    queue: VecDeque<Request>,
    running: bool,
    fetcher: Arc<Mutex<Fetcher>>,
}

impl Global for AvatarStore {}

impl AvatarStore {
    pub fn init(cx: &mut App) {
        cx.set_global(AvatarStore {
            states: HashMap::new(),
            queue: VecDeque::new(),
            running: false,
            fetcher: Arc::new(Mutex::new(Fetcher::new(Cache::default()))),
        });
    }
}

fn key(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

/// 作者のアイコンの画像を返す。まだなければ取りに行く依頼を積み、今回は None を返す。
pub fn lookup(
    email: &str,
    commit: &str,
    github: Option<&GitHubRepo>,
    cx: &mut App,
) -> Option<PathBuf> {
    if !cx.global::<SettingsGlobal>().0.avatars.enabled || email.is_empty() {
        return None;
    }
    let k = key(email);
    match cx.global::<AvatarStore>().states.get(&k) {
        Some(State::Found(p)) => return Some(p.clone()),
        Some(_) => return None,
        None => {}
    }
    let req = Request {
        email: email.to_string(),
        commit: commit.to_string(),
        github: github.cloned(),
    };
    // 描画の途中でほかの状態を変えないよう、あとで積む
    cx.defer(move |cx| enqueue(k, req, cx));
    None
}

fn enqueue(k: String, req: Request, cx: &mut App) {
    let store = cx.global_mut::<AvatarStore>();
    if store.states.contains_key(&k) {
        return;
    }
    store.states.insert(k, State::Pending);
    store.queue.push_back(req);
    if !store.running {
        store.running = true;
        run_worker(cx);
    }
}

/// 依頼を 1 人ずつ処理する。
fn run_worker(cx: &mut App) {
    let fetcher = cx.global::<AvatarStore>().fetcher.clone();
    cx.spawn(async move |cx| {
        loop {
            let next = cx.update(|cx| {
                let enabled = cx.global::<SettingsGlobal>().0.avatars.enabled;
                let store = cx.global_mut::<AvatarStore>();
                if !enabled {
                    // オフにされたら、積んである依頼は捨てる（次にオンにしたとき積み直す）
                    for r in store.queue.drain(..) {
                        store.states.remove(&key(&r.email));
                    }
                }
                let next = store.queue.pop_front();
                if next.is_none() {
                    store.running = false;
                }
                next
            });
            let Some(req) = next else { break };
            let f = fetcher.clone();
            let r = req.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let mut f = f.lock().unwrap_or_else(|e| e.into_inner());
                    f.fetch(&r, text::now_unix())
                })
                .await;
            cx.update(|cx| {
                let state = match outcome {
                    Outcome::Found(p) => State::Found(p),
                    Outcome::NotFound | Outcome::Later => State::Missing,
                };
                let found = matches!(state, State::Found(_));
                cx.global_mut::<AvatarStore>()
                    .states
                    .insert(key(&req.email), state);
                if found {
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
}
