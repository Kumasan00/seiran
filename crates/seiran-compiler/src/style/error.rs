//! [`crate::style::load`] が返すエラー型の定義。

use miette::{Diagnostic, NamedSource, SourceSpan};
use thiserror::Error;

use crate::project::{InFile, ProjectSourceError};

/// スタイル設定ファイル読み込み時のエラー型
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum ReadStyleError {
  /// スタイル設定ファイルの読み込み失敗（I/O エラー）
  #[error("failed to read style file `{path}`")]
  #[diagnostic(code(style::read_file), help("check the file path and read permission"))]
  ReadFile {
    /// ファイルパス
    path: String,
    /// 元の読み込みエラー（低水準 cause）
    #[source]
    source: ProjectSourceError,
  },
  /// TOML の構文・型・未知キー等のパース失敗
  #[error("failed to parse style file as TOML")]
  #[diagnostic(code(style::parse_toml), help("check the TOML syntax and the value types of the keys"))]
  ParseToml {
    /// ソース名付きの元テキスト（`#[label]` レンダリング用）
    #[source_code]
    src: NamedSource<String>,
    /// ソース上のスパン。`toml::de::Error` から取得。
    #[label("here")]
    span: SourceSpan,
    /// 元の toml エラー（チェーン表示で根本原因を補足）
    #[source]
    source: toml::de::Error,
  },
  /// 値検証の違反 1 件（実際に読んだ style ファイルのパスを添える）
  ///
  /// 複数の違反は `Failures<ReadStyleError>` の別要素として並ぶ。
  #[error(transparent)]
  #[diagnostic(transparent)]
  Validation(#[from] InFile<StyleValidationError>),
}

/// スタイル設定値バリデーションのエラー詳細。
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum StyleValidationError {
  /// garde が検出したスタイル設定値の不正
  #[error("`{path}` {message}")]
  #[diagnostic(code(style::validation::field), help("check the value of this key in style.toml"))]
  Field {
    /// 不正なフィールドのパス（例: `font_size`, `heading.section.font_size`）
    path: String,
    /// 不正の内容
    message: String,
  },

  /// `csl_path`（CSL スタイルファイル）が見つからない。
  #[error("CSL style file not found: `{path}`")]
  #[diagnostic(
    code(style::validation::csl_file_not_found),
    help("check that the file named by `[reference].csl_path` in style.toml exists and is readable")
  )]
  CslFileNotFound {
    /// 見つからなかったパス
    path: String,
  },

  /// `locale_path`（CSL ロケールファイル）が見つからない。
  #[error("CSL locale file not found: `{path}`")]
  #[diagnostic(
    code(style::validation::locale_file_not_found),
    help("check that the file named by `[reference].locale_path` in style.toml exists and is readable")
  )]
  LocaleFileNotFound {
    /// 見つからなかったパス
    path: String,
  },
}
