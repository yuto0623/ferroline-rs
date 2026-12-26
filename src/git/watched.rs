//! 時間のかかる git を、進み具合を読みながら動かし、途中でやめられるようにする。
//! クローンと、裏で動かす自動フェッチ、行ごとの作者に使う。

use std::ffi::OsStr;
use std::io::{Read, Write as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{GitError, GitResult, Repo, describe, git_command, remote};

/// やめさせるための印を見る間隔。
const TICK: Duration = Duration::from_millis(50);
/// git が終わってから、残りの出力を待つ長さ。git が残した常駐のもの（ログインの仕組みなど）が
/// 出力をつかんだままでも、いつまでも待たない。
const DRAIN: Duration = Duration::from_millis(300);
/// 失敗の理由として覚えておく行の数。
const KEPT_LINES: usize = 60;

/// どう終わったか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Done,
    /// `cancel` でやめた
    Cancelled,
    /// `limit` を過ぎたのでやめた
    TimedOut,
}

/// 見張りながら動かすときの指定。
pub struct Watch<'a> {
    pub envs: &'a [(&'a str, &'a str)],
    /// 立てると、git と、git が起動したものをすべて止める
    pub cancel: &'a AtomicBool,
    pub limit: Option<Duration>,
    /// git が進み具合を書くたびに、その行を渡す
    pub on_line: &'a mut dyn FnMut(&str),
}

/// `dir` で git を動かし、終わるまで待つ。
pub fn run_watched<S: AsRef<OsStr>>(dir: &Path, args: &[S], watch: Watch<'_>) -> GitResult<Ended> {
    let args: Vec<_> = args.iter().map(|a| a.as_ref().to_owned()).collect();
    let error = |message: String| GitError {
        command: describe(&args),
        message,
    };
    let mut cmd = git_command();
    cmd.current_dir(dir)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .args(&args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(watch.envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    own_group(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| error(e.to_string()))?;
    let group = Group::of(&child);

    let (tx, rx) = channel::<Vec<u8>>();
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = err.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
    }

    let started = Instant::now();
    let mut lines = Lines::default();
    let mut kept: Vec<String> = Vec::new();
    let mut take = |line: &str| {
        (watch.on_line)(line);
        if !is_progress(line) {
            kept.push(remote::redact(line));
            if kept.len() > KEPT_LINES {
                kept.remove(0);
            }
        }
    };
    let status = loop {
        let mut closed = false;
        match rx.recv_timeout(TICK) {
            Ok(bytes) => lines.push(&bytes, &mut take),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => closed = true,
        }
        if let Some(status) = child.try_wait().map_err(|e| error(e.to_string()))? {
            while let Ok(bytes) = rx.recv_timeout(DRAIN) {
                lines.push(&bytes, &mut take);
            }
            break status;
        }
        let ended = if watch.cancel.load(Ordering::Relaxed) {
            Ended::Cancelled
        } else if watch.limit.is_some_and(|l| started.elapsed() > l) {
            Ended::TimedOut
        } else {
            if closed {
                // 出力だけ先に閉じたときに、休まず回り続けない
                std::thread::sleep(TICK);
            }
            continue;
        };
        group.stop(&mut child);
        return Ok(ended);
    };
    lines.finish(&mut take);
    if status.success() {
        return Ok(Ended::Done);
    }
    let message = kept.join("\n");
    Err(error(if message.is_empty() {
        format!("exit code {}", status.code().unwrap_or(-1))
    } else {
        message
    }))
}

/// `dir` で git を動かし、標準出力を 1 行ずつ `on_line` に渡す。`cancel` を立てるとやめる。
/// `input` は標準入力に渡す。
pub(super) fn stream(
    dir: &Path,
    args: &[&str],
    input: Option<Arc<[u8]>>,
    cancel: &AtomicBool,
    on_line: &mut dyn FnMut(&[u8]),
) -> GitResult<Ended> {
    let args: Vec<_> = args.iter().map(std::ffi::OsString::from).collect();
    let error = |message: String| GitError {
        command: describe(&args),
        message,
    };
    let mut cmd = git_command();
    cmd.current_dir(dir)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .args(&args)
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    own_group(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| error(e.to_string()))?;
    let group = Group::of(&child);
    if let (Some(mut to), Some(input)) = (child.stdin.take(), input) {
        // 途中でやめると書けなくなるが、それは失敗ではない
        std::thread::spawn(move || to.write_all(&input));
    }
    // 出力を溜めすぎないよう、受け取るのを待ってから次を読む
    let (tx, rx) = sync_channel::<Vec<u8>>(16);
    let mut out = child.stdout.take().expect("標準出力をつないでいる");
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 << 10];
        while let Ok(n @ 1..) = out.read(&mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut err = child.stderr.take().expect("エラー出力をつないでいる");
    let failure = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = err.read_to_end(&mut text);
        String::from_utf8_lossy(&text).trim().to_string()
    });

    let mut rest: Vec<u8> = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            group.stop(&mut child);
            return Ok(Ended::Cancelled);
        }
        match rx.recv_timeout(TICK) {
            Ok(bytes) => {
                rest.extend_from_slice(&bytes);
                let Some(end) = rest.iter().rposition(|b| *b == b'\n') else {
                    continue;
                };
                rest[..end].split(|b| *b == b'\n').for_each(&mut *on_line);
                rest.drain(..=end);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = child.wait().map_err(|e| error(e.to_string()))?;
    if status.success() {
        return Ok(Ended::Done);
    }
    let message = failure.join().unwrap_or_default();
    Err(error(if message.is_empty() {
        format!("exit code {}", status.code().unwrap_or(-1))
    } else {
        remote::redact(&message)
    }))
}

/// 最後まで読んだ出力。
pub struct Captured {
    pub ended: Ended,
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// `cmd` を動かし、出力を全部受け取る。`cancel` を立てるか `limit` を過ぎると、`cmd` から
/// 生まれたものごと止める。窓を出さない指定は、呼ぶ側が付けておく。
pub fn capture(
    mut cmd: Command,
    cancel: &AtomicBool,
    limit: Option<Duration>,
) -> std::io::Result<Captured> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    own_group(&mut cmd);
    let mut child = cmd.spawn()?;
    let group = Group::of(&child);
    let stdout = child.stdout.take().map(collect);
    let stderr = child.stderr.take().map(collect);
    let started = Instant::now();
    let (ended, status) = loop {
        if let Some(status) = child.try_wait()? {
            break (Ended::Done, status.code().unwrap_or(-1));
        }
        let ended = if cancel.load(Ordering::Relaxed) {
            Ended::Cancelled
        } else if limit.is_some_and(|l| started.elapsed() > l) {
            Ended::TimedOut
        } else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        group.stop(&mut child);
        break (ended, -1);
    };
    let take = |out: Option<Collected>| out.map(Collected::take).unwrap_or_default();
    Ok(Captured {
        ended,
        status,
        stdout: take(stdout),
        stderr: take(stderr),
    })
}

/// 別のスレッドで読み溜めている出力。
struct Collected {
    bytes: Arc<Mutex<Vec<u8>>>,
    closed: Receiver<()>,
}

fn collect(mut from: impl Read + Send + 'static) -> Collected {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let (tx, closed) = channel();
    let to = bytes.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 << 10];
        while let Ok(n @ 1..) = from.read(&mut buf) {
            let mut to = to.lock().unwrap_or_else(|e| e.into_inner());
            to.extend_from_slice(&buf[..n]);
        }
        let _ = tx.send(());
    });
    Collected { bytes, closed }
}

impl Collected {
    /// 残りを読み終えるのを待って取り出す。残された常駐のものが出力をつかんだままなら、
    /// 新しく届かなくなったところで切り上げる。
    fn take(self) -> Vec<u8> {
        let len = || self.bytes.lock().unwrap_or_else(|e| e.into_inner()).len();
        let mut before = len();
        while let Err(RecvTimeoutError::Timeout) = self.closed.recv_timeout(DRAIN) {
            let now = len();
            if now == before {
                break;
            }
            before = now;
        }
        std::mem::take(&mut self.bytes.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// git の出力を行に分ける。進み具合は `\r` で上書きされるので、それも区切りにする。
#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn push(&mut self, bytes: &[u8], take: &mut impl FnMut(&str)) {
        for &b in bytes {
            if b == b'\r' || b == b'\n' {
                self.finish(take);
            } else {
                self.0.push(b);
            }
        }
    }

    fn finish(&mut self, take: &mut impl FnMut(&str)) {
        let line = String::from_utf8_lossy(&self.0);
        let line = line.trim();
        if !line.is_empty() {
            take(line);
        }
        self.0.clear();
    }
}

/// 進み具合の行か（失敗の理由には入れない）。
fn is_progress(line: &str) -> bool {
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    line.starts_with("Cloning into ")
        || line.starts_with("Enumerating objects:")
        || line.starts_with("Total ")
        || progress(line).is_some()
}

/// `Receiving objects:  45% (45/100), 1.20 MiB | 600.00 KiB/s` の、段階の名前と割合。
pub fn progress(line: &str) -> Option<(&str, u8)> {
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    let (stage, rest) = line.split_once(':')?;
    // 件数まで見て、たまたま「%」を含む失敗の文と分ける
    let (percent, _) = rest.trim_start().split_once("% (")?;
    let percent: u8 = percent.parse().ok().filter(|p| *p <= 100)?;
    Some((stage, percent))
}

/// git と、git が起動したもの（通信や展開をするもの）のまとまり。
/// 親だけを止めると、残ったものがファイルをつかんだまま書き続ける。
#[cfg(windows)]
struct Group(Option<super::job::Job>);

#[cfg(windows)]
impl Group {
    fn of(child: &Child) -> Group {
        Group(super::job::Job::hold(child))
    }

    fn stop(&self, child: &mut Child) {
        if !self.0.as_ref().is_some_and(|job| job.stop()) {
            kill_tree(child.id());
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// まとまりに入れられなかったときの止め方。親をたどれるものだけを止める。
#[cfg(windows)]
fn kill_tree(id: u32) {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let mut kill = Command::new(Path::new(&root).join("System32").join("taskkill.exe"));
    kill.args(["/T", "/F", "/PID", &id.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    super::hide_console(&mut kill);
    let _ = kill.status();
}

#[cfg(not(windows))]
struct Group;

#[cfg(not(windows))]
impl Group {
    fn of(_child: &Child) -> Group {
        Group
    }

    fn stop(&self, child: &mut Child) {
        // git は SIGTERM を受けると、途中のファイルを片づけてから終わる
        let group = format!("-{}", child.id());
        let _ = Command::new("kill").args(["-TERM", "--", &group]).status();
        for _ in 0..60 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(TICK);
        }
        let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(windows)]
fn own_group(_cmd: &mut Command) {}

#[cfg(not(windows))]
fn own_group(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
}

/// 裏のフェッチの結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuietFetch {
    /// 新しい変更が届いた
    Changed,
    Unchanged,
    /// ほかの操作のために、途中でやめた
    Stopped,
}

/// `dir` で読み取りの git を動かす。`cancel` を立てるとやめて、None を返す。
pub(super) fn run_until(
    dir: &Path,
    args: &[&str],
    cancel: &AtomicBool,
) -> GitResult<Option<String>> {
    let error = |message: String| {
        let args: Vec<_> = args.iter().map(std::ffi::OsString::from).collect();
        GitError {
            command: describe(&args),
            message,
        }
    };
    let mut cmd = git_command();
    cmd.current_dir(dir)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    let out = capture(cmd, cancel, None).map_err(|e| error(e.to_string()))?;
    if out.ended != Ended::Done {
        return Ok(None);
    }
    if out.status == 0 {
        return Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()));
    }
    let message = String::from_utf8_lossy(&out.stderr);
    Err(error(match message.trim() {
        "" => format!("exit code {}", out.status),
        m => remote::redact(m),
    }))
}

impl Repo {
    /// 読み取りの git を動かす。`cancel` を立てるとやめて、None を返す。
    pub(super) fn run_until(
        &self,
        args: &[&str],
        cancel: &AtomicBool,
    ) -> GitResult<Option<String>> {
        run_until(self.root(), args, cancel)
    }

    /// 自動フェッチの対象にするリモート。まとめてのフェッチから外してあるものは除く。
    pub fn auto_fetch_remotes(&self) -> GitResult<Vec<String>> {
        let out = self.run_raw([
            "config",
            "--type=bool",
            "--get-regexp",
            r"^remote\..*\.(skipfetchall|skipdefaultupdate)$",
        ])?;
        let skipped: Vec<&str> = out
            .stdout
            .lines()
            .filter_map(|l| l.strip_suffix(" true")?.strip_prefix("remote."))
            .filter_map(|l| Some(l.rsplit_once('.')?.0))
            .collect();
        let urls = self.remote_urls()?;
        Ok(urls
            .into_iter()
            .filter(|(name, url)| !url.is_empty() && !skipped.contains(&name.as_str()))
            .map(|(name, _)| name)
            .collect())
    }

    /// 新しい変更があるかを、裏で静かに確かめる。
    ///
    /// ログインの画面も入力待ちも出さず、保存済みのログインで入れなければ失敗にする。
    /// 手元のブランチ・作業ツリー・`FETCH_HEAD` は変えず、サブモジュールの先へもつながない。
    pub fn fetch_quietly(
        &self,
        name: &str,
        cancel: &AtomicBool,
        limit: Duration,
    ) -> GitResult<QuietFetch> {
        self.refuse_mirror(name)?;
        let before = self.tracking(name)?;
        let ssh = self.silent_ssh()?;
        let args = [
            "-c",
            "credential.interactive=false",
            "fetch",
            "--no-write-fetch-head",
            "--no-auto-maintenance",
            "--no-recurse-submodules",
            "--",
            name,
        ];
        let envs = [
            // Git Credential Manager の画面
            ("GCM_INTERACTIVE", "never"),
            // ほかのログインの窓。空にすると、設定に何があっても出さない
            ("GIT_ASKPASS", ""),
            ("SSH_ASKPASS_REQUIRE", "never"),
            ("GIT_SSH_COMMAND", ssh.as_str()),
        ];
        let ended = run_watched(
            self.root(),
            &args,
            Watch {
                envs: &envs,
                cancel,
                limit: Some(limit),
                on_line: &mut |_| {},
            },
        )?;
        match ended {
            Ended::Cancelled => Ok(QuietFetch::Stopped),
            Ended::TimedOut => Err(GitError {
                command: format!("git fetch {name}"),
                message: "時間がかかりすぎたので、途中でやめました".into(),
            }),
            Ended::Done if self.tracking(name)? == before => Ok(QuietFetch::Unchanged),
            Ended::Done => Ok(QuietFetch::Changed),
        }
    }

    /// リモートブランチの今の位置。
    fn tracking(&self, name: &str) -> GitResult<String> {
        self.run([
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            &format!("refs/remotes/{name}/"),
        ])
    }

    /// いつもの ssh に、「何も聞かない」指定を足したもの。
    fn silent_ssh(&self) -> GitResult<String> {
        let env = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let configured = match env("GIT_SSH_COMMAND") {
            Some(cmd) => Some(cmd),
            None => self.config_get("core.sshCommand")?,
        };
        Ok(silent_ssh_command(configured, env("GIT_SSH")))
    }
}

fn silent_ssh_command(command: Option<String>, program: Option<String>) -> String {
    let base = command
        .filter(|c| !c.trim().is_empty())
        .or_else(|| program.map(|p| format!("\"{}\"", p.replace('\\', "/"))))
        .unwrap_or_else(|| "ssh".into());
    // PuTTY の仲間（plink・TortoiseGitPlink）は書き方が違う
    let option = if base.to_ascii_lowercase().contains("plink") {
        "-batch"
    } else {
        "-oBatchMode=yes"
    };
    format!("{base} {option}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines_are_told_from_errors() {
        let line = "Receiving objects:  45% (45/100), 1.20 MiB | 600.00 KiB/s";
        assert_eq!(progress(line), Some(("Receiving objects", 45)));
        assert_eq!(
            progress("remote: Compressing objects: 100% (3/3), done."),
            Some(("Compressing objects", 100))
        );
        for quiet in [
            "Cloning into 'a'...",
            "remote: Enumerating objects: 5, done.",
            "remote: Total 5 (delta 0), reused 0 (delta 0)",
        ] {
            assert!(is_progress(quiet), "{quiet}");
        }
        for error in [
            "fatal: repository 'x' not found",
            "remote: Permission denied",
            "error: 50% of it is broken",
            "fatal: unable to access 'https://e.example/a%20b/': x",
        ] {
            assert!(!is_progress(error), "{error}");
        }
    }

    /// 親が先に終わったものは、親をたどっても見つからない。それも止めないと、
    /// クローンをやめても、作りかけのフォルダをつかまれたままで片づけられない。
    #[test]
    fn cancelling_stops_what_lost_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let beat = dir.path().join("beat");
        let size = || std::fs::metadata(&beat).map_or(0, |m| m.len());
        // 起動したものだけが残って書き続ける（止め損ねても 20 秒ほどで終わる）
        let alias = "alias.hold=!(for i in $(seq 100); do echo x >> beat; sleep 0.2; done &); \
                     sleep 20";
        let cancel = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let started = Instant::now();
                while size() == 0 && started.elapsed() < Duration::from_secs(15) {
                    std::thread::sleep(TICK);
                }
                cancel.store(true, Ordering::Relaxed);
            });
            let watch = Watch {
                envs: &[],
                cancel: &cancel,
                limit: None,
                on_line: &mut |_| {},
            };
            let end = run_watched(dir.path(), &["-c", alias, "hold"], watch);
            assert_eq!(end.unwrap(), Ended::Cancelled);
        });
        let stopped_at = size();
        assert!(stopped_at > 0, "動き出していない");
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(size(), stopped_at, "止めたあとも書き続けている");
    }

    #[test]
    fn output_is_split_at_carriage_returns() {
        let mut lines = Lines::default();
        let mut seen = Vec::new();
        let mut take = |l: &str| seen.push(l.to_string());
        // 日本語の途中で切れても、つないでから読む
        let text = "a: 1%\ra: 2%\r\n失敗".as_bytes();
        let (head, tail) = text.split_at(text.len() - 2);
        lines.push(head, &mut take);
        lines.push(tail, &mut take);
        lines.finish(&mut take);
        assert_eq!(seen, ["a: 1%", "a: 2%", "失敗"]);
    }

    #[test]
    fn ssh_never_asks() {
        let s = |c: Option<&str>, p: Option<&str>| {
            silent_ssh_command(c.map(Into::into), p.map(Into::into))
        };
        assert_eq!(s(None, None), "ssh -oBatchMode=yes");
        assert_eq!(s(Some("ssh -i k"), None), "ssh -i k -oBatchMode=yes");
        assert_eq!(
            s(
                None,
                Some(r"C:\Program Files\TortoiseGit\bin\TortoiseGitPlink.exe")
            ),
            "\"C:/Program Files/TortoiseGit/bin/TortoiseGitPlink.exe\" -batch"
        );
    }
}
