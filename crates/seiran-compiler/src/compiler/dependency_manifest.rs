//! `compile` が読み取った外部資源のパス一覧（`DependencyManifest`）の組み立て

use std::{
  collections::BTreeSet,
  iter,
  path::{Path, PathBuf},
};

use crate::{compiler::input::CompilationInputs, project::ProjectPath};

/// `compile` が読み取った外部資源のパス一覧（キャッシュ無効化・依存追跡・保存先との衝突検査用）。
///
/// すべて `CompilationInputs` と収集済み画像パスが既に持つデータの再整形であり、
/// この型の構築自体は新しい I/O を発生させない。
#[derive(Debug, Clone)]
pub struct DependencyManifest {
  /// 設定ファイル自体のパス（`base_dir` 適用済み・正規化済みの解決後の値）
  pub config_path: PathBuf,
  /// スタイルファイルのパス（既定値使用時は `None`）
  pub style_path: Option<PathBuf>,
  /// 文献データベースのパス（未指定なら `None`）
  pub references_path: Option<PathBuf>,
  /// 本文ソースファイルのパス一覧（`config.sources` の順序）
  pub source_paths: Vec<PathBuf>,
  /// 参照した画像ファイルのパス一覧
  pub image_paths: Vec<PathBuf>,
  /// 参照したフォントファイルのパス一覧（組版に使わない候補を含む全実体ぶん。重複除去・昇順）
  pub font_paths: Vec<PathBuf>,
  /// CSL スタイルファイルのパス（指定されていれば）
  pub csl_path: Option<PathBuf>,
  /// CSL ロケールファイルのパス（指定されていれば）
  pub locale_path: Option<PathBuf>,
}

impl DependencyManifest {
  /// 解決済み設定ファイルパス・読込済みプロジェクト・画像パス一覧から組み立てる。
  pub(super) fn collect(config_path: &ProjectPath, inputs: &CompilationInputs, image_paths: &[ProjectPath]) -> Self {
    let font_configs = &inputs.config().font_configs;
    let font_paths: BTreeSet<PathBuf> =
      font_configs.faces().map(|face| return to_path_buf(&font_configs[face].font_path)).collect();
    return DependencyManifest {
      config_path: to_path_buf(config_path),
      style_path: inputs.config().style_path.as_ref().map(to_path_buf),
      references_path: inputs.config().references_path.as_ref().map(to_path_buf),
      source_paths: inputs.config().sources.iter().map(to_path_buf).collect(),
      image_paths: image_paths.iter().map(to_path_buf).collect(),
      font_paths: font_paths.into_iter().collect(),
      csl_path: inputs.style().reference.csl_path.as_ref().map(to_path_buf),
      locale_path: inputs.style().reference.locale_path.as_ref().map(to_path_buf),
    };
  }

  /// `compile` が読んだ外部資源の全パスを列挙する（順序は意味を持たず、重複も除かない）。
  ///
  /// 保存先が入力を潰さないことの検査はこの列挙に頼るので、全フィールドを `..` なしで分解する —
  /// フィールドを足すとここがコンパイルできなくなり、列挙へ載せるかの判断を強いる。
  pub fn paths(&self) -> impl Iterator<Item = &Path> {
    let DependencyManifest {
      config_path,
      style_path,
      references_path,
      source_paths,
      image_paths,
      font_paths,
      csl_path,
      locale_path,
    } = self;
    return iter::once(config_path.as_path())
      .chain(style_path.as_deref())
      .chain(references_path.as_deref())
      .chain(source_paths.iter().map(PathBuf::as_path))
      .chain(image_paths.iter().map(PathBuf::as_path))
      .chain(font_paths.iter().map(PathBuf::as_path))
      .chain(csl_path.as_deref())
      .chain(locale_path.as_deref());
  }
}

/// 公開フィールド用に `ProjectPath` を `PathBuf` へ写す。
fn to_path_buf(path: &ProjectPath) -> PathBuf { return path.as_ref().to_path_buf(); }

#[cfg(test)]
mod tests {
  use std::{
    collections::BTreeSet,
    iter,
    path::{Path, PathBuf},
  };

  use crate::compiler::test_support::{FIGURE_IMAGE_ASSETS, TestProject};

  #[test]
  fn paths_lists_every_recorded_input() {
    let project = TestProject::builder().sources(&["tests/text/figure.sei"]).assets(FIGURE_IMAGE_ASSETS).build();
    let manifest = project.compile().expect("fixture のコンパイル").dependencies;

    let listed: BTreeSet<&Path> = manifest.paths().collect();

    // 期待値は実装の分解と独立に、全フィールドを手で連結して作る
    let expected: BTreeSet<&Path> = iter::once(manifest.config_path.as_path())
      .chain(manifest.style_path.as_deref())
      .chain(manifest.references_path.as_deref())
      .chain(manifest.source_paths.iter().map(PathBuf::as_path))
      .chain(manifest.image_paths.iter().map(PathBuf::as_path))
      .chain(manifest.font_paths.iter().map(PathBuf::as_path))
      .chain(manifest.csl_path.as_deref())
      .chain(manifest.locale_path.as_deref())
      .collect();
    assert_eq!(listed, expected);
    assert!(listed.contains(Path::new("./tests/image/vector1.pdf")), "図の PDF も列挙されるはず");
  }

  #[test]
  fn collect_gathers_paths_and_dedups_shared_fonts() {
    // fixture config は serif / serif_bold が同じフォントファイルを共有する。
    // 画像を持つ入力を選び、`\image{...}` から集めたパスが manifest に載ることも合わせて見る
    let project = TestProject::builder().sources(&["tests/text/figure.sei"]).assets(FIGURE_IMAGE_ASSETS).build();
    let manifest = project.compile().expect("fixture のコンパイル").dependencies;
    assert_eq!(manifest.config_path, PathBuf::from("crates/seiran-compiler/tests/config/config.toml"));
    assert_eq!(manifest.source_paths, vec![PathBuf::from("tests/text/figure.sei")]);
    assert_eq!(
      manifest.image_paths,
      FIGURE_IMAGE_ASSETS.iter().map(PathBuf::from).collect::<Vec<PathBuf>>(),
      "画像パスは昇順で重複なく載るはず"
    );
    let unique_font_paths: BTreeSet<_> = manifest.font_paths.iter().collect();
    assert_eq!(manifest.font_paths.len(), unique_font_paths.len(), "共有フォントファイルは重複除去されるはず");
  }
}
