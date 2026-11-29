# コーディング規約 — 規約の全文・根拠・lint との対応

## この文書の役割

Seiran の Rust コードの書き方の**正典**。`CLAUDE.md`「コーディング規約」節は各規約の本文と編集中に効く
落とし穴だけを持つ要約で、根拠・lint の検出範囲・境界事例・経緯はここに置く。lint の**採用根拠**は
root `Cargo.toml` の `[workspace.lints.*]` に付けたコメント（1 lint = 1 行）が正典で、本書は 1 行で言い切れない
lint の**書き方**を持つ（役割分担は「Clippy」節）。他の文書との分担は `CLAUDE.md`「文書地図」が持つ。

貫く原理は 2 つ — 言語設計の G1「字面だけで構造が一意」をコードへ適用すること、そしてその適用が構造を
**足す**方向にしか働かないことへの歯止めとして、依存するコードの無い構造を足さないこと（「簡潔さ」節）。
use 規約・値と型の書き方・`unreachable!` / `expect` の根拠明記は前者の適用例で、機械化できるものは lint に
落とし、lint が判定できないもの（enum match の wildcard・`clone` の要否・doc が日本語か・根拠文の質・
簡潔さの判定）だけを人が守る。

## 必須ルール

番号は root `Cargo.toml` の lint コメント（「必須ルール 1」等）と `CLAUDE.md` が参照するので**固定**する。

### 1. `return` キーワード必須

関数の返り値には必ず `return` を使用する。末尾式による暗黙の返却は使わない。`implicit_return` が
機械化しており、Clippy の `needless_return` を allow にしているのはこの規約の裏返し。

条件で対等な 2 つの返り値を選ぶときは、`return if lower { s.to_ascii_lowercase() } else { s };` のように
両方の値を同じ `if / else` 式に置く。入力不正など、その場で処理を打ち切る条件には早期 `return` を使う。

### 2. フォーマット

正典は `rustfmt.toml`（インデント 2 スペース・最大行幅 120 文字ほか）。手書き時もこれに合わせ、適用は
`cargo +nightly fmt`。nightly toolchain が必須なのは、`rustfmt.toml` で `unstable_features = true`
（`group_imports = "StdExternalCrate"` / `imports_granularity = "Crate"` / `format_macro_bodies` 等）を
有効化しているため。

### 3. use 文

import は「名前を持ち込む」行為であり、**持ち込んだ名前の出自が呼び出し箇所の字面で一意に分かる範囲で
最短パスを使う**（G1 の import への適用）。以下はすべてこの原則から導かれる。

- **起点は `crate::` に統一**: `use` は `crate::` 起点で書き、`super::` / `self::` 起点は使わない（同じ型に
  2 本のパスを作らないため。root ファサードと同じ理由）。例外は 2 つだけ —
  (a) 同じファイルが `mod` 宣言している子 module から取り込む相対 use（`use input::CompilationInputs;`。
  `mod input;` が同じ画面にあるので出自が字面で見え、隣の `pub use warnings::Warnings;` と同じ形になる）、
  (b) `#[cfg(test)]` の module（`mod tests` / `mod test_support`）が**直近の親**の被テスト項目を取り込む
  `use super::*` / `use super::Item`。(b) は親 1 段までで、`super::super::` で祖父母以上へ遡る形は
  使わない（何段上かを数えないと出自が分からず、原則に反する）。
- **`crate::` を本体コードへ直書きしない**: 型・トレイトは import して裸の名前で書き、関数は import した
  module 経由で `module::fn(...)` と呼ぶ。`clippy::absolute_paths` は 4 セグメント以上しか検出しない
  （`clippy.toml` の `absolute-paths-max-segments = 3`。末尾の enum variant / 関連関数を数えないので
  `crate::source::SourceId::new` は素通りし、`project::config::load` と `style::load` を書き分ける
  イディオムは温存される）ので、規約のほうが lint より厳しい。短いパス側は rustc の
  `unused_qualifications` が押さえていて、スコープに入っている名前を `std::sync::Arc::new` のように
  再修飾すると落ちる。どちらの lint も `#[cfg(test)]` の中で発火するので、テストにも同じ規約が効く。
  doc コメント内の intra-doc link（``[`crate::Foo`]``）は絶対パスが正しいので対象外。
- `*` を避け明示的にインポート（例外は上の (b) の `use super::*` と、test module の `use proptest::prelude::*` だけ —
  prelude は glob で取り込む前提で公開された名前の束）、`StdExternalCrate` でグループ化、`imports_granularity = "Crate"`。
- **並びは `mod` 宣言 → `use` → その他の項目**: `mod` 宣言はファイル先頭に空行なしの 1 ブロックで置き
  （`pub mod` も `#[cfg(test)]` 付きも同じブロック）、その下に `use` を置く。例外 (a) の相対 use が必ず
  `mod` 宣言の下に来て、`use` が 1 本の連続になるので rustfmt が `use crate::{…}` を 1 つへ畳める。
  ブロック間の順序は `clippy::arbitrary_source_item_ordering`（`clippy.toml` の `source-item-ordering` /
  `module-item-order-groupings`）、ブロック内の順序は rustfmt（`reorder_modules` が名前順、`group_imports` が
  std / 外部 crate / `crate::`）が担う。人が守るのは 2 つだけ — `mod` 宣言を空行で分けないこと（rustfmt は
  空行をまたいで並べ替えない）と、`#[cfg(test)] mod x;` を同じブロックへ置くこと（lint は `#[cfg(test)]`
  付きの module を見ない。末尾の `#[cfg(test)] mod tests { … }` が通るのはこのため）。rustfmt は子 module
  相対パスを外部 crate 群へ分類するので、`pub use child::X` は外部 crate の `use` と名前順で混ざる —
  分ける並びは機械化できないので規約にしない。
- 型・トレイト・モジュールは直接 import する。関数は既定でモジュール経由で呼ぶ（`mem::swap` 方式）が、
  呼び出し元で `fn_name(...)` だけ見ても出自・曖昧さがない場合（private な単一関数サブモジュールからの
  re-export、`tracing::debug!` 等の広く知られた慣用）は直接 import してよい。
- **`#[cfg(test)]` は module 境界に付ける**: テスト専用の import と、テストだけが呼ぶヘルパ関数は
  `mod tests` / `test_support` の内側へ置き、先頭の `use` 行を個別にゲートしない（`#[cfg(test)] use ...;` と
  書くと「テストのときだけ存在する」が module 宣言と個別行の 2 通りに割れる。#695）。本体の型に生やす
  テスト専用の inherent メソッドも、`mod tests` の中に `impl` を書けば属性なしで済む
  （`multiple_inherent_impl` は子 module の impl を見ない）。例外は 2 つ —
  module facade の `#[cfg(test)]` の再輸出（`pub(crate) use ...;` / `pub(super) use ...;`。本番 API を広げずにテストへ型・ヘルパを出す唯一の
  手段で、外すと本体ビルドで `unused_imports` が `-D warnings` に当たる）と、**本番の型が持つテスト専用の
  フィールド・アクセサ・定数**（`Failures::iter` / `InFile::error` / `NodeId::for_test`
  のような、型そのものに属していて module へ切り離せないもの）。後者は複数あり、`mod tests` の中の
  `impl` へ寄せると「crate 全体から見える `pub(crate)` が `tests` という名前の module に住む」別の
  ねじれが生じるため、いまは項目に付けたまま残している（#696）。**再検討のトリガー**は
  「同じ型のテスト専用アクセサが 3 つ以上に増えたとき」— そのときは型ごとの置き場を設計し直す。

### 4. ドキュメントコメント

すべてのモジュール・型（struct / enum / trait）・関数に**日本語**で記述する（clap の引数・サブコマンド・`Parser` 型の `///` は `--help` の
文言そのものなので英語で書く。文体は `docs/error-handling.md`「診断の文言」。ただし先頭は clap 自身の項目に合わせて大文字）。`missing_docs_in_private_items`
と rustc の `missing_docs` の 2 枚で全項目の**有無だけ**が検査される。担当範囲は前者が非公開項目と
`pub(crate)`、後者が公開項目と **crate root**（`//!`）で、2 枚に穴はない（rustdoc の
`missing_crate_level_docs` は後者と完全に重複するので採らない。#482）。日本語で書かれているかは検査され
ないので人が見る。

全項目に求めるのは、doc がそのまま正典を兼ねる箇所があるから — module の `//!`（責務と目録）、style /
config の struct の field doc（キー一覧と既定値）、CLI の clap 引数の `///`（`--help` の文言。英語）。この 3 つを
lint 1 枚で守る代価として、名前を日本語にしただけの 1 行 doc は許容する。名前・型に無い情報（単位・由来・
値域・`None` の意味・既定値）があれば、その 1 行に載せる（`/// ディセンダ（hhea 由来、フォントユニット、
通常は負値）`）。2 行目以降は「簡潔さ」節の基準で書く。

検査を正典の箇所だけに絞る案（workspace から外し、style / config / CLI に module 単位で有効化）は見送る —
module の `//!` の有無を保証する lint が他に無く、代わりの検査を自作すると仕組みが増えるだけで、得るのは
1 行 doc の削除だけだから。**再検討のトリガー**は「module の目録・設定キー・`--help` のどれかが doc コメント
以外の正典へ移ったとき」。`clippy.toml` の `missing-docs-in-crate-items` は、検査対象が crate 全体から届く
項目（実効可視性が `pub(crate)`）だけになり `pub(super)` / `pub(in …)` / 非公開を素通しにするので、可視性を
利用範囲へ絞る方針（「モジュール構成」）の下では境界が恣意的になる。その方針を変えない限り採らない。

### 5. `unreachable!` は積極的に使う

まず型設計で到達不能な状態自体を表現不能にできないか検討し、それでも残る「絶対に到達しない」分岐は
`_ => {}` / `Default::default()` / 黙って `Ok` を返す等でごまかさず `unreachable!` で落とす（不変条件の
破れを最寄りで顕在化させる）。ただし入力（ソース・設定ファイル）由来で到達しうる状態は panic ではなく
miette 診断エラーにする（`docs/error-handling.md`）。本体コードでは「なぜ到達しないか」＝上流のどの検証が
保証しているかを英語でメッセージに書く（実行時に出る文言は英語。例: `unreachable!("reserve is always called before pushing inline items")`。
テストの let-else 分解など自明な箇所は省略可）。

### 6. panic は根拠を書いてから落とす

- **`.unwrap()` → `.expect("...")`**: 本体コードで `.unwrap()` を使わず `.expect("...")` に移し、メッセージには
  条件の言い換えではなく「なぜ落ちないか」＝上流のどの検証・型設計が保証するかを英語で書く
  （`unwrap_used`。`unreachable!` / assert メッセージと同じ書き方）。同じ根拠が何箇所にも並ぶなら、根拠ごと
  ヘルパ関数へ畳んで 1 箇所にする（`frontend::syntax::parser` の `take_peeked` / `peeked`）。
- **assert にもメッセージ**: `assert!` / `debug_assert!` 系にもメッセージが必須（`missing_assert_message`。本体ではメッセージは英語。
  テストコードでは発火しないので素の `assert_eq!` でよい）。
- **`-> Result` の中では panic しない**（`panic_in_result_fn`）: 入力由来で到達しうる状態は miette 診断
  エラーにして `Err` で返す。この lint が見るのは `panic!` / `todo!` / `unimplemented!` と `assert!` 系で、
  **`unreachable!` と `debug_assert!` は発火しない**ので必須ルール 5 と衝突しない。
- **裸の `panic!` を書かない**（`panic`）: `-> Result` の外でも本体コードに裸の `panic!` は書かない — 到達
  しないなら `unreachable!`、入力由来なら miette 診断で、どちらでもない `panic!` は残らないため。この lint が
  見るのは裸の `panic!` だけで、`todo!` / `unimplemented!` は同名の別 lint が、`assert!` 系は
  `missing_assert_message` が見る。**`unreachable!` には発火しない**ので必須ルール 5 と衝突しない
  （`-> Result` の中の `assert!` を捕まえるのは上の `panic_in_result_fn` の側）。テストは
  `allow-panic-in-tests` で対象外だが、`tests/` から使うヘルパは `#[cfg(test)]` の外なので発火する
  （`unwrap_used` と同じ）。一方、上の `panic_in_result_fn` は `#[cfg(test)]` の中でも発火するため、
  `?` のために `-> Result` を返すテスト関数では `assert!` ではなく `unwrap` / `expect` で落とす。
- **`unwrap_in_result`**: その `unwrap` / `expect` の側はこの lint が見る — `Result` / `Option` を返す関数の
  中で**返り値と同じ型ファミリ**の `.unwrap()` / `.expect()` を書いたら、
  `#[expect(clippy::unwrap_in_result, reason = ...)]` を関数に付けて例外だと宣言する（この lint は
  `allow-unwrap-in-tests` を見ないので `#[cfg(test)]` の中でも発火し、上の「`-> Result` を返すテスト関数は
  `unwrap` / `expect` で落とす」もこの属性とセットになる。関数単位なので中の複数箇所を 1 枚で覆える）。
  **この lint は網羅ではない** — 型ファミリが食い違う組（`-> Result` の中の `Option::expect`、`-> Option`
  の中の `Result::expect`）とクロージャの本体は発火しないので、属性が無いことは「根拠を検討済み」を
  意味しない（`missing_docs*` が doc の有無だけを見て日本語かは見ないのと同じ。根拠を書く責任は lint では
  なく本ルールの側にある）。
- **`reason` に書けるのは 2 語義だけ**: 「panic が必要」か「panic し得ない」のどちらかで、どちらも書けない
  なら属性ではなく診断エラー化かリファクタで直す。`.expect()` 自体は「根拠を書いた上での逃げ道」として
  残してあり、`expect_used` は有効化していない。

### 7. unsafe は 1 操作 1 ブロック 1 SAFETY

unsafe は既定で書かない（`unsafe_code`）。本当に要る箇所だけ
`#[expect(unsafe_code, reason = "...")]` で開け、その中で以下を守る。`forbid` にしないのはこの開け口を残すため
（`forbid` は `expect` で上書きできない）。

`unsafe {}` 1 つに unsafe 操作は 1 つだけ置き（`multiple_unsafe_ops_per_block`）、その直上の行に
`// SAFETY:` を書く（`undocumented_unsafe_blocks`。間に別の文を挟むと検出されない）。「どの操作のどの前提が
根拠か」を 1 対 1 で対応させるためで、逆に unsafe を含まない箇所へ SAFETY コメント・`# Safety` doc を
書かない（`unnecessary_safety_comment` / `unnecessary_safety_doc`。「ここに検証済みの unsafe がある」という
誤読を招く死んだ注釈になる）。周辺コードの前提を説明したいときは `// NOTE:` 等の別の語で書く。
`unsafe fn` の本体でも `unsafe {}` を書く — これは edition 2024 既定の `unsafe_op_in_unsafe_fn` が担う。既定と
同じ値は `Cargo.toml` に書かない（`clippy.toml` と同じ「既定と違う値だけ書く」原則。門番が lint 行として
並ばない代わりに、`undocumented_unsafe_blocks` の根拠コメントがこの lint を名指しする）。

## モジュール構成

- **`mod.rs` を使わない**（`mod_module_files`）: サブモジュールを持つモジュールは、2018 エディション以降の
  スタイルで分割する。親モジュールはディレクトリと同階層の `foo.rs`（`foo/mod.rs` ではない）に置き、
  子モジュールを `foo/<child>.rs` に配置する。

  ```text
  src/foo.rs        ← 親モジュール（mod bar; を宣言）
  src/foo/bar.rs    ← 子モジュール
  ```

  例外: 統合テスト（`tests/`）の共通ヘルパは慣例どおり `tests/common/mod.rs` に置く（`common.rs` だと
  テストファイルとして扱われるため。この lint の検査対象外なのでそのまま置ける）。

- **モジュールは既定で非公開 + root ファサード**: 子モジュールは `mod`（非公開）とし、公開 API はクレート
  root（または親モジュール）の `pub use` で再エクスポートして公開パスを 1 本に揃える（同一型に
  `crate::Type` と `crate::module::Type` の 2 パスを作らない）。`pub mod` / `pub(crate) mod` はモジュール名が
  名前空間として意味を持つ場合のみ（例: `project::config` は入口を `project::config::load` と読ませて
  `style::load` と区別する。crate root 直下の非公開 module は crate 全体から到達できるため、garde カスタム
  バリデータを持つ `length` に `pub(crate)` は不要）。同名の型を 2 つ作って module 公開で回避しない —
  名前側を変えて衝突自体を無くす（例: `ConfigValidationError` / `StyleValidationError`。`Error` という
  素の名前を禁じる `error_impl_error` がこの片側を機械化する）。root facade へ
  載せるのは実際に名指しされる名前だけで、内部フィールド型としてしか現れない名前は再エクスポートしない
  （この 2 方向は rustc の `unreachable_pub` と `unnameable_types` が機械化している — 外から到達しない
  `pub` は狭め、公開シグネチャに現れるのに facade から名指しできない型は facade へ出すか宣言を狭める）。
  利用側は常に最浅の公開パスから import する。enum variant は import せず使用箇所で `Enum::Variant` と
  書く。テストモジュールの `use super::*` はイディオムどおり許容。crate 内の幅（無印 / `pub(super)` /
  `pub(in crate::<共通祖先>)` / `pub(crate)`）は実際の利用範囲に揃える — `unreachable_pub` は crate 外から
  到達しない `pub` しか見ないので人が揃える。利用者（再輸出先を含む）が宣言した module とその子孫だけなら
  無印（子孫は親の非公開項目に到達できる）、親の配下に閉じるなら `pub(super)`、共通祖先が親でも crate root
  でもないなら `pub(in crate::<共通祖先>)`、crate root まで広がるときだけ `pub(crate)` と書く（例:
  `typeset::lowering::layout_node::MathNode` は `typeset::boxing` と `typeset::lowering` が使うので
  `pub(in crate::typeset)`）。再輸出も利用に数える — 祖先が再輸出する孫以下の module・型は `pub(super)` では
  再輸出先まで届かない（E0364 / E0365）ので、再輸出先を含めた共通祖先で書く（例: `frontend::syntax::cst` の
  `kind` / `view` と `CstNode` / `CstElement` は `pub(in crate::frontend)`。親が再輸出する直接の子は `pub(super)` で足りる）。
  signature に現れる型は、その signature の幅が下限になる（`private_interfaces`）。最小幅は名前の grep
  （同名衝突で利用者を過大に数える）ではなく、無印にしてコンパイルエラーと lint が指す分だけ祖先側へ広げて求める。
- **分割の判断基準**: ファイルの肥大化を理由に分割する前に、本体コードと `#[cfg(test)] mod tests` の比率を
  確認する。行数の大半がインラインテストの場合は、テストはイディオムどおりその場に置いたままにし、分割
  しない。分割するのは**自己完結した本体コードの塊**が大きい場合に限る。
- **何を切り出すか**: エラー型 enum のように、ロジックを持たず他の private 内部に依存しない自己完結した
  塊を優先的に子モジュールへ切り出す。`Parser` 等の private フィールドに密結合したメソッド群は、可視性を
  緩めてまで無理に分割しない。
- **同一 module 内で inherent impl を分けない**（`multiple_inherent_impl`）: 1 つの型の `impl` ブロックを
  同じ module で 2 つに割ると、メソッドの探し先が字面から決まらない。ライフタイム引数の有無で分かれて
  いるだけなら名前付きの側（`impl<'a> Measurer<'a>`）へ寄せて 1 つにする。子モジュールへ切り出した impl は
  この lint の対象外（`clippy.toml` の `inherent-impl-lint-scope = "module"`。分けてよい境界は責務の境界で
  ある module で、ファイルはその物理的な代理にすぎない）なので、上の分割基準とは衝突しない
  （`typeset::boxing` と子 `math` / `text_run` は分かれたままでよい）。
- **ファイル分割は公開パスを動かす理由にならない**: ファイルは module の物理的な代理にすぎないので、
  切り出した型は親モジュールで `pub use <child>::<Type>;` して再エクスポートし、`crate::Type` /
  `crate::module::Type` のパスはそのままにする（例: `parser.rs` で `pub(in crate::frontend) use error::SyntaxError;`）。
  パスを変えるのは新しいモジュールパスのほうが利用側にとって名前が明確になるときで、そのときは利用箇所を
  書き換える（外部利用者はいないので、旧パスの温存は変更を見送る理由にならない）。

## 値と型の書き方

字面から意味が読めることを優先する（G1 のコードへの適用）。末尾の enum match の項・`clone` の要否・`itertools` と std の
使い分け・`derive_more` / `strum` / `Default` の derive と手書き impl の使い分けを除き lint が機械化している。

- `Rc` / `Arc` の複製は `Rc::clone(&x)` / `Arc::clone(&x)` と関連関数形で書く（`clone_on_ref_ptr`）。
  `x.clone()` は「参照カウントを増やしただけ」なのか「中身を deep copy した」のかが字面で区別できず、
  型宣言まで遡らないと読めない。`rc::Weak` / `sync::Weak` も対象。
- 共有する読み取り専用のバイト列は `Arc<[u8]>` で持ち、`Arc<Vec<u8>>` を作らない（`rc_buffer`。文字列なら
  `Arc<String>` ではなく `Arc<str>`）。`Arc<Vec<u8>>` は二重間接で、字面が「これから長さを変える」と読める。
  さらに実害があり、`Arc<[u8]>` から `Vec` へ移し替える時点でバイト列を丸ごと複製してしまう — 外部資源の
  seam（`ProjectSource::read_bytes`）が返す `Arc<[u8]>` は、最終消費点までその形のまま運ぶ。外部 crate の
  API が `Arc<[u8]>` を受け取らないときも型を戻さず、`Arc<dyn AsRef<[u8]> + Send + Sync>` へ unsize できる
  Sized な包み（例: `Arc` をもう 1 段包む）にして渡す。
- そのまま move すれば済む値を `clone()` しない（`redundant_clone`）。複製先も元もその後読まれないなら、
  複製は無駄なだけでなく「ここは所有権を分ける必要がある」という誤った合図を残す。nursery lint だが
  Known problems は **false-negative**（解析が保守的）なので、発火したら真陽性として直す。裏返すと
  **この lint が通っても「無駄な `clone` が無い」証明にはならない**ので、`clone` を書く判断そのものは人が
  やる。
- `Eq` を導出できる型に `PartialEq` だけを derive しない（`derive_partial_eq_without_eq`）。`PartialEq`
  止まりは「等価が部分的（`a == a` が成り立たない値がある）」という主張になるので、実際には全等価な型に
  付けると利用側が「NaN のような例外値があるのか」を判断できない。`PartialEq` 止まりで残るのは f32 / f64
  を持つ型と、型引数を持つ型（`NodeMap<T>`）だけ（そこでは lint が発火しない）。`Length` は sp（1/65536pt の整数）なので float を経由しない
  限りこの方針に乗る。derive の並びは `Debug, Clone, Copy, PartialEq, Eq, Hash` の順。
- 公開型には `Debug` を実装する（`missing_debug_implementations`）。derive で生バイト列が出力に載る型
  （登録済みファイル・フォント・画像）は手書きにして件数・長さだけを出す（`publication` /
  `project::memory` の `Debug`）。
- 借用を持つ型は `Foo<'_>` と書く（`elided_lifetimes_in_paths`）。`Foo` と書けると借用の有無が字面から消え、
  宣言まで遡らないと読めない。
- 型推論で足りる `as` は書かない（`trivial_casts`）。trait object から auto trait（`Send` / `Sync`）を落とす
  変換のように**外すとコンパイルが通らない**キャストで発火することがあり、そこだけ `#[expect]` + 理由で
  残す（`compiler::compile_failure`）。
- 個数の決まった繰り返しを `(0..n).map(|_| v)` と書かない（`map_with_unused_argument_over_ranges`）。range
  を使うと「添字を捨てている」ことが読み手の推論になるので、同じ値を並べるなら
  `std::iter::repeat_n(v, n)`、毎回作り直すなら `std::iter::repeat_with(|| …).take(n)` と書いて「n 個」を
  字面に出す。**クロージャに副作用があるときは `repeat_n` を使わない** — 値を 1 回だけ作って clone する形に
  変わるので、繰り返しそのものが目的のテスト（`tests/determinism.rs` の 32 回コンパイル）では意味が壊れる。
- `PathBuf` は `clone()` してから `push()` せず `join()` で組み立てる（`pathbuf_init_then_push`）。2 文に
  割ると「間で分岐するのか」と読めるうえ、絶対パスを push したときの上書き（`path_buf_push_overwrite`）と
  同じ形になる。既存の拡張子を置き換えるときは `set_extension` を使う。
  `project::config::resolved` の出力名は末尾のドット以降も名前の一部なので、
  `output_dir.join(format!("{name}.pdf"))` で拡張子を追加する（`report-v1.2` → `report-v1.2.pdf`）。
- イテレータ操作は **std で足りるなら std** で書く。std に同じ操作のメソッドがあるならそれを使い、`itertools` は
  std だと複数の操作の組み合わせ（中間コレクション・入れ子タプル・手書きの状態）で書くことになる操作に使う —
  `Itertools::join`（`collect::<Vec<_>>().join(..)`）や `izip!`（`((a, b), c)` の入れ子 `zip`）は、名前が操作の
  意味をそのまま表すのでこちらが読みやすい。lint では禁止しない（`itertools` の項目は意味を持った名前の操作で、
  std と重なるかは箇所ごとに判断する。`itertools` 自身が deprecated にした std 重複の項目だけは rustc の
  `deprecated` が拒む）。std 側が未安定の操作（`intersperse` 等）は `itertools` を使ってよく、安定化したら std へ
  移す（rustc の `unstable_name_collisions` 警告が合図）。
- trait 実装は **機械的な forwarding なら `derive_more`、網羅性が意味を持つ対応表なら手書きの match** に分ける。
  `Length` の `Neg` のように内側の型へそのまま委譲するだけの演算や、
  `InFile<E>` の `Display` のように 1 つの書式文字列で決まる実装は、手で書いても定型（必須ルール 1 の `return`
  を含む）が増えるだけで判断が何も入らないので derive に寄せる（derive が展開したコードは external macro
  として clippy の対象外なので、必須ルールとも衝突しない）。一方 enum から表示名への対応表に
  `#[derive(Display)]` + variant ごとの `#[display("…")]` は**使わない** — derive_more の `Display` は
  `#[display]` の無い unit variant を variant 名そのまま出力する仕様なので、variant を追加して属性を書き忘れても
  コンパイルが通り、`JapaneseMonospaceExtraBold` のような識別子がそのままユーザ向けの文言に出る。手書きの
  match なら網羅性検査が variant 追加を弾く（enum match の wildcard 判定で Yes になる「意味的な対応表」と
  同じ理由で、対応表は match に残す）。使う derive は Cargo.toml の features で必要なものだけに絞る。
- `Default` も同じ線引き — **全フィールドがそのフィールド型の `default()` / `None` だけなら `#[derive(Default)]`**、
  手書き `impl Default` は「非既定値のリテラルを持つ型」の印として残す（`MathBlockStyle` の `row_gap: Length::pt(3.0)`
  等）。読む側は derive か手書きかで「非既定値があるか」を全行見ずに判別できる。例外は型引数を持つ型で、derive は
  `T: Default` 境界を足してしまうので、フィールドが全部既定値でも手書きのまま（`NodeMap<T>`。`derivable_impls` も
  同じ理由で型引数のある型を対象外にする）。この形を `derivable_impls` が検出できない理由は「Clippy」節の
  「採用条件」（#767）。
- 固定集合 enum の **全 variant の列挙と、case 変換だけで決まる文字列化は `strum`** に寄せる。全 variant を
  宣言順に並べた列挙は `VariantArray` の `VARIANTS` を直接使う（手書きの配列は variant を足しても追記漏れが
  コンパイルを通る）。別名の定数は挟まない。
  snake_case の綴り（TOML キー・環境名）は `#[strum(serialize_all = "…")]` 付きの `IntoStaticStr` /
  `Display` から出す — 全 variant に一律で case 変換をかけるので、variant ごとの属性が無く書き忘れようがない
  （上の derive_more の問題に当たらない）。serde の `rename_all` と綴りを 2 箇所に持つことになるので、serde が
  strum の綴りを受理することをテストで固定する。`serialize_all` は 1 型に 1 つで、strum の文字列系 derive が
  共有する（1 型で 2 種類の case を derive することはできない）。使わないのは次の 2 つ。
  - variant ごとの `#[strum(serialize = "…")]` / `#[strum(to_string = "…")]`: derive_more の
    `#[display("…")]` と同じく、書き忘れが variant 名のまま通る。case 変換で導けない対応表は手書き match に残す
  - `EnumString`（`FromStr` の derive）: エラー型が汎用の `strum::ParseError` になり、受理する候補を列挙する
    診断を失う。`FromStr` は `VARIANTS` から find する手書きにする（`CounterName`）
- 数値リテラルの型サフィックスは `1u32` 形（`separated_literal_suffix`）。`1_u32` 形と混在させない。
- エスケープの要らない文字列を `r"…"` で書かない（`needless_raw_strings`）。raw string は「`\` や `"` を
  そのまま置いている」という合図なので、どちらも含まない文字列に付けると読み手へ嘘の合図を送る
  （`\section{…}` のようなコマンド列は raw のまま残す）。ハッシュの要否は `needless_raw_string_hashes` が
  見るので、2 つで「raw にするか」「`#` を付けるか」の両方が固定される。
- 識別子は ASCII で書く（`non_ascii_idents`）。テスト名も同じで、日本語は doc コメントとテストの assert・expect の
  文言に置き、名前には持ち込まない（実行時に出る文言は英語。`docs/error-handling.md`「診断の文言」）。

### enum match の wildcard 判定（lint ではなく人が守る）

enum を match するときは「入力 enum に variant を追加したら、この処理の判断を必ず見直すべきか」で wildcard
の可否を決める。

- **Yes なら wildcard を使わず全 variant を明示する**（同じ結果になる variant は `|` でまとめる）— enum 間・
  enum から値への意味的な対応表、parser / evaluator の dispatch、状態遷移、段間語彙の完全走査、新しい
  variant がアルゴリズムへ参加するかを必ず判断すべき分類がこれにあたり、明示しておくと variant 追加が
  見直すべき箇所でコンパイルエラーになる。
- **No なら wildcard を維持する** — ある variant だけを取り出す抽出・検索、明示された部分集合だけを判定する
  述語、許可リスト以外を同じ診断にする既定エラー、非対象値を変更せず通す pass-through、enum 自身の共通
  操作へ委譲する分岐では「新しい variant も既定へ入る」ことが処理の意味なので、網羅化すると意味が壊れる。

`clippy::wildcard_enum_match_arm` はこの Yes / No を区別できず両方を等しく報告するので有効化しない
（#402 / #426）。ガード付き arm と網羅性判定の関係に注意する（`Penalty { .. } if cond` のようなガード付き
arm は網羅性判定に参加しないので、同じ variant を wildcard 側の列挙にも書く。逆に
`Glue { breakable: true, .. }` のようなリテラルパターンは参加する）。

## 簡潔さ — 構造を足す前の判定

G1 の適用（字面から意味が読める）は、型・doc・整理を**足す**方向にしか働かない。2026 年 9 月の 1 か月で
Rust ソース（テスト込み）が 61k → 72k 行、手書き serde `Visitor` が 3 → 6、12 行以上の doc ブロックが
23 → 47 になり、機能でも可視性でもない増分は「読みやすさ」「診断のため」を名目に足された構造だった。この節はその歯止めで、lint は
判定できないので人が守る。可視性を利用範囲へ絞ること（「モジュール構成」）と診断の丁寧さ
（`docs/error-handling.md`）はこの節の対象**外**で、緩めない — 削るのは構造であって診断ではない。

判定は 1 つ — **足した構造に依存するコードが実在するか**。無ければ複雑さの純増なので、書かない・出さない。

### 整理 PR は「消したもの」を言えるときだけ

リファクタ・整理・「1 箇所にする」PR は、case・状態・型・検査・重複のどれを消したかを PR 本文
（「変更内容」）に書く。書けなければ、その PR は構造を動かしただけで簡素化ではない。機能追加・バグ修正・
診断の改善は別の目的を持つので、この判定の対象外。

- 通る: `HashMap` + 出現順の `Vec` + `unreachable!` を `BTreeMap` 1 つにする（#769。`unreachable!` と入れ物
  1 つを消した）。4 行の spec テーブルを 1 つの enum に畳む（#747。種別と規則の組み合わせの食い違いという状態を
  消した）。PNG / JPEG の縮小経路を 1 本にする（#776。重複を消した）
- 通らない: 「読みやすいので」型を分ける・module を切る・命名を揃えるだけで、消えた case・状態・型・検査が
  無い PR

### 新しい型は不変条件を運ぶときだけ

struct / enum / newtype を足してよいのは、その型があることで分岐・検査・`unreachable!` を省くコードが
**実在**するとき（例: `Failures<E>` は「空でない」を運び、`CompileFailure` は主診断の有無を検査しない）。
名前を付けたい・読みやすい・将来使うかもしれない、は根拠にならない。素の型・タプル・既存 enum の variant で
書く。

**診断のためでも例外なし**。診断の丁寧さ（文言にキー名や対象パスを載せる、`code` を意味で分ける）は保つが、
それを型で実現しない:

- 型不一致の文言にキー名を載せる → `#[serde(deserialize_with = "...")]` の関数 1 つ。newtype + 手書き
  `Visitor`（`Circa(bool)` の形）は不可
- 呼び元ごとに `code` / 文言を変える → 既存エラー enum の variant か引数の値。呼び元の種別だけを運ぶ enum は
  不可。値から `code` を引くために `Diagnostic` を手書きすること（`docs/error-handling.md`「エラー型の定義」）と、
  そのキーを専用の型にすることは別の判定で、手書きが要ることはキーの型の根拠にならない。元の enum 自身が
  不変条件を運ばないなら、その部分集合で `unreachable!` を除くだけの enum も、除かれる分岐が元の enum から
  生じたものなので不変条件に数えない
- 診断に載せる値の組が要るなら、それは既存エラー型の**フィールド**として持つ

### コメントは「正しさの根拠 / 不変条件」を数行

必須ルール 4 は doc の**有無**を検査する。長さと中身は人が見る。doc も `//` 行コメントも、書くのは名前・型・
本体から読めない、**今のコードについて成り立つこと** — 上流のどの保証に依存するか・何を保証するか・この形で
正しい理由（`expect` / `unreachable!` / `SAFETY` の根拠と同じ種類）・外部仕様との対応（CSL の変数区分、
Unicode の文字名）。doc はこれに何をするか 1 行を足す。どれも今のコードと突き合わせて確かめられ、コードと
一緒に変わる。

書かないもの:

- 本体の言い換え・手順の実況・呼び出し関係の列挙（rustdoc と LSP が出す）
- 他の doc との重複（module の `//!` や呼び先の doc に書いてあることの再掲）
- テスト名・assert 文言の言い換え
- 選択の理由（なぜこの形・この置き場を選んだか、採らなかった選択肢）と経緯（「旧実装では」「#NNN で移設」）
  — issue と PR が持つ。残す価値のある判断は正典（言語は `docs/language-design.md` の判断事例、境界は
  `docs/architecture.md`）へ書く。覆されると困る判断はコメントではなくテストか型で固定する（テストが落ちれば
  commit → PR → issue へ辿れる）
- 自リポの issue 番号 — 引く先の選択の理由をコードに書かないので、番号を添える文も無い。番号だけを機能名の
  代わりに使う（「下端揃え（#169）」）のも同じく書かない

数行を超えたら、今のコードについて成り立つこと以外が混じっていないか見直す。

## エラーハンドリング・バリデーション

正典は `docs/error-handling.md` — エラー型の定義・バリアント追加・診断（code / help / label / related）の
設計・ソース位置付与・集約・warning・garde バリデーションはすべてそちらに従う（要約は `CLAUDE.md`）。
本書が持つのは lint が機械化している書き方だけ。

- `map_err(|_| ...)` で元のエラーを黙って捨てない（`map_err_ignore`）。低水準の cause は leaf diagnostic の
  `#[source]` に入れて包み、`ParseFloatError` のように値を持たず本当に捨ててよい場合は `let ... else` /
  `ok_or_else` で書く（捨てていることが字面に出る形にする）。
- `Result` を `.ok()` で捨てない（`unused_result_ok`）。無視してよい失敗なら `let _ = f();` と書いて捨てて
  いること自体を字面に出す。値が要る場合は `.ok()` のまま `?` / `unwrap_or` へ繋げてよく、この lint は
  結果を使わない場合だけ発火する。
- 診断 enum が大きいこと（`result_large_err`）は workspace の allow で畳んである。miette の位置情報を運ぶ
  以上どの診断も大きくなり、これは「thiserror + miette の富んだ診断を採る」という**種類**の判断 1 個の
  帰結だから（P10 の判定テストと同型）。逆に `cast_*` 系・`too_many_arguments`・`ref_option` は箇所ごとに
  根拠が違うので per-site の `#[expect]` のまま。
- `println!` / `eprintln!` はどの crate でも使わない（`print_stdout` / `print_stderr`。`#[expect]` で開けた
  箇所は無い）。ライブラリ 2 crate は人へ伝えたいことを診断（miette）か tracing に載せる。CLI（`seiran`）の
  表示はユーザーへ届ける成果物だが、`eprintln!` は stderr へ書けないと panic するので、warning と成功サマリは
  `reporting`、主診断は `termination::Outcome::report` が `io::stderr()` へ直接書き、書き込み失敗は捨てる。
  stdout はフォント調査サブコマンドの一覧だけが使い、`subcommand::listing::emit` の書き出し 1 関数を通す
  （`io::stdout()` は `main.rs` が渡す）。
- 決定性が要る場所で `HashMap` / `HashSet` を `for` 反復しない（`iter_over_hash_type`）。`RandomState` の
  反復順はプロセスごとに変わるので、出力順・採番順・配列添字にすると成果物が非決定になる。`BTreeMap` を
  使うか、キーで `sort` した `Vec` に落としてから反復する。この lint が見るのは `for` だけなので
  `values().sum()` のような順序非依存の集計は発火しない — 逃げ道として使うのではなく、「順序に依存して
  いない」と言い切れるときだけそう書く。

## Clippy

### 役割分担

**lint の採用根拠の正典は root `Cargo.toml`** — `[workspace.lints.clippy]` / `[workspace.lints.rust]` /
`[workspace.lints.rustdoc]` / `[workspace.lints.cargo]`（各クレートは `lints.workspace = true` で 4 テーブルとも
継承）に 1 lint = 1 行の根拠コメントが付いていて、節見出しが下の目的に対応する。rustdoc テーブルは `cargo doc` を
回して初めて効き、cargo テーブルは rustc の `-D warnings` で落ちないので、CI がそれぞれの形を持つ（「運用」節）。
lint の増減と根拠の更新が同じ diff に閉じるように、個々の lint の理由は `Cargo.toml` のコメントに書き、1 行で言い切れない lint の**書き方**は本書の規約各節に置く（1 行で
足りる lint は根拠コメントが書き方を兼ねる）。`CLAUDE.md` の Clippy 節は運用（CI の形・抑制の作法）だけを持つ。

**lint 側の設定値は root `clippy.toml`** — 置くのは**既定と違う値だけ**で、既定どおり維持するノブは書かない
（差分＝意図として読める形を保ち、既定値の複製で upstream の既定変更に追随する二重帳簿を作らないため。
ノブ 113 個の全数棚卸しと維持判断の記録は #473 が持つ）。

| ノブ                                | 値           | 根拠                                                                                                                     |
| ----------------------------------- | ------------ | ------------------------------------------------------------------------------------------------------------------------ |
| `absolute-paths-max-segments`       | `3`          | use 規約の最終防衛線（末尾の enum variant / 関連関数を数えない）                                                         |
| `allow-mixed-uninlined-format-args` | `false`      | `format!("{} {x}", y)` の混在形を禁じ、`uninlined_format_args` を全面に効かせる                                          |
| `allow-panic-in-tests`              | `true`       | テストの `panic!` は許容（`allow-unwrap-in-tests` と同じ扱い）                                                           |
| `allow-unwrap-in-tests`             | `true`       | テストの `unwrap` は許容                                                                                                 |
| `avoid-breaking-exported-api`       | `false`      | 既定 true は crates.io 公開 crate 向け。非公開 workspace なので公開項目の穴を閉じる                                      |
| `inherent-impl-lint-scope`          | `"module"`   | `multiple_inherent_impl` を同一 module 内に限る（既定 `crate` は子 module へ切り出した impl どうしも衝突させる）         |
| `module-item-order-groupings`       | 3 群         | `mod` → `use` → その他の項目（use 規約の並び。その他の項目どうしの順序は 1 群にまとめて問わない）                        |
| `source-item-ordering`              | `["module"]` | `arbitrary_source_item_ordering` を module 直下の並びに限る（既定は enum・struct・impl・trait の中身の名前順も強制する） |
| `upper-case-acronyms-aggressive`    | `true`       | `HTTPResponse` 形も `HttpResponse` に固定する                                                                            |

`avoid-breaking-exported-api = false` の帰結として `rc_mutex` / `needless_pass_by_ref_mut` / `ref_option` /
`unused_self` / `wrong_self_convention` 等が公開項目にも効く。逆に `check-private-items` は既定の false を
維持しているので、`unnecessary_safety_doc` / `missing_safety_doc` は公開項目しか検査しない（非公開関数へ
`# Panics` を強いると `.expect("なぜ落ちないか")` の根拠と二重帳簿になるため）。

### 有効化の目的（節見出し）

`Cargo.toml` の節見出しは **lint を有効化する目的**で、目的に載らない lint は採らない。先頭の
「有効化しないもの」だけは目的ではなく、group や既定が付ける warn を個別に落とす allow の置き場。

| 目的                      | 何を守るか                                                                  | 例                                                                  |
| ------------------------- | --------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| 規約の機械化              | 名指しの規約（必須ルール / use 規約 / モジュール構成 / テスト）を機械に守らせる | `implicit_return` / `missing_docs*` / `mod_module_files` / SAFETY 族 |
| 字面に意味（G1 の読み側） | 字面から意味が一意に取れる                                                  | `clone_on_ref_ptr` / `map_err_ignore` / `elided_lifetimes_in_paths` |
| 表記の固定（G1 の書き側） | 同じ意味を 2 通りに書かない                                                 | `separated_literal_suffix` / `pub_without_shorthand`                |
| 決定性                    | 成果物のバイト再現性を壊すものを拒む                                        | `iter_over_hash_type` / `float_cmp_const`                           |
| crate の責務境界          | プロセス境界の効果（終了・表示）は CLI の決まった経路だけが持つ             | `exit` / `print_stdout`                                             |
| 誤りの検出                | 取り違え・バグ源になる形を拒む                                              | `rc_mutex` / `unit_bindings`                                        |
| 残骸を残さない            | 死んだコード・デバッグ残りを残さない                                        | `dbg_macro` / `unused_macro_rules`                                  |
| nursery                   | group が未安定なので目的別に散らさず 1 節に集める（目的は各行の根拠コメント） | `redundant_clone` / `fallible_impl_from`                            |

1 つの lint が 2 つの目的に載ることはある（`non_ascii_idents` は「値と型の書き方」の規約表にもある）。置き場の
規則は 1 つ — **根拠コメントが名指しの規約を引くなら「規約の機械化」、それ以外はコメント自身の目的の節**。
コメントの参照先は字面で決まるので判定に迷わない。「本書に書き方の記述があるか」を規則にしないのは、本書が
書き方を持つのは 1 行で言い切れない lint だけで（残りは `Cargo.toml` の根拠コメントが書き方を兼ねる）、
その線引きが lint の目的とは無関係だから。

### 採用条件

目的は「なぜ有効化するか」で、これとは別に「どう選んだか」の条件がある。選定の履歴であって lint を守る理由
ではないので、`Cargo.toml` の見出しには出さない。

- 発火 0 件で規約と整合する lint は無料の再発防止として採る。0 件は lint 単位で実測する（手順は「運用」節）
- 2 通り書ける形は現行スタイル側（0 件の側）に固定する
- nursery は Known problems を理解した lint だけを 1 件ずつ、根拠コメント付きで採る
- **発火 0 件は「規約が lint の検出形を外している」場合もある** — `derivable_impls`（`clippy::all` で deny）は本体が
  末尾式 `Self { .. }` のときだけ発火し、必須ルール 1 の `return Self { .. };` 形では沈黙する（`needless_return` を
  allow にしている裏返し。#767 の変更前、まだ手書きだった `HyperrefStyle` の本体を末尾式に変えると 1 件発火し、
  `return` 形へ戻すと 0 件になることを確認）。この盲点は lint で埋めず、全フィールドが `default()` / `None` だけの
  `Default` は `#[derive(Default)]` にし、手書き `impl Default` に非既定値があることを人が確認する（「値と型の書き方」節）

`clippy::all` が deny、`pedantic` が warn で、group を個別 lint が上書きする（group は priority -1、個別は
既定の 0）。

lint が**発火＝提案に従う**とは限らない — `suboptimal_flops`（float の `a * b + c`）/ `imprecise_flops`
（`(1 + x).ln()` / `x.exp() - 1` / `x.powf(1.0 / 3.0)`）は「float の合成演算をここで書いた」ことの通知として
有効化してあり、採否は箇所ごとに決める（項を累積して精度が効くなら提案の `mul_add` / `ln_1p` / `exp_m1` /
`cbrt` を採る・値が一度動くので golden の承認込み／1 項で定数畳み込みや可読性が勝つなら積へ名前を付けて式
から乗算を外す（`typeset` の `HYPHEN_DEMERIT`）／どちらでもないなら `#[expect]` + 根拠）。`imprecise_flops`
の提案は桁落ちを避ける側なので採るのが既定。`mul_add` は IEEE の単一丸めで `a * b + c` と同じく決定的な
ので、採用の代償は移行時に値が一度動くことと、非 FMA ターゲットでの libm fallback だけ。

採らないと決めた lint の理由は 4 つの issue に分かれて記録がある（いずれも恒久不採用と、条件が変われば
再検討するものを分けてある）— clippy の初回処分（restriction / nursery のカタログ）は #402、rustc 側は #421、
clippy の未処分 84 lint と `clippy.toml` のノブ・rustdoc lint は #473、rustdoc lint 2 種の撤回と採用基準に
矛盾する処分 4 件の是正（第 3 次の全数 sweep で未処分 0 を確認）は #482。

### 運用

- CI と pre-commit フック（tracked の `.git-hooks/pre-commit`。`git config core.hooksPath .git-hooks` で有効化）は
  `CARGO_BUILD_WARNINGS=deny cargo clippy --all-targets --all-features -- -D warnings` で走る。warn レベルの
  指摘もそこでビルド失敗になるため、素の `cargo clippy` ではなくこの形で確認する。cargo lint
  （`[workspace.lints.cargo]`）は manifest を読む cargo 自身が出すので rustc に渡す `-D warnings` では落ちず、
  `CARGO_BUILD_WARNINGS=deny`（`build.warnings`）が落とす。`.cargo/config.toml` に置かないのは、手元の
  `cargo build` / `run` まで作業途中の warning で止めないため。
- root の `cargo clippy` / `test` / `doc` は `default-members`（製品 3 crate）だけを対象にし、fuzz crate
  `seiran-fuzz` を含まない。その lint は CI が `cargo clippy -p seiran-fuzz --all-targets -- -D warnings` で別に
  回す（同じく `CARGO_BUILD_WARNINGS=deny` 付き。pre-commit には入れていない。libFuzzer の C++ ビルドが毎コミットに乗るため）。
- テストは CI・pre-commit とも `cargo test --all-features` で走る。`--all-targets` を付けると cargo の仕様で
  **doctest が外れる**（benches / examples は存在しないので、外した差分は doctest が加わることだけ）。
- **rustdoc lint（`[workspace.lints.rustdoc]`）は `cargo doc` を回して初めて効く**。CI は
  `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items --all-features` で走る（#474）。
  `--document-private-items` が doc build の正典で、非公開項目にも doc を書かせる規約（`missing_docs_in_private_items`）の
  帰結。この形を外すと、公開項目の doc から非公開項目を指すリンク（`private_intra_doc_links` = allow）が warn になる。
  pre-commit には入れていない（毎コミットの doc ビルドは重い）。
- **抑制は `#[expect(...)]` + `reason = "..."` だけ**（`allow_attributes` / `allow_attributes_without_reason`）。
  `allow` は抑制対象が消えても黙って残るが、`expect` なら rustc の `unfulfilled_lint_expectations` が
  「効いていない抑制」を落とすので、**有効化されていない lint を抑制しない**・**抑制対象が消えたら属性も
  消す**が機械的に守られる。`reason` には「なぜ許してよいか」＝上流のどの保証・どの設計判断が根拠かを
  書き、lint 名の言い換え（`reason = "truncation を許す"`）は書かない。根拠が言えない属性は書き足さずに
  直す（`dead_code` は本当に未使用なら削除する）。
- 本体ビルドでだけ発火する lint（`#[cfg(test)] mod tests` だけが使う項目に対する `dead_code` /
  `unused_imports`）は `#[cfg_attr(not(test), expect(...))]` と書く。素の `#[expect]` はテストビルドで充足
  せず `unfulfilled_lint_expectations` に落ちるため、`allow` へ戻すのではなく「本体ビルドでだけ抑制する」
  ことを字面に出す。
- **新しい lint の 0 件は lint 単位で実測する**。
  `cargo clippy --all-targets --all-features --message-format=json -- -W clippy::<name>` を回し、診断コード
  （`message.code.code`）で数える。短縮フォーマットの grep は出力に lint 名を含まないため全件 0 に見える
  （この偽陰性で 14 件が隠れた実例がある）。cargo lint は `-W` で渡せないので、table に足して
  `cargo check --workspace --all-targets --all-features` を回す（各発火に `cargo::<name>` の note が付くので、その行を数える）。

## テスト

- テスト用入力: `tests/text/`（`text.sei` / `equation.sei` / `table.sei` / `theorem.sei` など機能別の `.sei`
  ファイル群）、フォント・CSL: `tools/fetch-test-assets.sh` が `vendor/fonts/` / `vendor/csl/` へ取得するピン留め資産
  （ユーザローカルの `fonts/` / `config/` はテストから参照されない）。
- AAA パターンで記述し、3 段は空行で分ける。`// Arrange` / `// Act` / `// Assert` のラベルは書かない —
  区切りは空行で見えるのでラベルは構造の実況になり、付けるかをテストごとに判断する規則も要らなくなる。
  段に「なぜ」（何を変えて何と比べるか等）があれば普通の `//` コメントで書く。テスト名に `test_` 接頭辞は
  付けない（`redundant_test_prefix`）— 何を検証するかだけを書く。
- **共有ヘルパ**: 3 つ以上の test module が同じヘルパを必要としたら、各 module へ複製せず `#[cfg(test)]`
  で閉じた `test_support` module に切り出して 1 箇所に集める（現在は `frontend` / `frontend::evaluator` /
  `semantics::analyze` / `semantics::citation` / `typeset` / `typeset::lowering` /
  `typeset::boxing::break_lines` / `publication` / `compiler` の 9 つ）。本番の入口を注入して通すヘルパも、値をコンストラクタで組み立てるだけの fixture も
  同じ名前にする — 1 つの module に両方が載りうるので、module 名で役割を分けない。切り出し先は
  「そのヘルパが組み立てる値・注入する本番の仕組みを持つ module」で、呼び出し側は `test_support::parse(...)`
  のように module 経由で呼ぶ。
  crate 外の統合テスト（`tests/`）も使うヘルパだけは例外で、`#[cfg(test)]` では閉じられないので
  `#[doc(hidden)] pub mod` として root facade に載せる（`project::config::test_support` →
  `seiran_compiler::test_support`）。
- **入力読込系はパースと検証を I/O から切り離してテストする**: 設定・文献を読む module（`project::config` /
  `style` / `semantics::citation::references`）の入口は資源取得の薄いラッパに保ち、パース（文字列 → 構造体。
  `parse_config` / `style::parse` / `parse_references`）と検証（構造体 → `Result`。`validate_and_convert` / `validate_values`）を内部関数に
  切り出して、テストはそちらへ当てる。入口を通すテストは `MemoryProjectSource` で実ファイルに触れずに書き、
  `tempfile` は実ファイルシステムでしか起きない事象を確かめるときだけ使う。
- test module も本体と同じ use 規約に従う（必須ルール 3）。親の被テスト項目を `use super::*` /
  `use super::Item` で取り込むのは許容だが、それ以外は `crate::` 起点で import する。
- テストコードでは `unwrap` / `expect` / `panic!` を許容する（`unwrap_used` / `panic` は `clippy.toml` の
  `allow-unwrap-in-tests` / `allow-panic-in-tests` で対象外、`expect_used` は無効なので、いずれも属性は
  付けない）。`expect` のメッセージは日本語で期待を書く（例: `"一時ファイルを作成できるはず"`）。ただし
  `tests/` から使うヘルパは cfg(test) の外なので `unwrap_used` / `panic` が効く（本体と同じく `.expect()` +
  根拠。エラー内容の整形が必要で `.expect()` の Debug では足りない箇所だけ
  `#[expect(clippy::panic, reason = ...)]`）。`unwrap_in_result` だけは例外で `allow-*-in-tests` 相当の設定を
  持たず `#[cfg(test)]` の中でも発火するので、`Result` / `Option` を返すテストヘルパで返り値と同じ型
  ファミリを `unwrap` したら `#[expect(clippy::unwrap_in_result, reason = ...)]` を付ける
  （`frontend::evaluator::environment::table` の `eval_table` / `project::config` の
  `run_validate_with_serif_extra`）。
- **検証手段の使い分け（proptest / fuzz / golden）**: 新しい検査を足すときは期待結果の言い方で選ぶ。
  入力と期待結果の関係が言える（妥当な構文の受理、必須引数を削ったときの診断、採番・`Length` の性質）→ proptest
  か通常テスト（通常 CI で回す）。期待結果は言えず「壊れない・不変条件を保つ」だけが言え、生成規則で想定し切れない
  組み合わせを探したい → coverage-guided fuzz（`fuzz/`。手動・定期で回し、pre-commit・全 PR の必須チェックには
  しない）。具体的な出力・診断を固定する → golden・通常テスト。
  - fuzz の失敗は panic・abort・stack overflow・不変条件の破れ・資源予算の超過だけ。変異後の入力は seed が正常例でも
    正常とは限らないので、受理・拒否を断言しない（成功と通常の診断の両方を許す）。壊れないことを意味や組版結果の
    正しさの証明に使わない
  - frontend の出力の不変条件の定義は `frontend::syntax::preservation` と `frontend::hir_invariants::parse_checked` の
    1 箇所（エラー時の診断ラベルの範囲だけは `frontend::fuzzing`）で、proptest・fixture のテストと fuzz 入口が同じ関数を呼ぶ。新しい不変条件はそこへ足し、両方に効かせる。
    proptest と fuzz が同じ性質を異なる入力探索で確かめる重なりは意図したもので、fuzz の導入を理由に proptest を
    消さない
  - 正常な seed を用意しただけで評価段まで探索できたとはみなさない。到達段を数えて確かめる（`fuzz/README.md`）
  - fuzz の発見は入力を最小化し、修正時に期待結果を明記した通常の回帰テストへ残す。一般化できる性質が見つかったら
    proptest の追加・生成規則の改善も検討する。実行・再現・最小化・corpus の手順は `fuzz/README.md`
- **golden テスト・組版変更の検証**: レイアウトダンプ golden（`crates/seiran-compiler/src/compiler/golden.rs`）と
  PDF バイト比較の使い分け、前提資産の取得（初回は `tools/fetch-test-assets.sh` を 1 度実行）、golden の
  候補レビュー・承認、新機能へのテスト追加は `verify-typesetting` skill を参照する。
