//! `seiran_compiler::compile` が lib target の公開 API として呼べることを検証する統合テスト
//!
//! `MemoryProjectSource` に `/project/...` の資源を事前登録し、`compile` へ `/project` を明示して
//! `std::env::current_dir` に依存しない。最初のテストは相対 source パスがこの基準で解決されることも固定する。

mod common;

use std::path::{Path, PathBuf};

use common::{minimal_config_toml, read_test_font};
use miette::Diagnostic;
use seiran_compiler::{MemoryProjectSource, ProjectPath, test_support};

/// [`minimal_config_toml`] の先頭の `[[font_configs.serif]]` に任意の行を足した `config.toml` を組む。
fn minimal_config_toml_with_serif_extra(source_path: &str, extra_lines: &str) -> String {
  return common::config_toml_with_font_sections(
    source_path,
    "",
    &test_support::font_sections_with_serif_extra("/project/font.ttf", extra_lines),
  );
}

/// [`minimal_config_toml_with_serif_extra`] に `style_path` を足し、和文 6 種別を [`common::JAPANESE_FONT_PATH`] にした
/// `config.toml` を組む。
///
/// `extra_lines` に空文字を渡せば先頭の `[[font_configs.serif]]` は既定のままになる。
fn config_toml_with_style(source_path: &str, style_path: &str, extra_lines: &str) -> String {
  return common::config_toml_with_font_sections(
    source_path,
    &format!("style_path = \"{style_path}\"\n"),
    &common::with_japanese_slots(&test_support::font_sections_with_serif_extra("/project/font.ttf", extra_lines)),
  );
}

/// 脚注 1 行がページの高さを超える `style.toml` を組む（組版警告の再現用）。
///
/// `numbering` は `"continuous"` / `"per_page"`（後者は本文パスが不動点まで反復される）。
fn overflowing_footnote_style_toml(numbering: &str) -> String {
  return format!("[footnote]\nnumbering = \"{numbering}\"\nfont_size = \"900pt\"\n");
}

/// メモリ上のテストプロジェクトで相対パスを解決する基準ディレクトリを返す。
fn project_base_dir() -> &'static Path { return Path::new("/project"); }

#[test]
fn compile_is_callable_from_outside_the_crate_and_produces_a_publication() {
  let font_bytes = read_test_font();
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", minimal_config_toml("text.sei"))
    .with_text("/project/text.sei", "Hello, Seiran!")
    .with_bytes("/project/font.ttf", font_bytes)
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let compilation =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect("最小構成の compile は成功するはず");

  // Publication が確定し、警告の出る設定ではないので warnings は空
  assert!(!compilation.publication.pages().is_empty(), "本文が 1 ページ以上生成されるはず");
  assert!(compilation.warnings.is_empty(), "警告の出る設定ではないので空のはず");
  assert_eq!(compilation.dependencies.source_paths, vec![PathBuf::from("/project/text.sei")]);
  assert_eq!(compilation.dependencies.config_path, PathBuf::from("/project/config.toml"));
  assert_eq!(compilation.pdf_path, PathBuf::from("/project/out/out.pdf"));
}

#[test]
fn compile_orders_warnings_by_stage_config_before_font_before_typeset() {
  // config の警告（拡張子）・フォントの警告（script 不一致）・組版の警告
  // （脚注 1 行がページの高さを超える）を同時に起こす
  let font_bytes = read_test_font();
  let config = config_toml_with_style("/project/text.txt", "/project/style.toml", "script = \"kana\"");
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/style.toml", overflowing_footnote_style_toml("continuous"))
    .with_text("/project/text.txt", "本文\\footnote{はみ出す脚注}。")
    .with_bytes("/project/font.ttf", font_bytes)
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let compilation =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect("いずれも致命的ではないはず");

  let codes: Vec<String> = compilation
    .warnings
    .iter()
    .map(|report| return report.code().expect("警告も leaf の診断コードを持つはず").to_string())
    .collect();
  assert_eq!(codes.first().map(String::as_str), Some("project::config::source_extension"), "{codes:?}");
  let font_end = codes
    .iter()
    .position(|code| return code.starts_with("typeset::footnote::"))
    .expect("組版の警告が最後のまとまりとして並ぶはず");
  assert!(font_end > 1, "GSUB / GPOS の script 不一致が警告として返るはず: {codes:?}");
  assert!(
    codes[1..font_end].iter().all(|code| return code.starts_with("typeset::font::script::")),
    "config の警告とフォントの警告が組版の警告より前に並ぶはず: {codes:?}"
  );
  assert!(
    // 900pt の脚注は 1 字ごとの行が段の幅も超えるので、行のはみ出しも同じまとまりに並ぶ
    codes[font_end..]
      .iter()
      .all(|code| return code.starts_with("typeset::footnote::") || code.starts_with("typeset::overflow::")),
    "組版の警告は末尾にまとまるはず: {codes:?}"
  );
  assert!(
    compilation
      .warnings
      .iter()
      .all(|report| return report.severity() == Some(miette::Severity::Warning)),
    "warning severity だけを持つはず"
  );
}

#[test]
fn compile_returns_a_typeset_warning_for_a_footnote_that_does_not_fit_the_page() {
  // 脚注 1 行がページの高さを超える style.toml（本文自体は組版できる）
  let font_bytes = read_test_font();
  let config = config_toml_with_style("/project/text.sei", "/project/style.toml", "");
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/style.toml", overflowing_footnote_style_toml("continuous"))
    .with_text("/project/text.sei", "本文\\footnote{はみ出す脚注}。")
    .with_bytes("/project/font.ttf", font_bytes)
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let compilation =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect("はみ出しは致命的ではないはず");

  let reports: Vec<&(dyn Diagnostic + 'static)> = compilation.warnings.iter().collect();
  let codes: Vec<String> = reports
    .iter()
    .map(|report| return report.code().expect("警告も leaf の診断コードを持つはず").to_string())
    .collect();
  // 900pt の脚注は 1 字ごとの行が段の幅も超える（行のはみ出しは別の code で数えない）
  let footnote_codes: Vec<&String> =
    codes.iter().filter(|code| return code.starts_with("typeset::footnote::")).collect();
  assert_eq!(footnote_codes, vec!["typeset::footnote::overflow"], "{codes:?}");
  assert!(
    reports.iter().all(|report| return report.severity() == Some(miette::Severity::Warning)),
    "warning severity だけを持つはず"
  );
  assert!(
    format!("{}", reports[0]).contains("footnote 1"),
    "どの脚注がはみ出したかがメッセージから分かるはず: {}",
    reports[0]
  );
}

#[test]
fn per_page_footnote_numbering_does_not_duplicate_typeset_warnings() {
  // ページ単位採番は本文パスを不動点まで反復する（同じ問題を毎パス報告しない）
  let font_bytes = read_test_font();
  let config = config_toml_with_style("/project/text.sei", "/project/style.toml", "");
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/style.toml", overflowing_footnote_style_toml("per_page"))
    .with_text("/project/text.sei", "本文\\footnote{はみ出す脚注}。")
    .with_bytes("/project/font.ttf", font_bytes)
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let compilation =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect("はみ出しは致命的ではないはず");

  let codes: Vec<String> = compilation
    .warnings
    .iter()
    .map(|report| return report.code().expect("警告も leaf の診断コードを持つはず").to_string())
    .collect();
  let footnote_codes: Vec<&String> =
    codes.iter().filter(|code| return code.starts_with("typeset::footnote::")).collect();
  assert_eq!(footnote_codes, vec!["typeset::footnote::overflow"], "{codes:?}");
}

/// 警告の列から `code` を集める。
fn warning_codes(warnings: &seiran_compiler::Warnings) -> Vec<String> {
  return warnings
    .iter()
    .map(|warning| return warning.code().expect("警告も leaf の診断コードを持つはず").to_string())
    .collect();
}

#[test]
fn compile_failure_keeps_config_warnings_when_config_validation_fails() {
  // `.txt` のソースを宣言するが登録しない（拡張子の警告とパス解決の違反が同時に出る）
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", minimal_config_toml("/project/text.txt"))
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let failure =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect_err("存在しないソースは失敗するはず");

  assert!(failure.diagnostics().count() >= 1, "error の集合は非空のまま");
  assert_eq!(warning_codes(failure.warnings()), vec!["project::config::source_extension".to_string()]);
}

#[test]
fn compile_failure_keeps_config_warnings_when_the_style_cannot_be_parsed() {
  // config は通るが style.toml が TOML として壊れている
  let config = config_toml_with_style("/project/text.txt", "/project/style.toml", "");
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/style.toml", "x = \n")
    .with_text("/project/text.txt", "Hello, Seiran!")
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let failure =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect_err("壊れた style は失敗するはず");

  assert_eq!(failure.code().expect("leaf の診断コードを持つはず").to_string(), "style::parse_toml");
  assert_eq!(warning_codes(failure.warnings()), vec!["project::config::source_extension".to_string()]);
}

#[test]
fn compile_failure_keeps_config_warnings_when_parsing_fails() {
  // `.txt` 入力に未知コマンドを足す
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", minimal_config_toml("/project/text.txt"))
    .with_text("/project/text.txt", "\\unknowncommand{x}")
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let failure =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect_err("未知コマンドは失敗するはず");

  let primary = failure.code().expect("leaf の診断コードを持つはず").to_string();
  assert!(primary.starts_with("frontend::"), "主診断は frontend の leaf: {primary}");
  assert_eq!(warning_codes(failure.warnings()), vec!["project::config::source_extension".to_string()]);
}

/// 画像 fixture（`tests/image/testimage5.png`）の実バイト列。
fn read_test_image() -> Vec<u8> {
  let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(2)
    .expect("crates/seiran-compiler の 2 階層上がワークスペースルート");
  return std::fs::read(workspace_root.join("tests/image/testimage5.png"))
    .expect("tests/image/testimage5.png を読めるはず");
}

/// 1 枚の画像を参照する figure 環境の本文を組む。
fn figure_source(image_path: &str) -> String {
  return format!("\\begin{{figure}}\n\\image[width=80mm]{{{image_path}}}\n\\caption{{図}}\n\\end{{figure}}\n");
}

#[test]
fn compile_failure_keeps_font_warnings_when_font_validation_fails() {
  // serif に script 不一致（警告）と、可変でないフォントへの軸指定（違反）を同時に書く
  let config = minimal_config_toml_with_serif_extra(
    "/project/text.sei",
    "script = \"kana\"\nvariation_axes = [{ name = \"wght\", value = 400.0 }]",
  );
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/text.sei", "Hello, Seiran!")
    .with_bytes("/project/font.ttf", read_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let failure =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect_err("軸の違反は失敗するはず");

  // 同じ検証段の違反があっても、独立に確定した script の警告は残る
  let primary = failure.code().expect("leaf の診断コードを持つはず").to_string();
  assert!(primary.starts_with("typeset::font::validation::"), "主診断はフォント検証の leaf: {primary}");
  let codes = warning_codes(failure.warnings());
  assert!(!codes.is_empty(), "script 不一致の警告が残るはず");
  assert!(codes.iter().all(|code| return code.starts_with("typeset::font::script::")), "{codes:?}");
}

/// `vendor/fonts/NotoSans[wdth,wght].ttf`（`fvar` を持つ可変フォント）のバイト列を読み、テーブルディレクトリの
/// `fvar` レコード 16 バイト（tag / checksum / offset / length）を `patch` で書き換えて返す。
///
/// sfnt のヘッダは 12 バイトで numTables が 4〜5 バイト目、以後 16 バイトのレコードが並ぶ。
fn variable_font_with_patched_fvar_record(patch: impl FnOnce(&mut [u8])) -> Vec<u8> {
  let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(2)
    .expect("crates/seiran-compiler の 2 階層上がワークスペースルート");
  let mut font = std::fs::read(workspace_root.join("vendor/fonts/NotoSans[wdth,wght].ttf")).expect(
    "vendor/fonts/NotoSans[wdth,wght].ttf を読めるはず（tools/fetch-test-assets.sh の実行が必要な場合があります）",
  );
  let table_count = usize::from(u16::from_be_bytes([font[4], font[5]]));
  let record = (0..table_count)
    .map(|index| return 12 + 16 * index)
    .find(|&position| return font[position..position + 4] == *b"fvar")
    .expect("NotoSans[wdth,wght] には fvar のレコードがあるはず");
  patch(&mut font[record..record + 16]);
  return font;
}

/// `failure` の全診断の code を出現順に集める。
fn diagnostic_codes(failure: &seiran_compiler::CompileFailure) -> Vec<String> {
  return failure
    .diagnostics()
    .map(|diagnostic| return diagnostic.code().expect("leaf の診断コードを持つはず").to_string())
    .collect();
}

#[test]
fn compile_rejects_an_fvar_record_whose_length_runs_past_the_file() {
  // 19 種別すべてが、fvar レコードの length をファイル範囲外まで伸ばしたフォントを指す。
  // serif だけ軸を指定しても「可変フォントではない」にならない
  let font = variable_font_with_patched_fvar_record(|record| {
    record[12..16].copy_from_slice(&0xffff_fff0u32.to_be_bytes());
  });
  let config = minimal_config_toml_with_serif_extra(
    "/project/text.sei",
    "variation_axes = [{ name = \"wght\", value = 400.0 }, { name = \"wdth\", value = 100.0 }]",
  );
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/text.sei", "Hello, Seiran!")
    .with_bytes("/project/font.ttf", font);
  let config_path = ProjectPath::new("/project/config.toml");

  let failure = seiran_compiler::compile(&source, &config_path, project_base_dir())
    .expect_err("範囲外を指す fvar は静的フォントとして通さない");

  // 1 件目で打ち切らず、全種別ぶん fvar の破損を指す。数式種別は MATH が無いことも続けて報告する
  let codes = diagnostic_codes(&failure);
  assert_eq!(codes.len(), 20, "19 フォント種別の fvar 破損 + 数式フォントの MATH 欠落: {codes:?}");
  let table_range = codes.iter().filter(|code| return *code == "typeset::font::validation::table_range").count();
  assert_eq!(table_range, 19, "{codes:?}");
  assert!(codes.iter().any(|code| return code == "typeset::font::validation::missing_math_table"), "{codes:?}");
}

#[test]
fn compile_rejects_a_math_font_without_math_table_even_without_math() {
  // 数式フォントだけを MATH を持たない可変フォントへ差し替え、軸も指定しない。本文に数式は無い
  let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(2)
    .expect("crates/seiran-compiler の 2 階層上がワークスペースルート");
  let text_font = std::fs::read(workspace_root.join("vendor/fonts/STIXTwoText[wght].ttf")).expect(
    "vendor/fonts/STIXTwoText[wght].ttf を読めるはず（tools/fetch-test-assets.sh の実行が必要な場合があります）",
  );
  let font_sections = test_support::font_sections("/project/font.ttf").replace(
    "[font_configs.math]\nfont_path = \"/project/font.ttf\"",
    "[font_configs.math]\nfont_path = \"/project/text.ttf\"",
  );
  let config = common::config_toml_with_font_sections("/project/text.sei", "", &font_sections);
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/text.sei", "Hello, Seiran!")
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes("/project/text.ttf", text_font);
  let config_path = ProjectPath::new("/project/config.toml");

  let failure = seiran_compiler::compile(&source, &config_path, project_base_dir())
    .expect_err("MATH を持たない数式フォントは数式の有無に関わらず拒否する");

  // 同じ数式フォントの軸指定漏れと MATH 欠落を、打ち切らずに宣言順で報告する
  assert_eq!(
    diagnostic_codes(&failure),
    [
      "typeset::font::validation::missing_variation_axes",
      "typeset::font::validation::missing_math_table",
    ]
  );
  let primary = failure.diagnostics().next().expect("主診断があるはず").to_string();
  assert!(primary.starts_with("`math`: "), "数式フォントの違反として帰属する: {primary}");
}

#[test]
fn compile_failure_keeps_confirmed_warnings_when_an_image_is_missing() {
  // config の警告（拡張子）とフォントの警告（script 不一致）が確定した後、画像の読込で失敗する
  let config = minimal_config_toml_with_serif_extra("/project/text.txt", "script = \"kana\"");
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/text.txt", figure_source("missing.png"))
    .with_bytes("/project/font.ttf", read_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let failure =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect_err("読めない画像は失敗するはず");

  assert_eq!(failure.code().expect("leaf の診断コードを持つはず").to_string(), "typeset::image::read_image");
  let codes = warning_codes(failure.warnings());
  assert_eq!(codes.first().map(String::as_str), Some("project::config::source_extension"), "{codes:?}");
  assert!(codes.len() >= 2, "フォントの警告も残るはず: {codes:?}");
  assert!(codes[1..].iter().all(|code| return code.starts_with("typeset::font::script::")), "{codes:?}");
}

#[test]
fn compile_failure_does_not_keep_layout_warnings() {
  // 脚注がはみ出す style（成功すれば組版の警告が出る）で、画像の読込に失敗させる
  let config = config_toml_with_style("/project/text.sei", "/project/style.toml", "");
  let body = format!("本文\\footnote{{はみ出す脚注}}。\n{}", figure_source("missing.png"));
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/style.toml", overflowing_footnote_style_toml("per_page"))
    .with_text("/project/text.sei", body)
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let failure =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect_err("読めない画像は失敗するはず");

  // 配置由来の警告は組版が成功したときにしか確定しないので、失敗には現れない
  let codes = warning_codes(failure.warnings());
  assert!(
    !codes.iter().any(|code| return code.starts_with("typeset::footnote::")),
    "配置由来の警告は失敗に添えない: {codes:?}"
  );
}

#[test]
fn compile_resolves_relative_config_path_source_and_image_against_base_dir() {
  // config_path・source・画像のすべてを相対で書き、base_dir=/project だけを絶対にする
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", minimal_config_toml("text.sei"))
    .with_text("/project/text.sei", figure_source("fig/a.png"))
    .with_bytes("/project/fig/a.png", read_test_image())
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("config.toml");

  let compilation = seiran_compiler::compile(&source, &config_path, project_base_dir())
    .expect("相対 config_path でも base_dir 基準で読めるはず");

  // manifest はすべて解決済み。dependencies.config_path が絶対になるのが唯一の意味的な差分
  assert_eq!(compilation.dependencies.config_path, PathBuf::from("/project/config.toml"));
  assert_eq!(compilation.dependencies.source_paths, vec![PathBuf::from("/project/text.sei")]);
  assert_eq!(compilation.dependencies.image_paths, vec![PathBuf::from("/project/fig/a.png")]);
  assert_eq!(source.read_count("/project/fig/a.png"), 1, "画像は解決済みキーで 1 回だけ読むはず");
}

#[test]
fn compile_reports_the_resolved_config_path_when_a_relative_config_is_missing() {
  let source = MemoryProjectSource::new();
  let config_path = ProjectPath::new("config.toml");

  let failure = seiran_compiler::compile(&source, &config_path, project_base_dir())
    .expect_err("未登録の設定ファイルは失敗するはず");

  assert_eq!(failure.diagnostics().count(), 1);
  assert_eq!(
    failure.code().expect("leaf の診断コードを持つはず").to_string(),
    "project::config::read_file",
    "先頭は phase wrapper ではなく leaf の code"
  );
  // 診断に現れる config_path は base_dir で解決した後の値（振る舞いの差分の明示的な固定）
  let message = failure.diagnostics().next().expect("主診断があるはず").to_string();
  assert!(message.contains("/project/config.toml"), "解決後の config_path が診断に出るはず: {message}");
}

#[test]
fn compile_reads_an_image_once_when_it_is_spelled_two_ways() {
  let body = format!("{}{}", figure_source("fig/./a.png"), figure_source("fig/a.png"));
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", minimal_config_toml("text.sei"))
    .with_text("/project/text.sei", body)
    .with_bytes("/project/fig/a.png", read_test_image())
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let compilation =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect("compile は成功するはず");

  // 正規化後に 1 件へ畳まれ、manifest も 1 件・読込も 1 回
  assert_eq!(compilation.dependencies.image_paths, vec![PathBuf::from("/project/fig/a.png")]);
  assert_eq!(source.read_count("/project/fig/a.png"), 1);
}

#[test]
fn compile_reads_a_font_once_when_it_is_spelled_two_ways() {
  // 1 種別だけ `fonts/./font.ttf`、残り 18 種別は `fonts/font.ttf` を指す
  let font_sections = test_support::font_sections("fonts/font.ttf").replacen(
    "font_path = \"fonts/font.ttf\"",
    "font_path = \"fonts/./font.ttf\"",
    1,
  );
  let config = common::config_toml_with_font_sections("text.sei", "", &font_sections);
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/text.sei", "Hello, Seiran!")
    .with_bytes("/project/fonts/font.ttf", read_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let compilation =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect("compile は成功するはず");

  assert_eq!(compilation.dependencies.font_paths, vec![PathBuf::from("/project/fonts/font.ttf")]);
  assert_eq!(source.read_count("/project/fonts/font.ttf"), 1, "表記が違っても同じフォントは 1 回だけ読むはず");
}

/// `style.toml` と本文を与えて組版し、成果を返す（`image.png` は 1 枚登録しておく）。
fn compile_with_style(style_toml: &str, body: &str) -> seiran_compiler::Compilation {
  let config = config_toml_with_style("/project/text.sei", "/project/style.toml", "");
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", config)
    .with_text("/project/style.toml", style_toml)
    .with_text("/project/text.sei", body)
    .with_bytes("/project/image.png", read_test_image())
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");
  return seiran_compiler::compile(&source, &config_path, project_base_dir()).expect("はみ出しは致命的ではないはず");
}

/// 段の幅を大きく超える 1 行のインラインコード。
fn overflowing_code() -> String { return format!("\\code{{{}}}\n", "abcdefghij".repeat(20)); }

/// 警告のうち `code` を持つものの本文。
fn warning_messages(warnings: &seiran_compiler::Warnings, code: &str) -> Vec<String> {
  return warnings
    .iter()
    .filter(|warning| return warning.code().is_some_and(|c| return c.to_string() == code))
    .map(|warning| return warning.to_string())
    .collect();
}

#[test]
fn compile_warns_when_inline_code_overflows_the_line() {
  let compilation = compile_with_style("", &overflowing_code());

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::line"]);
  let message = &warning_messages(&compilation.warnings, "typeset::overflow::line")[0];
  assert!(message.contains("on page 1"), "印字ページ番号が出るはず: {message}");
  assert!(message.contains("horizontally"), "超過方向が出るはず: {message}");
  assert!(message.contains("abcdefghij"), "行の抜粋が出るはず: {message}");
}

#[test]
fn compile_warns_when_text_in_math_overflows_the_line() {
  let compilation = compile_with_style("", &format!("$\\text{{{}}}$\n", "long text ".repeat(30)));

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::line"]);
  let message = &warning_messages(&compilation.warnings, "typeset::overflow::line")[0];
  assert!(message.contains("horizontally"), "超過方向が出るはず: {message}");
}

#[test]
fn compile_warns_when_an_image_is_taller_than_the_page() {
  let body = "\\begin{figure}\n\\image[width=50pt,height=1000pt]{image.png}\n\\end{figure}\n";

  let compilation = compile_with_style("", body);

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::image"]);
  let message = &warning_messages(&compilation.warnings, "typeset::overflow::image")[0];
  assert!(message.contains("image.png"), "画像のパスが出るはず: {message}");
  assert!(message.contains("vertically"), "超過方向が出るはず: {message}");
}

#[test]
fn compile_does_not_warn_when_content_fits_after_line_and_page_breaks() {
  // 両端揃えで折り返す段落を改ページが起きる量だけ積み、収まる図を添える
  let paragraph = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor. ".repeat(6);
  let body = format!("{}{}", format!("{paragraph}\n\n").repeat(40), figure_source("image.png"));

  let compilation = compile_with_style("", &body);

  let codes = warning_codes(&compilation.warnings);
  assert!(compilation.publication.pages().len() > 1, "改ページが起きる量のはず");
  assert!(!codes.iter().any(|code| return code.starts_with("typeset::overflow::")), "{codes:?}");
}

#[test]
fn per_page_footnote_numbering_does_not_duplicate_overflow_warnings() {
  // ページ単位採番は本文パスを不動点まで反復する（同じ行を毎パス報告しない）
  let body = format!("本文\\footnote{{脚注}}。\n\n{}", overflowing_code());

  let compilation = compile_with_style("[footnote]\nnumbering = \"per_page\"\n", &body);

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::line"]);
}

#[test]
fn compile_warns_when_table_columns_exceed_the_column_width() {
  let body = "\\begin{table}[widths=400pt 400pt]\n\\row{a & b}\n\\end{table}\n";

  let compilation = compile_with_style("", body);

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::table"]);
  let message = &warning_messages(&compilation.warnings, "typeset::overflow::table")[0];
  assert!(message.contains("on page 1"), "印字ページ番号が出るはず: {message}");
  assert!(message.contains("horizontally"), "超過方向が出るはず: {message}");
}

#[test]
fn compile_warns_when_unbreakable_code_overflows_a_fixed_column() {
  let body = "\\begin{table}[widths=20pt]\n\\row{\\code{abcdefghijabcdefghij}}\n\\end{table}\n";

  let compilation = compile_with_style("", body);

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::table_row"]);
  let warning = compilation.warnings.iter().next().expect("警告が 1 件あるはず");
  let offsets: Vec<usize> = warning.labels().expect("ラベルを持つはず").map(|label| return label.offset()).collect();
  assert_eq!(
    offsets,
    vec![body.find("\\row").expect("本文に \\row があるはず")],
    "ラベルは行の開始位置を指すはず"
  );
}

#[test]
fn compile_warns_when_decimal_values_overflow_a_fixed_column() {
  let body = "\\begin{table}[columns=decimal, widths=10pt]\n\\row{\\num{12345.678}}\n\\end{table}\n";

  let compilation = compile_with_style("", body);

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::table_row"]);
}

#[test]
fn compile_does_not_warn_for_decimal_values_in_an_auto_column() {
  let body = "\\begin{table}[columns=decimal]\n\\row{\\num{12345.678}}\n\\row{\\num{1}}\n\\end{table}\n";

  let compilation = compile_with_style("", body);

  assert_eq!(warning_codes(&compilation.warnings), Vec::<String>::new());
}

#[test]
fn compile_warns_on_every_row_when_padding_leaves_no_content_width() {
  let body = "\\begin{table}[widths=5pt]\n\\row{a}\n\\row{b}\n\\end{table}\n";

  let compilation = compile_with_style("[table]\ncell_padding = \"4pt\"\n", body);

  assert_eq!(
    warning_codes(&compilation.warnings),
    vec![
      "typeset::overflow::table_row",
      "typeset::overflow::table_row"
    ]
  );
}

#[test]
fn compile_warns_once_when_a_table_row_is_taller_than_the_page() {
  let body = format!(
    "\\begin{{table}}[widths=60pt]\n\\head{{\\row{{H}}}}\n\\row{{{}}}\n\\end{{table}}\n",
    "ab ".repeat(3000)
  );

  let compilation = compile_with_style("", &body);

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::table_row"]);
  let message = &warning_messages(&compilation.warnings, "typeset::overflow::table_row")[0];
  assert!(message.contains("vertically"), "超過方向が出るはず: {message}");
  // 空のページにも入らない行は送らないので、ヘッダだけのページを作らずヘッダと同じページに置く
  assert_eq!(compilation.publication.pages().len(), 1);
}

#[test]
fn compile_does_not_warn_when_wrapped_tables_fit() {
  // Auto 列は折り返さないので短い見出し語だけを置き、長い文は Flex / Fixed / Ratio 列で折り返させる
  let cell = "吾輩は猫である。名前はまだ無い。Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(4);
  let flex_rows = format!("\\row{{項目 & {cell}}}\n").repeat(30);
  let mixed_rows = format!("\\row{{{cell} & {cell}}}\n").repeat(30);
  let body = format!(
    "\\begin{{table}}[widths=auto *]\n{flex_rows}\\end{{table}}\n\n\\begin{{table}}[widths=30mm 0.3]\n{mixed_rows}\\end{{table}}\n"
  );

  let compilation = compile_with_style("", &body);

  let codes = warning_codes(&compilation.warnings);
  assert!(compilation.publication.pages().len() > 1, "改ページが起きる量のはず");
  assert!(!codes.iter().any(|code| return code.starts_with("typeset::overflow::")), "{codes:?}");
}

#[test]
fn per_page_footnote_numbering_does_not_duplicate_table_overflow_warnings() {
  // ページ単位採番は本文パスを不動点まで反復する（同じ行を毎パス報告しない）
  let body =
    "本文\\footnote{脚注}。\n\n\\begin{table}[widths=20pt]\n\\row{\\code{abcdefghijabcdefghij}}\n\\end{table}\n";

  let compilation = compile_with_style("[footnote]\nnumbering = \"per_page\"\n", body);

  assert_eq!(warning_codes(&compilation.warnings), vec!["typeset::overflow::table_row"]);
}

#[test]
fn compile_rejects_svg_external_reference_without_reading_it() {
  // 参照先の PNG は登録済み（実在する）だが、SVG からの外部参照は読まずに拒否する
  let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image href="b.png" width="100" height="100"/></svg>"#;
  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", minimal_config_toml("text.sei"))
    .with_text("/project/text.sei", figure_source("fig/a.svg"))
    .with_text("/project/fig/a.svg", svg)
    .with_bytes("/project/fig/b.png", read_test_image())
    .with_bytes("/project/font.ttf", read_test_font())
    .with_bytes(common::JAPANESE_FONT_PATH, common::read_japanese_test_font());
  let config_path = ProjectPath::new("/project/config.toml");

  let failure =
    seiran_compiler::compile(&source, &config_path, project_base_dir()).expect_err("外部参照は失敗するはず");

  assert_eq!(
    failure.code().expect("leaf の診断コードを持つはず").to_string(),
    "typeset::image::svg_external_reference"
  );
  assert_eq!(source.read_count("/project/fig/b.png"), 0, "参照先は読まないはず");
}
