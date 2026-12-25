//! ブランチどうしの関係の判定を、一時リポジトリで実際に git を動かして確かめる。

use std::fs;
use std::path::Path;
use std::process::Command;

use ferroline::filter::{BranchFilter, OriginFix};
use ferroline::git::ops::Order;
use ferroline::git::{RefLabel, Refs, Repo};
use ferroline::related::{Group, Why};

struct Lab {
    root: tempfile::TempDir,
}

/// 作ったときの記録を使うか。ほかの PC で作ったブランチや、クローンした直後には記録がない。
#[derive(Clone, Copy, PartialEq, Debug)]
enum Log {
    Kept,
    Lost,
}
const BOTH: [Log; 2] = [Log::Kept, Log::Lost];

impl Lab {
    /// `trunk` に 2 件のコミットがあるリポジトリ。
    fn new(trunk: &str) -> Lab {
        let lab = Lab {
            root: tempfile::tempdir().unwrap(),
        };
        lab.git(&["init", "-q", "-b", trunk]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@example.invalid")] {
            lab.git(&["config", k, v]);
        }
        lab.commits(2);
        lab
    }
    fn dir(&self) -> &Path {
        self.root.path()
    }
    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(self.dir())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    fn commits(&self, n: usize) {
        for _ in 0..n {
            self.git(&["commit", "-q", "--allow-empty", "-m", "c"]);
        }
    }
    /// `from` から `name` を作り、`n` 件コミットする。
    fn branch(&self, name: &str, from: &str, n: usize) {
        self.git(&["switch", "-q", from]);
        self.git(&["switch", "-q", "-c", name]);
        self.commits(n);
    }
    fn on(&self, name: &str, n: usize) {
        self.git(&["switch", "-q", name]);
        self.commits(n);
    }
    fn repo(&self, log: Log) -> (Repo, Refs) {
        if log == Log::Lost {
            fs::remove_dir_all(self.dir().join(".git/logs")).ok();
        }
        let repo = Repo::open(self.dir()).unwrap();
        let refs = repo.refs().unwrap();
        (repo, refs)
    }
    fn related(&self, base: &str, log: Log) -> Found {
        let (repo, refs) = self.repo(log);
        let mut f = BranchFilter::default();
        f.show_related(label(&refs, base));
        find(&repo, refs, f)
    }
}

fn label<'a>(refs: &'a Refs, name: &str) -> &'a RefLabel {
    refs.labels
        .iter()
        .find(|l| l.branch_key() == Some(name))
        .unwrap()
}

struct Found {
    repo: Repo,
    refs: Refs,
    filter: BranchFilter,
}

fn find(repo: &Repo, refs: Refs, mut filter: BranchFilter) -> Found {
    let now = chrono::Utc::now().timestamp();
    filter.prune(&refs);
    assert!(filter.needs_pick(&refs, now));
    filter.pick(&refs, &repo.lineage(&refs).unwrap(), now);
    assert!(!filter.needs_pick(&refs, now));
    Found {
        repo: repo.clone(),
        refs,
        filter,
    }
}

impl Found {
    fn group(&self, group: Group) -> Vec<String> {
        let shown = self.filter.view().unwrap().shown;
        let of = shown.into_iter().filter(|e| e.group == group);
        of.map(|e| format!("{}{}", ">".repeat(e.depth), e.name))
            .collect()
    }
    /// 分かれ元／分かれたもの／はっきりしないもの
    #[track_caller]
    fn expect(&self, origin: &[&str], child: &[&str], unsure: &[&str]) {
        let got = [Group::Origin, Group::Child, Group::Unsure].map(|g| self.group(g));
        assert_eq!(
            got,
            [origin, child, unsure].map(|v| v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        );
    }
    fn why(&self, name: &str) -> Why {
        let shown = self.filter.view().unwrap().shown;
        shown.into_iter().find(|e| e.name == name).unwrap().why
    }
}

#[test]
fn branches_of_branches_without_their_neighbours() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 2);
    lab.branch("a-ui", "a", 1);
    lab.branch("a-ui-color", "a-ui", 1);
    lab.branch("a-test", "a", 1);
    // main から分かれただけの、無関係なブランチ
    lab.on("main", 1);
    lab.branch("x", "main", 1);
    lab.branch("y", "main", 1);
    for log in BOTH {
        let a = lab.related("a", log);
        a.expect(&["main"], &["a-test", "a-ui", ">a-ui-color"], &[]);
        assert_eq!(a.filter.counts(), Some((5, 7)));
        assert!(a.filter.hides_name("x") && a.filter.hidden_by_rule("y"));
        // 兄弟は出さない
        lab.related("a-ui", log)
            .expect(&["main", "a"], &["a-ui-color"], &[]);
        lab.related("a-ui-color", log)
            .expect(&["main", "a", "a-ui"], &[], &[]);
        let why = lab.related("a-ui", log).why("a");
        assert_eq!(
            why,
            if log == Log::Kept {
                Why::Record
            } else {
                Why::OnTop
            }
        );
    }
}

#[test]
fn children_can_be_left_out() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 1);
    lab.branch("b", "a", 1);
    lab.branch("c", "b", 1);
    let (repo, refs) = lab.repo(Log::Lost);
    let mut f = BranchFilter::default();
    f.show_related(label(&refs, "b"));
    f.set_children(false);
    let found = find(&repo, refs, f);
    found.expect(&["main", "a"], &[], &[]);
    assert_eq!(found.filter.counts(), Some((3, 4)));
}

#[test]
fn the_origin_moved_on_or_was_rebased() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 2);
    lab.branch("b", "a", 1);
    lab.on("a", 1);
    lab.related("b", Log::Kept).expect(&["main", "a"], &[], &[]);
    lab.related("a", Log::Kept).expect(&["main"], &["b"], &[]);
    // リベースすると、共通のコミットがなくなる。記録があれば分かる
    lab.on("main", 1);
    lab.git(&["branch", "keep", "a"]);
    lab.git(&["switch", "-q", "a"]);
    lab.git(&[
        "commit",
        "-q",
        "--amend",
        "--allow-empty",
        "-m",
        "rewritten",
    ]);
    lab.related("b", Log::Kept).expect(&["main", "a"], &[], &[]);
    lab.git(&["branch", "-q", "-D", "keep"]);
    // 記録がなければ、どちらが元か分からない
    lab.related("b", Log::Lost).expect(&["main"], &[], &["a"]);
    lab.related("a", Log::Lost).expect(&["main"], &[], &["b"]);
}

#[test]
fn unsure_branches_can_be_settled_by_hand() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 2);
    lab.branch("b", "a", 1);
    lab.on("a", 1);
    let Found { repo, refs, filter } = lab.related("b", Log::Lost);
    let settle = |from: &BranchFilter, name: &str, fix| {
        let mut f = from.clone();
        f.fix_origin(name, fix);
        find(&repo, refs.clone(), f)
    };
    let origin = settle(&filter, "a", OriginFix::Origin);
    origin.expect(&["main", "a"], &[], &[]);
    settle(&filter, "a", OriginFix::Child).expect(&["main"], &["a"], &[]);
    settle(&filter, "a", OriginFix::Unrelated).expect(&["main"], &[], &[]);
    settle(&origin.filter, "a", OriginFix::Auto).expect(&["main"], &[], &["a"]);
    settle(&origin.filter, "a", OriginFix::Child).expect(&["main"], &["a"], &[]);
    settle(&origin.filter, "a", OriginFix::Unrelated).expect(&["main"], &[], &[]);
    // すべて表示に戻しても、もう一方から見ても、直した内容は残る
    let mut f = origin.filter;
    f.show_all();
    assert!(!f.is_active() && !f.is_default());
    f.show_related(label(&refs, "a"));
    find(&repo, refs.clone(), f).expect(&["main"], &["b"], &[]);
}

#[test]
fn taking_in_main_does_not_change_the_origin() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 1);
    lab.branch("b", "a", 1);
    lab.on("main", 5);
    lab.git(&["switch", "-q", "b"]);
    lab.git(&["merge", "-q", "--no-edit", "main"]);
    lab.commits(1);
    for log in BOTH {
        lab.related("b", log).expect(&["main", "a"], &[], &[]);
    }
}

#[test]
fn merged_branches() {
    let lab = Lab::new("main");
    lab.branch("done", "main", 1);
    lab.branch("next", "done", 1);
    lab.git(&["switch", "-q", "main"]);
    lab.git(&["merge", "-q", "--no-ff", "--no-edit", "done"]);
    lab.related("next", Log::Kept)
        .expect(&["main", "done"], &[], &[]);
    lab.related("done", Log::Kept)
        .expect(&["main"], &["next"], &[]);
    // main を選んだら、取り込み済みは出さない。その先で動いているものは出す
    let main = lab.related("main", Log::Kept);
    main.expect(&[], &["next"], &[]);
    assert!(main.filter.view().unwrap().narrowed);
    let done = lab.related("done", Log::Lost);
    done.expect(&["main"], &[], &[]);
}

#[test]
fn a_trunk_does_not_keep_everything() {
    let lab = Lab::new("main");
    lab.branch("new", "main", 1);
    lab.git(&["switch", "-q", "main"]);
    lab.git(&["switch", "-q", "-c", "old"]);
    let out = Command::new("git")
        .current_dir(lab.dir())
        .args(["commit", "-q", "--allow-empty", "-m", "old"])
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .status();
    assert!(out.unwrap().success());
    for log in BOTH {
        lab.related("main", log).expect(&[], &["new"], &[]);
        lab.related("old", log).expect(&["main"], &[], &[]);
    }
}

#[test]
fn develop_and_main_are_both_trunks() {
    let lab = Lab::new("main");
    lab.branch("develop", "main", 2);
    lab.branch("a", "develop", 1);
    lab.branch("b", "develop", 1);
    // develop を main に取り込んだあとも、分かれ元は develop のまま
    lab.git(&["switch", "-q", "main"]);
    lab.git(&["merge", "-q", "--no-ff", "--no-edit", "develop"]);
    lab.commits(1);
    lab.branch("hotfix", "main", 1);
    for log in BOTH {
        lab.related("a", log).expect(&["develop"], &[], &[]);
        lab.related("hotfix", log).expect(&["main"], &[], &[]);
        lab.related("develop", log).expect(&[], &["a", "b"], &[]);
        lab.related("main", log).expect(&[], &["hotfix"], &[]);
    }
}

#[test]
fn a_repository_without_main() {
    let lab = Lab::new("trunk");
    lab.branch("a", "trunk", 2);
    lab.branch("a-ui", "a", 1);
    for name in ["x", "y", "z"] {
        lab.branch(name, "trunk", 1);
    }
    lab.related("a", Log::Kept)
        .expect(&["trunk"], &["a-ui"], &[]);
    lab.related("a", Log::Lost)
        .expect(&["trunk"], &["a-ui"], &[]);
    // 元が先へ進むと分からなくなるが、全部が「はっきりしない」にはならない
    lab.on("trunk", 1);
    lab.related("a", Log::Lost).expect(&[], &["a-ui"], &[]);
    // リモートの既定のブランチがあれば、それを幹とみなす
    lab.git(&["remote", "add", "origin", "https://example.invalid/x.git"]);
    lab.git(&["update-ref", "refs/remotes/origin/trunk", "trunk"]);
    lab.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/trunk",
    ]);
    lab.related("a", Log::Lost)
        .expect(&["trunk"], &["a-ui"], &[]);
}

#[test]
fn unconnected_history() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 1);
    lab.git(&["switch", "-q", "--orphan", "pages"]);
    lab.commits(2);
    lab.branch("pages-new", "pages", 1);
    for log in BOTH {
        lab.related("pages", log).expect(&[], &["pages-new"], &[]);
        lab.related("a", log).expect(&["main"], &[], &[]);
        lab.related("main", log).expect(&[], &["a"], &[]);
    }
}

#[test]
fn remote_only_branches_and_stale_remotes() {
    let lab = Lab::new("main");
    lab.git(&["remote", "add", "origin", "https://example.invalid/x.git"]);
    lab.branch("a", "main", 1);
    // 手元はリモートより 1 件進んでいる。リモートの先頭の上に、ほかの人のブランチがある
    lab.git(&["update-ref", "refs/remotes/origin/a", "a"]);
    lab.git(&["switch", "-q", "--detach", "a"]);
    lab.commits(1);
    lab.git(&["update-ref", "refs/remotes/origin/a-theirs", "HEAD"]);
    lab.on("a", 1);
    let a = lab.related("a", Log::Lost);
    a.expect(&["main"], &["a-theirs"], &[]);
    let theirs = lab.related("a-theirs", Log::Lost);
    theirs.expect(&["main", "a"], &[], &[]);
    // リモートにしかないブランチを見ているときは、リモートを出さない設定でもそれを出す
    let theirs_tip = &label(&theirs.refs, "a-theirs").target;
    let tips = theirs.filter.tips(&theirs.refs, false);
    assert!(tips.shown.contains(&theirs_tip.as_str()) && !tips.tags);
    assert_eq!(tips.shown.len(), 3, "main と a は手元の分だけ");
}

#[test]
fn detached_head_stays_in_the_list() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 1);
    lab.branch("x", "main", 1);
    lab.git(&["switch", "-q", "--detach"]);
    lab.commits(1);
    let a = lab.related("a", Log::Kept);
    a.expect(&["main"], &[], &[]);
    let tips = a.filter.tips(&a.refs, true);
    assert!(tips.shown.contains(&a.refs.head.as_deref().unwrap()));
    // ブランチにいないときに作ったブランチは、記録では元が分からない
    lab.git(&["switch", "-q", "-c", "from-detached"]);
    lab.related("from-detached", Log::Kept)
        .expect(&["main", "x"], &[], &[]);
}

#[test]
fn deleted_and_recreated_branches() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 1);
    lab.branch("b", "a", 1);
    // 同じ名前で、別の所から作り直した
    lab.git(&["switch", "-q", "main"]);
    lab.git(&["branch", "-q", "-D", "b"]);
    std::thread::sleep(std::time::Duration::from_millis(3100));
    lab.branch("b", "main", 1);
    lab.related("b", Log::Kept).expect(&["main"], &[], &[]);
    lab.branch("c", "b", 1);
    lab.git(&["branch", "-q", "-D", "b"]);
    // 元が消えたら main が元に見える
    lab.related("c", Log::Kept).expect(&["main"], &[], &[]);
    // 見ていたブランチが消えたら、すべて表示に戻る。直した内容も捨てる
    let mut c = lab.related("c", Log::Kept);
    c.filter.fix_origin("a", OriginFix::Child);
    lab.git(&["switch", "-q", "main"]);
    lab.git(&["branch", "-q", "-D", "c"]);
    c.filter.prune(&c.repo.refs().unwrap());
    assert!(c.filter.is_default());
}

#[test]
fn hiding_by_hand_goes_on_top_of_the_rule() {
    let lab = Lab::new("main");
    lab.branch("a", "main", 1);
    lab.branch("a-ui", "a", 1);
    lab.branch("x", "main", 1);
    lab.branch("y", "main", 1);
    let Found {
        repo,
        refs,
        mut filter,
    } = lab.related("a", Log::Kept);
    let l = |n: &str| label(&refs, n).clone();
    filter.toggle(&l("a-ui"), &refs);
    filter.toggle(&l("x"), &refs);
    let view = filter.view().unwrap();
    assert_eq!(view.hidden, [("a-ui", true), ("y", false)]);
    assert_eq!(view.hidden_by_hand(), 1);
    assert_eq!(
        view.shown.last().map(|e| (e.name.as_str(), e.group)),
        Some(("x", Group::Added))
    );
    assert_eq!(filter.counts(), Some((3, 5)));
    let log = repo
        .log_tips(100, Order::Topo, &filter.tips(&refs, true))
        .unwrap();
    let has = |n: &str| log.iter().any(|c| c.hash == l(n).target);
    assert!(has("a") && has("x") && !has("a-ui") && !has("y"));
    // 加えたものも、もう一度押せば隠れる。手で隠したものも戻せる
    filter.toggle(&l("x"), &refs);
    filter.toggle(&l("a-ui"), &refs);
    assert!(filter.hides_name("x") && !filter.hides_name("a-ui"));
    // 手で隠した分は、見るブランチを変えても隠れたまま
    filter.toggle(&l("a-ui"), &refs);
    filter.show_related(&l("main"));
    let main = find(&repo, refs.clone(), filter);
    assert!(main.filter.hides_name("a-ui"));
    let mut f = main.filter;
    f.show_related(&l("a-ui"));
    assert!(!f.hides_name("a-ui"), "見るブランチそのものは表示に戻す");
    // 覚えておいたものを読み戻しても同じ
    let saved = serde_json::to_string(&f).unwrap();
    assert_eq!(serde_json::from_str::<BranchFilter>(&saved).unwrap(), f);
    f.rename("a-ui", "a-view");
    assert_eq!(f.focus(), Some("a-view"));
}
