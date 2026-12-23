# Ferroline for Git

A Git client written in Rust.

コミットグラフを中心にした、Windows 向けのデスクトップ Git クライアントです。画面は [GPUI](https://gpui-kit.com)（gpui-kit）で描き、Git の操作はインストール済みの `git` コマンドを呼び出して行います。仕様は [docs/SPEC.md](docs/SPEC.md) にあります。

## 必要なもの

- Windows 10 / 11（Mac でも動きますが、まだ確かめていない項目があります。[docs/MACOS.md](docs/MACOS.md)）
- Git 2.30 以上（`git` に PATH が通っていること）
- ビルドする場合: Rust（edition 2024 に対応したもの）

## ビルドと起動

```sh
cargo run --release
```

実行ファイルは `target/release/ferroline.exe` にできます。

## Mac のアプリ（.app）

リポジトリ直下で次を実行すると、`target/app/Ferroline.app` に生成されます。`/Applications` には入れません。

```sh
./scripts/build-app.sh
```

Mac ではこの `.app` から起動してください。実行ファイルを直接起動すると、OS が出すフォルダ選択のボタンが英語になります。作った Mac で使うための仮の署名だけなので、ほかの Mac に配るには Developer ID の署名と公証が別に必要です。

## Windows インストーラー

`Ferroline-<バージョン>-windows-x64-setup.exe` を実行すると、現在のユーザー向けにインストールされます。スタートメニューの「Ferroline for Git」から起動し、Windows の「設定 → アプリ」からアンインストールできます。Git はあらかじめインストールし、PATH を通してください。

インストーラーの作成には x64 の Rust MSVC ツールチェーンと [Inno Setup](https://jrsoftware.org/inno-setup/downloads) 6.6 以降が必要です。リポジトリ直下で次を実行すると、`target/installer/` に生成されます。

```powershell
.\scripts\build-installer.ps1 -Iscc "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
```

## できること

- 複数のリポジトリをタブで開く（閉じたものは「最近のリポジトリ」に残る。次の起動で前回のタブを開き直す）。タブはドラッグ、右クリックの「左へ移動」「右へ移動」、Ctrl+Shift+PageUp / PageDown で並べ替える。入りきらないときは横にスクロールでき（ホイール・下端のスクロールバー）、選んだタブは見える位置までずれる。タブの右の「∨」で開いているタブの一覧から選べる
- すべてのブランチのコミットをグラフ付きで表示。ラベル列・作者の頭文字の丸・レーン色の帯つき
- コミット一覧の列の幅を、見出しの境目をドラッグして変える（ダブルクリックで初期の幅に戻す）。見出しを右クリックして、出す列を選ぶ（ハッシュの列は初めは出していない）。ドラッグで列が消えることはなく、メッセージやほかの列が最小の幅になった所で止まる。窓が狭くて入りきらないときは、列を縮め、それでも件名が読めなくなるならハッシュ・作者・日時の順に一時的に隠す（窓を広げれば戻る）。ラベルにマウスを乗せると全部の名前を出す。ラベルが入りきらないときの「+N」をクリックすると、そのコミットの全ラベルを縦に並べて出す（右クリック・ドラッグ・ダブルクリックは一覧のラベルと同じ）
- 先頭に「未コミットの変更」の行。ファイル単位・変更箇所（hunk）単位のステージと取り消し、コミット、amend、変更の破棄
- コミットの詳細と変更ファイル（ツリー表示・リスト表示）、差分（左右に並べる・1 列にまとめる。変わった語に濃い色を付け、1 列のときは長い行を横スクロールで読める）。差分は右パネルの下に出し、右パネルを隠したときや狭いときは一覧の下に出す。並べ方は場所ごとに覚える
- 2 つのコミットの比較、ファイルの履歴、変更ファイルをフォルダ構成のまま書き出す
- コミット一覧で Ctrl＋クリックで個別選択、Shift＋クリックで範囲選択。右パネルで選択の両端を比較し、「変更ファイルを書き出す」で、選んだ場所に新しいフォルダ（`リポジトリ名_始点-終点`）を作り、終点のファイルをフォルダ構成ごと保存する
- ブランチの作成・チェックアウト・名前変更・削除、リモートブランチからのチェックアウト
- マージ（fast-forward しない・squash を選べる）、リベース、ラベルのドラッグ＆ドロップでマージ／リベース
- フェッチ・プル・プッシュ（upstream の設定、force-with-lease）
- 手元の全ブランチをまとめてプル（プルの ▼ →「すべてのブランチをプル」）。フェッチしてから、先に進めるだけのブランチだけを進める。両方が進んでいる・追跡中のファイルにコミットしていない変更がある・別の worktree で開いているものなどは触らず、理由を「要確認」に出す。まだ追加していない新しいファイルがあるだけなら進め、届くファイルと名前がぶつかるときだけ止まる（手元のファイルは上書きしない）。押すとそのブランチへ飛ぶ
- コンフリクトの解決。コンフリクトごとに「自分」「相手」を左右に並べて、どちらを使うか（両方も可）を選んで保存する。ファイルごと片方の版を使う・解決済みにする・外部エディタで開くこともできる。マージ・リベース・チェリーピック・リバートの続行／飛ばす／中止
- タグ・スタッシュ・チェリーピック・リバート・リセット（soft / mixed / hard）
- 検索（メッセージ・作者・ハッシュ・ブランチ名）
- `.git` と作業ツリーの変更を監視して自動で読み直す
- リポジトリごとのコミット作者の設定、GitHub のプルリクエスト作成ページを開く
- 作者のアイコンを GitHub から取得（設定でオンにしたときだけ）
- 設定画面。変えるとすぐに反映される。狭いウィンドウでは 1 列になり、キーボードだけでも操作できる
- 明るい画面と暗い画面を切り替える（設定の「画面の明るさ」。初めは OS の設定に合わせ、起動中に OS の設定が変われば付いていく）
- ウィンドウを半透明のすりガラスにする（設定の「背景を透かす」。透けるのはタブの列・サイドバーなどの下地だけで、一覧・詳細・差分・ダイアログは透かさない）

すべての git 操作は実行前に確認ダイアログを出し、失敗したときは git のエラー文をそのまま表示します。

## キーボード

| キー | 動作 |
|---|---|
| Ctrl+F | 検索欄へ |
| Enter / Shift+Enter（検索欄） | 次 / 前の一致へ |
| F5 / Ctrl+R | 再読み込み |
| ↑ / ↓ | 前 / 次のコミット |
| Esc | 検索を消す・差分ビューを閉じる |
| Ctrl+O | リポジトリを開く |
| Ctrl+W | タブを閉じる |
| Ctrl+Tab / Ctrl+Shift+Tab | 次 / 前のタブ |
| Ctrl+Shift+PageUp / PageDown | 選択中のタブを左 / 右へ移動 |

Mac では Ctrl+F / R / O / W の代わりに ⌘F / ⌘R / ⌘O / ⌘W を使います。⌘,（設定）・⌘Q（終了）などはメニューバーに出ます。

## 設定

設定は `%APPDATA%\Ferroline\settings.json`（Mac では `~/.config/ferroline/settings.json`）に保存されます（画面右上の歯車からも変えられます）。

```json
{
  "graph": { "rowHeight": 30, "order": "topo", "showRemoteBranches": true },
  "commitList": {
    "dateFormat": "absolute",
    "pageSize": 1000,
    "columns": { "labels": 180, "author": 96, "date": 118, "hash": 76 },
    "shown": { "labels": true, "graph": true, "author": true, "date": true, "hash": false }
  },
  "diff": { "layout": "sideBySide", "panelLayout": "inline" },
  "files": { "view": "list" },
  "avatars": { "enabled": false },
  "appearance": { "translucent": true, "theme": "system" }
}
```

`diff.layout` は差分を一覧の下に出すとき、`diff.panelLayout` は右パネルの下に出すときの並べ方です。`appearance.theme` は `system`（OS に合わせる）/ `light` / `dark` です。書いていない項目は初期値になります。`graph.rowHeight` は設定画面では 26 / 30 / 36（せまい・標準・ゆったり）から選びますが、ファイルにはほかの高さ（20〜60）も書けます。`commitList.pageSize`（一度に読み込むコミット数）はファイルだけで変えられます。ファイルを書き換えたら、アプリを開き直してください。

ファイルに読めない書き方があると、画面で知らせて初期設定で動きます。元のファイルはそのままで、直して開き直せば元の設定に戻ります。直す前に画面で設定を変えたときは、元の内容を `settings.unreadable.json` に残してから保存します。

前回開いていたタブなどは `%APPDATA%\Ferroline\state.json` に保存されます。

### 外部との通信

初期状態では外部に何も送りません。更新の確認や利用状況の送信もしません。

設定で「作者のアイコンを GitHub から取得する」をオンにしたときだけ、作者のアイコンを GitHub から取ってきます。

- 作者のメールが GitHub の noreply アドレス（`12345+name@users.noreply.github.com`）なら、ユーザー ID を `avatars.githubusercontent.com` に送ります。
- それ以外の作者は、リモートが GitHub のリポジトリに限り、リポジトリ名（owner/repo）とコミットのハッシュを `api.github.com` に送ります。トークンは使わないので、非公開のリポジトリでは取れません。回数制限（1 時間に 60 回）に当たったら、その間は問い合わせません。
- 取れた画像は `%APPDATA%\Ferroline\avatars\` に保存し、次からは送りません。取れなかった作者は 7 日間問い合わせ直しません。
- 取れない作者は頭文字の丸のままです。

## 開発

```sh
cargo test                                         # 単体テストと、一時リポジトリを使った git 操作のテスト
cargo run --release --example bench -- <リポジトリ>  # 読み込みとグラフ計算の時間を測る
```

### 画面の確認用フック（デバッグビルドのみ）

環境変数で操作を再現できます。画面を撮って確かめるときに使います。

| 変数 | 内容 |
|---|---|
| `FERROLINE_CONFIG_DIR` | 設定の保存先を変える |
| `FERROLINE_DEBUG_OPEN` | 開くリポジトリ（`;` 区切り）。指定すると前回のタブは開かず、状態も保存しない |
| `FERROLINE_DEBUG_OS_THEME` | OS の明るさの代わりに使う値（`light` / `dark`）。「OS に合わせる」の確認に使う |
| `FERROLINE_DEBUG_SELECT` | 選ぶ行の番号 |
| `FERROLINE_DEBUG_COMPARE` | `FERROLINE_DEBUG_SELECT` の行からこの番号の行までを選び、両端を比べる |
| `FERROLINE_DEBUG_FILE` | 開く変更ファイルの番号（コンフリクト → 未ステージ → ステージ済みの順） |
| `FERROLINE_DEBUG_PICKS` | 解決画面でコンフリクトごとに選ぶもの（`o` 自分 / `t` 相手 / `ot` / `to` 両方 / `-` 未選択、`,` 区切り） |
| `FERROLINE_DEBUG_BUSY` | 処理中の表示に出す操作名（例: `フェッチ`）。表示だけで、操作は実行しない |
| `FERROLINE_DEBUG_SEARCH` | 検索語 |
| `FERROLINE_DEBUG_DIALOG` | 開くダイアログ（`settings` / `branch` / `push` / `discard` / `error` / `history` / `author`） |

## ライセンス

MIT License（[LICENSE](LICENSE)）。使っているライブラリとアイコンのライセンスは [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) を見てください。
