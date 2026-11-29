//! テキストラン分割 — シェーピング済みの run を計測済みの箱と break 注入済みの水平リストへ変換する
//!
//! この module が持つのは、run をどこで割り（ICU の分割機会・約物境界・ハイフネーション点）、各分割点に何
//! （欧文スペースの伸縮 glue・和文字間 glue・`Penalty`・`Discretionary`）を積むかと、数式内の文章をその水平リストの
//! 自然幅で（分割点を使わず）閉じた箱に並べる処理だけ。

use std::ops::Range;

use tracing::trace;

use crate::{
  document::Typeface,
  length::{Length, LengthOverflow},
  publication::Glyph,
  typeset::{
    boxes::{GlueKind, HBox, HItem, PlacedHBox},
    boxing::{
      self, Glue, Measurer,
      break_opportunities::{self, BreakKind, BreakOpportunity},
      hlist::{Edge, HList},
      script,
      shaping::ShapedRun,
      yakumono,
    },
    lowering::TextStyle,
  },
};

/// 欧文単語間スペースの伸長能力（自然幅に対する倍率）
const SPACE_STRETCH_RATIO: f32 = 1.0 / 2.0;

/// 欧文単語間スペースの収縮能力（自然幅に対する倍率）
const SPACE_SHRINK_RATIO: f32 = 1.0 / 3.0;

/// 欧文語間スペース由来の伸縮 glue を作る（自然幅はそのスペースグリフの送り幅）
fn space_glue(natural: Length) -> Glue {
  return Glue {
    natural,
    stretch: boxing::fraction_of(natural, SPACE_STRETCH_RATIO),
    shrink: boxing::fraction_of(natural, SPACE_SHRINK_RATIO),
    breakable: true,
    kind: GlueKind::WordSpace,
  };
}

/// 全角空白（U+3000）の glue を作る（自然幅はその run の 1em。伸縮せず、行頭・行末では落ちる）
///
/// 文末の全角アキ（JLReq §3.1.6）は著者が書く全角空白で表すので、区切り約物の後ろに自動のアキは足さない。
/// 追込み・追出しの対象ではない（JLReq §3.8.3 / §3.8.4）ので伸縮能力は 0。
fn ideographic_space_glue(em: Length) -> Glue {
  return Glue {
    natural: em,
    stretch: Length::ZERO,
    shrink: Length::ZERO,
    breakable: true,
    kind: GlueKind::PunctuationAki,
  };
}

impl Measurer<'_> {
  /// テキストをシェーピングし、break 注入済みの水平リストへ変換して `out` に追加する
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  pub(super) fn push_text_items(
    &mut self,
    text: &str,
    style: TextStyle,
    out: &mut HList,
  ) -> Result<(), LengthOverflow> {
    let text = boxing::fold_newlines(text);
    for segment in script::split_text_by_script(style.typeface, &text) {
      let run = self.shaper.shape_segment(
        &segment.text,
        segment.font_type,
        style.font_size,
        style.color,
        style.script_level,
      )?;
      if style.typeface == Typeface::Math {
        // 数式のテキストには分割点を注入しない（分割点は数式エンジンが演算子の直後に置いた MathBreak だけ）
        out.push_math_box(self.shaper.add_italic_corrections(run, style)?.into_hbox()?);
        continue;
      }
      // 語中折り返しの行末に付すハイフン箱は、使うかどうかに関わらずこのセグメントのフォントで先に組む — 枠のどの候補も
      // `-` を持たなければ欠字になり、その検査は行分割の結果に依存しない
      let hyphen = if segment.category != script::ScriptCategory::Japanese && self.hyphenation.is_some() {
        Some(
          self
            .shaper
            .shape_segment("-", segment.font_type, style.font_size, style.color, style.script_level)?
            .into_hbox()?,
        )
      } else {
        None
      };
      self.split_run_into_items(run, segment.category, hyphen.as_ref(), out)?;
    }
    return Ok(());
  }

  /// 数式内の文章を本文と同じ規則（和欧文間アキ・約物アキは `punctuation_spacing` に従う）で水平リストに組む
  ///
  /// 文章の端の約物のアキは箱の外の相手が決めるので、リストの端は解決しないまま返す（[`HList::edges`] が端の性質）。
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  pub(super) fn prose_list(&mut self, text: &str, style: TextStyle) -> Result<HList, LengthOverflow> {
    let mut list = HList::default();
    self.push_text_items(text, style, &mut list)?;
    return Ok(list);
  }

  /// 数式内の文章 1 つを閉じた箱にし、（左端, 右端）の約物アキの性質（数式の中の端）と一緒に返す
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  pub(super) fn prose_atom(&mut self, text: &str, style: TextStyle) -> Result<(HBox, Edge, Edge), LengthOverflow> {
    let list = self.prose_list(text, style)?;
    let (leading, trailing) = list.edges();
    let mut placed = Vec::new();
    let mut dx = Length::ZERO;
    place_prose(list, Length::ZERO, &mut dx, &mut placed)?;
    let mut atom = HBox::atom(placed)?;
    atom.width = dx;
    return Ok((atom, leading.in_math(), trailing.in_math()));
  }

  /// スクリプト区分 `category` の run を分割可能位置で `HItem` 列に分割し、両端の約物アキ・和欧文間アキの性質を添えて
  /// `out` に積む
  fn split_run_into_items(
    &self,
    run: ShapedRun,
    category: script::ScriptCategory,
    hyphen: Option<&HBox>,
    out: &mut HList,
  ) -> Result<(), LengthOverflow> {
    let is_japanese = category == script::ScriptCategory::Japanese;
    // 分割はグリフ順 = 論理順を前提にする（部分 run のグリフ範囲がそのバイト範囲に収まる）
    let text = run.text();
    let (first_char, last_char) = (text.chars().next().unwrap_or(' '), text.chars().next_back().unwrap_or(' '));
    // 約物を詰めない経路の字の端。和欧文間アキはアキ調整のある文書でだけ受ける
    let em = run.font_size();
    let letter = |ch: char| -> Edge {
      return if self.punctuation_spacing {
        Edge::text(ch, category, em)
      } else {
        Edge::letter(ch)
      };
    };
    if !run.is_in_logical_order() {
      out.push(letter(first_char), vec![HItem::Box(run.into_hbox()?)], letter(last_char));
      return Ok(());
    }
    let mut items = Vec::new();
    // 約物境界は禁則で ICU 分割点に現れないため、break 駆動の下の経路では拾えない
    if is_japanese && self.punctuation_spacing {
      let (leading, trailing) = split_japanese_run(&run, &mut items)?;
      out.push(leading, items, trailing);
      return Ok(());
    }

    let hyphenation_lang = if is_japanese { None } else { self.hyphenation };
    let mut breaks = break_opportunities::break_opportunities(run.text(), hyphenation_lang);
    // セグメント末尾のスペースは（次の Text ノードとの境界として）glue に変換する
    if run.text().ends_with(' ') {
      breaks.push(BreakOpportunity {
        byte: run.text().len(),
        kind: BreakKind::Glue,
      });
    }
    if breaks.is_empty() {
      out.push(letter(first_char), vec![HItem::Box(run.into_hbox()?)], letter(last_char));
      return Ok(());
    }

    let mut seg_glyph_start = 0usize;
    let mut seg_byte_start = 0usize;

    for opportunity in breaks {
      let Some(cut) = plan_cut(&run, opportunity, seg_glyph_start, is_japanese, hyphen)? else {
        continue;
      };
      push_sub_run(&run, seg_glyph_start..cut.keep_glyph_end, seg_byte_start..cut.keep_byte_end, &mut items)?;
      items.push(cut.item);
      seg_glyph_start = cut.resume_glyph;
      seg_byte_start = cut.resume_byte;
    }
    push_sub_run(&run, seg_glyph_start..run.glyphs().len(), seg_byte_start..run.text().len(), &mut items)?;
    // この経路は約物の箱を詰めないので、端は字か、空白（この経路の glue は ASCII スペースだけ）
    let edge_of = |item: Option<&HItem>, ch: char| -> Edge {
      if matches!(item, Some(HItem::Glue { .. })) {
        return Edge::Space { ch: ' ' };
      }
      return letter(ch);
    };
    let (leading, trailing) = (edge_of(items.first(), first_char), edge_of(items.last(), last_char));
    out.push(leading, items, trailing);
    return Ok(());
  }
}

/// 数式内の文章の水平リストを、伸縮・分割しない 1 行として水平カーソル `dx`・縦オフセット `dy` に並べる
///
/// glue は自然幅のアキ、分割制御は幅 0 として読む。
///
/// # Errors
///
/// カーソルが長さの値域を超えたら [`LengthOverflow`]。
pub(super) fn place_prose(
  list: HList,
  dy: Length,
  dx: &mut Length,
  out: &mut Vec<PlacedHBox>,
) -> Result<(), LengthOverflow> {
  for item in list.into_items() {
    match item {
      HItem::Box(hbox) | HItem::Comma(hbox) | HItem::OpenBracket { hbox, .. } => {
        let width = hbox.width;
        out.push(PlacedHBox { hbox, dx: *dx, dy });
        *dx = dx.try_add(width)?;
      },
      HItem::Glue { natural, .. } => *dx = dx.try_add(natural)?,
      HItem::Kern(length) => *dx = dx.try_add(length)?,
      HItem::Penalty { .. } | HItem::Discretionary { .. } => {},
      HItem::FlushRight(_)
      | HItem::MathBreak { .. }
      | HItem::ForcedBreak
      | HItem::LinkStart(_)
      | HItem::LinkEnd
      | HItem::Footnote(_)
      | HItem::IndexMark(_) => {
        unreachable!("push_text_items only pushes boxes, glue and break controls")
      },
    }
  }
  return Ok(());
}

/// 和文セグメントを約物アキ調整つきで `HItem` 列に分割し（隣接グリフ対を走査）、（先頭, 末尾）のグリフの端の性質を返す
///
/// 端の性質は箱を詰めたかどうかと同じ実効約物クラスから決める — 詰めていない約物（半角グリフ・複数グリフのクラスタ）の
/// 外へはアキを戻さない。
fn split_japanese_run(run: &ShapedRun, out: &mut Vec<HItem>) -> Result<(Edge, Edge), LengthOverflow> {
  let glyphs = run.glyphs();
  if glyphs.is_empty() {
    return Ok((Edge::Absorb, Edge::Absorb));
  }
  let text = run.text();
  let em = run.font_size();

  // ICU 分割可能位置（バイト集合）。約物アキ glue の breakable 判定にも使う（禁則は ICU が除く）
  let break_bytes: std::collections::HashSet<usize> = break_opportunities::break_opportunities(text, None)
    .into_iter()
    .map(|point| return point.byte)
    .collect();

  // グリフ g の先頭文字を返す（クラスタは先頭文字で代表させる）
  let char_of = |g: usize| -> char { return text[glyphs[g].range.clone()].chars().next().unwrap_or(' ') };
  // グリフ g が全角相当か（半角約物を積むフォントは正規化・アキ対象外にする）
  let advances = (0..glyphs.len()).map(|g| return run.advance_of(g)).collect::<Result<Vec<_>, _>>()?;
  let three_quarter_em = boxing::fraction_of(em, 0.75);
  let is_fullwidth = |g: usize| -> bool { return advances[g] >= three_quarter_em };
  // グリフ g が単独でクラスタを成すか（同じクラスタの複数グリフは同じ範囲を持つ）
  let is_lone = |g: usize| -> bool {
    let range = &glyphs[g].range;
    return (g == 0 || glyphs[g - 1].range != *range)
      && glyphs.get(g + 1).is_none_or(|next| return next.range != *range);
  };
  // グリフ g の実効約物クラス。全角の約物が単独グリフでクラスタを成すときだけ約物として扱う
  // （約物の詰めはグリフ 1 つを差し替えるので、複数グリフのクラスタへ掛けると文字が重複する）
  let eff_class = |g: usize| -> yakumono::YakumonoClass {
    let class = yakumono::classify(char_of(g));
    if class != yakumono::YakumonoClass::Normal && is_lone(g) && is_fullwidth(g) {
      return class;
    }
    return yakumono::YakumonoClass::Normal;
  };
  // グリフ g が単独 ASCII スペースか（欧文語間スペースと同じ扱いにする）
  let is_space = |g: usize| -> bool {
    let range = &glyphs[g].range;
    return is_lone(g) && range.end - range.start == 1 && text.as_bytes()[range.start] == b' ';
  };
  // グリフ g が単独の全角空白か（結合文字・異体字セレクタの付いたものは字のまま）
  let is_ideographic_space = |g: usize| -> bool { return is_lone(g) && &text[glyphs[g].range.clone()] == "\u{3000}" };
  // グリフ g が空白（ASCII スペース・全角空白）か。空白は glue になり、隣の約物アキを打ち消す
  let is_blank = |g: usize| -> bool { return is_space(g) || is_ideographic_space(g) };
  let byte_at = |g: usize| -> usize { return glyphs.get(g).map_or(text.len(), |glyph| return glyph.range.start) };

  let mut normal_start = 0usize;
  for i in 0..glyphs.len() {
    if is_space(i) {
      push_sub_run(run, normal_start..i, byte_at(normal_start)..byte_at(i), out)?;
      out.push(space_glue(advances[i]).into_item());
      normal_start = i + 1;
      continue;
    }
    if is_ideographic_space(i) {
      push_sub_run(run, normal_start..i, byte_at(normal_start)..byte_at(i), out)?;
      // 次の字の前で分割できないとき（全角空白の直後の終わり括弧・句読点など）は分割点にしない。run の末尾は ASCII
      // スペースと同じく分割できる
      let breakable = i + 1 == glyphs.len() || break_bytes.contains(&byte_at(i + 1));
      out.push(
        Glue {
          breakable,
          ..ideographic_space_glue(em)
        }
        .into_item(),
      );
      normal_start = i + 1;
      continue;
    }

    // クラスタの途中（直前のグリフと同じクラスタ）には境界を置かない
    if i > 0 && !is_blank(i - 1) && glyphs[i - 1].range != glyphs[i].range {
      let breakable = break_bytes.contains(&byte_at(i));
      if let Some(glue) = boxing::boundary_glue(eff_class(i - 1), eff_class(i), em, breakable) {
        push_sub_run(run, normal_start..i, byte_at(normal_start)..byte_at(i), out)?;
        trace!(
          left_char = ?char_of(i - 1),
          right_char = ?char_of(i),
          left_class = ?eff_class(i - 1),
          right_class = ?eff_class(i),
          natural_pt = %glue.natural.to_pt(),
          stretch_pt = %glue.stretch.to_pt(),
          shrink_pt = %glue.shrink.to_pt(),
          is_breakable = breakable,
          "inserted spacing at a punctuation boundary"
        );
        out.push(glue.into_item());
        normal_start = i;
      }
    }

    if let Some(normalize) = yakumono::normalize(eff_class(i)) {
      push_sub_run(run, normal_start..i, byte_at(normal_start)..byte_at(i), out)?;
      let hbox = punct_box(run, i, normalize, advances[i])?;
      out.push(match eff_class(i) {
        yakumono::YakumonoClass::Comma | yakumono::YakumonoClass::FullStop => HItem::Comma(hbox),
        // 始め括弧は左の内蔵アキ（墨を左へ寄せた量）を切り詰めたので、行頭で戻せる前アキはその量
        yakumono::YakumonoClass::Open => HItem::OpenBracket {
          hbox,
          lead: boxing::fraction_of(em, normalize.shift_em),
        },
        yakumono::YakumonoClass::Close | yakumono::YakumonoClass::MiddleDot | yakumono::YakumonoClass::Normal => {
          HItem::Box(hbox)
        },
      });
      normal_start = i + 1;
    }
  }
  push_sub_run(run, normal_start..glyphs.len(), byte_at(normal_start)..text.len(), out)?;
  let edge_at = |g: usize| -> Edge {
    if is_blank(g) {
      return Edge::Space { ch: char_of(g) };
    }
    return Edge::glyph(char_of(g), eff_class(g), em);
  };
  return Ok((edge_at(0), edge_at(glyphs.len() - 1)));
}

/// `run` の部分グリフ列を計測済みの箱として `out` に積む（空範囲なら何もしない）
fn push_sub_run(
  run: &ShapedRun,
  glyph_range: Range<usize>,
  byte_range: Range<usize>,
  out: &mut Vec<HItem>,
) -> Result<(), LengthOverflow> {
  if let Some(hbox) = run.sub_box(glyph_range, byte_range)? {
    out.push(HItem::Box(hbox));
  }
  return Ok(());
}

/// 約物 1 グリフ（送り幅 `advance`）を内蔵アキ抜きの実寸 box にして返す
fn punct_box(
  run: &ShapedRun,
  glyph_index: usize,
  normalize: yakumono::Normalize,
  advance: Length,
) -> Result<HBox, LengthOverflow> {
  let width = advance.try_sub(boxing::fraction_of(run.font_size(), normalize.trim_em))?;
  trace!(
    char = &run.text()[run.glyphs()[glyph_index].range.clone()],
    trim_em = %normalize.trim_em,
    shift_em = %normalize.shift_em,
    advance_pt = %advance.to_pt(),
    width_pt = %width.to_pt(),
    "trimmed built-in punctuation spacing"
  );
  return run.replaced_glyph_box(glyph_index, normalize, width);
}

/// 1 つの分割点で run を切る計画
struct Cut {
  /// 直前の部分 run に含める最後のグリフの次の index
  keep_glyph_end: usize,
  /// 直前の部分 run に含める最後のバイトの次の位置
  keep_byte_end: usize,
  /// 切断後に再開するグリフ index
  resume_glyph: usize,
  /// 切断後に再開するバイト位置
  resume_byte: usize,
  /// 切断点に挟むアイテム
  item: HItem,
}

/// 分割点 1 つを切断の計画に翻訳する（切れないときは `None`）
///
/// `glyph_start` は直前の切断で更新したカーソル。クラスタ途中・カーソル以前・スペースが前後と
/// クラスタを成している場合は分割を抑制する。
///
/// # Errors
///
/// スペースの送り幅が長さの値域を超えたら [`LengthOverflow`]。
fn plan_cut(
  run: &ShapedRun,
  point: BreakOpportunity,
  glyph_start: usize,
  is_japanese: bool,
  hyphen: Option<&HBox>,
) -> Result<Option<Cut>, LengthOverflow> {
  let text = run.text();
  return Ok(match point.kind {
    BreakKind::Glue => {
      let glyph_index = if point.byte == text.len() {
        run.glyphs().len()
      } else {
        let Some(glyph_index) = find_glyph_starting_at(run.glyphs(), point.byte) else {
          return Ok(None);
        };
        glyph_index
      };
      if glyph_index <= glyph_start {
        return Ok(None);
      }
      let space = &run.glyphs()[glyph_index - 1];
      // スペース 1 字が単独グリフでクラスタを成すときだけ切る（同じクラスタの複数グリフは同じ範囲を持つ）
      let is_single_space = space.range.start == point.byte - 1
        && space.range.end == point.byte
        && text.as_bytes()[point.byte - 1] == b' '
        && (glyph_index < 2 || run.glyphs()[glyph_index - 2].range != space.range);
      if !is_single_space {
        return Ok(None);
      }
      Some(Cut {
        keep_glyph_end: glyph_index - 1,
        keep_byte_end: point.byte - 1,
        resume_glyph: glyph_index,
        resume_byte: point.byte,
        item: space_glue(run.advance_of(glyph_index - 1)?).into_item(),
      })
    },
    BreakKind::Penalty => {
      let Some(glyph_index) = find_glyph_starting_at(run.glyphs(), point.byte) else {
        return Ok(None);
      };
      if glyph_index <= glyph_start {
        return Ok(None);
      }
      let item = if is_japanese {
        boxing::cjk_stretch_glue(run.font_size()).into_item()
      } else {
        HItem::Penalty { value: 0 }
      };
      Some(Cut {
        keep_glyph_end: glyph_index,
        keep_byte_end: point.byte,
        resume_glyph: glyph_index,
        resume_byte: point.byte,
        item,
      })
    },
    BreakKind::Hyphen => {
      let Some(hyphen) = hyphen else {
        return Ok(None);
      };
      let Some(glyph_index) = find_glyph_starting_at(run.glyphs(), point.byte) else {
        return Ok(None);
      };
      if glyph_index <= glyph_start {
        return Ok(None);
      }
      Some(Cut {
        keep_glyph_end: glyph_index,
        keep_byte_end: point.byte,
        resume_glyph: glyph_index,
        resume_byte: point.byte,
        item: HItem::Discretionary {
          hyphen: hyphen.clone(),
        },
      })
    },
  });
}

/// `byte` 位置から始まるグリフのインデックスを返す（クラスタ境界の判定）
fn find_glyph_starting_at(glyphs: &[Glyph], byte: usize) -> Option<usize> {
  return glyphs.iter().position(|glyph| return glyph.range.start == byte);
}

#[cfg(test)]
mod tests {
  use std::ops::Range;

  use super::{Cut, ShapedRun, ideographic_space_glue, plan_cut, space_glue, split_japanese_run};
  use crate::{
    document::Typeface,
    length::Length,
    project::{FontFace, FontType},
    publication::{FontMetrics, Glyph, GlyphRun},
    typeset::{
      boxes::{GlueKind, HBox, HBoxContent, HItem},
      boxing::{
        Glue, Measurer, Shaper,
        break_opportunities::{BreakKind, BreakOpportunity},
        hlist::{Edge, HList},
        script::ScriptCategory,
      },
      glyph_issues::{Generated, GlyphIssues, GlyphOrigin},
      lowering::TextStyle,
      test_support,
    },
  };

  /// upem 1000・1em = 10pt の仮想フォント
  const METRICS: FontMetrics = FontMetrics {
    upem: 1000.0,
    ascender: 800.0,
    descender: -200.0,
  };

  /// 1 文字 = 1 グリフ・送り幅 500 単位（= 0.5em）の run を組む
  fn ascii_shaped(text: &str) -> ShapedRun {
    return ShapedRun::measure(
      GlyphRun {
        font_size: Length::pt(10.0),
        text: text.to_string(),
        glyphs: text
          .char_indices()
          .map(|(start, ch)| {
            return Glyph {
              gid: 1,
              range: start..start + ch.len_utf8(),
              x_advance: 500,
              y_advance: 0,
              x_offset: 0,
              y_offset: 0,
            };
          })
          .collect(),
        face: FontFace::primary(FontType::Serif),
        color: None,
      },
      vec![0; text.chars().count()],
      vec![METRICS],
    )
    .expect("テストの寸法は値域内");
  }

  /// 幅 0 のダミーハイフン箱
  fn hyphen_box() -> HBox {
    return HBox {
      content: HBoxContent::Atom(Vec::new()),
      width: Length::ZERO,
      height: Length::ZERO,
      depth: Length::ZERO,
    };
  }

  /// [`plan_cut`] を、寸法が値域に収まる前提で呼ぶ
  fn plan_cut_in_range(
    run: &ShapedRun,
    point: BreakOpportunity,
    glyph_start: usize,
    is_japanese: bool,
    hyphen: Option<&HBox>,
  ) -> Option<Cut> {
    return plan_cut(run, point, glyph_start, is_japanese, hyphen).expect("テストの寸法は値域内");
  }

  #[test]
  fn space_glue_is_a_word_space() {
    assert_eq!(space_glue(Length::pt(4.0)).kind, GlueKind::WordSpace);
  }

  #[test]
  fn ideographic_space_glue_is_a_fixed_full_width_break() {
    let glue = ideographic_space_glue(Length::pt(12.0));

    assert_eq!(
      glue,
      Glue {
        natural: Length::pt(12.0),
        stretch: Length::ZERO,
        shrink: Length::ZERO,
        breakable: true,
        kind: GlueKind::PunctuationAki,
      }
    );
  }

  #[test]
  fn glue_cut_drops_the_space_glyph_and_resumes_after_it() {
    let run = ascii_shaped("ab cd");
    let point = BreakOpportunity {
      byte: 3,
      kind: BreakKind::Glue,
    };
    let cut = plan_cut_in_range(&run, point, 0, false, None).expect("単独スペースは glue 切断になるはず");

    assert_eq!((cut.keep_glyph_end, cut.keep_byte_end), (2, 2), "スペースを含まない範囲まで積む");
    assert_eq!((cut.resume_glyph, cut.resume_byte), (3, 3), "スペースの次から再開する");
    let HItem::Glue {
      natural, breakable, ..
    } = cut.item
    else {
      panic!("Glue を期待");
    };
    assert_eq!(natural, Length::pt(5.0), "自然幅はスペースグリフの送り幅（0.5em）");
    assert!(breakable);
  }

  #[test]
  fn penalty_cut_uses_cjk_glue_for_japanese_and_penalty_otherwise() {
    let run = ascii_shaped("abcd");
    let point = BreakOpportunity {
      byte: 2,
      kind: BreakKind::Penalty,
    };

    let latin = plan_cut_in_range(&run, point, 0, false, None).expect("グリフ境界なので切れるはず");
    let japanese = plan_cut_in_range(&run, point, 0, true, None).expect("グリフ境界なので切れるはず");

    assert!(matches!(latin.item, HItem::Penalty { value: 0 }), "欧文は幅 0 の分割点");
    assert!(matches!(japanese.item, HItem::Glue { .. }), "和文は字間 glue が分割機会");
    assert_eq!((latin.keep_glyph_end, latin.resume_glyph), (2, 2), "スペースを抜かないので範囲は連続する");
  }

  #[test]
  fn hyphen_cut_is_skipped_without_a_measured_hyphen_box() {
    let run = ascii_shaped("abcd");
    let point = BreakOpportunity {
      byte: 2,
      kind: BreakKind::Hyphen,
    };

    assert!(plan_cut_in_range(&run, point, 0, false, None).is_none(), "ハイフン箱が無ければ分割しない");
    assert!(
      plan_cut_in_range(&run, point, 0, false, Some(&hyphen_box())).is_some(),
      "あれば Discretionary を作る"
    );
  }

  /// 先頭の 2 バイト（"ab"）を 1 グリフのクラスタが占める run（クラスタ途中のバイト境界を作るため）
  fn clustered_run() -> ShapedRun {
    return ShapedRun::measure(
      GlyphRun {
        font_size: Length::pt(10.0),
        text: "abcd".to_string(),
        glyphs: vec![
          Glyph {
            gid: 1,
            range: 0..2,
            x_advance: 1000,
            y_advance: 0,
            x_offset: 0,
            y_offset: 0,
          },
          Glyph {
            gid: 1,
            range: 2..3,
            x_advance: 500,
            y_advance: 0,
            x_offset: 0,
            y_offset: 0,
          },
          Glyph {
            gid: 1,
            range: 3..4,
            x_advance: 500,
            y_advance: 0,
            x_offset: 0,
            y_offset: 0,
          },
        ],
        face: FontFace::primary(FontType::Serif),
        color: None,
      },
      vec![0; 3],
      vec![METRICS],
    )
    .expect("テストの寸法は値域内");
  }

  #[test]
  fn cut_is_skipped_inside_a_cluster() {
    let run = clustered_run();
    let inside_cluster = BreakOpportunity {
      byte: 1,
      kind: BreakKind::Penalty,
    };

    assert!(plan_cut_in_range(&run, inside_cluster, 0, false, None).is_none(), "クラスタ途中のバイト位置は抑制");
  }

  #[test]
  fn cut_is_skipped_at_or_before_the_cursor() {
    let run = ascii_shaped("abcd");
    let behind_cursor = BreakOpportunity {
      byte: 2,
      kind: BreakKind::Penalty,
    };

    assert!(plan_cut_in_range(&run, behind_cursor, 2, false, None).is_none(), "カーソル以前の位置は抑制");
  }

  #[test]
  fn glue_cut_is_skipped_when_the_space_cluster_has_two_glyphs() {
    // スペース 1 字（2..3）を 2 グリフで描くクラスタ。片方だけ前の箱へ残すと範囲が箱のテキストをはみ出す
    let run = shaped_with_ranges(
      "ab cd",
      &[
        (0..1, 500),
        (1..2, 500),
        (2..3, 250),
        (2..3, 250),
        (3..4, 500),
        (4..5, 500),
      ],
    );
    let point = BreakOpportunity {
      byte: 3,
      kind: BreakKind::Glue,
    };

    assert!(
      plan_cut_in_range(&run, point, 0, false, None).is_none(),
      "複数グリフのスペースクラスタでは分割しない"
    );
  }

  /// グリフごとの（範囲, 送り幅）を指定して run を組む（同じ範囲を並べると複数グリフのクラスタになる）
  fn shaped_with_ranges(text: &str, glyphs: &[(Range<usize>, i32)]) -> ShapedRun {
    return ShapedRun::measure(
      GlyphRun {
        font_size: Length::pt(10.0),
        text: text.to_string(),
        glyphs: glyphs
          .iter()
          .map(|(range, x_advance)| {
            return Glyph {
              gid: 1,
              range: range.clone(),
              x_advance: *x_advance,
              y_advance: 0,
              x_offset: 0,
              y_offset: 0,
            };
          })
          .collect(),
        face: FontFace::primary(FontType::JapaneseSerif),
        color: None,
      },
      vec![0; glyphs.len()],
      vec![METRICS],
    )
    .expect("テストの寸法は値域内");
  }

  /// 分割で積んだ箱のテキストを順に返す（各グリフの範囲が箱のテキストに収まることも検査する）
  fn box_texts(items: &[HItem]) -> Vec<String> {
    return items
      .iter()
      .filter_map(|item| {
        let (HItem::Box(hbox) | HItem::Comma(hbox) | HItem::OpenBracket { hbox, .. }) = item else {
          return None;
        };
        let HBoxContent::Glyphs(run) = &hbox.content else {
          return None;
        };
        for glyph in &run.glyphs {
          assert!(
            glyph.range.start < glyph.range.end && glyph.range.end <= run.text.len(),
            "グリフ範囲 {:?} は箱のテキスト {:?} に収まるはず",
            glyph.range,
            run.text
          );
        }
        return Some(run.text.clone());
      })
      .collect();
  }

  #[test]
  fn japanese_split_keeps_a_multi_glyph_cluster_in_one_box() {
    // 「」+ 異体字セレクタ」が 2 グリフで 1 クラスタを成す（2 グリフ目は送り幅 0）
    let text = "あ」\u{FE00}い";
    let run = shaped_with_ranges(text, &[(0..3, 1000), (3..9, 1000), (3..9, 0), (9..12, 1000)]);
    let mut out = Vec::new();

    split_japanese_run(&run, &mut out).expect("テストの寸法は値域内");

    let texts = box_texts(&out);
    assert_eq!(texts.concat(), text, "クラスタの文字は欠けも重複もせず箱へ配られるはず: {texts:?}");
    assert!(
      texts.iter().any(|box_text| return box_text.contains("」\u{FE00}")),
      "クラスタは 1 つの箱に収まるはず: {texts:?}"
    );
  }

  #[test]
  fn japanese_commas_become_comma_items() {
    // 、。，． は Comma、」・ は Box（いずれも全角 1 グリフ）
    for (text, expect_comma) in [
      ("あ、", true),
      ("あ。", true),
      ("あ，", true),
      ("あ．", true),
      ("あ」", false),
      ("あ・", false),
    ] {
      let run = shaped_with_ranges(text, &[(0..3, 1000), (3..text.len(), 1000)]);
      let mut out = Vec::new();

      split_japanese_run(&run, &mut out).expect("テストの寸法は値域内");

      let last_box = out
        .iter()
        .rev()
        .find(|item| return !matches!(item, HItem::Glue { .. }))
        .expect("句読点の箱があるはず");
      assert_eq!(matches!(last_box, HItem::Comma(_)), expect_comma, "{text}: {out:?}");
    }
  }

  #[test]
  fn open_bracket_is_pushed_with_its_half_em_lead() {
    let run = shaped_with_ranges("（あ", &[(0..3, 1000), (3..6, 1000)]);
    let mut out = Vec::new();

    split_japanese_run(&run, &mut out).expect("テストの寸法は値域内");

    let HItem::OpenBracket { lead, .. } = &out[0] else {
      panic!("先頭は始め括弧の箱のはず: {out:?}");
    };
    assert_eq!(*lead, Length::pt(5.0), "10pt の二分");
  }

  #[test]
  fn comma_cluster_with_a_combining_mark_stays_a_plain_box() {
    // 句読点 + 結合文字が 2 グリフ 1 クラスタなら約物として詰めない（Comma にしない）
    let run = shaped_with_ranges("あ、\u{0301}", &[(0..3, 1000), (3..8, 1000), (3..8, 0)]);
    let mut out = Vec::new();

    split_japanese_run(&run, &mut out).expect("テストの寸法は値域内");

    assert!(out.iter().all(|item| return !matches!(item, HItem::Comma(_))), "{out:?}");
  }

  #[test]
  fn japanese_split_reports_punctuation_edges_only_for_fullwidth_lone_glyphs() {
    let em = Length::pt(10.0);
    let fullwidth = shaped_with_ranges("（あ）", &[(0..3, 1000), (3..6, 1000), (6..9, 1000)]);
    let halfwidth = shaped_with_ranges("（あ）", &[(0..3, 500), (3..6, 1000), (6..9, 500)]);
    let letters = shaped_with_ranges("あい", &[(0..3, 1000), (3..6, 1000)]);

    let edges = |run: &ShapedRun| return split_japanese_run(run, &mut Vec::new()).expect("テストの寸法は値域内");

    assert_eq!(
      edges(&fullwidth),
      (
        Edge::Punct {
          ch: '（',
          em,
          math: false
        },
        Edge::Punct {
          ch: '）',
          em,
          math: false
        }
      ),
      "詰めた全角の約物は約物の端"
    );
    let ja = |ch: char| return Edge::text(ch, ScriptCategory::Japanese, em);
    assert_eq!(edges(&halfwidth), (ja('（'), ja('）')), "詰めない半角の約物は和文の字の端");
    assert_eq!(edges(&letters), (ja('あ'), ja('い')));
  }

  #[test]
  fn font_switch_is_not_a_break_opportunity() {
    let fonts = test_support::vendor_font_system(|font_type| {
      return (font_type == FontType::Serif).then(|| {
        return vec![
          test_support::vendor_font_config("STIXTwoText[wght].ttf"),
          test_support::vendor_font_config("NotoSans[wdth,wght].ttf"),
        ];
      });
    });
    let issues = GlyphIssues::default();
    let shaper = Shaper::new(&fonts, &issues, GlyphOrigin::Generated(Generated::Bibliography));
    let mut measurer =
      Measurer::new(shaper, Length::pt(10.0), 1.2, None, false, Length::pt(100_000.0), Length::pt(100_000.0));
    let style = TextStyle {
      font_size: Length::pt(10.0),
      typeface: Typeface::Serif,
      color: None,
      script_level: None,
      math_operator: None,
    };
    let mut list = HList::default();

    measurer.push_text_items("a\u{0460}b cd", style, &mut list).expect("テストの寸法は値域内");

    // Ѡ だけが 2 つ目の候補で組まれるが、語「aѠb」の途中に分割点は入らない
    let items = list.into_items();
    assert!(
      matches!(
        items.as_slice(),
        [HItem::Box(word), HItem::Glue { .. }, HItem::Box(_)] if matches!(word.content, HBoxContent::Atom(_))
      ),
      "{items:?}"
    );
  }
}
