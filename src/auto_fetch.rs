//! 自動フェッチの予定と、リモートごとの結果。画面には依存しない。
//!
//! 時刻は UNIX 時刻（秒）で持つ。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// 1 つのリモートにかけてよい時間。これを過ぎたら、つながらないとみなしてやめる。
pub const LIMIT: Duration = Duration::from_secs(5 * 60);
/// ほかの操作のためにやめたとき、次に試すまでの秒数。
const RETRY: i64 = 60;
/// 利用者の操作が、裏のフェッチの終わりを待つ長さ。これを過ぎたら裏のほうをやめさせる。
const PATIENCE: Duration = Duration::from_secs(8);
/// 全部のタブを合わせて、同時に動かす数。
const AT_ONCE: usize = 2;

/// 1 つのリモートを確かめた結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// 最後に確かめられた時刻
    pub at: Option<i64>,
    /// 最後が失敗だったときの、時刻と git の文
    pub failed: Option<(i64, String)>,
}

/// タブ 1 つ分の予定と結果。
#[derive(Debug, Default)]
pub struct AutoFetch {
    results: BTreeMap<String, Checked>,
    next: Option<i64>,
    turn: Arc<Turn>,
}

impl AutoFetch {
    pub fn result(&self, remote: &str) -> Option<&Checked> {
        self.results.get(remote)
    }

    pub fn next(&self) -> Option<i64> {
        self.next
    }

    pub fn turn(&self) -> &Arc<Turn> {
        &self.turn
    }

    /// 今、確かめ始めるときか。`interval` は間隔の秒数（None なら、しない）。
    /// オンにした直後と、タブを開いた直後は、すぐに確かめる。
    pub fn is_due(&mut self, now: i64, interval: Option<i64>) -> bool {
        let Some(interval) = interval else {
            self.next = None;
            return false;
        };
        // 間隔を短くしたときや、時計が戻ったときに、長く待ち続けない
        let next = self.next.map(|n| n.min(now + interval));
        self.next = next.or(Some(now));
        next.unwrap_or(now) <= now
    }

    /// 確かめたあと、次の予定を決める。
    pub fn schedule(&mut self, now: i64, interval: Option<i64>, stopped: bool) {
        self.next = interval.map(|i| now + if stopped { i.min(RETRY) } else { i });
    }

    pub fn succeeded(&mut self, remote: &str, now: i64) {
        let done = Checked {
            at: Some(now),
            failed: None,
        };
        self.results.insert(remote.to_string(), done);
    }

    pub fn failed(&mut self, remote: &str, now: i64, message: String) {
        let r = self.results.entry(remote.to_string()).or_default();
        r.failed = Some((now, message));
    }

    /// 名前を変えた・消したリモートの結果を残さない。
    pub fn keep_only(&mut self, remotes: &[String]) {
        self.results.retain(|name, _| remotes.contains(name));
    }
}

impl Drop for AutoFetch {
    /// タブを閉じたら、残りのリモートは確かめない。
    fn drop(&mut self) {
        self.turn.stop.store(true, Ordering::Relaxed);
    }
}

static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// 裏のフェッチと、利用者の操作がぶつからないようにする順番待ち。
#[derive(Debug, Default)]
pub struct Turn {
    active: Mutex<bool>,
    ended: Condvar,
    /// 次のリモートへ進まない
    stop: AtomicBool,
    /// 動いている git も止める
    cancel: AtomicBool,
}

impl Turn {
    /// 裏のフェッチを始める。ほかで動いている数が多いか、まだ前のものが動いていれば None。
    pub fn begin(self: &Arc<Turn>) -> Option<Running> {
        let mut active = self.active.lock().unwrap();
        if *active {
            return None;
        }
        RUNNING
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < AT_ONCE).then_some(n + 1)
            })
            .ok()?;
        *active = true;
        self.stop.store(false, Ordering::Relaxed);
        self.cancel.store(false, Ordering::Relaxed);
        Some(Running(self.clone()))
    }

    /// 裏のフェッチが動いていれば、終わるまで待つ。リモートを使う操作の前に、裏のスレッドで呼ぶ。
    /// ふつうは数秒で終わる。長引いているのは通信で止まっているときなので、やめさせてよい。
    pub fn settle(&self) {
        self.settle_within(PATIENCE);
    }

    fn settle_within(&self, patience: Duration) {
        self.stop.store(true, Ordering::Relaxed);
        let active = self.active.lock().unwrap();
        let (active, waited) = self
            .ended
            .wait_timeout_while(active, patience, |a| *a)
            .unwrap();
        if waited.timed_out() {
            self.cancel.store(true, Ordering::Relaxed);
            drop(self.ended.wait_timeout_while(active, patience, |a| *a));
        }
    }
}

/// 動いている間だけ持つ。drop で順番を返す。
#[derive(Debug)]
pub struct Running(Arc<Turn>);

impl Running {
    pub fn is_stopped(&self) -> bool {
        self.0.stop.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) -> &AtomicBool {
        &self.0.cancel
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        // ほかのスレッドの失敗で汚れていても、待っている操作は必ず起こす
        let mut active = self.0.active.lock().unwrap_or_else(|e| e.into_inner());
        *active = false;
        self.0.ended.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_at_once_and_then_at_each_interval() {
        let mut a = AutoFetch::default();
        assert!(!a.is_due(100, None), "オフのときは動かない");
        assert_eq!(a.next(), None);
        assert!(a.is_due(100, Some(300)));
        a.schedule(110, Some(300), false);
        assert!(!a.is_due(409, Some(300)));
        assert!(a.is_due(410, Some(300)));
        // 間隔を短くしたら、前の長い予定を待たない
        a.schedule(410, Some(3600), false);
        assert!(!a.is_due(420, Some(300)));
        assert_eq!(a.next(), Some(720));
        // 時計が大きく戻っても、待ち続けない
        assert!(!a.is_due(10, Some(300)));
        assert_eq!(a.next(), Some(310));
        // ほかの操作のためにやめたときは、早めに試し直す
        a.schedule(500, Some(300), true);
        assert_eq!(a.next(), Some(560));
        // オフにして、またオンにしたら、すぐに確かめる
        assert!(!a.is_due(501, None));
        assert!(a.is_due(502, Some(300)));
    }

    #[test]
    fn a_failure_keeps_the_last_success() {
        let mut a = AutoFetch::default();
        a.succeeded("origin", 10);
        a.failed("origin", 20, "x".into());
        let r = a.result("origin").unwrap();
        assert_eq!((r.at, r.failed.clone()), (Some(10), Some((20, "x".into()))));
        a.succeeded("origin", 30);
        assert_eq!(a.result("origin").unwrap().failed, None);
        a.keep_only(&["upstream".into()]);
        assert_eq!(a.result("origin"), None);
    }

    #[test]
    fn operations_wait_for_the_background_and_stop_it() {
        let turn = Arc::new(Turn::default());
        turn.settle_within(Duration::from_millis(10));
        // すぐ終わるものは、最後まで待つ
        let running = turn.begin().unwrap();
        assert!(turn.begin().is_none(), "同じタブで重ねて動かさない");
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            assert!(running.is_stopped());
            running.cancel().load(Ordering::Relaxed)
        });
        turn.settle_within(Duration::from_secs(20));
        assert!(!worker.join().unwrap(), "待てば終わるものを止めた");
        // 終わらないものは、やめさせてから進む
        let running = turn.begin().unwrap();
        let worker = std::thread::spawn(move || {
            while !running.cancel().load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        turn.settle_within(Duration::from_millis(50));
        worker.join().unwrap();
        assert!(!*turn.active.lock().unwrap());
        // タブを閉じたら、次のリモートへ進まない
        let auto = AutoFetch::default();
        let running = auto.turn().begin().unwrap();
        assert!(!running.is_stopped());
        drop(auto);
        assert!(running.is_stopped());
    }
}
