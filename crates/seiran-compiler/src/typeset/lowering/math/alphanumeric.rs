//! Mathematical Alphanumeric Symbols へのコードポイント変換

use crate::document::MathVariant;

/// Mathematical Alphanumeric ブロックの `base` から `offset` 文字目の文字を返す
///
/// # Panics
///
/// `base + offset` が Unicode スカラー値でない場合にパニックします。呼び出し元が渡す `base` は
/// この module がリテラルで持つブロック先頭（0x1D400〜0x1D7F6）、`offset` は ASCII 英数字の差分
/// （25 以下）か [`greek_math_offset`] の値（57 以下）なので、サロゲート域にも 0x10FFFF 超にも
/// 届かず、通常は起こりません。
fn math_alphanumeric(base: u32, offset: u32) -> char {
  let Some(ch) = char::from_u32(base + offset) else {
    unreachable!(
      "base (a literal at the start of the 0x1D400..0x1D7F6 block) plus offset (at most 57) reaches neither the surrogate range nor beyond 0x10FFFF: base={base:#x} offset={offset}"
    )
  };
  return ch;
}

/// 1 文字を `variant` に応じた Mathematical Alphanumeric コードポイントへ変換する
pub(in crate::typeset) fn translate_math_char(ch: char, variant: Option<MathVariant>) -> char {
  // `hole` は連続ブロックの外にある字（Letterlike Symbols に散在する黒板太字の ℝ=U+211D・italic の h=U+210E・
  // 黒板太字のギリシャ 4 字、ブロック末尾の太字 digamma）を上書きするためのルックアップ。範囲より先に引く。
  let map_ascii = |ch: char, upper_base: u32, lower_base: u32, hole: fn(char) -> Option<char>| -> char {
    if let Some(mapped) = hole(ch) {
      return mapped;
    }
    match ch {
      'A'..='Z' => return math_alphanumeric(upper_base, ch as u32 - 'A' as u32),
      'a'..='z' => return math_alphanumeric(lower_base, ch as u32 - 'a' as u32),
      _ => return ch,
    }
  };

  let map_digit = |ch: char, base: u32| -> char {
    match ch {
      '0'..='9' => return math_alphanumeric(base, ch as u32 - '0' as u32),
      _ => return ch,
    }
  };

  let map_greek = |ch: char, base: u32| -> char {
    match greek_math_offset(ch) {
      Some(offset) => return math_alphanumeric(base, offset),
      None => return ch,
    }
  };

  match variant {
    None => {
      // デフォルト: ASCII 英字のみ Mathematical Italic、h 例外、Greek/digits は素通し
      return map_ascii(ch, 0x1d434, 0x1d44e, italic_hole);
    },
    Some(MathVariant::Serif) => return ch,
    Some(MathVariant::Italic) => {
      let mapped = map_ascii(ch, 0x1d434, 0x1d44e, italic_hole);
      if mapped != ch {
        return mapped;
      }
      return map_greek(ch, 0x1d6e2);
    },
    Some(MathVariant::Bold) => {
      let mapped = map_ascii(ch, 0x1d400, 0x1d41a, bold_hole);
      if mapped != ch {
        return mapped;
      }
      let mapped = map_digit(ch, 0x1d7ce);
      if mapped != ch {
        return mapped;
      }
      return map_greek(ch, 0x1d6a8);
    },
    Some(MathVariant::BoldItalic) => {
      let mapped = map_ascii(ch, 0x1d468, 0x1d482, no_hole);
      if mapped != ch {
        return mapped;
      }
      return map_greek(ch, 0x1d71c);
    },
    Some(MathVariant::Sans) => {
      let mapped = map_ascii(ch, 0x1d5a0, 0x1d5ba, no_hole);
      if mapped != ch {
        return mapped;
      }
      return map_digit(ch, 0x1d7e2);
    },
    Some(MathVariant::SansItalic) => {
      return map_ascii(ch, 0x1d608, 0x1d622, no_hole);
    },
    Some(MathVariant::SansBold) => {
      let mapped = map_ascii(ch, 0x1d5d4, 0x1d5ee, no_hole);
      if mapped != ch {
        return mapped;
      }
      let mapped = map_digit(ch, 0x1d7ec);
      if mapped != ch {
        return mapped;
      }
      return map_greek(ch, 0x1d756);
    },
    Some(MathVariant::SansBoldItalic) => {
      let mapped = map_ascii(ch, 0x1d63c, 0x1d656, no_hole);
      if mapped != ch {
        return mapped;
      }
      return map_greek(ch, 0x1d790);
    },
    Some(MathVariant::Mono) => {
      let mapped = map_ascii(ch, 0x1d670, 0x1d68a, no_hole);
      if mapped != ch {
        return mapped;
      }
      return map_digit(ch, 0x1d7f6);
    },
    Some(MathVariant::DoubleStruck) => {
      // 黒板太字: 大文字に 7 個の穴（ℂ ℍ ℕ ℙ ℚ ℝ ℤ）。小文字・数字は連続。Greek は連続ブロックが無く、穴の 4 字（ℼ ℽ ℾ ℿ）だけ
      let mapped = map_ascii(ch, 0x1d538, 0x1d552, double_struck_hole);
      if mapped != ch {
        return mapped;
      }
      return map_digit(ch, 0x1d7d8);
    },
    Some(MathVariant::Script | MathVariant::Calligraphic) => {
      // スクリプト（roundhand）とカリグラフィー（chancery）は同一の基底コードポイントを共有する
      // （大文字に 8 個・小文字に 3 個の穴。数字・Greek は素通し）。chancery 字形は `push_math_char` が
      // 付ける異体字セレクタ VS1（U+FE00）で選ぶ（VS1 はフォント依存。非対応フォントではスクリプト字形）。
      return map_ascii(ch, 0x1d49c, 0x1d4b6, script_hole);
    },
    Some(MathVariant::Fraktur) => {
      // フラクトゥール: 大文字に 5 個の穴（ℭ ℌ ℑ ℜ ℨ）。小文字は連続。数字・Greek は素通し
      return map_ascii(ch, 0x1d504, 0x1d51e, fraktur_hole);
    },
    Some(MathVariant::ScriptBold) => {
      // 太字スクリプト: 大文字・小文字とも連続（穴なし）。数字・Greek は Unicode 未定義のため素通し
      return map_ascii(ch, 0x1d4d0, 0x1d4ea, no_hole);
    },
    Some(MathVariant::FrakturBold) => {
      // 太字フラクトゥール: 大文字・小文字とも連続（穴なし）。数字・Greek は素通し
      return map_ascii(ch, 0x1d56c, 0x1d586, no_hole);
    },
  }
}

/// 1 文字を `variant` に応じて変換し、必要なら異体字セレクタを付けて `out` に書き込む
pub(super) fn push_math_char(out: &mut String, ch: char, variant: Option<MathVariant>) {
  out.push(translate_math_char(ch, variant));
  if variant == Some(MathVariant::Calligraphic) && ch.is_ascii_alphabetic() {
    out.push('\u{FE00}');
  }
}

/// 穴なし字体用のルックアップ（常に `None`）
fn no_hole(_ch: char) -> Option<char> { return None; }

/// Mathematical Italic の穴: 小文字 `h` は U+210E PLANCK CONSTANT
fn italic_hole(ch: char) -> Option<char> {
  return match ch {
    'h' => Some('\u{210E}'),
    _ => None,
  };
}

/// Mathematical Bold の穴: digamma は太字 Greek ブロックの外（U+1D7CA / U+1D7CB）
fn bold_hole(ch: char) -> Option<char> {
  return match ch {
    '\u{03DC}' => Some('\u{1D7CA}'), // 𝟊
    '\u{03DD}' => Some('\u{1D7CB}'), // 𝟋
    _ => None,
  };
}

/// Mathematical Double-Struck（黒板太字）の穴
fn double_struck_hole(ch: char) -> Option<char> {
  return match ch {
    'C' => Some('\u{2102}'),        // ℂ
    'H' => Some('\u{210D}'),        // ℍ
    'N' => Some('\u{2115}'),        // ℕ
    'P' => Some('\u{2119}'),        // ℙ
    'Q' => Some('\u{211A}'),        // ℚ
    'R' => Some('\u{211D}'),        // ℝ
    'Z' => Some('\u{2124}'),        // ℤ
    '\u{03C0}' => Some('\u{213C}'), // ℼ
    '\u{03B3}' => Some('\u{213D}'), // ℽ
    '\u{0393}' => Some('\u{213E}'), // ℾ
    '\u{03A0}' => Some('\u{213F}'), // ℿ
    _ => None,
  };
}

/// Mathematical Script（スクリプト / カリグラフィー共用の基底）の穴
fn script_hole(ch: char) -> Option<char> {
  return match ch {
    'B' => Some('\u{212C}'), // ℬ
    'E' => Some('\u{2130}'), // ℰ
    'F' => Some('\u{2131}'), // ℱ
    'H' => Some('\u{210B}'), // ℋ
    'I' => Some('\u{2110}'), // ℐ
    'L' => Some('\u{2112}'), // ℒ
    'M' => Some('\u{2133}'), // ℳ
    'R' => Some('\u{211B}'), // ℛ
    'e' => Some('\u{212F}'), // ℯ
    'g' => Some('\u{210A}'), // ℊ
    'o' => Some('\u{2134}'), // ℴ
    _ => None,
  };
}

/// Mathematical Fraktur（フラクトゥール）の穴
fn fraktur_hole(ch: char) -> Option<char> {
  return match ch {
    'C' => Some('\u{212D}'), // ℭ
    'H' => Some('\u{210C}'), // ℌ
    'I' => Some('\u{2111}'), // ℑ
    'R' => Some('\u{211C}'), // ℜ
    'Z' => Some('\u{2128}'), // ℨ
    _ => None,
  };
}

/// Mathematical Greek の 1 字体ぶん（58 字）の並び。添字が字体ブロック先頭からのオフセット
///
/// Unicode の Mathematical Alphanumeric Symbols の Greek 部分の配列順（大文字 Α..Ρ・ϴ・Σ..Ω・∇・小文字 α..ω・
/// ∂ ϵ ϑ ϰ ϕ ϱ ϖ）。
const MATH_GREEK: [char; 58] = [
  '\u{0391}', '\u{0392}', '\u{0393}', '\u{0394}', '\u{0395}', '\u{0396}', '\u{0397}', '\u{0398}', '\u{0399}',
  '\u{039A}', '\u{039B}', '\u{039C}', '\u{039D}', '\u{039E}', '\u{039F}', '\u{03A0}', '\u{03A1}', '\u{03F4}',
  '\u{03A3}', '\u{03A4}', '\u{03A5}', '\u{03A6}', '\u{03A7}', '\u{03A8}', '\u{03A9}', '\u{2207}', '\u{03B1}',
  '\u{03B2}', '\u{03B3}', '\u{03B4}', '\u{03B5}', '\u{03B6}', '\u{03B7}', '\u{03B8}', '\u{03B9}', '\u{03BA}',
  '\u{03BB}', '\u{03BC}', '\u{03BD}', '\u{03BE}', '\u{03BF}', '\u{03C0}', '\u{03C1}', '\u{03C2}', '\u{03C3}',
  '\u{03C4}', '\u{03C5}', '\u{03C6}', '\u{03C7}', '\u{03C8}', '\u{03C9}', '\u{2202}', '\u{03F5}', '\u{03D1}',
  '\u{03F0}', '\u{03D5}', '\u{03F1}', '\u{03D6}',
];

/// Greek 文字 1 文字の Mathematical Greek block 内オフセットを返す
fn greek_math_offset(ch: char) -> Option<u32> {
  return MATH_GREEK.iter().position(|&greek| return greek == ch).map(|offset| {
    return u32::try_from(offset).expect("MATH_GREEK has 58 characters, so the index fits in u32");
  });
}

/// 数学用英数字（U+1D400〜U+1D7FF）を、字体を落とした素の字へ戻す（範囲外と未割当の字はそのまま）
///
/// [`translate_math_char`] の逆。ブロックは字体ごとに同じ並びを繰り返すので、ラテン（52 字）・Greek（58 字）・
/// 数字（10 字）の周期で戻す。ラテン範囲内の未割当（Letterlike Symbols に移った穴）も式で素の字になるが、
/// 未割当の字は入力に来ても意味を持たない。
pub(super) fn plain_math_char(ch: char) -> char {
  let code = u32::from(ch);
  let offset_char = |base: char, offset: u32| -> char {
    return char::from_u32(u32::from(base) + offset)
      .expect("the period offset from the start of ASCII letters or digits fits in ASCII");
  };
  return match code {
    0x1d400..=0x1d6a3 => match (code - 0x1d400) % 52 {
      offset @ 0..26 => offset_char('A', offset),
      offset => offset_char('a', offset - 26),
    },
    0x1d6a4 => '\u{0131}',
    0x1d6a5 => '\u{0237}',
    0x1d6a8..=0x1d7c9 => MATH_GREEK[usize::try_from((code - 0x1d6a8) % 58).expect("values below 58 fit in usize")],
    0x1d7ca => '\u{03DC}',
    0x1d7cb => '\u{03DD}',
    0x1d7ce..=0x1d7ff => offset_char('0', (code - 0x1d7ce) % 10),
    _ => ch,
  };
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn translate_default_italicizes_ascii_letters_only() {
    assert_eq!(translate_math_char('a', None), '\u{1D44E}'); // mathematical italic a
    assert_eq!(translate_math_char('z', None), '\u{1D467}'); // mathematical italic z
    assert_eq!(translate_math_char('A', None), '\u{1D434}'); // mathematical italic A
    assert_eq!(translate_math_char('Z', None), '\u{1D44D}'); // mathematical italic Z
    assert_eq!(translate_math_char('h', None), '\u{210E}'); // PLANCK CONSTANT (h 例外)
    assert_eq!(translate_math_char('1', None), '1', "デフォルトでは数字は素通し");
    assert_eq!(translate_math_char('+', None), '+', "記号は素通し");
    assert_eq!(translate_math_char('α', None), 'α', "Greek もデフォルトは素通し");
  }

  #[test]
  fn translate_bold_covers_letters_digits_greek() {
    let variant = Some(MathVariant::Bold);
    assert_eq!(translate_math_char('x', variant), '\u{1D431}'); // mathematical bold x
    assert_eq!(translate_math_char('A', variant), '\u{1D400}'); // mathematical bold A
    assert_eq!(translate_math_char('0', variant), '\u{1D7CE}'); // mathematical bold digit 0
    assert_eq!(translate_math_char('9', variant), '\u{1D7D7}'); // mathematical bold digit 9
    assert_eq!(translate_math_char('α', variant), '\u{1D6C2}'); // mathematical bold alpha
    assert_eq!(translate_math_char('Ω', variant), '\u{1D6C0}'); // mathematical bold Omega
    assert_eq!(translate_math_char('+', variant), '+', "記号は素通し");
  }

  #[test]
  fn translate_double_struck_maps_four_greek_letters_only() {
    let variant = Some(MathVariant::DoubleStruck);
    assert_eq!(translate_math_char('γ', variant), '\u{213D}'); // ℽ
    assert_eq!(translate_math_char('Γ', variant), '\u{213E}'); // ℾ
    assert_eq!(translate_math_char('Π', variant), '\u{213F}'); // ℿ
    assert_eq!(translate_math_char('π', variant), '\u{213C}'); // ℼ
    assert_eq!(translate_math_char('Σ', variant), 'Σ', "⅀ は演算子の記号で、Σ の黒板太字ではない");
    assert_eq!(
      translate_math_char('γ', Some(MathVariant::Bold)),
      '\u{1D6C4}',
      "ほかの字体のギリシャ写像は変わらない"
    );
  }

  #[test]
  fn translate_digamma_maps_only_under_bold() {
    assert_eq!(translate_math_char('\u{03DC}', Some(MathVariant::Bold)), '\u{1D7CA}'); // 𝟊
    assert_eq!(translate_math_char('\u{03DD}', Some(MathVariant::Bold)), '\u{1D7CB}'); // 𝟋
    assert_eq!(translate_math_char('\u{03F4}', Some(MathVariant::Bold)), '\u{1D6B9}'); // 𝚹（ϴ は連続ブロック内）
    for variant in [
      None,
      Some(MathVariant::Italic),
      Some(MathVariant::BoldItalic),
      Some(MathVariant::SansBold),
      Some(MathVariant::DoubleStruck),
    ] {
      assert_eq!(translate_math_char('\u{03DD}', variant), '\u{03DD}', "{variant:?} の digamma は素通し");
    }
  }

  #[test]
  fn translate_italic_h_uses_planck_constant_exception() {
    assert_eq!(translate_math_char('h', Some(MathVariant::Italic)), '\u{210E}');
    assert_eq!(
      translate_math_char('h', Some(MathVariant::BoldItalic)),
      '\u{1D489}',
      "BoldItalic h は通常コードポイント"
    );
  }

  #[test]
  fn translate_mono_keeps_greek_passthrough() {
    assert_eq!(translate_math_char('α', Some(MathVariant::Mono)), 'α');
    assert_eq!(translate_math_char('a', Some(MathVariant::Mono)), '\u{1D68A}'); // mono a
    assert_eq!(translate_math_char('5', Some(MathVariant::Mono)), '\u{1D7FB}'); // mono digit 5
  }

  #[test]
  fn translate_serif_is_passthrough() {
    let variant = Some(MathVariant::Serif);
    assert_eq!(translate_math_char('x', variant), 'x');
    assert_eq!(translate_math_char('1', variant), '1');
    assert_eq!(translate_math_char('α', variant), 'α');
  }

  #[test]
  fn translate_sans_skips_greek() {
    let variant = Some(MathVariant::Sans);
    assert_eq!(translate_math_char('a', variant), '\u{1D5BA}'); // sans a
    assert_eq!(translate_math_char('1', variant), '\u{1D7E3}'); // sans digit 1
    assert_eq!(translate_math_char('α', variant), 'α', "Sans Greek は Unicode 未定義のため素通し");
  }

  #[test]
  fn translate_double_struck_handles_letterlike_holes() {
    let variant = Some(MathVariant::DoubleStruck);
    assert_eq!(translate_math_char('A', variant), '\u{1D538}'); // 連続 (穴なし)
    assert_eq!(translate_math_char('D', variant), '\u{1D53B}'); // 連続
    assert_eq!(translate_math_char('C', variant), '\u{2102}'); // ℂ (穴)
    assert_eq!(translate_math_char('H', variant), '\u{210D}'); // ℍ (穴)
    assert_eq!(translate_math_char('N', variant), '\u{2115}'); // ℕ (穴)
    assert_eq!(translate_math_char('R', variant), '\u{211D}'); // ℝ (穴)
    assert_eq!(translate_math_char('Z', variant), '\u{2124}'); // ℤ (穴)
    assert_eq!(translate_math_char('a', variant), '\u{1D552}'); // 小文字は連続
    assert_eq!(translate_math_char('z', variant), '\u{1D56B}');
    assert_eq!(translate_math_char('0', variant), '\u{1D7D8}'); // 数字
    assert_eq!(translate_math_char('9', variant), '\u{1D7E1}');
    assert_eq!(translate_math_char('α', variant), 'α', "ℼ ℽ ℾ ℿ 以外の黒板太字 Greek は Unicode 未定義のため素通し");
  }

  #[test]
  fn translate_fraktur_handles_letterlike_holes() {
    let variant = Some(MathVariant::Fraktur);
    assert_eq!(translate_math_char('A', variant), '\u{1D504}'); // 連続
    assert_eq!(translate_math_char('C', variant), '\u{212D}'); // ℭ (穴)
    assert_eq!(translate_math_char('H', variant), '\u{210C}'); // ℌ (穴)
    assert_eq!(translate_math_char('I', variant), '\u{2111}'); // ℑ (穴)
    assert_eq!(translate_math_char('R', variant), '\u{211C}'); // ℜ (穴)
    assert_eq!(translate_math_char('Z', variant), '\u{2128}'); // ℨ (穴)
    assert_eq!(translate_math_char('a', variant), '\u{1D51E}'); // 小文字は連続
    assert_eq!(translate_math_char('z', variant), '\u{1D537}');
    assert_eq!(translate_math_char('1', variant), '1', "フラクトゥール数字は素通し");
  }

  #[test]
  fn translate_script_handles_letterlike_holes() {
    let variant = Some(MathVariant::Script);
    assert_eq!(translate_math_char('A', variant), '\u{1D49C}'); // 連続
    assert_eq!(translate_math_char('B', variant), '\u{212C}'); // ℬ (穴)
    assert_eq!(translate_math_char('H', variant), '\u{210B}'); // ℋ (穴)
    assert_eq!(translate_math_char('L', variant), '\u{2112}'); // ℒ (穴)
    assert_eq!(translate_math_char('R', variant), '\u{211B}'); // ℛ (穴)
    assert_eq!(translate_math_char('a', variant), '\u{1D4B6}'); // 連続小文字
    assert_eq!(translate_math_char('e', variant), '\u{212F}'); // ℯ (穴)
    assert_eq!(translate_math_char('g', variant), '\u{210A}'); // ℊ (穴)
    assert_eq!(translate_math_char('o', variant), '\u{2134}'); // ℴ (穴)
    assert_eq!(translate_math_char('1', variant), '1', "スクリプト数字は素通し");
  }

  #[test]
  fn translate_script_bold_maps_contiguous_block() {
    let variant = Some(MathVariant::ScriptBold);
    assert_eq!(translate_math_char('A', variant), '\u{1D4D0}'); // 大文字 base 先頭
    assert_eq!(translate_math_char('Z', variant), '\u{1D4E9}'); // 大文字 base 末尾
    assert_eq!(translate_math_char('a', variant), '\u{1D4EA}'); // 小文字 base 先頭
    assert_eq!(translate_math_char('z', variant), '\u{1D503}'); // 小文字 base 末尾
    assert_eq!(translate_math_char('1', variant), '1', "太字スクリプト数字は素通し");
    assert_eq!(translate_math_char('α', variant), 'α', "太字スクリプト Greek は Unicode 未定義のため素通し");
  }

  #[test]
  fn push_math_char_appends_vs1_only_for_calligraphic_letters() {
    let cal = Some(MathVariant::Calligraphic);

    let mut a = String::new();
    push_math_char(&mut a, 'A', cal);
    assert_eq!(a, "\u{1D49C}\u{FE00}", "カリグラフィー英字は基底 + VS1");

    let mut hole = String::new();
    push_math_char(&mut hole, 'B', cal);
    assert_eq!(hole, "\u{212C}\u{FE00}", "Letterlike の穴文字にも VS1 を付与");

    let mut digit = String::new();
    push_math_char(&mut digit, '1', cal);
    assert_eq!(digit, "1", "数字には VS1 を付けない");
  }

  #[test]
  fn push_math_char_keeps_other_styles_unchanged() {
    let mut script = String::new();
    push_math_char(&mut script, 'A', Some(MathVariant::Script));
    assert_eq!(script, "\u{1D49C}", "スクリプトは VS1 無し（既存挙動不変）");

    let mut default = String::new();
    push_math_char(&mut default, 'x', None);
    assert_eq!(default, "\u{1D465}", "デフォルトは italic 化のみ");
  }

  #[test]
  fn translate_fraktur_bold_maps_contiguous_block() {
    let variant = Some(MathVariant::FrakturBold);
    assert_eq!(translate_math_char('A', variant), '\u{1D56C}'); // 大文字 base 先頭
    assert_eq!(translate_math_char('Z', variant), '\u{1D585}'); // 大文字 base 末尾
    assert_eq!(translate_math_char('a', variant), '\u{1D586}'); // 小文字 base 先頭
    assert_eq!(translate_math_char('z', variant), '\u{1D59F}'); // 小文字 base 末尾
    assert_eq!(translate_math_char('1', variant), '1', "太字フラクトゥール数字は素通し");
    assert_eq!(translate_math_char('α', variant), 'α', "太字フラクトゥール Greek は Unicode 未定義のため素通し");
  }

  #[test]
  fn plain_math_char_inverts_every_translation() {
    let variants = [
      MathVariant::Serif,
      MathVariant::Italic,
      MathVariant::Bold,
      MathVariant::BoldItalic,
      MathVariant::Sans,
      MathVariant::SansItalic,
      MathVariant::SansBold,
      MathVariant::SansBoldItalic,
      MathVariant::Mono,
      MathVariant::DoubleStruck,
      MathVariant::Script,
      MathVariant::Calligraphic,
      MathVariant::Fraktur,
      MathVariant::ScriptBold,
      MathVariant::FrakturBold,
    ];
    let chars: Vec<char> = ('A'..='Z')
      .chain('a'..='z')
      .chain('0'..='9')
      .chain(MATH_GREEK)
      .chain(['\u{03DC}', '\u{03DD}'])
      .collect();

    for variant in variants {
      for &ch in &chars {
        let mapped = translate_math_char(ch, Some(variant));
        if ('\u{1D400}'..='\u{1D7FF}').contains(&mapped) {
          assert_eq!(plain_math_char(mapped), ch, "{variant:?} {ch:?}");
        }
      }
    }
  }

  #[test]
  fn plain_math_char_restores_dotless_i_and_j() {
    assert_eq!(plain_math_char('\u{1D6A4}'), '\u{0131}');
    assert_eq!(plain_math_char('\u{1D6A5}'), '\u{0237}');
  }

  #[test]
  fn plain_math_char_keeps_chars_outside_the_block() {
    for ch in ['a', 'α', '+', '\u{211D}', '\u{210E}', '\u{1D800}'] {
      assert_eq!(plain_math_char(ch), ch);
    }
  }
}
