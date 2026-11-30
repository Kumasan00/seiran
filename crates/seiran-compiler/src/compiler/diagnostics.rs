//! 診断（miette diagnostic）出力の golden スナップショット回帰テスト
//!
//! 幅と色を固定して診断をテキスト化し、insta のスナップショット `tests/golden_diagnostics/<name>.snap` と比較する。
//! 外部資源の read error を `#[source]` に載せる診断の cause 行は `MemoryProjectSource` の文言で、実 adapter の
//! 挙動は `project::filesystem` の単体テストが見る。

use std::{
  fs,
  path::{Path, PathBuf},
};

use insta::{Settings, assert_snapshot};
use miette::{Diagnostic, GraphicalReportHandler, GraphicalTheme};

use crate::{
  compiler::{
    Compilation, CompileFailure,
    test_support::{self, TestProject},
  },
  frontend::MAX_NESTING_DEPTH,
  project::{self, MemoryProjectSource, PathResolver, ProjectPath},
  style,
};

/// diagnostic golden のスナップショットを置くディレクトリ（`crates/seiran-compiler/tests/golden_diagnostics`）を返す。
fn diagnostic_golden_dir() -> PathBuf { return Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden_diagnostics"); }

/// 診断を固定幅・色なしのテキストへレンダリングする。
fn render_diagnostic(report: &miette::Report) -> String {
  let mut rendered = String::new();
  let handler = GraphicalReportHandler::new_themed(GraphicalTheme::unicode_nocolor()).with_width(100);
  handler.render_report(&mut rendered, report.as_ref()).expect("diagnostic のレンダリング");
  return rendered;
}

/// `code` が一致する警告を集める（fixture の設定が出す他段の警告を数えないため）。
fn warnings_with_code<'a>(compilation: &'a Compilation, code: &str) -> Vec<&'a (dyn Diagnostic + 'static)> {
  return compilation
    .warnings
    .iter()
    .filter(|warning| return warning.code().is_some_and(|found| return found.to_string() == code))
    .collect();
}

/// `code` が一致する警告を [`render_diagnostic`] と同じ設定で描画し、空行 1 つで連結する。
fn render_warnings(compilation: &Compilation, code: &str) -> String {
  let handler = GraphicalReportHandler::new_themed(GraphicalTheme::unicode_nocolor()).with_width(100);
  let mut rendered = Vec::new();
  for warning in warnings_with_code(compilation, code) {
    let mut text = String::new();
    handler.render_report(&mut text, warning).expect("diagnostic のレンダリング");
    rendered.push(text);
  }
  return rendered.join("\n");
}

/// 全警告のメッセージ（失敗時の手がかり）
fn all_messages(compilation: &Compilation) -> Vec<String> {
  return compilation.warnings.iter().map(ToString::to_string).collect();
}

/// ワークスペース相対パスの fixture 本文を読む
fn fixture_text(path: &str) -> String {
  let full = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path);
  return fs::read_to_string(&full).unwrap_or_else(|error| panic!("{} を読めるはず: {error}", full.display()));
}

/// `warning` の唯一のラベルが `source` 内の `needle` の開始位置を長さ 0 で指し、本文が添えられていることを確かめる
fn assert_points_at(warning: &dyn Diagnostic, source: &str, needle: &str) {
  let labels: Vec<_> = warning.labels().expect("ソース位置のラベルを持つはず").collect();
  assert_eq!(labels.len(), 1, "ラベルは 1 つのはず: {labels:?}");
  assert_eq!(
    labels[0].offset(),
    source.find(needle).expect("fixture に含まれるはず"),
    "{needle} の開始を指すはず"
  );
  assert_eq!(labels[0].len(), 0, "ラベルは要素の開始位置に長さ 0 で置くはず");
  assert!(warning.source_code().is_some(), "帰属するソースの本文を添えるはず");
}

/// レンダリング済み診断テキストを `tests/golden_diagnostics/<name>.snap` と比較する。
fn assert_matches_golden(name: &str, rendered: &str) {
  assert_english_prose(rendered);
  let _snapshots = test_support::lock_snapshots();
  let mut settings = Settings::clone_current();
  settings.set_snapshot_path("../../tests/golden_diagnostics");
  settings.set_prepend_module_to_snapshot(false);
  settings.bind(|| assert_snapshot!(name, rendered));
}

/// 描画した診断の説明文（本文・ラベル・help・cause）に日本語の地の文が残っていないことを確かめる。
///
/// 入力の引用（スニペットのソース行・見出しのファイル名・説明文中のバッククォートで囲んだ範囲）は入力どおりなので
/// 検査しない。ラベル行は `── ` より後ろのラベル文だけを見る。miette は引用の途中でも折り返すので、バッククォートの
/// 開閉は説明文の行をまたいで数える。仮名・漢字・CJK の句読点・全角形を日本語の地の文の印とする。
fn assert_english_prose(rendered: &str) {
  let is_japanese_mark = |ch: char| {
    return matches!(ch, '\u{3000}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}' | '\u{FF00}'..='\u{FFEF}');
  };
  let mut quoted = false;
  for line in rendered.lines() {
    let trimmed = line.trim_start();
    let is_source_line = trimmed.split_once(" │").is_some_and(|(number, _)| {
      return !number.is_empty() && number.chars().all(|ch| return ch.is_ascii_digit());
    });
    if is_source_line || trimmed.starts_with("╭─[") {
      continue;
    }
    let prose = if trimmed.starts_with('·') {
      line.rsplit_once("── ").map_or("", |(_, label)| return label)
    } else {
      line
    };
    for ch in prose.chars() {
      if ch == '`' {
        quoted = !quoted;
      } else {
        assert!(quoted || !is_japanese_mark(ch), "診断の説明文に日本語が残っている: {line}");
      }
    }
  }
}

#[test]
#[should_panic(expected = "診断の説明文に日本語が残っている")]
fn english_prose_rejects_japanese_help() {
  assert_english_prose("  × unknown command `\\x`\n  help: コマンド名を確認してください\n");
}

#[test]
#[should_panic(expected = "診断の説明文に日本語が残っている")]
fn english_prose_rejects_japanese_label() { assert_english_prose("   ·          ╰── ここです\n"); }

#[test]
#[should_panic(expected = "診断の説明文に日本語が残っている")]
fn english_prose_rejects_kanji_only_help() {
  assert_english_prose("  × unknown command `\\x`\n  help: 命令名確認\n");
}

#[test]
fn english_prose_skips_quote_wrapped_across_lines() {
  assert_english_prose("  × failed to read image file `./図版/\n  │ 未作成.png`\n");
}

#[test]
fn english_prose_accepts_japanese_source_and_file_name() {
  assert_english_prose(
    "  × unknown command `\\boldd`\n   ╭─[tests/text/日本語の原稿.sei:3:1]\n 3 │ 日本語の段落。\\boldd{強調}\n   ·        ╰── unknown command\n",
  );
}

/// `sources` だけを差し替えた fixture を `compile` し、`Err` になった [`CompileFailure`] を返す
/// （成功した場合はテスト自体を失敗させる）。
fn compile_err(sources: &[&str]) -> CompileFailure {
  return TestProject::builder().sources(sources).build().compile_err();
}

/// 本文用の `[[font_configs.<font_type>]]` の先頭の候補の `variation_axes` を、フォントが持たない軸 1 つで置き換える。
fn set_unknown_variation_axis(table: &mut toml::value::Table, font_type: &str) {
  let font_configs = table
    .get_mut("font_configs")
    .and_then(|value| return value.as_table_mut())
    .expect("fixture config.toml は [font_configs.*] を持つはず");
  let entry = font_configs
    .get_mut(font_type)
    .and_then(|value| return value.as_array_mut())
    .and_then(|candidates| return candidates.first_mut())
    .and_then(|value| return value.as_table_mut())
    .unwrap_or_else(|| panic!("fixture config.toml は [[font_configs.{font_type}]] を持つはず"));
  let mut axis = toml::value::Table::new();
  axis.insert("name".to_string(), toml::Value::String("zzzz".to_string()));
  axis.insert("value".to_string(), toml::Value::Float(0.0));
  entry.insert("variation_axes".to_string(), toml::Value::Array(vec![toml::Value::Table(axis)]));
}

/// 失敗の診断をユーザーが見る形（`into_report`）でレンダリングする。
fn render_failure(failure: CompileFailure) -> String { return render_diagnostic(&failure.into_report()); }

/// 失敗が持つ診断の `code` を主診断から順に並べる。
fn codes(failure: &CompileFailure) -> Vec<String> {
  return failure
    .diagnostics()
    .map(|diagnostic| return diagnostic.code().expect("leaf 診断は code を持つはず").to_string())
    .collect();
}

#[test]
fn diagnostic_unknown_command() {
  // P6（未知は拒否）の未知コマンドエラー
  let failure = compile_err(&["tests/text/diagnostics/unknown_command.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unknown_command".to_string()]);
  assert_matches_golden("unknown_command", &render_failure(failure));
}

#[test]
fn diagnostic_appendix_without_title() {
  // LaTeX の宣言形の `\appendix` は必須引数の不足になる
  let failure = compile_err(&["tests/text/diagnostics/appendix_without_title.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::missing_command_argument".to_string()]);
  assert_matches_golden("appendix_without_title", &render_failure(failure));
}

#[test]
fn diagnostic_heading_after_appendix_across_sources() {
  // 最初の付録（a）と付録の後ろの章（b）が別ソース。付録の位置は a の本文付きの関連診断で示す
  let failure = compile_err(&[
    "tests/text/diagnostics/heading_after_appendix_a.sei",
    "tests/text/diagnostics/heading_after_appendix_b.sei",
  ]);

  assert_eq!(codes(&failure), vec!["semantics::heading_after_appendix".to_string()]);
  let rendered = render_failure(failure);
  assert!(rendered.contains("heading_after_appendix_a.sei"), "最初の付録のソースも示すはず: {rendered}");
  assert_matches_golden("heading_after_appendix_across_sources", &rendered);
}

#[test]
fn diagnostic_heading_after_appendix() {
  let failure = compile_err(&["tests/text/diagnostics/heading_after_appendix.sei"]);

  assert_eq!(codes(&failure), vec!["semantics::heading_after_appendix".to_string()]);
  assert_matches_golden("heading_after_appendix", &render_failure(failure));
}

#[test]
fn diagnostic_extra_command_argument() {
  // P2: 必須引数の個数は固定なので、余分な必須引数はコマンド名つきで拒否する
  let failure = compile_err(&["tests/text/diagnostics/extra_command_argument.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::extra_command_argument".to_string()]);
  assert_matches_golden("extra_command_argument", &render_failure(failure));
}

#[test]
fn diagnostic_extra_environment_argument() {
  // P2: 必須引数を取らない環境の `\begin{name}` に続く `{...}` は環境名つきで拒否する
  let failure = compile_err(&["tests/text/diagnostics/extra_environment_argument.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::extra_environment_argument".to_string()]);
  assert_matches_golden("extra_environment_argument", &render_failure(failure));
}

#[test]
fn diagnostic_unknown_opt_arg_key() {
  // P6: 環境内コマンドの宣言に無いキーは、受け付けるキーの一覧つきで拒否する
  let failure = compile_err(&["tests/text/diagnostics/unknown_opt_arg_key.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unknown_opt_arg_key".to_string()]);
  assert_matches_golden("unknown_opt_arg_key", &render_failure(failure));
}

#[test]
fn diagnostic_table_separator_on_frame_boundary() {
  // G1: 枠罫の持ち場（ヘッダ直後）への separator は同じ境界への 2 通りの書き方になるので拒否する
  let failure = compile_err(&["tests/text/diagnostics/table_separator_on_frame_boundary.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::table_separator_on_frame_boundary".to_string()]);
  assert_matches_golden("table_separator_on_frame_boundary", &render_failure(failure));
}

#[test]
fn diagnostic_table_decimal_cell() {
  // 裸の数字列は数値の 2 つ目の綴りになるので拒否し、\num での書き方を案内する
  let failure = compile_err(&["tests/text/diagnostics/table_decimal_cell.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::table_decimal_cell".to_string()]);
  assert_matches_golden("table_decimal_cell", &render_failure(failure));
}

#[test]
fn diagnostic_table_rule_below_on_frame_boundary() {
  // G1: 表の最後の行の下は枠罫の持ち場なので、部分罫を重ねない
  let failure = compile_err(&["tests/text/diagnostics/table_rule_below_on_frame_boundary.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::table_rule_below_on_frame_boundary".to_string()]);
  assert_matches_golden("table_rule_below_on_frame_boundary", &render_failure(failure));
}

#[test]
fn diagnostic_table_rule_below_with_separator() {
  // G1: 同じ境界に全幅の区切りと部分罫を重ねない
  let failure = compile_err(&["tests/text/diagnostics/table_rule_below_with_separator.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::table_rule_below_with_separator".to_string()]);
  assert_matches_golden("table_rule_below_with_separator", &render_failure(failure));
}

#[test]
fn diagnostic_table_separator_inside_row_span() {
  // G1: 区切りが結合セルを横切らない
  let failure = compile_err(&["tests/text/diagnostics/table_separator_inside_row_span.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::table_separator_inside_row_span".to_string()]);
  assert_matches_golden("table_separator_inside_row_span", &render_failure(failure));
}

#[test]
fn diagnostic_table_covered_slot_not_empty() {
  // G1: 覆われる位置は空の区画で書く
  let failure = compile_err(&["tests/text/diagnostics/table_covered_slot_not_empty.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::table_covered_slot_not_empty".to_string()]);
  assert_matches_golden("table_covered_slot_not_empty", &render_failure(failure));
}

#[test]
fn diagnostic_table_row_span_overflow() {
  // 結合は行群の中に収まる
  let failure = compile_err(&["tests/text/diagnostics/table_row_span_overflow.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::table_row_span_overflow".to_string()]);
  assert_matches_golden("table_row_span_overflow", &render_failure(failure));
}

#[test]
fn diagnostic_bare_braces() {
  // P4（裸の `{...}` は構文エラー）
  let failure = compile_err(&["tests/text/diagnostics/bare_braces.sei"]);

  assert_matches_golden("bare_braces", &render_failure(failure));
}

#[test]
fn diagnostic_math_script_without_group() {
  // 上付き・下付きの内容は `{...}` のみ
  let failure = compile_err(&["tests/text/diagnostics/math_script_without_group.sei"]);

  assert_matches_golden("math_script_without_group", &render_failure(failure));
}

#[test]
fn diagnostic_environment_in_inline_math() {
  // 表示数式全体の環境は、`$...$` の直下に書いても数式内で使えないという診断になる
  let failure = compile_err(&["tests/text/diagnostics/environment_in_inline_math.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unsupported_in_math".to_string()]);
  assert_matches_golden("environment_in_inline_math", &render_failure(failure));
}

#[test]
fn diagnostic_embedded_matrix_rejects_label_option() {
  // 数式内の行列は採番しないので、番号のラベルは未知のキーになる
  let failure = compile_err(&["tests/text/diagnostics/math_array_label_option.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unknown_opt_arg_key".to_string()]);
  assert_matches_golden("math_array_label_option", &render_failure(failure));
}

#[test]
fn diagnostic_embedded_cases_rejects_row_marker() {
  // 外側の align の行の中でも、内側の cases の `\notag` は内側の行末マーカーとして拒否する
  let failure = compile_err(&["tests/text/diagnostics/math_array_row_marker.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::notag_not_supported".to_string()]);
  assert_matches_golden("math_array_row_marker", &render_failure(failure));
}

#[test]
fn diagnostic_embedded_cases_column_overflow() {
  let failure = compile_err(&["tests/text/diagnostics/math_array_cases_overflow.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::cases_column_overflow".to_string()]);
  assert_matches_golden("math_array_cases_overflow", &render_failure(failure));
}

#[test]
fn diagnostic_math_only_command() {
  // 数式専用コマンドを本文に書くと、未知ではなく数式の中でだけ使えるという診断になる
  let failure = compile_err(&["tests/text/diagnostics/math_only_command.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::math_only_command".to_string()]);
  assert_matches_golden("math_only_command", &render_failure(failure));
}

#[test]
fn diagnostic_given_not_in_fence() {
  // 伸縮括弧の外の `\given` は、伸縮括弧の引数の直下へ置くよう案内する
  let failure = compile_err(&["tests/text/diagnostics/given_not_in_fence.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::given_not_in_fence".to_string()]);
  assert_matches_golden("given_not_in_fence", &render_failure(failure));
}

#[test]
fn diagnostic_binom_missing_argument() {
  let failure = compile_err(&["tests/text/diagnostics/math_binom_missing_arg.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::missing_command_argument".to_string()]);
  assert_matches_golden("math_binom_missing_arg", &render_failure(failure));
}

#[test]
fn diagnostic_unsupported_in_math_text() {
  // `\text` の引数は文章として読むので、装飾コマンドは数式の中でも文章の中でも書けないという診断になる
  let failure = compile_err(&["tests/text/diagnostics/math_text_unsupported.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unsupported_in_math_text".to_string()]);
  assert_matches_golden("math_text_unsupported", &render_failure(failure));
}

#[test]
fn diagnostic_unsupported_in_string_argument() {
  // 文字列を取る必須引数のコマンドは黙って消さず、そのコマンドの位置を指す
  let failure = compile_err(&["tests/text/diagnostics/string_argument_command.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unsupported_in_string".to_string()]);
  assert_matches_golden("string_argument_command", &render_failure(failure));
}

#[test]
fn diagnostic_unsupported_in_string_opt_arg() {
  // 任意引数の値も文字列として読むので、インライン数式はその位置を指して拒否する
  let failure = compile_err(&["tests/text/diagnostics/string_opt_arg_inline_math.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unsupported_in_string".to_string()]);
  assert_matches_golden("string_opt_arg_inline_math", &render_failure(failure));
}

#[test]
fn diagnostic_invalid_number() {
  // 数値は左から読む文法なので、最初に外れた字（桁区切りの `,`）の位置で止める
  let failure = compile_err(&["tests/text/diagnostics/invalid_number.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::invalid_number".to_string()]);
  assert_matches_golden("invalid_number", &render_failure(failure));
}

#[test]
fn diagnostic_unknown_unit() {
  // 直接入力の `·` は区切りではなく普通の字なので、`N·m` 全体が 1 つの未知の単位になる
  let failure = compile_err(&["tests/text/diagnostics/unknown_unit.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unknown_unit".to_string()]);
  assert_matches_golden("unknown_unit", &render_failure(failure));
}

#[test]
fn diagnostic_unit_prefix_not_allowed() {
  let failure = compile_err(&["tests/text/diagnostics/unit_prefix_not_allowed.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unit_prefix_not_allowed".to_string()]);
  assert_matches_golden("unit_prefix_not_allowed", &render_failure(failure));
}

#[test]
fn diagnostic_invalid_unit_exponent() {
  let failure = compile_err(&["tests/text/diagnostics/invalid_unit_exponent.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::invalid_unit_exponent".to_string()]);
  assert_matches_golden("invalid_unit_exponent", &render_failure(failure));
}

#[test]
fn diagnostic_invalid_unit_syntax() {
  // `/` は最初に書かれやすい形なので、未知の単位 `m/s` ではなく文法の誤りとして負の指数と style の表記を案内する
  let failure = compile_err(&["tests/text/diagnostics/invalid_unit_syntax.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::invalid_unit_syntax".to_string()]);
  assert_matches_golden("invalid_unit_syntax", &render_failure(failure));
}

#[test]
fn diagnostic_needless_escape_in_math() {
  // LaTeX の細アキ `\,` は数式でも字 `,` の第 2 の書き方なので、構文文字でも区切りでもない字のエスケープとして拒否する
  let failure = compile_err(&["tests/text/diagnostics/needless_escape_math.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::syntax::needless_escape".to_string()]);
  assert_matches_golden("needless_escape_math", &render_failure(failure));
}

#[test]
fn diagnostic_needless_escape_in_text() {
  // `%` は構文文字ではないので、本文でもエスケープせずに書く
  let failure = compile_err(&["tests/text/diagnostics/needless_escape_text.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::syntax::needless_escape".to_string()]);
  assert_matches_golden("needless_escape_text", &render_failure(failure));
}

#[test]
fn diagnostic_multiple_opt_args() {
  // P3（任意引数はコマンド名／環境名の直後に 1 組だけ）
  let failure = compile_err(&["tests/text/diagnostics/multiple_opt_args.sei"]);

  assert_matches_golden("multiple_opt_args", &render_failure(failure));
}

#[test]
fn diagnostic_duplicate_opt_arg_key() {
  // P3（同一 `[...]` 内のキー重複はエラー）
  let failure = compile_err(&["tests/text/diagnostics/duplicate_opt_arg_key.sei"]);

  assert_matches_golden("duplicate_opt_arg_key", &render_failure(failure));
}

#[test]
fn diagnostic_opt_arg_quoted_comma() {
  // 引用符は値の境界ではない。値の `,` は `\,` と書く
  let failure = compile_err(&["tests/text/diagnostics/opt_arg_quoted_comma.sei"]);

  assert_matches_golden("opt_arg_quoted_comma", &render_failure(failure));
}

#[test]
fn diagnostic_opt_arg_positive_int_rejects_fraction() {
  // 「1 以上の整数」を取るキーは、どれも小数を同じ診断で拒否する
  let failure = compile_err(&[
    "tests/text/diagnostics/opt_arg_positive_int_dpi.sei",
    "tests/text/diagnostics/opt_arg_positive_int_start.sei",
    "tests/text/diagnostics/opt_arg_positive_int_span.sei",
  ]);

  assert_eq!(codes(&failure), vec!["frontend::eval::invalid_opt_arg_value"; 3]);
  assert_matches_golden("opt_arg_positive_int", &render_failure(failure));
}

#[test]
fn diagnostic_length_has_a_single_format() {
  // 長さの書式は言語全体で 1 つ — 単位必須・小文字の pt / mm / cm・数値と単位の間に空白なし。
  // 単位なし・大文字・空白入りを任意引数で、単位なしを `\space` の必須引数で拒否する
  let failure = compile_err(&[
    "tests/text/diagnostics/length_unitless.sei",
    "tests/text/diagnostics/length_uppercase.sei",
    "tests/text/diagnostics/length_spaced.sei",
    "tests/text/diagnostics/length_space_command.sei",
  ]);

  assert_eq!(
    codes(&failure),
    vec![
      "frontend::eval::invalid_opt_arg_value",
      "frontend::eval::invalid_opt_arg_value",
      "frontend::eval::invalid_opt_arg_value",
      "frontend::eval::invalid_command_argument",
    ]
  );
  assert_matches_golden("length_format", &render_failure(failure));
}

#[test]
fn diagnostic_length_out_of_range_in_source() {
  // 書式は合うが pt へ換算すると表せない長さを、任意引数・`\space` の必須引数・表の widths のどれでも拒否する
  let failure = compile_err(&[
    "tests/text/diagnostics/length_out_of_range_opt_arg.sei",
    "tests/text/diagnostics/length_out_of_range_space_command.sei",
    "tests/text/diagnostics/length_out_of_range_table_widths.sei",
  ]);

  assert_eq!(codes(&failure), vec!["frontend::eval::length_out_of_range"; 3]);
  assert_matches_golden("length_out_of_range", &render_failure(failure));
}

#[test]
fn diagnostic_length_out_of_range_in_style_and_config() {
  // ソースと同じ値を style.toml・config.toml でも同じ文言で拒否し、位置はキーの値を指す
  let style_toml = "[page]\nmargin_top = \"1e14mm\"\n";
  let Err(style_failures) = style::parse(style_toml, "diagnostics/style.toml") else {
    panic!("このケースは失敗するはず");
  };
  let source = MemoryProjectSource::new().with_text("diagnostics/config.toml", "[pdf]\nwidth = \"1e14mm\"\n");
  let (config_result, _warnings) = project::config::load(
    &source,
    &ProjectPath::new("diagnostics/config.toml"),
    &PathResolver::new(Path::new("diagnostics")),
  );
  let Err(config_failures) = config_result else {
    panic!("このケースは失敗するはず");
  };

  let rendered = [
    render_failure(CompileFailure::from(style_failures)),
    render_failure(CompileFailure::from(config_failures)),
  ]
  .join("\n");
  assert_eq!(rendered.matches("length `1e14mm` is out of range").count(), 2, "{rendered}");
  assert_matches_golden("length_out_of_range_toml", &rendered);
}

#[test]
fn diagnostic_nesting_too_deep() {
  // 1 行 1 段にして、表示がラベル周辺の数行に収まるようにする
  let source = format!("{}x{}\n", "\\bold{\n".repeat(MAX_NESTING_DEPTH), "}".repeat(MAX_NESTING_DEPTH));
  let failure = TestProject::builder().source_text(&source).build().compile_err();

  assert_eq!(codes(&failure), vec!["frontend::syntax::nesting_too_deep"]);
  assert_matches_golden("nesting_too_deep", &render_failure(failure));
}

#[test]
fn diagnostic_dimension_overflow_from_space_sum() {
  // 各アキは値域内だが、b の段落の先頭に積まれる 2 つのアキの幅の和が値域を超える
  let source = "a\\space{100000000000000pt}\\space{100000000000000pt}b\n";
  let failure = TestProject::builder().source_text(source).build().compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
  assert_points_at(failure.diagnostics().next().expect("主診断"), source, "b");
  assert_matches_golden("dimension_overflow_space", &render_failure(failure));
}

#[test]
fn diagnostic_invalid_index_columns() {
  // 索引語の無い文書でも、索引の段幅が 0 以下になる style は拒否する
  let failure = TestProject::builder()
    .source_text("hello\n")
    .style_toml(|table| {
      test_support::set(table, "columns", "gap", "5000pt");
      test_support::set(table, "index", "column_count", 3);
    })
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::geometry::invalid_index_columns"]);
  assert_matches_golden("geometry_invalid_index_columns", &render_failure(failure));
}

#[test]
fn diagnostic_dimension_overflow_from_line_height_factor() {
  // 倍率は正の有限値として検証を通るが、行送り（フォントサイズ × 倍率）が値域を超える
  let source = "hello\n";
  let failure = TestProject::builder()
    .source_text(source)
    .style_toml(|table| test_support::set(table, "text", "line_height_factor", 3e38))
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
  assert_points_at(failure.diagnostics().next().expect("主診断"), source, "hello");
  assert_matches_golden("dimension_overflow_line_height", &render_failure(failure));
}

#[test]
fn diagnostic_dimension_overflow_from_footnote_marker_size() {
  // 倍率は正の有限値として検証を通るが、マーカーの大きさ（本文の大きさ × 倍率）が値域を超える
  let source = "a\\footnote{b}\n";
  let failure = TestProject::builder()
    .source_text(source)
    .style_toml(|table| test_support::set(table, "footnote", "marker_size_factor", 3e38))
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
  assert_points_at(failure.diagnostics().next().expect("主診断"), source, "\\footnote");
}

#[test]
fn diagnostic_dimension_overflow_from_image_aspect_ratio() {
  // testimage4.png は 1200×800。高さ 1e14pt から推論する幅 1.5e14pt が値域を超える
  let source = "\\begin{figure}\n\\image[height=100000000000000pt]{./tests/image/testimage4.png}\n\\end{figure}\n";
  let failure = TestProject::builder()
    .source_text(source)
    .asset("./tests/image/testimage4.png")
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
  assert_points_at(failure.diagnostics().next().expect("主診断"), source, "\\image");
}

#[test]
fn diagnostic_dimension_overflow_from_table_widths() {
  let source = "\\begin{table}[widths=100000000000000pt 100000000000000pt]\n\\row{A & B}\n\\end{table}\n";
  let failure = TestProject::builder().source_text(source).build().compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
  assert_points_at(failure.diagnostics().next().expect("主診断"), source, "\\begin{table}");
}

#[test]
fn diagnostic_dimension_overflow_from_table_cell_line_breaking_points_at_the_row() {
  // 列を跨ぐ折り返しセルは列幅の決定で自然幅を測らず、最小内容幅（最長の語）も値域に収まる。run は \bold で 1 語ずつに
  // 分かれて各 run の計測は収まり、折り返しの候補行（全 run をまたぐ区間）の幅の和だけが値域を超える
  let source = "\\begin{table}[widths=50pt 50pt]\n\\row{A & B}\n\\row{\\cell[span=2]{a \\bold{b} c \\bold{d} e \\bold{f}}}\n\\end{table}\n";
  let failure = TestProject::builder()
    .source_text(source)
    .style_toml(|table| test_support::set(table, "text", "font_size", "40000000000000pt"))
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
  assert_points_at(failure.diagnostics().next().expect("主診断"), source, "\\row{\\cell");
}

#[test]
fn diagnostic_dimension_overflow_from_font_size() {
  // 行送り（1.2 倍）は値域に収まるが、字幅の和が超える
  let source = "hello\n";
  let failure = TestProject::builder()
    .source_text(source)
    .style_toml(|table| test_support::set(table, "text", "font_size", "100000000000000pt"))
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
  assert_points_at(failure.diagnostics().next().expect("主診断"), source, "hello");
}

#[test]
fn diagnostic_dimension_overflow_inside_per_page_footnote_numbering() {
  // 反復の中で溢れても、非収束ではなく溢れとして報告する
  let failure = TestProject::builder()
    .source_text("hello\\footnote{x}\n")
    .style_toml(|table| {
      test_support::set(table, "text", "line_height_factor", 3e38);
      test_support::set(table, "footnote", "numbering", "per_page");
    })
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::length::out_of_range"]);
}

#[test]
fn representable_large_dimensions_are_typeset() {
  // 和（1e14pt）も倍率を掛けた値（1e13pt）も値域に収まる入力は、溢れにせず組む（はみ出し警告は出てよい）
  let spaces = "a\\space{50000000000000pt}\\space{50000000000000pt}b\n";
  TestProject::builder().source_text(spaces).build().compile().expect("値域内の和は組めるはず");

  TestProject::builder()
    .source_text("hello\n")
    .style_toml(|table| test_support::set(table, "text", "line_height_factor", 1e12))
    .build()
    .compile()
    .expect("値域内の行送りは組めるはず");
}

#[test]
fn diagnostic_multiple_source_errors() {
  // 2 ソースがそれぞれ別種のエラーを持つ場合の集約
  // （先頭が 1 つ目のソースの leaf、2 つ目は関連診断として並ぶ）
  let failure = compile_err(&[
    "tests/text/diagnostics/unknown_command.sei",
    "tests/text/diagnostics/bare_braces.sei",
  ]);

  assert_eq!(
    codes(&failure),
    vec![
      "frontend::eval::unknown_command".to_string(),
      "frontend::syntax::bare_group".to_string()
    ]
  );
  assert_matches_golden("multiple_source_errors", &render_failure(failure));
}

#[test]
fn diagnostic_multi_source_resolve_error_attributes_second_source() {
  // 2 ソースのうち 1 番目は成功、2 番目だけ `\ref` が未定義。`semantics::analyze` はラベル名前空間を
  // 全ソースで共有するため、パース段の集約（`diagnostic_multiple_source_errors`）とは別に、意味解析段の
  // 複数ソースでも診断が正しいファイルへ帰属することを確認する。
  let failure = compile_err(&[
    "tests/text/diagnostics/multi_source_a.sei",
    "tests/text/diagnostics/multi_source_b.sei",
  ]);

  assert_matches_golden("multi_source_resolve_error", &render_failure(failure));
}

#[test]
fn diagnostic_undefined_ref() {
  let failure = compile_err(&["tests/text/diagnostics/undefined_ref.sei"]);

  assert_eq!(codes(&failure), vec!["semantics::unresolved_ref".to_string()]);
  assert_matches_golden("undefined_ref", &render_failure(failure));
}

#[test]
fn diagnostic_refs_invalid_argument() {
  // `\refs` の重複ラベルは frontend が拒否する
  let failure = compile_err(&["tests/text/diagnostics/refs_invalid_argument.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::invalid_command_argument".to_string()]);
  assert_matches_golden("refs_invalid_argument", &render_failure(failure));
}

#[test]
fn diagnostic_refs_unresolved() {
  // `\refs` の未定義ラベルは 1 個ごとに診断され、label はコマンド全体を指す
  let failure = compile_err(&["tests/text/diagnostics/refs_unresolved.sei"]);

  assert_eq!(codes(&failure), vec!["semantics::unresolved_ref".to_string(); 2]);
  assert_matches_golden("refs_unresolved", &render_failure(failure));
}

#[test]
fn diagnostic_refs_mixed_kinds() {
  // `\refs` に図と表を混ぜると拒否される
  let failure = compile_err(&["tests/text/diagnostics/refs_mixed_kinds.sei"]);

  assert_eq!(codes(&failure), vec!["semantics::mixed_ref_kinds".to_string()]);
  assert_matches_golden("refs_mixed_kinds", &render_failure(failure));
}

#[test]
fn diagnostic_ref_range_invalid() {
  // 章をまたぐ図の `\refrange` は番号がリセットされるので拒否される
  let failure = compile_err(&["tests/text/diagnostics/ref_range_invalid.sei"]);

  assert_eq!(codes(&failure), vec!["semantics::invalid_ref_range".to_string()]);
  assert_matches_golden("ref_range_invalid", &render_failure(failure));
}

#[test]
fn diagnostic_undefined_hyperref() {
  // `\hyperref` の未定義ラベルは `\ref` と同じ診断で、label は呼び出し全体を指す
  let failure = compile_err(&["tests/text/diagnostics/undefined_hyperref.sei"]);

  assert_eq!(codes(&failure), vec!["semantics::unresolved_ref".to_string()]);
  assert_matches_golden("undefined_hyperref", &render_failure(failure));
}

#[test]
fn diagnostic_link_in_link_display() {
  // `\href` の装飾の中の `\ref` と、`\hyperref` の表示内容の中の `\footnote`（脚注マーカーも内部リンク）
  let failure = compile_err(&[
    "tests/text/diagnostics/link_in_link_display_a.sei",
    "tests/text/diagnostics/link_in_link_display_b.sei",
  ]);

  assert_eq!(codes(&failure), vec!["frontend::eval::link_in_link_display".to_string(); 2]);
  assert_matches_golden("link_in_link_display", &render_failure(failure));
}

#[test]
fn diagnostic_eval_errors_per_unit() {
  // 1 ソースの中の独立な単位（段落・環境）ごとに 1 件ずつ、ソースの宣言順 → 出現順に並ぶ
  let failure = compile_err(&[
    "tests/text/diagnostics/eval_errors_per_unit_a.sei",
    "tests/text/diagnostics/eval_errors_per_unit_b.sei",
  ]);

  assert_eq!(
    codes(&failure),
    vec![
      "frontend::eval::unknown_command".to_string(),
      "frontend::eval::unknown_command".to_string(),
      "frontend::eval::unknown_environment".to_string(),
      "frontend::eval::unknown_command".to_string(),
    ]
  );
  assert_matches_golden("eval_errors_per_unit", &render_failure(failure));
}

#[test]
fn diagnostic_empty_link_display() {
  // 空白だけの `\href` の表示と、強制改行だけの `\hyperref` の表示
  let failure = compile_err(&[
    "tests/text/diagnostics/empty_link_display_a.sei",
    "tests/text/diagnostics/empty_link_display_b.sei",
  ]);

  assert_eq!(codes(&failure), vec!["frontend::eval::empty_link_display".to_string(); 2]);
  assert_matches_golden("empty_link_display", &render_failure(failure));
}

#[test]
fn diagnostic_ineffective_typeface() {
  // 書体が届く字の無い書体コマンドは、外した書き方と同じ出力への第 2 の書き方なので拒否する
  let failure = compile_err(&[
    "tests/text/diagnostics/ineffective_typeface_a.sei",
    "tests/text/diagnostics/ineffective_typeface_b.sei",
  ]);

  assert_eq!(codes(&failure), vec!["frontend::eval::ineffective_typeface".to_string(); 2]);
  assert_matches_golden("ineffective_typeface", &render_failure(failure));
}

#[test]
fn diagnostic_subfigure_outside_figure() {
  // subfigure は figure の本体の直下にだけ書ける
  let failure = compile_err(&["tests/text/diagnostics/subfigure_outside_figure.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::subfigure_outside_figure".to_string()]);
  assert_matches_golden("subfigure_outside_figure", &render_failure(failure));
}

#[test]
fn diagnostic_figure_image_with_subfigures() {
  // figure の本体は \image 1 個か subfigure の並びのどちらか
  let failure = compile_err(&["tests/text/diagnostics/figure_image_with_subfigures.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::figure_image_with_subfigures".to_string()]);
  assert_matches_golden("figure_image_with_subfigures", &render_failure(failure));
}

#[test]
fn diagnostic_figure_caption_between_subfigures() {
  // 図全体の \caption の位置は副図の並びの前か後ろだけ
  let failure = compile_err(&["tests/text/diagnostics/figure_caption_between_subfigures.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::figure_caption_between_subfigures".to_string()]);
  assert_matches_golden("figure_caption_between_subfigures", &render_failure(failure));
}

#[test]
fn diagnostic_subcaption_position_mixed() {
  // 副キャプションの上下が揃わないと行の揃えが決まらない
  let failure = compile_err(&["tests/text/diagnostics/subcaption_position_mixed.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::subcaption_position_mixed".to_string()]);
  assert_matches_golden("subcaption_position_mixed", &render_failure(failure));
}

#[test]
fn diagnostic_per_row_without_subfigures() {
  // 副図の無い figure の per_row はどの内容に対しても出力を変えない
  let failure = compile_err(&["tests/text/diagnostics/per_row_without_subfigures.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::per_row_without_subfigures".to_string()]);
  assert_matches_golden("per_row_without_subfigures", &render_failure(failure));
}

#[test]
fn diagnostic_nested_subfigure() {
  // subfigure の本体に書けるのは \image と \caption だけ
  let failure = compile_err(&["tests/text/diagnostics/nested_subfigure.sei"]);

  assert_eq!(codes(&failure), vec!["frontend::eval::unexpected_content_in_environment".to_string()]);
  assert_matches_golden("nested_subfigure", &render_failure(failure));
}

#[test]
fn diagnostic_ineffective_color() {
  // 色が届く字の無い `\color` は、外した書き方と同じ出力への第 2 の書き方なので拒否する
  let failure = compile_err(&[
    "tests/text/diagnostics/ineffective_color_a.sei",
    "tests/text/diagnostics/ineffective_color_b.sei",
  ]);

  assert_eq!(codes(&failure), vec!["frontend::eval::ineffective_color".to_string(); 2]);
  assert_matches_golden("ineffective_color", &render_failure(failure));
}

#[test]
fn diagnostic_unknown_cite_key() {
  let failure = compile_err(&["tests/text/diagnostics/unknown_cite_key.sei"]);

  // 同じソース内の 2 箇所は 1 診断のラベルにまとまる
  assert_eq!(codes(&failure), vec!["semantics::unknown_citation_key".to_string()]);
  assert_matches_golden("unknown_cite_key", &render_failure(failure));
}

#[test]
fn diagnostic_cite_escaped_comma() {
  // `\,` はキーの区切りではなくキーの文字。`kwan2014` と `doe2020` は fixture に存在するので、
  // 割られていればこのビルドは成功する。help は `\,` がキーの文字で区切りはエスケープしない `,` だと案内する
  let failure = compile_err(&["tests/text/diagnostics/cite_escaped_comma.sei"]);

  assert_matches_golden("cite_escaped_comma", &render_failure(failure));
}

#[test]
fn diagnostic_cite_escaped_comma_with_other_key() {
  // `,` を含むキーと別のキーが同じ `\cite` に並んでも、ラベルでキーの境目が読め、help が `\,` を案内する
  let failure = compile_err(&["tests/text/diagnostics/cite_escaped_comma_with_other_key.sei"]);

  assert_matches_golden("cite_escaped_comma_with_other_key", &render_failure(failure));
}

#[test]
fn diagnostic_duplicate_label() {
  // 同名ラベルを 3 回定義する（2 回目・3 回目がそれぞれ独立した修正箇所）
  let failure = compile_err(&["tests/text/diagnostics/duplicate_label.sei"]);

  assert_eq!(codes(&failure), vec!["semantics::duplicate_label".to_string(); 2]);
  assert_matches_golden("duplicate_label", &render_failure(failure));
}

#[test]
fn diagnostic_duplicate_label_across_sources() {
  // 最初の定義（a）と重複（b）が別ソース。主診断は b の位置を示し、a の位置は a の本文付きの
  // 関連診断で示す（1 診断が持てる source_code は 1 つなので同じスニペットには載せられない）
  let failure = compile_err(&[
    "tests/text/diagnostics/duplicate_label_a.sei",
    "tests/text/diagnostics/duplicate_label_b.sei",
  ]);

  // 関連診断は code を持たず、独立した診断として数えない
  assert_eq!(codes(&failure), vec!["semantics::duplicate_label".to_string()]);
  let rendered = render_failure(failure);
  assert!(rendered.contains("duplicate_label_b.sei"), "主診断は重複側のソースを示すはず: {rendered}");
  assert!(rendered.contains("duplicate_label_a.sei"), "最初の定義のソースも示すはず: {rendered}");
  assert_matches_golden("duplicate_label_across_sources", &rendered);
}

#[test]
fn diagnostic_mixed_semantics_errors_follow_document_order() {
  // 重複ラベル・未知引用キー・未解決参照が混在する入力
  let failure = compile_err(&["tests/text/diagnostics/mixed_semantics.sei"]);

  assert_eq!(
    codes(&failure),
    vec![
      "semantics::duplicate_label".to_string(),
      "semantics::unknown_citation_key".to_string(),
      "semantics::unresolved_ref".to_string()
    ]
  );
  assert_matches_golden("mixed_semantics", &render_failure(failure));
}

#[test]
fn diagnostic_missing_image() {
  let failure = compile_err(&["tests/text/diagnostics/missing_image.sei"]);

  assert_matches_golden("missing_image", &render_failure(failure));
}

#[test]
fn diagnostic_japanese_source_name() {
  // 日本語のファイル名と原稿は入力どおりに引用し、説明だけを英語で出す
  let failure = compile_err(&["tests/text/diagnostics/日本語の原稿.sei"]);

  assert_matches_golden("japanese_source_name", &render_failure(failure));
}

#[test]
fn diagnostic_japanese_image_path() {
  // 日本語の画像パスはメッセージの中でも入力どおりに出す
  let failure = compile_err(&["tests/text/diagnostics/japanese_image_path.sei"]);

  assert_matches_golden("japanese_image_path", &render_failure(failure));
}

#[test]
fn diagnostic_svg_font_not_found() {
  let failure = TestProject::builder()
    .sources(&["tests/text/diagnostics/svg_font_not_found.sei"])
    .asset("./tests/image/svg_text_unknown_family.svg")
    .build()
    .compile_err();

  assert_matches_golden("svg_font_not_found", &render_failure(failure));
}

#[test]
fn diagnostic_svg_external_reference() {
  let failure = TestProject::builder()
    .sources(&["tests/text/diagnostics/svg_external_reference.sei"])
    .asset("./tests/image/svg_external_reference.svg")
    .build()
    .compile_err();

  assert_matches_golden("svg_external_reference", &render_failure(failure));
}

#[test]
fn diagnostic_svg_embedded_image_problems() {
  let failure = TestProject::builder()
    .sources(&["tests/text/diagnostics/svg_embedded_image_problems.sei"])
    .asset("./tests/image/svg_embedded_image_problems.svg")
    .build()
    .compile_err();

  assert_matches_golden("svg_embedded_image_problems", &render_failure(failure));
}

#[test]
fn diagnostic_svg_missing_glyph() {
  let failure = TestProject::builder()
    .sources(&["tests/text/diagnostics/svg_missing_glyph.sei"])
    .asset("./tests/image/svg_text_missing_glyph.svg")
    .build()
    .compile_err();

  assert_matches_golden("svg_missing_glyph", &render_failure(failure));
}

#[test]
fn diagnostic_unsupported_image_format() {
  // 拡張子だけで評価時に拒否するので、画像は登録しない（読みに行けば read_image になる）
  let failure = compile_err(&["tests/text/diagnostics/unsupported_image_format.sei"]);

  assert_matches_golden("unsupported_image_format", &render_failure(failure));
}

#[test]
fn diagnostic_image_option_not_applicable() {
  // 形式に効かないオプションも拡張子だけで決まるので、画像を登録せずに拒否される
  let failure = compile_err(&["tests/text/diagnostics/image_option_not_applicable.sei"]);

  assert_matches_golden("image_option_not_applicable", &render_failure(failure));
}

#[test]
fn diagnostic_pdf_image_errors_are_collected_in_path_order() {
  // 取り込めない PDF はファイルを読んで初めて分かるので、組版段がパスの昇順（同じパスはページの昇順 → `\image` の文書順）に
  // 集めて報告する。2 本目のソースは同じ誤りを別のソースから書き、そのソースの本文で指されることを固定する
  let failure = TestProject::builder()
    .sources(&[
      "tests/text/diagnostics/pdf_image_errors.sei",
      "tests/text/diagnostics/pdf_image_errors_b.sei",
    ])
    .assets(&[
      "./tests/image/png_bytes.pdf",
      "./tests/image/encrypted_corrupt.pdf",
      "./tests/image/encrypted_unsupported.pdf",
      "./tests/image/encrypted_user.pdf",
      "./tests/image/pdf20_header.pdf",
      "./tests/image/pdf20_catalog.pdf",
      "./tests/image/no_pages.pdf",
      "./tests/image/zero_area.pdf",
      "./tests/image/vector2.pdf",
    ])
    .build()
    .compile_err();

  assert_eq!(
    codes(&failure),
    [
      "typeset::image::corrupt_pdf_encryption",
      "typeset::image::encrypted_pdf",
      "typeset::image::encrypted_pdf",
      "typeset::image::empty_pdf",
      "typeset::image::unsupported_pdf_version",
      "typeset::image::unsupported_pdf_version",
      "typeset::image::parse_pdf",
      "typeset::image::pdf_page_required",
      "typeset::image::pdf_page_required",
      "typeset::image::pdf_page_out_of_range",
      "typeset::image::empty_pdf_page",
    ]
    .map(String::from)
  );
  assert_matches_golden("pdf_image_errors", &render_failure(failure));
}

#[test]
fn diagnostic_pdf_annotations_are_warned_and_dropped() {
  let compilation = TestProject::builder()
    .sources(&["tests/text/diagnostics/pdf_image_annotations.sei"])
    .asset("./tests/image/annotated.pdf")
    .build()
    .compile()
    .expect("注釈付きの PDF も描画内容だけ埋め込めるはず");

  let warnings = warnings_with_code(&compilation, "typeset::image::pdf_annotations_dropped");
  assert_eq!(warnings.len(), 2, "{:?}", all_messages(&compilation));
  assert_matches_golden(
    "pdf_image_annotations",
    &render_warnings(&compilation, "typeset::image::pdf_annotations_dropped"),
  );
}

#[test]
fn diagnostic_missing_math_glyph() {
  // 数式フォント（STIX Two Math）に無いタイ文字を 2 ソースの数式で使う。欠けた字は使った箇所ごとに、ソースの宣言順・
  // ソース内の出現順で並ぶ。和文（速）は明朝体へ振り分けるので数式フォントに無くても診断しない
  let failure = compile_err(&[
    "tests/text/diagnostics/missing_math_glyph_a.sei",
    "tests/text/diagnostics/missing_math_glyph_b.sei",
  ]);

  assert_eq!(codes(&failure), vec!["typeset::math::missing_glyph".to_string(); 3]);
  assert_matches_golden("missing_math_glyph", &render_failure(failure));
}

/// `failure` のうち `code` を持つ診断を主診断から順に並べる。
fn diagnostics_with_code<'a>(failure: &'a CompileFailure, code: &str) -> Vec<&'a (dyn Diagnostic + 'static)> {
  return failure
    .diagnostics()
    .filter(|diagnostic| return diagnostic.code().is_some_and(|actual| return actual.to_string() == code))
    .collect();
}

#[test]
fn diagnostic_missing_text_glyph() {
  // 本文の serif 枠（STIX Two Text）に無いタイ文字を、見出し 1 箇所・段落 2 箇所（別の字）と別ソースの段落 1 箇所で使う。
  // fixture の style は目次・走り文を出さないので、生成内容の分は無い
  let path_a = "tests/text/diagnostics/missing_text_glyph_a.sei";
  let path_b = "tests/text/diagnostics/missing_text_glyph_b.sei";
  let failure = compile_err(&[path_a, path_b]);

  assert_eq!(codes(&failure), vec!["typeset::font::missing_glyph".to_string(); 4]);
  let located: Vec<(usize, String)> = failure
    .diagnostics()
    .map(|diagnostic| {
      assert!(diagnostic.source_code().is_some(), "要素の位置の本文を添えるはず: {diagnostic}");
      let label = diagnostic.labels().and_then(|mut labels| return labels.next()).expect("要素の位置を指すはず");
      return (label.offset(), diagnostic.to_string());
    })
    .collect();
  let source_a = fixture_text(path_a);
  let heading = source_a.find(r"\section").expect("fixture に含まれるはず");
  let paragraph = source_a.find("本文").expect("fixture に含まれるはず");
  assert_eq!(
    located.iter().map(|(offset, _)| return *offset).collect::<Vec<_>>(),
    vec![heading, paragraph, paragraph, 0],
    "要素の開始位置を文書順に指すはず: {located:?}"
  );
  assert!(located[1].1.contains("`ก` (U+0E01)"), "{located:?}");
  assert!(located[2].1.contains("`ข` (U+0E02)"), "同じ段落の 2 字目も別件で報告するはず: {located:?}");
  assert_matches_golden("missing_text_glyph", &render_failure(failure));
}

#[test]
fn missing_glyph_in_generated_text_names_the_generator() {
  // 目次のリーダーは見出しの字ではなく目次が生成した文字列なので、ソース位置を持たず生成元を名乗る
  let failure = TestProject::builder()
    .source_text("\\section{導入}\n\n本文。\n")
    .style_toml(|table| {
      test_support::set(table, "toc", "enabled", true);
      test_support::set(table, "toc", "leader", "ก");
    })
    .build()
    .compile_err();

  let missing = diagnostics_with_code(&failure, "typeset::font::missing_glyph");
  assert_eq!(missing.len(), 1, "繰り返したリーダーの字も 1 件にまとまるはず: {:?}", codes(&failure));
  assert!(missing[0].source_code().is_none(), "生成内容はソースの本文を添えないはず");
  assert_eq!(missing[0].labels().map_or(0, Iterator::count), 0, "位置を捏造しないはず");
  let message = missing[0].to_string();
  assert!(message.contains("the table of contents"), "生成元を名乗るはず: {message}");
}

#[test]
fn missing_glyph_in_toc_title_points_at_the_heading() {
  // 目次の行の題目は見出しの字なので、生成元ではなく見出しの位置を指す
  let source = "\\section{導入 ก}\n\n本文。\n";
  let failure = TestProject::builder()
    .source_text(source)
    .style_toml(|table| test_support::set(table, "toc", "enabled", true))
    .build()
    .compile_err();

  let missing = diagnostics_with_code(&failure, "typeset::font::missing_glyph");
  assert!(!missing.is_empty(), "{:?}", codes(&failure));
  for diagnostic in missing {
    assert!(diagnostic.source_code().is_some(), "要素の位置の本文を添えるはず: {diagnostic}");
    let label = diagnostic.labels().and_then(|mut labels| return labels.next()).expect("要素の位置を指すはず");
    assert_eq!(label.offset(), 0, "見出しの開始位置を指すはず: {diagnostic}");
    assert!(!diagnostic.to_string().contains("table of contents"), "生成元を名乗らないはず: {diagnostic}");
  }
}

#[test]
fn missing_glyph_in_running_title_points_at_the_heading() {
  // 柱の題目は見出しの字なので、生成元（走り文）ではなく見出しの位置を指す
  let source = "\\section{導入 ก}\n\n本文。\n";
  let failure = TestProject::builder()
    .source_text(source)
    .style_toml(|table| test_support::set(table, "header", "left", "{section}"))
    .build()
    .compile_err();

  let missing = diagnostics_with_code(&failure, "typeset::font::missing_glyph");
  assert!(!missing.is_empty(), "{:?}", codes(&failure));
  for diagnostic in missing {
    assert!(diagnostic.source_code().is_some(), "要素の位置の本文を添えるはず: {diagnostic}");
    let label = diagnostic.labels().and_then(|mut labels| return labels.next()).expect("要素の位置を指すはず");
    assert_eq!(label.offset(), 0, "見出しの開始位置を指すはず: {diagnostic}");
    assert!(!diagnostic.to_string().contains("running heads"), "生成元を名乗らないはず: {diagnostic}");
  }
}

#[test]
fn missing_glyph_is_reported_once_across_footnote_passes() {
  // ページ単位採番は本文パスを 2 回以上回すが、同じ要素の同じ欠字は 1 件
  let failure = TestProject::builder()
    .source_text("本文\\footnote{脚注の ก。}の段落。\n")
    .style_toml(|table| test_support::set(table, "footnote", "numbering", "per_page"))
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["typeset::font::missing_glyph".to_string()]);
}

#[test]
fn math_and_text_missing_glyphs_are_reported_together() {
  // 数式の欠字（事前検査）があっても組版を続け、本文の欠字もまとめて報告する
  let failure = TestProject::builder().source_text("数式 $ก$ と本文 ก。\n").build().compile_err();

  assert_eq!(
    codes(&failure),
    vec![
      "typeset::math::missing_glyph",
      "typeset::font::missing_glyph"
    ]
  );
}

#[test]
fn variation_sequence_warnings_survive_a_glyph_error() {
  // 本文の欠字（致命的）があっても、確定した異体字列の代替の警告（本文・数式）は失敗とともに返す
  let failure = TestProject::builder()
    .source_text("欠字 ก。\n\n本文の漢\u{E0102}と数式 $x\u{FE00}$。\n")
    .build()
    .compile_err();

  assert_eq!(diagnostics_with_code(&failure, "typeset::font::missing_glyph").len(), 1);
  let warnings = failure.warnings().iter().filter(|warning| {
    return warning.code().is_some_and(|code| return code.to_string() == "typeset::font::variation_sequence");
  });
  assert_eq!(warnings.count(), 2, "本文と数式の警告が残るはず");
}

#[test]
fn successful_fallback_emits_no_warning() {
  // 先頭の候補に無い字（Ѡ・結合文字・㋿）と、先頭に無く次の候補にある異体字列（、+ U+FE00）は代替の候補で組めるので、
  // 成功した代替は何も報告しない
  let compilation = TestProject::builder()
    .golden_fixture("font_fallback")
    .build()
    .compile()
    .unwrap_or_else(|failure| panic!("代替の候補で組めるはず: {:?}", failure.into_report()));

  assert_eq!(all_messages(&compilation), Vec::<String>::new());
}

#[test]
fn diagnostic_variation_sequence_fallback() {
  // 本文の 漢 + U+E0102 は明朝体の枠のどの候補も、数式の x + U+FE00 は数式フォントも異体字列を持たない。どちらも基底の
  // 字形で組んで警告し、使った要素を指す
  let path = "tests/text/diagnostics/variation_sequence_fallback.sei";
  let compilation = TestProject::builder()
    .sources(&[path])
    .build()
    .compile()
    .expect("異体字列の代替は致命的ではないはず");

  let code = "typeset::font::variation_sequence";
  let warnings = warnings_with_code(&compilation, code);
  assert_eq!(warnings.len(), 2, "{:?}", all_messages(&compilation));
  assert!(
    warnings.iter().all(|warning| return warning.source_code().is_some()),
    "どちらも帰属するソースの本文を添えるはず"
  );
  assert_matches_golden("variation_sequence_fallback", &render_warnings(&compilation, code));
}

#[test]
fn diagnostic_fallback_direction() {
  // serif の 2 つ目の候補が先頭（左から右）と違う書字方向を明示しているので代替に使えず、Ѡ はどの候補でも組めない
  let failure = TestProject::builder()
    .golden_fixture("font_fallback")
    .config_toml(|table| {
      let candidate = test_support::font_candidates(table, "serif")
        .get_mut(1)
        .and_then(toml::Value::as_table_mut)
        .expect("font_fallback の serif は 2 つ目の候補を持つはず");
      candidate.insert("direction".to_string(), toml::Value::String("top-to-bottom".to_string()));
    })
    .source_text("代替の Ѡ。\n")
    .build()
    .compile_err();

  assert_eq!(
    codes(&failure),
    vec![
      "typeset::font::fallback_direction",
      "typeset::font::missing_glyph"
    ]
  );
  let direction = failure.diagnostics().next().expect("主診断があるはず");
  assert!(direction.source_code().is_some(), "要素の位置の本文を添えるはず");
  assert_eq!(
    direction.to_string(),
    "the direction of `serif[1]` differs from the writing direction of `serif[0]`, so it cannot be used as a fallback candidate"
  );
}

#[test]
fn diagnostic_font_validation_errors_follow_font_type_order() {
  // 実在するバリアブルフォントに不明なバリエーション軸を設定し、`validate_fonts` を失敗させる。
  // 宣言は Japanese Serif → Serif の順だが、報告は `FontType` の宣言順（Serif が先）になるはず
  let project = TestProject::builder()
    .config_toml(|table| {
      set_unknown_variation_axis(table, "japanese_serif");
      set_unknown_variation_axis(table, "serif");
    })
    .build();

  let failure = project.compile_err();

  assert_matches_golden("font_validation_multiple_fonts", &render_failure(failure));
}

#[test]
fn diagnostic_missing_csl_path() {
  // 引用があるのに CSL スタイル未設定（CSL 由来のエラーが leaf のまま出ることの回帰）
  let failure = TestProject::builder()
    .sources(&["tests/text/cite.sei"])
    .style_toml(|table| test_support::remove(table, "reference", "csl_path"))
    .build()
    .compile_err();

  assert_eq!(codes(&failure), vec!["semantics::citation::style::missing_csl_path".to_string()]);
  assert_matches_golden("missing_csl_path", &render_failure(failure));
}

#[test]
fn golden_diagnostics_show_no_aggregate_or_phase_wrapper() {
  // 「複数」「phase に失敗」だけを表す診断が表示へ現れないことを golden 全件で固定する。
  // 診断 code 全体の規約を機械検査するものではなく、これらの wrapper だけを見る狭いガード。
  let forbidden_codes = [
    "compiler::multiple_source_errors",
    "compiler::multiple_citation_errors",
    "compiler::semantics",
    "compiler::citation::style",
    "compiler::citation::format",
    "compiler::layout",
    "frontend::parse::eval",
    "frontend::parse::syntax",
    // 集約 wrapper。集約自身は表示単位ではないので code を持たない
    "project::config::multiple_validation_errors",
    "style::multiple_validation_errors",
    "typeset::font::validation::multiple_errors",
    "typeset::font::validation::error",
  ];

  let entries = fs::read_dir(diagnostic_golden_dir()).expect("golden ディレクトリを読めるはず");
  let mut checked = 0usize;
  for entry in entries {
    let path = entry.expect("golden エントリを読めるはず").path();
    if path.extension().is_none_or(|extension| return extension != "snap") {
      continue;
    }
    let snapshot = fs::read_to_string(&path).expect("golden を読めるはず");
    let (_, rendered) = snapshot.split_once("\n---\n").expect("insta のスナップショットはヘッダを持つはず");
    for code in forbidden_codes {
      assert!(!rendered.contains(code), "{}: 集約・段 wrapper の code が表示に現れている: {code}", path.display());
    }
    checked += 1;
  }
  assert!(checked > 0, "golden が 1 件も無いのは検査になっていない");
}

#[test]
fn diagnostic_config_validation_field() {
  // 値域外の `image.max_dpi`（config.toml の値検証の違反 1 件）
  let project = TestProject::builder()
    .config_toml(|table| {
      let image = table
        .entry("image")
        .or_insert(toml::Value::Table(toml::value::Table::new()))
        .as_table_mut()
        .expect("[image] はテーブルのはず");
      image.insert("max_dpi".to_string(), toml::Value::Integer(9999));
    })
    .build();
  let config_path = project.config_path().to_string();

  let failure = project.compile_err();

  assert_eq!(codes(&failure), vec!["project::config::validation::field".to_string()]);
  let rendered = render_failure(failure);
  assert!(rendered.contains(&format!("{config_path}: `image.max_dpi`")), "{rendered}");
  assert_matches_golden("config_validation_field", &rendered);
}

#[test]
fn diagnostic_style_validation_aggregate() {
  // 2 つの font_size を同時に不正にする
  let toml = "[text]\nfont_size = \"0pt\"\n\n[heading.chapter]\nfont_size = \"-1pt\"\n";

  let Err(failures) = style::parse(toml, "diagnostics/style.toml") else {
    panic!("このケースは失敗するはず");
  };

  // compile 経路と同じく CompileFailure へ平坦化して描画する
  assert_matches_golden("style_validation_aggregate", &render_failure(CompileFailure::from(failures)));
}

#[test]
fn diagnostic_style_validation_bounds_and_empty() {
  // 空文字列・空配列・配列要素の空文字列・Option 内の空文字列・整数の範囲外・f32 の NaN を同時に不正にする
  let toml = concat!(
    "[text]\nline_height_factor = nan\n\n",
    "[list]\nnested_unordered_markers = [\"\"]\nnested_ordered_formats = []\n\n",
    "[toc]\ntitle = \"\"\nmax_depth = 7\nleader = \"\"\n",
  );

  let Err(failures) = style::parse(toml, "diagnostics/style.toml") else {
    panic!("このケースは失敗するはず");
  };

  assert_matches_golden("style_validation_bounds_and_empty", &render_failure(CompileFailure::from(failures)));
}

#[test]
fn diagnostic_style_toc_alignment_with_page_numbers() {
  // show_page_numbers は既定 true のまま揃えだけを変える
  let toml = "[toc]\nenabled = true\nalignment = \"center\"\n";

  let Err(failures) = style::parse(toml, "diagnostics/style.toml") else {
    panic!("このケースは失敗するはず");
  };

  assert_matches_golden("style_toc_alignment_with_page_numbers", &render_failure(CompileFailure::from(failures)));
}

#[test]
fn diagnostic_style_toc_leader_without_page_numbers() {
  // ページ番号を消した目次にリーダーを指定する
  let toml = "[toc]\nenabled = true\nshow_page_numbers = false\nleader = \".\"\n";

  let Err(failures) = style::parse(toml, "diagnostics/style.toml") else {
    panic!("このケースは失敗するはず");
  };

  assert_matches_golden("style_toc_leader_without_page_numbers", &render_failure(CompileFailure::from(failures)));
}

#[test]
fn diagnostic_style_parse_toml() {
  // 閉じ引用符の無い文字列（style.toml の TOML 構文エラー）
  let toml = "[page]\nmargin_top = \"10mm\n";

  let Err(failures) = style::parse(toml, "diagnostics/style.toml") else {
    panic!("このケースは失敗するはず");
  };

  // config.toml と同形: cause 行は toml のメッセージだけ、位置は miette のラベル 1 回
  let rendered = render_failure(CompileFailure::from(failures));
  assert!(!rendered.contains("TOML parse error at line"), "{rendered}");
  assert_matches_golden("style_parse_toml", &rendered);
}

#[test]
fn diagnostic_config_parse_toml() {
  // 閉じ括弧の無い配列（config.toml の TOML 構文エラー）
  let source = MemoryProjectSource::new().with_text("diagnostics/config.toml", "sources = [\"a.sei\"\n");
  let config_path = ProjectPath::new("diagnostics/config.toml");

  let (result, _warnings) = project::config::load(&source, &config_path, &PathResolver::new(Path::new("diagnostics")));
  let Err(failures) = result else {
    panic!("このケースは失敗するはず");
  };

  // 位置は miette のラベルだけが示し、toml の自前スニペットを重ねない
  let rendered = render_failure(CompileFailure::from(failures));
  assert!(!rendered.contains("TOML parse error at line"), "{rendered}");
  assert_matches_golden("config_parse_toml", &rendered);
}

#[test]
fn diagnostic_config_removed_font_name() {
  // font_name を書いた config（未知キーとして拒否し、削除を案内する）
  let source = MemoryProjectSource::new()
    .with_text("diagnostics/config.toml", "[[font_configs.serif]]\nfont_name = \"MyFont\"\nfont_path = \"a.ttf\"\n");
  let config_path = ProjectPath::new("diagnostics/config.toml");

  let (result, _warnings) = project::config::load(&source, &config_path, &PathResolver::new(Path::new("diagnostics")));
  let Err(failures) = result else {
    panic!("このケースは失敗するはず");
  };

  // cause 行がキー名を、ラベルがキーの位置を、help が削除を示す
  let rendered = render_failure(CompileFailure::from(failures));
  assert!(rendered.contains("font_name"), "{rendered}");
  assert_matches_golden("config_removed_font_name", &rendered);
}

#[test]
fn diagnostic_config_unknown_top_level_key() {
  // トップレベルの未知キー（ファイル名・キー名・位置が診断から分かること）
  let source = MemoryProjectSource::new()
    .with_text("diagnostics/config.toml", "unknown_documentation_probe = true\nsources = [\"a.sei\"]\n");
  let config_path = ProjectPath::new("diagnostics/config.toml");

  let (result, _warnings) = project::config::load(&source, &config_path, &PathResolver::new(Path::new("diagnostics")));
  let Err(failures) = result else {
    panic!("このケースは失敗するはず");
  };
  let failure = CompileFailure::from(failures);

  assert_eq!(codes(&failure), vec!["project::config::parse_toml".to_string()]);
  let rendered = render_failure(failure);
  assert!(rendered.contains("diagnostics/config.toml:1:1"), "{rendered}");
  assert!(rendered.contains("unknown field `unknown_documentation_probe`"), "{rendered}");
  assert_matches_golden("config_unknown_top_level_key", &rendered);
}

#[test]
fn diagnostic_line_overflow_points_at_the_paragraph_in_its_own_source() {
  // 2 ソースのうち 2 番目の段落だけが分割できないコードで段の幅を超える
  let compilation = TestProject::builder()
    .sources(&[
      "tests/text/diagnostics/overflow_line_a.sei",
      "tests/text/diagnostics/overflow_line_b.sei",
    ])
    .build()
    .compile()
    .expect("はみ出しは致命的ではないはず");

  let warnings = warnings_with_code(&compilation, "typeset::overflow::line");
  assert_eq!(warnings.len(), 1, "横に 1 行だけはみ出すはず");
  let labels: Vec<_> = warnings[0].labels().expect("ソース位置のラベルを持つはず").collect();
  assert_eq!(labels.len(), 1);
  assert_eq!(labels[0].len(), 0, "ラベルは要素の開始位置に長さ 0 で置くはず");
  assert!(warnings[0].source_code().is_some(), "帰属するソースの本文を添えるはず");
  assert_matches_golden("overflow_line_across_sources", &render_warnings(&compilation, "typeset::overflow::line"));
}

#[test]
fn diagnostic_image_overflow_points_at_the_image_command() {
  let path = "tests/text/diagnostics/overflow_image.sei";
  let compilation = TestProject::builder()
    .sources(&[path])
    .asset("./tests/image/testimage4.png")
    .build()
    .compile()
    .expect("はみ出しは致命的ではないはず");

  let warnings = warnings_with_code(&compilation, "typeset::overflow::image");
  assert_eq!(warnings.len(), 1, "横に 1 回だけはみ出すはず: {:?}", all_messages(&compilation));
  assert_points_at(warnings[0], &fixture_text(path), r"\image");
  assert_matches_golden("overflow_image", &render_warnings(&compilation, "typeset::overflow::image"));
}

#[test]
fn diagnostic_math_overflow_points_at_the_environment() {
  let path = "tests/text/diagnostics/overflow_math.sei";
  let compilation = TestProject::builder().sources(&[path]).build().compile().expect("はみ出しは致命的ではないはず");

  let warnings = warnings_with_code(&compilation, "typeset::overflow::math");
  assert_eq!(warnings.len(), 1, "横に 1 回だけはみ出すはず");
  assert_points_at(warnings[0], &fixture_text(path), r"\begin{equation}");
  assert_matches_golden("overflow_math", &render_warnings(&compilation, "typeset::overflow::math"));
}

#[test]
fn block_overflow_warnings_use_the_indented_width() {
  // 引用の字下げ 200mm（左右）で、段幅 425mm の引用の利用幅は 25mm。表・画像（100mm）と数式（\text の 20 字）は
  // 利用幅を超えるが段幅には収まり、20mm の画像は利用幅に収まる
  let blocks = "\\begin{table}[widths=100mm]\n\\row{A}\n\\end{table}\n\\begin{figure}\n\
                \\image[width=100mm, height=10mm]{./tests/image/testimage4.png}\n\\end{figure}\n\
                \\begin{equation}\n\\text{あいうえおかきくけこさしすせそたちつてと}\n\\end{equation}\n";
  let fitting = "\\begin{figure}\n\\image[width=20mm, height=10mm]{./tests/image/testimage4.png}\n\\end{figure}\n";
  let compile = |source: String| {
    return TestProject::builder()
      .source_text(&source)
      .asset("./tests/image/testimage4.png")
      .style_toml(|table| test_support::set(table, "quote", "indent", "200mm"))
      .build()
      .compile()
      .expect("はみ出しは致命的ではないはず");
  };
  let codes = [
    "typeset::overflow::table",
    "typeset::overflow::image",
    "typeset::overflow::math",
  ];

  let inside = compile(format!("\\begin{{quote}}\n引用。\n{blocks}{fitting}\\end{{quote}}\n"));
  let outside = compile(format!("本文。\n{blocks}{fitting}"));

  for code in codes {
    assert_eq!(warnings_with_code(&inside, code).len(), 1, "引用の中は {code} が 1 件: {:?}", all_messages(&inside));
    assert!(
      warnings_with_code(&outside, code).is_empty(),
      "引用の外は {code} なし: {:?}",
      all_messages(&outside)
    );
  }
}

#[test]
fn image_without_size_in_exhausted_indents_warns_instead_of_vanishing() {
  // 段幅 425mm に左右 300mm の字下げで引用の利用幅は 0
  let compilation = TestProject::builder()
    .source_text(
      "\\begin{quote}\n引用。\n\\begin{figure}\n\\image{./tests/image/testimage4.png}\n\\end{figure}\n\\end{quote}\n",
    )
    .asset("./tests/image/testimage4.png")
    .style_toml(|table| test_support::set(table, "quote", "indent", "300mm"))
    .build()
    .compile()
    .expect("はみ出しは致命的ではないはず");

  let warnings = warnings_with_code(&compilation, "typeset::overflow::image");
  assert!(!warnings.is_empty(), "画像のはみ出しを警告するはず: {:?}", all_messages(&compilation));
}

#[test]
fn diagnostic_footnote_overflow_labels_each_footnote() {
  // 1 行の 2 つの脚注がページの高さを超える。ページ単位採番は本文パスを反復しても 1 件で同じラベルを持つ
  let path = "tests/text/diagnostics/overflow_footnote.sei";
  let source = fixture_text(path);
  let first = source.find(r"\footnote{一}").expect("fixture に含まれるはず");
  let second = source.find(r"\footnote{二}").expect("fixture に含まれるはず");
  for numbering in ["continuous", "per_page"] {
    let compilation = TestProject::builder()
      .sources(&[path])
      .style_toml(move |table| {
        test_support::set(table, "footnote", "font_size", "900pt");
        test_support::set(table, "footnote", "numbering", numbering);
      })
      .build()
      .compile()
      .expect("はみ出しは致命的ではないはず");

    let warnings = warnings_with_code(&compilation, "typeset::footnote::overflow");
    assert_eq!(warnings.len(), 1, "{numbering}: 行の脚注群は 1 件にまとまるはず");
    let labels: Vec<(usize, usize, Option<String>)> = warnings[0]
      .labels()
      .expect("ソース位置のラベルを持つはず")
      .map(|label| return (label.offset(), label.len(), label.label().map(str::to_owned)))
      .collect();
    assert_eq!(
      labels,
      vec![
        (first, 0, Some("footnote 1".to_owned())),
        (second, 0, Some("footnote 2".to_owned()))
      ],
      "{numbering}: 各 \\footnote の開始を指すはず"
    );
    assert!(warnings[0].source_code().is_some(), "帰属するソースの本文を添えるはず");
    if numbering == "continuous" {
      assert_matches_golden("overflow_footnote", &render_warnings(&compilation, "typeset::footnote::overflow"));
    }
  }
}

#[test]
fn code_block_line_overflow_points_at_the_code_environment() {
  let path = "tests/text/diagnostics/overflow_code.sei";
  let compilation = TestProject::builder().sources(&[path]).build().compile().expect("はみ出しは致命的ではないはず");

  let warnings = warnings_with_code(&compilation, "typeset::overflow::line");
  assert_eq!(warnings.len(), 1, "コードの 1 行だけがはみ出すはず");
  assert_points_at(warnings[0], &fixture_text(path), r"\begin{code}");
}

#[test]
fn toc_line_overflow_points_at_the_heading() {
  // 本文の見出しは和文なので折り返せるが、目次の項目は 1 行に組むので段の幅を超える
  let path = "tests/text/diagnostics/overflow_toc.sei";
  let compilation = TestProject::builder()
    .sources(&[path])
    .style_toml(|table| test_support::set(table, "toc", "enabled", true))
    .build()
    .compile()
    .expect("はみ出しは致命的ではないはず");

  let warnings = warnings_with_code(&compilation, "typeset::overflow::line");
  assert_eq!(warnings.len(), 1, "目次の項目だけがはみ出すはず: {:?}", all_messages(&compilation));
  assert_points_at(warnings[0], &fixture_text(path), r"\section");
}

#[test]
fn index_line_overflow_points_only_at_the_page() {
  // 索引の行は単一のソース要素に対応しないので、位置を捏造せずページだけで指す
  let compilation = TestProject::builder()
    .sources(&["tests/text/diagnostics/overflow_index.sei"])
    .build()
    .compile()
    .expect("はみ出しは致命的ではないはず");

  let warnings = warnings_with_code(&compilation, "typeset::overflow::line");
  assert_eq!(warnings.len(), 1, "索引の行だけがはみ出すはず");
  assert_eq!(warnings[0].labels().map_or(0, Iterator::count), 0, "ラベルを持たないはず");
  assert!(warnings[0].source_code().is_none(), "ソースの本文を添えないはず");
  let message = warnings[0].to_string();
  assert!(message.contains("line `"), "既存の文言のままのはず: {message}");
}
