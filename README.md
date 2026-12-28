# CoGit

Rust で Git の内部構造を学ぶための小さな VCS です。ファイルの内容がオブジェクトになり、index を経てコミットに記録される仕組みを実装し、本家 Git と照合します。[ロードマップ #30](https://github.com/smirror/cogit/issues/30) の E4 までを対象に、ステージした変更の記録から、ブランチの切替・復元・パス単位のマージまで試せます。管理先は `.git` ではなく `.cogit` です。実データではなく実験用のディレクトリで使ってください。

## 試す

macOS または Linux で rustup と Git を用意し、リポジトリ直下で実行します。各例は一時ディレクトリで完結し、本家 Git にも管理ディレクトリを明示します。まず A をステージし、B に編集してから `save` してみましょう。`save` は `commit` と同じ操作で、ファイル全体を自動でステージすることはありません。

```sh
cargo build --locked
(
  set -eu
  cogit="$PWD/target/debug/cogit"
  sandbox=$(mktemp -d)
  trap 'rm -rf -- "$sandbox"' EXIT
  cd "$sandbox"
  export GIT_AUTHOR_NAME='CoGit Demo' GIT_AUTHOR_EMAIL='demo@example.com'
  export GIT_COMMITTER_NAME="$GIT_AUTHOR_NAME" GIT_COMMITTER_EMAIL="$GIT_AUTHOR_EMAIL"
  "$cogit" init
  printf 'A\n' > note
  "$cogit" add note
  printf 'B\n' > note
  "$cogit" status                # AM note：追加をステージ済み、さらに変更あり
  "$cogit" diff --cached         # +A
  "$cogit" diff                  # -A と +B
  "$cogit" save -m 'record A'
  "$cogit" st                    #  M note：B は未ステージのまま
  test "$(git --git-dir=.cogit show HEAD:note)" = A
  test "$(cat note)" = B
  "$cogit" add note
  "$cogit" commit -m 'record B'
  "$cogit" branch topic
  "$cogit" switch topic
  printf 'example\n' > extra
  "$cogit" add extra
  "$cogit" save -m 'add extra'
  "$cogit" switch main
  "$cogit" merge topic           # Fast-forward
  "$cogit" log --oneline         # add extra → record B → record A
  rm note                        # 実験用の追跡ファイルを消して復元を試す
  "$cogit" restore note
  test "$(cat note)" = B
  remaining=$("$cogit" status)
  test -z "$remaining"
  git --git-dir=.cogit --work-tree=. fsck --full --strict
)
```

`status` の左列は HEAD と index、右列は index と作業ファイルの違いです。`A` は追加、`M` は変更、`D` は削除、`??` は未追跡、出力なしは差分なしです。`diff --name-status` でパスの一覧を表示できます。バイナリは本文を表示しません。

### 操作の境界

- `add <path...>` は指定したファイル・ディレクトリの変更と削除をステージします。`add -A` はリポジトリ全体が対象です。`ls-files --stage` で index の中身を、`write-tree` でステージした Tree の ID を確認できます。`rm <path...>` は変更のない追跡ファイルだけを削除し、削除をステージします。
- `commit -m <message>`（`save`）は現在の index から作成します。名前・メールの未設定、空メッセージ、ステージ差分なしはエラーです。`cogit commit --help` で必要な環境変数を確認できます。`commit` 自体は作業ファイルを書き換えません。
- `branch` は一覧表示、`branch <name>` は現在位置に作成するだけです。`switch <name>` と `merge <name>` は、ステージ済み・未ステージの変更や未追跡ファイルの上書きがあれば拒否します。`merge` は早送りか、共通祖先から別々のパスを変更した場合の2親Commitに限ります。
- `restore <path>` は **index から** 消えた追跡ファイルを戻します。編集済みならまず `diff` で確認し、別途バックアップします。破棄してよいときだけ `hash <path>` で調べた現在の ID を `restore --expect <id> <path>` に渡します。未追跡ファイルは削除しません。
- 中断したら新たな書込みを止め、[復旧手順と学習資料](docs/e3-e4.md) を確認してください。全ファイルが一度に切り替わるわけではありません。

## オブジェクトを一つずつ作る

次の例では、ステージ操作の下で使う Blob・Tree・Commit と参照更新を分けて実行します。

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
  native() { git --git-dir="$sandbox/.cogit" --work-tree="$sandbox" "$@"; }
  native symbolic-ref HEAD  # refs/heads/main
  printf 'hello\n' > hello.txt
  oid=$("$cogit" hash-object -w hello.txt)
  "$cogit" cat-file -t "$oid"  # blob
  "$cogit" cat-file -s "$oid"  # 6
  "$cogit" cat-file -p "$oid"  # hello

  tree=$(printf '100644 blob %s\thello.txt\n' "$oid" | "$cogit" mktree)
  "$cogit" ls-tree "$tree"  # 100644 blob <oid>  hello.txt
  export GIT_AUTHOR_NAME='CoGit Demo' GIT_AUTHOR_EMAIL='demo@example.com'
  export GIT_COMMITTER_NAME="$GIT_AUTHOR_NAME" GIT_COMMITTER_EMAIL="$GIT_AUTHOR_EMAIL"
  export GIT_AUTHOR_DATE='@1700000000 +0530' GIT_COMMITTER_DATE='@1700000060 -0330'
  first=$("$cogit" commit-tree "$tree" -m 'first')
  test "$first" = "$(native commit-tree "$tree" -m 'first')"
  "$cogit" update-ref HEAD "$first" 0000000000000000000000000000000000000000
  second=$("$cogit" commit-tree "$tree" -p "$first" -m 'same files, new commit')
  "$cogit" update-ref HEAD "$second" "$first"
  test "$("$cogit" rev-parse main)" = "$(native rev-parse HEAD)"
  "$cogit" log --oneline  # second の ID と件名、続いて first
  native log --format='%H %s' HEAD
)
```

`commit-tree` は指定した Tree から Commit を作るだけで、ブランチは動きません。上の例では同じ Tree を使い、親とメッセージだけを変えています。`update-ref HEAD` が成功して初めて `main` が新しい Commit を指します。作業ファイルの追加・削除や復元は行いません。

## コマンドと保存形式

- `init` は現在のディレクトリに `.cogit` を作ります。`HEAD` は `refs/heads/main` を指しますが、最初のコミットまではブランチの実体はありません。`config` にリポジトリ設定、`info/exclude` にローカルの除外パターンを置きます。再実行では不足した項目だけを作り、既存のファイルは上書きしません。
- `Repository::discover` は指定したディレクトリから親へ `.cogit` を探します。見つからない場合や内側のリポジトリが不完全な場合はエラーです。`.git` は管理先に使いません。既存の `.cogit/config` は探索時と `init` による修復前に確認します。対応するのは Git の形式 0（指定なしを含む、SHA-1）です。SHA-256、`extensions`、設定の外部読み込みや継続行など、形式を安全に判定できない設定は拒否します。
- `hash-object <file>`（短い別名: `hash`）は同じ処理でバイナリをそのまま読み、`blob <バイト数>\0`（`\0` は NUL 1 バイト）と内容から SHA-1 ObjectId を計算します。既定では初期化不要で、object を保存しません。`hash-object -w <file>` は `.cogit` のある repository を探索して zlib 圧縮した loose object を保存します。同じ ID の破損 object を上書きしません。in-memory object store の上限は 128 MiB で、それを超える Blob は保存・読出し時に拒否します。
- `cat-file`（短い別名: `cat`）の `-t <oid>` は object type、`-s` は非圧縮サイズ、`-p` は Blob と Commit の内容を改行の追加や UTF-8 変換なしで出力します。Tree の `-p` は `ls-tree` と同じ一覧です。`-s` は一覧の文字数ではなくオブジェクト本体のバイト数です。
- `mktree` は標準入力の `mode type oid<TAB>name` を読み、参照先の型を確認して Git 順で保存します。`ls-tree`（`ls`）は Tree または Commit の直下を表示します。特殊文字や非 UTF-8 名を往復させるには `ls-tree -z <oid> | ... mktree -z` のように両方で `-z` を指定します。通常表示の引用符付きファイル名は `mktree` の入力には使えません。
- `commit-tree <tree-oid> [-p <parent-oid>]... [-m <message>]...` は親を指定順に記録します。`-m` なしでは標準入力を末尾改行も含めて記録します。新規作成時のメッセージと氏名・メールは UTF-8 に限り、不正なバイト列や Unicode 非文字は変換せず拒否します。既存 Commit のメッセージは非 UTF-8 でも `cat-file -p` で元のバイト列を読み出せます。作者・コミッターの名前とメールは上の4つの環境変数が必須です。新規作成時は本家 Git と同様に名前・メールの両端の空白や引用符、コンマなどを除きます。改行や山括弧を含む値、処理後に空になる値は拒否します。既存 Commit のヘッダーは読み出し時に書き換えません。日時は `@秒 ±HHMM` または RFC 3339 を使え、省略時は現在時刻を UTC で記録します。保存精度は秒単位で、秒数 60（うるう秒）は拒否します。`commit-tree` 自体は複数親を記録するだけで、変更の統合は `merge` が行います。
- `rev-parse`（`rev`）、`cat-file`、`ls-tree`、`log` は完全な40桁の ID、`HEAD`、ローカルブランチ名、`refs/` から始まる参照を受け付けます。省略 ID や `HEAD~1` などの式は未対応です。
- `update-ref <HEAD または refs/...> <新ID> <旧ID>` は旧 ID が一致した場合だけ更新します。新規作成時だけ旧 ID にゼロ40桁を使います。symbolic HEAD は参照先を、detached HEAD は HEAD 自体を更新します。競合時は `rev-parse` と `log` で先に更新された内容を確認してください。
- `log [起点]`（`history`）は既定で `HEAD` から親を記録順に幅優先でたどります。共通祖先は一度だけ表示し、日時順や本家 Git の既定順とは限りません。`--oneline` は完全な ID とメッセージの先頭行だけを表示します。親の欠損や破損を履歴の終端とは扱いません。
- `help`、`-h`、`--help` で使い方を表示します。helpには現時点で実装済みのコマンドだけを表示し、今後の予定はロードマップ #30 に記載します。引数不足、未実装・未知のコマンド、入出力の失敗は標準エラーに出力し、非 0 で終了します。

## 互換性の範囲

| 項目 | 現在（E4） | 対象外 |
|---|---|---|
| OS・ファイル名 | macOS / Linux。作業パスは各要素255バイト以内、最大128要素。macOS の作業パスは UTF-8、Linux では非 UTF-8 名も扱う | Windows は対象外 |
| ファイル内容 | 任意のバイト列を扱う Blob | filters・LFS は対象外 |
| 実行権限・symlink | Tree に `100644`、`100755`、ディレクトリ `40000` を記録。Blob の ID は権限に依存しない | symlink・submodule・予約名 `.git`／`.cogit` は拒否 |
| オブジェクト | SHA-1、Blob・Tree・Commit、zlib loose object。各本体の上限は 128 MiB | SHA-256・pack・GC は対象外 |
| 履歴 | loose refs、symbolic／unborn／detached HEAD、複数親、分単位の時差、複数行メッセージ | packed refs・reflog・署名などの追加ヘッダー・非 UTF-8 のヘッダー・NUL 入りメッセージは未対応 |
| index・作業ツリー | index v2 stage 0、通常ファイル、保護付き切替・復元 | 未解決の stage、特殊フラグ、必須拡張、ネットワーク転送 |
| merge | fast-forward、単一の共通基点から独立したパスを統合 | 行単位・rename検出、複数の最良共通祖先、rebase |

### 壊れたデータと競合をどう扱うか

`src/object/store.rs` は圧縮ストリームの終端と余剰データ、展開した生バイトの ID、型とサイズを確認します。`src/object/tree.rs` は名前の直後に NUL と20バイトの ID を置き、ディレクトリ名の末尾に `/` があるものとして比較します。`src/object/commit.rs` は最初の空行でヘッダーとメッセージを分離し、未対応ヘッダーを黙って消さずに拒否します。

`src/refs.rs` は参照名の逸脱・循環・ファイルシステムの symlink を拒否します。更新時は参照経路をロックして旧 ID と経路を再確認し、完成したロックファイルを rename で公開します。loose ref や object が見つからず packed-refs や pack が存在するときは、未対応形式として報告します。

## 開発・検証

Rust 1.101.0 と必要なコンポーネントを `rust-toolchain.toml`、依存関係を `Cargo.lock` で固定しています。CI と同じ検査は次のとおりです。README の例を自動実行するには Python 3 も必要です。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
python3 scripts/check_readme.py
```

E3・E4の実測結果とテストの対応は [docs/e3-e4.md](docs/e3-e4.md) に記載しています。ライセンスは [Apache-2.0](LICENSE) です。

`tests/common/mod.rs` はテストごとに作業ツリーと HOME を分離し、Git の外部設定を引き継がず、作者・コミッターと日時を固定します。`tests/cli.rs` と `tests/object_store.rs` では Blob と破損データ保護を、`tests/tree.rs` と `tests/commit.rs` では独立した保存先で本家 Git と OID・内容を照合します。`tests/refs.rs` と `tests/history.rs` は競合更新・複数親の履歴・未対応形式の扱いを検査します。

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
