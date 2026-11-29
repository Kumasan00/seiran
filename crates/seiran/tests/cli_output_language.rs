//! 入力に由来しない出力が英語であることを、ASCII だけの入力で確かめる
//!
//! `--help`・`build` の成功と失敗・フォント調査サブコマンドの成功と失敗（stdout・stderr・`--log-file` の記録）に
//! 日本語が残らないことを、binary を起動して調べる。

use std::{
  fs,
  path::{Path, PathBuf},
};

mod common;

/// 日本語の文字（CJK 記号・仮名、漢字、全角形）か。
fn is_japanese(c: char) -> bool {
  return matches!(c, '\u{3000}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}' | '\u{FF00}'..='\u{FFEF}');
}

/// `text` の各行に日本語の文字があれば、`label` と該当行を添えて失敗する。
fn assert_no_japanese(label: &str, text: &str) {
  for line in text.lines() {
    assert!(!line.chars().any(is_japanese), "{label} に日本語が残っている: {line}");
  }
}

#[test]
fn help_texts_are_english() {
  let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
  let invocations: &[&[&str]] = &[
    &["--help"],
    &["-h"],
    &["help"],
    &["build", "--help"],
    &["variation-axes", "--help"],
    &["ttc-names", "--help"],
    &["script-langs", "--help"],
    &["help", "build"],
  ];

  for &args in invocations {
    let output = common::seiran(dir.path(), args, None);

    assert!(output.status.success(), "{args:?} は成功するはず");
    assert_no_japanese(&format!("{args:?} の stdout"), &String::from_utf8_lossy(&output.stdout));
  }
}

/// `-vvv` と `--log-file` を付けて `build` を起動し、stderr と記録ファイルに日本語が無いことを確かめる。成功したかを返す。
fn build_and_check(source_body: &str) -> bool {
  let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
  common::write_project(dir.path(), "main.sei", source_body, "out");

  let output = common::seiran(
    dir.path(),
    &[
      "-vvv",
      "--log-file",
      "run.log",
      "build",
      "-c",
      "config.toml",
    ],
    None,
  );

  assert_no_japanese("stderr", &common::stderr_text(&output));
  assert_no_japanese("run.log", &fs::read_to_string(dir.path().join("run.log")).expect("記録ファイルを読めるはず"));
  return output.status.success();
}

#[test]
fn build_output_is_english_on_success() {
  assert!(build_and_check("Plain ASCII text.\n"), "ASCII だけの本文は build に成功するはず");
}

#[test]
fn build_output_is_english_on_failure() {
  assert!(!build_and_check("\\unknowncommand\n"), "未知のコマンドは build に失敗するはず");
}

/// `vendor/fonts/` 内のフォントの絶対パスを返す。
fn vendor_font(name: &str) -> PathBuf {
  return Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fonts").join(name);
}

#[test]
fn font_inspection_output_is_english() {
  // ttc-names の成功時の stdout はフォントの名前レコードそのもの（日本語名は入力由来）なので検査しない
  let cases = [
    ("variation-axes", "STIXTwoMath-Regular.ttf", true),
    ("script-langs", "STIXTwoMath-Regular.ttf", true),
    ("ttc-names", "SourceHanCodeJP.ttc", false),
  ];

  for (subcommand, font, check_stdout) in cases {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let font_path = vendor_font(font);
    let font_arg = font_path.to_str().expect("パスは UTF-8 のはず");

    for (outcome, arg) in [("ok", font_arg), ("ng", "missing.ttf")] {
      let log = format!("{subcommand}-{outcome}.log");
      let output = common::seiran(dir.path(), &["-vvv", "--log-file", &log, subcommand, arg], None);

      assert_eq!(output.status.success(), outcome == "ok", "{subcommand} {outcome} の終了コードが想定と違う");
      if check_stdout || outcome == "ng" {
        assert_no_japanese(&format!("{subcommand} {outcome} の stdout"), &String::from_utf8_lossy(&output.stdout));
      }
      assert_no_japanese(&format!("{subcommand} {outcome} の stderr"), &common::stderr_text(&output));
      assert_no_japanese(
        &format!("{subcommand} {outcome} の記録"),
        &fs::read_to_string(dir.path().join(&log)).expect("記録ファイルを読めるはず"),
      );
    }
  }
}
