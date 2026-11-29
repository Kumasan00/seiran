//! 本文段落（`HirNodeKind::Paragraph`）のスタイル設定型。

use garde::Validate;
use serde::Deserialize;

use crate::{
  document::{TextAlignment, Typeface},
  length::{Length, non_negative, positive},
  project::positive_finite,
};

/// 本文段落のスタイル設定
#[derive(Debug, Clone, Deserialize, Validate)]
#[garde(allow_unvalidated)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct TextBlockStyle {
  /// 本文の既定フォントサイズ
  #[garde(custom(positive))]
  pub font_size: Length,
  /// 行高（フォントサイズに対する倍率）
  #[garde(custom(positive_finite))]
  pub line_height_factor: f32,
  /// 段落末に挿入するスペース
  #[garde(custom(non_negative))]
  pub paragraph_spacing: Length,
  /// 段落先頭行の字下げ量（既定 0pt = 字下げなし）
  #[garde(custom(non_negative))]
  pub first_line_indent: Length,
  /// 段落本文の書体
  pub typeface: Typeface,
  /// 段落の揃え（既定は両端揃え）
  pub alignment: TextAlignment,
  /// JIS X 4051 のアキ調整（和文約物アキ・和欧文間アキ。既定は有効）
  pub punctuation_spacing: bool,
  /// 横書きの両端揃えの本文系段落で、自然幅では収まらない行末の和文句読点 1 字を利用幅の外へぶら下げるか（既定 `false`）。
  /// `punctuation_spacing = true` のときだけ受理する
  #[garde(custom(requires_punctuation_spacing(self.punctuation_spacing)))]
  pub hanging_punctuation: bool,
  /// 本文系段落の段落先頭の始め括弧の前アキ（既定 `none`）。`half` は `punctuation_spacing = true` のときだけ受理する
  #[garde(custom(open_bracket_requires_punctuation_spacing(self.punctuation_spacing)))]
  pub open_bracket_paragraph_start: OpenBracketAki,
  /// 本文系段落の行頭（折返し後・明示改行後）の始め括弧の前アキ（既定 `none`）。`half` は `punctuation_spacing = true`
  /// のときだけ受理する
  #[garde(custom(open_bracket_requires_punctuation_spacing(self.punctuation_spacing)))]
  pub open_bracket_line_start: OpenBracketAki,
}

/// 行頭に来た始め括弧の前アキ（JLReq §3.1.5）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OpenBracketAki {
  /// 前アキなし（天付き）
  #[default]
  None,
  /// 括弧の 1em の二分を残す
  Half,
}

impl Default for TextBlockStyle {
  fn default() -> Self {
    return Self {
      font_size: Length::pt(12.0),
      line_height_factor: 1.2,
      paragraph_spacing: Length::pt(12.0),
      first_line_indent: Length::pt(0.0),
      typeface: Typeface::Serif,
      alignment: TextAlignment::Justify,
      punctuation_spacing: true,
      hanging_punctuation: false,
      open_bracket_paragraph_start: OpenBracketAki::None,
      open_bracket_line_start: OpenBracketAki::None,
    };
  }
}

/// `punctuation_spacing` が `false` ならぶら下げを `false` に限る検証器を返す。
///
/// ぶら下げは約物アキ調整で詰めた句読点を前提にするので、アキ調整を切った本文では成り立たない。
fn requires_punctuation_spacing(punctuation_spacing: bool) -> impl FnOnce(&bool, &()) -> garde::Result {
  return move |hanging_punctuation, _ctx| {
    if !punctuation_spacing && *hanging_punctuation {
      return Err(garde::Error::new(
        "requires `punctuation_spacing = true`, because hanging punctuation relies on the spacing adjustment of punctuation",
      ));
    }
    return Ok(());
  };
}

/// `punctuation_spacing` が `false` なら行頭括弧の前アキを `none` に限る検証器を返す。
///
/// 二分を残す組み方は約物アキ調整で前アキを除いた始め括弧を前提にするので、アキ調整を切った本文では成り立たない。
fn open_bracket_requires_punctuation_spacing(
  punctuation_spacing: bool,
) -> impl FnOnce(&OpenBracketAki, &()) -> garde::Result {
  return move |aki, _ctx| {
    if !punctuation_spacing && *aki == OpenBracketAki::Half {
      return Err(garde::Error::new(
        "can be `\"half\"` only when `punctuation_spacing = true`, because the half-width space at line start relies on the spacing adjustment of opening brackets",
      ));
    }
    return Ok(());
  };
}

#[cfg(test)]
mod tests {
  use garde::Validate;

  use super::{OpenBracketAki, TextBlockStyle};
  use crate::{
    document::{TextAlignment, Typeface},
    length::Length,
  };

  /// `alignment` 1 キーだけを読むためのラッパ
  #[derive(Debug, serde::Deserialize)]
  struct Wrapper {
    alignment: TextAlignment,
  }

  #[test]
  fn text_alignment_deserializes_four_values() {
    let cases = [
      ("justify", TextAlignment::Justify),
      ("left", TextAlignment::Left),
      ("center", TextAlignment::Center),
      ("right", TextAlignment::Right),
    ];

    for (text, expected) in cases {
      let wrapper: Wrapper = toml::from_str(&format!("alignment = \"{text}\"")).unwrap();
      assert_eq!(wrapper.alignment, expected, "{text}");
    }
  }

  #[test]
  fn text_alignment_rejects_retired_ragged_right() {
    assert!(toml::from_str::<Wrapper>("alignment = \"ragged_right\"").is_err());
  }

  #[test]
  fn default_matches_documented_values() {
    let style = TextBlockStyle::default();

    assert!((style.font_size.to_pt() - 12.0).abs() < f32::EPSILON);
    assert!((style.line_height_factor - 1.2).abs() < f32::EPSILON);
    assert!((style.paragraph_spacing.to_pt() - 12.0).abs() < f32::EPSILON);
    assert!((style.first_line_indent.to_pt() - 0.0).abs() < f32::EPSILON);
    assert_eq!(style.typeface, Typeface::Serif);
    assert_eq!(style.alignment, TextAlignment::Justify, "alignment 未指定の既定は両端揃え");
    assert!(style.punctuation_spacing, "punctuation_spacing 未指定の既定は有効");
  }

  #[test]
  fn hanging_punctuation_defaults_to_off() {
    assert!(!TextBlockStyle::default().hanging_punctuation);
  }

  #[test]
  fn open_bracket_keys_default_to_none() {
    let style = TextBlockStyle::default();

    assert_eq!(style.open_bracket_paragraph_start, OpenBracketAki::None);
    assert_eq!(style.open_bracket_line_start, OpenBracketAki::None);
  }

  #[test]
  fn open_bracket_keys_read_none_and_half() {
    let style: TextBlockStyle =
      toml::from_str("open_bracket_paragraph_start = \"half\"\nopen_bracket_line_start = \"none\"").unwrap();

    assert_eq!(style.open_bracket_paragraph_start, OpenBracketAki::Half);
    assert_eq!(style.open_bracket_line_start, OpenBracketAki::None);
  }

  #[test]
  fn open_bracket_rejects_an_unknown_value() {
    assert!(toml::from_str::<TextBlockStyle>("open_bracket_line_start = \"quarter\"").is_err());
  }

  #[test]
  fn validate_accepts_none_open_bracket_without_punctuation_spacing() {
    let style: TextBlockStyle =
      toml::from_str("punctuation_spacing = false\nopen_bracket_line_start = \"none\"").unwrap();

    assert!(style.validate().is_ok());
  }

  #[test]
  fn validate_rejects_hanging_punctuation_without_punctuation_spacing() {
    let style: TextBlockStyle = toml::from_str("punctuation_spacing = false\nhanging_punctuation = true").unwrap();

    assert!(style.validate().is_err());
  }

  #[test]
  fn deserializes_punctuation_spacing_toggle() {
    let style: TextBlockStyle = toml::from_str("punctuation_spacing = false").unwrap();

    assert!(!style.punctuation_spacing);
  }

  #[test]
  fn validate_rejects_zero_font_size() {
    let style = TextBlockStyle {
      font_size: Length::pt(0.0),
      ..TextBlockStyle::default()
    };

    assert!(style.validate().is_err());
  }

  #[test]
  fn validate_rejects_zero_line_height_factor() {
    let style = TextBlockStyle {
      line_height_factor: 0.0,
      ..TextBlockStyle::default()
    };

    assert!(style.validate().is_err());
  }

  #[test]
  fn validate_rejects_negative_first_line_indent() {
    let style = TextBlockStyle {
      first_line_indent: Length::pt(-1.0),
      ..TextBlockStyle::default()
    };

    assert!(style.validate().is_err());
  }

  #[test]
  fn validate_accepts_zero_paragraph_spacing() {
    let style = TextBlockStyle {
      paragraph_spacing: Length::pt(0.0),
      ..TextBlockStyle::default()
    };

    assert!(style.validate().is_ok());
  }

  #[test]
  fn validate_rejects_negative_paragraph_spacing() {
    let style = TextBlockStyle {
      paragraph_spacing: Length::pt(-1.0),
      ..TextBlockStyle::default()
    };

    assert!(style.validate().is_err());
  }
}
