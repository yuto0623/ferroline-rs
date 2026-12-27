//! 画面の文言をまとめた場所（仕様書 3.2）。
//!
//! git の用語はカタカナにし、ブランチ名・ファイル名などの git の中の名前は訳さない。
//! git が返すエラー文は訳さずにそのまま見せ、ここでは見出しだけを用意する。

use crate::git::bisect::{BisectRefusal, steps};
use crate::git::blame::Cannot;
use crate::git::diff::Locked;
use crate::git::pull_request::Opening;
use crate::git::submodule::Held;
use crate::git::tidy::{Below, TidyRefusal};
use crate::git::undo::{Kind, Place as Head, Plan, Refusal, Reset, Undone};
use crate::git::worktree::Stays;
use crate::picture::Unreadable as NoPicture;
use crate::pulls::{Check, Checks, Trouble, Verdict};
use std::collections::BTreeSet;
use std::path::Path;

use chrono::{Local, TimeZone};

use crate::git::create::{Place, Progress, Stage};
use crate::git::pull_all::{Hold, Outcome, PullAllReport, Skip};
use crate::git::remote::{RemoteProblem, RemoteRemoval};
use crate::settings::{Unreadable, UnreadableReason};

pub const APP_NAME: &str = "Ferroline";
pub const APP_TITLE: &str = "Ferroline for Git";

// ---- ツールバー ----
pub const FETCH: &str = "フェッチ";
pub const PULL: &str = "プル";
pub const PUSH: &str = "プッシュ";
pub const NEW_BRANCH: &str = "新規ブランチ";
pub const STASH: &str = "スタッシュ";

// ---- 検索 ----
pub const SEARCH_PLACEHOLDER: &str = "コミットを検索";
pub const SEARCH_TARGETS: &str = "メッセージ・作者・ハッシュ・ブランチ名・タグ名で探せます";
pub const SEARCH_KEY: &str = if cfg!(target_os = "macos") {
    "⌘F"
} else {
    "Ctrl+F"
};
pub const SEARCH_PREV: &str = "前の当たりへ（Shift+Enter）";
pub const SEARCH_NEXT: &str = "次の当たりへ（Enter）";
pub const SEARCH_CLEAR: &str = "消す";
pub const SEARCH_NONE: &str = "0 件";

pub fn search_not_found(query: &str) -> String {
    format!("「{query}」は見つかりません")
}

/// 見つからないときに、どこまで探したかを伝える。`has_more` は、まだ読み込んでいないコミットが
/// あるとき、`filtered` は、隠しているブランチがあるとき。
pub fn search_scope(commits: usize, has_more: bool, filtered: bool) -> String {
    let n = thousands(commits);
    if filtered {
        let part = if has_more {
            "読み込んだ新しい "
        } else {
            ""
        };
        return format!(
            "探したのは、表示中のブランチの{part}{n} 件だけです。隠しているブランチは探していません。"
        );
    }
    if has_more {
        format!("探したのは、読み込んだ新しい {n} 件だけです。もっと前のコミットは探していません。")
    } else {
        format!("{n} 件のコミットとブランチ名を、すべて探しました。")
    }
}

/// 帯が全部の履歴ではないときの説明。
pub fn search_band_partial(commits: usize) -> String {
    let n = thousands(commits);
    format!("帯に出ているのは、読み込んだ新しい {n} 件だけです")
}

/// 3 桁ごとに区切る。
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// 帯の両端に出す年月（例: `25/10`）。
pub fn format_month(unix: i64) -> String {
    match Local.timestamp_opt(unix, 0).single() {
        Some(t) => t.format("%y/%m").to_string(),
        None => String::new(),
    }
}

/// 吹き出しに出す日付（例: `2026/02/12`）。
pub fn format_day(unix: i64) -> String {
    match Local.timestamp_opt(unix, 0).single() {
        Some(t) => t.format("%Y/%m/%d").to_string(),
        None => String::new(),
    }
}

pub const SETTINGS: &str = "設定";
pub const RELOAD: &str = "再読み込み";
pub const OPEN_REPO: &str = "リポジトリを開く";
pub const TOGGLE_SIDEBAR: &str = "サイドバーを表示/非表示";
pub const TOGGLE_DETAIL: &str = "右パネルを表示/非表示";
pub const CLOSE_SIDEBAR: &str = "サイドバーを閉じる";
pub const OPEN_SIDEBAR: &str = "サイドバーを開く";
pub const CLOSE_DETAIL: &str = "右の欄を閉じる";
pub const OPEN_DETAIL: &str = "右の欄を開く";

// ---- すべてのブランチをプル ----
pub const PULL_MENU: &str = "プルの範囲を選ぶ";
pub const PULL_ALL: &str = "すべてのブランチをプル";
/// 進行状況に出す操作名（`running` で「…を実行中…」になる）
pub const PULL_ALL_OP: &str = "すべてのブランチのプル";
pub const PULL_THIS_BRANCH: &str = "このブランチをプル…";
pub const PULL_HELD: &str = "要確認（触っていません）";
pub const PULLED_BRANCHES: &str = "プルしたブランチ";
pub const PULL_SKIPPED: &str = "対象外";
pub const PULL_FETCH_FAILED: &str = "フェッチできなかったリモート";
pub const PULL_UNKNOWN: &str = "最新か分からないブランチ（触っていません）";
pub const PULL_NOTHING: &str = "遅れているブランチはありません";
pub const SHOW_BRANCH: &str = "表示";
pub const CLEAR_PULL_RESULT: &str = "結果を消す";

pub fn pull_this_branch(branch: &str) -> String {
    format!("{PULL_THIS_BRANCH}（{branch}）")
}

pub fn behind_heading(n: usize) -> String {
    format!("遅れているブランチ（{n}）")
}

pub fn branches_count(n: usize) -> String {
    format!("{n}本")
}

pub fn commits_count(n: u32) -> String {
    format!("{n}件")
}

pub fn fetch_failed_from(remote: &str) -> String {
    format!("{remote} をフェッチできない")
}

/// ▼ のメニューに出す短い理由。
pub fn pull_hold_short(hold: &Hold) -> &'static str {
    match hold {
        Hold::Diverged => "両方が進んでいる",
        Hold::OtherWorktree => "別の worktree",
        Hold::Uncommitted => "未コミットの変更",
        Hold::Untracked(_) => "同じ名前のファイル",
        Hold::InProgress => "マージなどの途中",
        Hold::Moved => "ほかの操作と重なった",
        Hold::Failed(_) => "失敗",
    }
}

/// 結果の一覧に出す理由。
pub fn pull_hold(hold: &Hold) -> String {
    match hold {
        Hold::Diverged => "手元とリモートの両方が進んでいる".into(),
        Hold::OtherWorktree => "別の worktree で開いている".into(),
        Hold::Uncommitted => "コミットしていない変更がある".into(),
        Hold::Untracked(paths) => {
            let shown = paths.iter().take(3).map(String::as_str).collect::<Vec<_>>();
            let rest = paths.len() - shown.len();
            let rest = if rest > 0 {
                format!(" ほか{rest}件")
            } else {
                String::new()
            };
            format!(
                "届くファイルと名前がぶつかる、追加していないファイルがある: {}{rest}",
                shown.join("、")
            )
        }
        Hold::InProgress => "マージやリベースなどの途中".into(),
        Hold::Moved => "途中でほかの操作がこのブランチを動かした".into(),
        Hold::Failed(message) => format!("git が中止した: {message}"),
    }
}

pub fn pull_skip(skip: Skip) -> &'static str {
    match skip {
        Skip::NoUpstream => "追跡先がない",
        Skip::Gone => "リモートで消えた",
        Skip::LocalUpstream => "追跡先が手元のブランチ",
        Skip::Alias => "ほかのブランチの別名",
    }
}

/// 終わったあとの札（例: 「4本プル、2本要確認」）。
pub fn pull_all_summary(report: &PullAllReport) -> String {
    let mut parts = Vec::new();
    if !report.fetch_failures.is_empty() {
        parts.push("フェッチに失敗".to_string());
    }
    let (pulled, held) = (report.pulled().count(), report.held().count());
    if pulled > 0 {
        parts.push(format!("{pulled}本プル"));
    }
    if held > 0 {
        parts.push(format!("{held}本要確認"));
    }
    if !parts.is_empty() {
        return parts.join("、");
    }
    if report
        .branches
        .iter()
        .any(|b| b.outcome == Outcome::UpToDate)
    {
        "すべて最新".into()
    } else {
        "プルできるブランチなし".into()
    }
}

// ---- タブ ----
pub const CLOSE_TAB: &str = "タブを閉じる";
pub const CLOSE_OTHER_TABS: &str = "ほかのタブを閉じる";
pub const MOVE_TAB_LEFT: &str = "左へ移動";
pub const ALL_TABS: &str = "開いているタブの一覧";
pub const MOVE_TAB_RIGHT: &str = "右へ移動";
pub const SHOW_IN_FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder で開く"
} else {
    "エクスプローラーで開く"
};
// ---- メニューバー（Mac だけ） ----
pub const MENU_APP: &str = "Ferroline";
pub const MENU_ABOUT: &str = "Ferroline について";
pub const MENU_SETTINGS: &str = "設定…";
pub const MENU_SERVICES: &str = "サービス";
pub const MENU_HIDE: &str = "Ferroline を隠す";
pub const MENU_HIDE_OTHERS: &str = "ほかを隠す";
pub const MENU_SHOW_ALL: &str = "すべてを表示";
pub const MENU_QUIT: &str = "Ferroline を終了";
pub const MENU_FILE: &str = "ファイル";
pub const MENU_OPEN: &str = "リポジトリを開く…";
pub const MENU_EDIT: &str = "編集";
pub const MENU_UNDO: &str = "取り消す";
pub const MENU_REDO: &str = "やり直す";
pub const MENU_CUT: &str = "カット";
pub const MENU_COPY: &str = "コピー";
pub const MENU_PASTE: &str = "ペースト";
pub const MENU_SELECT_ALL: &str = "すべてを選択";
pub const MENU_FIND: &str = "検索";
pub const MENU_VIEW: &str = "表示";
pub const MENU_FULL_SCREEN: &str = "フルスクリーンの切り替え";
pub const MENU_REPOSITORY: &str = "リポジトリ";
pub const MENU_WINDOW: &str = "ウインドウ";
pub const MENU_MINIMIZE: &str = "しまう";
pub const MENU_ZOOM: &str = "拡大／縮小";
pub const MENU_NEXT_TAB: &str = "次のタブ";
pub const MENU_PREV_TAB: &str = "前のタブ";

pub const RECENT_REPOS: &str = "最近のリポジトリ";
pub const NO_REPO_TITLE: &str = "リポジトリが開かれていません";
pub const NO_REPO_HINT: &str =
    "手元のフォルダを開くか、リモートからクローンするか、新しく作ってください。";
pub const REMOVE_FROM_RECENT: &str = "一覧から外す";

// ---- サイドバー ----
pub const LOCAL: &str = "ローカル";
pub const REMOTE: &str = "リモート";
pub const WORKTREES: &str = "worktree";
pub const SUBMODULES: &str = "サブモジュール";
pub const TAGS: &str = "タグ";
pub const STASHES: &str = "スタッシュ";

// ---- リモートの管理 ----
pub const TITLE_ADD_REMOTE: &str = "リモートを追加";
pub const TITLE_EDIT_REMOTE: &str = "リモートを変更";
pub const TITLE_REMOVE_REMOTE: &str = "リモートを削除";
pub const ADD_REMOTE: &str = "リモートを追加…";
pub const FETCH_REMOTE: &str = "このリモートをフェッチ";
pub const EDIT_REMOTE: &str = "名前と URL を変更…";
pub const COPY_URL: &str = "URL をコピー";
pub const REMOVE_REMOTE: &str = "リモートを削除…";
pub const REMOTE_NAME_FIELD: &str = "名前";
pub const URL_FIELD: &str = "URL";
pub const FETCH_AFTER_ADD: &str = "追加したあとフェッチする";
pub const ADD: &str = "追加";
pub const DELETE: &str = "削除";
pub const SAVE_CHANGES: &str = "変更";
pub const ADD_REMOTE_NOTE: &str = "ログインが要るときは、フェッチのときに Git のログイン画面が出ます。URL にパスワードやトークンを入れないでください。";
pub const URL_LOGIN_HIDDEN: &str =
    "*** は、URL に入っているログイン情報を隠したものです。残しておけば、そのまま使います。";
pub const URL_LOGIN_MOVED: &str = "隠しているログイン情報（***）は、別のつなぎ先には引き継げません。「***@」を消してから変更してください。";
pub const COPIED_WITHOUT_LOGIN: &str = "ログイン情報を除いた URL をコピーしました";

pub fn fetch_from(remote: &str) -> String {
    format!("{remote} のフェッチ")
}
pub fn rename_remote_note(name: &str) -> String {
    format!("名前を変えると、手元の「{name}/main」などの表示も新しい名前に変わります。")
}
pub fn push_url_note(url: &str) -> String {
    format!("プッシュ先だけ、別の URL（{url}）に設定されています。ここでは変わりません。")
}
pub fn confirm_remove_remote(name: &str) -> String {
    format!("リモート「{name}」を、このリポジトリの設定から外します。")
}
pub fn remove_remote_notes(name: &str, lost: &RemoteRemoval) -> Vec<String> {
    let mut notes = vec![
        if lost.tracking > 0 {
            format!(
                "手元の「{name}/…」の表示（{} 本）と、そこからしか辿れないコミットが一覧から消えます。",
                lost.tracking
            )
        } else {
            format!("「{name}/…」の表示はないので、一覧は変わりません。")
        },
        "リモートにあるリポジトリと、手元のブランチは消えません。".into(),
    ];
    if !lost.branches.is_empty() {
        const SHOWN: usize = 5;
        let mut names = lost.branches[..lost.branches.len().min(SHOWN)].join("、");
        if lost.branches.len() > SHOWN {
            names.push_str(&format!(" ほか {} 本", lost.branches.len() - SHOWN));
        }
        notes.push(format!("{names} は追跡先がなくなります。"));
    }
    notes
}
/// 補足を 1 行ずつ並べる。
pub fn bullets(notes: &[String]) -> String {
    let lines: Vec<String> = notes.iter().map(|n| format!("・{n}")).collect();
    lines.join("\n")
}
pub fn remote_problem(problem: RemoteProblem) -> &'static str {
    match problem {
        RemoteProblem::NameEmpty => "リモートの名前を入れてください",
        RemoteProblem::NameInvalid => {
            "その名前は使えません。空白や記号（: * ? など）と、先頭の「-」は使えません。"
        }
        RemoteProblem::NameTaken => "同じ名前のリモートがあります",
        RemoteProblem::UrlEmpty => "URL を入れてください",
        RemoteProblem::UrlInvalid => "その URL は使えません",
    }
}

// ---- クローン・新規作成 ----
pub const ADD_TAB: &str = "開く・クローン・新しく作る";
pub const OPEN_FOLDER_DOTS: &str = "フォルダを開く…";
pub const CLONE_DOTS: &str = "クローン…";
pub const CREATE_DOTS: &str = "新しく作る…";
pub const TITLE_CLONE: &str = "クローン";
pub const CLONE: &str = "クローン";
pub const TITLE_INIT: &str = "新しいリポジトリの作成";
pub const TITLE_INIT_DIALOG: &str = "新しいリポジトリを作る";
pub const CREATE: &str = "作る";
pub const PARENT_FIELD: &str = "置き場所";
pub const FOLDER_NAME_FIELD: &str = "フォルダの名前";
pub const PLACE_FIELD: &str = "場所";
pub const FIRST_BRANCH_FIELD: &str = "最初のブランチの名前";
pub const CHOOSE: &str = "選ぶ…";
pub const CHOOSE_FOLDER: &str = "このフォルダにする";
pub const WITH_SUBMODULES: &str = "サブモジュールも取得する";
pub const CLONE_TARGET: &str = "できる場所：";
pub const CLONE_LOGIN_NOTE: &str = "ログインが要るときは、プッシュと同じ Git のログイン画面が出ます。ferroline はパスワードを保存しません。";
pub const CLONE_URL_HAS_LOGIN: &str = "URL にログイン情報が入っています。このままクローンすると、Git の設定（.git/config）に残ります。";
pub const FOLDER_NAME_INVALID: &str = "そのフォルダの名前は使えません";
pub const FOLDER_EXISTS: &str = "同じ名前のフォルダがすでにあります。別の名前にしてください。";
pub const PARENT_MISSING: &str = "置き場所のフォルダが見つかりません";
pub const PLACE_INCOMPLETE: &str = "作るフォルダの場所を、名前まで入れてください";
pub const PLACE_IS_A_FILE: &str = "そこにはファイルがあります";
pub const ALREADY_A_REPOSITORY: &str = "そのフォルダは、すでにリポジトリです";
pub const BRANCH_NAME_INVALID: &str = "そのブランチの名前は使えません";
pub const CLEANING_UP: &str = "やめて、片づけています";
pub const STOP: &str = "やめる";
pub const STOP_CLONE_NOTE: &str = "やめると、途中まで作ったフォルダは消します。";
pub const CLONE_FAILED: &str = "クローンに失敗しました";
pub const CLONE_INCOMPLETE: &str = "履歴は受け取りましたが、最後まで終わりませんでした";
pub const POSSIBLE_CAUSES: &str = "考えられること";
pub const NO_FOLDER_LEFT: &str = "途中のフォルダは残っていません。";
pub const BACK_TO_INPUT: &str = "入力に戻る";
pub const TRY_AGAIN: &str = "もう一度";
pub const TITLE_CLOSE_WHILE_CLONING: &str = "クローンの途中です";
pub const CLOSE_WHILE_CLONING: &str = "やめて閉じると、途中まで作ったフォルダは消します。";
pub const STOP_AND_CLOSE: &str = "やめて閉じる";

/// 新しく作る場所のファイルを数える上限。
pub const MANY_FILES: usize = 10_000;

pub fn cloning(name: &str) -> String {
    format!("{name} をクローンしています")
}
pub fn cloned(name: &str) -> String {
    format!("{name} をクローンしました")
}
pub fn folder_left(path: &Path) -> String {
    format!(
        "途中のフォルダを消せませんでした。要らなければ手で消してください: {}",
        path.display()
    )
}
pub fn clone_stage(stage: Stage) -> &'static str {
    match stage {
        Stage::Connecting => "つないでいます",
        Stage::Preparing => "相手が準備しています",
        Stage::Receiving => "ファイルの中身を受け取っています",
        Stage::Resolving => "受け取ったものを組み立てています",
        Stage::Writing => "ファイルを書き出しています",
        Stage::Submodules => "サブモジュールを取得しています",
    }
}
/// 件数と、受け取った量（例: `1,846 / 2,977 個　18.40 MiB（3.10 MiB/s）`）。
pub fn clone_amount(p: &Progress) -> String {
    let count = |n: u64| thousands(n as usize);
    let mut parts = Vec::new();
    if let Some((n, all)) = p.count {
        parts.push(format!("{} / {} 個", count(n), count(all)));
    }
    match &p.received {
        Some((size, Some(speed))) => parts.push(format!("{size}（{speed}）")),
        Some((size, None)) => parts.push(size.clone()),
        None => {}
    }
    parts.join("　")
}
/// 失敗した理由として考えられること。git の文から分かるときだけ。
pub fn clone_hints(message: &str) -> &'static [&'static str] {
    let m = message.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if has(&["host key verification failed"]) {
        &["つなぎ先を、SSH でまだ確かめていない（一度ターミナルからつなぐと登録できます）"]
    } else if has(&["could not resolve"]) {
        &[
            "ネットワークにつながっていない",
            "URL のホスト名が間違っている",
        ]
    } else if has(&["no space left", "not enough space"]) {
        &["ディスクの空きが足りない"]
    } else if has(&["filename too long"]) {
        &["置き場所のパスが長すぎる"]
    } else if has(&[
        "authentication failed",
        "could not read username",
        "could not read password",
        "permission denied (",
        "error: 403",
        "error: 401",
    ]) {
        &[
            "ログインできていない",
            "見る権限のないアカウントでログインしている",
        ]
    } else if has(&[
        "not found",
        "does not exist",
        "not appear to be a git repository",
    ]) {
        &[
            "URL が間違っている",
            "見る権限のないアカウントでログインしている",
        ]
    } else if has(&[
        "failed to connect",
        "couldn't connect",
        "could not connect",
        "timed out",
        "connection",
    ]) {
        &[
            "ネットワークにつながっていない",
            "相手のサーバーが止まっている",
        ]
    } else {
        &[]
    }
}
/// 新しく作る場所の説明。`None` はまだ調べていないとき。
pub fn init_note(place: Option<&Place>) -> String {
    let (what, inside) = match place {
        None => return "場所を名前まで入れるか、すでにあるフォルダを選んでください。".into(),
        Some(Place::NoParent) => return format!("{PARENT_MISSING}。"),
        Some(Place::File) => return format!("{PLACE_IS_A_FILE}。"),
        Some(Place::Repository) => return format!("{ALREADY_A_REPOSITORY}。"),
        Some(Place::New { inside }) => ("新しいフォルダを作ります。".to_string(), inside),
        Some(Place::Folder { files: 0, inside }) => (
            "このフォルダは空です。ここで Git の管理を始めます。".into(),
            inside,
        ),
        Some(Place::Folder { files, inside }) => {
            let more = if *files >= MANY_FILES { "以上" } else { "" };
            let n = thousands(*files);
            let what = format!(
                "このフォルダには {n} 個{more}のファイルがあります。ファイルは変えずに、Git の管理だけを始めます。中のファイルは「未コミットの変更」に出ます。"
            );
            (what, inside)
        }
    };
    match inside {
        Some(outer) => format!(
            "{what}\n別のリポジトリ（{}）の中です。中に作ると、外側からは 1 つのフォルダとしてしか見えなくなります。",
            outer.display()
        ),
        None => what,
    }
}

// ---- 自動フェッチ ----
pub const SETTING_AUTO_FETCH: &str = "自動でフェッチする";
pub const SETTING_AUTO_FETCH_HINT: &str =
    "新しい変更があるかを確かめるだけです。取り込み（プル）はしません";
pub const AUTO_FETCH_PROMISE: &str = "手元のブランチとファイルは変えません（プルはしません）";
pub const CHECK_FAILED: &str = "確認できません";
pub const NEW_CHANGES: &str = "リモートに新しい変更があります";

/// 間隔の書き方。0 は「しない」。
pub fn auto_fetch_every(minutes: u32) -> String {
    match minutes {
        0 => "しない".into(),
        m if m % 60 == 0 => format!("{} 時間ごと", m / 60),
        m => format!("{m} 分ごと"),
    }
}
pub fn confirm_auto_fetch(minutes: u32) -> String {
    let every = auto_fetch_every(minutes);
    format!("{every}に、リモートに新しい変更があるかを確かめますか？")
}
/// オンにする前に見せる内容。`remotes` は（リポジトリ・リモート・URL）。
pub fn auto_fetch_details(remotes: &[(String, String, String)]) -> Vec<(&'static str, String)> {
    const SHOWN: usize = 6;
    let mut to = String::from("開いているタブの、すべてのリモート");
    for (repo, name, url) in remotes.iter().take(SHOWN) {
        to.push_str(&format!("\n{repo} の {name}  {url}"));
    }
    if remotes.len() > SHOWN {
        to.push_str(&format!("\nほか {} か所", remotes.len() - SHOWN));
    }
    vec![
        ("つなぐ先", to),
        (
            "送る内容",
            "「フェッチ」ボタンを押したときと同じです。それ以外の場所には何も送りません。".into(),
        ),
        (
            "ログイン",
            "Git に保存してあるものを使います。切れていても、ログインの窓は勝手に出しません。"
                .into(),
        ),
    ]
}
/// 今日なら時刻だけ、ほかの日なら日付も付ける。
fn clock(unix: i64, now: i64) -> String {
    let at = |t| Local.timestamp_opt(t, 0).single();
    let (Some(t), Some(now)) = (at(unix), at(now)) else {
        return String::new();
    };
    let format = if t.date_naive() == now.date_naive() {
        "%H:%M"
    } else {
        "%m/%d %H:%M"
    };
    t.format(format).to_string()
}
pub fn checked_at(at: i64, now: i64) -> String {
    format!("{} に確認", clock(at, now))
}
pub fn check_failed_at(at: i64, now: i64) -> String {
    format!("{} に確かめられませんでした", clock(at, now))
}
pub fn next_check(next: i64, minutes: u32, now: i64) -> String {
    format!(
        "次は {} ごろ。{}に確かめています",
        clock(next, now),
        auto_fetch_every(minutes)
    )
}
pub fn check_again(last: Option<i64>, next: i64, now: i64) -> String {
    let again = format!("{} ごろにまた試します。", clock(next, now));
    match last {
        Some(last) => format!("最後にできたのは {} です。{again}", clock(last, now)),
        None => again,
    }
}

// ---- 表示するブランチの絞り込み ----
pub const SHOW_ALL_BRANCHES: &str = "すべて表示";
pub const SHOW_ONLY_BRANCH: &str = "このブランチだけを表示";
pub const HIDE_BRANCH: &str = "このブランチを隠す";
pub const SHOW_HIDDEN_BRANCH: &str = "このブランチを表示する";
pub const ALL_BRANCHES_HIDDEN: &str = "すべてのブランチを隠しています";

pub fn branches_hidden(n: usize) -> String {
    format!("{n} 本")
}
/// 帯に出す文。名前の並びは入りきらなければ後ろが省かれる。
pub fn hiding(names: &BTreeSet<String>) -> String {
    let list = names.iter().map(String::as_str).collect::<Vec<_>>();
    format!(
        "{}を隠しています（{}）",
        branches_hidden(names.len()),
        list.join("、")
    )
}
pub fn showing_only(name: &str) -> String {
    format!("{name} だけを表示しています")
}
pub fn current_is_hidden(name: &str) -> String {
    format!("（今のブランチ {name} は隠れています）")
}

pub const VIEW_TOOLTIP: &str = "表示するブランチを選ぶ";
pub const VIEW_ALL: &str = "すべてのブランチ";
pub const VIEW_ONLY: &str = "1 本だけ";
pub const VIEW_SOME_HIDDEN: &str = "一部を隠しています";
pub const VIEW_RELATED: &str = "つながりだけ";
pub const VIEW_RELATED_NO_BRANCH: &str =
    "今はブランチにいません。見たいブランチを右クリックして選んでください";
pub fn view_all_hint(total: usize) -> String {
    format!("{total} 本を全部出す")
}
pub fn view_related_hint(current: &str) -> String {
    format!("今のブランチ {current} と、その元、そこから分かれたもの")
}
pub fn shown_of(shown: usize, total: usize) -> String {
    if shown == total {
        format!("{total} 本")
    } else {
        format!("{shown}/{total}")
    }
}
pub const VIEW_ACTIVE: &str = "今動いているものだけ";
pub const VIEW_ACTIVE_HINT: &str = "取り込み済みと、しばらく動いていないものを隠す";
pub const FINDING_ACTIVE: &str = "今動いているブランチを調べています…";
pub fn active_only(shown: usize) -> String {
    format!("今動いている {shown} 本だけを表示")
}
pub const ACTIVE_DAYS: &str = "動いた日";
pub fn within_days(days: u32) -> String {
    format!("{days} 日")
}
pub const ACTIVE_MINE: &str = "自分の分だけ";
pub const GROUP_ALWAYS: &str = "いつも残す";
pub fn group_active(days: u32) -> String {
    format!("{days} 日以内に動いた")
}
pub const LEFT_MERGED: &str = "取り込み済みか変更なし";
pub fn left_quiet(days: u32) -> String {
    format!("{days} 日以上動きなし")
}
pub const LEFT_OTHERS: &str = "自分のコミットがない";
/// ブランチが最後に動いた日。`now` とともに UNIX 時刻（秒）。日付の変わり目で数える。
pub fn moved_on(unix: i64, now: i64) -> String {
    let date = |t| Local.timestamp_opt(t, 0).single().map(|t| t.date_naive());
    let (Some(then), Some(today)) = (date(unix), date(now)) else {
        return String::new();
    };
    match (today - then).num_days() {
        ..=0 => "今日".to_string(),
        1 => "昨日".to_string(),
        days => format!("{days} 日前"),
    }
}
pub const SHOW_RELATED: &str = "つながりのあるブランチだけを表示";
pub const ADD_TO_VIEW: &str = "この表示に加える";
pub const FIX_ORIGIN: &str = "分かれ元を直す…";

pub const GROUP_ORIGIN: &str = "分かれ元";
pub const GROUP_BASE: &str = "選んだブランチ";
pub const GROUP_CHILD: &str = "ここから分かれた";
pub const GROUP_UNSURE: &str = "関係がはっきりしない";
pub const GROUP_ADDED: &str = "自分で加えた";
pub const HIDDEN_BRANCHES: &str = "隠しているブランチ";
pub const HIDDEN_BY_HAND: &str = "手で隠した";
pub const UNSURE_MARK: &str = "元が不明";
pub const UNSURE_TOOLTIP: &str = "押すと、自分で決められます";
pub const WHY_FIXED: &str = "自分で決めました";
pub const WHY_RECORD: &str = "ブランチを作ったときの記録から";
pub const WHY_ON_TOP: &str = "コミットのつながりからの推測";
pub const WHY_TRUNK: &str =
    "ほかのブランチの上にないので、おおもとのブランチから分かれたと見ています";

/// 残っている数が決まる前の帯。
pub fn finding_related(base: &str) -> String {
    format!("{base} とつながるブランチを調べています…")
}
pub fn related_to(base: &str, shown: usize) -> String {
    format!("{base} とつながる {shown} 本だけを表示")
}
/// 隠している数。手で隠した分があれば、それも書く。
pub fn hiding_count(hidden: usize, by_hand: usize) -> String {
    match by_hand {
        0 => format!("（{hidden} 本を隠しています）"),
        n => format!("（{hidden} 本を隠しています。うち {n} 本は手で隠したもの）"),
    }
}
pub const NARROWED: &str = "多いので、30 日以内に動いたものだけです。";
pub const SHOW_CHILDREN: &str = "ここから分かれたものも出す";
pub const FOLLOW_CURRENT: &str = "今のブランチに合わせる";

pub const TITLE_FIX_ORIGIN: &str = "分かれ元を直す";
pub const ORIGIN_CHILD: &str = "選んだブランチから分かれた";
pub const ORIGIN_ORIGIN: &str = "選んだブランチの分かれ元";
pub const ORIGIN_UNRELATED: &str = "関係ない（この表示から外す）";
pub const ORIGIN_AUTO: &str = "自動に任せる（自分で決めた内容を消す）";
pub const ORIGIN_PROMISE: &str = "変わるのは ferroline の表示だけです。ブランチには何もしません。";
pub const DECIDE: &str = "決める";
pub fn origin_is_unsure(base: &str) -> String {
    format!(
        "選んだブランチ {base} と途中まで同じです。ただ、どちらが先にあったかは Git に残っていません。"
    )
}
pub fn origin_question(base: &str) -> String {
    format!("選んだブランチ {base} との関係を決めます。")
}

// ---- コミット一覧 ----
pub const UNCOMMITTED: &str = "未コミットの変更";
pub const COL_LABELS: &str = "ブランチ / タグ";
pub const COL_GRAPH: &str = "グラフ";
pub const COL_MESSAGE: &str = "メッセージ";
pub const COL_AUTHOR: &str = "作者";
pub const COL_DATE: &str = "日時";
pub const COL_HASH: &str = "ハッシュ";
pub const LOADING: &str = "読み込み中…";
pub const LOAD_MORE: &str = "続きを読み込む";
pub const NO_COMMITS: &str = "コミットがまだありません";

// ---- 右パネル ----
pub const AUTHOR: &str = "作者";
pub const COMMITTER: &str = "コミッター";
pub const DATE: &str = "日時";
pub const PARENTS: &str = "親";
pub const CHANGED_FILES: &str = "変更ファイル";
pub const TREE_VIEW: &str = "ツリー";
pub const LIST_VIEW: &str = "リスト";
pub const STAGED: &str = "ステージ済み";
pub const UNSTAGED: &str = "未ステージ";
pub const STAGE: &str = "ステージ";
pub const UNSTAGE: &str = "取り消し";
pub const STAGE_ALL: &str = "すべてステージ";
pub const UNSTAGE_ALL: &str = "すべて取り消し";
pub const DISCARD: &str = "変更を破棄";
pub const DISCARD_ALL: &str = "すべての変更を破棄";
pub const COMMIT: &str = "コミット";
pub const AMEND: &str = "直前のコミットを修正（amend）";
pub const COMMIT_MESSAGE_PLACEHOLDER: &str = "コミットメッセージ（1 行目が件名）";
pub const NO_CHANGES: &str = "変更はありません";
pub const SELECT_COMMIT: &str = "コミットを選ぶと詳細が出ます";
pub const COMPARING: &str = "比較";
pub const EXPORT_FILES: &str = "変更ファイルを書き出す";
pub const FILE_HISTORY: &str = "このファイルの履歴";
pub const OPEN_PR: &str = "プルリクエストを作る（GitHub）";
pub const COPY_PATH: &str = "パスをコピー";
pub const REPO_AUTHOR: &str = "このリポジトリの作者を設定…";
pub const TITLE_REPO_AUTHOR: &str = "このリポジトリの作者";
pub const REPO_AUTHOR_HINT: &str = "このリポジトリのコミットに使う名前とメールアドレスです（git config --local）。空にすると全体の設定に戻ります。";
pub const AUTHOR_NAME: &str = "名前（user.name）";
pub const AUTHOR_EMAIL: &str = "メールアドレス（user.email）";
pub fn file_history_title(path: &str) -> String {
    format!("ファイルの履歴: {path}")
}
pub const NOT_IN_LIST: &str = "（一覧に読み込まれていないコミット）";
pub const COPY_HASH: &str = "ハッシュをコピー";
pub const COPY_MESSAGE: &str = "メッセージをコピー";

// ---- 差分ビュー ----
pub const SIDE_BY_SIDE: &str = "左右に並べる";
pub const INLINE: &str = "1 列にまとめる";
pub const BINARY_FILE: &str = "バイナリファイルのため差分を表示できません";
pub const NO_DIFF: &str = "差分はありません";
pub const STAGE_HUNK: &str = "この部分をステージ";
pub const UNSTAGE_HUNK: &str = "この部分を取り消し";
pub const STAGE_LINES: &str = "選んだ行をステージ";
pub const UNSTAGE_LINES: &str = "選んだ行を取り消し";
pub const PICK_LINES_HINT: &str = "行の左の □ を押すと、その行だけを選べます。Shift で範囲";
pub const PICKS_LOST: &str =
    "ファイルかステージが変わったので読み直しました。行を選び直してください";
pub const CLEAR_PICKS: &str = "選択を外す";

/// 差分の見出しのボタン。
pub fn stage_picked(n: usize, staged: bool) -> String {
    let what = if staged {
        "取り消し"
    } else {
        "ステージ"
    };
    format!("選んだ {n} 行を{what}")
}

pub fn picked_lines(n: usize) -> String {
    format!("{n} 行を選んでいます")
}

pub const DIFF: &str = "差分";
pub const BLAME: &str = "行ごとの作者";
pub const SHOW_BLAME: &str = "行ごとの作者を見る";
pub const BLAME_WORKTREE: &str = "作業中のファイル";
pub const BLAME_INDEX: &str = "ステージ済みの版";
pub const BLAME_BACK: &str = "前に見ていた版へ戻る";
pub const BLAME_FAILED: &str = "作者を調べられませんでした";
pub const BLAME_HINT: &str = "左の青が濃いほど新しい行です。行を押すと、変えたコミットが出ます";
pub const BLAME_RETRY: &str = "もう一度調べる";
pub const NOT_COMMITTED: &str = "まだコミットしていない";
pub const NOT_COMMITTED_HINT: &str = "手元で変えた行です。コミットすると、作者と日付が付きます";
pub const GO_TO_COMMIT: &str = "このコミットへ移る";
pub const BLAME_BEFORE: &str = "この変更の前の版を見る";
pub const BLAME_FIRST: &str = "前の版はありません";
pub const EMPTY_FILE: &str = "空のファイルです";

pub fn as_of(hash: &str) -> String {
    format!("{hash} の時点")
}

pub fn blame_progress(known: usize, all: usize) -> String {
    format!("作者を調べています… {}%", known * 100 / all.max(1))
}

pub fn blame_stopped(known: usize, all: usize) -> String {
    format!("途中でやめました（{all} 行のうち {known} 行まで）")
}

/// 行ごとの作者を出せない理由。
pub fn cannot_blame(why: Cannot) -> &'static str {
    match why {
        Cannot::Binary => "バイナリファイルなので、行ごとの作者はありません",
        Cannot::TooBig => "20 MB を超えるファイルなので、行ごとの作者は出しません",
        Cannot::Symlink => "シンボリックリンクなので、行ごとの作者はありません",
        Cannot::Submodule => "サブモジュールなので、行ごとの作者はありません",
        Cannot::Missing => "この版には、このファイルがありません",
    }
}

pub const PICTURES_SIDE: &str = "並べる";
pub const PICTURES_SWIPE: &str = "重ねる";
pub const PICTURES_FADE: &str = "透かす";
pub const PICTURE_BEFORE: &str = "前";
pub const PICTURE_AFTER: &str = "後";
pub const PICTURE_ADDED: &str = "追加";
pub const PICTURE_REMOVED: &str = "削除";
pub const PICTURE_FIRST_FRAME: &str = "最初のコマ";
pub const PICTURE_AS_TEXT: &str = "文字で見る";
pub const PICTURE_AS_IMAGE: &str = "画像で見る";
pub const PICTURES_FAILED: &str = "画像を読めませんでした";

/// 画像を出せない理由。
pub fn unreadable(why: NoPicture) -> String {
    match why {
        NoPicture::TooHeavy => "大きすぎるので、画像を出しません（64 MB まで）".into(),
        NoPicture::TooManyPixels(w, h) => {
            format!("大きすぎるので、画像を出しません（{w} × {h}。4,000 万画素まで）")
        }
        NoPicture::TooComplex => "中身が多すぎるので、画像を出しません".into(),
        NoPicture::Broken => "壊れているため、画像を出せません".into(),
        NoPicture::Unknown => "読めない形式なので、画像を出せません".into(),
        NoPicture::Lfs => {
            "Git LFS の画像ですが、中身がまだ手元にありません（git lfs pull で取り込めます）".into()
        }
        NoPicture::TooSlow => "時間がかかりすぎるので、読むのをやめました".into(),
    }
}

/// ファイルの大きさ。
pub fn file_size(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    let mb = kb / 1024.0;
    match bytes {
        0..1024 => format!("{bytes} B"),
        _ if kb < 9.95 => format!("{kb:.1} KB"),
        _ if kb < 1023.5 => format!("{kb:.0} KB"),
        _ if mb < 99.95 => format!("{mb:.1} MB"),
        _ => format!("{mb:.0} MB"),
    }
}

/// 前からの、ファイルの大きさの増えた分・減った分。変わらなければ空。
pub fn size_change(before: u64, after: u64) -> String {
    let sign = match after.cmp(&before) {
        std::cmp::Ordering::Equal => return String::new(),
        std::cmp::Ordering::Less => '−',
        std::cmp::Ordering::Greater => '+',
    };
    format!("（{sign}{}）", file_size(after.abs_diff(before)))
}

/// 何行かの文を、1 行に収める。
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 行を選んでステージできない理由。
pub fn lines_locked(why: Locked) -> &'static str {
    match why {
        Locked::Symlink => "シンボリックリンクなので、行ごとにはステージできません",
        Locked::Submodule => "サブモジュールなので、行ごとにはステージできません",
        Locked::TypeChanged => "ファイルの種類が変わったので、行ごとにはステージできません",
        Locked::Lfs => {
            "Git LFS のファイルなので、行ごとにはステージできません（中身ではなく、置き場所の印です）"
        }
        Locked::Converted => {
            "文字に直して見せているので、行ごとにはステージできません（もとはバイナリです）"
        }
    }
}
pub const CLOSE: &str = "閉じる";

// ---- 進行中の操作 ----
pub const MERGE_IN_PROGRESS: &str = "マージの途中です。";
pub const REBASE_IN_PROGRESS: &str = "リベースの途中です。";
pub const CHERRY_PICK_IN_PROGRESS: &str = "チェリーピックの途中です。";
pub const REVERT_IN_PROGRESS: &str = "リバートの途中です。";
pub const ABORT: &str = "中止";
pub const CONTINUE: &str = "続行";
pub const SKIP_COMMIT: &str = "このコミットを飛ばす";
pub const ALL_CONFLICTS_RESOLVED: &str = "コンフリクトはすべて解決しました。「続行」で完了します（メッセージは git が用意したものを使います）。";
pub const TITLE_ABORT: &str = "中止";
pub const CONFIRM_ABORT: &str =
    "途中の操作を中止して、始める前の状態に戻します。解決した内容も失われます。";
pub const TITLE_SKIP: &str = "コミットを飛ばす";
pub const CONFIRM_SKIP: &str =
    "今のコミットを取り込まずに次へ進みます。このコミットの変更は失われます。";
pub const CONFLICT_OCCURRED: &str =
    "コンフリクトが起きました。右のパネルの「コンフリクト」から解決してください。";

pub fn conflicts_remaining(n: usize) -> String {
    format!("コンフリクトが {n} 件残っています。すべて解決すると続行できます。")
}

// ---- コンフリクトの解決 ----
pub const CONFLICTS: &str = "コンフリクト";
pub const USE_OURS: &str = "自分の版を使う";
pub const USE_THEIRS: &str = "相手の版を使う";
pub const MARK_RESOLVED: &str = "解決済みにする";
pub const OURS: &str = "自分";
pub const THEIRS: &str = "相手";
pub const BASE: &str = "共通の祖先";
pub const PICK_OURS: &str = "自分";
pub const PICK_THEIRS: &str = "相手";
pub const PICK_OURS_THEN_THEIRS: &str = "両方（自分→相手）";
pub const PICK_THEIRS_THEN_OURS: &str = "両方（相手→自分）";
pub const ALL_OURS: &str = "すべて自分";
pub const ALL_THEIRS: &str = "すべて相手";
pub const NOT_PICKED: &str = "未選択";
pub const SAVE_AND_RESOLVE: &str = "保存して解決済みにする";
pub const OPEN_IN_EDITOR: &str = "外部エディタで開く";
pub const RELOAD_FILE: &str = "ファイルを読み直す";
pub const TITLE_USE_SIDE: &str = "版を選んで解決";
pub const TITLE_MARK_RESOLVED: &str = "解決済みにする";
pub const CONFIRM_MARKERS_LEFT: &str =
    "ファイルにコンフリクトの印（<<<<<<< など）が残っています。このまま解決済みにしますか？";
pub const NO_MARKERS_LEFT: &str = "コンフリクトの印（<<<<<<<）は残っていません。内容を確かめて「解決済みにする」を押してください。";
pub const BINARY_CONFLICT: &str =
    "テキストとして読めないファイルです。どちらかの版を選んでください。";
pub const CONFLICT_DELETED_BY_US: &str = "自分の側で削除され、相手の側で変更されています。";
pub const CONFLICT_DELETED_BY_THEM: &str = "相手の側で削除され、自分の側で変更されています。";
pub const CONFLICT_BOTH_DELETED: &str =
    "両方の側で削除されています（名前の変更が食い違っています）。";
pub const CONFLICT_ADDED_BY_US: &str = "自分の側だけで追加されています。";
pub const CONFLICT_ADDED_BY_THEM: &str = "相手の側だけで追加されています。";
pub const KEEP_FILE: &str = "（ファイルを残す）";
pub const DELETE_FILE: &str = "（ファイルを削除する）";

pub fn conflict_title(i: usize, n: usize) -> String {
    format!("コンフリクト {i} / {n}")
}

pub fn conflicts_picked(picked: usize, n: usize) -> String {
    format!("{n} 件中 {picked} 件を選択")
}

pub fn confirm_use_side(side: &str, path: &str) -> String {
    format!(
        "「{path}」をファイルごと{side}の版にして、解決済みにします。作業ツリーで手を加えた内容は失われます。"
    )
}

pub fn fold_lines(n: usize) -> String {
    format!("… {n} 行 …")
}

// ---- コミット一覧の見出しのメニュー ----
pub const RESET_COLUMNS: &str = "列を初期の状態に戻す";

// ---- ラベル列（省いたラベルの一覧） ----
pub const LABEL_BRANCH: &str = "ブランチ";
pub const LABEL_REMOTE: &str = "リモート";
pub const LABEL_TAG: &str = "タグ";

// ---- 右クリックメニュー: コミット ----
pub const CHECKOUT_COMMIT: &str = "このコミットをチェックアウト（detached）";
pub const CREATE_BRANCH_HERE: &str = "ここからブランチを作成…";
pub const CREATE_TAG_HERE: &str = "ここにタグを作成…";
pub const CHERRY_PICK: &str = "チェリーピック";
pub const REVERT: &str = "リバート";
pub const RESET_TO_HERE: &str = "現在のブランチをここへリセット…";
pub const COMPARE_WITH_SELECTED: &str = "選択中のコミットと比較";

// ---- 右クリックメニュー: ブランチ ----
pub const CHECKOUT: &str = "チェックアウト";
pub const RENAME_BRANCH: &str = "名前を変更…";
pub const DELETE_BRANCH: &str = "ブランチを削除…";
pub const DELETE_REMOTE_BRANCH: &str = "リモートブランチを削除…";
pub const CHECKOUT_REMOTE: &str = "ローカルブランチを作ってチェックアウト…";
pub const PUSH_TAG: &str = "タグをプッシュ";
pub const DELETE_TAG: &str = "タグを削除…";
pub const STASH_APPLY: &str = "適用";
pub const STASH_POP: &str = "取り出し（適用して削除）";
pub const STASH_DROP: &str = "削除…";

pub fn merge_into_current(name: &str, current: &str) -> String {
    format!("{name} を {current} にマージ…")
}
pub fn rebase_current_onto(current: &str, name: &str) -> String {
    format!("{current} を {name} の上にリベース…")
}

// ---- ダイアログ ----
pub const OK: &str = "実行";
pub const CANCEL: &str = "キャンセル";
pub const BRANCH_NAME: &str = "ブランチ名";
pub const TAG_NAME: &str = "タグ名";
pub const TAG_MESSAGE: &str = "注釈（空なら軽量タグ）";
pub const CHECKOUT_AFTER_CREATE: &str = "作成後にチェックアウトする";
pub const FORCE_DELETE: &str = "マージされていなくても削除する";
pub const NO_FF: &str = "fast-forward しない（必ずマージコミットを作る）";
pub const SQUASH: &str = "squash（1 つにまとめてステージする）";
pub const SET_UPSTREAM: &str = "upstream に設定する";
pub const FORCE_WITH_LEASE: &str = "強制プッシュ（force-with-lease）";
pub const PULL_REBASE: &str = "リベースで取り込む";
pub const INCLUDE_UNTRACKED: &str = "未追跡のファイルも含める";
pub const STASH_MESSAGE: &str = "スタッシュのメッセージ（省略可）";
pub const RESET_SOFT: &str = "soft（変更をステージ済みで残す）";
pub const RESET_MIXED: &str = "mixed（変更を未ステージで残す）";
pub const RESET_HARD: &str = "hard（変更をすべて捨てる）";
pub const REMOTE_NAME: &str = "リモート";

pub fn confirm_delete_branch(name: &str) -> String {
    format!("ブランチ「{name}」を削除します。")
}
pub fn confirm_delete_remote_branch(name: &str) -> String {
    format!("リモートブランチ「{name}」をリモートから削除します。元に戻せません。")
}
pub fn confirm_delete_tag(name: &str) -> String {
    format!("タグ「{name}」を削除します。")
}
pub fn confirm_drop_stash(sel: &str) -> String {
    format!("スタッシュ「{sel}」を削除します。元に戻せません。")
}
pub fn confirm_discard(paths: &[String]) -> String {
    if paths.len() == 1 {
        format!("「{}」の変更を破棄します。元に戻せません。", paths[0])
    } else {
        format!(
            "{} 個のファイルの変更を破棄します。元に戻せません。",
            paths.len()
        )
    }
}
pub fn confirm_reset(branch: &str, hash: &str) -> String {
    format!("ブランチ「{branch}」を {hash} へリセットします。")
}
pub fn confirm_checkout(name: &str) -> String {
    format!("「{name}」をチェックアウトします。")
}
pub fn confirm_cherry_pick(hash: &str) -> String {
    format!("コミット {hash} を現在のブランチにチェリーピックします。")
}
pub fn confirm_revert(hash: &str) -> String {
    format!("コミット {hash} を打ち消すコミットを作ります。")
}
pub fn confirm_merge(name: &str, current: &str) -> String {
    format!("「{name}」を「{current}」にマージします。")
}
pub fn confirm_rebase(current: &str, name: &str) -> String {
    format!("「{current}」を「{name}」の上にリベースします。")
}
pub fn confirm_push(branch: &str, remote: &str) -> String {
    format!("「{branch}」を {remote} へプッシュします。")
}
pub fn confirm_force_push(branch: &str) -> String {
    format!("「{branch}」を強制プッシュします。リモートのコミットが失われることがあります。")
}
pub fn confirm_pull(branch: &str) -> String {
    format!("「{branch}」に upstream の変更を取り込みます。")
}
pub fn confirm_export(n: usize) -> String {
    format!("新しいフォルダを作り、{n} 個のファイルをフォルダ構成を保ったまま書き出します。")
}
pub const TITLE_CREATE_BRANCH: &str = "ブランチを作成";
pub const TITLE_RENAME_BRANCH: &str = "ブランチの名前を変更";
pub const TITLE_DELETE_BRANCH: &str = "ブランチを削除";
pub const TITLE_CHECKOUT: &str = "チェックアウト";
pub const TITLE_MERGE: &str = "マージ";
pub const TITLE_REBASE: &str = "リベース";
pub const TITLE_PUSH: &str = "プッシュ";
pub const TITLE_PULL: &str = "プル";
pub const TITLE_CREATE_TAG: &str = "タグを作成";
pub const TITLE_DELETE_TAG: &str = "タグを削除";
pub const TITLE_STASH: &str = "スタッシュを作成";
pub const TITLE_DROP_STASH: &str = "スタッシュを削除";
pub const TITLE_DISCARD: &str = "変更を破棄";
pub const TITLE_RESET: &str = "リセット";
pub const TITLE_CHERRY_PICK: &str = "チェリーピック";
pub const TITLE_REVERT: &str = "リバート";
pub const TITLE_EXPORT: &str = "変更ファイルを書き出す";
pub const TITLE_ERROR: &str = "エラー";

// ---- 失敗・完了の見出し ----
pub fn failed(what: &str) -> String {
    format!("{what}に失敗しました")
}
pub fn exported(n: usize, dest: &str) -> String {
    format!("{n} 個のファイルを {dest} に書き出しました")
}
pub const OPEN_REPO_FAILED: &str = "リポジトリを開けませんでした";
pub const LOAD_FAILED: &str = "読み込み";
pub const BUSY: &str = "ほかの git 操作の実行中です";
pub const BRANCH_NAME_EMPTY: &str = "名前を入れてください";
pub const COMMIT_MESSAGE_EMPTY: &str = "コミットメッセージを入れてください";
pub const NOTHING_STAGED: &str = "ステージ済みの変更がありません";
pub const DETACHED_HEAD: &str = "（detached HEAD）";
pub const NO_UPSTREAM_REMOTE: &str = "リモートが登録されていません";
pub const GIT_NOT_FOUND: &str = "git コマンドが見つかりません。Git をインストールしてください。";
pub fn git_too_old(v: (u32, u32, u32)) -> String {
    format!(
        "git {}.{}.{} は古いため、一部の操作が動かない可能性があります（2.30 以上を推奨）。",
        v.0, v.1, v.2
    )
}

// ---- 進行状況 ----
pub fn running(what: &str) -> String {
    format!("{what}を実行中…")
}

// ---- 設定画面 ----
pub const SETTINGS_TITLE: &str = "設定";
pub const SECTION_APPEARANCE: &str = "見た目";
pub const SETTING_THEME: &str = "画面の明るさ";
pub const THEME_SYSTEM: &str = "OS に合わせる";
pub const THEME_LIGHT: &str = "明るい";
pub const THEME_DARK: &str = "暗い";
pub const SETTING_TRANSLUCENT: &str = "背景を透かす";
pub const SETTING_TRANSLUCENT_HINT: &str = "タブの列とサイドバーに、後ろの画面がうっすら見えます";
pub const SETTING_ROW_SPACING: &str = "一覧の行の間隔";
pub const ROW_NARROW: &str = "せまい";
pub const ROW_NORMAL: &str = "標準";
pub const ROW_WIDE: &str = "ゆったり";

pub const SECTION_COMMIT_LIST: &str = "コミット一覧";
pub const SETTING_DATE_FORMAT: &str = "日時の書き方";
pub const SETTING_ORDER: &str = "コミットの並べ方";
pub const ORDER_TOPO: &str = "枝ごとにまとめる";
pub const ORDER_DATE: &str = "新しい順";
pub const SETTING_SHOW_REMOTES: &str = "リモートブランチも表示する";
pub const SETTING_COLUMNS: &str = "表示する列";

pub const SECTION_AUTHOR: &str = "作者";
pub const SETTING_AVATARS: &str = "作者のアイコンを GitHub から取得する";
pub const SETTING_AVATARS_HINT: &str = "オンにすると、作者の GitHub ユーザー ID か、リポジトリ名とコミットのハッシュを GitHub に送ります。";
pub const AVATARS_DETAIL: &str = "送る内容を見る";
pub const TITLE_AVATARS_DETAIL: &str = "GitHub に送る内容";
pub const TITLE_AVATARS_ON: &str = "GitHub から取得する";
pub const AVATARS_ON_MESSAGE: &str = "作者のアイコンを GitHub から取得しますか？";
pub const TURN_ON: &str = "オンにする";
pub const SETTING_REPO_AUTHOR: &str = "コミットに使う名前とメール";
pub fn repo_author_scope(repo: Option<&str>) -> String {
    match repo {
        Some(name) => format!("このリポジトリだけの設定（{name}）"),
        None => "リポジトリを開くと変えられます".to_string(),
    }
}
pub const CHANGE: &str = "変更…";
pub const SAVE: &str = "保存";

pub const SECTION_APP: &str = "このアプリ";
pub const SETTING_FILE: &str = "設定ファイル";
pub const SETTING_FILE_HINT: &str = "書き換えた内容は、アプリを開き直すと反映されます";
pub const OPEN: &str = "開く";
pub const SETTING_RESET: &str = "初期設定に戻す";
pub const RESET: &str = "戻す…";
pub const RESET_OK: &str = "初期設定に戻す";
pub const RESET_MESSAGE: &str = "すべての設定を初期設定に戻しますか？";
pub const RESET_NOTE: &str = "この画面の項目のほか、列の幅、差分の並べ方、変更ファイルの見せ方、設定ファイルに書いた読み込み件数も戻ります。\n\
コミットに使う名前とメール、開いているタブは変わりません。";

pub const SETTINGS_UNREADABLE: &str = "設定ファイルを読めませんでした";
pub fn settings_unreadable(u: &Unreadable) -> String {
    let why = match &u.reason {
        UnreadableReason::Syntax { line, column } => {
            format!("{line} 行目の {column} 文字目あたりに、読めない書き方があります。")
        }
        UnreadableReason::NotUtf8 => "文字コードが UTF-8 ではありません。".to_string(),
        UnreadableReason::Io(e) => format!("ファイルを開けません: {e}"),
    };
    format!(
        "{why}\n\
いまは初期設定で動いています。設定画面の「設定ファイル」から開いて直し、アプリを開き直すと元の設定に戻ります。\n\
直す前に設定を変えたときは、元の内容を {} に残します。",
        file_name(&u.kept_as)
    )
}
pub fn settings_kept(kept: &Path) -> String {
    format!(
        "設定を保存しました。読めなかった元のファイルは {} に残しました。",
        file_name(kept)
    )
}
pub fn settings_not_saved(error: &str) -> String {
    format!("設定を保存できませんでした: {error}")
}
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 取れたアイコンの保存先（`settings::config_dir` の案内用の書き方）。
const AVATARS_DIR: &str = if cfg!(target_os = "macos") {
    "~/.config/ferroline/avatars"
} else {
    "%APPDATA%\\Ferroline\\avatars"
};
pub fn avatars_note() -> String {
    format!(
        "オンにすると、次の情報を GitHub に送ります。\n\
・作者のメールが GitHub の noreply アドレスなら、ユーザー ID（avatars.githubusercontent.com へ）\n\
・それ以外は、リモートが GitHub のリポジトリに限り、リポジトリ名（owner/repo）とコミットのハッシュ（api.github.com へ）\n\
取れた画像は {AVATARS_DIR} に保存し、次からは送りません。"
    )
}

// ---- 不具合探し ----

pub const FIND_BUG: &str = "不具合の入ったコミットを探す（bisect）…";
pub const TITLE_BISECT: &str = "不具合の入ったコミットを探す";
pub const BISECT_ABOUT: &str =
    "不具合のないコミットとあるコミットの間を、半分ずつに絞って調べます。";
pub const BISECT_BAD_FIELD: &str = "不具合がある（新しい方）";
pub const BISECT_GOOD_FIELD: &str = "不具合がない（古い方）";
pub const BISECT_PICK_GOOD: &str = "選んでください";
pub const BISECT_SEARCH: &str = "タグ・ハッシュ・メッセージで探す";
pub const BISECT_NO_MATCH: &str = "当てはまるものがありません";
pub const BISECT_COUNTING: &str = "間のコミットを数えています…";
pub const BISECT_NOT_PICKED: &str =
    "不具合がなかったコミットを選ぶと、何回くらいで見つかるかが出ます。";
pub const BISECT_BEGIN: &str = "始める";
pub const BISECT_CHECK: &str = "不具合探しの準備";
pub const BISECT_START_OP: &str = "不具合探し";
pub const BISECT_MARK_OP: &str = "次のコミットへの移動";
pub const BISECT_END_OP: &str = "不具合探しの終了";
pub const BISECT_ASK: &str = "不具合はありますか？";
pub const BISECT_NO: &str = "ない";
pub const BISECT_YES: &str = "ある";
pub const BISECT_SKIP: &str = "飛ばす";
pub const BISECT_SKIP_TIP: &str = "動かせないなどで、このコミットを調べられないとき";
pub const BISECT_END: &str = "終わる";
pub const BISECT_FOUND: &str = "見つかりました";
pub const BISECT_AWAY: &str = "調べるコミットから離れています";
pub const BISECT_RETURN: &str = "戻って続ける";
pub const BISECT_WAITING: &str = "不具合探しの途中です";
pub const BISECT_WAITING_HINT: &str =
    "ターミナルで始めたものです。「ある」と「ない」のコミットを、ターミナルで決めると続けられます";
pub const BISECT_FIRST: &str = "不具合探しの途中なので、この操作はできません。先に、コミット一覧の上の「終わる」で元のところに戻ってください。";
pub const BISECT_NARROWED: &str = "ここまで絞れました";
pub const TITLE_END_BISECT: &str = "不具合探しをやめる";
pub const TITLE_CANNOT_BISECT: &str = "今は不具合探しを始められません";
pub const TITLE_CANNOT_MOVE: &str = "今は移れません";
pub const TITLE_BISECT_STAY: &str = "戻るブランチがありません";
pub const BISECT_STAY: &str = "今のコミットのまま終わる";
pub const BISECT_MARK_BAD: &str = "不具合がある";
pub const BISECT_MARK_GOOD: &str = "不具合がない";
pub const BISECT_MARK_NOW: &str = "調べているコミット";
pub const BISECT_MARK_SKIPPED: &str = "飛ばしたコミット";

/// 疑わしいコミットの数と、あと何回で見つかるか。
pub fn bisect_left(suspects: usize) -> String {
    format!(
        "疑わしいのは {} 件・あと約 {} 回",
        thousands(suspects),
        steps(suspects)
    )
}
pub fn bisect_range(n: usize) -> [String; 2] {
    [
        format!("{} 件", thousands(n)),
        format!("{} 回", steps(n).max(1)),
    ]
}
pub fn bisect_moves_files(back: &str) -> String {
    format!(
        "調べている間、ファイルは古いコミットの内容に変わります。終わると今の「{back}」に戻ります。"
    )
}
pub fn bisect_found(hash: &str) -> String {
    format!("不具合が入ったのは {hash} です")
}
pub fn bisect_unsure(n: usize) -> String {
    format!("飛ばしたコミットがあるので、{n} 件のうちのどれかまでしか分かりません")
}
pub fn back_to(name: &str) -> String {
    format!("{name} に戻る")
}
pub fn confirm_end_bisect(name: &str) -> String {
    format!("見つける前にやめて、{name} に戻ります。ここまでの答えは残りません。")
}
pub fn bisect_ended(name: &str) -> String {
    format!("不具合探しを終えて、{name} に戻りました")
}

/// 始められない・移れない理由。
pub fn bisect_refused(why: &BisectRefusal) -> String {
    use BisectRefusal::*;
    match why {
        InProgress => "マージやリベースなどの途中です。先に「続行」か「中止」で終わらせてください。".into(),
        Tidying => "コミットの整理が途中です。先に整理を終えてください。".into(),
        Undoing => "「元に戻す」が途中です。先に終わらせてください。".into(),
        Conflicted => "コンフリクトが残っています。先に解決してください。".into(),
        Already => "すでに不具合探しの途中です。".into(),
        Changed(_) => "コミットしていない変更があります。移ると混ざったり失われたりするので、先にコミットするか、スタッシュにしまってください。".into(),
        InTheWay(_) => "Git に入れていないファイルが、これから移るコミットのファイルと同じ場所にあります。移ると上書きされるので、先に別の場所へ移してください。".into(),
        NotOlder => "「不具合がない」コミットは、「不具合がある」コミットより前のものを選んでください。".into(),
        NothingOlder => "これより古いコミットがないので、調べる範囲がありません。".into(),
        Moved => "見ている間に、Git の状態が変わりました。読み直したので、もう一度確かめてください。".into(),
        StartGone(name) => format!(
            "始める前にいた「{name}」が見つかりません。消えたか、名前が変わっています。今のコミットを開いたまま終わると、あとで好きなブランチに移れます。"
        ),
        Loose(n) => format!(
            "どのブランチにも入っていないコミットが {n} 件、今の場所にあります。このまま離れると見失うので、先に「ここからブランチを作成」で残してください。"
        ),
    }
}

// ---- 元に戻す ----

pub const UNDO: &str = "元に戻す";
pub const UNDO_HEADING: &str = "最近の操作（新しい順）";
pub const UNDO_EMPTY: &str = "まだありません。ferroline で行った操作が、ここに並びます。";
pub const UNDO_ONE_BY_ONE: &str = "上から 1 つずつ戻します";
pub const UNDO_ASK: &str = "戻す…";
pub const UNDO_LOCKED: &str = "戻せません";
pub const UNDO_SENT: &str =
    "リモートに送ったものは、ほかの人がもう受け取っているかもしれないので、ここからは戻せません。";
pub const MAKE_REVERT: &str = "打ち消すコミットを作る（リバート）…";
pub const TITLE_UNDO: &str = "直前の操作を元に戻す";
pub const TITLE_CANNOT_UNDO: &str = "今は元に戻せません";
pub const UNDO_CHECK: &str = "元に戻す前の確認";
pub const UNDO_NOW: &str = "今";
pub const UNDO_THEN: &str = "戻したあと";
pub const NOTHING_CHANGED: &str = "まだ何も変えていません。";
pub const STASH_THEN_UNDO: &str = "スタッシュしてから元に戻す";
pub const STASH_BEFORE_UNDO: &str = "元に戻す前の変更";
pub const UNDO_STASH_HINT: &str = "まだ何も変えていません。変更をスタッシュにしまえば、消さずに戻せます。\
しまった変更は、あとでサイドバーの「スタッシュ」から取り出せます。";
pub const UNDO_MOVE_FILES_HINT: &str = "まだ何も変えていません。\
無視しているファイルなどが、戻すと現れるファイルと同じ場所にあります。\
別の場所に移すか、要らなければ消してから、もう一度開いてください。";
pub const UNDO_INTERRUPTED: &str = "「元に戻す」が途中で止まっています";
pub const UNDO_FINISH: &str = "続ける";
pub const UNDO_ROLLBACK: &str = "やめる";
pub const UNDO_ROLLED_BACK: &str = "「元に戻す」をやめて、始める前の状態にしました";
pub const UNDO_LEFT_AS_IS: &str =
    "止まったあとに ferroline の外で動いていたので、今の状態のままにしました";

/// 操作の名前。
pub fn undo_name(k: &Kind) -> &'static str {
    match k {
        Kind::Commit { .. } => COMMIT,
        Kind::Amend { .. } => "コミットの作り直し",
        Kind::Merge { .. } => TITLE_MERGE,
        Kind::Rebase { .. } => TITLE_REBASE,
        Kind::Pull { .. } => TITLE_PULL,
        Kind::PullAll => PULL_ALL_OP,
        Kind::CherryPick { .. } => TITLE_CHERRY_PICK,
        Kind::Revert { .. } => TITLE_REVERT,
        Kind::Reset { .. } => TITLE_RESET,
        Kind::Checkout { .. } => TITLE_CHECKOUT,
        Kind::CreateBranch { .. } => TITLE_CREATE_BRANCH,
        Kind::RenameBranch { .. } => TITLE_RENAME_BRANCH,
        Kind::DeleteBranch { .. } => TITLE_DELETE_BRANCH,
        Kind::CreateTag { .. } => TITLE_CREATE_TAG,
        Kind::DeleteTag { .. } => TITLE_DELETE_TAG,
        Kind::Stash { .. } => TITLE_STASH,
        Kind::DropStash { .. } => TITLE_DROP_STASH,
        Kind::Tidy { .. } => "コミットの整理",
        Kind::ApplyStash { pop: true, .. } => "スタッシュの取り出し",
        Kind::ApplyStash { .. } => "スタッシュの適用",
        Kind::Discard { .. } => TITLE_DISCARD,
        Kind::Push { .. } => TITLE_PUSH,
        Kind::PushTag { .. } => "タグのプッシュ",
        Kind::DeleteRemoteBranch { .. } => "リモートのブランチを削除",
    }
}

/// 操作の対象。
pub fn undo_detail(k: &Kind) -> String {
    let unnamed = |s: &str| {
        if s.is_empty() {
            "（名前なし）".into()
        } else {
            s.to_string()
        }
    };
    match k {
        Kind::Commit { subject } | Kind::Amend { subject } => subject.clone(),
        Kind::Merge {
            source,
            target,
            squash,
        } => {
            let how = if *squash {
                "（1 つにまとめて）"
            } else {
                ""
            };
            format!("{source} → {target}{how}")
        }
        Kind::Rebase { branch, onto } => format!("{branch} → {onto}"),
        Kind::Pull { branch } => branch.clone(),
        Kind::PullAll => "手元のブランチ".into(),
        Kind::CherryPick { commit } | Kind::Revert { commit } => commit.clone(),
        Kind::Reset { branch, to, mode } => {
            let mode = match mode {
                Reset::Soft => "soft",
                Reset::Mixed => "mixed",
                Reset::Hard => "hard",
            };
            format!("{branch} → {to}（{mode}）")
        }
        Kind::Checkout { to } => to.clone(),
        Kind::RenameBranch { old, new } => format!("{old} → {new}"),
        Kind::CreateBranch { name }
        | Kind::DeleteBranch { name }
        | Kind::CreateTag { name }
        | Kind::DeleteTag { name }
        | Kind::DeleteRemoteBranch { name } => name.clone(),
        Kind::Stash { message }
        | Kind::DropStash { message }
        | Kind::ApplyStash { message, .. } => unnamed(message),
        Kind::Tidy { branch, from, to } => format!("{branch} の {from} 件 → {to} 件"),
        Kind::Discard { first, count: 1 } => first.clone(),
        Kind::Discard { first, count } => format!("{first} ほか {} 件", count - 1),
        Kind::Push { branch, remote } => format!("{branch} → {remote}"),
        Kind::PushTag { name, remote } => format!("{name} → {remote}"),
    }
}

/// 名前と対象を続けて書く（例: `マージ（a → b）`）。長い件名の付くコミットは名前だけにする。
pub fn undo_label(k: &Kind) -> String {
    match k {
        Kind::Commit { .. } | Kind::Amend { .. } => undo_name(k).into(),
        _ => format!("{}（{}）", undo_name(k), undo_detail(k)),
    }
}
pub fn confirm_undo(k: &Kind) -> String {
    format!("「{}」を元に戻します。", undo_name(k))
}
pub fn undo_op(k: &Kind) -> String {
    format!("「{}」を元に戻す操作", undo_name(k))
}
pub fn undo_interrupted(k: &Kind) -> String {
    format!("{UNDO_INTERRUPTED}（{}）", undo_label(k))
}

/// 戻す前に見せる、戻るものと残るもの。
pub fn undo_facts(p: &Plan, draft: bool) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let branch = |place: &Head| match &place.branch {
        Some(b) => b.strip_prefix("refs/heads/").unwrap_or(b).to_string(),
        None => "HEAD".into(),
    };
    let r = &p.record;
    match &r.what {
        Kind::Commit { .. } => {
            v.push("コミットした内容は消えません。「ステージ済み」に戻ります".into())
        }
        Kind::Amend { .. } => {
            v.push("作り直す前のコミットに戻ります".into());
            if !p.staged.is_empty() {
                v.push("あとから足した内容は消えません。「ステージ済み」に戻ります".into());
            }
        }
        Kind::Merge { squash: true, .. } => {
            v.push("マージでステージに入った内容を外します。元のブランチには残っています".into())
        }
        Kind::DeleteBranch { .. } | Kind::DeleteTag { .. } => {
            v.push("消す前と同じコミットの位置に作り直します".into());
            v.push("今いるブランチとファイルは変わりません".into());
        }
        Kind::CreateBranch { .. } | Kind::CreateTag { .. } => {
            v.push("作ったものを消します。コミットは消えません".into())
        }
        Kind::RenameBranch { .. } => v.push("コミットとファイルは変わりません".into()),
        Kind::Checkout { .. } => v.push(format!("「{}」を開いた状態に戻ります", branch(&r.before))),
        Kind::Stash { .. } => v.push(
            "しまった変更を、作業中のファイルとステージに戻します。スタッシュからは外れます".into(),
        ),
        Kind::DropStash { .. } => v.push("スタッシュの一覧の、元の順番に戻します".into()),
        Kind::Reset {
            mode: Reset::Hard, ..
        } if r.before.tree != r.after.tree => {
            v.push("ファイルとステージを、リセットする前に戻します".into())
        }
        Kind::Reset {
            mode: Reset::Mixed, ..
        } => v.push("ステージを、リセットする前に戻します。作業中のファイルは変わりません".into()),
        Kind::Pull { .. } | Kind::PullAll => {
            v.push("受け取ったものは手元に残るので、もう一度プルできます".into())
        }
        _ => {}
    }
    let moves = !matches!(
        r.what,
        Kind::Commit { .. } | Kind::Amend { .. } | Kind::Checkout { .. }
    ) && !matches!(r.what, Kind::CreateBranch { .. });
    if moves && (p.leaving > 0 || p.returning > 0) {
        let branch = branch(&r.before);
        v.push(match (p.leaving, p.returning) {
            (l, 0) => format!("「{branch}」から {l} 件のコミットを外します"),
            (0, r) => format!("「{branch}」に {r} 件のコミットが戻ります"),
            (l, r) => {
                format!("「{branch}」の新しい {l} 件を外し、前の {r} 件に戻します")
            }
        });
    }
    if p.uncommitted > 0 && !matches!(r.what, Kind::Merge { squash: true, .. }) {
        v.push(format!(
            "コミットしていない変更（{} 件）は、そのまま残ります",
            p.uncommitted
        ));
    }
    if draft {
        v.push("入力欄に書きかけがあるので、コミットのメッセージは戻しません".into());
    }
    let commits = r
        .refs
        .iter()
        .any(|m| m.after.is_some() && m.name.starts_with("refs/heads/"));
    if p.unpublished && commits && p.leaving > 0 {
        v.push("まだプッシュしていないので、ほかの人には影響しません".into());
    }
    v
}
pub fn does_not_exist(name: &str) -> String {
    format!("{name} はありません")
}
pub fn in_stash(message: &str) -> String {
    match message.is_empty() {
        true => "変更はスタッシュにあります".into(),
        false => format!("「{message}」はスタッシュにあります"),
    }
}
pub fn not_in_stash(message: &str) -> String {
    format!("「{message}」は消えています")
}
pub const BACK_IN_FILES: &str = "変更が、作業中のファイルに戻ります";
pub const MERGED_STAGED: &str = "マージした内容（ステージ済み）";
pub const AFTER_RESET: &str = "変更をリセットしたあと";
pub fn staged_again(files: &[String]) -> String {
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    match files {
        [one] => format!("{}（ステージ済み）", name(one)),
        [first, rest @ ..] => format!("{} ほか {} 件（ステージ済み）", name(first), rest.len()),
        [] => String::new(),
    }
}
pub fn and_more(n: usize) -> String {
    format!("ほか {n} 本")
}
pub fn undo_lost(files: &[String]) -> String {
    format!(
        "リセットで消えた変更のうち、ステージしていなかったものは戻りません。\n{}",
        some_files(files)
    )
}

/// 元に戻せない理由と、次にどうすればよいか。
pub fn undo_refused(k: &Kind, why: &Refusal) -> String {
    let what = undo_label(k);
    match why {
        Refusal::NotFound => "この操作は、もう記録にありません。".into(),
        Refusal::InProgress => {
            "マージ・リベース・不具合探しなどの途中です。終わらせるか、中止してから戻してください。".into()
        }
        Refusal::Conflicted => {
            "コンフリクトが残っています。解決してから戻してください。".into()
        }
        Refusal::Moved(name) => format!(
            "「{what}」のあと、ferroline の外で「{name}」が動いています。\
古い記録のまま戻すと、そのあとの変更を失うおそれがあるので、止めました。"
        ),
        Refusal::Published(name) => format!(
            "「{name}」のコミットは、もうリモートに送られています。\
ほかの人が受け取っているかもしれないので、ここからは戻せません。"
        ),
        Refusal::OtherWorktree(name) => format!(
            "「{name}」は、別の worktree で使っています。そちらを閉じるか、別のブランチに移してから戻してください。"
        ),
        Refusal::StashGone => {
            "しまったスタッシュが、もうありません。取り出したか、消したあとのようです。".into()
        }
        Refusal::Incomplete => {
            "コンフリクトの途中で行った操作なので、戻すための記録がありません。".into()
        }
        Refusal::WouldLose(_) => {
            format!("「{what}」を元に戻すと、コミットしていない変更が失われます。")
        }
        Refusal::Undoing => {
            "前の「元に戻す」が途中で止まっています。一覧の上の帯で、続けるか、やめるかを選んでください。".into()
        }
    }
}

/// 戻したあとの知らせ（見出しと説明）。
pub fn undone(u: &Undone, message_back: bool) -> (String, String) {
    let (title, mut detail) = match &u.what {
        Kind::Commit { .. } => (
            "コミットを元に戻しました".to_string(),
            if message_back {
                "内容はステージ済みに、メッセージは入力欄に戻しました".to_string()
            } else {
                "内容はステージ済みに戻しました".to_string()
            },
        ),
        Kind::DeleteBranch { name } => ("ブランチを作り直しました".into(), name.clone()),
        Kind::DeleteTag { name } => ("タグを作り直しました".into(), name.clone()),
        Kind::Amend { .. } => (
            "コミットの作り直しを元に戻しました".into(),
            if message_back {
                "作り直したメッセージは入力欄に戻しました".to_string()
            } else {
                String::new()
            },
        ),
        // 「前 → 後」のままだと、戻したのに「後」になったように読めるので、戻った先を書く。
        k @ Kind::RenameBranch { old, .. } => (
            format!("{}を元に戻しました", undo_name(k)),
            format!("{old} に戻りました"),
        ),
        k @ Kind::Tidy { branch, from, .. } => (
            format!("{}を元に戻しました", undo_name(k)),
            format!("{branch} は、整理する前の {from} 件に戻りました"),
        ),
        k => (format!("{}を元に戻しました", undo_name(k)), undo_detail(k)),
    };
    if u.stashed {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str("コミットしていなかった変更は、スタッシュにあります");
    }
    (title, detail)
}

// ---- コミットの整理 ----

pub const TIDY_NO_STASH: &str = "コミットしていない変更をよけられませんでした。";
pub const TIDY_KEPT_CHANGES: &str = "コミットの整理をやめたときの変更";
pub const TIDY_FROM_HERE: &str = "ここから上のコミットを整理…";
pub const TIDY_CHECK: &str = "コミットの整理の準備";
pub const TIDY_HINT: &str = "上が新しい順。つまみを動かすと並べ替わります";
pub const TIDY_CLOSE: &str = "やめる";
pub const TIDY_ASK: &str = "整理する…";
pub const TIDY_KEEP: &str = "そのまま";
pub const TIDY_REWORD: &str = "メッセージを直す";
pub const TIDY_FOLD: &str = "下にまとめる";
pub const TIDY_DROP: &str = "削除";
pub const TIDY_UP: &str = "上へ移動";
pub const TIDY_DOWN: &str = "下へ移動";
pub const TIDY_LOCKED: &str = "プッシュ済み";
pub const TIDY_PUBLISHED: &str =
    "ここから下はプッシュ済み。ほかの人が使っているかもしれないので、触りません";
pub const TIDY_OPEN_PUBLISHED: &str = "プッシュ済みも整理する…";
pub const TIDY_REWORDED: &str = "書き直し";
pub const TIDY_HAS_PUBLISHED: &str = "プッシュ済みのコミットも書き換わります。";
pub const TIDY_HAS_PUBLISHED_WHY: &str = "整理すると、次のプッシュは強制プッシュになります。";
pub const TIDY_NOTHING_MINE: &str = "プッシュしていないコミットはありません。";
pub const TIDY_NOT_ALL: &str = "全部のコミットは削除できません。まとめて取り消すときは、\
右クリックの「現在のブランチをここへリセット」を使ってください。";
pub const TIDY_UNDO_LATER: &str = "整理したあとも、ツールバーの「元に戻す」で今の状態に戻せます。";
pub const TITLE_TIDY: &str = "コミットを整理";
/// 途中の整理の印が壊れているとき。
pub fn tidy_unreadable(why: &str) -> String {
    format!(
        "前の整理の記録を読めません。始める前に戻すための控えを消さないよう、何もせずに止めました。\n{why}"
    )
}
pub const TITLE_CANNOT_TIDY: &str = "コミットを整理できません";
pub const TIDY_RUN: &str = "整理する";
pub const TIDY_ONLY_MINE: &str = "プッシュしていないコミットだけなので、ほかの人には影響しません";
pub const TIDY_CAN_UNDO: &str = "終わったあと「元に戻す」で、今の状態に戻せます";
pub const TIDY_REWRITES: &str = "プッシュ済みのコミットを書き換えます。";
pub const TIDY_REWRITES_WHY: [&str; 2] = [
    "・次のプッシュは強制プッシュ（force-with-lease）になります。勝手には送りません。",
    "・同じブランチを使っている人は、手元と食い違います。先に知らせてください。",
];
pub const TIDY_AGREE: &str = "ほかの人に影響することを確かめました";
pub const TIDY_DONE: &str = "ツールバーの「元に戻す」で、整理する前に戻せます";
pub const TIDY_LEFT_IN_STASH: &str =
    "よけた変更は、整理した結果とぶつかるので、スタッシュに残しました";
pub const TIDY_STOPPED: &str = "コミットの整理が途中で止まりました";
pub const TIDY_CONFLICTED: &str =
    "コミットの整理がコンフリクトで止まりました。解決して続けるか、中止して元に戻せます。";
pub const TIDY_ABORT_OP: &str = "コミットの整理の中止";
pub const TIDY_OP: &str = "コミットの整理";
pub const TIDY_CONTINUE_OP: &str = "コミットの整理の続き";
pub const TIDY_CONFIRM_SKIP: &str =
    "このコミットの変更を入れずに、整理を続けます。「元に戻す」で、整理する前に戻せます。";
pub const TIDY_ABORT: &str = "中止して元に戻す";
pub const TITLE_ABORT_TIDY: &str = "コミットの整理を中止";
pub const TIDY_CONFIRM_ABORT: &str = "整理をやめて、始める前の状態に戻します。\
途中で解決した内容はなくなります。始める前の、コミットしていなかった変更は戻ります。";
pub const TIDY_RESTORED: &str = "整理をやめて、始める前の状態に戻しました";
pub const TIDY_LEFT_AS_IS: &str =
    "ferroline の外で動いていたので、今の状態のまま、整理だけを終わりにしました";
pub const TIDY_CHANGES_IN_STASH: &str = "戻せなかった変更は、スタッシュに残しました";
pub const TIDY_CLOSED: &str =
    "ブランチが動いたので、コミットの整理の画面を閉じました。整理は始めていません。";
pub const TIDY_OPENED: &str = "コミットの整理の画面を開いています。「整理する」か「やめる」を選んでから、もう一度行ってください。";

pub fn tidying(branch: &str) -> String {
    format!("{branch} のコミットを整理")
}
pub fn tidy_end(below: Below) -> &'static str {
    match below {
        Below::Merge => "この下はマージしたコミットです。並べ替えられないので、ここまでにします",
        Below::Root => "この下は最初のコミットです。書き換えられないので、ここまでにします",
        Below::Signed => "この下は署名付きのコミットです。署名が外れるので、ここまでにします",
        Below::More => "これより下は、そのままです",
    }
}
pub fn tidy_after(from: usize, to: usize) -> String {
    format!("整理したあと（{from} 件 → {to} 件）")
}
pub fn tidy_folded(n: usize) -> String {
    format!("＋{n} 件")
}
pub fn tidy_unchanged_below(name: &str) -> String {
    format!("{name}（ここから下は変わりません）")
}
pub fn tidy_dropping(n: usize) -> String {
    format!("{n} 件を削除します。")
}
pub fn tidy_dropping_what(subjects: &[&str]) -> String {
    let (first, rest) = subjects.split_first().unwrap_or((&"", &[]));
    match rest.len() {
        0 => format!("「{first}」で変えた内容もなくなります。"),
        n => format!("「{first}」ほか {n} 件で変えた内容もなくなります。"),
    }
}
pub fn tidy_sets_aside(n: usize) -> String {
    format!("コミットしていない変更（{n} 件）は、整理の間だけよけて、終わったら戻します。")
}
pub fn tidy_other_refs(names: &[String]) -> String {
    const MAX: usize = 3;
    let shown = names[..names.len().min(MAX)].join("、");
    let more = match names.len().saturating_sub(MAX) {
        0 => String::new(),
        n => format!(" ほか {n} 個"),
    };
    format!("{shown}{more} は、整理する前のコミットを指したままになります。")
}
pub fn confirm_tidy(branch: &str, from: usize, to: usize) -> String {
    if from == to {
        format!("「{branch}」のコミット {from} 件を整理します。")
    } else {
        format!("「{branch}」のコミット {from} 件を {to} 件にします。")
    }
}
pub fn tidy_published_target(branch: &str, n: usize) -> String {
    format!("{branch}（プッシュ済みのコミット {n} 件を含む）")
}
pub fn tidy_drops(n: usize) -> String {
    format!("削除する {n} 件の変更は、なくなります")
}
pub fn tidied(from: usize, to: usize) -> String {
    format!("コミットを整理しました（{from} 件 → {to} 件）")
}
pub fn tidy_in_progress(done: usize, total: usize) -> String {
    format!("コミットの整理の途中です（{done} / {total}）")
}
/// 止まったところと、次にすること。`conflicts` は残っているコンフリクトの数。
pub fn tidy_stopped_at(subject: &str, fold: bool, conflicts: usize) -> String {
    let at = match fold {
        true => format!("「{subject}」をまとめるところで止まりました。"),
        false => format!("「{subject}」を積み直すところで止まりました。"),
    };
    match conflicts {
        0 => format!("{at}コンフリクトは残っていません。続行できます。"),
        n => format!("{at}{}", conflicts_remaining(n)),
    }
}
pub fn tidy_interrupted(branch: &str) -> String {
    format!(
        "{branch} のコミットの整理が途中で止まっています。よけておいた変更は、選んだあとに戻ります"
    )
}

/// 整理を始められない理由と、次にどうすればよいか。
pub fn tidy_refused(why: &TidyRefusal) -> String {
    match why {
        TidyRefusal::Detached => {
            "ブランチを開いていません。整理したいブランチに切り替えてから選んでください。".into()
        }
        TidyRefusal::NotOnBranch => {
            "選んだコミットは、今のブランチの一続きの履歴にありません。\
今のブランチのコミットを選んでください。".into()
        }
        TidyRefusal::Merge => "選んだコミットか、その上に、マージしたコミットがあります。\
マージしたコミットは並べ替えられないので、それより上のコミットを選んでください。".into(),
        TidyRefusal::Root => {
            "最初のコミットは書き換えられません。その 1 つ上のコミットを選んでください。".into()
        }
        TidyRefusal::Signed => "選んだコミットか、その上に、署名付きのコミットがあります。\
書き換えると署名が外れるので、整理できません。".into(),
        TidyRefusal::TooMany => format!(
            "一度に整理できるのは {} 件までです。もっと上のコミットを選んでください。",
            crate::git::tidy::LIMIT
        ),
        TidyRefusal::Signing => "コミットに署名を付ける設定（commit.gpgsign）になっています。\
ferroline は署名を付け直せないので、整理できません。".into(),
        TidyRefusal::InProgress => {
            "マージやリベースなどの途中です。終わらせるか、中止してから始めてください。".into()
        }
        TidyRefusal::Bisecting => {
            "不具合探し（bisect）の途中です。終わらせてから始めてください。".into()
        }
        TidyRefusal::Unfinished => "前のコミットの整理が途中で止まっています。\
続けるか、中止して元に戻してから始めてください。".into(),
        TidyRefusal::Undoing => "「元に戻す」が途中で止まっています。\
一覧の上の帯で、続けるか、やめるかを選んでください。".into(),
        TidyRefusal::OtherWorktree(path) => {
            format!("このブランチは、別の worktree でも使っています。そちらを閉じてから始めてください。\n{path}")
        }
        TidyRefusal::Conflicted => {
            "コンフリクトが残っています。解決してから始めてください。".into()
        }
        TidyRefusal::IntentToAdd(files) => format!(
            "追加する予定の印（git add -N）だけが付いたファイルは、整理の間よけておけません。\
ステージするか、印を外してから始めてください。\n{}",
            some_files(files)
        ),
        TidyRefusal::InTheWay(files) => format!(
            "追跡していないファイルが、整理の途中で書くファイルと同じ場所にあります。\
上書きしないように止めました。別の場所に移してから始めてください。\n{}",
            some_files(files)
        ),
        TidyRefusal::Moved => {
            "見ている間に、ブランチやファイルが動きました。画面を読み直したので、もう一度選んでください。".into()
        }
        TidyRefusal::Published => "見ている間に、整理するコミットがリモートに送られました。\
ほかの人が使っているかもしれないので、止めました。".into(),
        TidyRefusal::EmptyMessage => {
            "メッセージが空のコミットがあります。メッセージを入れてください。".into()
        }
        TidyRefusal::Hook(out) => format!(
            "このリポジトリの確かめ（commit-msg フック）が、直したメッセージを断りました。\n{}",
            out.trim()
        ),
        TidyRefusal::BadPlan => {
            "この並びには整理できません。変えたところがあるか、全部を削除していないかを確かめてください。".into()
        }
    }
}

pub const GIT_STILL_RUNNING: &str =
    "別の git が動いています。終わってから、もう一度押してください。";
pub fn undo_unknown_files(files: &[String]) -> String {
    format!(
        "止まったあとに変わったファイルがあるので、上書きせずに止めました。\n\
中身を確かめて、要らなければ破棄するか、別の場所に写してから、もう一度押してください。\n{}",
        some_files(files)
    )
}
/// ファイル名を並べる。多ければ、残りの数だけを出す。
pub fn some_files(files: &[String]) -> String {
    const MAX: usize = 8;
    let mut s = files[..files.len().min(MAX)].join("\n");
    if files.len() > MAX {
        s.push_str(&format!("\n…ほか {} 件", files.len() - MAX));
    }
    s
}

// ---- worktree ----
pub const OPEN_IN_WORKTREE: &str = "別のフォルダで開く（worktree）…";
pub const TITLE_ADD_WORKTREE: &str = "別のフォルダで開く（worktree）";
pub const ADD_WORKTREE_ABOUT: &str =
    "ブランチを、今のフォルダとは別の場所に開きます。今の作業はそのまま続けられます。";
pub const ADD_WORKTREE_NOTE: &str = "片付けるときは、サイドバーの worktree を右クリックして「削除…」。\
コミットしていない変更が残っていれば、消さずに止まります。";
pub const OPEN_AFTER_ADD: &str = "作ったらタブで開く";
pub const MAKE: &str = "作る";
pub const WORKTREE_WITH_TROUBLE: &str = "worktree はできましたが、途中で失敗したものがあります";
pub const WORKTREE_IS_MISSING: &str = "そのフォルダが見つかりません。要らなければ、サイドバーの worktree を右クリックして、登録を外してください。";
pub const STOPPING: &str = "やめています…";
pub const ADD_WORKTREE_OP: &str = "worktree の作成";
pub const REMOVE_WORKTREE_OP: &str = "worktree の削除";
pub const CHECK_WORKTREE_OP: &str = "worktree の中の確認";
pub const WORKTREE_INSIDE_REPO: &str = "このリポジトリのフォルダの中には作れません。\
外の場所か、Git が無視しているフォルダの中にしてください。";
pub const HERE_NOW: &str = "今ここ";
pub const HAS_CHANGES: &str = "変更あり";
pub const WORKTREE_LOCKED: &str = "ロック中";
pub const FOLDER_MISSING: &str = "フォルダなし";
pub const OPEN_IN_TAB: &str = "タブで開く";
pub const OPEN_WORKTREE_TAB: &str = "開いている worktree をタブで開く";
pub const FORGET_WORKTREE: &str = "登録を外す…";
pub const REMOVE_WORKTREE: &str = "削除…";
pub const TITLE_REMOVE_WORKTREE: &str = "worktree を削除";
pub const TITLE_FORGET_WORKTREE: &str = "worktree の登録を外す";
pub const TITLE_CANNOT_REMOVE_WORKTREE: &str = "この worktree は消せません";
pub const TITLE_WORKTREE_LEFT: &str = "フォルダが残りました";
pub const FORGET: &str = "登録を外す";
pub const NOTHING_REMOVED: &str = "まだ何も消していません。";
pub const AGREE_REMOVE_IGNORED: &str = "上のファイルも一緒に消す（元に戻せません）";
pub const WORKTREE_CHANGED: &str =
    "確かめたあとに、フォルダの中が変わりました。もう一度確かめてください。";
pub const WORKTREE_GONE: &str = "この worktree は、もう登録されていません";
pub const HALF_MADE_LEFT: &str = "作りかけのフォルダを片づけられませんでした";
pub const TITLE_OPEN_ELSEWHERE: &str = "ほかのフォルダで開いているブランチです";
pub const DROP_OPEN_ELSEWHERE: &str = "このブランチは、別の worktree で開いています。\
1 つのブランチは、同時に 1 か所でしか開けません。";
pub const NOT_WHILE_OPEN_ELSEWHERE: &str = "このブランチは、別の worktree で開いています。\
消すと、そのフォルダの作業が宙に浮きます。先に、サイドバーの worktree から片付けてください。";

pub fn worktree_added(branch: &str) -> String {
    format!("{branch} を別のフォルダで開きました")
}
pub fn worktree_removed(name: &str) -> String {
    format!("worktree「{name}」を削除しました")
}
pub fn confirm_remove_worktree(branch: Option<&str>) -> String {
    match branch {
        Some(b) => format!(
            "このフォルダを消します。コミットしていない変更はありません。\
ブランチ「{b}」とコミットは、このリポジトリに残ります。"
        ),
        None => "このフォルダを消します。コミットしていない変更はありません。\
コミットは、このリポジトリに残ります。"
            .into(),
    }
}
pub const CONFIRM_FORGET_WORKTREE: &str = "この場所にフォルダが見つからないので、登録だけを外します。\
外したドライブにあるときや、フォルダを移しただけのときは、外さないでください。";
pub fn ignored_leftovers(n: usize) -> String {
    format!(
        "Git が無視しているものが {n} 件残っています。Git には入っていないので、消すと元に戻せません。"
    )
}
pub fn worktree_left(path: &std::path::Path) -> String {
    format!(
        "worktree の登録は外しましたが、ほかのアプリが使っているファイルがあり、フォルダを消しきれませんでした。\
使っているアプリを閉じてから、フォルダを消してください。\n{}",
        path.display()
    )
}
pub fn worktree_stays(why: &Stays) -> String {
    match why {
        Stays::Main => "リポジトリの本体があるフォルダなので、消せません。".into(),
        Stays::Here => "今このタブで開いているフォルダです。\
ほかの worktree のタブを開いて、そこから消してください。"
            .into(),
        Stays::Locked(reason) if reason.trim().is_empty() => {
            "ロックされています。ロックした人が、端末の git worktree unlock で外すと消せます。"
                .into()
        }
        Stays::Locked(reason) => format!(
            "ロックされています。ロックした人が、端末の git worktree unlock で外すと消せます。\n理由: {}",
            reason.trim()
        ),
        Stays::Replaced => {
            "この場所に、別のものがあります。登録と合わないので、触りません。".into()
        }
        Stays::Busy => "マージ・リベース・整理・不具合探しなどの途中です。\
タブで開いて、終えるか中止してください。"
            .into(),
        Stays::Changed(_) => {
            "コミットしていない変更か、Git に追加していないファイルが残っています。\
タブで開いて、コミットするか、要らなければ捨ててください。"
                .into()
        }
        Stays::Commits(n) => format!(
            "どのブランチにも入っていないコミットが {n} 件あります。消すとたどれなくなります。\
タブで開いて、ブランチを作ってください。"
        ),
        Stays::Submodules(_) => "中でサブモジュールを使っています。\
サブモジュールの中だけにあるコミットも一緒に消えるので、ここからは消せません。"
            .into(),
    }
}
pub const OPEN_IN_ANOTHER_TAB: &str = "別のタブで開いています。先に、そのタブを閉じてください。";

// ---- サブモジュール ----
pub const SUBMODULE_MOVED_AWAY: &str = "位置がちがう";
pub const SUBMODULE_NOT_FETCHED: &str = "未取得";
pub const ALIGN_SUBMODULE: &str = "記録された位置に合わせる…";
pub const GET_SUBMODULE: &str = "取得する…";
pub const TITLE_ALIGN_SUBMODULE: &str = "サブモジュールを記録された位置に合わせる";
pub const TITLE_GET_SUBMODULE: &str = "サブモジュールを取得する";
pub const TITLE_CANNOT_ALIGN: &str = "今は合わせられません";
pub const ALIGN_ABOUT: &str =
    "このリポジトリが覚えている位置に、サブモジュールの中のファイルを入れ替えます。";
pub const GET_ABOUT: &str = "サブモジュールの中身を、つなぐ先から取得します。";
pub const ALIGN: &str = "合わせる";
pub const GET: &str = "取得する";
pub const ALIGN_OP: &str = "サブモジュールの更新";
pub const CHECK_SUBMODULE_OP: &str = "サブモジュールの確認";
pub const POSITION: &str = "位置";
pub const CONNECTS_TO: &str = "つなぐ先";
pub const NO_CONNECTION: &str = "つなぎません（記録された位置は、手元にあります）";
pub const ALREADY_THERE: &str = "もう記録された位置にいます";
pub const SUBMODULE_GONE: &str = "このサブモジュールは、もう登録されていません";
pub const SUBMODULE_BROKEN: &str = "サブモジュールの .git が壊れているので、触りません";
pub const SUBMODULE_MOVED: &str =
    "確かめたあとに、記録された位置かつなぐ先が変わりました。もう一度開いてください。";
pub const RECORDED_NOT_FOUND: &str = "記録された位置のコミットが、つなぐ先に見つかりません。\
サブモジュールの側で、まだプッシュされていないのかもしれません。";

pub fn submodule_aligned(name: &str) -> String {
    format!("{name} を記録された位置に合わせました")
}
pub fn stopped_midway(what: &str) -> String {
    format!("{what}をやめました")
}
pub fn submodule_held(why: &Held) -> String {
    match why {
        Held::Changed(_) => {
            "サブモジュールの中に、コミットしていない変更があります。上書きしないように止めました。\
タブで開いて、先にコミットするか、スタッシュにしまってください。"
                .into()
        }
        Held::InTheWay(_) => {
            "サブモジュールの中の、Git に入れていないファイルが上書きされてしまいます。\
別の場所に移してから、もう一度選んでください。"
                .into()
        }
        Held::Busy => "サブモジュールの中で、マージ・リベース・不具合探しなどの途中です。\
タブで開いて、終えるか中止してください。"
            .into(),
        Held::Loose(n) => format!(
            "サブモジュールの中に、どのブランチにも入っていないコミットが {n} 件あります。移ると見失います。\
タブで開いて、ブランチを作ってください。"
        ),
        Held::Conflicted => {
            "このサブモジュールの位置がコンフリクトしています。先に解決してください。".into()
        }
        Held::Occupied => {
            "取得する場所に、もうファイルがあります。別の場所に移してください。".into()
        }
    }
}

// ---- プルリクエスト ----

pub const SETTING_PULLS: &str = "GitHub のプルリクエストを出す";
pub const SETTING_PULLS_HINT: &str = "サイドバーに一覧を出します。オンにすると GitHub と通信します";
pub const PULLS_ON_MESSAGE: &str = "サイドバーに、受付中のプルリクエストを出しますか？";
/// つなぐ先と送る内容。`repos` は、開いているタブの GitHub のリポジトリ（owner/repo）。
pub fn pulls_details(repos: &[String]) -> Vec<(&'static str, String)> {
    let sent = match repos {
        [] => "見ているタブのリポジトリの名前（owner/repo）と、プルリクエストの番号".to_string(),
        _ => format!(
            "見ているタブのリポジトリの名前（{}）と、プルリクエストの番号",
            repos.join("、")
        ),
    };
    vec![
        ("つなぐ先", "api.github.com".to_string()),
        ("送る内容", sent),
        (
            "受け取る内容",
            "題名・説明・作者・ブランチの名前・承認・自動テストの結果".to_string(),
        ),
    ]
}
pub const PULLS_PROMISE: &str = "コードやコミットしていない変更は送りません";
pub const LOGIN: &str = "ログイン";
pub const PULLS_LOGIN: &str = "GitHub CLI（gh）のログインを使う";
pub const PULLS_LOGIN_ABOUT: &str = "このパソコンの gh が、ferroline の代わりに GitHub とやり取りします。ferroline は鍵を受け取らず、保存もしません。";
pub const GH_FOUND: &str =
    "gh が見つかりました。どのアカウントで見ているかは、オンにしたあとに出します";
pub const GH_NOT_FOUND_YET: &str =
    "gh が見つかりません。cli.github.com から入れて、端末で gh auth login を実行してください";

pub const PULLS: &str = "プルリクエスト";
pub const PULLS_REFRESH: &str = "プルリクエストを読み直す";
pub const PULLS_LOADING: &str = "読み込んでいます…";
pub const PULLS_STOPPED: &str = "読み込みをやめました";
pub const PULLS_STOP: &str = "やめる";
pub const PULLS_NONE: &str = "受付中のものはありません";
pub const PULLS_NOT_GITHUB: &str = "GitHub のリモートがありません";
pub const PULLS_NOT_GITHUB_TIP: &str = "プルリクエストを出せるのは、github.com のリモートがあるリポジトリだけです。GitLab や会社の中の GitHub（Enterprise Server）には対応していません。";
pub fn pulls_more(n: usize) -> String {
    format!("ほか {n} 件を GitHub で見る")
}
pub fn pulls_seen_by(account: &str) -> String {
    format!("{account} で見ています")
}
pub fn pulls_seen_by_tip(repo: &str, account: &str, at: &str) -> String {
    format!("{repo} を、gh にログインしている {account} で見ています（{at} に取得）")
}
pub fn pulls_from(repo: &str) -> String {
    format!("{repo} を見る")
}
pub fn at_clock(unix: i64) -> String {
    match Local.timestamp_opt(unix, 0).single() {
        Some(t) => t.format("%H:%M").to_string(),
        None => String::new(),
    }
}

pub const PULL_OPEN: &str = "受付中";
pub const PULL_DRAFT: &str = "下書き";
pub const PULL_MERGED: &str = "マージ済み";
pub const PULL_CLOSED: &str = "閉じています";
pub fn pull_updated(time: i64, now: i64) -> String {
    format!("{}に更新", format_relative(time, now))
}
pub const REVIEWERS: &str = "確かめ役";
pub const REVIEW_TEAM: &str = "チーム";
pub const NO_REVIEWERS: &str = "まだ決まっていません";
pub fn verdict(v: Verdict) -> &'static str {
    match v {
        Verdict::Approved => "承認",
        Verdict::Changes => "直してほしい",
        Verdict::Commented => "コメント",
        Verdict::Waiting => "まだ",
    }
}
pub const AUTO_TESTS: &str = "自動テスト";
pub const NO_TESTS: &str = "ありません";
pub fn test_result(c: &Checks) -> String {
    let Checks {
        total,
        failed,
        waiting,
        failed_names,
    } = c;
    let mut s = match (*failed, *waiting) {
        (0, 0) => format!("{total} 件すべて成功"),
        (0, w) => format!("{total} 件のうち {w} 件が終わっていません"),
        (f, 0) => format!("{total} 件のうち {f} 件が失敗"),
        (f, w) => format!("{total} 件のうち {f} 件が失敗、{w} 件が終わっていません"),
    };
    let names: Vec<&str> = failed_names.iter().map(String::as_str).collect();
    let names: Vec<&str> = names
        .into_iter()
        .filter(|n| !n.is_empty())
        .take(3)
        .collect();
    if !names.is_empty() {
        s.push_str(&format!("（{}）", names.join("、")));
    }
    s
}
pub fn check_tip(c: Option<Check>) -> &'static str {
    match c {
        Some(Check::Passed) => "自動テストは成功",
        Some(Check::Failed) => "自動テストが失敗",
        Some(Check::Waiting) => "自動テストが終わっていません",
        None => "自動テストはありません",
    }
}
pub const PULL_NO_BODY: &str = "説明はありません";
pub const PULL_BODY_CUT: &str = "長いので、続きは GitHub で見てください";
pub const PULL_CHECK_OUT: &str = "手元で開く";
pub const PULL_CHECK_OUT_MENU: &str = "手元で開く…";
pub const PULL_ON_GITHUB: &str = "GitHub で開く";
pub const PULL_COPY_LINK: &str = "リンクをコピー";
pub const PULL_NOT_HERE: &str = "このプルリクエストのコミットは、まだ手元にありません。取得すると、変更ファイルを見られます。ブランチは変わりません。";
pub const PULL_FETCH: &str = "取得する";
pub const PULL_FETCH_OP: &str = "プルリクエストの取得";
pub const PULL_OPEN_OP: &str = "プルリクエストの取得と切り替え";
pub fn pull_footer(at: &str, account: &str) -> String {
    format!("{at} に取得（{account} で見ています）\n承認やマージは GitHub の画面で行います")
}
pub const PULL_MOVED_ON: &str = "見ている間に、プルリクエストが新しくなりました。一覧を読み直してから、もう一度開いてください。";
pub const PULL_BAD_NAME: &str = "このブランチの名前は、手元では使えません。";
pub fn pull_opening(how: &Opening) -> String {
    match how {
        Opening::Switch { branch, same } if *same => {
            format!("手元にあるブランチ「{branch}」に切り替えます。")
        }
        Opening::Switch { branch, .. } => format!(
            "手元にあるブランチ「{branch}」に切り替えます。プルリクエストの今の位置とはちがいますが、中身は動かしません。新しい分は、切り替えてからプルで取り込めます。"
        ),
        Opening::Track { branch } => {
            format!("ブランチ「{branch}」を取得して作り、切り替えます。")
        }
        Opening::New { branch } => {
            format!("プルリクエストの今の位置に、新しいブランチ「{branch}」を作って切り替えます。")
        }
    }
}
pub fn pull_opening_details(url: Option<String>) -> Vec<(&'static str, String)> {
    vec![(
        "つなぐ先",
        url.unwrap_or_else(|| "つなぎません（手元にあるものを使います）".to_string()),
    )]
}
pub const PULL_OPEN_NOTE: &str =
    "コミットしていない変更はそのまま残ります。上書きになるときは、切り替えずに止まります。";
pub const PULL_ALREADY_HERE: &str = "もう手元で開いています";

pub const TITLE_PULL_TROUBLE: &str = "プルリクエストを読めません";
/// 読めなかった理由。1 つめは行に出す短い言葉、2 つめは何が起きてどうすればよいか。
pub fn pull_trouble(why: &Trouble, repo: &str, account: Option<&str>) -> (&'static str, String) {
    let who = match account {
        Some(a) => format!("{a} "),
        None => "今のアカウント".to_string(),
    };
    match why {
        Trouble::NoGh => (
            "gh が見つかりません",
            "GitHub CLI（gh）が見つかりません。cli.github.com から入れて、端末で gh auth login を実行し、ferroline を開き直してください。".into(),
        ),
        Trouble::LoggedOut => (
            "gh でログインしていません",
            "gh でログインしていません。端末で gh auth login を実行してから、もう一度試してください。".into(),
        ),
        Trouble::BadLogin => (
            "gh のログインが切れています",
            "gh のログインの期限が切れたか、取り消されています。端末で gh auth login をやり直してください。".into(),
        ),
        Trouble::NeedsSso => (
            "組織の許可が要ります",
            format!("{repo} の組織は、SSO での許可を求めています。GitHub の画面で gh を許可するか、端末で gh auth refresh を実行してください。"),
        ),
        Trouble::NotFound => (
            "見つからないか、権限がありません",
            format!("{repo} か、そのプルリクエストが見つかりません。名前が変わったか、{who}に見る権限がありません。別のアカウントで見るときは、端末で gh auth switch を実行してください。"),
        ),
        Trouble::Forbidden => (
            "権限が足りません",
            format!("{who}のログインでは、{repo} のプルリクエストを見られません。端末で gh auth status を実行して、アカウントと許可を確かめてください。"),
        ),
        Trouble::Limited => (
            "回数の上限に達しました",
            "GitHub に問い合わせられる回数の上限に達しました。上限は 1 時間ごとに戻ります。しばらくしてから試してください。".into(),
        ),
        Trouble::Offline => (
            "GitHub につながりません",
            "api.github.com につながりません。ネットワークを確かめてから、もう一度試してください。".into(),
        ),
        Trouble::Slow => (
            "GitHub から返事がありません",
            "30 秒待ちましたが、返事がありませんでした。しばらくしてから試してください。".into(),
        ),
        Trouble::Server => (
            "GitHub が不調です",
            "GitHub の側でエラーが起きています。しばらくしてから試してください。".into(),
        ),
        Trouble::Other(said) => (
            "読めませんでした",
            format!("gh が次のように答えました。\n{said}"),
        ),
    }
}

// ---- 日時 ----

/// `2026/12/02 10:09` の形にする。
pub fn format_date(unix: i64) -> String {
    match Local.timestamp_opt(unix, 0).single() {
        Some(t) => t.format("%Y/%m/%d %H:%M").to_string(),
        None => String::new(),
    }
}

/// 「3 時間前」の形にする。`now` は UNIX 時刻（秒）。
pub fn format_relative(unix: i64, now: i64) -> String {
    let d = (now - unix).max(0);
    const MIN: i64 = 60;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    if d < MIN {
        "たった今".to_string()
    } else if d < HOUR {
        format!("{} 分前", d / MIN)
    } else if d < DAY {
        format!("{} 時間前", d / HOUR)
    } else if d < 30 * DAY {
        format!("{} 日前", d / DAY)
    } else if d < 365 * DAY {
        format!("{} か月前", d / (30 * DAY))
    } else {
        format!("{} 年前", d / (365 * DAY))
    }
}

pub fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// 作者名から頭文字を作る（アバターの代わり）。
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let mut s = String::new();
    match words.len() {
        0 => s.push('?'),
        1 => {
            let w = words[0];
            let mut chars = w.chars();
            if let Some(c) = chars.next() {
                s.extend(c.to_uppercase());
                // ASCII の名前は 2 文字、日本語などは 1 文字
                if c.is_ascii_alphabetic()
                    && let Some(c2) = chars.next()
                {
                    s.extend(c2.to_lowercase());
                }
            }
        }
        _ => {
            for w in [words[0], words[words.len() - 1]] {
                if let Some(c) = w.chars().next() {
                    s.extend(c.to_uppercase());
                }
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dates() {
        assert_eq!(format_relative(1000, 1010), "たった今");
        assert_eq!(format_relative(0, 3 * 3600 + 5), "3 時間前");
        assert_eq!(format_relative(0, 2 * 86400), "2 日前");
    }

    /// 戻したあとの知らせは、「前 → 後」ではなく戻った先を書く。
    #[test]
    fn undone_says_where_it_went_back() {
        let detail = |what| {
            let undone = Undone {
                what,
                message: None,
                stashed: false,
            };
            super::undone(&undone, false).1
        };
        let tidy = Kind::Tidy {
            branch: "main".into(),
            from: 4,
            to: 2,
        };
        assert_eq!(detail(tidy), "main は、整理する前の 4 件に戻りました");
        let rename = Kind::RenameBranch {
            old: "前の名前".into(),
            new: "新しい名前".into(),
        };
        assert_eq!(detail(rename), "前の名前 に戻りました");
    }

    #[test]
    fn initials_from_names() {
        assert_eq!(initials("Jane Doe"), "JD");
        assert_eq!(initials("Tester"), "Te");
        assert_eq!(initials("山田"), "山");
        assert_eq!(initials(""), "?");
    }
}
