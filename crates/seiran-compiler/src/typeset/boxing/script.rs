//! テキストのスクリプト分類とフォント種別の解決

use icu_properties::{
  CodePointMapData,
  props::{EastAsianWidth, Script},
  script::ScriptWithExtensions,
};

use crate::{document::Typeface, project::FontType};

/// テキストをスクリプトに基づいて分割したセグメント
#[derive(Debug)]
pub(super) struct TextSegment {
  /// セグメントの文字列本体
  pub(super) text: String,
  /// このセグメントに割り当てるフォント種別
  pub(super) font_type: FontType,
  /// 分類された言語カテゴリ
  pub(super) category: ScriptCategory,
}

/// Unicode スクリプトを言語カテゴリに分類するための列挙型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScriptCategory {
  /// ラテン系スクリプト（Latin, Cyrillic, Greek など）
  Latin,
  /// 日本語スクリプト（Han, Hiragana, Katakana）
  Japanese,
}

/// テキストを Unicode スクリプトに基づいて分割し、各セグメントに適切なフォント種別を割り当てる
pub(super) fn split_text_by_script(typeface: Typeface, text: &str) -> Vec<TextSegment> {
  let script_data = CodePointMapData::<Script>::new();
  let east_asian_width_data = CodePointMapData::<EastAsianWidth>::new();
  let script_with_extensions_data = ScriptWithExtensions::new();

  let mut segments: Vec<TextSegment> = Vec::new();
  let mut current_text = String::new();
  let mut current_category: Option<ScriptCategory> = None;

  for ch in text.chars() {
    let script = script_data.get(ch);
    let category = match script {
      Script::Inherited => None,
      Script::Common => {
        let east_asian_width = east_asian_width_data.get(ch);
        match east_asian_width {
          EastAsianWidth::Fullwidth | EastAsianWidth::Wide => Some(ScriptCategory::Japanese),
          EastAsianWidth::Neutral | EastAsianWidth::Narrow | EastAsianWidth::Ambiguous | EastAsianWidth::Halfwidth => {
            if script_with_extensions_data.has_script(ch, Script::Han)
              || script_with_extensions_data.has_script(ch, Script::Hiragana)
              || script_with_extensions_data.has_script(ch, Script::Katakana)
            {
              Some(ScriptCategory::Japanese)
            } else {
              Some(ScriptCategory::Latin)
            }
          },
          _ => None,
        }
      },
      Script::Han | Script::Hiragana | Script::Katakana => Some(ScriptCategory::Japanese),
      _ => Some(ScriptCategory::Latin),
    };

    match category {
      None => {
        current_text.push(ch);
      },
      Some(cat) if current_category == Some(cat) => {
        current_text.push(ch);
      },
      Some(cat) => {
        if !current_text.is_empty() {
          let segment_category = current_category.unwrap_or(ScriptCategory::Latin);
          segments.push(TextSegment {
            text: current_text,
            font_type: resolve_font_type(typeface, segment_category),
            category: segment_category,
          });
          current_text = String::new();
        }
        current_category = Some(cat);
        current_text.push(ch);
      },
    }
  }

  if !current_text.is_empty() {
    let segment_category = current_category.unwrap_or(ScriptCategory::Latin);
    segments.push(TextSegment {
      text: current_text,
      font_type: resolve_font_type(typeface, segment_category),
      category: segment_category,
    });
  }

  return segments;
}

/// `Typeface` とスクリプトカテゴリから具体的な `FontType` を決定する
pub(super) fn resolve_font_type(typeface: Typeface, category: ScriptCategory) -> FontType {
  return match category {
    ScriptCategory::Japanese => match typeface {
      // 和文に italic は無く、数式フォントに和文グリフも無いため、どちらも明朝体へ戻す
      Typeface::Serif | Typeface::SerifItalic | Typeface::Math => FontType::JapaneseSerif,
      Typeface::SerifBold | Typeface::SerifBoldItalic => FontType::JapaneseSerifBold,
      Typeface::SansSerif | Typeface::SansSerifItalic => FontType::JapaneseSansSerif,
      Typeface::SansSerifBold | Typeface::SansSerifBoldItalic => FontType::JapaneseSansSerifBold,
      Typeface::Monospace | Typeface::MonospaceItalic => FontType::JapaneseMonospace,
      Typeface::MonospaceBold | Typeface::MonospaceBoldItalic => FontType::JapaneseMonospaceBold,
    },
    ScriptCategory::Latin => match typeface {
      Typeface::Serif => FontType::Serif,
      Typeface::SerifBold => FontType::SerifBold,
      Typeface::SerifItalic => FontType::SerifItalic,
      Typeface::SerifBoldItalic => FontType::SerifBoldItalic,
      Typeface::SansSerif => FontType::SansSerif,
      Typeface::SansSerifBold => FontType::SansSerifBold,
      Typeface::SansSerifItalic => FontType::SansSerifItalic,
      Typeface::SansSerifBoldItalic => FontType::SansSerifBoldItalic,
      Typeface::Monospace => FontType::Monospace,
      Typeface::MonospaceBold => FontType::MonospaceBold,
      Typeface::MonospaceItalic => FontType::MonospaceItalic,
      Typeface::MonospaceBoldItalic => FontType::MonospaceBoldItalic,
      Typeface::Math => FontType::Math,
    },
  };
}

/// 書体 `typeface` の字 `ch` を単独で組むときのフォント種別（振り分けは [`split_text_by_script`] と同じ）
pub(in crate::typeset) fn char_font_type(typeface: Typeface, ch: char) -> FontType {
  let mut buffer = [0u8; 4];
  let Some(segment) = split_text_by_script(typeface, ch.encode_utf8(&mut buffer)).pop() else {
    unreachable!(
      "split_text_by_script pushes every character of non-empty input into some segment and flushes the remainder at the end"
    );
  };
  return segment.font_type;
}

#[cfg(test)]
mod tests {
  use super::{FontType, ScriptCategory, Typeface, char_font_type, resolve_font_type, split_text_by_script};

  #[test]
  fn split_text_by_script_math_splits_latin_and_japanese() {
    let segments = split_text_by_script(Typeface::Math, "x速度+1");

    let types: Vec<FontType> = segments.iter().map(|s| return s.font_type).collect();
    let texts: Vec<&str> = segments.iter().map(|s| return s.text.as_str()).collect();
    assert_eq!(texts, vec!["x", "速度", "+1"], "スクリプトごとに分割されるはず: {segments:?}");
    assert_eq!(types, vec![FontType::Math, FontType::JapaneseSerif, FontType::Math]);
  }

  #[test]
  fn char_font_type_routes_a_single_char_like_split_text_by_script() {
    let types = ['x', '\u{1D465}', '速', 'ア', '\u{0E01}'].map(|ch| return char_font_type(Typeface::Math, ch));

    assert_eq!(
      types,
      [
        FontType::Math,
        FontType::Math,
        FontType::JapaneseSerif,
        FontType::JapaneseSerif,
        FontType::Math
      ]
    );
  }

  #[test]
  fn resolve_font_type_maps_every_typeface_per_category() {
    let cases = [
      (Typeface::Serif, FontType::JapaneseSerif, FontType::Serif),
      (Typeface::SerifBold, FontType::JapaneseSerifBold, FontType::SerifBold),
      (Typeface::SerifItalic, FontType::JapaneseSerif, FontType::SerifItalic),
      (Typeface::SerifBoldItalic, FontType::JapaneseSerifBold, FontType::SerifBoldItalic),
      (Typeface::SansSerif, FontType::JapaneseSansSerif, FontType::SansSerif),
      (Typeface::SansSerifBold, FontType::JapaneseSansSerifBold, FontType::SansSerifBold),
      (Typeface::SansSerifItalic, FontType::JapaneseSansSerif, FontType::SansSerifItalic),
      (Typeface::SansSerifBoldItalic, FontType::JapaneseSansSerifBold, FontType::SansSerifBoldItalic),
      (Typeface::Monospace, FontType::JapaneseMonospace, FontType::Monospace),
      (Typeface::MonospaceBold, FontType::JapaneseMonospaceBold, FontType::MonospaceBold),
      (Typeface::MonospaceItalic, FontType::JapaneseMonospace, FontType::MonospaceItalic),
      (Typeface::MonospaceBoldItalic, FontType::JapaneseMonospaceBold, FontType::MonospaceBoldItalic),
      (Typeface::Math, FontType::JapaneseSerif, FontType::Math),
    ];

    for (typeface, japanese, latin) in cases {
      assert_eq!(resolve_font_type(typeface, ScriptCategory::Japanese), japanese, "{typeface:?} の和文");
      assert_eq!(resolve_font_type(typeface, ScriptCategory::Latin), latin, "{typeface:?} の欧文");
    }
  }
}
