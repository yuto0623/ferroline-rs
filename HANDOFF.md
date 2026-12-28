# 引き継ぎメモ（AI 向け）

このリポジトリで作業を続ける AI のためのメモです。最初にこれと [README.md](README.md)、[docs/SPEC.md](docs/SPEC.md) を読んでください。

最終更新: 2026-12-07（`main` = `f8be795`）

---

## 1. これは何か

**Ferroline for Git** — Rust で書いた、Windows 向けのデスクトップ Git クライアント。コミットグラフが中心。

- 画面: [GPUI](https://gpui-kit.com)（crate は `gpui-kit` 0.12。中身は `gpui-component` 0.12 と `gpui-fast`）
- Git 操作: libgit2 は使わず、インストール済みの `git` コマンドを子プロセスで呼ぶ
- UI の言語: 日本語のみ（文言はすべて [src/text.rs](src/text.rs) に集める）
- ライセンス: MIT。既存の Git ツール（GitKraken など）の名前・見た目をまねない（仕様書 12 章）
- 利用者はこのアプリを普段使いしている。インストール先は `%LOCALAPPDATA%\Programs\Ferroline\`

## 2. ビルド・テスト・起動

```powershell
cargo build                     # デバッグ版（初回は数分）
cargo test                      # 単体テスト 35 件 + git 操作のテスト 15 件（一時リポジトリで実際に git を動かす）
cargo clippy --all-targets      # 警告ゼロを保つ
cargo fmt
cargo run --release --example bench -- <リポジトリ> [件数]   # 読み込みの時間を測る
```

- 環境: Windows 11、rustc 1.100（1.93 では gpui がビルドできない）、git 2.56（Git for Windows）
- **この PC は `core.autocrlf=true`**。テスト用リポジトリでは `core.autocrlf false` にしている（[tests/git_ops.rs](tests/git_ops.rs) の `new_repo`）
- 作業ツリーのファイルは CRLF と LF が混ざっている（インデックスは LF）。git が直すので気にしなくてよい

## 3. コードの地図

```
src/
  git/            git コマンドを呼ぶ層（UI に依存しない。テストはここを叩く）
    mod.rs        Repo（root / git_dir / common_dir を開いたときに 1 回だけ聞いて覚える）、git の起動
    ops.rs        読み取り・書き込みの操作すべて（log, refs, status, diff, merge, rebase, stash, コンフリクト解決…）
    parse.rs      git の出力の解析（status, refs, log, HEAD ファイル, remote 設定…）
    remote.rs     リモートの追加・変更・削除と、URL に入ったログイン情報を隠す処理（`redact`）
    create.rs     クローンと新規作成（既にあるフォルダを触らない・途中のものの片づけ）
    watched.rs    git を見張りながら動かす（進み具合・中止・時間切れ）と、裏の静かなフェッチ
    job.rs        やめるときに、git から生まれたものをまとめて止める（Windows の Job Object）
    pull_all.rs   全ブランチのプル（進めてよいかの判断と、安全な進め方）
    undo.rs       元に戻す（操作の前後の記録と、戻す前の確認・戻し方・途中で止まったときの後始末）
    tidy.rs       コミットの整理（始められるかの確かめ・`git rebase -i` の動かし方・止まったときの続け方と、始める前への戻し方）
    bisect.rs     不具合探し（始められるかの確かめ・今の状態の読み取り・答え・元の場所への戻し方）
    worktree.rs   worktree の一覧・作成・削除（消してよいかの確かめ。`Stays` が消せない理由）
    submodule.rs  サブモジュールの一覧・ずれの見分け・記録された位置へ合わせる（`Held` が進めない理由）
    pull_request.rs プルリクエストのコミットの取得と、手元のブランチの決め方（名前がぶつかるときは `pr-番号`）
    diff.rs       差分の解析（バイト列のまま読み、画面には `encoding.rs` で文字にして渡す）
    stage.rs      選んだ行だけのステージと取り消し（`git apply` は使わず、中身を組み立ててステージに直に置く）
    blame.rs      行ごとの作者（`git blame --incremental` を読みながら渡す。途中でやめられる）
    picture.rs    画像の差分のための、前と後の中身（Git LFS は手元にある本物を読む。取りには行かない）
    encoding.rs   UTF-8 でないファイル（Shift_JIS・EUC-JP）を見せるための読み方
    conflict.rs   コンフリクトの印（<<<<<<< 等）の解析と、選んだ側での書き直し
  graph.rs        コミットグラフのレーン計算（仕様書 7 章）
  auto_fetch.rs   自動フェッチの予定・結果・順番待ち（UI に依存しない）
  filter.rs       表示するブランチの絞り込み（UI に依存しない）
  related.rs      ブランチの関係の判定（つながりだけの表示）。読み取りは `git/lineage.rs`、画面は `ui/related.rs`。今動いているものだけの表示もここで決める
  picture.rs      画像を読んで、画面に出せる大きさに縮める（大きさの上限・壊れたもの・SVG の守り。UI に依存しない）
  search.rs       検索と、「履歴の帯」の時期ごとの集計（UI に依存しない）
  settings.rs     settings.json / state.json。列の幅・表示もここ
  text.rs         画面の文言（日本語）と日付の整形
  pulls.rs        GitHub のプルリクエストを `gh` に読ませる（設定でオンのときだけ。失敗の理由の見分けもここ）
  watch.rs        .git と作業ツリーの監視（notify）
  avatar.rs       GitHub からの作者アイコン取得（設定でオンのときだけ）
  ui/
    app.rs        ウィンドウ全体: タブ（ウィンドウの最上段）、キー操作、確認用フック
    toolbar.rs    ツールバー: 左に状態（処理中・結果の札）、真ん中に操作、右に検索。両端に、サイドバーと右の欄を開け閉めするボタン
    repo_view.rs  タブ 1 つ分の状態と読み込み・run_op（git 操作の実行）
    layout.rs     サイドバー｜一覧｜右パネル（詳細＋差分）の配置と、境目のドラッグ。差分を右と一覧の下のどちらに出すかもここ（`Sizes`）
    commit_list.rs コミット一覧（見出し・列幅・列の表示・ラベル・グラフ・検索の印）
    search_bar.rs 検索欄と履歴の帯。`search_ui_tests.rs` はアプリ全体を見えない窓で動かすテスト
    band.rs       一覧の上に出す帯（絞り込み中など）。`filter_ui_tests.rs` は絞り込みを本物の窓で動かすテスト
    details.rs    右パネル（コミット詳細／ステージング／コンフリクトの区分）
    file_list.rs  右パネルの変更ファイルの一覧（見える行だけを作る）。`file_list_ui_tests.rs` は本物の窓で動かすテスト
    diff_view.rs  差分ビュー
    blame_view.rs 行ごとの作者（差分ビューの場所に出す。いつも一覧の下）
    picture_view.rs 画像の差分（差分ビューの場所に出す。いつも一覧の下）
    conflict_view.rs コンフリクトの解決画面（差分ビューの場所に出す）
    operations.rs 確認ダイアログを経て git 操作を呼ぶ関数群
    pull_all.rs   プルの ▼ のメニューと、全ブランチのプルの結果（札と一覧）
    undo.rs       ツールバーの矢印と最近の操作の一覧、戻す前の確認、途中で止まったときの帯
    tidy.rs       コミットの整理の画面（並べ替える一覧・「整理したあと」・確認・途中で止まったときの帯）
    bisect.rs     不具合探し（始めるダイアログ・一覧の上の帯・行の印・やめる確認）
    places.rs     サイドバーの「worktree」「サブモジュール」と、その作成・削除・位置合わせの確認。途中でやめられる操作（`run_stoppable`）もここ
    pulls.rs      プルリクエスト（サイドバーの一覧・右パネルの中身・オンにする前と手元で開く前の確認）
    menus.rs      右クリックメニュー（対象ごと）
    settings_view.rs 設定画面（1 枚のカード。変えたらすぐ反映）
    dialogs.rs    確認ダイアログ・エラー表示
    platform.rs   OS ごとの書体・差し色・角丸（Windows と Mac の値を並べて持つ）
    menu_bar.rs   Mac のメニューバー（Windows では使わない）
    sidebar.rs / theme.rs / avatars.rs
docs/MACOS.md     Mac 向けに変えた所、未確認の所、実機のチェックリスト、型の確認のしかた
tests/git_ops.rs  一時リポジトリで git 操作の層を確かめる結合テスト
tests/pull_all.rs  全ブランチのプルの結合テスト
tests/bisect.rs    不具合探しの結合テスト
tests/worktree.rs / tests/submodule.rs  worktree とサブモジュールの結合テスト
tests/pulls.rs     プルリクエストの結合テスト（身代わりの `gh` を使う。GitHub にはつながない）
examples/fake_gh.rs 身代わりの `gh`。隣の `fake_gh/` の JSON を返す。画面の確認でも `gh.exe` という名前にして PATH の先頭に置く
examples/bench.rs 読み込み時間の計測
scripts/          Windows インストーラー（Inno Setup）
```

### 大事な仕組み

- **git 操作は `RepoView::run_op` / `quick_op` で背景スレッドに出す**。実行中は `busy` に操作名が入り、ほかの操作を受け付けない。終わったら必ず `reload`。失敗したら git のエラー文をそのまま見せる（訳さない）
- **操作が新しくコンフリクトして止まったら**、エラーではなく案内を出して「未コミットの変更」の行を選ぶ（`run_op` 内。操作の前の状態は画面が持っている `self.status` を使い、失敗したときだけ git status を読む）
- **読み込みは並行**: `load_all` で refs / log / status を `std::thread::scope` で同時に読む。`Repo::refs` の中もさらに並行
- **git の起動は `DETACHED_PROCESS`**（[src/git/mod.rs](src/git/mod.rs) `hide_console`）。`CREATE_NO_WINDOW` だと 1 回 25 ms ほど余計にかかった。git がさらに起動する ssh・フックにも窓が出ないことは確認済み
- **git を途中でやめるときは Job Object ごと止める**（[src/git/job.rs](src/git/job.rs)）。`taskkill /T` は親をたどるので、親が先に終わった sh の子（`cygwin-console-helper` など）が残り、クローンの作りかけのフォルダをつかみ続けた。最後まで動いた git が残した常駐のものは止めない
- **起動時は git をなるべく呼ばない**。この PC では git 1 回が約 0.1 秒かかる。`Repo::open` はふつうのリポジトリなら `.git` フォルダを探して場所を決め（`Repo::find_plain`、`rev-parse` と同じ形にそろえる）、ワークツリーなどだけ git に聞く。起動時は表示中のタブだけ先に読み込み、読み終えてから残りのタブを読む（`load_others_if_ready`）。git の版の確認は画面を出したあと裏で行う
- **検索**: 小文字にした文字列と時期の区切りは、読み込んだときに裏で 1 回だけ作る（`SearchIndex`）。当たりはコミットの番号、今いる当たりはハッシュで覚え、読み直しで行がずれても別のコミットへ移らないようにする。検索欄は一覧に重なるので窓全体の最後に描き、ツールバーには場所だけを空ける（`search_slot`）。変換中の Enter・Esc は `keep_composing` で止める
- **元に戻す**: 履歴・ブランチ・タグ・スタッシュ・ファイルを変える操作は、`Repo::recorded(Kind::…, |r| …)` で包んで呼ぶ（包み忘れると一覧に出ない）。続行は `recorded_resume`、中止は `recorded_abort`。記録は `.git/ferroline/undo.json`、要るコミットは `refs/ferroline/undo/*` で押さえる（見張り `watch.rs` とグラフは、どちらも見ない）。判断や書き換えには `read_undo_log`（読めなければエラー）を使い、画面に出すときだけ `undo_log`（読めなければ空）を使う。空と見なして保存すると、前の記録が消える
- **コミットの整理**: `git rebase -i` に、作っておいた手順のファイルを渡して動かす。状態は `.git/ferroline/tidy.json`（控えは `.git/ferroline/tidy/`）、要るコミットは `refs/ferroline/tidy/*`。始める前に全部を控えるので、どの段階で落ちても `tidy_abort` で始める前に戻る。止まっている間は `RepoView::tidy_progress` があり、続行・飛ばす・中止はリベース用ではなく整理用のものを呼ぶ。画面を開いている間は `run_op` がほかの操作を断る（整理からは `run_op_now`）
- **不具合探し**: 動かすのは `git bisect` そのもので、ferroline は何も覚えない。状態は読み込みのたびに `.git/BISECT_*` と `refs/bisect/*` から求める（端末で始めた・終えた場合も合う）。途中で場所を動かす操作は、画面では `stops_for_bisect`、git の層では `refuse_while_bisecting` で止める。答えるたびに git がファイルを書き換えるので、移っている最中は途中でやめられない（作業フォルダが中途半端になる）
- **worktree とサブモジュール**: 一覧は読み込みのたびに読む（`.git/worktrees` や `.gitmodules` がなければ git を起動しない）。変更の有無は `check_places` が裏で調べ、タブを閉じると止まる。**`git worktree remove` は無視しているファイルを黙って消す**ので、先に `worktree_removal` で全部を調べ、消す直前にもう一度確かめる。`refs/ferroline/*` は worktree の間で共有され番号がぶつかるので、worktree では `refs/worktree/ferroline/*` に書く（`Repo::own_refs`）。フェッチとプルには `fetch.recurseSubmodules=false` を渡し、押していないのにサブモジュールの先へつながないようにしている
- **プルリクエスト**: 設定 `remote.pullRequests`（初めはオフ）がオンのときだけ `gh api graphql` を起動する（[src/pulls.rs](src/pulls.rs) の `ask` だけが起動する）。使うのは読むだけの問い合わせで、鍵には触れない（`gh auth token` なども呼ばない）。`gh` は PATH の絶対パスから探し、関係のないフォルダで動かす（リポジトリの中の設定や偽の `gh.exe` を拾わない）。**題名・説明・名前はほかの人が書いた文字**なので、`plain` で制御文字などを外してから画面に出し、コミットの番号は 16 進数だけ、ブランチの名前は `check-ref-format` を通したものだけを git に渡す。GitHub の画面を開く URL も、届いた値ではなく番号から組み立てる。画面テストでは `GhAt` で身代わりを指す（指さなければ `gh` がない扱いになり、本物は動かない）
- **途中でやめられる操作は `run_stoppable`**。ツールバーの札に × が出る。`op` は `&AtomicBool` を見て、やめたら `Ok(None)` を返す。ファイルを書き換え始めたら、半端に残さないために最後まで進める
- **設定は `SettingsGlobal`（gpui の Global）**。変えたら `ui::save_settings(cx)`（保存の失敗や、読めないファイルを残したことを知らせる）と `cx.refresh_windows()`
- 取り返しのつかない操作（削除・hard reset・破棄・force push・版を選んでの解決）は確認ダイアログで対象名を見せる（仕様書 6 章）

## 4. 作業の進め方（利用者との約束）

- **返事・コメント・コミットメッセージは日本語**。コードの識別子は英語
- **コミットは頼まれたときだけ**。`main` にいたらブランチを切ってからコミットし、「main に取り込む」と言われたら `git merge --ff-only` で取り込む（マージコミットを作らない）。リモートは GitHub の公開リポジトリ `yuto0623/ferroline-rs`（`origin`）。**push は頼まれたときだけ**。コミットの作者メールは GitHub の匿名アドレス（このリポジトリの `user.email` に設定済み）にし、会社のアドレスを入れない
- コミットメッセージは Conventional Commits ＋日本語の件名、本文に「なぜ」と「何を」を書く（`git log` を参照）
- 変更したら `cargo fmt` → `cargo build` → `cargo clippy --all-targets` → `cargo test` を通し、**画面も撮って確かめる**（6 章）
- README の「できること」・設定の例・確認用フックの表は、機能を足したら更新する
- 利用者は「インストール済みのアプリも更新して」と頼むことが多い（5 章の手順）

## 5. インストール済みアプリの更新

Inno Setup はこの PC に入っていないので、セットアップ exe は作らず **exe を差し替える**。セットアップがしていることも「exe とライセンス 2 つのコピー」だけなので、バージョンが同じなら結果は同じ。

```powershell
cargo build --locked --release --bin ferroline
$src = "target\release\ferroline.exe"; $dst = "$env:LOCALAPPDATA\Programs\Ferroline\ferroline.exe"
$procs = Get-Process ferroline -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $dst }
foreach ($p in $procs) { $p.CloseMainWindow() | Out-Null }
foreach ($p in $procs) { if (-not $p.WaitForExit(5000)) { Stop-Process -Id $p.Id -Force } }
Copy-Item $dst "$dst.bak" -Force; Copy-Item $src $dst -Force
Start-Process $dst -WorkingDirectory (Split-Path $dst)
# 起動して応答するのを確かめてから "$dst.bak" を消す（アンインストールで消えない余計なファイルを残さない）
```

起動中のアプリを閉じるので、利用者に頼まれたときだけ行う。

## 6. 画面の確かめ方

デバッグビルドは環境変数で状態を再現できる（README の表）。主なもの:

| 変数 | 内容 |
|---|---|
| `FERROLINE_CONFIG_DIR` | 設定の保存先（**普段の設定を汚さないよう必ず一時フォルダにする**） |
| `FERROLINE_DEBUG_OPEN` | 開くリポジトリ（`;` 区切り）。前回のタブは開かず、状態も保存しない |
| `FERROLINE_DEBUG_SELECT` / `_COMPARE` / `_FILE` / `_SEARCH` / `_DIALOG` | 行・比較の相手の行・ファイル・検索・ダイアログ |
| `FERROLINE_DEBUG_PICKS` | 解決画面の選び方（`o,t,ot,to,-`） |
| `FERROLINE_DEBUG_BUSY` | 処理中の札だけ出す |

**撮り方の注意**:
- `Graphics.CopyFromScreen` は使わない。窓が手前に来ず、**利用者の別の窓（ブラウザなど）が写る**ことがあった。`PrintWindow(hwnd, hdc, 2)`（PW_RENDERFULLCONTENT）でアプリの窓だけを撮る
- 設定で `"appearance": { "translucent": false }` にすると見やすい（すりガラスの確認のときだけ true）
- マウス操作は `PostMessage` で送れる（窓が手前になくてよい）: `WM_MOUSEMOVE 0x200`、`WM_LBUTTONDOWN 0x201 / UP 0x202`（wParam=1）、`WM_RBUTTONDOWN 0x204 / UP 0x205`（wParam=2）。lParam はクライアント座標（`ClientToScreen` と `GetWindowRect` の差で、撮った画像の座標から直す）。ドラッグは DOWN → wParam=1 の MOVE を数回 → UP。ダブルクリックは DOWN/UP を 2 回続けて送る（`WM_LBUTTONDBLCLK` では反応しない）
- 画面の倍率は 125%（論理 1px = 画像 1.25px）
- 撮ったものに利用者の個人的な内容が写っていたら、すぐ消して使わない

確認用のリポジトリは一時フォルダに作る（コンフリクト中のもの、5 万コミットのものなど）。5 万コミットは `git fast-import` に生成した入力を流すと数秒でできる。

## 7. 最近やったこと（新しい順）

| コミット | 内容 | 決めたこと・理由 |
|---|---|---|
| 2026-12-27 | サイドバーのボタンを左端に、Ctrl+B | 案 A〜E から、利用者が A（左は左の端、右は右の端）を選んだ。端のボタンは窓の端まで押せるように、ツールバーの左右の余白をなくしてある。Ctrl+B（Mac は ⌘B）は `key_must_wait` で、変換中とダイアログ・メニューが出ている間は止める。リポジトリを開いていないときは、ボタンもキーも効かない。押し続けても 1 回だけ動く: 割り当てからの操作には「押し続けているか」が届かないので、割り当て（`SIDEBAR_KEY`）は説明とメニューの表示だけに使い、キーは `sidebar_key` で直接受ける |
| 2026-12-27 | ツールバーの操作を真ん中に | 案 A〜E から、利用者が B（真ん中・アイコンの下に小さな名前）を選んだ。真ん中のボタンは**幅を決め打ち**（`toolbar.rs` の `*_W`）にし、件数や札が出ても動かない。足したり幅を変えたりしたら `CENTER_W` も合わせる（検索欄がどこまで伸びるかを、これで決めている）。左の札は長ければ途中で切る。開いた検索欄は、場所が足りなければ真ん中のボタンをおおい、その間はボタンを隠す |
| 2026-12-26 | プルリクエストの一覧と確認 | ログインは `gh` に任せる（利用者の決定）。画面案では、オンにする前の確認に「○○ でログイン中」と出していたが、**オンにするまで `gh` を起動しない**約束と両立しないので、`gh` が見つかったかだけを出し、アカウントはオンにしたあとに出す。チームの名前は余分な権限（read:org）が要るので読まない。コミットが手元にないときは「取得する」を出し、押すまで取りにいかない。**本物の GitHub と `gh` ではまだ確かめていない**（身代わりだけ） |
| 2026-12-26 | worktree とサブモジュール | 消す・上書きする前に、失われるものを全部調べて止まる。サブモジュールの位置が違うだけのものは「書きかけの変更」と見なさない（位置合わせで戻せるため） |
| 2026-12-26 | 不具合探し（bisect） | `git bisect` をそのまま使い、状態は毎回 `.git` から読む。始める前の確かめで、書きかけの変更や途中の操作があれば理由を出して始めさせない |
| 2026-12-25 | 画像の差分 | GPUI の `img()` に任せず `picture::read` で読む（大きさの上限を決め、SVG が外を読まないようにするため）。大きさは画素を読む前に見て、4,000 万画素で断る。読むのは同時に 1 枚で、15 秒であきらめる。画面には長い辺 1,600 までに縮めたものだけを渡し、小さく出すとちらつくので半分ずつの版も持つ。**使い終わった画像は `drop_used` で GPU から外す**（`Shown` を落とすと次の描画で外れる）。中身が同じなら読み直しても画像を作り直さない。`image` と `resvg` は gpui-kit がすでに使っているもので、クレートは増えていない |
| 2026-12-25 | 行ごとの作者 | 作業中のファイルとステージの版は、画面に出した本文を `--contents -` で git に渡す（読み直すと、本文と作者がずれることがある）。開いているものは `RepoView::blame` にあり、**落とすと裏の git も止まる**（`Drop`）。選択を変えて開いているファイルを閉じるところは `leave_file` を通す。コミットへ移るときだけは `stay` で閉じずに残す。読み直しで本文も HEAD も同じなら調べ直さない |
| 2026-12-25 | 行単位のステージ | hunk 単位も同じ `Repo::stage_lines` を通す。書き換えた行は消した行のあった場所に入れる（`git add -p` の編集では、残した行の後ろに回る）。**直前に差分を読み直し、画面のものと 1 バイトでも違えば何もせずに読み直す**（`LinesStaged::Stale`）。差分は `FileDiff::raw` を比べて、変わったら選択を外す。ステージだけの操作なので「元に戻す」には記録しない（コミットを戻すと、選んでステージした状態に戻る）。差分の行は `DiffRows` に 1 回だけ作り、描くたびに作り直さない |
| 2026-12-25 | 今動いているブランチだけの表示 | squash の見分け（`git/squash.rs`）は `git diff-tree` と `git patch-id` をつないで 1 回で済ませる。`git commit-tree` を使うよくあるやり方は、作業用のコミットがリポジトリに残るので使わない。結果は patch-id ごと覚え、次からは増えた分だけ調べる |
| 2026-12-24 | つながりのあるブランチだけの表示 | 条件（`filter::Rule`）から残すブランチを決め、あとは手で隠す絞り込みと同じ起点の渡し方に載せた。結果は参照が変わったときだけ求め直す。履歴の全体ではなく、幹に入っていないコミットだけを読む。reflog は git を起動せずファイルから読む |
| 2026-12-25 | コミットの整理 | 自分でコミットを積み直さず `git rebase -i` に任せる（コンフリクトの解決や、外のコマンドからの続行がそのまま使える）。変更は `--autostash` を使わず自分でよける（ステージの状態と改行コードまで戻すため）。大きさの変わったファイルを git は中身を見ずに「変わった」とするので、戻したあとに `update-index --index-info` で覚え直させる。**署名は付け直せないので、署名付きと `commit.gpgsign` では始めない**。画面案との違いは、画面を開いている間ツールバーの操作を押せなくしたこと、アプリが閉じたあとの帯、ほかのブランチとタグが元のコミットを指したままになる注意を足したこと |
| 2026-12-25 | 元に戻す | 操作の前後の差（参照・HEAD・ステージの tree・スタッシュ）を記録し、**今の状態が記録の「後」と同じときだけ**戻す。ファイルは `git read-tree -m -u` で動かすので、手元の変更とぶつかれば何も変えずに断られる。戻す途中の印も記録に書き、落ちても続けるか、やめるかを選べる。**プッシュより下の操作は戻さない**。破棄とスタッシュの適用は戻せないが、下の操作は塞がない。画面案との違いは、途中で止まったときの帯と、hard リセットで戻らないファイルの注意を足したこと |
| 2026-12-24 | クローンと新規作成 | 「＋」をメニューに変えた（利用者の承認ずみ。Ctrl+O は変えない）。**クローンのタブは `app.clones` にあり、`active` が `tabs.len()` 以上のときに見ている**。このとき `active_tab()` は None。フォルダは先に `create_dir` で作り、自分のものだと分かるものだけを消す。サブモジュールは 2 段目に分け、失敗しても本体を残す |
| 2026-12-24 | 自動フェッチ | 裏の git には `GCM_INTERACTIVE=never`・空の `GIT_ASKPASS`・ssh の BatchMode を渡し、入力を求めさせない（`Repo::fetch_quietly`）。**リモートを使う操作を足すときは `after_auto_fetch` で包む**（同じ参照の取り合いで失敗しないように）。`--no-write-fetch-head` なので、変化がなければ画面の読み直しも起きない |
| 2026-12-24 | リモートの管理 | git のコマンドとエラーの文は `git/mod.rs` の `describe`・`pick_message` でまとめて `remote::redact` を通す。**URL を画面に出すときは必ず `redact` を通す**。変更の画面で隠した `***` は、つなぎ先が同じときだけ元に戻して保存する（`unredact`） |
| 2026-12-24 | 表示するブランチの絞り込み | 絞り込み中だけ、参照を読んでから `git log --stdin` に起点を渡す（ふだんの読み込みの速さは変えない）。起点が 1 つもないと git は HEAD から読むので、呼ばずに空にする。帯（`ui/band.rs`）はコミットの整理・不具合探しでも使う予定 |
| 2026-12-23 | 変更ファイルの一覧を、見える行だけ作るようにした | 未追跡 754 件で 1 回の描画が約 100 ms かかっていた。右パネル全体で 1 つのスクロールのままにするため `uniform_list` は使わず、全部の高さを取った `canvas` の中で見える行だけを作る（`ui/file_list.rs`）。**行の ID はパスで決める**（番号だと、押している間の読み直しで別のファイルに効く）。フォーカスのある行と Tab の移り先は、見えなくても作る |
| 2026-12-23 | 境目のドラッグで列が消えないようにした | 列を隠す判断に列の幅を使っていたので、作者を広げるだけで作者が消えた。**隠すかどうかは一覧の幅だけで決め**（`ShownColumns::fitted`）、入りきらない幅は縮める（`ColumnWidths::fitted`）。ドラッグはメッセージの列が 180px になった所で止まる（`spare`）。サイドバー・右パネルの境目も、出ている列が隠れる手前で止まる（`layout::sidebar_limit` / `right_limit`） |
| 2026-12-23 | プルの ▼ に「すべてのブランチをプル」 | 3 案から A を利用者が選んだ。**fast-forward だけ**で、強制更新・マージコミット・リベース・スタッシュ・ブランチの新規作成はしない（`git/pull_all.rs`）。開いていないブランチは `update-ref` に元の値を渡して進める。フェッチはリモートごとに行い、失敗したリモートを追跡するブランチには触らない。未追跡のファイルがあるだけなら進める（利用者の決定）。届くファイルと名前がぶつかるときは、無視しているファイルも含めて上書きせずに止まる（`Repo::pull_blockers`。▼ のメニューも同じ関数を使う） |
| 2026-12-22 | 設定画面を 1 枚のカードに変えた | 4 案から B を利用者が選んだ。変えたらすぐ反映し、「実行」「キャンセル」はない。読み込み件数は画面から外し、ファイルの値だけ使う。読めない設定ファイルは消さずに残す |
| 2026-12-22 | Mac 向けの直し（書体・⌘・メニューバー・Finder・PATH） | **実機では未確認**。型だけを Windows の PC で確かめた。残りは `docs/MACOS.md`。Windows の動きと見た目は変えていない |
| 2026-12-22 | 画面を Windows 11 になじむ明るい見た目に変えた | 6 案から F を利用者が選んだ（「グラフのデザインだけあまり変えないで」）。**グラフの描き方は変えない**。配色は明暗の 2 組（`theme::Tone`）で、`apply_theme` が設定と OS の明るさから選ぶ。差分は右パネルの下（`diff.panelLayout`）、狭いときは一覧の下（`diff.layout`） |
| `f8be795` | 見出しの右クリックで列を出す・隠す | 案 A〜D から A を利用者が選んだ。メッセージ列は常に出す。`commitList.shown` に保存 |
| `421b872` | 列の境目のドラッグを直した | 2 列の間の境目は**両隣で幅をやりとり**する。メッセージ列と接する境目はその列だけ変える（`settings::Boundary`） |
| `72564e7` | 列の幅をドラッグで変える | `commitList.columns` に保存。ダブルクリックで初期の幅 |
| `eb07c37` `3b7e10c` | ラベルと「+N」にツールチップ | ラベルは 1 コミット 2 つまで表示（`SHOWN = 2`）、残りは「+N」 |
| `f47723e` | 処理中の表示をツールバー内の札に | タブ列の下の帯は出るたびに画面がずれた。案 A〜D から A |
| `6743b85` | すりガラスでダイアログが透ける問題 | すりガラスでは `tokens.background` を透明にしている（`apply_theme`）。**ダイアログを開くときは必ず `.bg(theme::dialog_bg())`** |
| `b20adcf` | 読み込みの高速化（0.71 秒 → 約 0.1 秒） | 本体の git を直接起動する案は**効果なし**で入れていない（遅さの原因はコンソールだった） |
| `f7f2c27`〜`ae8a5aa` | コンフリクトの解決画面 | 行ごとに自分／相手／両方を選んで保存。片方で削除・バイナリは版を選ぶだけ。続行・飛ばす・中止 |

## 8. まだないもの（候補）

利用者の関心は「GitKraken にある機能をそろえる」こと。次の候補（仕様書 5 章の優先度つき）:

- 仕様書にないもの: LFS、署名、reflog、パッチの作成・適用、GitHub 以外の連携

画面の案を出すときは、利用者は**画像（図）で複数案を並べて**見せると選びやすいようだった。

## 9. はまりどころ

- `overflow_hidden` は四角くしか切り抜かない。角の丸いカード（`theme::card()`）は、中身が角にかからないよう下に余白を取っている
- 色は `hex(Palette::…)` で描くたびに求める。**`Hsla` を保存して使い回すと、明るさを切り替えても変わらない**
- 暗い画面のメニュー・ツールチップなど gpui-component の部品の色は `apply_theme` で上書きしている。新しい部品を使うときは暗い画面でも撮って確かめる
- 書体の名前を画面のコードに直接書かない（`theme::ui_font`・`JP_FONT`・`dialogs::MONO` を使う）。その OS に無い書体は GPUI が別の書体に置き換え、差分の桁がずれる
- `Button::toggled` は読み上げ用で見た目が変わらない。選択中の見た目には `.selected()` も付ける
- `use gpui_kit::*` は `test` マクロも持ち込む。テストのモジュールで `use super::*` とすると `#[test]` がコンパイルできなくなるので、使うものだけ読み込む
- **gpui-component のダイアログ**は `tokens.background` で塗る → すりガラスで透ける（7 章）。`Dialog` は `.bg()` を後から上書きできる
- **ダイアログの中の Enter は、どこを選んでいても「決定」（`on_ok`）になる**。ボタンやスイッチを Enter で動かすには、外側で `Confirm` アクションを先に受け取る（`settings_view::pressable`）。確認ダイアログでは「キャンセル」と閉じるボタンの上の Enter で実行しないようにしてある
- 要素を `layout_as_root` で単独に配置するとき、行からはみ出す文字は位置が負になり、点への丸めが逆向きになって 1 点ずれる（`file_list.rs` は上に余白を足して避けている）
- gpui-kit の `test-support` は使えない（必要な `gpui-pre-bench-metrics` 0.3.15 が公開されていない）。画面のテストは、見えない窓を開いて `window.dispatch_event` で入力を渡す（`file_list_ui_tests.rs`。Windows だけ）
- 画面のテストで「何も起きない」ことを確かめるときは、決まった時間を待たない。遅い PC では「まだ起きていないだけ」と区別できない。操作は始まったその場で `busy` になるので、それを見る。ダイアログは、出たことだけでなく、どれが出たかを `dialogs::last_shown` で確かめる（`undo_ui_tests.rs` の `wait_dialog`・`closes_without_running`）
- テストの git を包んで遅らせるときは、包むほうも `DETACHED_PROCESS` で本物の git を起動する。付けないと、git 1 回ごとに端末の窓が開く
- 未ステージとステージ済みの見出しのボタンは ID が同じ（`tree-view` / `list-view`）。そのため Tab は一覧を飛ばし、行のボタンには Shift+Tab で入る
- `flex_shrink()` は引数を取る（`flex_shrink(1.)`）。ツールチップ・ドラッグには `.id(...)` が要る
- Git Bash のヒアドキュメントで Python を流すと、`'\0'` `'\t'` が本物の NUL・タブになったり、`'''` で bash が止まったりした。**長い書き換えはスクリプトをファイルに書いてから実行**するか、Edit ツールを使う
- `git apply --cached --unidiff-zero` で一部の塊だけを入れると、**追加だけの塊が違う位置に入る**ことがあった。コミットを細かく分けるときは、`git hash-object -w` ＋ `git update-index --cacheinfo` で中身を直接入れ、途中のコミットごとにビルドとテストを通して確かめる
- `--git-common-dir` は相対パスで返ることがある（`Repo::open` で開いた場所からの相対として扱っている）
- reftable 形式のリポジトリでは `.git/HEAD` に本当の値が入っていないので、git に聞き直す（`Repo::read_head`）
- `git log HEAD` はコミットのない HEAD で失敗するので、そのときだけ読み直す（`log_with`）
