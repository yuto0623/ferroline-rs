//! リモート（つなぎ先）の登録・変更・削除と、URL に埋め込まれたログイン情報を隠す処理。

use super::{GitError, GitResult, Repo};

/// 隠したログイン情報の代わりに出す印。
pub const MASK: &str = "***";

/// URL 1 つを、`scheme://`・ログイン情報・残り（ホスト以降）に分ける。
fn split_login(url: &str) -> Option<(&str, &str, &str)> {
    let start = url.find("://")? + 3;
    let rest = &url[start..];
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let mut at = rest[..host_end].rfind('@');
    // パスワードに `/` などをそのまま書いた、形の崩れた URL も隠す（ポート番号とは見分ける）
    if at.is_none()
        && let Some((_, after)) = rest[..host_end].split_once(':')
        && !after.bytes().all(|b| b.is_ascii_digit())
    {
        at = rest.rfind('@');
    }
    let at = at?;
    Some((&url[..start], &rest[..at], &rest[at + 1..]))
}

/// ssh の利用者名（`git@` など）は秘密ではなく、ないとつながらない。
fn is_ssh(scheme: &str) -> bool {
    let s = scheme.to_ascii_lowercase();
    s.starts_with("ssh") || s.ends_with("+ssh://")
}

/// 秘密になりうる部分を取り替える。`with` が None なら、その部分ごと取り除く。
fn replace_login(url: &str, with: Option<&str>) -> String {
    let (head, tail) = match split_login(url) {
        Some((scheme, login, rest)) if is_ssh(scheme) => {
            let user = login.split(':').next().unwrap_or_default();
            let hidden = match with {
                Some(mask) if login.contains(':') => format!(":{mask}"),
                _ => String::new(),
            };
            (format!("{scheme}{user}{hidden}@"), rest)
        }
        // http(s) では、名前の側にトークンを書くことがあるので、まるごと隠す
        Some((scheme, _, rest)) => match with {
            Some(mask) => (format!("{scheme}{mask}@"), rest),
            None => (scheme.to_string(), rest),
        },
        None => (String::new(), url),
    };
    let Some((path, query)) = tail.split_once('?') else {
        return head + tail;
    };
    let Some(mask) = with else {
        return head + path;
    };
    // `?access_token=…` のような書き方。`service=git-upload-pack` は git が付けるもの
    let query: Vec<String> = query
        .split('&')
        .map(|kv| match kv.split_once('=') {
            Some((k, _)) if k != "service" => format!("{k}={mask}"),
            _ => kv.to_string(),
        })
        .collect();
    format!("{head}{path}?{}", query.join("&"))
}

/// `at` にある `://` の前の、`https` などの始まり。
fn scheme_start(text: &str, at: usize) -> usize {
    let is_scheme = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    let scheme = text[..at].chars().rev().take_while(|c| is_scheme(*c));
    // 数えるのは ASCII の文字だけなので、文字数がそのまま長さになる
    at - scheme.count()
}

/// 文の中の URL から、ログイン情報（パスワード・トークン）を隠す。
/// 画面に出す URL と、git のコマンドとエラーの文は、すべてこれを通す。
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let start = scheme_start(rest, i);
        let ends = |c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '<' | '>' | '`');
        let mut end = rest[i..].find(ends).map_or(rest.len(), |n| i + n);
        // 中継の URL のように、URL の中にもう 1 つ URL があるとき
        if let Some(inner) = rest[i + 3..end].find("://") {
            end = scheme_start(rest, i + 3 + inner).max(i + 3);
        }
        out.push_str(&rest[..start]);
        out.push_str(&replace_login(&rest[start..end], Some(MASK)));
        rest = &rest[end..];
    }
    out + rest
}

/// コピーするための URL。ログイン情報は取り除く。
pub fn without_login(url: &str) -> String {
    if url.contains("://") {
        replace_login(url, None)
    } else {
        url.to_string()
    }
}

/// ログイン情報を隠した URL（[`redact`]）を直した `edited` から、保存する URL を作る。
/// つなぎ先（ホスト）が同じなら、隠した部分を元に戻す。別の場所へは引き継がず、None を返す。
pub fn unredact(edited: &str, original: &str) -> Option<String> {
    let shown = redact(original);
    if edited == shown {
        return Some(original.to_string());
    }
    if !edited.contains(MASK) {
        return Some(edited.to_string());
    }
    // `https://***@host/` までが同じか
    let origin = |url: &str| {
        let start = url.find("://")? + 3;
        let at = start + url[start..].find('@')? + 1;
        Some(at + url[at..].find('/')? + 1)
    };
    let prefix = &shown[..origin(&shown)?];
    let path = edited.strip_prefix(prefix)?;
    let (_, _, rest) = split_login(original)?;
    let kept = original.len() - rest.len() + rest.find('/')? + 1;
    (!path.contains(MASK)).then(|| format!("{}{path}", &original[..kept]))
}

/// リモートの名前や URL が使えない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteProblem {
    NameEmpty,
    NameInvalid,
    NameTaken,
    UrlEmpty,
    UrlInvalid,
}

/// リモートの名前を確かめる。`existing` は今あるリモート（変えるときは、自分を除く）。
pub fn check_remote_name(name: &str, existing: &[&str]) -> Result<(), RemoteProblem> {
    let bad = |c: char| c.is_whitespace() || c.is_control() || r"\:?*[]~^".contains(c);
    if name.is_empty() {
        Err(RemoteProblem::NameEmpty)
    } else if name.starts_with(['-', '/', '.'])
        || name.ends_with(['/', '.'])
        || name.ends_with(".lock")
        || name.contains("..")
        || name.contains("//")
        || name.contains("/.")
        || name.contains("@{")
        || name.contains(bad)
    {
        Err(RemoteProblem::NameInvalid)
    } else if existing.iter().any(|e| e.eq_ignore_ascii_case(name)) {
        // Windows では、大文字小文字だけ違う名前は同じフォルダになってしまう
        Err(RemoteProblem::NameTaken)
    } else {
        Ok(())
    }
}

/// クローンとリモートの URL を確かめる。`-` で始まるものは、オプションとして読まれかねない。
/// `ext::` のような書き方は、URL を貼っただけでコマンドが動いてしまう。
pub fn check_url(url: &str) -> Result<(), RemoteProblem> {
    if url.is_empty() {
        Err(RemoteProblem::UrlEmpty)
    } else if url.starts_with('-')
        || url.contains(|c: char| c.is_control())
        || url.split_once("::").is_some_and(|(helper, _)| {
            !helper.is_empty()
                && helper
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        Err(RemoteProblem::UrlInvalid)
    } else {
        Ok(())
    }
}

/// リモートを削除すると消えるもの。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteRemoval {
    /// 消える「origin/…」の表示の数
    pub tracking: usize,
    /// 追跡先がなくなる、手元のブランチ
    pub branches: Vec<String>,
}

impl Repo {
    pub fn add_remote(&self, name: &str, url: &str) -> GitResult<()> {
        self.run(["remote", "add", "--", name, url]).map(drop)
    }

    /// 名前と URL を変える。変わらないものには触らない。
    pub fn edit_remote(&self, old: &str, new: &str, url: Option<&str>) -> GitResult<()> {
        if old != new {
            self.run(["remote", "rename", "--", old, new])?;
        }
        match url {
            Some(url) => self.run(["remote", "set-url", "--", new, url]).map(drop),
            None => Ok(()),
        }
    }

    pub fn remove_remote(&self, name: &str) -> GitResult<()> {
        self.run(["remote", "remove", "--", name]).map(drop)
    }

    /// プッシュだけ別の URL にしているときの、その URL。
    pub fn push_urls(&self, name: &str) -> GitResult<Vec<String>> {
        let out = self.run_raw(["config", "--get-all", &format!("remote.{name}.pushurl")])?;
        Ok(out.stdout.lines().map(str::to_string).collect())
    }

    /// `name` を削除すると消えるものを調べる。何も変えない。
    pub fn remote_removal(&self, name: &str) -> GitResult<RemoteRemoval> {
        // 名前に `*` などは使えないので、そのまま渡せる
        let refs = self.run([
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/remotes/{name}/"),
        ])?;
        let head = format!("refs/remotes/{name}/HEAD");
        let tracking = refs.lines().filter(|r| *r != head).count();
        // 設定がないと終了コード 1 になる
        let out = self.run_raw(["config", "--get-regexp", r"^branch\..*\.remote$"])?;
        let mut branches: Vec<String> = out
            .stdout
            .lines()
            .filter_map(|l| {
                let (key, remote) = l.rsplit_once(".remote ")?;
                let branch = key.strip_prefix("branch.")?;
                (remote == name).then(|| branch.to_string())
            })
            .collect();
        // 消したブランチの設定だけが残っていることがある
        let local = self.run([
            "for-each-ref",
            "--format=%(refname:lstrip=2)",
            "refs/heads/",
        ])?;
        branches.retain(|b| local.lines().any(|l| l == b));
        branches.sort();
        branches.dedup();
        Ok(RemoteRemoval { tracking, branches })
    }

    /// 1 つのリモートだけをフェッチする。手元のブランチは動かさない。
    pub fn fetch_remote(&self, remote: &str, prune: bool) -> GitResult<()> {
        self.refuse_mirror(remote)?;
        let mut args = vec!["-c", super::ops::NOT_INTO_SUBMODULES, "fetch"];
        if prune {
            args.push("--prune");
        }
        args.extend(["--", remote]);
        self.run(args).map(drop)
    }

    /// ミラーの設定（`+refs/heads/*:refs/heads/*` など）では、フェッチが手元のブランチを
    /// 直接書き換えてしまう。強制更新になりうるので断る。
    pub(super) fn refuse_mirror(&self, remote: &str) -> GitResult<()> {
        let specs = self.run_raw(["config", "--get-all", &format!("remote.{remote}.fetch")])?;
        if specs.stdout.lines().any(writes_local_branches) {
            return Err(GitError {
                command: format!("git fetch {remote}"),
                message: "このリモートのフェッチは、手元のブランチを直接書き換える設定です".into(),
            });
        }
        Ok(())
    }
}

/// フェッチの設定（refspec）が、手元のブランチに直接書き込むか。
fn writes_local_branches(spec: &str) -> bool {
    let Some((_, dst)) = spec.split_once(':') else {
        return false;
    };
    let dst = dst.trim();
    dst.starts_with("refs/heads/") || dst.starts_with("heads/") || dst.starts_with("refs/*")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_refspecs_are_refused() {
        assert!(writes_local_branches("+refs/heads/*:refs/heads/*"));
        assert!(writes_local_branches("+refs/*:refs/*"));
        assert!(!writes_local_branches(
            "+refs/heads/*:refs/remotes/origin/*"
        ));
        assert!(!writes_local_branches("^refs/heads/wip"));
        assert!(!writes_local_branches("refs/heads/main"));
    }

    #[test]
    fn secrets_in_urls_are_hidden() {
        for (text, want) in [
            (
                "https://me:s3cret@example.com/a.git",
                "https://***@example.com/a.git",
            ),
            (
                "https://ghp_token@example.com/a",
                "https://***@example.com/a",
            ),
            ("https://me:p@ss@example.com/a", "https://***@example.com/a"),
            (
                "https://me:p/s3cret@example.com/a",
                "https://***@example.com/a",
            ),
            ("HTTPS://me:s3cret@example.com", "HTTPS://***@example.com"),
            (
                "ssh://git:s3cret@example.com/a",
                "ssh://git:***@example.com/a",
            ),
            ("ssh://git@example.com:22/a", "ssh://git@example.com:22/a"),
            ("git@example.com:a/b.git", "git@example.com:a/b.git"),
            (
                "https://example.com:8080/a@b",
                "https://example.com:8080/a@b",
            ),
            (
                "https://example.com/a?private_token=s3cret&x",
                "https://example.com/a?private_token=***&x",
            ),
            ("file:///C:/作業 場所/a.git", "file:///C:/作業 場所/a.git"),
            (
                "fatal: '予約https://me:s3cret@a.example/x/' と https://b.example/ と\nhttps://t@c.example",
                "fatal: '予約https://***@a.example/x/' と https://b.example/ と\nhttps://***@c.example",
            ),
            (
                "https://p.example/https://me:s3cret@a.example/x",
                "https://p.example/https://***@a.example/x",
            ),
            ("", ""),
        ] {
            assert_eq!(redact(text), want);
        }
    }

    #[test]
    fn copied_urls_have_no_login() {
        assert_eq!(
            without_login("https://me:s3cret@example.com/a.git?token=x"),
            "https://example.com/a.git"
        );
        assert_eq!(
            without_login("ssh://git:pw@example.com/a"),
            "ssh://git@example.com/a"
        );
        assert_eq!(without_login("git@example.com:a/b"), "git@example.com:a/b");
        assert_eq!(without_login(r"C:\作業\a.git"), r"C:\作業\a.git");
    }

    #[test]
    fn hidden_login_stays_on_its_host() {
        let original = "https://me:s3cret@example.com/a.git";
        let edit = |s: &str| unredact(s, original);
        assert_eq!(
            edit("https://***@example.com/a.git").as_deref(),
            Some(original)
        );
        assert_eq!(
            edit("https://***@example.com/b.git").as_deref(),
            Some("https://me:s3cret@example.com/b.git")
        );
        assert_eq!(edit("https://***@evil.example/a.git"), None);
        assert_eq!(edit("https://***@example.com.evil.example/a"), None);
        assert_eq!(
            edit("https://example.com/a.git").as_deref(),
            Some("https://example.com/a.git")
        );
    }

    #[test]
    fn names_and_urls_that_git_would_misread() {
        use RemoteProblem::*;
        let name = |n: &str| check_remote_name(n, &["origin"]);
        assert_eq!(name("upstream"), Ok(()));
        assert_eq!(name("予約/本番"), Ok(()));
        assert_eq!(name(""), Err(NameEmpty));
        assert_eq!(name("Origin"), Err(NameTaken));
        for bad in [
            "-f", "--mirror", "a b", "a..b", "a:b", "/a", "a/", "x.lock", "a*",
        ] {
            assert_eq!(name(bad), Err(NameInvalid), "{bad}");
        }
        assert_eq!(check_url(""), Err(UrlEmpty));
        for bad in ["--upload-pack=calc", "-x", "ext::sh -c x", "a\nb"] {
            assert_eq!(check_url(bad), Err(UrlInvalid), "{bad}");
        }
        for good in [
            "https://e.example/a",
            "git@[::1]:a/b",
            "ssh://[::1]/a",
            "C:/作業 場所/a",
            "../a",
        ] {
            assert_eq!(check_url(good), Ok(()), "{good}");
        }
    }
}
