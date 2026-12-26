//! プルリクエストを、身代わりの `gh` と一時フォルダのリポジトリで確かめる。
//! GitHub にはつながず、本物の `gh` も動かさない。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ferroline::avatar::GitHubRepo;
use ferroline::git::pull_request::{Opening, plan_opening};
use ferroline::git::{GitResult, Repo};
use ferroline::pulls::{self, Check, Pull, State, Trouble, Verdict};
use serde_json::json;

/// 一時フォルダに置いた、身代わりの `gh`。
struct Fake {
    dir: tempfile::TempDir,
    gh: PathBuf,
}

impl Fake {
    fn new() -> Fake {
        let exe = std::env::current_exe().unwrap();
        let name = format!("examples/fake_gh{}", std::env::consts::EXE_SUFFIX);
        let built = exe.ancestors().map(|d| d.join(&name)).find(|p| p.is_file());
        let built = built.expect("先に cargo build --example fake_gh");
        let dir = tempfile::tempdir().unwrap();
        let gh = dir
            .path()
            .join(format!("gh{}", std::env::consts::EXE_SUFFIX));
        fs::copy(built, &gh).unwrap();
        fs::create_dir(dir.path().join("fake_gh")).unwrap();
        Fake { dir, gh }
    }
    fn put(&self, name: &str, body: impl ToString) {
        fs::write(self.dir.path().join("fake_gh").join(name), body.to_string()).unwrap();
    }
    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("fake_gh/calls.log")).unwrap_or_default()
    }
}

fn site() -> GitHubRepo {
    GitHubRepo {
        owner: "example-org".into(),
        repo: "yoyaku-site".into(),
    }
}

fn go() -> AtomicBool {
    AtomicBool::new(false)
}

fn node(number: u64, head: &str, commit: &str, base: &str) -> serde_json::Value {
    json!({
        "number": number, "title": format!("題名 {number}"), "isDraft": false,
        "updatedAt": "2026-06-21T00:00:00Z", "headRefName": head, "headRefOid": commit,
        "baseRefName": "main", "baseRefOid": base, "isCrossRepository": false,
        "headRepositoryOwner": {"login": "example-org"},
        "author": {"login": "lina-demo", "name": "Lina Berg"},
        "statusCheckRollup": {"state": "SUCCESS"}
    })
}

#[test]
fn reads_the_list_and_one_pull_request() {
    let fake = Fake::new();
    let hash = "a".repeat(40);
    let mut failed = node(23, "feature/calendar", &hash, &hash);
    failed["statusCheckRollup"]["state"] = json!("FAILURE");
    failed["author"] = json!(null);
    let mut none = node(21, "x", &hash, &hash);
    none["statusCheckRollup"] = json!(null);
    none["isCrossRepository"] = json!(true);
    fake.put(
        "list.json",
        json!({"data": {"viewer": {"login": "aoki-demo"}, "repository": {"pullRequests": {
            "totalCount": 60, "nodes": [node(24, "feature/mail", &hash, &hash), failed, none]
        }}}}),
    );
    let l = pulls::list(&fake.gh, &site(), &go()).unwrap().unwrap();
    assert_eq!(
        (l.account.as_str(), l.total, l.pulls.len()),
        ("aoki-demo", 60, 3)
    );
    assert_eq!(l.pulls[0].author, "Lina Berg");
    let checks: Vec<_> = l.pulls.iter().map(|p| p.check).collect();
    assert_eq!(checks, [Some(Check::Passed), Some(Check::Failed), None]);
    assert_eq!(l.pulls[2].fork.as_deref(), Some("example-org"));

    let mut one = node(24, "feature/mail", &hash, &hash);
    one["state"] = json!("OPEN");
    one["bodyText"] = json!("説明\n$(calc) `whoami`");
    one["latestOpinionatedReviews"] = json!({"nodes": [{"state": "APPROVED", "author": {"login": "aoki-demo", "name": "青木 みなと"}}]});
    fake.put(
        "24.json",
        json!({"data": {"viewer": {"login": "aoki-demo"}, "repository": {"pullRequest": one}}}),
    );
    let d = pulls::detail(&fake.gh, &site(), 24, &go())
        .unwrap()
        .unwrap();
    assert_eq!(
        (d.state, d.body.as_str()),
        (State::Open, "説明\n$(calc) `whoami`")
    );
    assert_eq!(
        d.reviewers,
        [("青木 みなと".to_string(), Verdict::Approved)]
    );

    // 送るのは、読むだけの問い合わせと、リポジトリの名前と、番号だけ
    let calls = fake.calls();
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert!(call.starts_with("false api graphql --hostname github.com -f query=query("));
        assert!(call.contains("-f owner=example-org -f name=yoyaku-site"));
        assert!(!call.contains("mutation") && !call.contains(" auth "));
    }
    assert!(calls[1].ends_with("-F number=24") && !calls[0].contains("number="));
}

#[test]
fn says_what_went_wrong() {
    let fake = Fake::new();
    let why = |fake: &Fake| pulls::list(&fake.gh, &site(), &go()).unwrap_err().why;
    for (error, want) in [
        (
            "4\nTo get started with GitHub CLI, please run:  gh auth login",
            Trouble::LoggedOut,
        ),
        ("1\ngh: Bad credentials (HTTP 401)", Trouble::BadLogin),
        (
            "1\ngh: API rate limit exceeded (HTTP 403)",
            Trouble::Limited,
        ),
        ("1\nerror connecting to api.github.com", Trouble::Offline),
    ] {
        fake.put("error.txt", error);
        assert_eq!(why(&fake), want);
    }
    fs::remove_file(fake.dir.path().join("fake_gh/error.txt")).unwrap();
    let gone = pulls::detail(&fake.gh, &site(), 99, &go()).unwrap_err();
    assert_eq!(
        (gone.why, gone.account.as_deref()),
        (Trouble::NotFound, Some("aoki-demo"))
    );
    let nowhere = fake.dir.path().join("no/gh.exe");
    assert_eq!(
        pulls::list(&nowhere, &site(), &go()).unwrap_err().why,
        Trouble::NoGh
    );
    // おかしな名前では、gh を起動もしない
    let before = fake.calls();
    let odd = GitHubRepo {
        owner: "a".into(),
        repo: "b\"&calc".into(),
    };
    assert_eq!(
        pulls::list(&fake.gh, &odd, &go()).unwrap_err().why,
        Trouble::NotFound
    );
    assert_eq!(fake.calls(), before);
}

#[test]
fn waiting_can_be_stopped() {
    let fake = Fake::new();
    fake.put("wait.txt", 60_000);
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    std::thread::scope(|s| {
        let asked = s.spawn(|| pulls::list(&fake.gh, &site(), &cancel));
        while fake.calls().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(asked.join().unwrap(), Ok(None));
    });
    assert!(start.elapsed() < Duration::from_secs(40));
    // 起動した子まで止まっていれば、exe を消せる
    #[cfg(windows)]
    {
        let gone = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            fs::remove_file(&fake.gh).is_ok()
        });
        assert!(gone, "gh か、その子が動いたまま");
    }
}

// ---- 手元の git ----

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(p: &Path, name: &str, body: &str) -> String {
    fs::write(p.join(name), body).unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", name]);
    git(p, &["rev-parse", "HEAD"])
}

struct Both {
    _dir: tempfile::TempDir,
    /// 手元
    p: PathBuf,
    /// リモートの代わりのフォルダ
    server: PathBuf,
    repo: Repo,
}

/// main だけを取得した手元と、feature（#24）と、ほかの人の変更（#21）が届いているリモート。
fn both() -> (Both, Pull, Pull) {
    let dir = tempfile::tempdir().unwrap();
    let (server, p) = (dir.path().join("server"), dir.path().join("site"));
    fs::create_dir(&server).unwrap();
    git(&server, &["init", "-q", "-b", "main"]);
    let me = |p: &Path| {
        for (k, v) in [
            ("user.name", "Tester"),
            ("user.email", "tester@example.invalid"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
        ] {
            git(p, &["config", k, v]);
        }
    };
    me(&server);
    let base = commit(&server, "a.txt", "1\n");
    git(dir.path(), &["clone", "-q", "server", "site"]);
    me(&p);
    git(&server, &["switch", "-qc", "feature"]);
    commit(&server, "b.txt", "1\n");
    let head = commit(&server, "c.txt", "1\n");
    git(&server, &["update-ref", "refs/pull/24/head", &head]);
    git(&server, &["switch", "-qc", "tmp", "main"]);
    let forked = commit(&server, "d.txt", "1\n");
    git(&server, &["update-ref", "refs/pull/21/head", &forked]);
    git(&server, &["switch", "-q", "main"]);
    git(&server, &["branch", "-qD", "tmp"]);
    let pull = |number, head: &str, commit: &str, fork: Option<&str>| Pull {
        number,
        title: "t".into(),
        draft: false,
        author: "a".into(),
        updated: 0,
        head: head.into(),
        head_commit: commit.into(),
        base: "main".into(),
        base_commit: base.clone(),
        fork: fork.map(str::to_string),
        check: None,
    };
    let repo = Repo::open(&p).unwrap();
    let own = pull(24, "feature", &head, None);
    let others = pull(21, "main", &forked, Some("someone"));
    (
        Both {
            _dir: dir,
            p,
            server,
            repo,
        },
        own,
        others,
    )
}

fn open(b: &Both, pull: &Pull) -> (Opening, GitResult<Option<()>>) {
    let how = plan_opening(pull, "origin", &b.repo.refs().unwrap());
    let done = b.repo.open_pull(pull, "origin", &how, &go());
    (how, done)
}

#[test]
fn shows_files_only_from_what_is_here() {
    let (b, own, _) = both();
    // 手元になければ、つながずに「ない」と分かる
    assert!(b.repo.pull_contents(&own, "origin").unwrap().is_none());
    b.repo.fetch_pull(&own, "origin", &go()).unwrap().unwrap();
    let c = b.repo.pull_contents(&own, "origin").unwrap().unwrap();
    assert_eq!(
        (c.from.as_str(), c.commits.len()),
        (own.base_commit.as_str(), 2)
    );
    let files: Vec<_> = c.detail.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(files, ["b.txt", "c.txt"]);
    // 取得しただけでは、ブランチも FETCH_HEAD もできない
    assert_eq!(
        git(&b.p, &["for-each-ref", "refs/heads", "--format=%(refname)"]),
        "refs/heads/main"
    );
    assert!(!git(&b.p, &["for-each-ref"]).contains("feature"));
    assert!(!b.p.join(".git/FETCH_HEAD").exists());

    // 見たあとに更新されていたら、別のものを黙って見せない
    let mut old = own.clone();
    old.head_commit = "b".repeat(40);
    let e = b.repo.fetch_pull(&old, "origin", &go()).unwrap_err();
    assert_eq!(e.message, ferroline::text::PULL_MOVED_ON);
}

#[test]
fn opens_a_branch_of_the_same_repository() {
    let (b, own, _) = both();
    fs::write(b.p.join("a.txt"), "書きかけ\n").unwrap();
    let (how, done) = open(&b, &own);
    assert_eq!(
        how,
        Opening::Track {
            branch: "feature".into()
        }
    );
    done.unwrap().unwrap();
    assert_eq!(git(&b.p, &["branch", "--show-current"]), "feature");
    assert_eq!(git(&b.p, &["rev-parse", "HEAD"]), own.head_commit);
    assert_eq!(
        git(&b.p, &["rev-parse", "--abbrev-ref", "@{u}"]),
        "origin/feature"
    );
    // 書きかけの変更はそのまま
    assert_eq!(fs::read_to_string(b.p.join("a.txt")).unwrap(), "書きかけ\n");
    // もう手元にあれば、切り替えるだけ。自分のコミットは動かさない
    let mine = commit(&b.p, "mine.txt", "1\n");
    git(&b.p, &["switch", "-q", "main"]);
    let (how, done) = open(&b, &own);
    assert_eq!(
        how,
        Opening::Switch {
            branch: "feature".into(),
            same: false
        }
    );
    assert!(!how.connects());
    done.unwrap().unwrap();
    assert_eq!(git(&b.p, &["rev-parse", "HEAD"]), mine);
}

#[test]
fn never_mixes_up_branches_of_the_same_name() {
    let (b, own, others) = both();
    // 手元に、関係のない feature がある
    git(&b.p, &["branch", "feature"]);
    let (how, done) = open(&b, &own);
    assert_eq!(
        how,
        Opening::New {
            branch: "pr-24".into()
        }
    );
    done.unwrap().unwrap();
    assert_eq!(git(&b.p, &["rev-parse", "HEAD"]), own.head_commit);
    assert_eq!(git(&b.p, &["rev-parse", "feature"]), own.base_commit);
    // ほかの人の「main」から来たものを、手元の main と取りちがえない
    let (how, done) = open(&b, &others);
    assert_eq!(
        how,
        Opening::New {
            branch: "pr-21".into()
        }
    );
    done.unwrap().unwrap();
    assert_eq!(git(&b.p, &["rev-parse", "main"]), own.base_commit);
    let tracks = Command::new("git")
        .current_dir(&b.p)
        .args(["config", "branch.pr-21.remote"])
        .output()
        .unwrap();
    assert!(!tracks.status.success(), "追跡先ができている");
}

#[test]
fn stops_without_losing_anything() {
    let (b, own, _) = both();
    // 上書きになる変更があれば、切り替えない
    fs::write(b.p.join("b.txt"), "書きかけ\n").unwrap();
    let (_, done) = open(&b, &own);
    assert!(done.is_err());
    assert_eq!(fs::read_to_string(b.p.join("b.txt")).unwrap(), "書きかけ\n");
    assert_eq!(git(&b.p, &["branch", "--show-current"]), "main");
    assert!(b.repo.refs().unwrap().find("refs/heads/feature").is_none());

    // やめる印が立っていれば、何も変えずに終わる
    let how = Opening::Track {
        branch: "feature".into(),
    };
    let stop = AtomicBool::new(true);
    assert!(
        b.repo
            .open_pull(&own, "origin", &how, &stop)
            .unwrap()
            .is_none()
    );
    // おかしな名前は、git に渡さない
    for name in ["--detach", "a b", "@{-1}", "x..y"] {
        let how = Opening::Track {
            branch: name.into(),
        };
        let e = b.repo.open_pull(&own, "origin", &how, &go()).unwrap_err();
        assert_eq!(e.message, ferroline::text::PULL_BAD_NAME, "{name}");
    }
    assert_eq!(git(&b.p, &["branch", "--show-current"]), "main");
    assert!(b.server.exists());
}
