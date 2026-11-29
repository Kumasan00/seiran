//! PDF の保存先が `compile` の読んだ入力と重なる `build` を、binary を起動して確かめる（#1215）
//!
//! 重なれば入力を残したまま診断で失敗し、重ならなければ前回の成果物を通常どおり上書きする。

mod common;

use std::{
  fs,
  path::{Path, PathBuf},
  process::Output,
};

use common::{seiran, stderr_text, write_project};

/// 入力と保存先の衝突の診断 code。
const INPUT_COLLISION_CODE: &str = "cli::input_path_collision";

/// 図として取り込める PDF fixture の絶対パスを返す。
fn figure_fixture() -> PathBuf { return Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/image/vector1.pdf"); }

/// `dir/figures/<figure_name>` に図の PDF を写し、それを図にする本文と、PDF（名前は `doc`）を `figures` へ出す
/// config.toml を書く。写した図のバイト列を返す。
fn write_figure_project(dir: &Path, figure_name: &str) -> Vec<u8> {
  fs::create_dir(dir.join("figures")).expect("図のディレクトリを作れるはず");
  fs::copy(figure_fixture(), dir.join("figures").join(figure_name)).expect("図を写せるはず");
  let body = format!("\\begin{{figure}}\n\\image[width=40mm]{{figures/{figure_name}}}\n\\end{{figure}}\n");
  write_project(dir, "main.sei", &body, "figures");
  return fs::read(figure_fixture()).expect("図の fixture を読めるはず");
}

/// `build` が入力衝突の診断で失敗し、その本文が衝突したパス（`dir` からの相対の字面）を示したことを確かめる。
fn assert_input_collision(output: &Output, collided: &str) {
  let stderr = stderr_text(output);
  assert!(!output.status.success(), "build は失敗するはず: {stderr}");
  assert!(stderr.contains(INPUT_COLLISION_CODE), "{INPUT_COLLISION_CODE} が出るはず: {stderr}");
  // miette は長い行を折り返すので、空白と罫線を除いてから字面を探す（一時ディレクトリのパスは空白を含まない）
  let flat: String = stderr.chars().filter(|ch| return !ch.is_whitespace() && *ch != '│').collect();
  // 先に出る警告（原稿の拡張子など）もパスを含むので、衝突診断の本文より後ろだけを見る
  let (_, message) = flat.split_once("savedovertheinputfile").expect("衝突診断の本文が出るはず");
  assert!(message.contains(collided), "衝突したパスが出るはず: {stderr}");
}

#[test]
fn build_refuses_to_save_over_an_input_pdf() {
  let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
  let original = write_figure_project(dir.path(), "doc.pdf");

  let output = seiran(dir.path(), &["build", "-c", "config.toml"], None);

  assert_input_collision(&output, "figures/doc.pdf");
  assert_eq!(
    fs::read(dir.path().join("figures/doc.pdf")).expect("読めるはず"),
    original,
    "入力 PDF はビルド前と同じバイト列のはず"
  );
}

#[test]
fn build_refuses_to_save_over_its_own_source() {
  // 原稿の拡張子は警告止まりなので、原稿 `doc.pdf` と保存先 `./doc.pdf` が重なりうる
  let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
  write_project(dir.path(), "doc.pdf", "Body text.\n", ".");

  let output = seiran(dir.path(), &["build", "-c", "config.toml"], None);

  assert_input_collision(&output, "doc.pdf");
  assert_eq!(
    fs::read_to_string(dir.path().join("doc.pdf")).expect("読めるはず"),
    "Body text.\n",
    "原稿は書き換えない"
  );
}

#[test]
fn build_updates_a_previous_pdf_beside_an_input() {
  let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
  let original = write_figure_project(dir.path(), "plot.pdf");
  let pdf_path = dir.path().join("figures/doc.pdf");
  fs::write(&pdf_path, b"stale").expect("前回の PDF を置けるはず");

  let output = seiran(dir.path(), &["build", "-c", "config.toml"], None);

  assert!(output.status.success(), "build は成功するはず: {}", stderr_text(&output));
  let saved = fs::read(&pdf_path).expect("読めるはず");
  assert!(saved.starts_with(b"%PDF"), "前回の PDF は新しい PDF で置き換わるはず");
  assert_eq!(fs::read(dir.path().join("figures/plot.pdf")).expect("読めるはず"), original, "図は書き換えない");
}
