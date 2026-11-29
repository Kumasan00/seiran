//! 目次（table of contents）の生成 — 見出しの絞り込み・ページラベル解決・style 投影・行組み立て

use tracing::debug;

use crate::{
  document::{HeadingLevel, NodeId},
  length::{Length, LengthOverflow},
  semantics::HeadingKey,
  style::{Style, TocStyle},
  typeset::{
    boxes::{Align, AnchorId, Block, Galley, Line, LineLink, LinkTarget},
    boxing::{LineAccum, Shaper, compose_left_line, inline_atom, row_width},
    error::ElementOverflow,
    font::FontSystem,
    glyph_issues::{Generated, GlyphIssues, GlyphOrigin},
    lowering::{HeadingRecord, InlineNode, TextStyle, toc_entry_style},
    pagination::{
      context::{BodyPageFacts, TypesetContext},
      page_values::BodyPageValues,
    },
  },
};

/// 目次生成に必要なプリミティブ設定。
#[derive(Debug, Clone)]
struct TocSpec {
  /// 目次の見出し文字列（例: `"Contents"`）
  title: String,
  /// 見出し文字列の書体
  title_style: TextStyle,
  /// 見出しとエントリ群の間の縦アキ
  title_bottom_margin: Length,
  /// 見出し文字列の揃え（解決済みの `[heading.section]` の揃え）
  title_align: Align,
  /// エントリ本文・ページ番号・リーダーの書体
  entry_style: TextStyle,
  /// 見出しレベルの深さ 1 段ごとに加える左インデント
  indent_per_level: Length,
  /// エントリ行の揃え。字下げを含む行の自然幅を `column_width` の中で寄せる
  entry_align: Align,
  /// リーダー単位文字列（`None` でリーダー無し）。残り幅いっぱいに反復する
  leader: Option<String>,
  /// ページ番号を表示するか
  show_page_numbers: bool,
  /// 区画の 1 段の幅。ページ番号の右端揃えと行の揃えの基準
  column_width: Length,
  /// 行高係数。各行の行送り = 書体サイズ × この値
  line_height_factor: f32,
  /// 目次ブロック全体の下余白
  bottom_margin: Length,
  /// エントリの題目の和欧文間アキ・約物アキを行うか（`[text].punctuation_spacing`）
  punctuation_spacing: bool,
  /// エントリの題目の数式の伸縮字形の縦の大きさの上限（本文領域の高さ）
  stretch_limit: Length,
}

/// 1 目次エントリ
#[derive(Debug, Clone)]
struct TocEntry {
  /// 行のはみ出し警告が指し、題目の字の問題が帰属する見出し（[`HeadingRecord::node`]）
  origin: Option<NodeId>,
  /// 見出しレベル（インデントの深さに使う）
  level: HeadingLevel,
  /// 表示する「番号 タイトル」のインライン列（[`HeadingRecord::toc_label`]）
  label: Vec<InlineNode>,
  /// 表示するページ番号ラベル
  page_label: String,
  /// 対応見出しの暗黙 destination キー（内部リンクの行き先）
  link_key: HeadingKey,
}

/// 目次の計測済みブロック列を組み立て、`galley` へ積む。
///
/// 目次に載る見出しが 1 つも無ければ何も積まない。
///
/// # Errors
///
/// 行の寸法が長さの値域を超えたら [`ElementOverflow`] を返す。
pub(super) fn build_toc_blocks(
  ctx: &TypesetContext<'_>,
  facts: &BodyPageFacts,
  galley: &mut Galley,
) -> Result<(), ElementOverflow> {
  let spec = build_toc_spec(ctx.style, galley.column_width(), ctx.geometry.body_height());
  let entries = collect_toc_entries(&facts.headings, &facts.page_values, &ctx.style.toc);
  let toc_entry_count = entries.len();
  let blocks = compose_blocks(&spec, entries, ctx.fonts, &ctx.glyph_issues)?;
  if !blocks.is_empty() {
    debug!(toc_entry_count, "generated the table of contents");
  }
  galley.extend(blocks);
  return Ok(());
}

/// 見出しと本文内ページ序数から目次エントリを組み立てる。
///
/// `max_depth` 以上の見出しは除外し、本文の番号スタイルでページラベルを作る。
fn collect_toc_entries(headings: &[HeadingRecord], page_values: &BodyPageValues, toc: &TocStyle) -> Vec<TocEntry> {
  let heading_pages = page_values.heading_pages();
  if headings.len() != heading_pages.len() {
    unreachable!(
      "lowering emits exactly one Heading anchor per heading record and break_pages places every anchor on some body page, so the counts match: headings={} pages={}",
      headings.len(),
      heading_pages.len()
    )
  }
  return headings
    .iter()
    .zip(heading_pages.iter().copied())
    .filter(|(info, _)| return usize::from(info.level.depth()) < toc.max_depth)
    .map(|(info, page_ordinal)| {
      return TocEntry {
        origin: info.node,
        level: info.level,
        label: info.toc_label.clone(),
        page_label: page_values.body_page_label(page_ordinal),
        link_key: HeadingKey::new(info.index),
      };
    })
    .collect();
}

/// スタイルから目次生成用の [`TocSpec`] を組み立てる。
///
/// 目次見出しの書体と揃えは文書の節見出しスタイル（[`crate::document::HeadingLevel::Section`]）に揃える。
/// 揃えが未指定なら見出しと同じく `[text].alignment` を継ぐ。
fn build_toc_spec(style: &Style, column_width: Length, stretch_limit: Length) -> TocSpec {
  let toc = &style.toc;
  let title_heading = &style.heading[HeadingLevel::Section];
  return TocSpec {
    title: toc.title.clone(),
    title_style: TextStyle {
      font_size: title_heading.font_size,
      typeface: title_heading.typeface,
      color: None,
      script_level: None,
      math_operator: None,
    },
    title_bottom_margin: title_heading.bottom_margin,
    title_align: Align::from(title_heading.alignment.unwrap_or(style.text.alignment)),
    entry_style: toc_entry_style(style),
    indent_per_level: toc.indent_per_level,
    entry_align: Align::from(toc.alignment),
    leader: toc.leader.clone(),
    show_page_numbers: toc.show_page_numbers,
    column_width,
    line_height_factor: style.text.line_height_factor,
    bottom_margin: toc.bottom_margin,
    punctuation_spacing: style.text.punctuation_spacing,
    stretch_limit,
  };
}

/// 目次エントリ列を計測済みのブロック列に変換する
///
/// 題目は見出しの字なので見出しの要素に帰属させ（書誌の見出しは目次）、題・リーダー・ページ番号は目次に帰属させる。
fn compose_blocks(
  spec: &TocSpec,
  entries: Vec<TocEntry>,
  fonts: &FontSystem,
  issues: &GlyphIssues,
) -> Result<Vec<Block>, ElementOverflow> {
  if entries.is_empty() {
    return Ok(Vec::new());
  }
  let mut shaper = Shaper::new(fonts, issues, GlyphOrigin::Generated(Generated::Toc));
  let mut blocks: Vec<Block> = Vec::new();

  let generated = |LengthOverflow| return ElementOverflow { origin: None };
  let mut title = compose_left_line(&mut shaper, &spec.title, spec.title_style).map_err(generated)?;
  title
    .shift_x(spec.title_align.offset(spec.column_width, title.width().map_err(generated)?).map_err(generated)?)
    .map_err(generated)?;
  blocks.push(Block::ComposedLine {
    origin: None,
    line: title,
    leading: spec.title_style.font_size.try_scale(f64::from(spec.line_height_factor)).map_err(generated)?,
  });
  if spec.title_bottom_margin.is_positive() {
    blocks.push(Block::fixed_space(spec.title_bottom_margin));
  }

  let entry_leading = spec.entry_style.font_size.try_scale(f64::from(spec.line_height_factor)).map_err(generated)?;
  for entry in entries {
    let origin = entry.origin;
    let title_shaper =
      Shaper::new(fonts, issues, origin.map_or(GlyphOrigin::Generated(Generated::Toc), GlyphOrigin::Element));
    blocks.push(Block::ComposedLine {
      origin,
      line: compose_entry_line(&mut shaper, title_shaper, spec, entry)?,
      leading: entry_leading,
    });
  }

  if spec.bottom_margin.is_positive() {
    blocks.push(Block::fixed_space(spec.bottom_margin));
  }
  return Ok(blocks);
}

/// 1 エントリを「番号＋タイトル …リーダー… ページ番号（右寄せ）」の単一行に組み、`entry_align` で寄せる
///
/// 番号＋タイトルは `title_shaper` で、リーダー・ページ番号は `shaper` で組む。
///
/// # Errors
///
/// 題の計測が溢れたら題の見出しを、リーダー・ページ番号の寸法が長さの値域を超えたらエントリの見出しを
/// [`ElementOverflow`] で返す。
fn compose_entry_line(
  shaper: &mut Shaper<'_>,
  title_shaper: Shaper<'_>,
  spec: &TocSpec,
  entry: TocEntry,
) -> Result<Line, ElementOverflow> {
  let entry_origin = entry.origin;
  let generated = |LengthOverflow| {
    return ElementOverflow {
      origin: entry_origin,
    };
  };
  let indent = spec.indent_per_level.try_scale(f64::from(f32::from(entry.level.depth()))).map_err(generated)?;

  let mut acc = LineAccum::default();
  let left_end = acc
    .place(
      vec![inline_atom(
        title_shaper,
        entry.label,
        spec.punctuation_spacing,
        spec.stretch_limit,
      )?],
      indent,
    )
    .map_err(generated)?;

  let mut right_edge = left_end;
  if spec.show_page_numbers {
    let page_boxes = shaper.shape_text(&entry.page_label, spec.entry_style).map_err(generated)?;
    let page_width = row_width(&page_boxes).map_err(generated)?;
    // ページ番号を右端に揃える（左テキストと重なる場合は left_end まで戻す）
    let page_x = spec.column_width.try_sub(page_width).map_err(generated)?.max(left_end);
    if let Some(unit) = &spec.leader {
      fill_leader(shaper, unit, spec.entry_style, left_end, page_x, &mut acc).map_err(generated)?;
    }
    acc.place(page_boxes, page_x).map_err(generated)?;
    right_edge = spec.column_width;
  }

  let links = vec![LineLink {
    target: LinkTarget::Internal(AnchorId::Heading(entry.link_key)),
    x0: indent,
    x1: right_edge,
  }];
  let mut line = acc.into_line(links);
  line
    .shift_x(spec.entry_align.offset(spec.column_width, line.width().map_err(generated)?).map_err(generated)?)
    .map_err(generated)?;
  return Ok(line);
}

/// `from_x` から `to_x` の間をリーダー単位文字列の反復で充填する（ページ番号側に右寄せ）
fn fill_leader(
  shaper: &mut Shaper<'_>,
  unit: &str,
  style: TextStyle,
  from_x: Length,
  to_x: Length,
  acc: &mut LineAccum,
) -> Result<(), LengthOverflow> {
  let available = to_x.try_sub(from_x)?;
  if !available.is_positive() {
    return Ok(());
  }
  let unit_width = row_width(&shaper.shape_text(unit, style)?)?;
  if !unit_width.is_positive() {
    return Ok(());
  }
  #[expect(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "`available` / `unit_width` はここまでのガードで非負で、切り捨ては収まる本数を出すための意図した丸め"
  )]
  let count = available.ratio(unit_width).floor() as usize;
  if count == 0 {
    return Ok(());
  }
  let leader_boxes = shaper.shape_text(&unit.repeat(count), style)?;
  let leader_width = row_width(&leader_boxes)?;
  acc.place(leader_boxes, to_x.try_sub(leader_width)?)?;
  return Ok(());
}

#[cfg(test)]
mod tests {
  use super::{BodyPageValues, HeadingRecord, InlineNode, build_toc_spec, collect_toc_entries, toc_entry_style};
  use crate::{
    document::{HeadingLevel, TextAlignment, Typeface},
    length::Length,
    semantics::HeadingKey,
    style::{BlockAlignment, PageNumberingStyle, Style, TocStyle},
    typeset::boxes::{Align, AnchorId, Page, PlacedAnchor},
  };

  fn heading_record(index: usize, level: HeadingLevel, number: &str, title_plain: &str) -> HeadingRecord {
    return HeadingRecord {
      node: None,
      index,
      level,
      number: number.to_string(),
      title_plain: title_plain.to_string(),
      toc_label: vec![InlineNode::Text(
        format!("{number} {title_plain}"),
        toc_entry_style(&Style::default()),
      )],
      header_title: Vec::new(),
      footer_title: Vec::new(),
      footnote_start: 0,
    };
  }

  /// 各ページに 1 つずつ見出しアンカーを持つ本文ページ列から [`BodyPageValues`] を作るヘルパ
  fn body_page_values_with_headings(heading_count: usize) -> BodyPageValues {
    let pages: Vec<Page> = (0..heading_count)
      .map(|index| {
        return Page {
          blocks: Vec::new(),
          header: Vec::new(),
          footer: Vec::new(),
          footnotes: Vec::new(),
          anchors: vec![PlacedAnchor {
            id: AnchorId::Heading(HeadingKey::new(index)),
            x: Length::ZERO,
            y: Length::ZERO,
          }],
          opening_headings: Vec::new(),
          links: Vec::new(),
          index_entries: Vec::new(),
          background_color: None,
          content_origin_x: Length::ZERO,
        };
      })
      .collect();
    return BodyPageValues::from_body_pages(&pages, &PageNumberingStyle::default());
  }

  #[test]
  fn build_toc_spec_projects_style_fields() {
    // leader 以外はすべて既定でない値を入れる（style.toml の差し替えだけで反映されること）。
    // 既定でない leader は show_page_numbers = false と両立しないので build_toc_spec_projects_leader が見る
    let mut style = Style::default();
    style.toc.title = "もくじ".to_string();
    style.toc.font_size = Length::pt(11.0);
    style.toc.indent_per_level = Length::pt(7.0);
    style.toc.bottom_margin = Length::pt(3.0);
    style.toc.show_page_numbers = false;
    style.text.line_height_factor = 1.5;
    style.text.punctuation_spacing = false;
    style.heading.section.font_size = Length::pt(17.0);
    style.heading.section.bottom_margin = Length::pt(4.0);
    style.heading.section.typeface = Typeface::SansSerif;

    let spec = build_toc_spec(&style, Length::pt(333.0), Length::pt(100_000.0));

    assert_eq!(spec.title, "もくじ");
    assert_eq!(spec.title_style.font_size, Length::pt(17.0));
    assert_eq!(spec.title_style.typeface, Typeface::SansSerif);
    assert!(spec.title_style.color.is_none());
    assert_eq!(spec.title_bottom_margin, Length::pt(4.0));
    assert_eq!(spec.entry_style.font_size, Length::pt(11.0));
    assert_eq!(spec.entry_style.typeface, Typeface::Serif);
    assert!(spec.entry_style.color.is_none());
    assert_eq!(spec.indent_per_level, Length::pt(7.0));
    assert_eq!(spec.bottom_margin, Length::pt(3.0));
    assert!(!spec.show_page_numbers);
    assert_eq!(spec.column_width, Length::pt(333.0));
    assert!((spec.line_height_factor - 1.5).abs() < f32::EPSILON);
    assert!(!spec.punctuation_spacing);
  }

  #[test]
  fn build_toc_spec_projects_leader() {
    let mut style = Style::default();
    style.toc.leader = Some("…".to_string());

    let spec = build_toc_spec(&style, Length::pt(333.0), Length::pt(100_000.0));

    assert!(spec.show_page_numbers);
    assert_eq!(spec.leader.as_deref(), Some("…"));
  }

  #[test]
  fn collect_toc_entries_keeps_appendix_at_chapter_depth() {
    let headings = vec![
      heading_record(0, HeadingLevel::Chapter, "1", "Ch"),
      heading_record(1, HeadingLevel::Section, "1.1", "Sec"),
      heading_record(2, HeadingLevel::Appendix, "A", "App"),
      heading_record(3, HeadingLevel::Section, "A.1", "AppSec"),
    ];
    let page_values = body_page_values_with_headings(4);
    let toc = TocStyle {
      max_depth: 2,
      ..TocStyle::default()
    };

    let entries = collect_toc_entries(&headings, &page_values, &toc);

    let keys: Vec<HeadingKey> = entries.iter().map(|entry| return entry.link_key).collect();
    assert_eq!(keys, vec![HeadingKey::new(0), HeadingKey::new(2)], "付録は章と同じ深さで残る");
  }

  #[test]
  fn collect_toc_entries_filters_by_max_depth_and_renders_page_label() {
    // Chapter(深さ1)/Section(深さ2)/Subsection(深さ3)。max_depth=3 は深さ<3 を残す
    let headings = vec![
      heading_record(0, HeadingLevel::Chapter, "1", "Ch"),
      heading_record(1, HeadingLevel::Section, "1.1", "Sec"),
      heading_record(2, HeadingLevel::Subsection, "1.1.1", "Sub"),
    ];
    let page_values = body_page_values_with_headings(3);
    let toc = TocStyle {
      max_depth: 3,
      ..TocStyle::default()
    };

    let entries = collect_toc_entries(&headings, &page_values, &toc);

    assert_eq!(entries.len(), 2);
    assert!(
      matches!(entries[0].label.as_slice(), [InlineNode::Text(t, _)] if t == "1 Ch"),
      "{:?}",
      entries[0].label
    );
    assert_eq!(entries[0].page_label, "1");
    assert_eq!(entries[0].link_key, HeadingKey::new(0));
    assert!(
      matches!(entries[1].label.as_slice(), [InlineNode::Text(t, _)] if t == "1.1 Sec"),
      "{:?}",
      entries[1].label
    );
    assert_eq!(entries[1].page_label, "2");
    assert_eq!(entries[1].link_key, HeadingKey::new(1));
  }

  #[test]
  fn build_toc_spec_resolves_title_align_from_section_heading() {
    let spec_with = |text: TextAlignment, section: Option<TextAlignment>| {
      let mut style = Style::default();
      style.text.alignment = text;
      style.heading.section.alignment = section;
      return build_toc_spec(&style, Length::pt(300.0), Length::pt(100_000.0)).title_align;
    };

    assert_eq!(spec_with(TextAlignment::Justify, None), Align::Left, "既定は左（1 行の両端揃えは左寄せ）");
    assert_eq!(spec_with(TextAlignment::Center, None), Align::Center, "section 未指定なら [text] を継ぐ");
    assert_eq!(spec_with(TextAlignment::Center, Some(TextAlignment::Right)), Align::Right, "section の指定が優先");
    assert_eq!(spec_with(TextAlignment::Right, Some(TextAlignment::Justify)), Align::Left);
  }

  #[test]
  fn build_toc_spec_entry_align_follows_toc_not_text() {
    let mut style = Style::default();
    style.text.alignment = TextAlignment::Right;
    assert_eq!(
      build_toc_spec(&style, Length::pt(300.0), Length::pt(100_000.0)).entry_align,
      Align::Left,
      "[text] に連動しない"
    );

    style.toc.alignment = BlockAlignment::Center;
    style.toc.show_page_numbers = false;
    assert_eq!(build_toc_spec(&style, Length::pt(300.0), Length::pt(100_000.0)).entry_align, Align::Center);
  }
}
