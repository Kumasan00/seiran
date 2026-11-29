# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.
ドキュメントと既存のコードが食い違うときはコードの書き方に従うこと。作業中に見つけた問題（この食い違いを含む）は範囲外へ手を広げずに集め、最後の返答ですべて挙げて「この PR で直す / issue にする / 捨てる」に仕分けること（基準と issue 化の手順は `issue-pr-ops` skill「作業中に見つけた問題の仕分け」節）

## プロジェクト概要

**Seiran** は、TeX スタイルのテキストファイルから高品質な PDF を生成する Rust ベースの CLI ツールです。Rust Edition 2024、Cargo workspace 構成（resolver = "3"）。

## 文書地図

正典は話題ごとに 1 箇所。この文書には要約とポインタだけを置き、詳細はそれぞれの正典を読む。

| 話題                                                                                                                                                                                                                                                                                  | 正典                                                                              | 読むとき                                                     |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| 言語設計の目的・原則・判断事例                                                                                                                                                                                                                                                        | `docs/language-design.md`                                                         | 新コマンド・環境・オプション・style フィールドを設計するとき |
| 2 つ以上の module（crate・段を含む）にまたがる取り決め — 依存の向き・公開範囲・段間プロトコル・共有語彙の型の形・module をまたぐガード・style.toml のキーの意味（1 つの module に閉じる挙動・内部構造・目録は `//!` と doc コメントとテスト、style のキー一覧は style struct の doc） | `docs/architecture.md`                                                            | 特定の crate / module を触る前（該当節）                     |
| コーディング規約の全文・根拠・lint との対応、proptest / fuzz / golden の使い分け                                                                                                                                                                                                      | `docs/coding-conventions.md`                                                      | 規約の境界事例に迷ったとき                                   |
| lint の採用根拠（1 lint = 1 行）/ 設定値 / フォーマット                                                                                                                                                                                                                               | root `Cargo.toml` / `clippy.toml` / `rustfmt.toml`                                | lint が発火したとき                                          |
| 言語機能の実装手順                                                                                                                                                                                                                                                                    | `add-language-feature` skill                                                      | 設計合意済みの機能を実装するとき                             |
| エラー型・診断・集約・warning・garde                                                                                                                                                                                                                                                  | `docs/error-handling.md`（`error-handling` skill は読むタイミングと節の案内だけ） | エラー型を足す・診断を設計するとき                           |
| 組版変更の検証・golden                                                                                                                                                                                                                                                                | `verify-typesetting` skill                                                        | 組版・数式・seiran-pdf・パーサ以降を変えた後                 |
| issue / PR / branch / commit / ラベル・見つけた問題の仕分け                                                                                                                                                                                                                           | `issue-pr-ops` skill                                                              | GitHub で何かを作る・編集する前                              |
| ドキュメント更新漏れのチェックリスト                                                                                                                                                                                                                                                  | `docs-sync` skill                                                                 | PR を仕上げるとき                                            |
| frontend の fuzz（実行・失敗入力の再現と最小化・corpus・CI）                                                                                                                                                                                                                          | `fuzz/README.md`                                                                  | fuzz を回す・失敗入力を調べるとき                            |
| ユーザ向け（インストール・コマンド・設定例）                                                                                                                                                                                                                                          | `README.md`                                                                       | —                                                            |

## 言語設計原則

LaTeX の主要機能を組み込みで提供しつつ、曖昧さを排除する汎用組版言語（マクロ・パッケージ機構・LaTeX 互換層なし）。
目的は 3 つ — **G1 一意に読める**（字面だけで構造が一意）/ **G2 効果が閉じる**（効果範囲が構文から見える）/
**G3 内容が見た目から独立**（ソースは内容のみ）。

新コマンド・新環境・新オプション・新スタイルフィールドの設計は以下の原則に整合させる。
各原則の導出・根拠・適合例・過去の判断事例は **`docs/language-design.md`** に集約してあり、
原則と欲しい機能が衝突したときは例外を継ぎ足さず、目的に照らして原則側の改訂も検討する。

| #   | 原則（要約）                                                                                                         | 目的   |
| --- | -------------------------------------------------------------------------------------------------------------------- | ------ |
| P1  | トークン規則は固定 — カテゴリコードなし、コメント `//`、特殊文字はエスケープ必須（エスケープできるのも特殊文字だけ） | G1     |
| P2  | 必須引数は `{}` で明示・個数順序固定（コマンドも `^` / `_` も）、コマンド名は英数字                                  | G1     |
| P3  | オプションは `[key=value]` の名前付きのみ（位置依存オプション禁止）                                                  | G1     |
| P4  | `{}` は「引数境界」と「数式内グループ」のみ、数式外の裸の `{...}` は構文エラー                                       | G1     |
| P5  | 数式はインライン `$...$` のみ、ディスプレイは数式環境のみ（`$$` `\[` 不採用）                                        | G1     |
| P6  | 未知は拒否 — 未知のコマンド・環境・キーはエラー、静かな無視なし                                                      | G1     |
| P7  | 効果範囲は構文で閉じる — 引数・環境本体・構造上固定の単位のいずれか                                                  | G2     |
| P8  | マクロ置換なし — 将来の `\define` は固定引数の新コマンド定義                                                         | G1, G2 |
| P9  | プログラミング機能なし — 計算・条件分岐・ループを提供しない                                                          | G1, G2 |
| P10 | 種類の既定は style.toml / config.toml、個別要素の設定はソースのオプション                                            | G3     |

**P10 の判定テスト**: 「これは 1 要素の設定か、種類の既定か？」個 → ソース（`\image[width=5cm]` 可）。
種類 → style.toml（見た目）/ config.toml（物理・実体・メタ）。プリアンブル禁止・クラス概念の不採用は P10 から導出される。

設計合意済みの言語機能を実装へ落とす順序（設計ゲート → frontend レジストリ → … → golden → ドキュメント）は
`add-language-feature` skill を参照する。

## コマンド

```sh
cargo run -- build [-c <config_path>]                      # 設定ファイルの sources から PDF を生成
#   -v|-vv|-vvv（作業の進捗 / 工程結果と内部詳細 / 最大）・-q（端末抑止。-v と直交）・--log-file <path>（既定で工程を記録）・--log-filter <directives>（ファイルの詳細度を指定）は全サブコマンド共通。意味は README「使い方」
cargo +nightly fmt                                         # フォーマット（nightly 必須）
CARGO_BUILD_WARNINGS=deny cargo clippy --all-targets --all-features -- -D warnings   # リント（CI / pre-commit と同じ形）
cargo test --all-features                                  # テスト実行（doctest 込み。CI / pre-commit と同じ形）
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items --all-features   # doc ビルド（CI と同じ形）
git config core.hooksPath .git-hooks                      # pre-commit（fmt / clippy / test）を有効化。clone 後に 1 回
tools/fuzz-frontend.sh [秒数]                              # frontend の fuzz（nightly + cargo-fuzz。手順は fuzz/README.md）
```

`cargo fmt` は **nightly toolchain が必須**です（`rustfmt.toml` の `unstable_features`。根拠は `docs/coding-conventions.md` 必須ルール 2）。`build` サブコマンドの `-c` / `--config-path` を省略した場合は `./config/config.toml` が使用されます。

## アーキテクチャ

ここにはデータフローと依存の**骨格**だけを置く。**module をまたぐ取り決め（境界・依存の向き・段間プロトコル・不変条件）の
正典は `docs/architecture.md`** — 特定の crate / module を触る前に必ず該当節を読む。1 つの module の内側で閉じる挙動・
内部構造と中身の目録（子 module・関数・フィールド）は各 module の `//!` と doc コメント（覆されると困る判断はテスト）が
正典で、ドキュメントへは複製しない。

### データフロー

```text
CLI 引数パース → compile facade      base_dir から PathResolver を 1 回構築し config_path を解決
  → compiler::input::load 入力読込: config.toml → style.toml → 横断検証
                       → references → フォントバイト列（project::FontData）→ sources
                       （順序とエラー集約は input に閉じる）
  → frontend           字句・構文解析・評価: Lexer → Parser → CST → HIR（document::HirDocument）
  → semantics::analyze 意味解析: HIR 1 走査で SemanticFacts を確定し、引用があれば CSL 読込
                       → 整形・書誌生成 → SemanticDocument（HIR + 事実 + 生成物）
  → typeset::compose   組版: SemanticDocument + 設定 + フォントバイト列 → Publication + 警告 + 画像依存パス
                       フォント資源の構築（typeset::font: 解析 → メトリクス → 検証 →
                       シェーパー）から出口（typeset::emit: 確定座標 → PaintOp・描画資源の構築）まで
                       typeset に閉じ、資源の借用期間も外に出さない。内部順序（数式フォントの字・数値・単位の上付き指標の検査 →
                       画像の収集 → 画像読込（PDF はページの選択、SVG は設定済みフォントでの文字の検査） → lowering → boxing（計測・画像寸法と副図の枠と表の列幅の確定・段落と脚注本体と表セルと副キャプションの行分割）→ breaking（
                       改ページ）→ 前付け・後付け → ページラベル → 走り文 → outline → emit）は typeset に閉じる
  → seiran-pdf         render: compiler が確定させた Publication（純データ）を描画するのみ
                       （krilla フォントの構築・画像本体のデコード・フォントサブセット化はここに閉じる）
  → seiran (CLI)       atomic write でファイル出力
```

段横断の要点（骨格のみ。詳細・根拠は `docs/architecture.md` の該当節）:

- 外部資源は例外なく `project::ProjectSource` 経由（compiler 側は `std::fs` を直接呼ばない）。
  資源を指すパスは `ProjectPath` 1 種類、**解決規則は `project::PathResolver` 1 箇所**
  （config / style / frontend の画像が共用。出力パスだけ `PathBuf`）
- 入力読込の外向き入口は `compiler::input::load` 1 つ。読込順序とエラー集約を知るのは `input` だけで、
  成果物 `CompilationInputs` は検証を通った値しか持たない
- 採番・`\ref` 解決・引用キー検証は semantics が確定し、lowering は表示文字列化だけ。
  文書木への書き戻しはどの段も行わない
- box は boxing で寸法を 1 回だけ計測して保持し、breaking 以降のパスはフォントに触れない
- 行分割は glue / penalty モデル（Knuth–Plass。両端揃え以外と実現可能な分割が無いサブ段落は内部の貪欲法）。縦組版は glue と 2 つの改ページ制御（強制改ページ・分割禁止）で、有限値の penalty を持たない
- インライン数式の分割点（`HItem::MathBreak`。数式エンジンが積む）は、行分割が他の分割点で組めないときだけ使う。
  上付き下付き・分数・二項係数・根号・アクセント（広幅を含む）・上下線・伸縮括弧・数式内へ埋め込んだ行列と場合分け・グループ・数式内の文章（`\text`）・数値・単位・量（`\num` / `\unit` / `\qty`。本文でも同じ箱）とディスプレイ数式は閉じた箱
  （`HBoxContent::Atom`）のまま段落の行分割へ渡り、行分割は数式の内部構造を知らない（分割点の位置・記号間のアキの規則は
  `typeset::boxing::math::arrange`）
- 脚注は本文の実効下限を縮めて配置し、行単位でページ間繰越。ページ単位採番のときだけ本文パスを
  不動点まで反復する（`typeset::pagination::footnote_numbering`）
- 組版中間型（`Page` / `PlacedBlock` / `LaidOutDocument`）は `typeset` の外に本体コードの消費者を持たない。
  `typeset` は backend 非依存の確定表現 `publication` に依存してよく（旧原則 #461 へ戻さない）、
  krilla の隔離は `seiran-pdf` の crate 境界と `Publication` の純データ性が担う
- `compile` は PDF バイト列の生成・保存を行わない。`seiran_pdf::render` と atomic write は CLI（`seiran`）の責務

### クレート構成

crate はデプロイ・外部依存・独立再利用の単位に限る（コンパイル段階を crate 境界にしない）。
描画バックエンドが 1 つである間は `Renderer` trait も共有型だけの第三 crate も作らない（#372）。

```text
seiran-compiler    言語処理・意味解決・組版のライブラリ（lib target のみ）。組版成果物
                   （`Publication` 系 leaf 型）の型所有者。公開 API は compile + 成果 Compilation
                   （Publication / DependencyManifest / Warnings / pdf_path）
                   + 失敗型 CompileFailure + 入力 seam（ProjectSource とその 2 実装 / ProjectPath /
                   ProjectSourceError）+ leaf 値型（Length / Color とその FromStr エラー型 / FontType / FontFace / VariationAxis / ImageFormat と Publication 系）
                   + SVG のパース設定 SvgParser（usvg の型を返す唯一の入口。SVG 内の文字の照合規則と、外部ファイルを読まないこと・埋め込み画像を描けることの保証点）
  ↑ seiran-pdf     描画。compiler facade の Publication を消費して PDF バイト列を作る backend
                   （krilla / krilla-svg / 画像デコードはここに閉じる）
  ↑ seiran         CLI（package 名・binary 名とも seiran。seiran-compiler と seiran-pdf の両方に依存）。`build` は compile → render → atomic write → 表示の 4 手順のみ（ほかにフォント調査の 3 サブコマンド。`read-fonts` を直接使い compiler に依存しない）
seiran-fuzz        frontend の fuzz target（cargo-fuzz）。seiran-compiler に feature `fuzzing` で依存し、
                   fuzz の実行は nightly 専用（lint は CI が stable で回す）で `default-members` 外（root の build / test / clippy / doc に含まれず、製品に入らない）
```

`seiran-pdf` が読めるのは compiler の facade に載る leaf 値型（`Publication` 系と `FontFace` / `ImageFormat`）と `SvgParser` だけで、`ProjectConfig` /
`Style` / `typeset::Page` は facade に出ていない — 「renderer は確定座標の描画のみ・レイアウト判断ゼロ」
という防火壁は、この公開範囲の狭さが担っている。

## コーディング規約

正典は **`docs/coding-conventions.md`**（各規約の根拠・lint の検出範囲・境界事例）。ここには規約の本文と、
編集中に効く落とし穴だけを置く。

### 必須ルール（番号は Cargo.toml のコメントが参照する — 固定）

1. **`return` キーワード必須**: 末尾式による暗黙の返却は使わない（`implicit_return`）
   - 対等な 2 つの返り値を選ぶときは `return if 条件 { A } else { B };`、処理を打ち切るときは早期 `return` を使う
2. **フォーマット**: 正典は `rustfmt.toml`（2 スペース・120 桁）。適用は `cargo +nightly fmt`（nightly 必須）
3. **use 文**: 持ち込んだ名前の出自が呼び出し箇所の字面で一意に分かる範囲で最短パスを使う
   - 起点は `crate::` に統一し `super::` / `self::` は使わない。例外は 2 つだけ — (a) 同じファイルが `mod` 宣言する子 module からの相対 use、(b) `#[cfg(test)]` module が**直近の親**を `use super::` で取り込む形（`super::super::` は不可）
   - `crate::` を本体コードへ直書きしない（型・トレイトは裸の名前、関数は `module::fn(...)`）。規約は `absolute_paths` / `unused_qualifications` より厳しく、テストにも効く。doc コメントの intra-doc link ``[`crate::Foo`]`` は絶対パスが正しいので対象外
   - `*` を避け明示 import（例外は上の (b) の `use super::*` と、test module の `use proptest::prelude::*` だけ）。型・トレイト・モジュールは直接 import、関数は既定でモジュール経由（出自が自明な慣用は直接可）
   - 並びは `mod` 宣言（空行なしの 1 ブロック。`pub mod` も `#[cfg(test)]` 付きも同じブロック）→ `use` → その他の項目（`arbitrary_source_item_ordering`。`#[cfg(test)]` 付きの module は lint が見ないので置き場は人が守る）。ブロック内の順序は rustfmt に任せ、`pub use` を `use` から分けて並べ直さない
   - `#[cfg(test)]` は module 境界（`mod tests` / `test_support`）に付ける。テスト専用の import・ヘルパ・inherent メソッドはその内側へ置き、`use` 行を個別にゲートしない。例外は facade の `#[cfg(test)]` の再輸出（`pub(crate) use` / `pub(super) use`。本番 API を広げずテストへ出す）と本番型のテスト専用フィールド・アクセサ・定数（型から切り離せない。#696）
4. **ドキュメントコメント**: すべてのモジュール・型・関数に**日本語**で（`--help` を兼ねる clap 項目の `///` だけ英語。`missing_docs*` は有無だけ検査。日本語かと長さは人が見る。長さの規律は「簡潔さ」節）。doc が正典を兼ねる箇所（`//!`・設定キー・`--help`）を lint 1 枚で守る代価として、名前の日本語化だけの 1 行は可。名前・型に無い情報（単位・由来・値域・`None` の意味）はその 1 行へ載せる
5. **`unreachable!` は積極的に使う**: 型で表現不能にできない「絶対に到達しない」分岐は `_ => {}` / `Default::default()` / 黙って `Ok` でごまかさず `unreachable!`。入力（ソース・設定）由来で到達しうる状態は miette 診断エラー。メッセージは英語で、「なぜ到達しないか」＝上流のどの検証が保証するかを書く
6. **panic は根拠を書いてから落とす**
   - 本体で `.unwrap()` は使わず `.expect("why this cannot fail")`（メッセージは英語。条件の言い換えは不可。同じ根拠が並ぶならヘルパへ畳む）。`assert!` 系にもメッセージ必須（本体ではメッセージは英語。テストでは発火しないので素の `assert_eq!` でよい）
   - `-> Result` の中では panic しない（`panic_in_result_fn`。`unreachable!` / `debug_assert!` は対象外）。裸の `panic!` は書かない（`panic`。`tests/` から使うヘルパは cfg(test) 外なので効く）
   - `-> Result` / `-> Option` の関数で返り値と同じ型ファミリを `unwrap` / `expect` したら `#[expect(clippy::unwrap_in_result, reason = ...)]` — テストの中でも発火する。`reason` に書けるのは「panic が必要」か「panic し得ない」だけで、どちらも書けないなら診断エラー化かリファクタ。lint は網羅ではないので属性が無い ≠ 根拠検討済み
7. **unsafe は 1 操作 1 ブロック 1 SAFETY**: 既定で拒否（`unsafe_code`。要る箇所だけ `#[expect]`）。`unsafe {}` 1 つに操作 1 つ、直上に `// SAFETY:`（間に文を挟まない）。unsafe を含まない箇所へ SAFETY コメント・`# Safety` doc は書かない（`// NOTE:` 等を使う）。`unsafe fn` の本体でも `unsafe {}`

### モジュール構成

- **`mod.rs` を使わない**: 親は `foo.rs`、子は `foo/<child>.rs`（`mod_module_files`）。例外は `tests/common/mod.rs`（`seiran` と `seiran-compiler`）だけ
- **既定で非公開 + root ファサード**: 子は `mod`、公開 API は root（または親）の `pub use` で 1 本に揃える。`pub mod` / `pub(crate) mod` は module 名が名前空間として意味を持つときだけ（`project::config::load` vs `style::load`）。同名型を 2 つ作って module 公開で回避せず名前側を変える（`ConfigValidationError` / `StyleValidationError`）。facade へ載せるのは実際に名指しされる名前だけ（`unreachable_pub` / `unnameable_types`）。利用側は最浅の公開パスから import し、enum variant は import せず `Enum::Variant` と書く。crate 内の幅（無印 / `pub(super)` / 共通祖先が親でも crate root でもないときの `pub(in crate::<共通祖先>)` / `pub(crate)`。再輸出先も利用者に数える）は実際の利用範囲に揃える（lint は見ない）
- **同一 module 内で 1 型の inherent impl を分けない**（`multiple_inherent_impl`）: ライフタイム引数の有無で分かれているだけなら名前付きの側へ寄せる。子 module へ切り出した impl は lint の対象外なので分割の慣行と衝突しない
- **分割の判断基準**: 行数ではなく**自己完結した本体コードの塊**の大きさ。大半がインラインテストなら分割しない。切り出すのはエラー型 enum のようにロジックを持たず private 内部に依存しない塊で、`Parser` 等の private フィールドに密結合したメソッド群は可視性を緩めてまで分割しない
- ファイル分割は公開パスを動かす理由にならない — 切り出した型は親で `pub use <child>::<Type>;` する。パスを変えるのは新パスのほうが名前が明確になるときで、旧パスの温存は見送り理由にならない

### 値と型の書き方

字面から意味が読めることを優先する（G1 のコードへの適用）。ただし新しい型を**足す**判定は「簡潔さ」節が先。enum match・`clone` の要否・itertools と std の使い分け・derive_more / strum / Default の derive と手書き impl の使い分け以外は lint が機械化。

| 書き方                                                                                                                                                                                                                                                                                              | lint                                   |
| --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------- |
| `Rc` / `Arc` / `Weak` の複製は `Rc::clone(&x)` の関連関数形                                                                                                                                                                                                                                         | `clone_on_ref_ptr`                     |
| 共有する読み取り専用バイト列は `Arc<[u8]>`（`Arc<Vec<u8>>` は二重間接なうえ移し替えで複製が走る。外部 API 都合は `Arc` をもう 1 段包んで `dyn AsRef<[u8]>` へ unsize する）                                                                                                                         | `rc_buffer`                            |
| move で済む値を `clone()` しない。発火は真陽性として直す（false-negative なので通っても「無駄な clone なし」の証明にはならない — 判断は人）                                                                                                                                                         | `redundant_clone`                      |
| `Eq` を導出できる型に `PartialEq` だけを derive しない（`PartialEq` 止まりは f32 / f64 を持つ型だけ）。derive の並びは `Debug, Clone, Copy, PartialEq, Eq, Hash`                                                                                                                                    | `derive_partial_eq_without_eq`         |
| 公開型に `Debug`。生バイト列が載る型（登録済みファイル・フォント・画像）は手書きで件数・長さだけ出す                                                                                                                                                                                                | `missing_debug_implementations`        |
| 借用を持つ型は `Foo<'_>`                                                                                                                                                                                                                                                                            | `elided_lifetimes_in_paths`            |
| 型推論で足りる `as` は書かない。auto trait を落とす必須キャストだけ `#[expect]` + 理由                                                                                                                                                                                                              | `trivial_casts`                        |
| 個数の決まった繰り返しは `(0..n).map(\|_\| v)` ではなく `repeat_n(v, n)` / `repeat_with(..).take(n)`（副作用があるなら後者）                                                                                                                                                                        | `map_with_unused_argument_over_ranges` |
| `PathBuf` は `clone()` + `push()` ではなく `join()` で組み立てる（拡張子だけ `set_extension`）                                                                                                                                                                                                      | `pathbuf_init_then_push`               |
| イテレータ操作は std で足りるなら std。`itertools` は std だと操作の組み合わせになるものに使う（`Itertools::join` / `izip!`）                                                                                                                                                                       | —（人が守る）                          |
| 機械的な forwarding（newtype の演算・書式 1 本の `Display`）は `derive_more`、網羅性が意味を持つ対応表は手書き match（derive_more の `Display` は `#[display]` 無しの unit variant を variant 名で出すので書き忘れが通る）                                                                          | —（人が守る）                          |
| 全 variant の列挙は `strum` の `VariantArray`、case 変換だけで決まる綴りは `#[strum(serialize_all)]` 付きの `IntoStaticStr` / `Display`。variant ごとの `#[strum(serialize)]` と `EnumString` は使わない（前者は書き忘れが通り、後者は診断を失う）                                                  | —（人が守る）                          |
| 全フィールドが `default()` / `None` だけの `Default` は `#[derive(Default)]`、手書き `impl Default` は非既定値を持つ型の印（`derivable_impls` は `return Self { .. };` 形で沈黙するので lint は再発を止めない）。型引数を持つ型は derive が `T: Default` 境界を足すので手書きのまま（`NodeMap<T>`） | —（人が守る）                          |
| 数値リテラルの型サフィックスは `1u32` 形                                                                                                                                                                                                                                                            | `separated_literal_suffix`             |
| エスケープの要らない文字列に `r"…"` を付けない                                                                                                                                                                                                                                                      | `needless_raw_strings`                 |
| 識別子は ASCII（テスト名も）。日本語は doc とテストの assert・expect 文言へ（実行時に出る文言は英語）                                                                                                                                                                                               | `non_ascii_idents`                     |

- **enum match の wildcard（人が守る）**: 「入力 enum に variant を追加したら、この処理の判断を必ず見直すべきか」で決める
  - **Yes なら全 variant を明示**（意味的な対応表・parser / evaluator の dispatch・状態遷移・段間語彙の完全走査・新 variant がアルゴリズムへ参加するか判断すべき分類。同じ結果は `|` でまとめる）
  - **No なら wildcard を維持**（抽出・検索、部分集合の述語、許可リスト外を同じ診断にする既定エラー、pass-through、enum 自身の共通操作への委譲 — 「新 variant も既定へ入る」が処理の意味）
  - ガード付き arm は網羅性判定に参加しないので、同じ variant を wildcard 側の列挙にも書く。`wildcard_enum_match_arm` は Yes / No を区別できないので有効化しない

### 簡潔さ — 構造を足す前の判定（人が守る）

「読みやすさ」「整理」「診断のため」を名目に足した型・doc・整理 PR は、**依存するコードが無ければ複雑さの純増**。
判定は 1 つ — 足した構造に依存するコードが実在するか。根拠・境界事例は `docs/coding-conventions.md`「簡潔さ」節。
可視性を利用範囲へ絞ること（モジュール構成）と診断の丁寧さ（`docs/error-handling.md`）は対象外で、緩めない。

- **整理 PR は「消したもの」を言えるときだけ**: case・状態・型・検査・重複のどれを消したかを PR 本文に書く。書けない整理は構造を動かしただけなので出さない。機能追加・バグ修正・診断の改善は対象外
- **新しい型（struct / enum / newtype）は不変条件を運ぶときだけ**: その型があることで分岐・検査・`unreachable!` を省くコードが実在すること。名前を付けるため・読みやすさのためだけなら素の型・既存 enum の variant で書く。**診断のためでも例外なし** — キー名や対象パスを文言に載せるのは `#[serde(deserialize_with)]` の関数や既存エラー型のフィールド・variant で行い、newtype + 手書き `Visitor` や呼び元ごとに `code` を変えるためだけの enum は作らない（削るのは構造であって診断ではない。値から `code` を引くために `Diagnostic` を手書きすることは、キーを専用の型にする根拠にならない）
- **コメントは「正しさの根拠 / 不変条件」を数行**: doc も `//` も、書くのは今のコードについて成り立つこと — 上流のどの保証に依存するか・何を保証するか・この形で正しい理由（`expect` / `unreachable!` の根拠と同種）・外部仕様との対応（doc はこれに何をするか 1 行を足す）。本体・テスト名・assert 文言の言い換え、手順の実況、呼び出し関係の列挙、他 doc との重複、選択の理由（なぜこの形を選んだか・採らなかった案）と経緯、自リポの issue 番号は書かない — 選択の理由は issue / PR が持ち、残す判断は正典へ、覆されて困る判断はテストか型で固定する（必須ルール 4 は有無だけ検査する）

### エラーハンドリング・バリデーション

正典は `docs/error-handling.md`。常時効く原則:

- エラー型は `thiserror::Error` + `miette::Diagnostic` 派生のクレート固有 enum（メッセージは英語で、文体は `docs/error-handling.md`「診断の文言」。低水準 cause と段の制御フロー型は `Diagnostic` を実装しない）。`miette::Result<T>` は CLI 入口だけ
- `compile` の失敗型は不透明型 `CompileFailure`（先頭が主診断・空で構築不能）。ユーザーが最初に読むメッセージは常に修正可能な leaf diagnostic
- 診断 `code` の第 1 階層は段の固定列挙（`project` / `style` / `frontend` / `semantics` / `typeset` / `compiler` / `pdf` / `cli`）、第 2 階層以降は意味的カテゴリ（module パスではない）
- 設定値検証は `garde`、違反は `Failures<E>` に集めて 1 度に報告。集約するかは「失敗後も独立な検査を安全かつ決定的に続けられるか」で決め、表示順は入力の論理順。集約自身に `code` を付けない（`Failures<E>` は `Diagnostic` 非実装で型保証）
- garde 組込の値ルール（`length` / `range` 等）は文言に受け取った値が載らず「キー + 述語」の形にも揃わないので使わない。`custom` に `project` の `validators` か `length` の検証器を渡す（lint は属性の中を見ないので人が守る）
- 外部資源の read error は低水準 cause として leaf diagnostic の `#[source]` へ。warning は error と公開型を共用せず（`Warnings`）、同じ問題を診断と tracing の両方で出さない
- `map_err(|_| ...)` で元のエラーを捨てない（`map_err_ignore`）。`Result` を `.ok()` で捨てず `let _ = f();` と書く（`unused_result_ok`）
- `println!` / `eprintln!` はどの crate でも使わない（`print_stdout` / `print_stderr`。CLI の stderr は `reporting` と `termination` が直接書いて書き込み失敗を捨て、stdout の一覧出力は `subcommand::listing` の書き出し 1 箇所）
- 決定性が要る場所で `HashMap` / `HashSet` を `for` 反復しない（`iter_over_hash_type`）。`BTreeMap` かキーで `sort` した `Vec` へ。順序非依存の集計だけ例外
- `result_large_err` は workspace の allow（種類の判断 1 個の帰結）。`cast_*` / `too_many_arguments` / `ref_option` は箇所ごとに根拠が違うので per-site の `#[expect]`

### Clippy 運用

lint の採用根拠は root `Cargo.toml` の 1 行コメント（`[workspace.lints]` の clippy / rust / rustdoc / cargo 4 テーブルとも同じ規則）、節見出しは有効化の目的で、置き場の規則と採用条件は `docs/coding-conventions.md` の Clippy 節。`clippy::all` が deny、`pedantic` が warn。

- 確認は CI / pre-commit と同じ `CARGO_BUILD_WARNINGS=deny cargo clippy --all-targets --all-features -- -D warnings`（warn もビルド失敗になる。cargo lint（`[workspace.lints.cargo]`）は cargo 自身が出すので `-D warnings` では落ちず、環境変数側が落とす）
- rustdoc lint（`[workspace.lints.rustdoc]`）は `cargo doc` を回して初めて効く。CI と同じ形は
  `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items --all-features`
- **抑制は `#[expect(...)]` + `reason = "..."` だけ**（`allow_attributes*`）。`reason` は「なぜ許してよいか」＝上流のどの保証・設計判断が根拠かで、lint 名の言い換えは不可。根拠が言えないなら直す（`dead_code` は削除）
- 本体ビルドでだけ発火する lint は `#[cfg_attr(not(test), expect(...))]`（素の `#[expect]` はテストビルドで `unfulfilled_lint_expectations` に落ちる）
- 新 lint の 0 件は `--message-format=json -- -W clippy::<name>` で診断コード単位に実測する（短縮フォーマットの grep は lint 名を含まず偽陰性）
- `suboptimal_flops` / `imprecise_flops` は通知として有効化してあり、発火＝提案に従うとは限らない（採否は箇所ごと）。不採用 lint の記録は `docs/coding-conventions.md`「採用条件」節

### テスト

- 入力は `tests/text/`（機能別 `.sei`）、フォントと CSL は `vendor/fonts/` / `vendor/csl/`（`tools/fetch-test-assets.sh` が取得。ユーザローカルの `fonts/` / `config/` はテストから参照されない）
- AAA。3 段は空行で分け、`// Arrange` / `// Act` / `// Assert` のラベルは書かない（段の「なぜ」は普通の `//` コメントで）。テスト名に `test_` 接頭辞は付けない（`redundant_test_prefix`）
- 3 つ以上の test module が使うヘルパは `#[cfg(test)]` の `test_support` module 1 箇所へ（テスト専用 helper の module 名はこれ 1 つ。`frontend` / `frontend::evaluator` / `semantics::analyze` / `semantics::citation` / `typeset` / `typeset::lowering` / `typeset::boxing::break_lines` / `publication` / `compiler` の 9 つ。置き場は「そのヘルパが組み立てる値・注入する本番の仕組みを持つ module」）。`tests/` も使うヘルパだけ `#[doc(hidden)] pub mod`（`project::config`）で root facade（`seiran_compiler::test_support`）
- test module も use 規約は本体と同じ（`use super::` は直近の親だけ）
- テストコードでは `unwrap` / `expect` / `panic!` 可（属性不要。`expect` メッセージは日本語で期待を書く）。`tests/` から使うヘルパは cfg(test) 外なので本体と同じ扱い。`unwrap_in_result` だけはテスト内でも発火 → `#[expect(clippy::unwrap_in_result, reason = ...)]`
- 検証手段（proptest / fuzz / golden）の使い分けは `docs/coding-conventions.md`「テスト」節。frontend の出力の不変条件は `frontend::syntax::preservation` / `frontend::hir_invariants` の 1 箇所（診断ラベルの範囲だけ `frontend::fuzzing`）で、通常テストと fuzz（手順は `fuzz/README.md`）が共有する
- golden テスト・組版変更の検証・資産取得（初回 `tools/fetch-test-assets.sh`）・golden の候補レビュー・承認は `verify-typesetting` skill

## コード検索

rust-analyzer の LSP は Claude Code の plugin（`rust-analyzer-lsp`）で使う — 有効化はユーザ設定側で、リポジトリ内に設定は無い。シンボルを辿る用途では grep ではなく `LSP` ツールを使う（deferred tool なので `ToolSearch("select:LSP")` でスキーマを読み込んでから呼ぶ）。

| 用途                                                                                | 操作                              |
| ----------------------------------------------------------------------------------- | --------------------------------- |
| 定義へ移動（特に root facade の `pub use` re-export 越し。grep は facade で止まる） | `goToDefinition`                  |
| 参照の網羅（リファクタの影響範囲確認。grep の文字列一致は同名衝突・漏れが出る）     | `findReferences`                  |
| trait 実装の列挙（`ProjectSource` 等の seam の実装は複数ファイルに散る）            | `goToImplementation`              |
| 型・シグネチャ・doc コメントの確認（宣言まで飛ばずに済む）                          | `hover`                           |
| ファイル内の型・関数一覧                                                            | `documentSymbol`                  |
| 呼び出し関係（パイプラインのどの段から呼ばれるか）                                  | `incomingCalls` / `outgoingCalls` |

grep が正しいのは、文字列・パターン・命名規則の洗い出し、TODO や特定リテラルの検索、`.sei` / `.toml` などシンボルを持たないファイルの検索。

`LSP` は position 指定（`filePath` + `line` + `character`）が必須でシンボル名だけでは引けないため、**grep / Glob で位置を特定 → LSP で辿る** の順で使う。

上記はすべて本体スレッド限定 — **サブエージェントでは LSP / ToolSearch は使えない**（ToolSearch はセッション全体で subagent に無効、LSP は deferred tool なので subagent からスキーマを読めない）。シンボル追跡が要る調査は本体スレッドが LSP で行い、探索を任された subagent は grep の文字列一致で確定できない箇所（facade 越しの定義・参照の網羅）を推測で埋めず「ここから先は LSP が必要」と報告で返す。agent 定義の `tools:` には実在するツール名だけを列挙する — 未知名を含めると許可リストのパース自体が壊れ、可視ツールが縮退する。

## 設定ファイル

3 ファイルの役割分担原則 — **「同じ本文 + 同じ用紙で style.toml だけ差し替えて見た目を変えられる」** を新フィールド追加時の判断基準にする。

| ファイル                            | 役割                       | 主な内容                                                                                                                                                                                                                                                                                                                                                                         |
| ----------------------------------- | -------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `config.toml`                       | **実体・物理・メタデータ** | `[document]`（title / author / date / subject / keywords / language ＝文書言語。ハイフネーションと PDF メタデータ）、`[output]`（name / output_dir）、用紙サイズ（`[pdf]` の width / height）、`[pdf].show_bookmarks`（しおり出力）、`[image]`（画像 DPI / downsample）、フォントファイル指定（19 種別。本文用 18 枠は候補の配列）、`sources` / `style_path` / `references_path` |
| `style.toml`                        | **見た目**                 | 本文領域のページ内側余白（`[page]` の margin_top / bottom / left / right）、見出しフォーマット・フォントサイズ・余白・行高・背景色、カウンタ表示形式（「図」「式」等）、番号書式、脚注の体裁と採番方式、段組み数、参照リンク色                                                                                                                                                   |
| `references.toml`（または `.json`） | **文献データ**             | CSL ベース文献情報                                                                                                                                                                                                                                                                                                                                                               |

- `style.toml` は `serde(default)` でデフォルト値マージ（部分指定された TOML キーだけが上書きされる。`[heading.<level>]` / `[theorems.<class>]` / `[counters.<name>]` と図表・副図のキャプション表は種類別既定に差分を重ねる 2 レイヤーマージ）
- フォントファミリ変更には config.toml の修正が必要（フォントファイルは実体）
- **値の基本書式**: 長さ（`Length`）は単位付き文字列 `"12pt"` / `"5mm"` / `"1.5cm"`（単位は小文字の `pt` / `mm` / `cm` のみ・数値と単位の間に空白なし・素の数値は不可。ソースの引数も同じ書式。pt 換算の絶対値が 2^47pt 以上の値は拒否）、色（`Color`）は `"#rrggbb"` の 16 進文字列のみ（大文字小文字不問、`[r, g, b]` 配列は不可）
- **style.toml の設計**（キャプションと番号 3 系統・見出し・定理・カウンタの 2 レイヤーマージ・カウンタ固定 11 種・`[math.block]`・`[page]` の余白と `flush_bottom` 等、非自明な意味を持つもの）は `docs/architecture.md` の `style` 節。キー一覧と既定値の正典は `crates/seiran-compiler/src/style.rs` / `style/*.rs` の struct と doc コメント（`missing_docs_in_private_items` が有無を検査する）で、ドキュメントへは複製しない

19 フォント種別のキー名は `project::font::FontType` と config の struct doc が正典で、ここにも `README.md` にも列挙しない

## issue / PR 運用

issue・PR・branch・commit・ラベル・sub-issue の運用規約は `issue-pr-ops` skill に集約。
GitHub 上で issue / PR を作る・編集する、branch を切る、commit メッセージや merge 方法を決める、
ラベルや epic / sub-issue の親子関係を判断する際は、その skill を参照すること。
整理・リファクタの PR は「消したもの」を本文に書けるときだけ出す（「簡潔さ」節）。
クレート構成・パイプライン・設定スキーマ・CLI に触れる PR を仕上げる際は
`docs-sync` skill のチェックリストでドキュメント更新漏れを確認すること。
