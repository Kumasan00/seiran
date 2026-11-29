//! 数式環境の種別 [`MathBlockKind`]・グリッド環境のセル配置 [`GridLayout`]・区切り括弧 [`MathDelimiter`]。

use std::str::FromStr;

use thiserror::Error;

/// ディスプレイ数式環境の種別
///
/// 採番（行ごとか環境全体に 1 つか）は種別に含めず、`HirMathRow::numbered` /
/// `HirMathBlock::numbered` がデータとして運ぶ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MathBlockKind {
  /// `equation` — 単一行・単一セル
  Equation,
  /// 行・列に分割する数式環境
  Grid(GridLayout),
  /// `cases` — 左波括弧 + 2 列
  Cases,
  /// `matrix` — グリッド整列 + 区切り括弧
  Matrix {
    /// 区切り括弧の種別
    delimiter: MathDelimiter,
  },
}

/// 行・列に分割する数式環境のセル配置
///
/// 採番の粒度とは独立の軸で、どの組み合わせも意味を持つ。列区切り `&` を受理するかは配置から決まる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridLayout {
  /// `&` 区切りの列を右・左交互に揃える
  Aligned,
  /// 単一列・各行中央寄せ
  Centered,
  /// 単一列・先頭行 = 左 / 末尾行 = 右 / 中間行 = 中央の階段配置
  Staircase,
}

/// 行列・場合分けを囲む区切り括弧の種別
///
/// `matrix` 環境の `[delimiter=...]` オプション引数で選ぶ。`cases` は常に左波括弧。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MathDelimiter {
  /// 括弧なし（既定）
  #[default]
  None,
  /// 丸括弧 `( )`
  Paren,
  /// 角括弧 `[ ]`
  Bracket,
  /// 波括弧 `{ }`
  Brace,
  /// 縦棒 `| |`
  Bar,
  /// 二重縦棒 `‖ ‖`
  DoubleBar,
}

/// [`MathDelimiter`] の `FromStr` が受理しない値を渡されたときのエラー。
#[derive(Debug, Error)]
#[error("delimiter must be one of `none`, `paren`, `bracket`, `brace`, `bar`, `dbar`")]
pub(crate) struct ParseMathDelimiterError;

impl FromStr for MathDelimiter {
  type Err = ParseMathDelimiterError;

  /// `matrix` 環境の `[delimiter=...]` オプション値文字列を [`MathDelimiter`] に変換する
  ///
  /// 受理する値は小文字の `none` / `paren` / `bracket` / `brace` / `bar` / `dbar` の完全一致だけ。
  /// 大文字を含む綴りは同じ値への第 2 の綴りになるので受理しない。前後の空白は任意引数の値の取り出しが除く。
  fn from_str(value: &str) -> Result<Self, Self::Err> {
    return match value {
      "none" => Ok(MathDelimiter::None),
      "paren" => Ok(MathDelimiter::Paren),
      "bracket" => Ok(MathDelimiter::Bracket),
      "brace" => Ok(MathDelimiter::Brace),
      "bar" => Ok(MathDelimiter::Bar),
      "dbar" => Ok(MathDelimiter::DoubleBar),
      _ => Err(ParseMathDelimiterError),
    };
  }
}

#[cfg(test)]
mod tests {
  use super::MathDelimiter;

  #[test]
  fn from_str_maps_lowercase_values() {
    assert_eq!("none".parse::<MathDelimiter>().ok(), Some(MathDelimiter::None));
    assert_eq!("paren".parse::<MathDelimiter>().ok(), Some(MathDelimiter::Paren));
    assert_eq!("bracket".parse::<MathDelimiter>().ok(), Some(MathDelimiter::Bracket));
    assert_eq!("brace".parse::<MathDelimiter>().ok(), Some(MathDelimiter::Brace));
    assert_eq!("bar".parse::<MathDelimiter>().ok(), Some(MathDelimiter::Bar));
    assert_eq!("dbar".parse::<MathDelimiter>().ok(), Some(MathDelimiter::DoubleBar));
  }

  #[test]
  fn from_str_rejects_uppercase_and_mixed_case() {
    for value in ["PAREN", "Paren", "BRACKET", "Dbar", "NONE"] {
      assert!(value.parse::<MathDelimiter>().is_err(), "{value} は第 2 の綴りなので拒否するはず");
    }
  }
}
