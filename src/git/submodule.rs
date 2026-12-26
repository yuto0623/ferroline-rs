//! サブモジュール（中に入っている別のリポジトリ）の一覧と、記録された位置への合わせ方。
//!
//! 外へつなぐのは `submodule_update` だけ。つなぐ先と、つながずに済むかは、先に
//! `submodule_plan` で分かる。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::create::remove_created;
use super::parse::Head;
use super::undo::Kind;
use super::watched::{Ended, Watch, run_watched};
use super::worktree::same_path;
use super::{GitError, GitResult, Repo};

/// 親のリポジトリが覚えている、サブモジュールの位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Gitlink {
    pub path: String,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    pub name: String,
    pub path: String,
    /// `.gitmodules` に書いてある URL。`../` で始まることがある
    pub url: String,
    /// 記録された位置。コンフリクトしているときは None
    pub recorded: Option<String>,
    /// 中身を取得してあるか
    pub fetched: bool,
}

impl Submodule {
    /// 画面に出す名前（フォルダの名前）。
    pub fn title(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// 取得してあるサブモジュールの、今のようす。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Drift {
    /// 記録された位置と違うコミットにいる
    pub moved: bool,
    /// 中に、コミットしていない変更か、追加していないファイルがある
    pub dirty: bool,
}

/// 合わせられない理由。どれも、何も変えずに止まっている。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// 中に書きかけの変更がある
    Changed(Vec<String>),
    /// 移ると上書きされる、Git に入れていないファイルがある
    InTheWay(Vec<String>),
    /// 中でマージ・リベース・不具合探しなどの途中
    Busy,
    /// どのブランチにもないコミットの上にいる。移ると見失う
    Loose(usize),
    /// 親のほうで、この位置がコンフリクトしている
    Conflicted,
    /// 取得していないはずの場所に、ファイルがある
    Occupied,
}

/// これからすること。まだ何も変えず、つないでもいない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub path: String,
    /// 今の位置。まだ取得していなければ None
    pub from: Option<String>,
    pub to: String,
    /// つなぐ先（置き換えの設定を当てたあと。ログイン情報が入っていることがある）
    pub url: String,
    /// つなぐか。記録された位置が手元にあれば、つながない
    pub connects: bool,
    pub held: Option<Held>,
}

/// `.gitmodules` の中身から、名前・場所・URL を取り出す。
fn parse_modules(out: &str) -> Vec<(String, String, String)> {
    let mut all: Vec<(String, String, String)> = Vec::new();
    for entry in out.split('\0') {
        let Some((key, value)) = entry.split_once('\n') else {
            continue;
        };
        let Some((name, field)) = key
            .strip_prefix("submodule.")
            .and_then(|k| k.rsplit_once('.'))
        else {
            continue;
        };
        let at = match all.iter().position(|(n, ..)| n == name) {
            Some(at) => at,
            None => {
                all.push((name.to_string(), String::new(), String::new()));
                all.len() - 1
            }
        };
        match field {
            "path" => all[at].1 = value.to_string(),
            "url" => all[at].2 = value.to_string(),
            _ => {}
        }
    }
    all.retain(|(_, path, _)| !path.is_empty());
    all
}

/// 状態の一覧（`--porcelain=v2`）から、サブモジュールのようすを取り出す。
fn parse_drift(out: &str) -> Vec<(String, Drift)> {
    let read = |line: &str| {
        // `1 .M SCMU モード×3 ハッシュ×2 場所`。`u` はコンフリクトで、モードとハッシュが 1 つずつ多い
        let (skip, rest) = match line.split_at_checked(2)? {
            ("1 ", rest) => (7, rest),
            ("u ", rest) => (9, rest),
            _ => return None,
        };
        let mut f = rest.splitn(skip + 1, ' ');
        let sub = f.nth(1)?.strip_prefix('S')?.as_bytes().to_vec();
        let path = f.nth(skip - 2)?;
        let drift = Drift {
            moved: sub.first() == Some(&b'C'),
            dirty: sub.get(1) == Some(&b'M') || sub.get(2) == Some(&b'U'),
        };
        Some((path.to_string(), drift))
    };
    out.split('\0').filter_map(read).collect()
}

/// `../ui.git` のような書き方を、親のつなぎ先からの場所に直す（git と同じ決まり）。
fn resolve(base: &str, url: &str) -> String {
    if !url.starts_with("./") && !url.starts_with("../") {
        return url.to_string();
    }
    let mut base = base.trim_end_matches(['/', '\\']);
    let (mut rest, mut joint) = (url, '/');
    loop {
        if let Some(r) = rest.strip_prefix("../") {
            rest = r;
            if let Some(at) = base.rfind(['/', '\\']) {
                base = &base[..at];
            } else if let Some(at) = base.rfind(':') {
                base = &base[..at];
                joint = ':';
            } else {
                base = ".";
            }
        } else if let Some(r) = rest.strip_prefix("./") {
            rest = r;
        } else {
            break;
        }
    }
    format!("{base}{joint}{}", rest.trim_end_matches('/'))
}

impl Repo {
    /// 記録しているサブモジュールの位置。コンフリクトしているものは、`hash` が空。
    pub(super) fn gitlinks(&self) -> GitResult<Vec<Gitlink>> {
        let out = self.run(["ls-files", "-s", "-z"])?;
        let mut all: Vec<Gitlink> = Vec::new();
        for line in out.split('\0') {
            let Some((meta, path)) = line.split_once('\t') else {
                continue;
            };
            let mut f = meta.split(' ');
            let (Some("160000"), Some(hash), Some(stage)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            if all.last().is_some_and(|l| l.path == path) {
                continue;
            }
            all.push(Gitlink {
                path: path.to_string(),
                hash: if stage == "0" { hash } else { "" }.to_string(),
            });
        }
        Ok(all)
    }

    /// サブモジュールの一覧。使っていなければ git を起動しない。
    pub fn submodules(&self) -> GitResult<Vec<Submodule>> {
        if !self.root().join(".gitmodules").is_file() {
            return Ok(Vec::new());
        }
        let (config, links) = std::thread::scope(|s| {
            let config = s.spawn(|| {
                // 1 つも書かれていないと、失敗の番号で終わる
                self.run_raw([
                    "config",
                    "-f",
                    ".gitmodules",
                    "-z",
                    "--get-regexp",
                    r"^submodule\..*\.(path|url)$",
                ])
            });
            (super::ops::join(config), self.gitlinks())
        });
        let (config, links) = (config?, links?);
        let all = parse_modules(&config.stdout).into_iter();
        Ok(all
            .filter_map(|(name, path, url)| {
                // 書いてあるだけで、記録のないものは使われていない
                let link = links.iter().find(|l| l.path == path)?;
                Some(Submodule {
                    fetched: self.submodule_dir(&path).join(".git").exists(),
                    recorded: (!link.hash.is_empty()).then(|| link.hash.clone()),
                    name,
                    path,
                    url,
                })
            })
            .collect())
    }

    pub fn submodule_dir(&self, path: &str) -> PathBuf {
        self.root().join(path)
    }

    /// 記録された位置とずれているもの、中に変更があるもの。何もなければ入らない。
    pub fn submodule_drift(
        &self,
        paths: &[String],
        cancel: &AtomicBool,
    ) -> GitResult<Option<Vec<(String, Drift)>>> {
        if paths.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let mut args = vec![
            "--literal-pathspecs",
            "status",
            "--porcelain=v2",
            "-z",
            "--no-renames",
            "--ignore-submodules=none",
            "--",
        ];
        args.extend(paths.iter().map(String::as_str));
        Ok(self.run_until(&args, cancel)?.map(|o| parse_drift(&o)))
    }

    fn submodule(&self, path: &str) -> GitResult<Submodule> {
        let mut all = self.submodules()?.into_iter();
        all.find(|s| s.path == path).ok_or_else(|| GitError {
            command: "git submodule".into(),
            message: crate::text::SUBMODULE_GONE.into(),
        })
    }

    /// 取得してあるサブモジュールを開く。
    fn open_submodule(&self, path: &str) -> GitResult<Repo> {
        let dir = self.submodule_dir(path);
        let inner = Repo::open_with_git(&dir)?;
        // `.git` が壊れていると、git は親のリポジトリを開いてしまう
        if same_path(inner.root(), self.root()) || same_path(inner.common_dir(), self.common_dir())
        {
            return Err(GitError {
                command: format!("git -C {path} rev-parse"),
                message: crate::text::SUBMODULE_BROKEN.into(),
            });
        }
        Ok(inner)
    }

    /// 記録された位置に合わせるとき、何をするかを調べる。つながず、何も変えない。
    pub fn submodule_plan(&self, path: &str) -> GitResult<Plan> {
        let sub = self.submodule(path)?;
        let Some(to) = sub.recorded.clone() else {
            return Ok(Plan {
                path: path.to_string(),
                from: None,
                to: String::new(),
                url: String::new(),
                connects: false,
                held: Some(Held::Conflicted),
            });
        };
        if !sub.fetched {
            let kept = self.git_dir().join("modules").join(&sub.name).exists();
            let dir = std::fs::read_dir(self.submodule_dir(path));
            let occupied = dir.is_ok_and(|mut d| d.next().is_some());
            return Ok(Plan {
                path: path.to_string(),
                from: None,
                to,
                url: self.submodule_url(&sub)?,
                // 前に取得したものが残っていれば、つながずに済むことが多いが、確かではない
                connects: true,
                held: (occupied && !kept).then_some(Held::Occupied),
            });
        }
        let inner = self.open_submodule(path)?;
        let connects = !inner.has_commit(&to)?;
        let remote = inner.submodule_remote()?;
        let url = match &remote {
            Some(r) => inner.run(["remote", "get-url", r])?.trim().to_string(),
            None => String::new(),
        };
        let from = match inner.read_head()? {
            Head::Detached(hash) => hash,
            Head::Branch(_) => {
                let out = inner.run_raw(["rev-parse", "--verify", "-q", "HEAD"])?;
                out.stdout.trim().to_string()
            }
        };
        let held = inner.held(if connects { None } else { Some(&to) })?;
        Ok(Plan {
            path: path.to_string(),
            from: Some(from),
            to,
            url,
            connects,
            held,
        })
    }

    /// 中（`self` はサブモジュール）を `to` に移すと失われるものがあるか。
    fn held(&self, to: Option<&str>) -> GitResult<Option<Held>> {
        if self.is_bisecting() {
            return Ok(Some(Held::Busy));
        }
        let changed = self.run([
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=no",
            "--ignore-submodules=none",
        ])?;
        let changed: Vec<String> = changed
            .split('\0')
            .filter_map(|e| e.get(3..).map(str::to_string))
            .collect();
        // コンフリクトは、変更ではなく途中の操作として伝える
        if self.nothing_else_running()?.is_err() {
            return Ok(Some(Held::Busy));
        }
        if !changed.is_empty() {
            return Ok(Some(Held::Changed(changed)));
        }
        if let Some(to) = to {
            let files = self.pull_blockers("HEAD", to)?;
            if !files.is_empty() {
                return Ok(Some(Held::InTheWay(files)));
            }
        }
        if let Head::Detached(head) = self.read_head()? {
            let mut args = vec!["rev-list", "--count", &head, "--not"];
            args.extend(["--branches", "--tags", "--remotes"]);
            args.extend(to);
            args.push("--");
            let count = self.run(&args)?;
            if let Ok(n @ 1..) = count.trim().parse() {
                return Ok(Some(Held::Loose(n)));
            }
        }
        Ok(None)
    }

    fn has_commit(&self, hash: &str) -> GitResult<bool> {
        let out = self.run_raw(["cat-file", "-e", &format!("{hash}^{{commit}}")])?;
        Ok(out.status == 0)
    }

    /// サブモジュールの中で使うつなぎ先（git と同じく、ふつうは origin）。
    fn submodule_remote(&self) -> GitResult<Option<String>> {
        let all = self.remotes()?;
        let origin = all.iter().find(|r| *r == "origin").cloned();
        Ok(origin.or_else(|| all.into_iter().next()))
    }

    /// まだ取得していないサブモジュールの、つなぐ先。
    fn submodule_url(&self, sub: &Submodule) -> GitResult<String> {
        let set = self.config_get(&format!("submodule.{}.url", sub.name))?;
        let url = match set.filter(|u| !u.is_empty()) {
            Some(url) => url,
            None => {
                let base = match self.read_head()? {
                    Head::Branch(full) => {
                        let name = full.strip_prefix("refs/heads/").unwrap_or(&full);
                        self.config_get(&format!("branch.{name}.remote"))?
                    }
                    Head::Detached(_) => None,
                };
                let base = base.filter(|r| r != ".").unwrap_or_else(|| "origin".into());
                let base = self.config_get(&format!("remote.{base}.url"))?;
                let here = || self.root().to_string_lossy().into_owned();
                resolve(&base.unwrap_or_else(here), &sub.url)
            }
        };
        if url.starts_with('-') {
            return Ok(url);
        }
        // 置き換えの設定（`url.*.insteadOf`）を当てる。つながない
        let out = self.run(["ls-remote", "--get-url", &url])?;
        Ok(out.trim().to_string())
    }

    /// 記録された位置に合わせる。`plan` を見せたあとに変わっていたら、何もせずに理由を返す。
    /// やめたら `Ok(None)`。やめられるのは取得している間だけで、ファイルを入れ替え始めたら
    /// 最後まで動く（途中で止めると、半端な状態で残る）。
    pub fn submodule_update(
        &self,
        plan: &Plan,
        cancel: &AtomicBool,
    ) -> GitResult<Option<Result<(), Held>>> {
        let now = self.submodule_plan(&plan.path)?;
        if let Some(held) = now.held {
            return Ok(Some(Err(held)));
        }
        if (&now.to, &now.url) != (&plan.to, &plan.url) || now.from != plan.from {
            return Err(GitError {
                command: "git submodule update".into(),
                message: crate::text::SUBMODULE_MOVED.into(),
            });
        }
        if now.from.is_none() {
            return Ok(self.submodule_get(&plan.path, cancel)?.then_some(Ok(())));
        }
        let inner = self.open_submodule(&plan.path)?;
        if now.connects {
            if !inner.fetch_commit(&plan.to, cancel)? {
                return Ok(None);
            }
            // 取得している間に、中で変わったかもしれない
            if let Some(held) = inner.held(Some(&plan.to))? {
                return Ok(Some(Err(held)));
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let to = super::parse::short(&plan.to).to_string();
        // サブモジュールをタブで開けば、「元に戻す」で前の位置に戻れる
        inner.recorded(Kind::Checkout { to }, |r| r.checkout_detached(&plan.to))?;
        Ok(Some(Ok(())))
    }

    /// `hash` を取りに行く。やめたら false。
    fn fetch_commit(&self, hash: &str, cancel: &AtomicBool) -> GitResult<bool> {
        let missing = || GitError {
            command: format!("git fetch ({})", super::parse::short(hash)),
            message: crate::text::RECORDED_NOT_FOUND.into(),
        };
        let remote = self.submodule_remote()?.ok_or_else(missing)?;
        self.refuse_mirror(&remote)?;
        // どのブランチからも辿れない位置が記録されていることがあり、そのときは名指しで頼む
        for wanted in [None, Some(hash)] {
            let mut args = vec!["fetch", "--no-recurse-submodules", "--", &remote];
            args.extend(wanted);
            let ended = run_watched(
                self.root(),
                &args,
                Watch {
                    envs: &[],
                    cancel,
                    limit: None,
                    on_line: &mut |_| {},
                },
            );
            match ended {
                Ok(Ended::Done) => {}
                Err(_) if cancel.load(Ordering::Relaxed) => return Ok(false),
                Ok(_) => return Ok(false),
                Err(_) if wanted.is_some() => return Err(missing()),
                Err(e) => return Err(e),
            }
            if self.has_commit(hash)? {
                return Ok(true);
            }
        }
        Err(missing())
    }

    /// まだ取得していないサブモジュールを取得する。やめたら false（取りかけは片づける）。
    fn submodule_get(&self, path: &str, cancel: &AtomicBool) -> GitResult<bool> {
        let sub = self.submodule(path)?;
        let plain = Path::new(&sub.name).components();
        let plain = plain
            .into_iter()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        let store = self.git_dir().join("modules").join(&sub.name);
        // 前からあるものは、うまくいかなくても消さない
        let ours = (plain && !store.exists()).then_some(store);
        let key = format!("submodule.{}", sub.name);
        let was_set = self.config_get(&format!("{key}.url"))?.is_some();
        let args = [
            "--literal-pathspecs",
            "submodule",
            "update",
            "--init",
            "--checkout",
            "--progress",
            "--",
            path,
        ];
        let ended = run_watched(
            self.root(),
            &args,
            Watch {
                envs: &[],
                cancel,
                limit: None,
                on_line: &mut |_| {},
            },
        );
        if matches!(ended, Ok(Ended::Done)) {
            return Ok(true);
        }
        if let Some(store) = ours {
            let dir = self.submodule_dir(path);
            remove_created(&store)
                .and_then(|()| remove_created(&dir))
                .and_then(|()| std::fs::create_dir_all(&dir))
                .map_err(|e| GitError {
                    command: format!("rmdir {}", store.display()),
                    message: format!("{}\n{e}", crate::text::HALF_MADE_LEFT),
                })?;
            if !was_set {
                let _ = self.run_raw(["config", "--local", "--remove-section", &key]);
            }
        }
        match ended {
            Err(e) if !cancel.load(Ordering::Relaxed) => Err(e),
            _ => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_file() {
        let out = "submodule.ui.path\nlibs/ui\0submodule.ui.url\n../ui.git\0\
                   submodule.a.b.url\nhttps://x.test/b\0submodule.a.b.path\nb c\0submodule.z.url\nq\0";
        let all = parse_modules(out);
        assert_eq!(
            all,
            [
                ("ui".into(), "libs/ui".into(), "../ui.git".into()),
                ("a.b".into(), "b c".into(), "https://x.test/b".into()),
            ]
        );
    }

    #[test]
    fn drift_of_submodules() {
        let h = "121b32cab74a56a0b432993059ceed6f63d293e7";
        let out = format!(
            "1 .M SC.U 160000 160000 160000 {h} {h} libs/my ui\0\
             1 .M S.M. 160000 160000 160000 {h} {h} b\0\
             1 .M N... 100644 100644 100644 {h} {h} f\0\
             u UU SC.. 160000 160000 160000 160000 {h} {h} {h} c\0? new\0"
        );
        let d = |moved, dirty| Drift { moved, dirty };
        assert_eq!(
            parse_drift(&out),
            [
                ("libs/my ui".to_string(), d(true, true)),
                ("b".into(), d(false, true)),
                ("c".into(), d(true, false)),
            ]
        );
    }

    #[test]
    fn relative_urls() {
        let https = "https://github.com/acme/site.git";
        for (base, url, want) in [
            (https, "https://x.test/a", "https://x.test/a"),
            (https, "../ui.git", "https://github.com/acme/ui.git"),
            (https, "../../o/ui", "https://github.com/o/ui"),
            (https, "./ui", "https://github.com/acme/site.git/ui"),
            ("git@h:acme/site", "../ui", "git@h:acme/ui"),
            ("git@h:site", "../ui", "git@h:ui"),
            ("C:/w/site", "../ui", "C:/w/ui"),
        ] {
            assert_eq!(resolve(base, url), want, "{base} {url}");
        }
    }
}
