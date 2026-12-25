//! 一時フォルダに実際のリポジトリを作り、git 操作の層とグラフの計算を確かめる。

use std::fs;
use std::path::{Path, PathBuf};

use ferroline::git::ops::{DiffTarget, MergeOptions, Order};
use ferroline::git::{ChangeKind, DiffLineKind, RefKind, Repo};
use ferroline::graph;

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn new_repo() -> (tempfile::TempDir, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    git(p, &["config", "user.name", "Tester"]);
    git(p, &["config", "user.email", "tester@example.invalid"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    // 端末の設定によらず、作業ツリーの改行を LF のままにする
    git(p, &["config", "core.autocrlf", "false"]);
    let repo = Repo::open(p).unwrap();
    (dir, repo)
}

fn commit_file(dir: &Path, name: &str, body: &str, msg: &str) {
    fs::write(dir.join(name), body).unwrap();
    git(dir, &["add", name]);
    git(dir, &["commit", "-q", "-m", msg]);
}

#[test]
fn empty_repository() {
    let (_d, repo) = new_repo();
    assert!(!repo.has_head().unwrap());
    assert!(repo.log(100, Order::Topo).unwrap().is_empty());
    let refs = repo.refs().unwrap();
    assert_eq!(refs.head, None);
    assert_eq!(refs.head_branch.as_deref(), Some("main"));
}

#[test]
fn stage_commit_and_details() {
    let (d, repo) = new_repo();
    let p = d.path();
    fs::write(p.join("a.txt"), "one\n").unwrap();
    let st = repo.status().unwrap();
    assert_eq!(st.unstaged.len(), 1);
    assert_eq!(st.unstaged[0].change.kind, ChangeKind::Untracked);

    // 追跡前のファイルの差分
    let diff = repo
        .diff_file(&DiffTarget::Untracked, "a.txt", None)
        .unwrap();
    assert_eq!(diff.hunks.len(), 1);
    assert_eq!(diff.hunks[0].lines[0].kind, DiffLineKind::Added);

    // HEAD がない状態でのステージと取り消し
    repo.stage(&["a.txt"]).unwrap();
    assert_eq!(repo.status().unwrap().staged.len(), 1);
    repo.unstage(&["a.txt"]).unwrap();
    assert_eq!(repo.status().unwrap().staged.len(), 0);
    repo.stage_all().unwrap();
    repo.commit("最初のコミット\n\n本文です。", false).unwrap();

    let log = repo.log(100, Order::Topo).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].subject, "最初のコミット");
    assert_eq!(log[0].author_name, "Tester");

    let detail = repo.commit_detail(&log[0].hash).unwrap();
    assert_eq!(detail.message, "最初のコミット\n\n本文です。");
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].kind, ChangeKind::Added);
    let diff = repo
        .diff_file(
            &DiffTarget::Commit {
                hash: log[0].hash.clone(),
                parent: None,
            },
            "a.txt",
            None,
        )
        .unwrap();
    assert_eq!(diff.hunks[0].lines[0].text, "one");

    // 変更 → ステージ済み・未ステージの差分
    fs::write(p.join("a.txt"), "one\ntwo\n").unwrap();
    let unstaged = repo
        .diff_file(&DiffTarget::Unstaged, "a.txt", None)
        .unwrap();
    assert_eq!(unstaged.hunks[0].lines.last().unwrap().text, "two");
    repo.stage(&["a.txt"]).unwrap();
    let staged = repo.diff_file(&DiffTarget::Staged, "a.txt", None).unwrap();
    assert_eq!(staged.hunks.len(), 1);

    // amend
    repo.commit("直したコミット", true).unwrap();
    let log = repo.log(100, Order::Topo).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(repo.head_message().unwrap(), "直したコミット");
}

#[test]
fn hunk_staging() {
    let (d, repo) = new_repo();
    let p = d.path();
    let body: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    commit_file(p, "f.txt", &body, "init");
    let changed = body
        .replace("line 2\n", "line 2 changed\n")
        .replace("line 28\n", "line 28 changed\n");
    fs::write(p.join("f.txt"), changed).unwrap();
    let diff = repo
        .diff_file(&DiffTarget::Unstaged, "f.txt", None)
        .unwrap();
    assert_eq!(diff.hunks.len(), 2);
    let stage = |target, hunk: usize| {
        let diff = repo.diff_file(&target, "f.txt", None).unwrap();
        let lines = diff.hunks[hunk].lines.iter().enumerate();
        let picked = lines
            .filter(|(_, l)| matches!(l.kind, DiffLineKind::Added | DiffLineKind::Removed))
            .map(|(i, _)| (hunk, i))
            .collect();
        repo.stage_lines(&target, "f.txt", None, &diff, &picked)
            .unwrap();
    };
    stage(DiffTarget::Unstaged, 1);
    let staged = repo.diff_file(&DiffTarget::Staged, "f.txt", None).unwrap();
    assert_eq!(staged.hunks.len(), 1);
    assert!(
        staged.hunks[0]
            .lines
            .iter()
            .any(|l| l.text == "line 28 changed")
    );
    // 取り消し
    stage(DiffTarget::Staged, 0);
    assert!(repo.status().unwrap().staged.is_empty());
}

#[test]
fn discard_changes() {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "a.txt", "one\n", "init");
    fs::write(p.join("a.txt"), "changed\n").unwrap();
    fs::write(p.join("new.txt"), "x\n").unwrap();
    repo.discard(&["a.txt"], &["new.txt"]).unwrap();
    assert!(repo.status().unwrap().is_clean());
    assert_eq!(fs::read_to_string(p.join("a.txt")).unwrap().trim(), "one");
    assert!(!p.join("new.txt").exists());
}

#[test]
fn branches_merge_and_graph() {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "a.txt", "1\n", "r");
    repo.create_branch("feature", "HEAD", true).unwrap();
    commit_file(p, "b.txt", "1\n", "f");
    repo.checkout_branch("main").unwrap();
    commit_file(p, "c.txt", "1\n", "a");
    repo.merge(
        "feature",
        MergeOptions {
            no_ff: true,
            squash: false,
        },
    )
    .unwrap();

    let log = repo.log(100, Order::Topo).unwrap();
    let subjects: Vec<_> = log.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects[0], "Merge branch 'feature'");
    assert_eq!(subjects.last(), Some(&"r"));
    assert_eq!(log[0].parents.len(), 2);

    // グラフ: マージ → 第 2 親は右のレーン、根元で合流
    let g = graph::layout(log.iter().map(|c| (c.hash.as_str(), c.parents.as_slice())));
    let lane_of = |s: &str| g.rows[subjects.iter().position(|x| *x == s).unwrap()].lane;
    assert_eq!(lane_of("Merge branch 'feature'"), 0);
    assert_eq!(lane_of("a"), 0);
    assert_eq!(lane_of("f"), 1);
    assert_eq!(lane_of("r"), 0);
    assert_eq!(g.max_width, 2);
    let root = g.rows.last().unwrap();
    assert!(root.upper.iter().any(|l| l.from == 1 && l.to == 0));

    // 参照
    let refs = repo.refs().unwrap();
    assert_eq!(refs.head_branch.as_deref(), Some("main"));
    assert_eq!(refs.branches().count(), 2);
    assert_eq!(refs.head.as_deref(), Some(log[0].hash.as_str()));
    let labels: Vec<_> = refs
        .labels_for(&log[0].hash)
        .map(|l| l.name.clone())
        .collect();
    assert_eq!(labels, vec!["main".to_string()]);

    // 名前変更と削除
    repo.rename_branch("feature", "topic").unwrap();
    assert!(repo.refs().unwrap().find("refs/heads/topic").is_some());
    repo.delete_branch("topic", false).unwrap();
    assert_eq!(repo.refs().unwrap().branches().count(), 1);
}

#[test]
fn rebase_tags_stash_reset() {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "a.txt", "1\n", "r");
    repo.create_branch("topic", "HEAD", true).unwrap();
    commit_file(p, "b.txt", "1\n", "t1");
    repo.checkout_branch("main").unwrap();
    commit_file(p, "c.txt", "1\n", "m1");
    repo.checkout_branch("topic").unwrap();
    repo.rebase("main").unwrap();
    let log = repo.log(100, Order::Topo).unwrap();
    let subjects: Vec<_> = log.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, vec!["t1", "m1", "r"]);

    // タグ
    repo.create_tag("v1", "HEAD", None).unwrap();
    repo.create_tag("v2", "HEAD~1", Some("注釈")).unwrap();
    let refs = repo.refs().unwrap();
    let v2 = refs.find("refs/tags/v2").unwrap();
    assert_eq!(v2.kind, RefKind::Tag { annotated: true });
    assert_eq!(v2.target, log[1].hash);
    repo.delete_tag("v1").unwrap();
    assert_eq!(repo.refs().unwrap().tags().count(), 1);

    // スタッシュ
    fs::write(p.join("a.txt"), "changed\n").unwrap();
    repo.stash_push("作業中", false).unwrap();
    assert!(repo.status().unwrap().is_clean());
    let refs = repo.refs().unwrap();
    assert_eq!(refs.stashes.len(), 1);
    assert!(refs.stashes[0].message.contains("作業中"));
    repo.stash_pop("stash@{0}").unwrap();
    assert!(!repo.status().unwrap().is_clean());
    repo.stash_push("", true).unwrap();
    repo.stash_drop("stash@{0}").unwrap();
    assert!(repo.refs().unwrap().stashes.is_empty());

    // リセット
    repo.reset("HEAD~1", ferroline::git::ops::ResetMode::Hard)
        .unwrap();
    // t1 はどこからも辿れなくなり、m1 と r だけが残る
    assert_eq!(repo.log(100, Order::Topo).unwrap().len(), 2);
}

#[test]
fn remote_fetch_push_pull() {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "a.txt", "1\n", "r");
    let bare = tempfile::tempdir().unwrap();
    // 端末の設定（init.defaultBranch）によらず、クローンが main を取り出すようにする
    git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(
        p,
        &["remote", "add", "origin", bare.path().to_str().unwrap()],
    );
    repo.push(&ferroline::git::ops::PushOptions {
        remote: "origin".into(),
        branch: "main".into(),
        set_upstream: true,
        force_with_lease: false,
    })
    .unwrap();
    let refs = repo.refs().unwrap();
    let main = refs.find("refs/heads/main").unwrap();
    assert_eq!(main.upstream.as_deref(), Some("origin/main"));
    let remote = refs.find("refs/remotes/origin/main").unwrap();
    assert_eq!(remote.remote_branch_name(), Some("main"));

    // 別のクローンで進めてから pull
    let other = tempfile::tempdir().unwrap();
    git(
        other.path(),
        &["clone", "-q", bare.path().to_str().unwrap(), "."],
    );
    git(other.path(), &["config", "user.name", "Other"]);
    git(other.path(), &["config", "user.email", "o@example.invalid"]);
    commit_file(other.path(), "b.txt", "1\n", "from other");
    git(other.path(), &["push", "-q"]);

    repo.fetch(true).unwrap();
    repo.pull(false).unwrap();
    let log = repo.log(10, Order::Topo).unwrap();
    assert_eq!(log[0].subject, "from other");

    // リモートブランチからローカルブランチを作る
    git(other.path(), &["switch", "-q", "-c", "side"]);
    commit_file(other.path(), "c.txt", "1\n", "side");
    git(other.path(), &["push", "-q", "-u", "origin", "side"]);
    repo.fetch(true).unwrap();
    repo.checkout_remote("side", "origin/side").unwrap();
    assert_eq!(repo.refs().unwrap().head_branch.as_deref(), Some("side"));
}

#[test]
fn export_changed_files() {
    let (d, repo) = new_repo();
    let p = d.path();
    fs::create_dir_all(p.join("dir/sub")).unwrap();
    fs::write(p.join("dir/sub/x.txt"), "x\n").unwrap();
    fs::write(p.join("top.txt"), "t\n").unwrap();
    repo.stage_all().unwrap();
    repo.commit("c", false).unwrap();
    let log = repo.log(1, Order::Topo).unwrap();
    let detail = repo.commit_detail(&log[0].hash).unwrap();
    let out = tempfile::tempdir().unwrap();
    let n = repo
        .export_files(&log[0].hash, &detail.files, out.path())
        .unwrap();
    assert_eq!(n, 2);
    assert_eq!(
        fs::read_to_string(out.path().join("dir/sub/x.txt")).unwrap(),
        "x\n"
    );
}

#[test]
fn compare_and_export_between_selected_endpoints() {
    let (d, repo) = new_repo();
    let p = d.path();
    fs::create_dir(p.join("dir")).unwrap();
    fs::write(p.join("dir/first.txt"), "first").unwrap();
    fs::write(p.join("shared.txt"), "old").unwrap();
    fs::write(p.join("deleted.txt"), "old").unwrap();
    fs::write(p.join("original.txt"), "renamed").unwrap();
    repo.stage_all().unwrap();
    repo.commit("first", false).unwrap();
    commit_file(p, "dir/middle.txt", "middle", "middle commit");
    git(p, &["mv", "original.txt", "renamed.txt"]);
    git(p, &["rm", "deleted.txt"]);
    fs::write(p.join("shared.txt"), "new").unwrap();
    repo.stage_all().unwrap();
    repo.commit("last", false).unwrap();
    // 作業ツリーにだけある変更は、書き出したファイルに混ぜない。
    fs::write(p.join("shared.txt"), "uncommitted").unwrap();

    let log = repo.log(3, Order::Topo).unwrap();
    let detail = repo.comparison_detail(&log[2].hash, &log[0].hash).unwrap();
    assert_eq!(detail.hash, log[0].hash);
    assert_eq!(detail.parents, log[0].parents);
    assert!(
        detail
            .files
            .iter()
            .any(|file| file.path == "deleted.txt" && file.kind == ChangeKind::Deleted)
    );
    let diff = repo
        .diff_file(
            &DiffTarget::Range {
                from: log[2].hash.clone(),
                to: detail.hash.clone(),
            },
            "dir/middle.txt",
            None,
        )
        .unwrap();
    assert_eq!(diff.hunks[0].lines[0].kind, DiffLineKind::Added);

    let out = tempfile::tempdir().unwrap();
    let output = out.path();
    assert_eq!(
        repo.export_files(&detail.hash, &detail.files, output)
            .unwrap(),
        3
    );
    assert_eq!(
        fs::read_to_string(output.join("dir/middle.txt")).unwrap(),
        "middle"
    );
    assert_eq!(
        fs::read_to_string(output.join("shared.txt")).unwrap(),
        "new"
    );
    assert_eq!(
        fs::read_to_string(output.join("renamed.txt")).unwrap(),
        "renamed"
    );
    for path in ["dir/first.txt", "deleted.txt", "original.txt"] {
        assert!(!output.join(path).exists(), "{path}");
    }
}

#[test]
fn export_into_new_folder_without_overwriting() {
    let (d, repo) = new_repo();
    fs::create_dir(d.path().join("dir")).unwrap();
    commit_file(d.path(), "dir/a.txt", "a", "first");
    let log = repo.log(1, Order::Topo).unwrap();
    let detail = repo.commit_detail(&log[0].hash).unwrap();
    let out = tempfile::tempdir().unwrap();

    let (first, n) = repo
        .export_files_to_new_dir(&detail.hash, &detail.files, out.path(), "proj_abc")
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(first, out.path().join("proj_abc"));
    assert_eq!(fs::read_to_string(first.join("dir/a.txt")).unwrap(), "a");

    // 同じ名前のフォルダがあれば、別の名前で新しく作る。
    let (second, _) = repo
        .export_files_to_new_dir(&detail.hash, &detail.files, out.path(), "proj_abc")
        .unwrap();
    assert_eq!(second, out.path().join("proj_abc (2)"));
    assert!(second.join("dir/a.txt").exists());
}

#[test]
fn find_plain_matches_rev_parse() {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "a.txt", "a", "first");
    fs::create_dir_all(p.join("sub/deeper")).unwrap();
    let lower = PathBuf::from(p.to_string_lossy().to_lowercase());
    // 最上位・下のフォルダ・大文字小文字の違う指定のどれでも、git と同じ場所になる
    for start in [p.to_path_buf(), p.join("sub/deeper"), lower] {
        // git に聞かずに見つけるのは Windows だけ。ほかの OS では None を返し、git に任せる
        if !cfg!(windows) {
            assert!(Repo::find_plain(&start).is_none());
            continue;
        }
        let fast = Repo::find_plain(&start).expect("plain repo");
        let slow = Repo::open_with_git(&start).unwrap();
        assert_eq!(fast.root(), slow.root(), "{}", start.display());
        assert_eq!(fast.git_dir(), slow.git_dir(), "{}", start.display());
        assert_eq!(
            fs::canonicalize(fast.common_dir()).unwrap(),
            fs::canonicalize(slow.common_dir()).unwrap()
        );
    }
    assert_eq!(Repo::open(p).unwrap().root(), repo.root());

    // ワークツリー（`.git` がファイル）は git に任せる
    let wt = tempfile::tempdir().unwrap();
    let wt_path = wt.path().join("wt");
    git(p, &["worktree", "add", "-q", wt_path.to_str().unwrap()]);
    assert!(Repo::find_plain(&wt_path).is_none());
    let opened = Repo::open(&wt_path).unwrap();
    assert_ne!(opened.git_dir(), repo.git_dir());
    assert_eq!(
        fs::canonicalize(opened.common_dir()).unwrap(),
        fs::canonicalize(repo.common_dir()).unwrap()
    );
}

#[test]
fn git_error_message_is_kept() {
    let (_d, repo) = new_repo();
    let err = repo.checkout_branch("no-such-branch").unwrap_err();
    assert!(err.command.contains("switch"));
    assert!(!err.message.is_empty());
}

#[test]
fn local_author_config_and_file_history() {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(
        p, "a.txt", "1
", "one",
    );
    commit_file(
        p, "b.txt", "1
", "two",
    );
    commit_file(
        p, "a.txt", "2
", "three",
    );
    let hist = repo.file_log("a.txt", 10).unwrap();
    let subjects: Vec<_> = hist.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, vec!["three", "one"]);

    repo.config_set_local("user.name", "Someone").unwrap();
    assert_eq!(
        repo.config_get_local("user.name").unwrap().as_deref(),
        Some("Someone")
    );
    repo.config_set_local("user.name", "").unwrap();
    assert_eq!(repo.config_get_local("user.name").unwrap(), None);
    // もともとない設定を消してもエラーにしない
    repo.config_set_local("user.name", "").unwrap();
}

/// main と feature で同じ行を変えて、feature を main にマージしてコンフリクトさせる。
fn conflicted_merge() -> (tempfile::TempDir, Repo) {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "f.txt", "top\nmid\nbottom\n", "base");
    commit_file(p, "gone.txt", "keep\n", "add gone");
    git(p, &["checkout", "-q", "-b", "feature"]);
    commit_file(p, "f.txt", "top\nfeature\nbottom\n", "feature edit");
    git(p, &["rm", "-q", "gone.txt"]);
    git(p, &["commit", "-q", "-m", "feature removes gone"]);
    git(p, &["checkout", "-q", "main"]);
    commit_file(p, "f.txt", "top\nmain\nbottom\n", "main edit");
    commit_file(p, "gone.txt", "changed on main\n", "main edits gone");
    assert!(repo.merge("feature", MergeOptions::default()).is_err());
    (d, repo)
}

#[test]
fn conflict_status_and_markers() {
    use ferroline::git::ConflictKind;
    use ferroline::git::conflict::parse_conflicts;
    use ferroline::git::ops::InProgress;

    let (_d, repo) = conflicted_merge();
    assert_eq!(repo.in_progress(), Some(InProgress::Merge));
    let st = repo.status().unwrap();
    assert!(st.conflicted());
    let kinds: Vec<(String, ConflictKind)> = st
        .conflicts()
        .map(|e| (e.change.path.clone(), e.conflict.unwrap()))
        .collect();
    assert!(kinds.contains(&("f.txt".into(), ConflictKind::BothModified)));
    assert!(kinds.contains(&("gone.txt".into(), ConflictKind::DeletedByThem)));

    let text = String::from_utf8(repo.read_worktree_file("f.txt").unwrap()).unwrap();
    let f = parse_conflicts(&text);
    assert_eq!(f.conflict_count(), 1);
    let b = f.blocks().next().unwrap();
    assert_eq!(b.ours, vec!["main\n"]);
    assert_eq!(b.theirs, vec!["feature\n"]);
    assert!(repo.has_conflict_markers("f.txt"));

    // 続行はコンフリクトが残っている間は失敗する
    assert!(repo.continue_in_progress(InProgress::Merge).is_err());
}

#[test]
fn resolve_and_continue_merge() {
    use ferroline::git::conflict::parse_conflicts;
    use ferroline::git::ops::InProgress;
    use ferroline::git::{Pick, Side};

    let (d, repo) = conflicted_merge();
    let p = d.path();

    // 中身を選んで保存すると解決済みになる
    let text = String::from_utf8(repo.read_worktree_file("f.txt").unwrap()).unwrap();
    let resolved = parse_conflicts(&text).resolve(&[Some(Pick::TheirsThenOurs)]);
    // 選んでいないまま保存しても解決済みにはしない
    assert!(!repo.save_resolution("f.txt", &text).unwrap());
    assert!(repo.save_resolution("f.txt", &resolved).unwrap());
    assert_eq!(
        fs::read_to_string(p.join("f.txt")).unwrap(),
        "top\nfeature\nmain\nbottom\n"
    );

    // 相手の側で削除されたファイルを「相手の版」にすると削除になる
    repo.resolve_with_side("gone.txt", Side::Theirs).unwrap();
    assert!(!p.join("gone.txt").exists());

    let st = repo.status().unwrap();
    assert!(!st.conflicted());
    repo.continue_in_progress(InProgress::Merge).unwrap();
    assert_eq!(repo.in_progress(), None);
    let log = repo.log(10, Order::Topo).unwrap();
    assert_eq!(log[0].parents.len(), 2);
}

#[test]
fn resolve_with_ours_keeps_deleted_file() {
    use ferroline::git::Side;
    use ferroline::git::ops::InProgress;

    let (d, repo) = conflicted_merge();
    let p = d.path();
    repo.resolve_with_side("f.txt", Side::Ours).unwrap();
    assert_eq!(
        fs::read_to_string(p.join("f.txt")).unwrap(),
        "top\nmain\nbottom\n"
    );
    repo.resolve_with_side("gone.txt", Side::Ours).unwrap();
    assert_eq!(
        fs::read_to_string(p.join("gone.txt")).unwrap(),
        "changed on main\n"
    );
    assert!(!repo.status().unwrap().conflicted());
    repo.abort_in_progress(InProgress::Merge).unwrap();
    assert_eq!(repo.in_progress(), None);
}

#[test]
fn rebase_conflict_continue_and_skip() {
    use ferroline::git::Side;
    use ferroline::git::ops::InProgress;

    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "f.txt", "a\n", "base");
    git(p, &["checkout", "-q", "-b", "feature"]);
    commit_file(p, "f.txt", "feature 1\n", "feature 1");
    commit_file(p, "f.txt", "feature 2\n", "feature 2");
    git(p, &["checkout", "-q", "main"]);
    commit_file(p, "f.txt", "main\n", "main");
    git(p, &["checkout", "-q", "feature"]);

    assert!(repo.rebase("main").is_err());
    assert_eq!(repo.in_progress(), Some(InProgress::Rebase));
    // 1 つ目は飛ばす → 2 つ目（feature 1 → feature 2 の変更）も main の上ではコンフリクトする
    assert!(repo.skip_in_progress(InProgress::Rebase).is_err());
    assert_eq!(repo.in_progress(), Some(InProgress::Rebase));
    // 2 つ目は相手（feature の版）を採用して続ける
    repo.resolve_with_side("f.txt", Side::Theirs).unwrap();
    repo.continue_in_progress(InProgress::Rebase).unwrap();
    assert_eq!(repo.in_progress(), None);
    assert_eq!(fs::read_to_string(p.join("f.txt")).unwrap(), "feature 2\n");
}

#[test]
fn refs_head_stash_and_remotes_without_extra_calls() {
    let (d, repo) = new_repo();
    let p = d.path();
    commit_file(p, "a.txt", "1\n", "one");
    commit_file(p, "a.txt", "2\n", "two");
    git(
        p,
        &["remote", "add", "origin", "git@github.com:owner/repo.git"],
    );
    git(
        p,
        &[
            "remote",
            "add",
            "my.fork",
            "https://example.invalid/fork.git",
        ],
    );

    let refs = repo.refs().unwrap();
    assert_eq!(refs.head_branch.as_deref(), Some("main"));
    let head = refs.head.clone().unwrap();
    assert_eq!(refs.remotes, vec!["origin", "my.fork"]);
    assert_eq!(refs.remote_urls[1].1, "https://example.invalid/fork.git");
    assert!(refs.stashes.is_empty());

    // スタッシュはワークツリーからも見える
    fs::write(p.join("a.txt"), "dirty\n").unwrap();
    repo.stash_push("wip", false).unwrap();
    let wt = p.join("wt");
    git(
        p,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            "HEAD~1",
        ],
    );
    let wrepo = Repo::open(&wt).unwrap();
    let wrefs = wrepo.refs().unwrap();
    assert_eq!(wrefs.stashes.len(), 1);
    // ワークツリーは detached で、1 つ前のコミットを指している
    assert_eq!(wrefs.head_branch, None);
    assert_ne!(wrefs.head.as_deref(), Some(head.as_str()));
    assert_eq!(wrefs.head.unwrap().len(), 40);

    // 元のリポジトリを detached にする
    git(p, &["checkout", "-q", "--detach"]);
    let refs = repo.refs().unwrap();
    assert_eq!(refs.head_branch, None);
    assert_eq!(refs.head.as_deref(), Some(head.as_str()));
}

/// 絞り込んで読む。`edit` で絞り込みを決める。
fn filtered(
    repo: &Repo,
    edit: impl Fn(&mut ferroline::filter::BranchFilter, &ferroline::git::Refs),
) -> Vec<String> {
    let refs = repo.refs().unwrap();
    let mut filter = ferroline::filter::BranchFilter::default();
    edit(&mut filter, &refs);
    let tips = filter.tips(&refs, true);
    let log = repo.log_tips(100, Order::Topo, &tips).unwrap();
    let mut subjects: Vec<String> = log.into_iter().map(|c| c.subject).collect();
    subjects.sort();
    subjects
}

#[test]
fn hidden_branches_leave_the_log() {
    let root = tempfile::tempdir().unwrap();
    let p = &root.path().join("予約 サイト");
    fs::create_dir(p).unwrap();
    git(p, &["init", "-q", "-b", "main"]);
    git(p, &["config", "user.name", "Tester"]);
    git(p, &["config", "user.email", "tester@example.invalid"]);
    let repo = Repo::open(p).unwrap();
    commit_file(p, "a.txt", "1\n", "base");
    git(p, &["switch", "-q", "-c", "機能/予約"]);
    commit_file(p, "b.txt", "1\n", "topic 1");
    // 隠すブランチに付いたタグ（注釈付きと、コミット以外を指すもの）
    git(p, &["tag", "-a", "v1", "-m", "v1"]);
    git(p, &["tag", "tree-tag", "HEAD^{tree}"]);
    commit_file(p, "b.txt", "2\n", "topic 2");
    git(p, &["switch", "-q", "main"]);
    commit_file(p, "a.txt", "2\n", "main 1");
    // どのブランチにもつながらないタグ
    git(p, &["switch", "-q", "--detach"]);
    commit_file(p, "c.txt", "1\n", "released");
    git(p, &["tag", "v0"]);
    git(p, &["switch", "-q", "main"]);

    let find = |refs: &ferroline::git::Refs, n: &str| {
        refs.find(&format!("refs/heads/{n}")).unwrap().clone()
    };
    let topic_hidden = filtered(&repo, |f, r| f.toggle(&find(r, "機能/予約"), r));
    assert_eq!(topic_hidden, ["base", "main 1", "released"]);
    let only = filtered(&repo, |f, r| f.show_only(&find(r, "機能/予約")));
    assert_eq!(only, ["base", "topic 1", "topic 2"]);
    git(p, &["tag", "-d", "v0"]);
    let none = filtered(&repo, |f, r| {
        f.toggle(&find(r, "main"), r);
        f.toggle(&find(r, "機能/予約"), r);
    });
    assert!(none.is_empty(), "HEAD から読んでしまった: {none:?}");
}
