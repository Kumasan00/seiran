//! 参考文献セクションのスタイル設定型。

use garde::Validate;
use serde::Deserialize;

use crate::{
  document::TextAlignment,
  length::{Length, non_negative, positive},
  project::{ProjectPath, non_empty_text},
};

/// 参考文献セクションのスタイル設定
///
/// 書誌の見出しのしおり・目次での位置（深さ）は本文の見出しから決まり、このキーでは変えない。見出しの書体は `SerifBold` で
/// 固定する。
#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct ReferenceStyle {
  /// 参考文献セクションのタイトル文字列
  #[garde(custom(non_empty_text))]
  pub title: String,
  /// 書誌の見出しのフォントサイズ（エントリには効かない）
  #[garde(custom(positive))]
  pub title_font_size: Length,
  /// 書誌の見出しとエントリ列の間の下余白
  #[garde(custom(non_negative))]
  pub title_bottom_margin: Length,
  /// 書誌の見出し行の揃え。`None` は外側の縦リストの揃え（既定では `[text].alignment`）に従う
  #[garde(skip)]
  pub title_alignment: Option<TextAlignment>,
  /// 書誌の見出しの直前で改ページするか（直後では改ページしない）
  #[garde(skip)]
  pub title_page_break_before: bool,
  /// 引用整形に用いる CSL スタイルファイル（`.csl`）のパス。
  ///
  /// `None`（既定）で引用（`\cite`）が存在する場合は `semantics::citation` がエラーを報告する。
  /// deserialize では字句的に正規化されるだけで、[`load`](crate::style::load) が `PathResolver` で
  /// `base_dir` 基準の解決済み値へ置き換える。
  #[garde(skip)]
  pub csl_path: Option<ProjectPath>,
  /// 引用整形に用いる CSL ロケールファイル（`.xml`）のパス。
  ///
  /// 同一言語コードでは内蔵ロケールより優先される。`None` の場合は内蔵ロケールのみを使う。
  /// 解決の規則は `csl_path` と同じ。
  #[garde(skip)]
  pub locale_path: Option<ProjectPath>,
  /// 書誌の出力言語（CSL の active locale）を選ぶロケールコード（例 `"ja-JP"`）。
  ///
  /// active locale は次の優先順位で決まる: 本フィールド → [`locale_path`](Self::locale_path) の
  /// ファイルの `xml:lang` → `.csl` の `default-locale`（最終的に en-US）。
  /// [`load`](crate::style::load) が BCP 47 の標準形へ正規化する。
  #[garde(custom(validate_locale))]
  pub locale: Option<String>,
}

impl Default for ReferenceStyle {
  fn default() -> Self {
    return Self {
      title: "References".to_string(),
      title_font_size: Length::pt(20.0),
      title_bottom_margin: Length::pt(10.0),
      title_alignment: None,
      title_page_break_before: false,
      csl_path: None,
      locale_path: None,
      locale: None,
    };
  }
}

impl ReferenceStyle {
  /// 値を正規化する（現状はロケールコードを BCP 47 の標準形へ揃える）。
  pub(super) fn normalize(&mut self) {
    if let Some(code) = &self.locale
      && let Ok(langid) = unic_langid::LanguageIdentifier::from_bytes(code.as_bytes())
    {
      self.locale = Some(langid.to_string());
    }
  }
}

/// ロケールコードの構文を検証する `garde` カスタムバリデーター。
#[expect(
  clippy::ref_option,
  clippy::trivially_copy_pass_by_ref,
  reason = "garde の derive が生成する呼び出しコードが `&self.field` / `&()` を渡す固定シグネチャのため"
)]
fn validate_locale(value: &Option<String>, _: &()) -> garde::Result {
  let Some(code) = value else {
    return Ok(());
  };
  unic_langid::LanguageIdentifier::from_bytes(code.as_bytes()).map_err(|e| {
    return garde::Error::new(format!("is not a valid BCP 47 locale code: {e} (got {code:?})"));
  })?;
  return Ok(());
}

#[cfg(test)]
mod tests {
  use garde::Validate;

  use super::ReferenceStyle;
  use crate::{document::TextAlignment, length::Length, project::ProjectPath, style::parse};

  #[test]
  fn validate_rejects_empty_format() {
    let style = ReferenceStyle {
      title: String::new(),
      ..ReferenceStyle::default()
    };
    assert!(style.validate().is_err());
  }

  #[test]
  fn parse_accepts_top_level_reference_table() {
    let toml = "[reference]\n\
                title = \"参考文献\"\n\
                csl_path = \"styles/ieee.csl\"\n\
                locale_path = \"locales/locales-ja-JP.xml\"\n\
                locale = \"ja-JP\"\n";

    let style = parse(toml, "style.toml").expect("[reference] を含む style.toml はパースできるはず");

    assert_eq!(style.reference.title, "参考文献");
    assert_eq!(style.reference.csl_path, Some(ProjectPath::new("styles/ieee.csl")));
    assert_eq!(style.reference.locale_path, Some(ProjectPath::new("locales/locales-ja-JP.xml")));
    assert_eq!(style.reference.locale.as_deref(), Some("ja-JP"));
  }

  #[test]
  fn validate_accepts_well_formed_locale() {
    for code in ["en", "ja-JP", "zh-Hant", "es-419"] {
      let style = ReferenceStyle {
        locale: Some(code.to_string()),
        ..ReferenceStyle::default()
      };
      assert!(style.validate().is_ok(), "{code:?} は妥当なロケールとして許可されるべき");
    }
  }

  #[test]
  fn validate_rejects_malformed_locale() {
    for bad in ["", "j", "ja-", "ja JP"] {
      let style = ReferenceStyle {
        locale: Some(bad.to_string()),
        ..ReferenceStyle::default()
      };
      assert!(style.validate().is_err(), "{bad:?} は不正なロケールとして拒否されるべき");
    }
  }

  #[test]
  fn normalize_canonicalizes_locale_case() {
    let mut style = ReferenceStyle {
      locale: Some("EN-us".to_string()),
      ..ReferenceStyle::default()
    };
    style.normalize();
    assert_eq!(style.locale.as_deref(), Some("en-US"));
  }

  #[test]
  fn normalize_canonicalizes_underscore_separator() {
    let mut style = ReferenceStyle {
      locale: Some("ja_JP".to_string()),
      ..ReferenceStyle::default()
    };
    style.normalize();
    assert_eq!(style.locale.as_deref(), Some("ja-JP"));
  }

  #[test]
  fn parse_accepts_reference_title_keys() {
    let toml = "[reference]\n\
                title_font_size = \"30pt\"\n\
                title_bottom_margin = \"40pt\"\n\
                title_alignment = \"center\"\n\
                title_page_break_before = true\n";

    let style = parse(toml, "style.toml").expect("題目キーを含む [reference] はパースできるはず");

    assert_eq!(style.reference.title_font_size, Length::pt(30.0));
    assert_eq!(style.reference.title_bottom_margin, Length::pt(40.0));
    assert_eq!(style.reference.title_alignment, Some(TextAlignment::Center));
    assert!(style.reference.title_page_break_before);
  }

  #[test]
  fn parse_rejects_untitled_reference_font_size() {
    // 書誌の見出しにだけ効くことを名前で示す `title_` 付きのキーだけを受け付ける。旧名を黙って無視しない
    for (key, value) in [("font_size", "30pt"), ("bottom_margin", "40pt")] {
      let message = toml::from_str::<ReferenceStyle>(&format!("{key} = \"{value}\"\n")).unwrap_err().to_string();

      assert!(
        message.contains(&format!("unknown field `{key}`")),
        "{key} は未知キーとして拒否されるはず: {message}"
      );
    }
  }

  #[test]
  fn validate_rejects_zero_title_font_size() {
    let style = ReferenceStyle {
      title_font_size: Length::pt(0.0),
      ..ReferenceStyle::default()
    };

    assert!(style.validate().is_err());
  }
}
