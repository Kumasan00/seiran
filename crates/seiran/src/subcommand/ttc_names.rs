//! TTC ファイル内の OpenType name レコードを表示するサブコマンド

use std::{io::Write, path::Path};

use miette::Diagnostic;
use read_fonts::{FileRef, ReadError, TableProvider};
use thiserror::Error;
use tracing::info_span;

use crate::{
  phase::Phase,
  subcommand::{font_file, listing},
};

/// TTC ファイル情報取得時のエラー型
#[derive(Debug, Error, Diagnostic)]
enum TtcNamesError {
  /// ファイルがフォントとしてもフォントコレクションとしても解析できない場合
  #[error("failed to parse `{path}` as a font file")]
  #[diagnostic(code(cli::ttc_names::file_parse), help("check that the file is a valid font file (TTF/OTF/TTC/OTC)"))]
  FileParse {
    /// ファイルパス
    path: String,
    /// 元の解析エラー
    #[source]
    source: ReadError,
  },

  /// コレクション内のフォントを解析できない場合
  #[error("failed to parse the font at index {font_index} in `{path}`")]
  #[diagnostic(
    code(cli::ttc_names::font_parse),
    help("the header or table directory of the font collection may be corrupted")
  )]
  FontParse {
    /// ファイルパス
    path: String,
    /// コレクション内のフォントインデックス
    font_index: usize,
    /// 元の解析エラー
    #[source]
    source: ReadError,
  },

  /// name テーブルを読めない場合
  #[error("failed to read the name table of the font at index {font_index} in `{path}`")]
  #[diagnostic(code(cli::ttc_names::name), help("the name table is missing or corrupted; validate the font file"))]
  Name {
    /// ファイルパス
    path: String,
    /// コレクション内のフォントインデックス
    font_index: usize,
    /// 元の解析エラー
    #[source]
    source: ReadError,
  },
}

/// ファイル内の全フォントについて name レコードの一覧を `out` へ書く。
///
/// # Errors
///
/// ファイルの読み込み、フォントまたは name テーブルの解析、一覧の書き込み（受け手の終了を除く）に
/// 失敗した場合にエラーを返す。
pub(crate) fn ttc_names(file_path: &Path, out: &mut impl Write) -> miette::Result<()> {
  let phase = Phase::enter(
    info_span!(target: Phase::TARGET, "ttc_names", font_path = %file_path.display()),
    "inspecting font names",
  );
  let data = font_file::read(file_path)?;

  let lines = listing_lines(&data, file_path)?;
  listing::emit(&lines, out)?;
  phase.succeed();
  return Ok(());
}

/// ファイル内の全フォントの name レコードを 1 行ずつ整形する。
///
/// `FontRef::fonts` ではなく `FileRef::new` を直接呼ぶ — `FontRef::fonts` は解析できないファイルを
/// 「フォント 0 件」に畳むので、フォントでないファイルが空の一覧で成功してしまう。
/// 個々の name 文字列を読めなかったレコードは `Err(..)` を表示したまま一覧に残す（部分結果の
/// マーカー）。フォント自体・name テーブル自体を読めないときは一覧を出さずに失敗する。
fn listing_lines(data: &[u8], file_path: &Path) -> Result<Vec<String>, TtcNamesError> {
  let path = || return file_path.display().to_string();
  let file = FileRef::new(data).map_err(|source| {
    return TtcNamesError::FileParse {
      path: path(),
      source,
    };
  })?;

  let mut lines = Vec::new();
  for (font_index, font) in file.fonts().enumerate() {
    let font = font.map_err(|source| {
      return TtcNamesError::FontParse {
        path: path(),
        font_index,
        source,
      };
    })?;
    let names = font.name().map_err(|source| {
      return TtcNamesError::Name {
        path: path(),
        font_index,
        source,
      };
    })?;

    for name_record in names.name_record() {
      let platform_id = name_record.platform_id();
      let encoding_id = name_record.encoding_id();
      let language_id = name_record.language_id();
      let name_id = name_record.name_id();
      let name = name_record.string(names.string_data());

      lines.push(format!(
        "Font Index {font_index}: Platform ID {platform_id:?}, Encoding ID {encoding_id:?}, Language ID {language_id:?}, Name ID {name_id:?}: {name:?}",
      ));
    }
  }
  return Ok(lines);
}
