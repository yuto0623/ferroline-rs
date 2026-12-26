//! サブモジュールの一覧と、記録された位置への合わせ方を、一時フォルダのリポジトリで確かめる。
//! つなぐ先も手元のフォルダで、外へはつながない。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::sync::atomic::AtomicBool;

use ferroline::git::Repo;
use ferroline::git::submodule::{Held, Plan};

/// 手元のフォルダからサブモジュールを取るのは、git の初めの設定では断られる。
fn allow_local() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: ほかのスレッドが環境変数を読み書きする前に、1 度だけ呼ぶ。
        unsafe {
            std::env::set_var("GIT_CONFIG_COUNT", "1");
            std::env::set_var("GIT_CONFIG_KEY_0", "protocol.file.allow");
            std::env::set_var("GIT_CONFIG_VALUE_0", "always");
        }
    });
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output();
    let out = out.unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn name_me(p: &Path) {
    for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "tester@example.invalid"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        git(p, &["config", k, v]);
    }
}

fn commit(p: &Path, name: &str, body: &str) -> String {
    fs::write(p.join(name), body).unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", name]);
    git(p, &["rev-parse", "HEAD"])
}

struct Site {
    dir: tempfile::TempDir,
    repo: Repo,
    /// ui の 2 つのコミット。記録しているのは新しいほう
    ui: [String; 2],
}

const UI: &str = "libs/共通 ui";

impl Site {
    fn new() -> Site {
        allow_local();
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let p = dir.path().join(name);
            fs::create_dir(&p).unwrap();
            git(&p, &["init", "-q", "-b", "main"]);
            name_me(&p);
            p
        };
        let ui = make("ui");
        let ui = [commit(&ui, "b.css", "1"), commit(&ui, "b.css", "2")];
        let p = make("site");
        commit(&p, "a.txt", "1");
        git(&p, &["submodule", "add", "-q", "--name", "ui", "../ui", UI]);
        git(&p, &["commit", "-qm", "ui"]);
        let repo = Repo::open(&p).unwrap();
        name_me(&repo.submodule_dir(UI));
        Site { dir, repo, ui }
    }
    fn inner(&self) -> PathBuf {
        self.repo.submodule_dir(UI)
    }
    fn plan(&self) -> Plan {
        self.repo.submodule_plan(UI).unwrap()
    }
    fn update(&self, plan: &Plan) -> Option<Result<(), Held>> {
        self.repo
            .submodule_update(plan, &AtomicBool::new(false))
            .unwrap()
    }
    fn at(&self) -> String {
        git(&self.inner(), &["rev-parse", "HEAD"])
    }
    /// 位置が違うか・中に変更があるか
    fn drift(&self) -> (bool, bool) {
        let none = AtomicBool::new(false);
        let all = self.repo.submodule_drift(&[UI.into()], &none).unwrap();
        let all = all.unwrap();
        all.first()
            .map_or((false, false), |(_, d)| (d.moved, d.dirty))
    }
}

#[test]
fn moving_back_to_the_recorded_place() {
    let s = Site::new();
    let all = s.repo.submodules().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!((all[0].title(), all[0].name.as_str()), ("共通 ui", "ui"));
    assert!(all[0].fetched && all[0].recorded.as_ref() == Some(&s.ui[1]));
    assert_eq!(s.drift(), (false, false));

    git(&s.inner(), &["checkout", "-q", &s.ui[0]]);
    assert_eq!(s.drift(), (true, false));
    // 記録された位置が手元にあるので、つなぐ先がなくなっていても合わせられる
    fs::rename(s.dir.path().join("ui"), s.dir.path().join("away")).unwrap();
    let plan = s.plan();
    assert!(!plan.connects && plan.held.is_none());
    assert_eq!((plan.from.as_ref(), &plan.to), (Some(&s.ui[0]), &s.ui[1]));
    assert_eq!(s.update(&plan), Some(Ok(())));
    assert_eq!((s.at(), s.drift()), (s.ui[1].clone(), (false, false)));
    // 見せたあとに変わっていたら、何もしない
    let none = AtomicBool::new(false);
    assert!(s.repo.submodule_update(&plan, &none).is_err());
}

#[test]
fn unfinished_work_inside_is_kept() {
    let s = Site::new();
    let inner = s.inner();
    git(&inner, &["checkout", "-q", &s.ui[0]]);
    let plan = s.plan();
    let held = |want: Held| {
        assert_eq!(s.plan().held.as_ref(), Some(&want));
        // 見せたときは何もなかったとしても、止まる
        assert_eq!(s.update(&plan), Some(Err(want)));
        assert_ne!(s.at(), s.ui[1]);
    };
    fs::write(inner.join("b.css"), "書きかけ").unwrap();
    assert_eq!(s.drift(), (true, true));
    held(Held::Changed(vec!["b.css".into()]));
    assert_eq!(fs::read_to_string(inner.join("b.css")).unwrap(), "書きかけ");
    git(&inner, &["checkout", "-q", "--", "b.css"]);

    // どのブランチにもないコミット
    let lost = commit(&inner, "c.css", "3");
    let plan = Plan {
        from: Some(lost.clone()),
        ..plan
    };
    assert_eq!(s.plan().held, Some(Held::Loose(1)));
    assert_eq!(s.update(&plan), Some(Err(Held::Loose(1))));
    assert_eq!(s.at(), lost);
}

#[test]
fn ignored_files_in_the_way_are_kept() {
    let s = Site::new();
    let inner = s.inner();
    // 記録された位置で増えるファイルと同じ名前のものが、無視されて手元にある
    let new = commit(&inner, "local.env", "from git");
    git(s.repo.root(), &["commit", "-qam", "move"]);
    git(&inner, &["checkout", "-q", &s.ui[1]]);
    git(&inner, &["branch", "-f", "main", &new]);
    fs::write(s.repo.git_dir().join("modules/ui/info/exclude"), "*.env\n").unwrap();
    fs::write(inner.join("local.env"), "mine").unwrap();
    let want = Held::InTheWay(vec!["local.env".into()]);
    assert_eq!(s.plan().held, Some(want.clone()));
    assert_eq!(s.update(&s.plan()), Some(Err(want)));
    assert_eq!(fs::read_to_string(inner.join("local.env")).unwrap(), "mine");
}

#[test]
fn missing_commits_are_fetched_only_when_asked() {
    let s = Site::new();
    // ほかの人が ui を進め、親がその位置を記録した
    let new = commit(&s.dir.path().join("ui"), "b.css", "3");
    let link = format!("160000,{new},{UI}");
    git(s.repo.root(), &["update-index", "--cacheinfo", &link]);
    git(s.repo.root(), &["commit", "-qm", "bump"]);
    let plan = s.plan();
    assert!(plan.connects && plan.url.ends_with("/ui"), "{plan:?}");
    // 調べただけでは取りに行かない
    let known = |h: &str| {
        let out = Command::new("git")
            .current_dir(s.inner())
            .args(["cat-file", "-e", h])
            .output();
        out.unwrap().status.success()
    };
    assert!(!known(&new));
    // やめれば何も変わらない
    let stop = AtomicBool::new(true);
    assert_eq!(s.repo.submodule_update(&plan, &stop).unwrap(), None);
    assert_eq!(s.at(), s.ui[1]);
    assert_eq!(s.update(&plan), Some(Ok(())));
    assert_eq!(s.at(), new);

    // つなぐ先にない位置
    let link = format!("160000,{},{UI}", "1".repeat(40));
    git(s.repo.root(), &["update-index", "--cacheinfo", &link]);
    let none = AtomicBool::new(false);
    let e = s.repo.submodule_update(&s.plan(), &none).unwrap_err();
    assert_eq!(e.message, ferroline::text::RECORDED_NOT_FOUND);
    assert_eq!(s.at(), new);
}

#[test]
fn a_fresh_clone_gets_its_submodule() {
    let s = Site::new();
    let p = s.dir.path().join("clone");
    git(s.dir.path(), &["clone", "-q", "site", "clone"]);
    let repo = Repo::open(&p).unwrap();
    assert!(!repo.submodules().unwrap()[0].fetched);
    let plan = repo.submodule_plan(UI).unwrap();
    // `../ui` は、クローン元の隣を指す
    let ui = s.dir.path().join("ui");
    assert!(
        ferroline::git::worktree::same_path(Path::new(&plan.url), &ui),
        "{}",
        plan.url
    );
    assert!(plan.connects && plan.from.is_none() && plan.held.is_none());

    // やめたら、取りかけも設定も残さない
    let stop = AtomicBool::new(true);
    assert_eq!(repo.submodule_update(&plan, &stop).unwrap(), None);
    assert!(!p.join(".git/modules/ui").exists());
    assert!(repo.submodule_dir(UI).is_dir());
    assert_eq!(repo.config_get("submodule.ui.url").unwrap(), None);

    let none = AtomicBool::new(false);
    assert_eq!(repo.submodule_update(&plan, &none).unwrap(), Some(Ok(())));
    assert_eq!(
        git(&repo.submodule_dir(UI), &["rev-parse", "HEAD"]),
        s.ui[1]
    );

    // ファイルが置いてある場所には取得しない
    let q = s.dir.path().join("clone2");
    git(s.dir.path(), &["clone", "-q", "site", "clone2"]);
    let repo = Repo::open(&q).unwrap();
    fs::write(repo.submodule_dir(UI).join("mine"), "x").unwrap();
    assert_eq!(repo.submodule_plan(UI).unwrap().held, Some(Held::Occupied));
}

#[test]
fn fetching_the_parent_does_not_reach_into_submodules() {
    let s = Site::new();
    git(
        s.dir.path(),
        &["clone", "-q", "--recurse-submodules", "site", "clone"],
    );
    let p = s.dir.path().join("clone");
    let repo = Repo::open(&p).unwrap();
    // 親と ui の両方が進む
    let new = commit(&s.dir.path().join("ui"), "b.css", "3");
    git(&s.inner(), &["fetch", "-q"]);
    git(&s.inner(), &["checkout", "-q", &new]);
    git(s.repo.root(), &["commit", "-qam", "bump"]);
    repo.fetch(true).unwrap();
    let inner = repo.submodule_dir(UI);
    let out = Command::new("git")
        .current_dir(&inner)
        .args(["cat-file", "-e", &new])
        .output();
    assert!(
        !out.unwrap().status.success(),
        "サブモジュールの先まで取りに行った"
    );
    git(&p, &["rev-parse", "--verify", "origin/main"]);
}

/// 中でサブモジュールを使っている worktree は消さない。使っていなければ消せる。
#[test]
fn worktrees_with_submodules() {
    use ferroline::git::worktree::{Added, Removed, Stays};
    let s = Site::new();
    let none = AtomicBool::new(false);
    git(s.repo.root(), &["branch", "side"]);
    let at = s.dir.path().join("side");
    let added = s.repo.add_worktree(&at, "side", &none).unwrap();
    assert!(matches!(added, Some(Added::Done)));
    let there = Repo::open(&at).unwrap();
    let plan = there.submodule_plan(UI).unwrap();
    assert_eq!(there.submodule_update(&plan, &none).unwrap(), Some(Ok(())));
    let r = s.repo.worktree_removal(&at, &none).unwrap().unwrap();
    assert_eq!(r.stays, Some(Stays::Submodules(vec![UI.into()])));

    git(s.repo.root(), &["branch", "side2"]);
    let at = s.dir.path().join("side2");
    s.repo.add_worktree(&at, "side2", &none).unwrap();
    // 取得していない場所に置いたファイルも、失わせない
    let mine = at.join(UI).join("mine");
    fs::write(&mine, "x").unwrap();
    let r = s.repo.worktree_removal(&at, &none).unwrap().unwrap();
    assert!(matches!(r.stays, Some(Stays::Changed(_))), "{r:?}");
    fs::remove_file(&mine).unwrap();
    let end = s.repo.remove_worktree(&at, &[], &none).unwrap();
    assert_eq!(end, Some(Removed::Done));
    assert!(!at.exists());
}
