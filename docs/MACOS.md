# Mac 向けの確認

2026-12-22 に Mac（macOS 27.0.1、Apple シリコン）でビルド・テスト・起動と、主な操作を確かめた。3 章で印の付いていない項目は、まだ全部は確かめていない。`.app` は `scripts/build-app.sh` で作れる（仮の署名だけ）。Developer ID の署名・公証・`.dmg` はまだ無い。

## 1. Mac でだけ変えていること

| 項目 | Mac | Windows（変えていない） | 場所 |
|---|---|---|---|
| 書体 | システムの書体・Hiragino Sans・Menlo | Segoe UI・Yu Gothic UI・Consolas | `src/ui/platform.rs` |
| 差し色・角丸 | `#0062D1` / `#5AA9FF`、カード 10・部品 6・行 7 | `#005FB8` / `#6CB4F2`、8・4・4 | 同上 |
| サイドバーの選択 | 角丸の面だけ | 面と、左の短い縦線 | `src/ui/sidebar.rs` |
| ショートカット | ⌘F ⌘R ⌘O ⌘W ⌘B ⌘, ⌘Q ⌘H ⌥⌘H ⌘M ⌃⌘F | Ctrl+F / R / O / W / B | `src/ui/app.rs`、`src/ui/menu_bar.rs` |
| メニューバー | あり | なし | `src/ui/menu_bar.rs` |
| 文言 | 「Finder で開く」、`~/.config/ferroline` | 「エクスプローラーで開く」、`%APPDATA%\Ferroline` | `src/text.rs` |
| アプリの形 | `Ferroline.app`。日本語のアプリだと OS に伝え、フォルダ選択のボタンなどを日本語にする | exe とインストーラー | `assets/Info.plist`、`scripts/build-app.sh` |
| git を探す場所 | PATH に無ければ `/opt/homebrew/bin`・`/usr/local/bin`・`/opt/local/bin` を先頭に足す | PATH のまま | `src/git/mod.rs` |

## 2. 実機が無いと決められないこと

- **すりガラスの濃さ**: 下地を 9 割の濃さで塗っている。後ろのぼかしは macOS が作るので、ちょうどよい濃さは実際の画面を見ないと決められない。いまは Windows と同じ値
- **信号機ボタンの位置**: タブ（高さ 42 の列の下側 34）の真ん中に来る値（左上から 14, 18）。ボタンの大きさは macOS の版で変わるので、計算だけでは合っていると言えない。右に空ける幅（84）も同じ
- **書体の見え方**: 行の高さに収まるか、丸の中の頭文字が真ん中に来るか、差分の桁がそろうか

## 3. 実機で確かめるチェックリスト

準備: Xcode（`xcodebuild -downloadComponent MetalToolchain` が要ることがある）、Rust、git。普段の設定を汚さないよう `FERROLINE_CONFIG_DIR` に一時フォルダを指定し、架空のリポジトリを開く。

ビルドと起動

- [x] `cargo build --locked` と `cargo test --locked` が通る
- [x] ターミナルから起動し、一覧・グラフ・詳細・差分が出る
- [x] `scripts/build-app.sh` で作った `.app` が起動し、フォルダを選ぶ画面のボタンが日本語になる（実行ファイルを直接起動したときは英語のまま）
- [ ] Finder から `.app` を開いても git が見つかる（Homebrew の git だけがある場合と、Apple の開発ツールの git だけがある場合）
- [ ] フック・git-lfs・認証の補助ツール・ssh の鍵を使うプッシュが、Finder から開いても動く

見た目（明るい画面・暗い画面の両方）

- [ ] 画面の文字がシステムの書体、和文がヒラギノになっている
- [ ] 差分・ハッシュが等幅で、行番号と桁がそろう。和文が混ざる行も崩れない
- [ ] 丸の中の頭文字が真ん中にあり、行の文字が上下で切れない
- [x] 信号機ボタンがタブの文字と同じ高さにあり、最初のタブと重ならない。フルスクリーンでは左の空きが消える
- [ ] すりガラスをオンにして、明るい壁紙と暗い壁紙の上でサイドバーの文字が読める
- [x] 検索欄の「⌘F」が、文字を入れたときの消すボタンと重ならない
- [ ] 「OS に合わせる」で、起動中にシステム設定の外観を変えると付いてくる

操作

- [ ] ⌘F ⌘R ⌘O ⌘W ⌘B ⌘, ⌘Q ⌘H ⌥⌘H ⌘M ⌃⌘F、⌃Tab、⌃⇧Tab が動く
- [ ] 検索欄を開き、履歴の帯・「⌘F」・消すボタンが重ならない。日本語の変換中の return と esc で、移動したり閉じたりしない
- [ ] 検索欄とコミットメッセージで ⌘C ⌘V ⌘X ⌘A ⌘Z ⇧⌘Z が、キーでもメニューでも動く
- [ ] 日本語入力の変換中に Enter・Esc・矢印を押しても、アプリの操作にならない
- [ ] メニューバーに Ferroline・ファイル・編集・表示・リポジトリ・ウインドウが並び、⌘ のキーが出る。ダイアログを開いている間は、リポジトリの操作が押せない
- [ ] 「Ferroline について」が開き、OK で閉じる
- [ ] ⌘＋クリックで複数選択、⌃＋クリックと 2 本指のクリックで右クリックメニュー
- [ ] タブ列の空きをつかむとウィンドウが動き、ダブルクリックでシステムの設定どおりになる
- [ ] 「Finder で開く」でフォルダが開く
- [ ] 設定が `~/.config/ferroline/settings.json` に保存される（`FERROLINE_CONFIG_DIR` を付けないとき）
- [ ] ウィンドウを閉じるとアプリも終わる（Mac の慣習と違ってよいかも決める）

## 4. Windows の PC でできる型の確認

`cargo check --target aarch64-apple-darwin` は、次の用意をすれば通る。**確かめられるのは Rust の型だけ**で、C のコード・Metal のシェーダー・リンク・動作は確かめられない。

1. `rustup target add aarch64-apple-darwin`（Rust の標準ライブラリだけ。Apple の SDK は入れない）
2. `ring` などが C コンパイラーを呼ぶので、出力先に空のファイルを作るだけの代役を `CC_aarch64_apple_darwin`・`CXX_aarch64_apple_darwin`・`AR_aarch64_apple_darwin`・`RANLIB_aarch64_apple_darwin` に指定し、`SDKROOT` に適当なフォルダを指定する
3. 1 回実行すると `stitched_shaders.metal` が無いと止まる。`target/aarch64-apple-darwin/debug/build/gpui-pre-apple/*/out/` に同じ名前の空のファイルを置いて、もう一度実行する

空の代役を使った出力が残るので、本物の Mac 向けビルドに同じ `target` を使わない。

## 5. GitHub Actions で確かめる設定案（まだ追加していない）

Mac でのコンパイル・リンク・テストを確かめるには、macOS ランナーを使うのが確実。使うときは次を `.github/workflows/macos.yml` として足す。自動では動かさず、手で実行する形にしてある（一度 `main` に入ると、Actions の画面に実行ボタンが出る）。この設定案そのものも、まだ動かしていない。

```yaml
name: macOS
on: workflow_dispatch
permissions:
  contents: read
jobs:
  check:
    runs-on: macos-latest # Apple シリコン
    timeout-minutes: 45
    steps:
      - uses: actions/checkout@v4
      - run: rustup toolchain install stable --profile minimal --component clippy
      # Metal のコンパイラーは Xcode とは別に入れることがある
      - run: xcrun metal --version || xcodebuild -downloadComponent MetalToolchain
      - run: cargo clippy --locked --all-targets -- -D warnings
      - run: cargo test --locked
      - run: cargo build --locked
```

費用: GitHub の説明では、公開リポジトリで標準のランナーを使う分は無料（`macos-latest` は標準のランナー）。このリポジトリは公開なので、いまの形なら掛からない。非公開にすると無料枠を使い、macOS は Linux より単価が高い。名前に `large`・`xlarge` が付く大型のランナーは、公開リポジトリでも有料（2026-12-22 に [GitHub の説明](https://docs.github.com/ja/billing/concepts/product-billing/github-actions) で確認）。

ランナーで分かるのはビルドとテストまでで、3 章の見た目と操作は実機で見る必要がある。
