//! tracing イベントの統合テスト。
//!
//! `-vvv` が有効化する TRACE が実際に出ること、`RUST_LOG` 相当の target 単位指定で領域を絞れること、
//! 同じ入力に対する発行順が実行ごとに同一であること、DEBUG では 1 件も出ないことを検証する。
//! 併せて、phase が span の prefix として全行に付くこと、同じ工程が 2 回報告されないことを検証する。
//! 工程ごとに開始と `status` / `elapsed` 付きの終了が出ること、失敗した工程も両方を持ち診断本文を
//! 複製しないことを検証する。

use std::{
  io,
  path::Path,
  sync::{Arc, Mutex},
};

use seiran_compiler::{Compilation, CompileFailure, MemoryProjectSource, ProjectPath, test_support};
use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

/// 行分割とシェーピングの TRACE だけを通すフィルタ（`RUST_LOG` の target 単位指定と同じ形）。
const TRACE_FILTER: &str = "seiran_compiler::typeset::breaking=trace,seiran_compiler::typeset::boxing=trace";

/// 同じ target を DEBUG までに留めるフィルタ（TRACE が出ないことの対照）。
const DEBUG_FILTER: &str = "seiran_compiler::typeset::breaking=debug,seiran_compiler::typeset::boxing=debug";

/// compiler crate 全体の INFO を通すフィルタ（ファイルが既定で記録する工程）。
const INFO_FILTER: &str = "seiran_compiler=info";

/// compiler crate 全体の DEBUG を通すフィルタ（CLI の `-vv` が compiler に対して張るものと同じ形）。
const DEBUG_ALL_FILTER: &str = "seiran_compiler=debug";

/// 行分割・シェーピング・字送り調整の各経路を通す入力。
const SOURCE: &str =
  "日本語とEnglishが直接隣接する段落。「約物」も入れる。\n\n\\bold{2 段落目}も置いて行分割を働かせる。\n";

/// 和文フォント（`vendor/fonts/`）を読む。
///
/// 約物の正規化・約物境界のアキは全角約物を持つフォントでしか働かない（半角約物を積むフォントは
/// 対象外と判定される）ため、共有ヘルパの数式フォントではなく和文フォントを使う。
fn read_japanese_test_font() -> Vec<u8> { return read_vendor_font("NotoSerifJP[wght].ttf"); }

/// `vendor/fonts/` のフォント `file_name` を読む（初回は `tools/fetch-test-assets.sh` の実行が必要）。
fn read_vendor_font(file_name: &str) -> Vec<u8> {
  let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(2)
    .expect("crates/seiran-compiler の 2 階層上がワークスペースルート");
  let path = workspace_root.join("vendor/fonts").join(file_name);
  return std::fs::read(&path)
    .expect("vendor/fonts のフォントを読めるはず（tools/fetch-test-assets.sh の実行が必要な場合があります）");
}

/// 和文フォント（バリアブルフォント）を数式以外の 18 種別に、MATH を持つ数式フォントを数式種別に割り当てた
/// `config.toml` を組む。
///
/// 和文フォントには `wght` 軸の指定が要る（軸を持つフォントで未指定だと検証が `MissingVariationAxes` で落ちる）。
/// 数式フォントは MATH テーブルが必須なので和文フォントを使えない。
fn japanese_config_toml() -> String {
  let sections = test_support::font_sections("/project/font.ttf")
    .replace(
      "font_path = \"/project/font.ttf\"\n",
      "font_path = \"/project/font.ttf\"\nvariation_axes = [{ name = \"wght\", value = 400.0 }]\n",
    )
    .replace(
      "[font_configs.math]\nfont_path = \"/project/font.ttf\"\nvariation_axes = [{ name = \"wght\", value = 400.0 }]\n",
      "[font_configs.math]\nfont_path = \"/project/math.ttf\"\n",
    );
  return format!(
    "sources = [\"/project/text.sei\"]\n\n{}{}{sections}",
    test_support::valid_pdf_section(),
    test_support::valid_output_section("out", "/project/out"),
  );
}

/// テスト中に発行されたログを溜めるライター。
#[derive(Clone, Default)]
struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl CapturedLog {
  /// 溜まったログを文字列として取り出す。
  fn contents(&self) -> String {
    let buffer = self.0.lock().expect("ログバッファの lock は毒されていないはず");
    return String::from_utf8(buffer.clone()).expect("ログは UTF-8 のはず");
  }
}

impl io::Write for CapturedLog {
  #[expect(
    clippy::unwrap_in_result,
    reason = "lock が毒されるのはテストスレッドが panic したときだけで、そのときテストは既に失敗している"
  )]
  fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
    return self.0.lock().expect("ログバッファの lock は毒されていないはず").write(buf);
  }

  #[expect(
    clippy::unwrap_in_result,
    reason = "lock が毒されるのはテストスレッドが panic したときだけで、そのときテストは既に失敗している"
  )]
  fn flush(&mut self) -> io::Result<()> {
    return self.0.lock().expect("ログバッファの lock は毒されていないはず").flush();
  }
}

impl<'a> MakeWriter<'a> for CapturedLog {
  type Writer = Self;

  fn make_writer(&'a self) -> Self::Writer { return self.clone(); }
}

/// 指定フィルタの subscriber を張って `text` を本文に 1 回コンパイルし、出力されたログと結果を返す。
///
/// subscriber は `set_default`（thread-local）で入れ、global default を汚さない。event / span を rayon の
/// 並列 closure に置かない不変条件（`docs/architecture.md` seiran 節）により worker thread で発行される
/// event は無く、thread-local の捕捉から漏れる行も無い。時刻・ANSI は再現比較のため無効にする。
fn capture_compile_log(filter: &str, text: &str) -> (String, Result<Compilation, CompileFailure>) {
  let captured = CapturedLog::default();
  let subscriber = tracing_subscriber::fmt()
    .compact()
    .with_env_filter(EnvFilter::new(filter))
    .with_target(true)
    .with_ansi(false)
    .without_time()
    .with_writer(captured.clone())
    .finish();

  let _guard = tracing::subscriber::set_default(subscriber);

  let source = MemoryProjectSource::new()
    .with_text("/project/config.toml", japanese_config_toml())
    .with_text("/project/text.sei", text)
    .with_bytes("/project/font.ttf", read_japanese_test_font())
    .with_bytes("/project/math.ttf", read_vendor_font("STIXTwoMath-Regular.ttf"));
  let config_path = ProjectPath::new("/project/config.toml");
  let result = seiran_compiler::compile(&source, &config_path, Path::new("/project"));

  return (captured.contents(), result);
}

/// 指定フィルタの subscriber を張って [`SOURCE`] を 1 回コンパイルし、出力されたログを返す。
fn compile_and_capture_log(filter: &str) -> String {
  let (log, result) = capture_compile_log(filter, SOURCE);
  result.expect("compile は成功するはず");
  return log;
}

#[test]
fn trace_reports_each_line_and_each_glyph() {
  let log = compile_and_capture_log(TRACE_FILTER);

  assert!(log.contains("evaluated a line-break candidate"), "breakpoint 候補ごとの TRACE が出るはず");
  assert!(log.contains("committed a line"), "確定した行ごとの TRACE が出るはず");
  assert!(log.contains("shaped a text run"), "シェーピング run ごとの TRACE が出るはず");
  assert!(log.contains("shaped a glyph"), "グリフ 1 個ごとの TRACE が出るはず");
  assert!(log.contains("badness="), "確定した行に badness が載るはず");
  assert!(log.contains("x_advance_units="), "グリフに advance が載るはず");
}

#[test]
fn trace_target_filter_selects_a_single_area() {
  let line_breaking_only = compile_and_capture_log("seiran_compiler::typeset::boxing::break_lines=trace");
  let shaping_only =
    compile_and_capture_log("seiran_compiler::typeset::boxing=trace,seiran_compiler::typeset::boxing::break_lines=off");

  assert!(line_breaking_only.contains("committed a line"));
  assert!(!line_breaking_only.contains("shaped a glyph"), "行分割だけに絞れるはず");
  assert!(shaping_only.contains("shaped a glyph"));
  assert!(!shaping_only.contains("committed a line"), "シェーピングだけに絞れるはず");
}

#[test]
fn trace_order_is_identical_across_runs() {
  let first = compile_and_capture_log(TRACE_FILTER);
  let second = compile_and_capture_log(TRACE_FILTER);

  assert_eq!(first, second, "同じ入力に対する TRACE の行順・内容は実行ごとに同一のはず");
}

#[test]
fn debug_level_emits_no_trace_event() {
  let log = compile_and_capture_log(DEBUG_FILTER);

  for message in [
    "evaluated a line-break candidate",
    "committed a line",
    "shaped a text run",
    "shaped a glyph",
    "trimmed built-in punctuation spacing",
    "inserted spacing at a punctuation boundary",
    "inserted Japanese-Latin spacing",
  ] {
    assert!(!log.contains(message), "DEBUG では TRACE イベント {message:?} を出さないはず");
  }
}

#[test]
fn trace_reports_spacing_adjustments_seiran_applies() {
  let log = compile_and_capture_log(TRACE_FILTER);

  assert!(log.contains("trimmed built-in punctuation spacing"), "約物の正規化が TRACE に出るはず");
  assert!(log.contains("inserted spacing at a punctuation boundary"), "約物境界のアキが TRACE に出るはず");
  assert!(log.contains("inserted Japanese-Latin spacing"), "和欧文間アキが TRACE に出るはず");
}

/// 行 `line` が span の prefix `prefix`（`compile:input:` 等）を持つか。
///
/// compact 形式は prefix の直後に空白を置くので、`compile:` と `compile:input:` を取り違えない
/// （`seiran_compiler::compiler:` のような target は `compile:` の直後が空白にならない）。
fn has_span_prefix(line: &str, prefix: &str) -> bool { return line.contains(&format!("{prefix} ")); }

/// 工程の開始 event のメッセージ（compiler の 6 工程）。
const START_MESSAGES: [&str; 6] = [
  "compiling the document",
  "loading the config and input files",
  "parsing the sources",
  "resolving references and citations",
  "preparing fonts for typesetting",
  "typesetting the document",
];

/// INFO の 1 行の期待値（span の prefix・メッセージ・行の種類）。
#[derive(Debug, Clone, Copy)]
enum Expected {
  /// 工程の開始
  Start(&'static str),
  /// 工程の終了（`status` と `elapsed` を持つ）
  End(&'static str, &'static str),
}

/// INFO の各行を期待値の列と 1 行ずつ突き合わせる。
fn assert_info_lines(log: &str, expected: &[Expected]) {
  let lines: Vec<&str> = log.lines().collect();
  assert_eq!(lines.len(), expected.len(), "INFO の行数が契約と違う:\n{log}");
  for (line, expected) in lines.iter().zip(expected) {
    match *expected {
      Expected::Start(prefix) => {
        assert!(has_span_prefix(line, prefix), "{line:?} は prefix {prefix:?} を持つはず");
        assert!(START_MESSAGES.iter().any(|message| return line.ends_with(message)), "{line:?} は開始 event のはず");
        assert!(!line.contains("elapsed="), "開始 event は所要時間を持たない: {line:?}");
      },
      Expected::End(prefix, status) => {
        assert!(has_span_prefix(line, prefix), "{line:?} は prefix {prefix:?} を持つはず");
        assert!(line.contains("phase finished"), "{line:?} は終了 event のはず");
        assert!(line.contains(&format!("status={status}")), "{line:?} は status={status} のはず");
        assert!(line.contains("elapsed="), "終了 event は所要時間を持つ: {line:?}");
      },
    }
  }
  assert!(!log.contains("phase="), "phase はフィールドではなく span の prefix で表すはず:\n{log}");
}

#[test]
fn info_events_record_start_and_end_of_each_phase() {
  let log = compile_and_capture_log(INFO_FILTER);

  assert_info_lines(
    &log,
    &[
      Expected::Start("compile:"),
      Expected::Start("compile:input:"),
      Expected::End("compile:input:", "Succeeded"),
      Expected::Start("compile:frontend:"),
      Expected::End("compile:frontend:", "Succeeded"),
      Expected::Start("compile:semantics:"),
      Expected::End("compile:semantics:", "Succeeded"),
      Expected::Start("compile:font:"),
      Expected::End("compile:font:", "Succeeded"),
      Expected::Start("compile:typeset:"),
      Expected::End("compile:typeset:", "Succeeded"),
      Expected::End("compile:", "Succeeded"),
    ],
  );
}

#[test]
fn failed_phase_records_start_and_failed_end_without_the_diagnostic() {
  let (log, result) = capture_compile_log(INFO_FILTER, "\\unknowncommand{x}\n");

  assert!(result.is_err(), "未知コマンドは frontend で失敗するはず");
  assert_info_lines(
    &log,
    &[
      Expected::Start("compile:"),
      Expected::Start("compile:input:"),
      Expected::End("compile:input:", "Succeeded"),
      Expected::Start("compile:frontend:"),
      Expected::End("compile:frontend:", "Failed"),
      Expected::End("compile:", "Failed"),
    ],
  );
  assert!(!log.contains("unknowncommand"), "診断本文は tracing へ複製しない:\n{log}");
  assert!(!log.contains("frontend::eval::unknown_command"), "診断 code も tracing へ出さない:\n{log}");
}

#[test]
fn typeset_warning_count_includes_glyph_fallback() {
  let (log, result) = capture_compile_log(DEBUG_ALL_FILTER, "$x\u{fe00}$");
  let compilation = result.expect("数式の異体字列は基底の字形で組める");
  assert!(compilation.warnings.iter().any(|warning| {
    return warning.code().is_some_and(|code| return code.to_string() == "typeset::font::variation_sequence");
  }));
  assert!(
    log
      .lines()
      .any(|line| return line.contains("typeset the document") && line.ends_with("warning_count=1")),
    "{log}"
  );
}

#[test]
fn debug_reports_each_step_once_under_its_matter_span() {
  let log = compile_and_capture_log(DEBUG_ALL_FILTER);
  assert!(
    log
      .lines()
      .any(|line| return line.contains("compiled the document") && line.contains("page_count=1")),
    "compile の完了 event は確定ページ数を持つはず:\n{log}"
  );

  assert!(
    log
      .lines()
      .any(|line| return line.contains("built the CST") && line.contains("source_path=/project/text.sei")),
    "構文解析の詳細をソースのパスで追えるはず:\n{log}"
  );
  for line in log.lines() {
    assert!(line.contains("compile:"), "全行が所属する phase を span の prefix で示すはず: {line:?}");
  }
  let page_break_lines: Vec<&str> = log.lines().filter(|line| return line.contains("broke the pages")).collect();
  assert!(!page_break_lines.is_empty(), "本文の `break_pages` が 1 回は報告されるはず:\n{log}");
  for line in &page_break_lines {
    assert!(
      line.contains("compile:typeset:break_pages:"),
      "callee の event が orchestrator の span の中で出るはず: {line:?}"
    );
    assert!(line.contains("matter=\""), "span のフィールドで前付け / 本文 / 後付けを区別できるはず: {line:?}");
  }
  assert!(page_break_lines.iter().any(|line| return line.contains("matter=\"body\"")));
  assert_eq!(
    log.matches("joined the front matter, body, and back matter pages").count(),
    1,
    "連結は 1 回の別事象のはず:\n{log}"
  );
  for message in [
    "analyzed the semantic document",
    "built the body blocks",
    "broke the body pages",
    "broke the front matter pages",
    "broke the back matter pages",
    "placed the running heads",
  ] {
    assert!(!log.contains(message), "orchestrator 側の重複報告 {message:?} は出ないはず:\n{log}");
  }
}
