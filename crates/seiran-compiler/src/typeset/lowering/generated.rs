//! CSL 整形の生成物（書誌・引用表示）の lowering
//!
//! 箱組み（見出し・段落）そのものは本文と同じ関数を通し、この module が持つのは
//! 「`GeneratedInline` 列 → `LayoutNode` 列」の変換と、書誌の見出し（style 由来）＋
//! エントリ列の組み立てだけ。

use crate::{
  document::HeadingLevel,
  semantics::{BibliographyEntry, GeneratedInline, HeadingKey},
  style::{HeadingStyle, ReferenceStyle},
  typeset::{
    boxes::{AnchorId, LinkTarget},
    lowering::{
      HeadingRecord, LoweringContext,
      heading::{self, running_title, title_style, toc_entry_style},
      inline,
      layout_node::{InlineNode, LayoutNode, TextStyle},
      paragraph::{assemble_paragraph, body_text_style},
    },
  },
};

/// 本文の見出しのレベル列 `body` から、書誌の見出しのしおり・目次での位置のレベルを決める
///
/// 書誌はどの部・章・付録にも属さないので、本文の最も浅い見出しと同じ深さに置く（節より深くはしない）。部があれば
/// `Part`、章・付録があれば `Chapter`、それ以外は `Section`。しおりの入れ子と目次の字下げ・収録判定がこのレベルに
/// 従い、体裁は従わない（[`bibliography_heading_look`]）。
pub(super) fn bibliography_level(body: impl IntoIterator<Item = HeadingLevel>) -> HeadingLevel {
  let shallowest = body.into_iter().min_by_key(|level| return level.depth()).unwrap_or(HeadingLevel::Section);
  return match shallowest {
    HeadingLevel::Part => HeadingLevel::Part,
    HeadingLevel::Chapter | HeadingLevel::Appendix => HeadingLevel::Chapter,
    HeadingLevel::Section | HeadingLevel::Subsection | HeadingLevel::Paragraph | HeadingLevel::Subparagraph => {
      HeadingLevel::Section
    },
  };
}

/// `[reference]` の題目キーを、書誌の見出しの体裁へ写す
///
/// 書誌の見出しの体裁は見出しレベルの `[heading.<level>]` によらない。書体は既定（`SerifBold`）で固定し、直後では
/// 改ページしない。`format` は [`heading::heading_block`] が読まないので既定のまま。
fn bibliography_heading_look(reference: &ReferenceStyle) -> HeadingStyle {
  return HeadingStyle {
    font_size: reference.title_font_size,
    bottom_margin: reference.title_bottom_margin,
    page_break_before: reference.title_page_break_before,
    alignment: reference.title_alignment,
    ..HeadingStyle::default()
  };
}

/// 書誌（CSL 整形の生成物）をレイアウトノードと見出し記録へ変換する
///
/// `bibliography` が `None`（文書に引用が無い、または CSL が書誌を定義していない）のときは
/// 見出しも出さない。`level` は書誌の見出しのしおり・目次での位置のレベル（[`bibliography_level`]）で、体裁は
/// `[reference]` の題目キーから決まる。`footnote_count` は本文の脚注総数で、書誌の見出しの記録の `footnote_start` になる。
pub(super) fn lower_bibliography(
  ctx: &LoweringContext<'_>,
  bibliography: Option<&[BibliographyEntry]>,
  level: HeadingLevel,
  next_heading_index: usize,
  footnote_count: u32,
) -> (Vec<LayoutNode>, Vec<HeadingRecord>) {
  let Some(entries) = bibliography else {
    return (Vec::new(), Vec::new());
  };

  let key = HeadingKey::new(next_heading_index);
  // 書誌の見出しは無採番なので、`format` を通さず題目だけを組む
  let look = bibliography_heading_look(&ctx.style.reference);
  let title = vec![InlineNode::Text(
    ctx.style.reference.title.clone(),
    title_style(&look),
  )];
  let mut layout = heading::heading_block(&look, title, None, key, None);
  let headings = vec![HeadingRecord {
    node: None,
    index: key.index(),
    level,
    number: String::new(),
    title_plain: ctx.style.reference.title.clone(),
    toc_label: vec![InlineNode::Text(
      ctx.style.reference.title.clone(),
      toc_entry_style(ctx.style),
    )],
    header_title: running_title(&ctx.style.header, |style| {
      return vec![InlineNode::Text(ctx.style.reference.title.clone(), style)];
    }),
    footer_title: running_title(&ctx.style.footer, |style| {
      return vec![InlineNode::Text(ctx.style.reference.title.clone(), style)];
    }),
    footnote_start: footnote_count,
  }];

  for entry in entries {
    layout.push(LayoutNode::Anchor(AnchorId::Citation(entry.key.clone())));
    let content = lower_generated_inlines(ctx, &entry.body, body_text_style(ctx));
    layout.push(LayoutNode::Paragraph(assemble_paragraph(ctx, content, false, None)));
  }

  return (layout, headings);
}

/// 生成物のインライン列（CSL 整形の出力）をインラインノードへ変換する
pub(super) fn lower_generated_inlines(
  ctx: &LoweringContext<'_>,
  inlines: &[GeneratedInline],
  parent_style: TextStyle,
) -> Vec<InlineNode> {
  let mut result = Vec::new();
  for inline in inlines {
    result.extend(lower_generated_inline(ctx, inline, parent_style));
  }
  return result;
}

/// 生成物のインライン 1 個をインラインノードへ変換する
fn lower_generated_inline(
  ctx: &LoweringContext<'_>,
  inline: &GeneratedInline,
  parent_style: TextStyle,
) -> Vec<InlineNode> {
  match inline {
    GeneratedInline::Text(text) => return vec![InlineNode::Text(text.clone(), parent_style)],
    GeneratedInline::Styled { font, children } => {
      return lower_generated_inlines(ctx, children, inline::styled(parent_style, *font));
    },
    GeneratedInline::InternalLink { target, children } => {
      return vec![InlineNode::Link {
        target: LinkTarget::Internal(AnchorId::Citation(target.clone())),
        children: lower_generated_inlines(ctx, children, parent_style),
      }];
    },
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    document::{TextAlignment, Typeface},
    length::Length,
    semantics::CitationId,
    style::{NumberTitleTemplate, RunningTemplate, Style as ReadStyle},
    typeset::lowering::{
      lower_sources_with_headings, running_text_style,
      test_support::{
        analyzed, context, inlines, lower, paragraph_body_text_flags, paragraph_hanging_flags, paragraph_layout,
        paragraph_origins,
      },
    },
  };

  /// `citation::render` が作るのと同じ形の書誌エントリ列（1 件）を作る
  fn bibliography() -> Vec<BibliographyEntry> {
    return vec![BibliographyEntry {
      key: CitationId::new("kwan2014"),
      body: vec![
        GeneratedInline::Text("K. Kwan, ".to_string()),
        GeneratedInline::Styled {
          font: Typeface::SerifItalic,
          children: vec![GeneratedInline::Text("Crazy Rich Asians".to_string())],
        },
      ],
    }];
  }

  #[test]
  fn bibliography_is_appended_after_body_with_continuing_heading_key() {
    let style = ReadStyle::default();
    let analyzed = analyzed("\\section{本文}\n");
    let ctx = context(&style);

    let document = analyzed.with_generated_citations_for_test(Vec::new(), Some(bibliography()));
    let (layout, headings) = lower_sources_with_headings(&ctx, &document).expect("テストが組む長さは値域内");

    assert_eq!(headings.len(), 2, "{headings:?}");
    assert_eq!(headings[1].index, 1, "書誌見出しは本文の続きの index: {headings:?}");
    assert_eq!(headings[1].number, "", "書誌の見出しは無採番");
    assert_eq!(headings[1].title_plain, "References");
    let keys: Vec<usize> = layout
      .iter()
      .filter_map(|n| match n {
        LayoutNode::Anchor(AnchorId::Heading(key)) => return Some(key.index()),
        _ => return None,
      })
      .collect();
    assert_eq!(keys, vec![0, 1], "見出しアンカーは文書順の連番: {layout:?}");
  }

  #[test]
  fn bibliography_paragraph_keeps_generated_styling() {
    let style = ReadStyle::default();

    let (layout, _headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    assert!(
      layout
        .iter()
        .any(|n| matches!(n, LayoutNode::Anchor(AnchorId::Citation(k)) if k.as_str() == "kwan2014")),
      "{layout:?}"
    );
    let italic = inlines(&layout).find_map(|n| match n {
      InlineNode::Text(t, s) if t == "Crazy Rich Asians" => return Some(*s),
      _ => return None,
    });
    assert_eq!(italic.map(|s| return s.typeface), Some(Typeface::SerifItalic), "{layout:?}");
  }

  #[test]
  fn bibliography_entries_follow_hanging_punctuation() {
    let mut style = ReadStyle::default();
    style.text.hanging_punctuation = true;

    let (layout, _headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    // 先頭は書誌見出しの段落（独立行なので false）、続くのが書誌エントリ
    assert_eq!(paragraph_hanging_flags(&layout), vec![false, true], "{layout:?}");
  }

  #[test]
  fn bibliography_entries_are_body_text() {
    let (layout, _headings) =
      lower_bibliography(&context(&ReadStyle::default()), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    // 先頭は書誌見出しの段落、続くのが書誌エントリ
    assert_eq!(paragraph_body_text_flags(&layout), vec![false, true], "{layout:?}");
  }

  #[test]
  fn generated_internal_link_maps_to_citation_anchor() {
    let style = ReadStyle::default();
    let analyzed = analyzed("\\cite{kwan2014}\n");
    let site = analyzed.citation_sites().next().expect("引用箇所が 1 件あるはず");
    let document = analyzed.with_generated_citations_for_test(
      vec![(
        site,
        vec![GeneratedInline::InternalLink {
          target: CitationId::new("kwan2014"),
          children: vec![GeneratedInline::Text("[1]".to_string())],
        }],
      )],
      None,
    );

    let layout = lower(&style, &document);

    let InlineNode::Link { target, children } = &paragraph_layout(&layout[0]).content[0] else {
      panic!("Link が期待されます: {layout:?}");
    };
    assert_eq!(*target, LinkTarget::Internal(AnchorId::Citation(CitationId::new("kwan2014"))));
    assert!(matches!(&children[0], InlineNode::Text(t, _) if t == "[1]"), "{children:?}");
  }

  #[test]
  fn empty_bibliography_still_emits_heading() {
    let style = ReadStyle::default();

    let (layout, headings) = lower_bibliography(&context(&style), Some(&[]), HeadingLevel::Section, 0, 0);

    assert_eq!(headings.len(), 1, "エントリ 0 件でも書誌見出しは出るはず: {headings:?}");
    assert_eq!(headings[0].title_plain, "References");
    assert!(
      !layout.iter().any(|n| matches!(n, LayoutNode::Anchor(AnchorId::Citation(_)))),
      "エントリが無ければ引用アンカーも無いはず: {layout:?}"
    );
  }

  #[test]
  fn absent_bibliography_emits_nothing() {
    let style = ReadStyle::default();

    let (layout, headings) = lower_bibliography(&context(&style), None, HeadingLevel::Section, 0, 0);

    assert!(layout.is_empty(), "書誌が無ければレイアウトノードは出ないはず: {layout:?}");
    assert!(headings.is_empty(), "書誌が無ければ見出し記録も出ないはず: {headings:?}");
  }

  #[test]
  fn bibliography_heading_title_comes_from_style() {
    let mut style = ReadStyle::default();
    style.reference.title = "参考文献".to_string();

    let (_layout, headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    assert_eq!(headings[0].title_plain, "参考文献", "style.reference.title が見出しになるはず");
  }

  #[test]
  fn bibliography_paragraphs_have_no_origin() {
    // 書誌は CSL の生成物で、単一のソース要素に対応しない
    let style = ReadStyle::default();

    let (layout, headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    let origins = paragraph_origins(&layout);
    assert!(!origins.is_empty(), "見出しとエントリの段落があるはず: {layout:?}");
    assert!(origins.iter().all(Option::is_none), "{origins:?}");
    assert_eq!(headings[0].node, None, "書誌の見出しは HIR の見出しを持たない");
  }

  #[test]
  fn bibliography_heading_record_has_toc_label() {
    let mut style = ReadStyle::default();
    style.header.left = RunningTemplate::parse("{section}");

    let (_layout, headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    assert!(
      matches!(headings[0].toc_label.as_slice(), [InlineNode::Text(t, s)] if *t == style.reference.title && *s == toc_entry_style(&style)),
      "{:?}",
      headings[0].toc_label
    );
    assert!(
      matches!(headings[0].header_title.as_slice(), [InlineNode::Text(t, s)] if *t == style.reference.title && *s == running_text_style(&style.header)),
      "{:?}",
      headings[0].header_title
    );
  }

  /// 最初の見出し `VBox` の段落の文字を連結して返す
  fn bibliography_heading_text(layout: &[LayoutNode]) -> String {
    let children = layout
      .iter()
      .find_map(|node| match node {
        LayoutNode::VBox { children, .. } => return Some(children),
        _ => return None,
      })
      .expect("書誌の見出しの VBox があるはず");
    return inlines(children)
      .filter_map(|inline| match inline {
        InlineNode::Text(text, _) => return Some(text.as_str()),
        _ => return None,
      })
      .collect();
  }

  #[test]
  fn bibliography_heading_is_the_title_alone() {
    let mut style = ReadStyle::default();
    style.heading.section.format = NumberTitleTemplate::parse("§{number}. {title}");

    let (layout, _headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    assert_eq!(bibliography_heading_text(&layout), "References", "format の番号まわりの字を出さない");
  }

  /// 書誌の見出しの `VBox` の体裁（下余白・揃え）と題目の字の大きさ
  #[derive(Debug)]
  struct HeadingVBox {
    margin_bottom: Length,
    alignment: Option<TextAlignment>,
    font_size: Length,
  }

  /// 最初の見出し `VBox` の体裁を返す
  fn heading_vbox(layout: &[LayoutNode]) -> HeadingVBox {
    let (children, margin_bottom, alignment) = layout
      .iter()
      .find_map(|node| match node {
        LayoutNode::VBox {
          children,
          margin_bottom,
          alignment,
          ..
        } => return Some((children, *margin_bottom, *alignment)),
        _ => return None,
      })
      .expect("書誌の見出しの VBox があるはず");
    let font_size = inlines(children)
      .find_map(|inline| match inline {
        InlineNode::Text(_, style) => return Some(style.font_size),
        _ => return None,
      })
      .expect("見出しの題目の字があるはず");
    return HeadingVBox {
      margin_bottom,
      alignment,
      font_size,
    };
  }

  #[test]
  fn bibliography_heading_ignores_level_heading_style() {
    // 位置が部でも、部の体裁（前後改ページ・40pt）を受け継がない
    let style = ReadStyle::default();

    let (layout, headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Part, 0, 0);

    assert_eq!(bibliography_heading_text(&layout), "References", "部の format の Part : を出さない");
    assert!(
      !layout.iter().any(|node| matches!(node, LayoutNode::PageBreak)),
      "既定では改ページしない: {layout:?}"
    );
    let vbox = heading_vbox(&layout);
    assert_eq!(vbox.margin_bottom, Length::pt(10.0));
    assert_eq!(vbox.font_size, Length::pt(20.0));
    assert_eq!(headings[0].level, HeadingLevel::Part, "位置は渡したレベルのまま");
  }

  #[test]
  fn bibliography_heading_follows_reference_title_keys() {
    let mut style = ReadStyle::default();
    style.reference.title_font_size = Length::pt(30.0);
    style.reference.title_bottom_margin = Length::pt(40.0);
    style.reference.title_alignment = Some(TextAlignment::Center);
    style.reference.title_page_break_before = true;

    let (layout, _headings) = lower_bibliography(&context(&style), Some(&bibliography()), HeadingLevel::Part, 0, 0);

    assert!(matches!(layout.first(), Some(LayoutNode::PageBreak)), "{layout:?}");
    assert_eq!(
      layout.iter().filter(|node| matches!(node, LayoutNode::PageBreak)).count(),
      1,
      "部の改ページを上乗せしない: {layout:?}"
    );
    let vbox = heading_vbox(&layout);
    assert_eq!(vbox.margin_bottom, Length::pt(40.0));
    assert_eq!(vbox.alignment, Some(TextAlignment::Center));
    assert_eq!(vbox.font_size, Length::pt(30.0));
    // 見出しの直後は後ろ改ページではなく keep-with-next
    let vbox_index = layout
      .iter()
      .position(|node| matches!(node, LayoutNode::VBox { .. }))
      .expect("書誌の見出しの VBox があるはず");
    assert!(matches!(layout.get(vbox_index + 1), Some(LayoutNode::KeepWithNext)), "{layout:?}");
  }

  #[test]
  fn bibliography_heading_alignment_defaults_to_outer() {
    let (layout, _headings) =
      lower_bibliography(&context(&ReadStyle::default()), Some(&bibliography()), HeadingLevel::Section, 0, 0);

    assert_eq!(heading_vbox(&layout).alignment, None, "未指定なら [text].alignment に従う");
  }

  #[test]
  fn bibliography_level_is_the_shallowest_body_depth() {
    let cases: [(&[HeadingLevel], HeadingLevel); 10] = [
      (&[], HeadingLevel::Section),
      (&[HeadingLevel::Section, HeadingLevel::Subsection], HeadingLevel::Section),
      // 節より深くしない
      (&[HeadingLevel::Subsection, HeadingLevel::Paragraph], HeadingLevel::Section),
      (&[HeadingLevel::Chapter, HeadingLevel::Section], HeadingLevel::Chapter),
      (&[HeadingLevel::Appendix, HeadingLevel::Section], HeadingLevel::Chapter),
      (
        &[
          HeadingLevel::Chapter,
          HeadingLevel::Section,
          HeadingLevel::Appendix,
        ],
        HeadingLevel::Chapter,
      ),
      (&[HeadingLevel::Part, HeadingLevel::Section], HeadingLevel::Part),
      (
        &[
          HeadingLevel::Part,
          HeadingLevel::Chapter,
          HeadingLevel::Section,
        ],
        HeadingLevel::Part,
      ),
      // 最初の部より前に章がある文書も、先頭ではなく最も浅い見出しで決まる
      (
        &[
          HeadingLevel::Chapter,
          HeadingLevel::Part,
          HeadingLevel::Chapter,
        ],
        HeadingLevel::Part,
      ),
      (&[HeadingLevel::Part], HeadingLevel::Part),
    ];
    for (body, expected) in cases {
      assert_eq!(bibliography_level(body.iter().copied()), expected, "{body:?}");
    }
  }

  /// `source` の本文の後ろに書誌を置いたときの、書誌の見出しの記録のレベル
  fn bibliography_record_level(source: &str) -> Option<HeadingLevel> {
    let style = ReadStyle::default();
    let document = analyzed(source).with_generated_citations_for_test(Vec::new(), Some(bibliography()));

    let (_layout, headings) =
      lower_sources_with_headings(&context(&style), &document).expect("テストが組む長さは値域内");

    return headings.last().map(|record| return record.level);
  }

  #[test]
  fn bibliography_after_parts_and_chapters_is_part_level() {
    let level = bibliography_record_level("\\part{第一部}\n\n\\chapter{序論}\n\n\\part{第二部}\n\n\\chapter{結論}\n");

    assert_eq!(level, Some(HeadingLevel::Part), "書誌は最後の部の子にならない");
  }

  #[test]
  fn bibliography_after_parts_and_sections_is_part_level() {
    let level = bibliography_record_level("\\part{第一部}\n\n\\section{序論}\n\n\\part{第二部}\n\n\\section{結論}\n");

    assert_eq!(level, Some(HeadingLevel::Part), "章の無い部の文書でも最後の部の子にならない");
  }

  #[test]
  fn bibliography_after_chapters_and_appendix_is_chapter_level() {
    let level = bibliography_record_level("\\chapter{序論}\n\n\\section{背景}\n\n\\appendix{証明}\n");

    assert_eq!(level, Some(HeadingLevel::Chapter));
  }
}
