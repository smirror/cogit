# CoGit

Rust で Git の内部構造を学ぶための小さな VCS です。ファイルの内容がオブジェクトになり、index を経てコミットに記録される仕組みを実装し、本家 Git と照合します。[ロードマップ #30](https://github.com/smirror/cogit/issues/30) のうち、現在は初期化とテキストのハッシュ計算に対応しています。

## 試す

rustup と Git を用意し、リポジトリ直下で実行します。実験用の作業ツリーは一時ディレクトリに作り、本家 Git にも管理ディレクトリを明示します。

```sh
cargo build --locked
(
  set -eu
  cogit="$PWD/target/debug/cogit"
  sandbox=$(mktemp -d)
  trap 'rm -rf -- "$sandbox"' EXIT
  cd "$sandbox"
  "$cogit" --help
  "$cogit" init
  git --git-dir="$sandbox/.cogit" --work-tree="$sandbox" symbolic-ref HEAD  # refs/heads/main
  printf 'hello\n' > hello.txt
  "$cogit" hash-object hello.txt  # ce013625030ba8dba906f756967f9e9ca394464a
)
```

- `init` は現在のディレクトリに `.cogit` を作ります。`HEAD` は `refs/heads/main` を指しますが、最初のコミットまではブランチの実体はありません。`config` にリポジトリ設定、`info/exclude` にローカルの除外パターンを置きます。再実行では不足した項目だけを作り、既存のファイルは上書きしません。
- `Repository::discover` は指定したディレクトリから親へ `.cogit` を探します。見つからない場合や内側のリポジトリが不完全な場合はエラーです。`.git` は管理先に使いません。
- `hash-object <file>` は初期化不要です。`blob <バイト数>\0`（`\0` は NUL 1 バイト）に内容を続けて SHA-1 を計算し、オブジェクト ID を表示します。保存はしません。
- `help`、`-h`、`--help` で使い方を表示します。helpには現時点で実装済みのコマンドだけを表示し、今後の予定はロードマップ #30 に記載します。引数不足、未実装・未知のコマンド、入出力の失敗は標準エラーに出力し、非 0 で終了します。

## 互換性の範囲

| 項目 | 現在（E0） | 学習版の予定・対象外 |
|---|---|---|
| OS・ファイル名 | macOS / Linux。パスは OS の表現のまま扱い、Linux では非 UTF-8 名もテスト対象 | Windows は対象外 |
| ファイル内容 | UTF-8 の通常ファイル。無効な UTF-8 はエラー | E1 でバイナリに対応。filters・LFS は対象外 |
| 実行権限・symlink | `core.filemode = true`。ハッシュには権限を含めない。入力ファイル自体や初期化する管理項目が symlink なら拒否 | 実行ビットの記録は E2 以降。symlink・submodule の記録は対象外 |
| オブジェクト | SHA-1、`objects/` の作成 | E1 で loose object の保存・読出し。SHA-256・pack は対象外 |
| 履歴 | `HEAD`、`refs/heads/`、`refs/tags/` の初期化 | E2 で Tree・Commit・loose refs。packed refs・署名は対象外 |
| index・作業ツリー | 未実装 | E3 で index v2 の基本部分、E4 で切替・復元。ネットワーク転送は対象外 |

`src/object/object.rs` と `src/object/commit.rs` はビルド対象外の草稿です。前者は未定義の型を含むため E1 で `ObjectId` とオブジェクト形式に置き換えます。後者はハッシュ計算器と ID の区別、分単位の時差、複数行メッセージの処理が未解決のため E2 で置き換えます。

## 開発・検証

Rust 1.95.0 と必要なコンポーネントを `rust-toolchain.toml`、依存関係を `Cargo.lock` で固定しています。CI と同じ検査は次のとおりです。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
```

`tests/common/mod.rs` はテストごとに作業ツリーと HOME を分離し、Git の外部設定を引き継がず、作者・コミッターと日時を固定します。`tests/cli.rs` では実際の CLI で初期化し、本家 Git で `HEAD` と `config` を読み取ります。

## 参考資料

### 仕様
- [Gitの内側 - Gitオブジェクト](https://git-scm.com/book/ja/v2/Git%E3%81%AE%E5%86%85%E5%81%B4-Git%E3%82%AA%E3%83%96%E3%82%B8%E3%82%A7%E3%82%AF%E3%83%88)
- [実践 Git - 低レベルに知る Git](https://www.slideshare.net/youhei/git-12695573)
- [【翻訳】Gitをボトムアップから理解する](https://keijinsonyaban.blogspot.com/2011/05/git.html)

### 実装に関する話
-  [【mixi】ハンズオン: 内部構造を学びGitを自作できるようになろう！ ](https://youtu.be/-4rcs6SgT0o)
   - [shumon84/git-log](https://github.com/shumon84/git-log/)
- [Gitのつくりかた YAPC::Asia 2015 @DQNEO](https://www.slideshare.net/DQNEO/git-yapcasia-2015-dqneo)
- [Gitが連想配列記憶装置であることを低レイヤーな操作を通して体感しよう！](https://qiita.com/DQNEO/items/0233a680b0f9471db9ee)
- [Rustで自作Git作った話](https://zenn.dev/garebare/articles/8bd5d66003dd6e)
- [Write yourself a Git!](https://wyag.thb.lt/#orgf45a226)
