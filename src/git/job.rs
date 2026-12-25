//! 起動した git と、そこから生まれたものを、ひとまとめに止める（Windows の Job Object）。
//!
//! `taskkill /T` は、止めるときに親をたどって探す。Git for Windows の sh は、間に挟んだものが
//! 先に終わるので親が途切れ、たどれなかったものが残る。まとまりに入れておけば、生まれたものは
//! 自動で同じまとまりに入り、親が先に終わっていても止められる。

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::process::Child;
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    fn TerminateJobObject(job: RawHandle, exit_code: u32) -> i32;
    fn QueryInformationJobObject(
        job: RawHandle,
        class: i32,
        info: *mut c_void,
        size: u32,
        returned: *mut u32,
    ) -> i32;
}

/// `JobObjectBasicAccountingInformation`
const ACCOUNTING: i32 = 1;

/// `JOBOBJECT_BASIC_ACCOUNTING_INFORMATION`
#[repr(C)]
#[derive(Default)]
struct Accounting {
    times: [i64; 4],
    page_faults: u32,
    total: u32,
    active: u32,
    terminated: u32,
}

/// 止めたものが、つかんでいたファイルを放して消えるまで待つ長さ。
const GONE: Duration = Duration::from_secs(3);

pub struct Job(OwnedHandle);

impl Job {
    /// 起動したばかりの `child` を、新しいまとまりに入れる。
    ///
    /// 閉じただけでは何も止めない。最後まで動いた git が残した常駐のもの（ログインの仕組みや
    /// 裏の片づけ）は、これまでどおり動き続ける。
    pub fn hold(child: &Child) -> Option<Job> {
        // SAFETY: 名前も属性も渡さない。返るのは、この型だけが持つハンドルか、失敗の null。
        let job = unsafe {
            let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if raw.is_null() {
                return None;
            }
            Job(OwnedHandle::from_raw_handle(raw))
        };
        // SAFETY: どちらのハンドルも、借りている間は開いている。
        let held =
            unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), child.as_raw_handle()) };
        (held != 0).then_some(job)
    }

    /// まとまりの中のものをすべて止め、消えるまで待つ。止められなければ false。
    pub fn stop(&self) -> bool {
        // SAFETY: ハンドルは `self` が開いたまま持っている。
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
            return false;
        }
        let started = Instant::now();
        while self.active() != Some(0) && started.elapsed() < GONE {
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// まだ動いているものの数。
    fn active(&self) -> Option<u32> {
        let mut info = Accounting::default();
        // SAFETY: `info` は、この種類の答えと同じ形と大きさで、呼び出しの間は生きている。
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                ACCOUNTING,
                (&raw mut info).cast(),
                size_of::<Accounting>() as u32,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info.active)
    }
}
