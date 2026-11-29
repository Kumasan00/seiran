//! `table` 環境の任意引数（`columns` / `widths` / `label` / `breakable`）解析

use crate::{
  document::{ColumnAlign, ColumnWidth},
  frontend::{
    evaluator::{
      EvalError,
      opt_args::{self, OptArgs, OptDecl, OptKey},
      signature::Signature,
    },
    syntax::view::EnvironmentView,
  },
  length::{Length, ParseLengthError},
};

/// `table[columns=left center right decimal]`（列の揃え）
const COLUMNS: OptKey<String> = opt_args::string("columns");
/// `table[widths=auto 5cm *]`（列幅）
const WIDTHS: OptKey<String> = opt_args::string("widths");
/// `table[label=...]`（`\ref` からの参照用）
const LABEL: OptKey<String> = opt_args::string("label");
/// `table[breakable=...]`（改ページによる分割を許可するか。既定 `true`）
const BREAKABLE: OptKey<bool> = opt_args::boolean("breakable");
/// `table` 環境が受け付けるキー
const KEYS: &[OptDecl] = &[
  COLUMNS.decl(),
  WIDTHS.decl(),
  LABEL.decl(),
  BREAKABLE.decl(),
];

/// `table` 環境の署名
pub(in crate::frontend::evaluator::environment) const SIGNATURE: Signature<0> = Signature::keys_only(KEYS);

/// `table` 環境の任意引数を集約した構造体
pub(super) struct TableOptArgs {
  /// `columns` オプションの生文字列（未指定なら `None`）
  pub(super) columns_spec: Option<String>,
  /// `widths` オプションの生文字列（未指定なら `None`）
  pub(super) widths_spec: Option<String>,
  /// `label` オプション（`\ref` からの参照用）
  pub(super) label: Option<String>,
  /// 改ページによる表の分割を許可するか（既定 `true`）
  pub(super) breakable: bool,
}

/// 署名で検査済みの `table` の任意引数（`columns` / `widths` / `label` / `breakable`）をスカラー化する
pub(super) fn table_opt_args(opts: &OptArgs) -> TableOptArgs {
  return TableOptArgs {
    columns_spec: opts.get(COLUMNS),
    widths_spec: opts.get(WIDTHS),
    label: opts.get(LABEL),
    breakable: opts.get(BREAKABLE).unwrap_or(true),
  };
}

/// `columns=left center right decimal` の値を [`ColumnAlign`] の列に変換する
pub(super) fn parse_columns_spec(spec: &str, view: &EnvironmentView<'_>) -> Result<Vec<ColumnAlign>, EvalError> {
  let invalid = || {
    return EvalError::InvalidOptArgValue {
      name: "table".to_string(),
      key: "columns".to_string(),
      expected: "space-separated `left` / `center` / `right` / `decimal`".to_string(),
      span: view.span().into(),
    };
  };
  let tokens: Vec<&str> = spec.split_whitespace().collect();
  if tokens.is_empty() {
    return Err(invalid());
  }
  return tokens.iter().map(|t| return t.parse::<ColumnAlign>().ok().ok_or_else(invalid)).collect();
}

/// `widths=auto auto 5cm 0.3 *` の値を [`ColumnWidth`] の列に変換する
pub(super) fn parse_widths_spec(spec: &str, view: &EnvironmentView<'_>) -> Result<Vec<ColumnWidth>, EvalError> {
  let invalid = || {
    return EvalError::InvalidOptArgValue {
      name: "table".to_string(),
      key: "widths".to_string(),
      expected: "space-separated `auto` / `<num>pt` / `<num>mm` / `<num>cm` / a ratio between 0 and 1 / `*`"
        .to_string(),
      span: view.span().into(),
    };
  };
  let tokens: Vec<&str> = spec.split_whitespace().collect();
  if tokens.is_empty() {
    return Err(invalid());
  }
  return tokens.iter().map(|t| return parse_width_token(t, view, invalid)).collect();
}

/// `widths=` の 1 トークンを [`ColumnWidth`] に変換する
///
/// 受理する形式: `auto` / `*` / 正の長さ（書式は [`Length`] の `FromStr` と同じ）/
/// 単位のない `0` より大きく `1` 以下の小数（本文幅に対する比率）。
/// 単位の有無で長さと比率が決まるので、両者の読みがぶつかることはない。
fn parse_width_token(
  token: &str,
  view: &EnvironmentView<'_>,
  invalid: impl Fn() -> EvalError,
) -> Result<ColumnWidth, EvalError> {
  if token == "auto" {
    return Ok(ColumnWidth::Auto);
  }
  if token == "*" {
    return Ok(ColumnWidth::Flex);
  }
  match token.parse::<Length>() {
    Ok(length) => {
      return if length.is_positive() {
        Ok(ColumnWidth::Fixed(length))
      } else {
        Err(invalid())
      };
    },
    Err(ParseLengthError::OutOfRange { .. }) => {
      return Err(EvalError::LengthOutOfRange {
        value: token.to_string(),
        span: view.span().into(),
      });
    },
    // 長さの書式でなければ比率として読む
    Err(ParseLengthError::Format { .. }) => {},
  }
  let ratio: f32 = token.parse().ok().ok_or_else(&invalid)?;
  if !(ratio.is_finite() && ratio > 0.0 && ratio <= 1.0) {
    return Err(invalid());
  }
  return Ok(ColumnWidth::Ratio(ratio));
}
