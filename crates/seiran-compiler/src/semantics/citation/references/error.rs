//! 参照定義ファイル読み込み時のエラー型。

use miette::Diagnostic;
use thiserror::Error;

use crate::project::ProjectSourceError;

/// 参照定義ファイル読み込み時のエラー型
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum ReadReferencesError {
  /// 参照定義ファイルの読み込みに失敗した場合
  #[error("failed to read references file `{path}`")]
  #[diagnostic(code(semantics::citation::references::read_file), help("check the file path and read permission"))]
  ReadFile {
    /// ファイルパス
    path: String,
    /// 元の読み込みエラー（低水準 cause）
    #[source]
    source: ProjectSourceError,
  },
  /// TOML 解析に失敗した場合
  #[error("failed to parse references file `{path}` as TOML")]
  #[diagnostic(code(semantics::citation::references::parse_toml), help("check the TOML syntax"))]
  ParseToml {
    /// ファイルパス
    path: String,
    /// 元の解析エラー
    #[source]
    source: toml::de::Error,
  },
  /// JSON 解析に失敗した場合
  #[error("failed to parse references file `{path}` as JSON")]
  #[diagnostic(code(semantics::citation::references::parse_json), help("check the JSON syntax"))]
  ParseJson {
    /// ファイルパス
    path: String,
    /// 元の解析エラー
    #[source]
    source: serde_json::Error,
  },
  /// サポートされていない拡張子
  #[error("unsupported references file extension: `{path}`")]
  #[diagnostic(
    code(semantics::citation::references::unsupported_extension),
    help("change the extension to `.toml` or `.json`")
  )]
  UnsupportedExtension {
    /// ファイルパス
    path: String,
  },
}
