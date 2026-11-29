# seiran

![青藍](images/seiran.jpg "青藍")

**Seiran** は、TeX スタイルのテキストファイルから高品質な PDF を生成する Rust ベースのコマンドラインツールです。

## 特徴

- TeX ライクなコマンド構文（`\part`, `\chapter`, `\section`, 付録の `\appendix` など）によるドキュメント構造化
- 19 種類のフォント種別に対応（Serif / Sans-serif / Monospace × Regular / Bold / Italic / Bold Italic + Math + 日本語フォント）
- バリアブルフォント対応（軸の指定によるウェイト・幅の調整）
- OpenType フィーチャー（カーニング、リガチャなど）のサポート
- フォントサブセット化による PDF サイズの最小化
- TOML 設定ファイルによる柔軟なカスタマイズ（メイン設定 / スタイル設定 / 参照定義）
- CSL ベースの参照定義ファイルによる文献管理
- 詳細なエラー診断メッセージ

## 必要環境

- Rust（Edition 2024 対応ツールチェーン）
- macOS / Linux（CI は Linux で実行）

## インストール

```sh
git clone https://github.com/Kumasan00/seiran.git
cd seiran
cargo build --release
```

生成される実行ファイルは `target/release/seiran` です。`config/` と `fonts/` は Git 管理外のため、
clone した直後は既定の `config/config.toml` がありません。

まず動作を確認するには、リポジトリのルートでテスト用のフォント・CSL を取得し、付属の設定で実行します
（取得には Bash と curl、SHA-256 の確認には `sha256sum` または `shasum` を使います）。

```sh
tools/fetch-test-assets.sh
cargo run -- build -c crates/seiran-compiler/tests/config/config.toml
```

`target/test_document.pdf` に引用・画像を含む文書が生成されます。この設定はテスト用の用紙寸法です。
自分の文書では、[付属の設定](crates/seiran-compiler/tests/config/config.toml)を参考に、入力・用紙寸法・
フォント・保存先を設定してください。

## 使い方

### PDF の生成

```sh
cargo run -- build [-c <config_path>] [-v|-vv|-vvv] [-q] [--log-file <path>]
```

設定ファイル（既定 `./config/config.toml`）の `sources` 配列に列挙されたテキストファイルを順次パース・結合して PDF を生成します。`sources = ["chapter1.sei", "chapter2.sei"]` のように複数ファイルを指定できます。

`-c` / `--config-path` と、設定・ソース内の相対パスは、すべて **コマンドを実行したカレントディレクトリ基準**です。
設定ファイルを置いたディレクトリ基準にはなりません。これは `sources`・フォント・style・文献・CSL・画像・
`output_dir` に共通です。たとえばルートから `-c config/config.toml` を指定した場合、
`sources = ["chapter1.sei"]` はルートの `chapter1.sei` を指します。

PDF の保存先（`output_dir` と `name`）が、ビルドで読み込むファイル（原稿・設定・画像・フォントなど）と同じファイルを指す場合は、読み込んだファイルを残したままエラーで終了します。

### ソースの例

入力は UTF-8 の `.sei` ファイルです。たとえば `chapter1.sei` に次のように書きます。

```text
// 行末までコメント
\section{はじめに}
本文に \bold{強調} や $x^{2} + y^{2}$ を書けます。

空行で次の段落になります。
```

コマンドの必須引数と数式の上付き・下付きには `{...}` を使います。
付録は本文の章の後ろに `\appendix{題目}` で書き、中の区分は `\section` 以下をそのまま使います。付録は A, B, … と数え、
配下の節・図・表・式は A.1・Figure A.1・(A.1) のように付録番号を先頭に持ちます（`\chapter` を使わない文書でも同じ）。
最初の `\appendix` より後ろに `\chapter` / `\part` は置けません。
「本当？　次の文」のように書いた全角空白（U+3000）は 1 字分のアキになり、行頭・行末では消えます（`[text].punctuation_spacing = false` のときは字として組みます）。
機能別の例は [tests/text/](tests/text/)、構文の原則は [言語設計](docs/language-design.md)を参照してください。

### 画像

`figure` 環境の `\image{パス}` で図を置きます。形式は拡張子で決まり、PNG（`.png`）・JPEG（`.jpg` / `.jpeg`）・
SVG（`.svg`）・PDF（`.pdf`）に対応します。PDF は 1 ページをラスタ化せずベクタのまま埋め込みます。

```text
\begin{figure}[label=fig:plot]
\image[width=80mm, page=2]{figures/plots.pdf}
\caption{2 ページ目の図}
\end{figure}
```

- `width` / `height` は描画寸法。片方だけなら縦横比から補い、両方省略なら利用幅いっぱい（副図では枠の幅いっぱい）にします
- `page=N` は PDF 専用（1 始まり）。2 ページ以上の PDF では必須で、1 ページの PDF では省略できます
- `dpi` / `downsample` はラスタ（PNG / JPEG）専用で、config.toml の `[image]` を 1 枚だけ上書きします
- 形式に効かないオプションはエラーになります。PDF の注釈（リンク・フォーム等）は取り込まず warning を出します
- パスワードが必要な PDF・未対応の方式で暗号化された PDF・PDF 2.0 の PDF は取り込めません（暗号化を外す / PDF 1.7 以下で書き出し直してください）
- SVG の文字（`<text>`）は config.toml のフォントだけで組み、選択できる文字として埋め込みます。OS にインストールされたフォントは使いません
  - `font-family` は左から順に照合し、最初に一致したものを使います。照合先はフォントファイルのファミリ名（ASCII の大文字小文字は区別しない）か、`serif` / `sans-serif` / `monospace`（それぞれ `serif` / `sans_serif` / `monospace` の先頭候補）です。省略時は `serif` と同じです
  - 太さ・斜体は SVG の `font-weight` / `font-style` で同じファミリの中から選びます。可変フォントでは 400 以外の `font-weight` が `wght` 軸に効きます。標準（400・省略時）はフォントの既定の太さで組むので、既定が 400 でない可変フォント（Noto Serif JP は 200 など）では `font-weight="400"` ではなく `font-variation-settings="'wght' 400"` を書いてください。config.toml の `variation_axes` は SVG の文字には効きません
  - 選んだフォントに無い字は、同じ系統の枠（serif なら `serif` 4 種と `japanese_serif` 2 種。sans-serif・monospace も同様）の候補から宣言順に探します。見つかった候補が 1 つの `<text>` / `<tspan>` の字をすべて持つときは、その全体を候補のフォントで組みます（和欧混在の欧文も和文フォントになります）
  - どれにも一致しない `font-family` と、どの候補でも組めない字はエラーになります
- SVG 内の画像（`<image>`）は data URI で埋め込んだものだけを描きます。外部のファイルや URL を参照する SVG は、相対パス・絶対パスを問わずエラーになるので、書き出し時に画像を埋め込んでください（Inkscape・Illustrator では画像の「埋め込み」を選びます）
- data URI で埋め込める形式は PNG・JPEG・GIF・WebP・SVG です（MIME 型 `image/png`・`image/jpeg`（`image/jpg`）・`image/gif`・`image/webp`・`image/svg+xml`。MIME 型を省いたものは中身から判定します）。ほかの形式と、base64 を復号できない・中身を読めない画像はエラーになります。埋め込んだ SVG の中の画像も同じです


複数の画像を 1 つの図番号の下に並べるときは、`figure` の本体に `subfigure` 環境を書きます。副図は `(a)`, `(b)`, … と採番され、
副図の `label` への `\ref` は `Figure 1.2a` の形になります。

```text
\begin{figure}[label=fig:compare, per_row=2]
\begin{subfigure}[label=fig:compare-before]
\image{figures/before.pdf}
\caption{処理前}
\end{subfigure}
\begin{subfigure}[label=fig:compare-after]
\image{figures/after.pdf}
\caption{処理後}
\end{subfigure}
\caption{処理の前後の比較}
\end{figure}
```

- `figure` の本体は `\image` 1 個か `subfigure` 1 個以上のどちらかで、混ぜられません。`subfigure` の本体は `\image` 1 個と任意の `\caption` 1 個です
- `per_row=N` で 1 行に並べる個数を決めます（省略時はすべてを 1 行）。利用幅を N 等分した枠に左から並べ、端数の最終行は中央に寄せます
- 副キャプションの上下は `\caption` と `\image` の順で決まり、1 つの図の中で揃えます。全体の `\caption` は副図の並びの前（上）か後ろ（下）に書きます
- 並び全体は途中で改ページしません
- 副番号の表記・参照の形は `[counters.subfigure]`、副キャプションの書式と間隔は `[figure.subfigure]` / `[figure.subfigure.caption]` で変えられます

### ログと診断

端末とログファイルへの出力（診断・進捗・成功サマリ・`--help`）は英語です。原稿・ファイル名・フォント名など入力に由来する文字列はそのまま表示します。通常のビルドは、警告と成功サマリ、または失敗の診断を標準エラー出力へ表示します。進行を追うには `-v`、後から調べるには `--log-file <path>` を使います。フォント調査でも同じオプションを使えます。一覧は標準出力へ出ます。

| 指定 | 端末のログ | ファイルのログ（`--log-file` のみ追加した場合） |
| --- | --- | --- |
| 詳細度の指定なし | WARN 以上 | 各工程の開始・成否・所要時間 |
| `-v` | 実行中の作業を開始時に 1 行ずつ表示 | 各工程の開始・成否・所要時間 |
| `-vv` | 工程名・成否・所要時間、ファイルごとの処理と件数 | 同左 |
| `-vvv` | 上記と、行分割の候補・グリフ・本文の抜粋 | 同左 |

たとえば `seiran build -q --log-file run.log` は端末の警告・ログ・サマリを抑え、ファイルへ工程と診断を残します。エラー診断は `-q` でも端末に出ます。

端末の `-v` は `loading the config and input files` / `writing the PDF` のように作業名だけを 1 行ずつ表示します。ログファイルや `-vv` の端末では、`compile:input:` のような接頭辞が工程を示し、終了行（`phase finished`）には `status=Succeeded` または `status=Failed` と所要時間 `elapsed` が付きます。工程行はその都度ファイルへ書き出すため、中断した場合も最後に開始した工程を追えます。DEBUG / TRACE の詳細行はまとめて書き出します。

端末で進捗を見ながら、ファイルで組版の詳細を調べる例です。

```sh
seiran build -v --log-file run.log --log-filter 'seiran_compiler::typeset=trace'
```

`--log-filter` はファイルに記録するイベントを選びます。たとえば `seiran_compiler::phase=info` はコンパイラの工程、`off` はイベントをすべて抑止する指定です。診断と実行結果はどちらでもファイルに残ります。対象を絞った詳細行にも工程名が付き、ソースを解析する行には入力パスも付きます。

端末とファイルに共通のフィルタを設定するには `RUST_LOG` を使います。端末では `-q`、ファイルでは `--log-filter` が優先されます。有効な `RUST_LOG` と `-v` を併用すると、`-v` が無効になったことを警告します。不正な `RUST_LOG` は警告して読み飛ばし、不正な `--log-filter` は引数エラーになります。

ログファイルの先頭（`# seiran run`）には `started:`（開始時刻）・`version:`・`subcommand:`（入力パスを含む）・`base directory:`・`effective filter:`（ファイルの実効フィルタ）、末尾（`# seiran run finished`）には `ended:`（終了時刻）と `status: succeeded` / `status: failed` が入ります。途中には時刻付きのログ、警告、成功サマリ（`✓ <PDF のパス> · N pages · X ms`。1 ページなら `1 page`）または致命的エラーの診断が入り、全体を ANSI 装飾なしで読めます。

ファイルは実行ごとに新規作成し、必要なら親ディレクトリも作ります。既存パスと PDF の保存先との衝突はエラーになります。ログの書き込み失敗は終了コード 1 で報告し、保存済みの PDF は残ります。標準エラー出力が閉じていても処理とファイルへの記録は続きます。

### フォントの調査

```sh
cargo run -- variation-axes <font> [-f <font_index>]   # バリアブルフォントの軸とインスタンス
cargo run -- ttc-names <ttc_file>                      # TTC に含まれるフォント名
cargo run -- script-langs <font> [-f <font_index>]     # 対応するスクリプト / 言語
```

一覧は標準出力へ出ます。フォントの読み込み・解析に失敗すると一覧を出さずに終了コード 1 で止まります。

## 設定

### メイン設定（`config/config.toml`）

PDF 生成の基本設定を行います。長さの値はすべて単位付き文字列（`"12pt"` / `"5mm"` / `"1.5cm"`）で指定します
（単位は小文字の `pt` / `mm` / `cm`、数値と単位の間に空白を入れない）。ソースの `\image[width=5cm]` や
`\space{3pt}` も同じ書式です。扱える長さは pt へ換算した絶対値が 2^47pt（約 1.4×10^14pt）未満の値で、
それ以上の値はどこに書いてもエラーになります。組版で求めた寸法（長さの和や、倍率を掛けた値）がこの範囲を超えた場合もエラーになります。
用紙そのものの寸法はここ（物理設定）、用紙のどこを本文領域にするか＝ページ余白は見た目なので
`style.toml` の `[page]` が持ちます。

以下は設定の抜粋です。`font_configs` は使用する書体にかかわらず **19 種別すべての指定が必須**で、
この例の `serif` だけではビルドできません。本文用の 18 種別は `[[font_configs.<種別>]]`（候補の配列。1 つ以上）、
数式用の `math` だけは `[font_configs.math]`（単一テーブル）で書きます。キー名と各項目は
[設定構造体の doc コメント](crates/seiran-compiler/src/project/config/raw.rs)、全種別を含む例は
[付属の設定](crates/seiran-compiler/tests/config/config.toml)を参照してください。
doc コメントに無いキー（綴りの誤り・廃止されたキーを含む）は、どの階層に書いても設定ファイルの位置付きのエラーになります。

```toml
sources = ["chapter1.sei", "chapter2.sei"]  # 入力テキストファイル
style_path = "config/style.toml"            # スタイル設定ファイルパス（オプション）
references_path = "config/references.toml"  # 参照定義ファイルパス（オプション）

[document]                     # 文書のメタデータ（すべてオプション。date 以外は PDF メタデータにも入る）
title = "ドキュメントタイトル"
author = "著者名"
date = "2026-01-01"            # 表紙・走り文に表示する日付（PDF メタデータには入らない）
language = "ja"                # 文書全体の言語（BCP 47。ハイフネーションと PDF メタデータ）
# subject = "主題"             # PDF メタデータの /Subject
# keywords = ["a", "b"]        # PDF メタデータの /Keywords

[output]
name = "document_name"         # 拡張子なしの名前（document_name.pdf を出力）
output_dir = "target/"         # 出力ディレクトリ（オプション。省略時は build を実行したカレントディレクトリ）

[pdf]
height = "842pt"               # ページ高さ（A4 = 842pt）
width = "595pt"                # ページ幅（A4 = 595pt）
# show_bookmarks = true        # しおり出力（既定 true）

# [image]                      # ラスタ画像の埋め込み解像度（既定 max_dpi=300 / downsample=true）
# max_dpi = 300
# downsample = true

[[font_configs.serif]]         # 19種別それぞれに設定（本文用は配列の要素。math だけ [font_configs.math]）
font_path = "fonts/MyFont.ttf" # フォントファイルパス
script = "latn"                # OpenType スクリプトタグ（オプション）
language = "en"                # BCP 47 言語タグ（オプション）
# ot_language = "ENG"          # OpenType 言語システムタグ（オプション。指定時は script 必須）
font_index = 0                 # TTC 内インデックス（オプション）
variation_axes = [             # バリアブル軸（オプション）
  { name = "wght", value = 400.0 }
]
features = [                   # OpenType フィーチャー（オプション）
  { tag = "kern", value = 1 }
]
```

本文用の候補は先頭から順に試されます。先頭のフォントに無い字だけが、同じ種別の後続の候補で組まれます（基底の字と結合文字などは分断せず、まとめて 1 つの候補で組みます）。各候補は `font_path` / `script` / `language` などを自分で指定し、先頭の候補から値を引き継ぎません（`math` と同じ項目・検証です）。候補を使うのは設定した種別の中だけで、OS のフォントや別の種別は探しません。代替が成功しても警告は出ません。書体ごとに候補を書くので、太字の候補は太字の種別に書いてください。

```toml
[[font_configs.japanese_serif]]   # 先頭: 主フォント
font_path = "fonts/MainJapanese.ttf"
script = "kana"
language = "ja"

[[font_configs.japanese_serif]]   # 主フォントに無い字だけ、ここで組まれる
font_path = "fonts/ExtraKanji.ttf"
script = "kana"
language = "ja"
```

- 本文用の種別は配列だけを受理します（`[font_configs.serif]` の単一テーブルは受理しません。移行は `[[font_configs.serif]]` への書き換えだけです）。空配列や、`math` への配列指定もエラーです。未使用の候補も含め、不正な候補（未知のキー・無いファイル・不正な face 番号や軸）は `font_configs.<種別>[<添字>]` の位置付きのエラーになります。
- 本文で、種別のどの候補にも無い字は、豆腐（.notdef）で組まずにソース位置付きのエラーになり、複数あれば全件まとめて報告されます。目次のリーダーや走り文などの生成内容は、位置の代わりに生成元が示されます。行末ハイフンの `-` はハイフネーションが有効な欧文について、使うかどうかに関わらず検査されるので、欧文の種別はいずれかの候補に `-` が必要です。
- 異体字列（基底の字 + 異体字セレクタ）は、対応する候補があればそれで組まれ、どの候補も対応しなければ基底の字形で組んで警告を出します（数式フォントが対応しない場合も同じです）。PDF のテキストには元の異体字列が残ります。
- 候補の `direction` が先頭の候補の進行方向と異なる場合、その候補で組む必要が生じた字があるときにエラーになります（使われなければ報告されません）。

数式フォント（`[font_configs.math]`）には OpenType MATH テーブルを持つフォント（STIX Two Math / Latin Modern Math 等）が必要です。MATH テーブルを持たないフォントを指定すると、文書に数式が無くてもエラーになります。また、`[font_configs.math]` には `script = "math"` と `direction = "left-to-right"` を指定してください（STIX Two Math は `ssty`（スクリプト段用の小サイズ字形）を `math` スクリプトにだけ登録しているため、無指定だと上付き・下付きに小サイズ字形が適用されません）。

### スタイル設定（`config/style.toml`）

本文・見出し・図表・数式などの見た目をカスタマイズします。`style_path` を省略すると既定のスタイルを使います。
部分指定した項目だけがデフォルト値に上書きマージされます。キーの一覧と既定値は
[style.rs](crates/seiran-compiler/src/style.rs) と [style/](crates/seiran-compiler/src/style/) 配下の各構造体の doc コメントを参照してください。

```toml
# background_color = "#ccb599"  # 背景色（"#rrggbb" 16 進文字列、オプション）

[page]                         # 用紙上の本文領域（余白）
margin_top = "99pt"            # 上余白（既定 99pt）
margin_bottom = "99pt"         # 下余白（既定 99pt）
margin_left = "85pt"           # 左余白（既定 85pt）
margin_right = "85pt"          # 右余白（既定 85pt）
# flush_bottom = false         # 下端揃え（既定 false）

[text]
font_size = "12pt"             # 本文フォントサイズ
line_height_factor = 1.05      # 行間係数（> 0）
# alignment = "justify"        # 段落の揃え: "justify"（既定） / "left" / "center" / "right"
# hanging_punctuation = false  # 両端揃えの本文で、行末に収まらない和文句読点を 1 字ぶら下げる（既定 false）
# open_bracket_paragraph_start = "none"  # 段落先頭の始め括弧の前アキ: "none"（既定） / "half"（二分を残す）
# open_bracket_line_start = "none"       # 折返し後・明示改行後の行頭の始め括弧の前アキ: "none"（既定） / "half"

[heading.part]                 # 見出しレベルは part / chapter / appendix / section /
format = "第{number}部 {title}" # subsection / paragraph / subparagraph の 7 種
font_size = "40pt"             # 見出しフォントサイズ
bottom_margin = "20pt"         # 見出し下余白

[heading.chapter]
format = "第{number}章 {title}"
font_size = "25pt"
bottom_margin = "15pt"

[heading.appendix]             # 付録（既定の体裁は chapter と同じ、書式は "Appendix {number}: {title}"）
format = "付録 {number} {title}"

[counters.appendix]            # 付録の番号（既定は alpha_upper で A, B, …）
display_name = "付録"
# 番号書式を自分で書くときは付録番号も書く: [counters.section] number_format = "{appendix}.{chapter}.{n}"
# （"{chapter}.{n}" だけでは付録の下の節が "1" になる。[theorems.<class>] の number_format も同じで、
#   reset_by = "chapter" と "{chapter}.{n}" では各付録の定理が "1", "2", … と付録番号なしで数え直される）

[heading.section]
format = "{number} {title}"
font_size = "20pt"
bottom_margin = "10pt"
# alignment = "center"         # 未指定なら外側の段落の揃えを継ぐ（既定は [text].alignment）

[footnote]                     # 脚注
# marker_typeface = "serif"    # 本文中と脚注本体先頭のマークの書体（既定 "serif"。外側の装飾は継がない）

[figure.subfigure]             # 副図（subfigure）の並び
# column_gap = "12pt"          # 同じ行の副図どうしの間隔
# row_gap = "12pt"             # 行どうしの間隔
# inner_margin = "6pt"         # 画像と副キャプションの間隔

[figure.subfigure.caption]     # 副キャプション（{number} は副図自身の番号 a, b, …）
format = "（{number}）{title}"  # 既定は "({number}) {title}"

[counters.subfigure]           # 副図の番号（既定は alpha_lower。参照は "{appendix}.{chapter}.{figure}{n}" で Figure 1.2a）
display_name = "図"
display_name_plural = "図"

[quantity]                     # 数値 \num{...}・単位 \unit{...}・量 \qty{...}{...} の書式と書体（本文・数式とも）
# typeface = "math"            # 書体（既定は数式フォントの立体。イタリック系は不可）
# decimal_marker = "period"    # 小数点: "period"（既定） / "comma"
# digit_group_separator = "thin" # 3 桁区切り: "thin"（既定） / "none" / "comma" / "period"
# group_four_digits = false    # 4 桁の部分（1234）も区切るか（既定 false）
# exponent_product = "times"   # 指数表記の積の記号: "times"（×、既定） / "dot"（⋅）
# unit_product = "thin"        # 単位どうしの積: "thin"（細アキ、既定） / "dot"（⋅。前後のアキなし）
# negative_exponent = "power"  # 負の指数: "power"（m s⁻²、既定） / "slash"（m/s²）
# number_unit_separator = "thin" # 量の数値と単位の間: "thin"（既定） / "none" / "medium" / "thick"（単位が指数なしの ° ′ ″ 1 つだけなら常に詰める）
```

### 参照定義（`config/references.toml` または `.json`）

CSL ベースの文献情報を定義します。TOML ではトップレベルのテーブルキーがそのまま参照 ID になります
（`references.` 接頭辞は不要）。拡張子が `.json` のファイルは CSL-JSON として読みます。
引用スタイル（`.csl`）の選択は見た目設定として `style.toml` の
`[reference].csl_path` に置きます。

`\cite{example}` を使う文書には、`references_path` と `[reference].csl_path` の両方を指定してください。
引用がない場合は CSL 本体を読み込みません。

```toml
[example]                      # テーブルキー = 参照 ID
title = "Example Book Title"
type = "book"                  # CSL 文献タイプ（book, article 等）
[[example.author]]
family = "Yamamoto"
given = "Taro"
```

## License

Copyright 2026 Kuma
Licensed under either of

- [Apache License, Version 2.0](http://www.apache.org/licenses/LICENSE-2.0)
- [MIT License](http://opensource.org/licenses/MIT)

at your option.
