//! [`crate::project::config::load`] が返すエラー型と警告型の定義。

use miette::{Diagnostic, NamedSource, SourceSpan};
use thiserror::Error;

use crate::project::{FontFace, InFile, ProjectSourceError};

/// 設定ファイル読み込みで発生するすべてのエラー。
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum ReadConfigError {
  /// 設定ファイルの読み込み失敗
  #[error("failed to read configuration file `{path}`")]
  #[diagnostic(code(project::config::read_file), help("check the file path and read permission"))]
  ReadFile {
    /// 読み込みに失敗した設定ファイルのパス
    path: String,
    #[source]
    /// 元の読み込みエラー（低水準 cause）
    source: ProjectSourceError,
  },
  /// TOML 解析失敗
  #[error("failed to parse configuration file as TOML")]
  #[diagnostic(
    code(project::config::parse_toml),
    help("check the TOML syntax and key names; remove keys that are not supported, including removed ones")
  )]
  ParseToml {
    #[source_code]
    /// エラー位置を示すためのソース全文
    src: NamedSource<String>,
    #[label("here")]
    /// エラー箇所のソース内スパン
    span: SourceSpan,
    #[source]
    /// 元の TOML パースエラー
    source: toml::de::Error,
  },
  /// 値検証の違反 1 件（実際に読んだ config ファイルのパスを添える）
  ///
  /// 複数の違反は `Failures<ReadConfigError>` の別要素として並ぶ。
  #[error(transparent)]
  #[diagnostic(transparent)]
  Validation(#[from] InFile<ConfigValidationError>),
}

/// 設定値バリデーションのエラー詳細。
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum ConfigValidationError {
  /// 設定値の不正（garde の値検証・フォントの言語制約・タグと書字方向の変換で検出）
  #[error("`{path}` {message}")]
  #[diagnostic(code(project::config::validation::field), help("check the value of this key in config.toml"))]
  Field {
    /// 不正な値を持つフィールドの TOML パス（例: `pdf.width`）
    path: String,
    /// 違反の内容
    message: String,
  },
  /// フォントパスが見つからない
  #[error("font file for `{face}` not found: `{path}`")]
  #[diagnostic(
    code(project::config::validation::font_file_not_found),
    help("check that the font file exists and is readable")
  )]
  FontFileNotFound {
    /// 対象の実体（フォント種別 × 候補）
    face: FontFace,
    /// 見つからなかったフォントファイルのパス
    path: String,
  },
  /// スタイル設定ファイルが見つからない
  #[error("style file not found: `{path}`")]
  #[diagnostic(
    code(project::config::validation::style_file_not_found),
    help("check that the style file exists and is readable")
  )]
  StyleFileNotFound {
    /// 見つからなかったスタイル設定ファイルのパス
    path: String,
  },
  /// 参照設定ファイルが見つからない
  #[error("references file not found: `{path}`")]
  #[diagnostic(
    code(project::config::validation::references_file_not_found),
    help("check that the references file exists and is readable")
  )]
  ReferencesFileNotFound {
    /// 見つからなかった参照設定ファイルのパス
    path: String,
  },
  /// ソースファイルが見つからない
  #[error("source file not found: `{path}`")]
  #[diagnostic(
    code(project::config::validation::source_file_not_found),
    help("check that each file listed in `sources` exists and is readable")
  )]
  SourceFileNotFound {
    /// 見つからなかったソースファイルのパス
    path: String,
  },
}

/// config.toml の警告（読み込みは成功するが、ユーザーが直したほうがよい問題）。
#[derive(Debug, Clone, Error, Diagnostic)]
pub(crate) enum ConfigWarning {
  /// `sources` のファイル拡張子が `.sei` ではない。
  #[error("source file `{path}` does not have the `.sei` extension")]
  #[diagnostic(
    code(project::config::source_extension),
    severity(Warning),
    help("use the `.sei` extension for Seiran source files")
  )]
  SourceExtension {
    /// config.toml に書かれたままのソースパス
    path: String,
  },
}
