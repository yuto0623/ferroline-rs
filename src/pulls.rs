//! GitHub のプルリクエストを読む（UI に依存しない）。
//!
//! やり取りは GitHub CLI（`gh`）に任せる。ログインの鍵は `gh` が付けるので、ferroline は鍵を
//! 読まず、受け取らず、保存もしない。送るのは、下の 2 つの問い合わせ（`query`）だけで、GitHub の
//! 側を変えるもの（`mutation`）は持たない。設定でオンにするまで、呼び出してはいけない。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::Deserialize;

use crate::avatar::GitHubRepo;
use crate::git::remote::redact;
use crate::git::watched::{Ended, capture};

/// 返事を待つ長さ
const LIMIT: Duration = Duration::from_secs(30);
/// 一度に読むプルリクエストの数
const LISTED: usize = 50;
/// 題名と本文の、画面に出す長さ（文字）
const TITLE_MAX: usize = 300;
const BODY_MAX: usize = 4000;

/// 自動テストの結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Passed,
    Failed,
    Waiting,
}

/// 一覧の 1 件。文字はどれも、ほかの人が決めたもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub draft: bool,
    pub author: String,
    /// 最後に動いた時刻（UNIX 時刻）
    pub updated: i64,
    /// 取り込むブランチの名前と、その先頭のコミット
    pub head: String,
    pub head_commit: String,
    /// 取り込む先のブランチの名前と、その先頭のコミット
    pub base: String,
    pub base_commit: String,
    /// ほかの人のリポジトリ（フォーク）から来たなら、その持ち主
    pub fork: Option<String>,
    /// 自動テストがなければ None
    pub check: Option<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// `gh` でログインしている人
    pub account: String,
    pub pulls: Vec<Pull>,
    /// 受付中のものの数。`pulls` に入りきらないことがある
    pub total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    /// 直してほしい
    Changes,
    Commented,
    /// まだ確かめていない
    Waiting,
}

/// 自動テストの内訳。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checks {
    pub total: usize,
    pub failed: usize,
    pub waiting: usize,
    /// 失敗したものの名前（読めた分だけ）
    pub failed_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub account: String,
    pub pull: Pull,
    pub state: State,
    /// 説明。書式を外した文字だけ
    pub body: String,
    /// 説明が長く、途中までしかない
    pub cut: bool,
    pub reviewers: Vec<(String, Verdict)>,
    pub checks: Checks,
}

/// 読めなかった理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// `gh` が見つからない
    NoGh,
    /// `gh` でログインしていない
    LoggedOut,
    /// ログインの期限が切れたか、取り消された
    BadLogin,
    /// 組織の決まり（SSO）で、`gh` の許可が要る
    NeedsSso,
    /// リポジトリかプルリクエストがないか、このアカウントには見えない
    NotFound,
    /// 見る権限が足りない
    Forbidden,
    /// 回数の上限
    Limited,
    /// つながらない
    Offline,
    /// 返事が来ない
    Slow,
    /// GitHub の側の不調
    Server,
    Other(String),
}

/// 読めなかったことと、そのとき分かったアカウント。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub why: Trouble,
    pub account: Option<String>,
}

impl From<Trouble> for Failure {
    fn from(why: Trouble) -> Failure {
        Failure { why, account: None }
    }
}

/// 途中でやめたら `Ok(None)`。
pub type Answer<T> = Result<Option<T>, Failure>;

/// `gh` の場所を PATH から探す。動かしはしない。
pub fn find_gh() -> Option<PathBuf> {
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    let path = crate::git::tool_path();
    // 今いるフォルダを指す、相対の場所は見ない（開いたリポジトリの中の gh.exe を動かさないため）
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

/// GitHub のリポジトリの名前として使える文字だけか。
pub fn is_plain_name(repo: &GitHubRepo) -> bool {
    [&repo.owner, &repo.repo].iter().all(|s| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            && s.chars().any(|c| c != '.')
    })
}

/// プルリクエストの GitHub の画面。届いた URL は使わず、番号から組み立てる。
pub fn page_url(repo: &GitHubRepo, number: Option<u64>) -> String {
    let base = format!("https://github.com/{}/{}", repo.owner, repo.repo);
    match number {
        Some(n) => format!("{base}/pull/{n}"),
        None => format!("{base}/pulls"),
    }
}

const FIELDS: &str = "fragment F on PullRequest { number title isDraft updatedAt \
headRefName headRefOid baseRefName baseRefOid isCrossRepository headRepositoryOwner { login } \
author { login ... on User { name } } statusCheckRollup { state } }";

/// 受付中のプルリクエストを、新しく動いた順に読む。
pub fn list(gh: &Path, repo: &GitHubRepo, cancel: &AtomicBool) -> Answer<Listing> {
    let query = format!(
        "query($owner: String!, $name: String!) {{ viewer {{ login }} \
repository(owner: $owner, name: $name) {{ pullRequests(states: OPEN, first: {LISTED}, \
orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ totalCount nodes {{ ...F }} }} }} }} {FIELDS}"
    );
    let Some(data) = ask(gh, repo, None, &query, cancel)? else {
        return Ok(None);
    };
    let account = data.account();
    let missing = || Failure {
        why: Trouble::NotFound,
        account: account.clone(),
    };
    let found = data.repository.ok_or_else(missing)?;
    let found = found.pull_requests.ok_or_else(missing)?;
    Ok(Some(Listing {
        account: account.clone().unwrap_or_default(),
        total: found.total_count,
        pulls: found.nodes.into_iter().flatten().map(Pull::from).collect(),
    }))
}

/// 1 件を詳しく読む。
pub fn detail(gh: &Path, repo: &GitHubRepo, number: u64, cancel: &AtomicBool) -> Answer<Detail> {
    // チームの名前は、ログインに別の許可（read:org）が要るので読まない
    let query = format!(
        "query($owner: String!, $name: String!, $number: Int!) {{ viewer {{ login }} \
repository(owner: $owner, name: $name) {{ pullRequest(number: $number) {{ ...F state bodyText \
latestOpinionatedReviews(first: 30) {{ nodes {{ state author {{ login ... on User {{ name }} }} }} }} \
latestReviews(first: 30) {{ nodes {{ state author {{ login ... on User {{ name }} }} }} }} \
reviewRequests(first: 30) {{ nodes {{ requestedReviewer {{ __typename \
... on User {{ login name }} ... on Bot {{ login }} }} }} }} \
statusCheckRollup {{ contexts(first: 100) {{ totalCount nodes {{ __typename \
... on CheckRun {{ name status conclusion }} ... on StatusContext {{ context state }} }} }} }} \
}} }} }} {FIELDS}"
    );
    let Some(data) = ask(gh, repo, Some(number), &query, cancel)? else {
        return Ok(None);
    };
    let account = data.account();
    let found = data.repository.and_then(|r| r.pull_request);
    let found = found.ok_or_else(|| Failure {
        why: Trouble::NotFound,
        account: account.clone(),
    })?;
    Ok(Some(found.into_detail(account.unwrap_or_default())))
}

/// `gh api graphql` を 1 回動かす。
fn ask(
    gh: &Path,
    repo: &GitHubRepo,
    number: Option<u64>,
    query: &str,
    cancel: &AtomicBool,
) -> Answer<Data> {
    if !is_plain_name(repo) {
        return Err(Trouble::NotFound.into());
    }
    let mut cmd = Command::new(gh);
    // 名前と番号は変数として渡す。`-f` は値をそのままの文字として送る（`@` などを読み替えない）
    cmd.args(["api", "graphql", "--hostname", "github.com"])
        .args(["-f", &format!("query={query}")])
        .args(["-f", &format!("owner={}", repo.owner)])
        .args(["-f", &format!("name={}", repo.repo)]);
    if let Some(n) = number {
        cmd.args(["-F", &format!("number={n}")]);
    }
    // 開いているリポジトリの設定が効かないよう、関係のないフォルダで動かす
    cmd.current_dir(std::env::temp_dir())
        .env("PATH", crate::git::tool_path())
        // 入力を求めず、知らせも出さない。利用状況の送信もさせない
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("GH_TELEMETRY", "false")
        .env("DO_NOT_TRACK", "1")
        .env("NO_COLOR", "1")
        // 通信の中身を書き出させない
        .env_remove("GH_DEBUG")
        .env_remove("DEBUG")
        .env_remove("GH_FORCE_TTY")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("GH_REPO");
    no_window(&mut cmd);
    let out = match capture(cmd, cancel, Some(LIMIT)) {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Trouble::NoGh.into()),
        Err(e) => return Err(Trouble::Other(e.to_string()).into()),
    };
    match out.ended {
        Ended::Cancelled => Ok(None),
        Ended::TimedOut => Err(Trouble::Slow.into()),
        Ended::Done => read_answer(
            out.status,
            &out.stdout,
            &String::from_utf8_lossy(&out.stderr),
        )
        .map(Some),
    }
}

/// `gh` と、`gh` が起動するものにも窓を出さない。git と同じ `DETACHED_PROCESS` だと、`gh` が
/// 起動する git などが、自分の端末の窓を開くことがある。
#[cfg(windows)]
fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn no_window(_cmd: &mut Command) {}

/// 返事を読む。`gh` は、一部だけ読めなかったときも失敗で終わるので、中身があればそれを使う。
fn read_answer(status: i32, stdout: &[u8], stderr: &str) -> Result<Data, Failure> {
    let reply: Reply = serde_json::from_slice(stdout).unwrap_or_default();
    let account = reply.data.as_ref().and_then(Data::account);
    if let Some(data) = reply.data
        && data.repository.is_some()
    {
        return Ok(data);
    }
    let why = match status {
        4 => Trouble::LoggedOut,
        _ => why_failed(&reply.errors, reply.message.as_deref(), stderr),
    };
    Err(Failure { why, account })
}

fn why_failed(errors: &[Problem], message: Option<&str>, stderr: &str) -> Trouble {
    let said = errors.iter().map(|e| e.message.as_str());
    let said: Vec<&str> = said.chain(message).chain([stderr]).collect();
    let said = said.join("\n").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
    let kind = |k: &str| errors.iter().any(|e| e.kind.as_deref() == Some(k));
    if kind("RATE_LIMITED") || kind("RATE_LIMIT") || has(&["rate limit", "http 429"]) {
        Trouble::Limited
    } else if has(&["saml", "single sign-on", "x-github-sso"]) {
        Trouble::NeedsSso
    } else if has(&["http 401", "bad credentials"]) {
        Trouble::BadLogin
    } else if has(&["gh auth login", "authentication required"]) {
        Trouble::LoggedOut
    } else if kind("NOT_FOUND") || has(&["could not resolve to a", "http 404"]) {
        Trouble::NotFound
    } else if kind("FORBIDDEN") || kind("INSUFFICIENT_SCOPES") || has(&["http 403"]) {
        Trouble::Forbidden
    } else if has(&["http 500", "http 502", "http 503", "http 504"]) {
        Trouble::Server
    } else if has(&[
        "error connecting to",
        "dial tcp",
        "no such host",
        "connection refused",
        "connectex",
        "proxyconnect",
        "network is unreachable",
        "i/o timeout",
        "tls handshake",
        "x509",
        "unexpected eof",
    ]) {
        Trouble::Offline
    } else {
        let first = errors.first().map(|e| e.message.as_str()).or(message);
        let first = first.or_else(|| stderr.lines().find(|l| !l.trim().is_empty()));
        Trouble::Other(hide_keys(first.unwrap_or("?")))
    }
}

/// 画面に出す前に、GitHub の鍵らしい文字と、URL の中のログイン情報を消す。
fn hide_keys(s: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find(word) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
        let (w, after) = rest.split_at(end);
        let key = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"]
            .iter()
            .any(|k| w.starts_with(k));
        out.push_str(if key { "***" } else { w });
        rest = after;
    }
    out.push_str(rest);
    plain(&redact(&out), 300, false).0
}

/// ほかの人が書いた文字を、画面にそのまま出せる形にする。端末の命令になる文字と、文字の並びを
/// 逆さに見せる文字を外し、長すぎるものは切る。切ったら true。
fn plain(s: &str, max: usize, lines: bool) -> (String, bool) {
    let hidden = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
    let s = s.replace("\r\n", "\n");
    let mut out = String::new();
    for (n, c) in s.trim().chars().filter(|c| !hidden(*c)).enumerate() {
        if n == max {
            out.push('…');
            return (out, true);
        }
        match c {
            '\n' if lines => out.push(c),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    // 終わりの制御文字が空白になって残らないようにする
    out.truncate(out.trim_end().len());
    (out, false)
}

fn title(s: &str) -> String {
    plain(s, TITLE_MAX, false).0
}

// ---- 返事の形 ----

#[derive(Default, Deserialize)]
#[serde(default)]
struct Reply {
    data: Option<Data>,
    errors: Vec<Problem>,
    message: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Problem {
    #[serde(rename = "type")]
    kind: Option<String>,
    message: String,
}

#[derive(Deserialize)]
struct Data {
    viewer: Option<Login>,
    repository: Option<Found>,
}

impl Data {
    fn account(&self) -> Option<String> {
        self.viewer.as_ref().map(|v| title(&v.login))
    }
}

#[derive(Deserialize)]
struct Login {
    #[serde(default)]
    login: String,
    name: Option<String>,
}

impl Login {
    /// 名前があれば名前、なければログイン名。
    fn shown(&self) -> String {
        let name = self.name.as_deref().map(title).filter(|n| !n.is_empty());
        name.unwrap_or_else(|| title(&self.login))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    pull_requests: Option<Nodes<Raw>>,
    pull_request: Option<Raw>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Nodes<T> {
    #[serde(default)]
    total_count: usize,
    #[serde(default = "Vec::new")]
    nodes: Vec<Option<T>>,
}

fn all<T>(n: Option<Nodes<T>>) -> impl Iterator<Item = T> {
    n.into_iter().flat_map(|n| n.nodes).flatten()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    number: u64,
    title: String,
    #[serde(default)]
    is_draft: bool,
    updated_at: String,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    base_ref_oid: String,
    #[serde(default)]
    is_cross_repository: bool,
    head_repository_owner: Option<Login>,
    author: Option<Login>,
    status_check_rollup: Option<Rollup>,
    state: Option<String>,
    body_text: Option<String>,
    latest_opinionated_reviews: Option<Nodes<Review>>,
    latest_reviews: Option<Nodes<Review>>,
    review_requests: Option<Nodes<Request>>,
}

#[derive(Deserialize)]
struct Rollup {
    state: Option<String>,
    contexts: Option<Nodes<Context>>,
}

#[derive(Deserialize)]
struct Context {
    name: Option<String>,
    context: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    state: Option<String>,
}

#[derive(Deserialize)]
struct Review {
    state: String,
    author: Option<Login>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    requested_reviewer: Option<Login>,
}

/// 消えた利用者
const GHOST: &str = "ghost";

impl From<Raw> for Pull {
    fn from(r: Raw) -> Pull {
        Pull::from(&r)
    }
}

impl From<&Raw> for Pull {
    fn from(r: &Raw) -> Pull {
        let updated = chrono::DateTime::parse_from_rfc3339(&r.updated_at);
        let hash = |h: &str| -> String {
            // コミットの番号として git に渡すので、それ以外の文字は受け付けない
            let ok = h.len() >= 40 && h.chars().all(|c| c.is_ascii_hexdigit());
            if ok { h.to_string() } else { String::new() }
        };
        let owner = r.head_repository_owner.as_ref().map(|o| title(&o.login));
        Pull {
            number: r.number,
            title: title(&r.title),
            draft: r.is_draft,
            author: r.author.as_ref().map_or(GHOST.into(), Login::shown),
            updated: updated.map_or(0, |t| t.timestamp()),
            head: title(&r.head_ref_name),
            head_commit: hash(&r.head_ref_oid),
            base: title(&r.base_ref_name),
            base_commit: hash(&r.base_ref_oid),
            fork: r
                .is_cross_repository
                .then(|| owner.unwrap_or_else(|| GHOST.into())),
            check: r
                .status_check_rollup
                .as_ref()
                .and_then(|c| c.state.as_deref())
                .map(check_of),
        }
    }
}

fn check_of(state: &str) -> Check {
    match state {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => Check::Passed,
        "PENDING" | "EXPECTED" => Check::Waiting,
        _ => Check::Failed,
    }
}

impl Context {
    fn check(&self) -> Check {
        match (&self.status, &self.conclusion, &self.state) {
            (Some(s), Some(end), _) if s == "COMPLETED" => check_of(end),
            (Some(_), _, _) => Check::Waiting,
            (None, _, Some(state)) => check_of(state),
            _ => Check::Waiting,
        }
    }
}

impl Raw {
    fn into_detail(self, account: String) -> Detail {
        let pull = Pull::from(&self);
        let (body, cut) = plain(self.body_text.as_deref().unwrap_or(""), BODY_MAX, true);
        let mut checks = Checks::default();
        if let Some(contexts) = self.status_check_rollup.and_then(|r| r.contexts) {
            checks.total = contexts.total_count.max(contexts.nodes.len());
            for c in contexts.nodes.into_iter().flatten() {
                match c.check() {
                    Check::Passed => {}
                    Check::Waiting => checks.waiting += 1,
                    Check::Failed => {
                        checks.failed += 1;
                        let name = c.name.or(c.context).unwrap_or_default();
                        checks.failed_names.push(title(&name));
                    }
                }
            }
        }
        // もう一度頼まれた人は、前の答えより「まだ」を先に見る
        let mut reviewers: Vec<(String, Verdict)> = Vec::new();
        let mut add = |who: String, v: Verdict| {
            if !reviewers.iter().any(|(w, _)| *w == who) {
                reviewers.push((who, v));
            }
        };
        for r in all(self.review_requests) {
            let who = r.requested_reviewer.filter(|l| !l.login.is_empty());
            add(
                who.map_or(crate::text::REVIEW_TEAM.into(), |l| l.shown()),
                Verdict::Waiting,
            );
        }
        let answers = all(self.latest_opinionated_reviews).chain(all(self.latest_reviews));
        for r in answers {
            let who = r.author.as_ref().map_or(GHOST.into(), Login::shown);
            match r.state.as_str() {
                "APPROVED" => add(who, Verdict::Approved),
                "CHANGES_REQUESTED" => add(who, Verdict::Changes),
                "DISMISSED" => add(who, Verdict::Waiting),
                "COMMENTED" => add(who, Verdict::Commented),
                _ => {}
            }
        }
        // 答えた人を先に並べる
        reviewers.sort_by_key(|(_, v)| *v == Verdict::Waiting);
        Detail {
            account,
            pull,
            state: match self.state.as_deref() {
                Some("MERGED") => State::Merged,
                Some("CLOSED") => State::Closed,
                _ => State::Open,
            },
            body,
            cut,
            reviewers,
            checks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(status: i32, stdout: &str, stderr: &str) -> Trouble {
        let e = read_answer(status, stdout.as_bytes(), stderr);
        e.err().unwrap().why
    }

    #[test]
    fn says_why_it_failed() {
        let gone = r#"{"data":{"viewer":{"login":"me"},"repository":null},"errors":[{"type":"NOT_FOUND","path":["repository"],"message":"Could not resolve to a Repository with the name 'a/b'."}]}"#;
        let e = read_answer(1, gone.as_bytes(), "gh: Could not resolve to a Repository");
        let e = e.err().unwrap();
        assert_eq!(
            (e.why, e.account.as_deref()),
            (Trouble::NotFound, Some("me"))
        );
        for (status, out, err, want) in [
            (
                4,
                "",
                "To get started with GitHub CLI, please run:  gh auth login",
                Trouble::LoggedOut,
            ),
            (
                1,
                r#"{"message":"Bad credentials"}"#,
                "gh: Bad credentials (HTTP 401)",
                Trouble::BadLogin,
            ),
            (
                1,
                r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded for user ID 1."}]}"#,
                "",
                Trouble::Limited,
            ),
            (
                1,
                r#"{"message":"You have exceeded a secondary rate limit"}"#,
                "gh: (HTTP 403)",
                Trouble::Limited,
            ),
            (
                1,
                r#"{"message":"Must have push access"}"#,
                "gh: Must have push access (HTTP 403)",
                Trouble::Forbidden,
            ),
            (
                1,
                r#"{"data":{"viewer":{"login":"me"},"repository":null},"errors":[{"type":"FORBIDDEN","message":"Resource protected by organization SAML enforcement."}]}"#,
                "",
                Trouble::NeedsSso,
            ),
            (
                1,
                r#"{"errors":[{"type":"INSUFFICIENT_SCOPES","message":"Your token has not been granted the required scopes"}]}"#,
                "",
                Trouble::Forbidden,
            ),
            (
                1,
                "",
                "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com",
                Trouble::Offline,
            ),
            (
                1,
                "",
                "Post \"https://api.github.com/graphql\": dial tcp: lookup api.github.com: no such host",
                Trouble::Offline,
            ),
            (1, "<html>", "gh: HTTP 502", Trouble::Server),
        ] {
            assert_eq!(failed(status, out, err), want, "{err} {out}");
        }
    }

    #[test]
    fn keys_never_reach_the_screen() {
        let Trouble::Other(s) = failed(
            1,
            "",
            "odd: token gho_abcDEF123 and github_pat_11AA_bb at https://me:secret@github.com/x",
        ) else {
            panic!()
        };
        assert!(
            !s.contains("abcDEF") && !s.contains("11AA") && !s.contains("secret"),
            "{s}"
        );
        assert!(s.starts_with("odd: token *** and *** at "), "{s}");
    }

    #[test]
    fn words_of_others_are_only_words() {
        assert_eq!(title(" a\u{1b}[31mb\nc\u{202e}d "), "a [31mb cd");
        assert_eq!(plain("a\r\nb\u{7}", 10, true), ("a\nb".into(), false));
        assert_eq!(plain("あいうえ", 2, false), ("あい…".into(), true));
    }

    #[test]
    fn only_plain_names_are_sent() {
        let repo = |owner: &str, repo: &str| GitHubRepo {
            owner: owner.into(),
            repo: repo.into(),
        };
        assert!(is_plain_name(&repo("example-org", "yoyaku.site_2")));
        for (o, r) in [
            ("a b", "c"),
            ("a", ".."),
            ("", "c"),
            ("a", "c?x=1"),
            ("a", "\"&calc"),
        ] {
            assert!(!is_plain_name(&repo(o, r)), "{o}/{r}");
        }
        assert_eq!(
            page_url(&repo("a", "b"), Some(24)),
            "https://github.com/a/b/pull/24"
        );
    }

    #[test]
    fn a_partial_answer_is_still_used() {
        let raw = r#"{"data":{"viewer":{"login":"me"},"repository":{"pullRequest":{
"number":7,"title":"t","updatedAt":"2026-06-21T00:00:00Z","headRefName":"x","headRefOid":"--upload-pack=calc",
"baseRefName":"main","baseRefOid":"0123456789012345678901234567890123456789","isCrossRepository":true,
"headRepositoryOwner":null,"author":null,"state":"OPEN","bodyText":"b",
"statusCheckRollup":{"state":"FAILURE","contexts":{"totalCount":4,"nodes":[
{"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"TIMED_OUT"},
{"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SKIPPED"},
{"__typename":"CheckRun","name":"e2e","status":"IN_PROGRESS","conclusion":null},
{"__typename":"StatusContext","context":"ci","state":"SUCCESS"}]}},
"latestOpinionatedReviews":{"nodes":[{"state":"APPROVED","author":{"login":"a","name":"青木"}},{"state":"CHANGES_REQUESTED","author":{"login":"b","name":null}}]},
"latestReviews":{"nodes":[{"state":"COMMENTED","author":{"login":"a","name":"青木"}},{"state":"COMMENTED","author":{"login":"c"}}]},
"reviewRequests":{"nodes":[{"requestedReviewer":{"__typename":"User","login":"b","name":null}},{"requestedReviewer":{"__typename":"Team"}},{"requestedReviewer":null}]}
}}},"errors":[{"type":"FORBIDDEN","path":["x"],"message":"no"}]}"#;
        let data = read_answer(1, raw.as_bytes(), "gh: no").ok().unwrap();
        let d = data.repository.unwrap().pull_request.unwrap();
        let d = d.into_detail("me".into());
        // git に渡す番号は、番号の形をしたものだけ
        assert_eq!(d.pull.head_commit, "");
        assert_eq!(
            (d.pull.fork.as_deref(), d.pull.author.as_str()),
            (Some("ghost"), "ghost")
        );
        assert_eq!(
            (d.checks.total, d.checks.failed, d.checks.waiting),
            (4, 1, 1)
        );
        assert_eq!(d.checks.failed_names, ["test"]);
        let got: Vec<_> = d.reviewers.iter().map(|(w, v)| (w.as_str(), *v)).collect();
        use Verdict::*;
        assert_eq!(
            got,
            [
                ("青木", Approved),
                ("c", Commented),
                ("b", Waiting),
                ("チーム", Waiting)
            ]
        );
    }
}
