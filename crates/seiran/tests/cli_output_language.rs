//! 入力に由来しない出力が英語であることを、ASCII だけの入力で確かめる（#1236）
//!
//! 診断以外の出力（`--help`・warning・成功サマリ・ログ）に日本語が残らないことを、binary を起動して調べる。

#[expect(
  dead_code,
  reason = "このファイルは起動の `seiran` だけを使い、`stderr_text` と `write_project` は build を起動するテストが使う"
)]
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
