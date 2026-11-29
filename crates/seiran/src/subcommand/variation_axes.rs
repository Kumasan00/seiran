//! バリアブルフォントの fvar 軸と名前付きインスタンスを表示するサブコマンド

use std::{io::Write, path::Path};

use itertools::Itertools;
use miette::Diagnostic;
use read_fonts::{
  FontRef, ReadError, TableProvider, TopLevelTable,
  tables::{
    fvar::{Fvar, InstanceRecord, VariationAxisRecord},
    name::Name,
  },
  types::NameId,
};
use thiserror::Error;
use tracing::info_span;

use crate::{
  phase::Phase,
  subcommand::{font_file, listing},
};

/// fvar を持たないフォントに対して出す 1 行。
const NOT_VARIABLE: &str = "The font is not a variable font.";

/// バリアブルフォント軸情報取得時のエラー型
#[derive(Debug, Error, Diagnostic)]
enum VariationAxesError {
  /// fvar テーブルがあるのに読めない場合
  #[error("failed to read the fvar table: `{path}`")]
  #[diagnostic(code(cli::variation_axes::fvar), help("the fvar table is corrupted; validate the font file"))]
  Fvar {
    /// ファイルパス
    path: String,
    /// 元の解析エラー
    #[source]
    source: ReadError,
  },

  /// テーブルディレクトリの fvar レコードがファイルの範囲外を指している場合
  #[error("the fvar record of the table directory points outside the file: `{path}`")]
  #[diagnostic(
    code(cli::variation_axes::fvar_range),
    help("the offset or length of the fvar record is corrupted; validate the font file")
  )]
  FvarRange {
    /// ファイルパス
    path: String,
  },

  /// 宣言された件数のレコードが fvar に収まっていない場合
  #[error("the fvar table is too short for the {} it declares: `{path}`", record_count(*.declared, records))]
  #[diagnostic(
    code(cli::variation_axes::truncated_records),
    help(
      "the fvar table is truncated, or the record count or size in its header is corrupted; validate the font file"
    )
  )]
  TruncatedRecords {
    /// ファイルパス
    path: String,
    /// レコードの種類（`axis` または `instance`）
    records: &'static str,
    /// ヘッダが宣言する件数
    declared: u16,
  },

  /// `InstanceRecord` を読めない場合
  #[error("failed to read the InstanceRecord at index {instance_index} of fvar: `{path}`")]
  #[diagnostic(
    code(cli::variation_axes::instance),
    help("`instanceSize` or the instance array of the fvar table is corrupted; validate the font file")
  )]
  Instance {
    /// ファイルパス
    path: String,
    /// インスタンスの添字（0 始まり）
    instance_index: usize,
    /// 元の解析エラー
    #[source]
    source: ReadError,
  },

  /// name テーブルを読めない場合
  #[error("failed to read the name table: `{path}`")]
  #[diagnostic(
    code(cli::variation_axes::name),
    help("the name table is missing or corrupted; validate the font file")
  )]
  Name {
    /// ファイルパス
    path: String,
    /// 元の解析エラー
    #[source]
    source: ReadError,
  },
}

/// fvar から読み出した軸と名前付きインスタンス（どちらも宣言された件数どおり）。
struct FvarRecords<'a> {
  /// 軸レコード
  axes: &'a [VariationAxisRecord],
  /// 名前付きインスタンス
  instances: Vec<InstanceRecord<'a>>,
}

/// 指定フォントの軸情報と名前付きインスタンスの一覧を `out` へ書く。
///
/// fvar を持たないフォントは「可変フォントではない」旨の 1 行を出して成功する。
///
/// # Errors
///
/// ファイルの読み込み、フォント・fvar・name テーブルの解析、一覧の書き込み（受け手の終了を除く）に
/// 失敗した場合にエラーを返す。
pub(crate) fn variation_axes(font_path: &Path, font_index: u32, out: &mut impl Write) -> miette::Result<()> {
  let phase = Phase::enter(
    info_span!(target: Phase::TARGET, "variation_axes", font_path = %font_path.display(), font_index),
    "inspecting variation axes",
  );
  let font_bytes = font_file::read(font_path)?;

  let font_ref = font_file::select_face(&font_bytes, font_index, font_path)?;
  let lines = listing_lines(&font_ref, font_path)?;
  listing::emit(&lines, out)?;
  phase.succeed();
  return Ok(());
}

/// 軸 1 本 1 行、続いて名前付きインスタンス 1 件 1 行の一覧を組み立てる。
fn listing_lines(font_ref: &FontRef<'_>, font_path: &Path) -> Result<Vec<String>, VariationAxesError> {
  let path = || return font_path.display().to_string();

  // 「fvar が無い」はテーブルディレクトリにレコードが無いことで判定する。`fvar()` の `TableIsMissing` は、
  // レコードはあるがオフセット + 長さがファイルからはみ出す破損フォントでも返るので、エラーの種類だけでは
  // 「無い」と「壊れている」を区別できない。レコードがある前提で `TableIsMissing` を受け取ったときは
  // 範囲外専用の `FvarRange` にする（他の `Err` は `Fvar` のまま）
  let has_fvar = font_ref.table_directory.table_records().iter().any(|record| return record.tag() == Fvar::TAG);
  if !has_fvar {
    return Ok(vec![NOT_VARIABLE.to_owned()]);
  }
  let fvar = font_ref.fvar().map_err(|source| {
    return match source {
      ReadError::TableIsMissing(_) => VariationAxesError::FvarRange { path: path() },
      _ => VariationAxesError::Fvar {
        path: path(),
        source,
      },
    };
  })?;
  let records = fvar_records(&fvar, font_path)?;
  let name = font_ref.name().map_err(|source| {
    return VariationAxesError::Name {
      path: path(),
      source,
    };
  })?;

  let mut lines = Vec::new();
  for axis in records.axes {
    let axis_tag = axis.axis_tag();
    let min_value = axis.min_value();
    let default_value = axis.default_value();
    let max_value = axis.max_value();
    lines.push(format!("Axis: {axis_tag}, Min: {min_value}, Default: {default_value}, Max: {max_value}"));
  }
  for instance in &records.instances {
    let instance_name = subfamily_name(&name, instance.subfamily_name_id);
    let coordinates = instance.coordinates.iter().join(", ");
    lines.push(format!("{instance_name}: [{coordinates}]"));
  }
  return Ok(lines);
}

/// fvar の軸とインスタンスを、宣言された件数どおり読めたことを確かめて取り出す。
///
/// # Errors
///
/// 配列を解決できない、宣言件数ぶん読めない、または `InstanceRecord` を読めない場合にエラーを返す。
fn fvar_records<'a>(fvar: &Fvar<'a>, font_path: &Path) -> Result<FvarRecords<'a>, VariationAxesError> {
  let path = || return font_path.display().to_string();
  // read-fonts は宣言件数ぶんの範囲がテーブルからはみ出すと、エラーではなく空の配列を返す。件数を
  // 突き合わせないと「途中で切れた fvar」を「軸・インスタンスの無いフォント」として一覧にしてしまう
  let axes = fvar.axes().map_err(|source| {
    return VariationAxesError::Fvar {
      path: path(),
      source,
    };
  })?;
  ensure_record_count(font_path, "axis", fvar.axis_count(), axes.len())?;
  let instance_array = fvar.instances().map_err(|source| {
    return VariationAxesError::Fvar {
      path: path(),
      source,
    };
  })?;
  ensure_record_count(font_path, "instance", fvar.instance_count(), instance_array.len())?;

  // instanceSize が軸数に対して小さいと、要素の範囲が次の要素へ食い込み、最後の要素の読み取りが必ず
  // 配列の外へ出て `Err` になる。`flatten` で落とさず `?` で上げれば、その破損も診断になる
  let instances = instance_array
    .iter()
    .enumerate()
    .map(|(instance_index, instance)| {
      return instance.map_err(|source| {
        return VariationAxesError::Instance {
          path: path(),
          instance_index,
          source,
        };
      });
    })
    .collect::<Result<Vec<_>, _>>()?;
  return Ok(FvarRecords { axes, instances });
}

/// 宣言件数と実際に読めた件数が一致することを確かめる。
///
/// # Errors
///
/// 一致しないとき [`VariationAxesError::TruncatedRecords`] を返す。
fn ensure_record_count(
  font_path: &Path,
  records: &'static str,
  declared: u16,
  readable: usize,
) -> Result<(), VariationAxesError> {
  if readable == usize::from(declared) {
    return Ok(());
  }
  return Err(VariationAxesError::TruncatedRecords {
    path: font_path.display().to_string(),
    records,
    declared,
  });
}

/// fvar ヘッダが宣言する `declared` 件の `records`（`axis` / `instance`）レコードを、単複を合わせた
/// `1 axis record` / `N axis records` の形にする。
fn record_count(declared: u16, records: &str) -> String {
  let noun = if declared == 1 { "record" } else { "records" };
  return format!("{declared} {records} {noun}");
}

/// インスタンスの表示名を name テーブルから引く。
///
/// 該当するレコードが無ければ `NameID(n)`。レコードはあるが文字列を読めなければ、その旨のマーカーを
/// 添える。
fn subfamily_name(name: &Name<'_>, name_id: NameId) -> String {
  let Some(record) = name.name_record().iter().find(|record| return record.name_id() == name_id) else {
    return format!("NameID({name_id})");
  };
  return match record.string(name.string_data()) {
    Ok(text) => text.to_string(),
    Err(source) => format!("NameID({name_id}) (failed to read the name string: {source})"),
  };
}

#[cfg(test)]
mod tests {
  use std::path::Path;

  use read_fonts::{
    FontData, FontRead,
    tables::{fvar::Fvar, name::Name},
    types::NameId,
  };

  use super::{VariationAxesError, fvar_records, subfamily_name};

  /// テストで診断に載せるパス。
  const FONT_PATH: &str = "test.ttf";

  /// wght 軸 1 本（100〜900、既定 400）の VariationAxisRecord（20 バイト）。
  fn axis_record() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"wght"); // axisTag
    bytes.extend_from_slice(&(100i32 << 16).to_be_bytes()); // minValue（Fixed）
    bytes.extend_from_slice(&(400i32 << 16).to_be_bytes()); // defaultValue（Fixed）
    bytes.extend_from_slice(&(900i32 << 16).to_be_bytes()); // maxValue（Fixed）
    bytes.extend_from_slice(&0u16.to_be_bytes()); // flags
    bytes.extend_from_slice(&256u16.to_be_bytes()); // axisNameID
    return bytes;
  }

  /// 軸 1 本ぶんの InstanceRecord（postScriptNameID なし・8 バイト）。
  fn instance_record(subfamily_name_id: u16, weight: i32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&subfamily_name_id.to_be_bytes()); // subfamilyNameID
    bytes.extend_from_slice(&0u16.to_be_bytes()); // flags
    bytes.extend_from_slice(&(weight << 16).to_be_bytes()); // coordinates[0]（Fixed）
    return bytes;
  }

  /// fvar テーブルのバイト列を組む。
  ///
  /// ヘッダの宣言値と、実際に後ろへ置くレコード（`body`）を別々に渡すので、宣言と中身の食い違いを作れる。
  fn fvar_bytes(axis_count: u16, instance_count: u16, instance_size: u16, body: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&1u16.to_be_bytes()); // majorVersion
    bytes.extend_from_slice(&0u16.to_be_bytes()); // minorVersion
    bytes.extend_from_slice(&16u16.to_be_bytes()); // axesArrayOffset（ヘッダ直後）
    bytes.extend_from_slice(&2u16.to_be_bytes()); // reserved
    bytes.extend_from_slice(&axis_count.to_be_bytes()); // axisCount
    bytes.extend_from_slice(&20u16.to_be_bytes()); // axisSize
    bytes.extend_from_slice(&instance_count.to_be_bytes()); // instanceCount
    bytes.extend_from_slice(&instance_size.to_be_bytes()); // instanceSize
    for record in body {
      bytes.extend_from_slice(record);
    }
    return bytes;
  }

  /// 組んだバイト列から fvar を読み、`fvar_records` の結果を返す。
  #[expect(
    clippy::unwrap_in_result,
    reason = "expect するのは組み立てた 16 バイトのヘッダで、Fvar::read が失敗し得ない — テスト自体の前提が壊れているとき用"
  )]
  fn run_fvar_records(bytes: &[u8]) -> Result<(usize, Vec<NameId>), VariationAxesError> {
    let fvar = Fvar::read(FontData::new(bytes)).expect("16 バイトのヘッダがあれば Fvar 自体は読める");
    return fvar_records(&fvar, Path::new(FONT_PATH)).map(|records| {
      return (
        records.axes.len(),
        records.instances.iter().map(|instance| return instance.subfamily_name_id).collect(),
      );
    });
  }

  #[test]
  fn unresolvable_axes_array_is_an_fvar_error() {
    // axesArrayOffset をテーブル外へ向ける
    let mut bytes = fvar_bytes(1, 0, 8, &[axis_record()]);
    bytes[4..6].copy_from_slice(&0xffffu16.to_be_bytes());

    let error = run_fvar_records(&bytes).expect_err("配列を解決できない fvar は失敗する");

    assert!(
      matches!(&error, VariationAxesError::Fvar { path, .. } if path == FONT_PATH),
      "対象パス付きの fvar 破損: {error:?}"
    );
  }

  #[test]
  fn truncated_axes_are_reported_instead_of_listing_none() {
    let bytes = fvar_bytes(2, 0, 8, &[axis_record()]);

    let error = run_fvar_records(&bytes).expect_err("宣言より少ない軸は失敗する");

    assert!(
      matches!(
        error,
        VariationAxesError::TruncatedRecords {
          records: "axis",
          declared: 2,
          ..
        }
      ),
      "read-fonts が空配列に畳んだ切り詰めを検出する: {error:?}"
    );
  }

  #[test]
  fn one_declared_record_reads_in_the_singular() {
    let bytes = fvar_bytes(1, 0, 8, &[]);

    let error = run_fvar_records(&bytes).expect_err("宣言より少ない軸は失敗する");

    assert_eq!(error.to_string(), "the fvar table is too short for the 1 axis record it declares: `test.ttf`");
  }

  #[test]
  fn several_declared_records_read_in_the_plural() {
    let bytes = fvar_bytes(2, 0, 8, &[axis_record()]);

    let error = run_fvar_records(&bytes).expect_err("宣言より少ない軸は失敗する");

    assert_eq!(error.to_string(), "the fvar table is too short for the 2 axis records it declares: `test.ttf`");
  }

  #[test]
  fn truncated_instances_are_reported_instead_of_listing_none() {
    let bytes = fvar_bytes(1, 3, 8, &[axis_record(), instance_record(257, 100)]);

    let error = run_fvar_records(&bytes).expect_err("宣言より少ないインスタンスは失敗する");

    assert!(
      matches!(
        error,
        VariationAxesError::TruncatedRecords {
          records: "instance",
          declared: 3,
          ..
        }
      ),
      "read-fonts が空配列に畳んだ切り詰めを検出する: {error:?}"
    );
  }

  #[test]
  fn unreadable_instance_record_is_not_dropped() {
    // instanceSize 2 は軸 1 本の InstanceRecord（8 バイト）に足りず、要素の読み取りが Err になる
    let bytes = fvar_bytes(1, 2, 2, &[axis_record(), vec![0; 4]]);

    let error = run_fvar_records(&bytes).expect_err("読めない InstanceRecord は失敗する");

    assert!(
      matches!(
        error,
        VariationAxesError::Instance {
          instance_index: 0,
          ..
        }
      ),
      "Err 要素を黙って落とさない: {error:?}"
    );
  }

  /// nameID 256 のレコード 1 件だけを持つ name テーブル（format 0）。
  ///
  /// `string_offset` は文字列領域先頭からの位置で、0 なら "Th"（UTF-16BE）を指す。
  fn name_bytes(string_offset: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0u16.to_be_bytes()); // version
    bytes.extend_from_slice(&1u16.to_be_bytes()); // count
    bytes.extend_from_slice(&18u16.to_be_bytes()); // storageOffset（ヘッダ 6 + レコード 12）
    bytes.extend_from_slice(&3u16.to_be_bytes()); // platformID（Windows）
    bytes.extend_from_slice(&1u16.to_be_bytes()); // encodingID（Unicode BMP）
    bytes.extend_from_slice(&0x0409u16.to_be_bytes()); // languageID（en-US）
    bytes.extend_from_slice(&256u16.to_be_bytes()); // nameID
    bytes.extend_from_slice(&4u16.to_be_bytes()); // length
    bytes.extend_from_slice(&string_offset.to_be_bytes()); // stringOffset
    bytes.extend_from_slice(&[0, b'T', 0, b'h']); // 文字列領域
    return bytes;
  }

  #[test]
  fn absent_name_record_falls_back_to_the_name_id() {
    let bytes = name_bytes(0);
    let name = Name::read(FontData::new(&bytes)).expect("name テーブルは読める");

    assert_eq!(subfamily_name(&name, NameId::new(257)), format!("NameID({})", NameId::new(257)));
  }

  #[test]
  fn unreadable_name_string_is_marked_not_folded_into_the_name_id() {
    // 文字列の位置を文字列領域の外へ向ける
    let bytes = name_bytes(0x00ff);
    let name = Name::read(FontData::new(&bytes)).expect("name テーブルの枠は読める");

    let shown = subfamily_name(&name, NameId::new(256));

    assert!(
      shown.starts_with(&format!("NameID({}) (failed to read the name string:", NameId::new(256))),
      "「レコードが無い」と同じ表示に畳まない: {shown}"
    );
  }
}
