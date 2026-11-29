//! PDF ファイル保存時のエラー型（`compile` の外側、CLI だけが持つ関心事）

use miette::Diagnostic;
use thiserror::Error;

/// PDF ファイルの保存時に起きるエラー型。
#[derive(Debug, Error, Diagnostic)]
pub(super) enum WriteError {
  /// 出力ディレクトリの作成エラー
  #[error("failed to create output directory `{path}`")]
  #[diagnostic(code(cli::create_output_dir), help("check that the parent directory exists and is writable"))]
  CreateOutputDir {
    /// 出力ディレクトリのパス
    path: String,
    /// 元の I/O エラー
    #[source]
    source: std::io::Error,
  },

  /// PDF ファイルの書き込みエラー
  #[error("failed to save PDF file `{path}`")]
  #[diagnostic(code(cli::write_pdf), help("check that the output directory exists and is writable"))]
  WritePdf {
    /// 出力パス
    path: String,
    /// 元の I/O エラー
    #[source]
    source: std::io::Error,
  },

  /// ログの出力先と PDF の保存先の衝突
  #[error("the PDF would be saved to the same path as the log file: `{path}`")]
  #[diagnostic(
    code(cli::log_path_collision),
    help(
      "give `--log-file` a path different from the output (saving would lose the log, and logging would corrupt the PDF)"
    )
  )]
  LogPathCollision {
    /// 衝突した保存先のパス
    path: String,
  },

  /// 出力先パスの解決エラー（PDF の保存先・ログの出力先のどちらでも起きうる）
  #[error("failed to resolve path `{path}`")]
  #[diagnostic(
    code(cli::resolve_output_path),
    help("check that both the `--log-file` destination and the PDF output directory exist and are readable")
  )]
  ResolveOutputPath {
    /// 解決できなかったパス
    path: String,
    /// 元の I/O エラー
    #[source]
    source: std::io::Error,
  },
}
