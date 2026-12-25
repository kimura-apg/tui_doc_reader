# tdr (tui_doc_reader)

Markdown / AsciiDoc を端末で綺麗に読むための TUI ビューアです。Rust 製。

- Markdown (`.md` `.markdown`) と AsciiDoc (`.adoc` `.asciidoc` `.asc`) を描画
- コードブロックはシンタックスハイライト（syntect）
- Mermaid の `flowchart` / `graph` と `sequenceDiagram` を ASCII アートで描画
- リンク先へ遷移（外部 URL はブラウザ、別の md/adoc はそのファイルを表示、`#見出し` はジャンプ）
- nvim 風の操作（hjkl、`v` / `V` / `y`、`Ctrl+o` / `Tab` で戻る・進む）
- ディレクトリを指定すると、左ペインにファイルツリーを表示（エクスプローラー風）
- マウス操作に対応

## インストール

[Rust](https://rustup.rs/) 1.89 以降が必要です。

```sh
cargo install --git https://github.com/kimura-apg/tui_doc_reader --locked
```

`~/.cargo/bin/tdr` が作られます。`command not found` になる場合は、`~/.cargo/bin` を `PATH` に追加してください。

開発する場合は、clone してからインストールします。

```sh
git clone https://github.com/kimura-apg/tui_doc_reader ~/Development/tui_doc_reader
cargo install --path ~/Development/tui_doc_reader --locked
```

アンインストールは `cargo uninstall tui_doc_reader` です。

## 使い方

```sh
tdr README.md         # ファイルを開く（`e` で、そのファイルのあるディレクトリのツリーを表示）
tdr docs/             # ディレクトリを開く（左にツリー、右に文書。起動時からツリー表示）
tdr samples/index.md  # 動作確認用のサンプル
```

画面左端に行番号が出ます。選択中の行は行番号欄だけを薄くハイライトし、本文は強調しません。

## アップデート

```sh
tdr update
```

`~/Development/tui_doc_reader`（環境変数 `TDR_DIR` で変更可）に clone があれば、`git pull --ff-only` の後に `cargo install --path` で入れ直します。clone がなければ `cargo install --git` で最新版を入れます。`git` と `cargo` が必要です。clone に未コミットの変更があって pull できない場合は、先に退避してください。

## キーバインド

### 文書ペイン

| キー | 動作 |
|---|---|
| `j` / `k` / `↓` / `↑` | 行を下 / 上へ移動 |
| `h` / `l` / `←` / `→` | 行内に 2 つ以上リンクがあれば前 / 次のリンクを選択。それ以外は 1 文字ずつ列移動 |
| `0` / `$` | 行頭 / 行末へ |
| `n` / `N` | 次 / 前のリンクがある行へ |
| `Space` | 列カーソル位置（なければ行内の先頭）のリンクへ、選択肢なしで遷移。リンクがない行ではページ送り |
| `Enter` | その行でできる操作をリスト表示（開く / リンクをコピー / 行をコピー） |
| `g` / `G` | 先頭 / 末尾へ |
| `Ctrl+d` / `Ctrl+u` | 半ページ下 / 上 |
| `PageDown` / `PageUp` | ページ送り |
| `Ctrl+o` | 前に戻る |
| `Tab` (`Ctrl+i`) | 進む |
| `v` | 文字単位の範囲選択を開始 / 解除 |
| `V` | 行単位の範囲選択を開始 / 解除 |
| `y` | 範囲選択をヤンク（クリップボードへコピー）。選択中のみ |
| `Esc` | 範囲選択を解除 |
| `q` / `Ctrl+c` | 終了 |

`Ctrl+i` は多くの端末で `Tab` と同じ入力になるため、進むは `Tab` で動作します。

### ペイン（ディレクトリ指定時）

| キー | 動作 |
|---|---|
| `H` (`Shift+h`) | 左のツリーペインへ移動 |
| `L` (`Shift+l`) | 右の文書ペインへ移動 |
| `e` | 左ペインの表示 / 非表示を切り替え |
| `w` | 画面内に収める表示 / 横スクロール表示を切り替え |
| `?` | ヘルプを表示 |

### ツリーペイン

| キー | 動作 |
|---|---|
| `j` / `k` | 上下に移動 |
| `Enter` | フォルダは開閉、ファイルは開く |
| `l` / `→` | フォルダは展開、ファイルは開く |
| `h` / `←` | フォルダは折りたたみ、閉じていれば親へ |
| `g` / `G` | 先頭 / 末尾へ |
| `Ctrl+o` / `Tab` | 戻る / 進む |

### 操作リスト（`Enter` で表示）

| キー | 動作 |
|---|---|
| `j` / `k` | 選択を移動 |
| `Enter` | 実行 |
| `Esc` / `q` | 閉じる |

### マウス

| 操作 | 動作 |
|---|---|
| 文書の行をクリック | その行を選択 |
| リンクをクリック | 選択肢なしで遷移 |
| ツリーの行をクリック | ファイルは開き、フォルダは開閉 |
| 操作リストの項目をクリック | 実行（リスト外のクリックで閉じる） |
| ホイール | カーソルが乗っているペインをスクロール |

## 表示モードと設定

- 画面内に収める（既定）: 段落、表、コードを画面幅で折り返します。Mermaid の図は折り返さず、はみ出す分は切れます。
- 横スクロール（`w`）: 表、コード、図を本来の幅で表示します。`h` / `l` か横ホイールで移動し、`0` / `$` で左端 / 右端へ移ります。段落は画面幅で折り返します。

設定ファイルは `~/.config/tdr/config.toml`（`XDG_CONFIG_HOME` があれば `$XDG_CONFIG_HOME/tdr/config.toml`）です。

```toml
wrap = true   # false で横スクロール表示から開始
tree = false  # true でファイルを開くときもツリーを表示
```

## 対応記法

### Markdown

見出し、段落、強調、取り消し線、インラインコード、リンク、画像（`▣ alt` として表示）、箇条書き / 番号付き / タスクリスト、引用、表、水平線、フェンスコード。

### AsciiDoc

見出し（`=`）、段落、`*太字*` `_斜体_` `` `code` `` `#ハイライト#`、上付き `^x^` / 下付き `~x~`、`link:` / `xref:` / `mailto:` / `<<id,text>>` / 裸の URL、`kbd:` / `btn:` / `menu:`、脚注、`image:` / `image::`、`[#id]` / `[[id]]` アンカー。

- ブロック: `----` のソースブロック（`[source,lang]`）、`....`、引用（`____` / `[quote]` / `>`）、`[verse]`、`====` / `****` / `--`、注記（`NOTE:` / `[NOTE]`）、インデントした整形済み段落
- リスト: 箇条書き、番号付き、定義リスト（`用語::`）、`+` による継続、コールアウト
- 表: セル指定子（横・縦結合、配置、`s` `e` `m` `h` `a` `l`、`3*`）、`cols`、`header` / `footer`、入れ子、CSV / TSV / DSV
- 文書: 属性の定義と `{name}` 置換、`ifdef` / `ifndef`、`include::`（相対パス、`leveloffset`）、`:toc:`、`:sectnums:`

### Mermaid

` ```mermaid ` のフェンス（AsciiDoc は `[mermaid]` + `----`）。

- `graph` / `flowchart`: 常に上から下へ描画（`LR` 指定も縦）。隣り合う階層の辺は線で描画し、階層をまたぐ辺と循環する辺は図の下に一覧で表示
- `sequenceDiagram`: participant、同期 / 非同期 / 破線メッセージ、自己メッセージ
- それ以外の図種はソースをそのままコードブロックとして表示

## 制約

- 表は画面幅に合わせてセルを折り返します。列が多く 1 列が 2 桁を下回る場合は右側が切れます
- ヤンクしたテキストには、箇条書きの `• ` や引用の `▎ `、コードブロックの余白など、表示用の接頭辞が含まれます
- マウスのドラッグによる範囲選択は未対応
- AsciiDoc は自前パーサです。`ifeval` は常に真として扱い、`include::` の `lines` / `tags` は未対応です
- クリップボードは `pbcopy` / `wl-copy` / `xclip` のいずれかが必要です

## 開発

```sh
cargo build
cargo test
```

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のいずれかを選んで利用できます。
