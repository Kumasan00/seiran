//! 見出し（`document::HirNodeKind::Heading` と、CSL 整形が合成する書誌見出し）の lowering

use itertools::Itertools;

use crate::{
  document::{HeadingLevel, HirHeading, HirInline, HirInlineKind, NodeId, Typeface},
  length::Length,
  semantics::{GeneratedInline, HeadingKey, LabelId, generated_inlines_to_plain_text},
  style::{OpenBracketAki, RunningContentStyle, Style as ReadStyle},
  typeset::{
    boxes::AnchorId,
    error::ElementOverflow,
    lowering::{
      HeadingRecord, LoweringContext, LoweringState, code, counter, inline,
      layout_node::{InlineNode, LayoutNode, ParagraphLayout, TextStyle, merge_adjacent_text},
      math::{Linear, lower_inline_math, unicode_math_text},
      quantity,
    },
  },
};

/// 見出しのタイトル・番号に使う基底テキストスタイルを返す
pub(super) fn title_style(ctx: &LoweringContext<'_>, level: HeadingLevel) -> TextStyle {
  let heading_style = &ctx.style.heading[level];
  return TextStyle {
    font_size: heading_style.font_size,
    typeface: heading_style.typeface,
    color: None,
    script_level: None,
    math_operator: None,
  };
}

/// 目次の行の題目の外側のスタイル（`[toc].font_size` の Serif・色なし）を返す
pub(in crate::typeset) fn toc_entry_style(style: &ReadStyle) -> TextStyle {
  return TextStyle {
    font_size: style.toc.font_size,
    typeface: Typeface::Serif,
    color: None,
    script_level: None,
    math_operator: None,
  };
}

/// 柱（ヘッダー・フッター）の文字の外側のスタイル（その欄の書体・サイズ・色なし）を返す
pub(in crate::typeset) fn running_text_style(style: &RunningContentStyle) -> TextStyle {
  return TextStyle {
    font_size: style.font_size,
    typeface: style.typeface,
    color: None,
    script_level: None,
    math_operator: None,
  };
}

/// 柱の欄 `running` に組む題目の写しを返す（その欄のどのスロットも `{chapter}` / `{section}` を使わなければ空）
///
/// `title` は欄の外側のスタイル（[`running_text_style`]）を受け取って写しを作るクロージャで、使う欄でだけ呼ぶ。
pub(super) fn running_title(
  running: &RunningContentStyle,
  title: impl FnOnce(TextStyle) -> Vec<InlineNode>,
) -> Vec<InlineNode> {
  if !running.uses_titles() {
    return Vec::new();
  }
  return title(running_text_style(running));
}

/// 見出しの題目を、紙面に組む生成物（目次の行・柱）の写しのインライン列へ lower する
///
/// 本文と同じノード・書体規則で、外側のスタイルを `parent_style` にして組む。`\ref` / `\refs` / `\refrange` / `\cite` / `\href` / `\hyperref` / `\url` は表示だけを組んで
/// リンクとリンク色を付けず、脚注・索引は写さず、改行は語間空白 1 個にする。`state` は共有参照なので、写しは脚注の採番を
/// 進めない。
fn title_copy(
  ctx: &LoweringContext<'_>,
  inlines: &[HirInline],
  parent_style: TextStyle,
  state: &LoweringState<'_>,
) -> Vec<InlineNode> {
  let mut out = Vec::new();
  for inline in inlines {
    match &inline.kind {
      HirInlineKind::Text(text) => out.push(InlineNode::Text(text.clone(), parent_style)),
      HirInlineKind::Symbol(ch) => out.push(InlineNode::Text(ch.to_string(), parent_style)),
      HirInlineKind::Styled { font, children } => {
        out.extend(title_copy(ctx, children, inline::styled(parent_style, *font), state));
      },
      HirInlineKind::Colored { color, children } => {
        out.extend(title_copy(ctx, children, inline::colored(parent_style, *color), state));
      },
      HirInlineKind::Link { children, .. } => out.extend(title_copy(ctx, children, parent_style, state)),
      HirInlineKind::Code(text) => out.extend(code::lower_inline_code(text, parent_style)),
      HirInlineKind::Math(math_nodes) => {
        out.extend(lower_inline_math(math_nodes, parent_style.font_size, parent_style.color, ctx.style));
      },
      HirInlineKind::Number(numeral) => {
        out.push(inline::quantity_node(ctx, quantity::number_pieces(numeral, &ctx.style.quantity), parent_style));
      },
      HirInlineKind::Unit(factors) => {
        out.push(inline::quantity_node(ctx, quantity::unit_pieces(factors, &ctx.style.quantity), parent_style));
      },
      HirInlineKind::Quantity { numeral, unit } => {
        let pieces = quantity::quantity_pieces(numeral, unit, &ctx.style.quantity);
        out.push(inline::quantity_node(ctx, pieces, parent_style));
      },
      HirInlineKind::Ref { .. } => {
        out.push(InlineNode::Text(state.ref_display(ctx.style, state.ref_target(inline.id)), parent_style));
      },
      HirInlineKind::RefList { .. } | HirInlineKind::RefRange { .. } => {
        out.push(InlineNode::Text(ref_group_text(ctx.style, state, inline.id), parent_style));
      },
      HirInlineKind::Cite { .. } => out.extend(generated_title_copy(state.citation_display(inline.id), parent_style)),
      HirInlineKind::LineBreak => out.push(InlineNode::Text(" ".to_string(), parent_style)),
      HirInlineKind::Footnote { .. } | HirInlineKind::Index { .. } | HirInlineKind::NoIndent => {},
    }
  }
  return merge_adjacent_text(out);
}

/// 引用の表示（CSL 整形の生成物）を、紙面に組む生成物の写しへ lower する（内部リンクは子だけを組む）
fn generated_title_copy(inlines: &[GeneratedInline], parent_style: TextStyle) -> Vec<InlineNode> {
  let mut out = Vec::new();
  for inline in inlines {
    match inline {
      GeneratedInline::Text(text) => out.push(InlineNode::Text(text.clone(), parent_style)),
      GeneratedInline::Styled { font, children } => {
        out.extend(generated_title_copy(children, inline::styled(parent_style, *font)));
      },
      GeneratedInline::InternalLink { children, .. } => out.extend(generated_title_copy(children, parent_style)),
    }
  }
  return out;
}

/// 目次の行に組む「番号 題目」を作る（結び方は [`crate::typeset::lowering::HeadingRecord::label`] と同じ）
fn toc_label(number: &str, title: Vec<InlineNode>, style: TextStyle) -> Vec<InlineNode> {
  if number.is_empty() {
    return title;
  }
  if title.is_empty() {
    return vec![InlineNode::Text(number.to_string(), style)];
  }
  let mut label = vec![InlineNode::Text(format!("{number} "), style)];
  label.extend(title);
  return merge_adjacent_text(label);
}

/// HIR のインライン列をしおりの平文へ畳む（見出しタイトルのしおり用）
///
/// インライン数式は `UnicodeMath` の線形表記、改行は空白 1 個（しおりは 1 行）にする。数式と外の字の継ぎ目は数式内と
/// 同じ規則で空白を入れ（[`Linear::append`]）、最後に空白の連続を 1 個にして先頭と末尾の空白を落とす。両方にある種類
/// （文字列・装飾・リンク）は `GeneratedInline` 側の畳み込み（`semantics` の `generated_inlines_to_plain_text`）と同じ
/// 規則を保つ。
fn bookmark_text(inlines: &[HirInline], style: &ReadStyle, state: &LoweringState<'_>) -> String {
  let mut out = Linear::default();
  push_plain_inlines(&mut out, inlines, style, state);
  return collapse_spaces(&out.into_text());
}

/// インライン列の平文を `out` の後ろに続ける（装飾・リンクの中も同じ `out` に積み、継ぎ目の判定を境で切らない）
fn push_plain_inlines(out: &mut Linear, inlines: &[HirInline], style: &ReadStyle, state: &LoweringState<'_>) {
  for inline in inlines {
    let text = match &inline.kind {
      HirInlineKind::Styled { children, .. }
      | HirInlineKind::Colored { children, .. }
      | HirInlineKind::Link { children, .. } => {
        push_plain_inlines(out, children, style, state);
        continue;
      },
      HirInlineKind::Math(nodes) => {
        out.append(unicode_math_text(nodes, &style.quantity));
        continue;
      },
      HirInlineKind::Text(text) | HirInlineKind::Code(text) => text.clone(),
      HirInlineKind::Cite { .. } => generated_inlines_to_plain_text(state.citation_display(inline.id)),
      HirInlineKind::Symbol(ch) => ch.to_string(),
      HirInlineKind::LineBreak => " ".to_owned(),
      HirInlineKind::Number(numeral) => quantity::plain_text(&quantity::number_pieces(numeral, &style.quantity)),
      HirInlineKind::Unit(factors) => quantity::plain_text(&quantity::unit_pieces(factors, &style.quantity)),
      HirInlineKind::Quantity { numeral, unit } => {
        quantity::plain_text(&quantity::quantity_pieces(numeral, unit, &style.quantity))
      },
      HirInlineKind::NoIndent | HirInlineKind::Footnote { .. } | HirInlineKind::Index { .. } => continue,
      HirInlineKind::Ref { .. } => state.ref_display(style, state.ref_target(inline.id)),
      HirInlineKind::RefList { .. } | HirInlineKind::RefRange { .. } => ref_group_text(style, state, inline.id),
    };
    out.append(Linear::closed(text));
  }
}

/// 空白（U+0020）の連続を 1 個にし、先頭と末尾の空白を落とす。数値・単位のアキ（U+202F 等）は字として残す
fn collapse_spaces(text: &str) -> String { return text.split(' ').filter(|piece| return !piece.is_empty()).join(" "); }

/// `\refs` / `\refrange` の箇所 `site` の表示を、断片を繋いだ平文にする
fn ref_group_text(style: &ReadStyle, state: &LoweringState<'_>, site: NodeId) -> String {
  return state.ref_group_pieces(style, site).into_iter().map(|(text, _)| return text).collect();
}

/// HIR の見出しノードをレイアウトノードに変換する
///
/// 見出しキーは `semantics::analyze` が文書順に振ったもの。lowering は振り直さず読むだけなので、
/// 再帰（quote / theorem / list item 本体）を挟んでも `analyzed.headings()` の添字と必ず揃う。
///
/// # Errors
///
/// タイトルの脚注マーカーの大きさが長さの値域を超えたら、見出し内のその要素を起点とする [`ElementOverflow`]。
pub(super) fn lower_hir_heading(
  ctx: &LoweringContext<'_>,
  id: NodeId,
  heading: &HirHeading,
  state: &mut LoweringState<'_>,
) -> Result<Vec<LayoutNode>, ElementOverflow> {
  let key = state.heading_key(id);
  let label = state.declared_label(id).cloned();
  let footnote_start = state.footnote_count();
  let number = state
    .counter_value(id)
    .map_or_else(String::new, |value| return counter::format_counter_value(ctx.style, value));
  let plain = bookmark_text(&heading.title, ctx.style, &*state);
  let entry_style = toc_entry_style(ctx.style);
  let toc = toc_label(&number, title_copy(ctx, &heading.title, entry_style, &*state), entry_style);
  let header_title = running_title(&ctx.style.header, |style| return title_copy(ctx, &heading.title, style, &*state));
  let footer_title = running_title(&ctx.style.footer, |style| return title_copy(ctx, &heading.title, style, &*state));
  let style = title_style(ctx, heading.level);
  let layout = lower_heading(
    ctx,
    heading.level,
    &number,
    || return inline::lower_inlines(ctx, &heading.title, style, state),
    label,
    key,
    Some(id),
  )?;
  state.record_heading(
    id,
    HeadingRecord {
      node: Some(id),
      index: key.index(),
      level: heading.level,
      number,
      title_plain: plain,
      toc_label: toc,
      header_title,
      footer_title,
      footnote_start,
    },
  );
  return Ok(layout);
}

/// 見出しをレイアウトノードに変換する
///
/// レベルの `format` に番号と題目を展開して [`heading_block`] へ渡す。`title` は呼ぶとタイトルを lower して返す
/// クロージャで、`format` の `{title}` の出現回数だけ呼ばれる。
///
/// # Errors
///
/// `title` が失敗したら、その失敗を返す。
pub(super) fn lower_heading<E>(
  ctx: &LoweringContext<'_>,
  level: HeadingLevel,
  number: &str,
  title: impl FnMut() -> Result<Vec<InlineNode>, E>,
  label: Option<LabelId>,
  key: HeadingKey,
  origin: Option<NodeId>,
) -> Result<Vec<LayoutNode>, E> {
  let style = title_style(ctx, level);
  let content = ctx.style.heading[level].format.expand(number, title, |literal| {
    return InlineNode::Text(literal.to_string(), style);
  })?;
  return Ok(heading_block(ctx, level, content, label, key, origin));
}

/// 見出しの段落の中身 `content` を、レベル `level` の体裁（改ページ・下余白・揃え）の見出しのブロック列にする
///
/// `content` は `format` を通さずにそのまま見出しの段落になる。
pub(super) fn heading_block(
  ctx: &LoweringContext<'_>,
  level: HeadingLevel,
  content: Vec<InlineNode>,
  label: Option<LabelId>,
  key: HeadingKey,
  origin: Option<NodeId>,
) -> Vec<LayoutNode> {
  let heading_style = &ctx.style.heading[level];
  let children = vec![LayoutNode::Paragraph(ParagraphLayout {
    origin,
    content: merge_adjacent_text(content),
    spacing_after: Length::ZERO,
    body_text: false,
    hanging_punctuation: false,
    open_bracket_paragraph_start: OpenBracketAki::None,
    open_bracket_line_start: OpenBracketAki::None,
  })];

  let mut result = Vec::new();

  if heading_style.page_break_before {
    result.push(LayoutNode::PageBreak);
  }

  // しおり・目次リンク・`\ref` の到達先アンカー。改ページ後に置くことで正しいページに解決される。
  // ラベルのアンカーは直後に続けて置き、次の実ブロックの同じ座標で解決される。
  result.push(LayoutNode::Anchor(AnchorId::Heading(key)));
  if let Some(label) = label {
    result.push(LayoutNode::Anchor(AnchorId::Label(label)));
  }

  result.push(LayoutNode::VBox {
    children,
    margin_bottom: heading_style.bottom_margin,
    indent: Length::pt(0.0),
    right_indent: Length::pt(0.0),
    alignment: heading_style.alignment,
  });

  // 見出し直後の改ページ制御。強制改ページ（page_break_after）と keep-with-next は排他:
  // page_break_after の見出し（Part 等）は意図的にページを終えるため keep-with-next を課さない。
  // それ以外の見出しは直後のブロックとの分割を禁止し、見出しがページ末尾に孤立するのを防ぐ。
  if heading_style.page_break_after {
    result.push(LayoutNode::PageBreak);
  } else {
    result.push(LayoutNode::KeepWithNext);
  }

  return result;
}

#[cfg(test)]
mod tests {
  use std::convert::Infallible;

  use super::*;
  use crate::{
    color::Color,
    document::TextAlignment,
    semantics::CitationId,
    style::{NegativeExponent, NumberTitleTemplate, RunningTemplate, Style as ReadStyle, UnitProduct},
    typeset::{
      boxes::{AnchorId, LinkTarget},
      lowering::{
        HeadingRecord, lower_sources_with_headings,
        test_support::{analyzed, context, inline_text, inlines, lower, paragraph_layout},
      },
    },
  };

  /// 失敗しないタイトルで見出しを lower するテストヘルパ
  fn lower_heading_in_range(
    ctx: &LoweringContext<'_>,
    level: HeadingLevel,
    number: &str,
    mut title: impl FnMut() -> Vec<InlineNode>,
    label: Option<LabelId>,
    key: HeadingKey,
    origin: Option<NodeId>,
  ) -> Vec<LayoutNode> {
    let Ok(nodes) = lower_heading(ctx, level, number, || return Ok::<_, Infallible>(title()), label, key, origin);
    return nodes;
  }

  /// 基底スタイルのプレーンなタイトルノード 1 個を作る
  fn plain_title(ctx: &LoweringContext<'_>, level: HeadingLevel, text: &str) -> Vec<InlineNode> {
    return vec![InlineNode::Text(text.to_string(), title_style(ctx, level))];
  }

  /// `nodes` から見出し `VBox` の段落内容を取り出す
  fn heading_children(nodes: &[LayoutNode]) -> &[InlineNode] {
    return nodes
      .iter()
      .find_map(|n| match n {
        LayoutNode::VBox { children, .. } => return Some(paragraph_layout(&children[0]).content.as_slice()),
        _ => return None,
      })
      .expect("VBox が出力されるはず");
  }

  #[test]
  fn heading_plain_text_formats_units() {
    let style = ReadStyle::default();
    let document = analyzed("\\section{速さ \\unit{m.s^{-1}}}");

    let (_, headings) = lower_sources_with_headings(&context(&style), &document).expect("テストが組む長さは値域内");

    assert_eq!(headings[0].title_plain, "速さ m\u{202F}s\u{207B}\u{00B9}");
  }

  #[test]
  fn heading_plain_text_formats_quantities() {
    let style = ReadStyle::default();
    let document = analyzed("\\section{距離 \\qty{30}{\\degree} と \\qty{5}{km}}");

    let (_, headings) = lower_sources_with_headings(&context(&style), &document).expect("テストが組む長さは値域内");

    assert_eq!(headings[0].title_plain, "距離 30\u{00B0} と 5\u{202F}km");
  }

  #[test]
  fn heading_plain_text_formats_numbers_by_style() {
    let style = ReadStyle::default();
    let document = analyzed("\\section{長さ \\num{-12345e3}}");

    let (_, headings) = lower_sources_with_headings(&context(&style), &document).expect("テストが組む長さは値域内");

    assert_eq!(headings[0].title_plain, "長さ \u{2212}12\u{202F}345\u{205F}\u{00D7}\u{205F}10\u{00B3}");
  }

  #[test]
  fn formula_with_resolved_content_separates_heading_text() {
    // 解決後の中身がある数式は、組み立てると何も残らなくても（`{}`）1 つのノードで、前後のテキストを畳まない
    let nodes = lower(&ReadStyle::default(), &analyzed("\\section{AV${}$AV}\n"));

    let children = heading_children(&nodes);
    assert!(
      matches!(children, [InlineNode::Text(a, _), InlineNode::Math(_), InlineNode::Text(b, _)] if a.ends_with("AV") && b == "AV"),
      "{children:?}"
    );
  }

  #[test]
  fn lower_heading_uses_style_template() {
    let mut style = ReadStyle::default();
    style.heading.section.format = NumberTitleTemplate::parse("[{number}] {title}");
    let ctx = context(&style);
    let title = plain_title(&ctx, HeadingLevel::Section, "Custom Title");

    let nodes = lower_heading_in_range(
      &ctx,
      HeadingLevel::Section,
      "4.7",
      || return title.clone(),
      None,
      HeadingKey::new(0),
      None,
    );

    let children = heading_children(&nodes);
    let text = match &children[0] {
      InlineNode::Text(text, _) => text.clone(),
      other => panic!("Text ノードが期待されます: {other:?}"),
    };
    assert_eq!(text, "[4.7] Custom Title");
  }

  #[test]
  fn lower_heading_preserves_styled_title() {
    let style = ReadStyle::default();

    let nodes = lower(&style, &analyzed("\\section{Intro \\italic{Italic}}\n"));

    let children = heading_children(&nodes);
    let heading_size = style.heading[HeadingLevel::Section].font_size;
    let italic = children
      .iter()
      .find_map(|n| match n {
        InlineNode::Text(t, s) if t == "Italic" => return Some(*s),
        _ => return None,
      })
      .expect("イタリック部分の Text があるはず");
    assert_eq!(italic.typeface, Typeface::SerifItalic);
    assert_eq!(italic.font_size, heading_size, "フォントサイズは見出しスタイルを継承する");
  }

  #[test]
  fn lower_heading_emits_anchor_with_label() {
    let style = ReadStyle::default();
    let ctx = context(&style);
    let title = plain_title(&ctx, HeadingLevel::Section, "Intro");

    let nodes = lower_heading_in_range(
      &ctx,
      HeadingLevel::Section,
      "1",
      || return title.clone(),
      Some(LabelId::new("sec:intro")),
      HeadingKey::new(3),
      None,
    );

    let anchors: Vec<(usize, &AnchorId)> = nodes
      .iter()
      .enumerate()
      .filter_map(|(i, n)| match n {
        LayoutNode::Anchor(id) => return Some((i, id)),
        _ => return None,
      })
      .collect();
    let ids: Vec<&AnchorId> = anchors.iter().map(|(_, id)| return *id).collect();
    assert_eq!(
      ids,
      vec![
        &AnchorId::Heading(HeadingKey::new(3)),
        &AnchorId::Label(LabelId::new("sec:intro"))
      ]
    );
    let vbox_idx = nodes.iter().position(|n| matches!(n, LayoutNode::VBox { .. })).unwrap();
    assert!(anchors.iter().all(|(i, _)| return *i < vbox_idx), "アンカーは VBox より前: {nodes:?}");
  }

  #[test]
  fn lower_heading_emits_keep_with_next_after_vbox() {
    let style = ReadStyle::default();
    let ctx = context(&style);
    let title = plain_title(&ctx, HeadingLevel::Section, "Intro");

    let nodes =
      lower_heading_in_range(&ctx, HeadingLevel::Section, "1", || return title.clone(), None, HeadingKey::new(0), None);

    let vbox_idx = nodes.iter().position(|n| matches!(n, LayoutNode::VBox { .. })).unwrap();
    let keep_idx = nodes.iter().position(|n| matches!(n, LayoutNode::KeepWithNext)).expect("KeepWithNext が出るはず");
    assert!(keep_idx > vbox_idx, "KeepWithNext は VBox の後に出る: {nodes:?}");
    assert!(!nodes.iter().any(|n| matches!(n, LayoutNode::PageBreak)), "改ページは出ない: {nodes:?}");
  }

  #[test]
  fn lower_heading_with_page_break_after_omits_keep_with_next() {
    let mut style = ReadStyle::default();
    style.heading.section.page_break_after = true;
    let ctx = context(&style);
    let title = plain_title(&ctx, HeadingLevel::Section, "Intro");

    let nodes =
      lower_heading_in_range(&ctx, HeadingLevel::Section, "1", || return title.clone(), None, HeadingKey::new(0), None);

    assert!(nodes.iter().any(|n| matches!(n, LayoutNode::PageBreak)), "強制改ページが出るはず: {nodes:?}");
    assert!(!nodes.iter().any(|n| matches!(n, LayoutNode::KeepWithNext)), "KeepWithNext は出ない: {nodes:?}");
  }

  /// インライン列から脚注の (表示番号, 通し index) を文書順に集める
  fn footnotes<'a>(nodes: impl IntoIterator<Item = &'a InlineNode>) -> Vec<(u32, u32)> {
    return nodes
      .into_iter()
      .filter_map(|n| match n {
        InlineNode::Footnote { number, index, .. } => return Some((*number, *index)),
        _ => return None,
      })
      .collect();
  }

  #[test]
  fn heading_format_without_title_placeholder_does_not_consume_footnote_number() {
    let mut style = ReadStyle::default();
    style.heading.section.format = NumberTitleTemplate::parse("{number}");

    let nodes = lower(&style, &analyzed("\\section{Intro\\footnote{in title}}\n\nbody\\footnote{in body}\n"));

    assert_eq!(footnotes(inlines(&nodes)), vec![(1, 0)], "{nodes:?}");
  }

  #[test]
  fn heading_format_with_two_title_placeholders_lowers_title_twice() {
    let mut style = ReadStyle::default();
    style.heading.section.format = NumberTitleTemplate::parse("{title} / {title}");

    let nodes = lower(&style, &analyzed("\\section{Intro\\footnote{n}}\n"));

    assert_eq!(footnotes(heading_children(&nodes)), vec![(1, 0), (2, 1)], "{nodes:?}");
  }

  #[test]
  fn ref_in_heading_title_is_resolved_to_internal_link() {
    let style = ReadStyle::default();

    let nodes = lower(&style, &analyzed("\\chapter[label=ch:other]{Other}\n\n\\section{\\ref{ch:other}}\n"));

    let children = nodes
      .iter()
      .rev()
      .find_map(|n| match n {
        LayoutNode::VBox { children, .. } => return Some(paragraph_layout(&children[0]).content.as_slice()),
        _ => return None,
      })
      .expect("section の VBox があるはず");
    let link = children
      .iter()
      .find_map(|n| match n {
        InlineNode::Link { target, children } => return Some((target, children)),
        _ => return None,
      })
      .expect("解決済み \\ref は Link になるはず");
    assert_eq!(*link.0, LinkTarget::Internal(AnchorId::Label(LabelId::new("ch:other"))));
    assert!(matches!(&link.1[0], InlineNode::Text(t, _) if t == "Chapter 1"), "{:?}", link.1);
  }

  /// `nodes` から見出し `VBox` の揃えを取り出す
  #[expect(
    clippy::unwrap_in_result,
    reason = "VBox が出ないのは lowering の不具合で、テストを失敗させるため panic が必要"
  )]
  fn heading_alignment(nodes: &[LayoutNode]) -> Option<TextAlignment> {
    return nodes
      .iter()
      .find_map(|n| match n {
        LayoutNode::VBox { alignment, .. } => return Some(*alignment),
        _ => return None,
      })
      .expect("VBox が出力されるはず");
  }

  #[test]
  fn lower_heading_leaves_alignment_to_enclosing_list_by_default() {
    let style = ReadStyle::default();
    let ctx = context(&style);
    let title = plain_title(&ctx, HeadingLevel::Section, "Intro");

    let nodes =
      lower_heading_in_range(&ctx, HeadingLevel::Section, "1", || return title.clone(), None, HeadingKey::new(0), None);

    assert_eq!(heading_alignment(&nodes), None, "未指定なら外側の揃え（[text].alignment）に従う");
  }

  #[test]
  fn lower_heading_uses_level_alignment() {
    let mut style = ReadStyle::default();
    style.heading.section.alignment = Some(TextAlignment::Right);
    let ctx = context(&style);
    let title = plain_title(&ctx, HeadingLevel::Section, "Intro");

    let nodes =
      lower_heading_in_range(&ctx, HeadingLevel::Section, "1", || return title.clone(), None, HeadingKey::new(0), None);

    assert_eq!(heading_alignment(&nodes), Some(TextAlignment::Right));
  }

  /// `.sei` ソースを lower した見出しの記録
  fn heading_records(style: &ReadStyle, source: &str) -> Vec<HeadingRecord> {
    let (_layout, headings) =
      lower_sources_with_headings(&context(style), &analyzed(source)).expect("テストが組む長さは値域内");
    return headings;
  }

  /// インライン列を、リンクの子と脚注の本体まで降りて文書順に並べる
  fn flatten(nodes: &[InlineNode]) -> Vec<&InlineNode> {
    let mut out = Vec::new();
    for node in nodes {
      out.push(node);
      match node {
        InlineNode::Link { children, .. } => out.extend(flatten(children)),
        InlineNode::Footnote { body, .. } => out.extend(flatten(body)),
        _ => {},
      }
    }
    return out;
  }

  /// 列の `Text` の（文字列, スタイル）を文書順に集める
  fn texts(nodes: &[InlineNode]) -> Vec<(&str, TextStyle)> {
    return flatten(nodes).into_iter().filter_map(inline_text).collect();
  }

  #[test]
  fn toc_label_keeps_inline_math() {
    let headings = heading_records(&ReadStyle::default(), "\\section{$E=mc^{2}$ の導出}\n");

    let number = format!("{} ", headings[0].number);
    assert!(
      matches!(headings[0].toc_label.as_slice(), [InlineNode::Text(n, _), InlineNode::Math(_), InlineNode::Text(rest, _)] if *n == number && rest == " の導出"),
      "{:?}",
      headings[0].toc_label
    );
    assert!(texts(&headings[0].toc_label).iter().all(|(t, _)| return !t.contains("[Math]")));
  }

  #[test]
  fn toc_label_layers_decoration_over_toc_style() {
    let mut style = ReadStyle::default();
    style.heading.section.typeface = Typeface::SansSerif;
    style.toc.font_size = Length::pt(11.0);

    let headings = heading_records(&style, "\\section{A \\bold{B} \\color[color=#ff0000]{C}}\n");

    let texts = texts(&headings[0].toc_label);
    let style_of = |needle: &str| {
      return texts.iter().find(|(t, _)| return t.contains(needle)).map(|(_, s)| return *s).expect("字があるはず");
    };
    assert_eq!(style_of("A"), toc_entry_style(&style), "外側は目次の行の書体（見出しの SansSerif を継がない）");
    assert_eq!(style_of("B").typeface, Typeface::SerifBold);
    assert_eq!(style_of("B").font_size, Length::pt(11.0));
    assert_eq!(style_of("C").color, Some(Color::new(0xff, 0x00, 0x00)));
    assert_eq!(style_of("C").typeface, Typeface::Serif);
  }

  #[test]
  fn toc_label_has_no_links() {
    let blue = Color::new(0x00, 0x00, 0xff);
    let mut style = ReadStyle::default();
    style.hyperref.link_color = Some(blue);
    style.hyperref.url_color = Some(blue);
    style.hyperref.cite_color = Some(blue);
    let analyzed = analyzed(
      "\\chapter[label=ch:a]{A}\n\n\\section{\\ref{ch:a} \\href{https://example.com}{リンク} \\cite{kwan2014}}\n",
    );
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

    let (_layout, headings) =
      lower_sources_with_headings(&context(&style), &document).expect("テストが組む長さは値域内");

    let label = &headings[1].toc_label;
    assert!(!flatten(label).iter().any(|n| matches!(n, InlineNode::Link { .. })), "{label:?}");
    let joined: String = texts(label).iter().map(|(t, _)| return *t).collect();
    for expected in ["Chapter 1", "リンク", "[1]"] {
      assert!(joined.contains(expected), "{expected} を含むはず: {joined}");
    }
    assert!(texts(label).iter().all(|(_, s)| return s.color.is_none()), "リンク色を付けない: {label:?}");
  }

  #[test]
  fn hyperref_in_heading_is_plain_in_toc_and_bookmark() {
    let headings = heading_records(
      &ReadStyle::default(),
      "\\section[label=sec:a]{A}\n\n\\section{\\hyperref{sec:a}{前の節}を受けて}\n",
    );

    let label = &headings[1].toc_label;
    assert!(!flatten(label).iter().any(|n| matches!(n, InlineNode::Link { .. })), "{label:?}");
    let joined: String = texts(label).iter().map(|(t, _)| return *t).collect();
    assert!(joined.ends_with("前の節を受けて"), "{joined}");
    assert_eq!(headings[1].title_plain, "前の節を受けて");
  }

  #[test]
  fn refs_in_heading_is_plain_in_toc_and_bookmark() {
    let mut style = ReadStyle::default();
    style.hyperref.link_color = Some(Color::new(0x00, 0x00, 0xff));

    let headings = heading_records(
      &style,
      "\\section[label=sec:a]{A}\n\n\\section[label=sec:b]{B}\n\n\\section{\\refs{sec:a, sec:b} と \\refrange{sec:a}{sec:b}}\n",
    );

    let label = &headings[2].toc_label;
    assert!(!flatten(label).iter().any(|n| matches!(n, InlineNode::Link { .. })), "{label:?}");
    assert!(texts(label).iter().all(|(_, s)| return s.color.is_none()), "リンク色を付けない: {label:?}");
    let joined: String = texts(label).iter().map(|(t, _)| return *t).collect();
    assert!(joined.ends_with("Sections 1, 2 と Sections 1\u{2013}2"), "{joined}");
    assert_eq!(headings[2].title_plain, "Sections 1, 2 と Sections 1\u{2013}2");
  }

  #[test]
  fn toc_label_does_not_consume_footnote_numbers() {
    let style = ReadStyle::default();
    let document = analyzed("\\section{A\\footnote{x}}\n\n本文\\footnote{y}\n");

    let (layout, headings) =
      lower_sources_with_headings(&context(&style), &document).expect("テストが組む長さは値域内");

    assert!(
      !flatten(&headings[0].toc_label)
        .iter()
        .any(|n| matches!(n, InlineNode::Footnote { .. } | InlineNode::Raise { .. })),
      "{:?}",
      headings[0].toc_label
    );
    assert_eq!(footnotes(inlines(&layout)), vec![(2, 1)], "本文の脚注は見出しの脚注の次: {layout:?}");
  }

  #[test]
  fn toc_label_turns_line_break_into_space() {
    let headings = heading_records(&ReadStyle::default(), "\\section{A\\\\B}\n");

    let expected = format!("{} A B", headings[0].number);
    assert!(
      matches!(headings[0].toc_label.as_slice(), [InlineNode::Text(t, _)] if *t == expected),
      "{:?}",
      headings[0].toc_label
    );
  }

  #[test]
  fn toc_label_joins_like_the_plain_label() {
    let style = toc_entry_style(&ReadStyle::default());
    let title = || return vec![InlineNode::Text("T".to_string(), style)];
    let text_of = |nodes: Vec<InlineNode>| -> Vec<String> {
      return nodes.iter().filter_map(inline_text).map(|(t, _)| return t.to_string()).collect();
    };

    assert_eq!(text_of(toc_label("", title(), style)), vec!["T"]);
    assert_eq!(text_of(toc_label("1", Vec::new(), style)), vec!["1"]);
    assert_eq!(text_of(toc_label("1", title(), style)), vec!["1 T"]);
  }

  /// ヘッダーとフッターの両方に `{section}` を置いた style
  fn style_with_running_titles() -> ReadStyle {
    let mut style = ReadStyle::default();
    style.header.left = RunningTemplate::parse("{section}");
    style.footer.left = RunningTemplate::parse("{section}");
    return style;
  }

  #[test]
  fn running_titles_are_empty_when_no_slot_uses_them() {
    let mut style = ReadStyle::default();
    style.header.left = RunningTemplate::parse("{page}");
    style.footer.right = RunningTemplate::parse("{chapter}");

    let headings = heading_records(&style, "\\section{Intro}\n");

    assert!(headings[0].header_title.is_empty(), "ヘッダーは題目を使わない: {:?}", headings[0].header_title);
    assert!(!headings[0].footer_title.is_empty(), "フッターは題目を使う");
  }

  #[test]
  fn running_titles_use_the_header_and_footer_styles_without_the_number() {
    let mut style = style_with_running_titles();
    style.header.typeface = Typeface::SansSerif;
    style.header.font_size = Length::pt(7.0);
    style.footer.font_size = Length::pt(11.0);

    let headings = heading_records(&style, "\\section{Intro}\n");

    assert!(
      matches!(headings[0].header_title.as_slice(), [InlineNode::Text(t, s)] if t == "Intro" && *s == running_text_style(&style.header)),
      "番号を含まず [header] の書体・サイズで組む: {:?}",
      headings[0].header_title
    );
    assert!(
      matches!(headings[0].footer_title.as_slice(), [InlineNode::Text(t, s)] if t == "Intro" && *s == running_text_style(&style.footer)),
      "番号を含まず [footer] の書体・サイズで組む: {:?}",
      headings[0].footer_title
    );
  }

  #[test]
  fn running_titles_have_no_links_or_footnotes() {
    let headings = heading_records(
      &style_with_running_titles(),
      "\\section{See \\href{https://example.com}{site}\\footnote{n} $x^{2}$}\n",
    );

    for title in [&headings[0].header_title, &headings[0].footer_title] {
      let nodes = flatten(title);
      assert!(
        !nodes.iter().any(|n| matches!(n, InlineNode::Link { .. } | InlineNode::Footnote { .. })),
        "{title:?}"
      );
      assert!(nodes.iter().any(|n| matches!(n, InlineNode::Math(_))), "数式は数式のまま組む: {title:?}");
      let joined: String = texts(title).iter().map(|(t, _)| return *t).collect();
      assert!(joined.contains("site"), "リンクの表示は組む: {joined}");
    }
  }

  #[test]
  fn running_titles_do_not_consume_footnote_numbers() {
    let style = style_with_running_titles();
    let document = analyzed("\\section{A\\footnote{x}}\n\n本文\\footnote{y}\n");

    let (layout, headings) =
      lower_sources_with_headings(&context(&style), &document).expect("テストが組む長さは値域内");

    for title in [&headings[0].header_title, &headings[0].footer_title] {
      assert!(
        !flatten(title).iter().any(|n| matches!(n, InlineNode::Footnote { .. } | InlineNode::Raise { .. })),
        "{title:?}"
      );
    }
    assert_eq!(footnotes(inlines(&layout)), vec![(2, 1)], "本文の脚注は見出しの脚注の次: {layout:?}");
  }

  #[test]
  fn footnote_start_counts_footnotes_before_the_heading() {
    let headings = heading_records(
      &ReadStyle::default(),
      "前\\footnote{a}\n\n\\section{A\\footnote{b}}\n\n本文\\footnote{c}\n\n\\section{B}\n",
    );

    assert_eq!(headings[0].footnote_start, 1, "題目の脚注 b は A に属する");
    assert_eq!(headings[1].footnote_start, 3);
  }

  /// `\section{title}` のしおりの題目（番号を除く平文）
  fn bookmark(title: &str) -> String { return bookmark_in(&ReadStyle::default(), title); }

  /// `style` で lower した `\section{title}` のしおりの題目（番号を除く平文）
  fn bookmark_in(style: &ReadStyle, title: &str) -> String {
    return heading_records(style, &format!("\\section{{{title}}}\n"))[0].title_plain.clone();
  }

  #[test]
  fn bookmark_math_keeps_chars_and_symbols() {
    assert_eq!(bookmark(r"$a+\alpha$"), "a+α");
    assert_eq!(bookmark("$a + b$"), "a+b");
    assert_eq!(bookmark("前 $x$ 後"), "前 x 後");
  }

  #[test]
  fn bookmark_math_explicit_spaces_collapse() {
    assert_eq!(bookmark(r"$a\thinspace b$"), "a b");
    assert_eq!(bookmark(r"$a\thinspace\quad b$"), "a b");
    assert_eq!(bookmark(r"$a\medspace b\thickspace c$"), "a b c");
    assert_eq!(bookmark(r"$a\negthinspace b$"), "ab");
  }

  #[test]
  fn bookmark_math_operator_name_spacing() {
    assert_eq!(bookmark(r"$\sin x$"), "sin x");
    assert_eq!(bookmark(r"$\sin^{2} x$"), "sin² x");
    assert_eq!(bookmark(r"$\sin\quad x$"), "sin x");
    assert_eq!(bookmark(r"$x \sin$"), "x sin");
  }

  #[test]
  fn bookmark_math_space_before_operator_name() {
    assert_eq!(bookmark(r"$a\sin x$"), "a sin x");
    assert_eq!(bookmark(r"$2\cos\theta$"), "2 cos θ");
    assert_eq!(bookmark(r"$a+\sin x$"), "a+sin x");
    assert_eq!(bookmark(r"$a{\sin x}$"), "a sin x");
  }

  #[test]
  fn bookmark_math_space_before_bare_numerator() {
    assert_eq!(bookmark(r"$a\frac{b}{c}$"), "a b/c");
    assert_eq!(bookmark(r"$a\frac{b+1}{c}$"), "a(b+1)/c");
  }

  #[test]
  fn bookmark_math_japanese_is_not_alphanumeric() {
    assert_eq!(bookmark(r"$x^{n}\text{と}$"), "x^nと");
  }

  #[test]
  fn bookmark_math_empty_text_is_an_empty_group() {
    assert_eq!(bookmark(r"$\text{}^{2}$"), "²");
    assert_eq!(bookmark("${}^{2}$"), "²");
  }

  #[test]
  fn bookmark_math_accent_on_empty_base_vanishes() {
    assert_eq!(bookmark(r"$\hat{}$"), "");
  }

  #[test]
  fn bookmark_math_pinned_rules() {
    // 演算子名の後の空白は負のアキでも消えず、アクセント付きの 1 字は包まず、上線は包む
    assert_eq!(bookmark(r"$\sin\negthinspace x$"), "sin x");
    assert_eq!(bookmark(r"$\hat{x}^{2}$"), "x\u{0302}\u{00B2}");
    assert_eq!(bookmark(r"$\overline{x}^{2}$"), "(\u{00AF}x)\u{00B2}");
  }

  #[test]
  fn bookmark_math_prose_and_group() {
    assert_eq!(bookmark(r"$x\text{ if }y$"), "x if y");
    assert_eq!(bookmark("${ab}$"), "ab");
  }

  #[test]
  fn bookmark_math_scripts() {
    assert_eq!(bookmark("$x^{2}$"), "x²");
    assert_eq!(bookmark("$x_{10}$"), "x₁₀");
    assert_eq!(bookmark("$x^{-1}$"), "x⁻¹");
    assert_eq!(bookmark("$x^{n}$"), "x^n");
    assert_eq!(bookmark("$x^{n+1}$"), "x^(n+1)");
    assert_eq!(bookmark("$x^{ab}$"), "x^ab");
    assert_eq!(bookmark("$x^{a2}$"), "x^a2");
    assert_eq!(bookmark("${a+b}^{2}$"), "(a+b)²");
    assert_eq!(bookmark("$x_{i}^{2}$"), "x_i²");
    assert_eq!(bookmark("$ab^{2}$"), "ab²");
    assert_eq!(bookmark(r"$\frac{a}{b}^{2}$"), "(a/b)²");
    assert_eq!(bookmark(r"$\paren{x}^{2}$"), "(x)²");
  }

  #[test]
  fn bookmark_math_parenthesized_text_operand_is_simple() {
    assert_eq!(bookmark("$x^{(n)}$"), "x^(n)");
    assert_eq!(bookmark("$x^{(a)+(b)}$"), "x^((a)+(b))");
  }

  #[test]
  fn bookmark_math_multi_char_base_is_wrapped() {
    assert_eq!(bookmark("${ab}^{2}$"), "(ab)²");
    assert_eq!(bookmark("${xy}_{i}$"), "(xy)_i");
    assert_eq!(bookmark("$ab^{2}$"), "ab²");
    assert_eq!(bookmark(r"$\sin^{2} x$"), "sin² x");
  }

  #[test]
  fn bookmark_math_root_base_is_wrapped() {
    assert_eq!(bookmark(r"$\sqrt{x}^{2}$"), "(√x)²");
    assert_eq!(bookmark(r"$\sqrt[3]{x}^{2}$"), "(∛x)²");
  }

  #[test]
  fn bookmark_math_bare_operand_is_ended_by_a_space() {
    assert_eq!(bookmark("$x^{n}y$"), "x^n y");
    assert_eq!(bookmark("$a_{n}b_{n}$"), "a_n b_n");
    assert_eq!(bookmark(r"$\frac{1}{2}mv^{2}$"), "1/2 mv²");
    assert_eq!(bookmark(r"$\frac{a}{b}c$"), "a/b c");
    assert_eq!(bookmark(r"$\sqrt{2}x$"), "√2 x");
    assert_eq!(bookmark(r"$\overline{x}y$"), "¯x y");
    assert_eq!(bookmark(r"$x^{n}\alpha$"), "x^n α");
    assert_eq!(bookmark("${x^{n}}y$"), "x^n y");
    // 閉じた被演算子・演算子・スクリプトの前には入れない
    assert_eq!(bookmark("$x^{2}y$"), "x²y");
    assert_eq!(bookmark("$x^{n+1}y$"), "x^(n+1)y");
    assert_eq!(bookmark("$x^{n}+y$"), "x^n+y");
    assert_eq!(bookmark("$x^{n}_{2}$"), "x^n₂");
  }

  #[test]
  fn bookmark_math_nested_script_wraps_outer_operand() {
    assert_eq!(bookmark("$x^{2^{n}}$"), "x^(2^n)");
  }

  #[test]
  fn bookmark_math_minus_symbol_is_a_superscript_minus() {
    // U+2212 は `\unit` のしおりの指数と同じく上付きの負号にする
    assert_eq!(bookmark(r"$x^{\minus 1}$"), "x⁻¹");
  }

  #[test]
  fn bookmark_math_empty_parts_vanish() {
    assert_eq!(bookmark("x${}$y"), "xy");
    assert_eq!(bookmark("$x^{}$"), "x");
  }

  #[test]
  fn bookmark_math_fractions_and_binomials() {
    assert_eq!(bookmark(r"$\frac{a}{b}$"), "a/b");
    assert_eq!(bookmark(r"$\frac{a+b}{2}$"), "(a+b)/2");
    assert_eq!(bookmark(r"$\binom{n}{k}$"), "(n¦k)");
  }

  #[test]
  fn bookmark_math_roots() {
    assert_eq!(bookmark(r"$\sqrt{x}$"), "√x");
    assert_eq!(bookmark(r"$\sqrt{a+b}$"), "√(a+b)");
    assert_eq!(bookmark(r"$\sqrt[3]{x}$"), "∛x");
    assert_eq!(bookmark(r"$\sqrt[4]{x}$"), "∜x");
    assert_eq!(bookmark(r"$\sqrt[n]{x}$"), "√(n&x)");
  }

  #[test]
  fn bookmark_math_accents_and_bars() {
    assert_eq!(bookmark(r"$\hat{x}$"), "x\u{0302}");
    assert_eq!(bookmark(r"$\widehat{xy}$"), "(xy)\u{0302}");
    assert_eq!(bookmark(r"$\overline{x}$"), "¯x");
    assert_eq!(bookmark(r"$\underline{a+b}$"), "▁(a+b)");
  }

  #[test]
  fn bookmark_math_fences() {
    assert_eq!(bookmark(r"$\paren{x}$"), "(x)");
    assert_eq!(bookmark(r"$\abs{x}$"), "|x|");
    assert_eq!(bookmark(r"$\paren{a \given b}$"), "(a|b)");
  }

  #[test]
  fn bookmark_math_arrays() {
    assert_eq!(bookmark(r"$\begin{matrix}[delimiter=paren]a & b \\ c & d\end{matrix}$"), "(■(a&b@c&d))");
    assert_eq!(bookmark(r"$\begin{matrix}a & b\end{matrix}$"), "■(a&b)");
    assert_eq!(
      bookmark(r"$\begin{cases}x & \text{if } x \geq 0 \\ -x & \text{otherwise}\end{cases}$"),
      "Ⓒ(x&if x≥0@-x&otherwise)"
    );
  }

  #[test]
  fn bookmark_math_alphanumerics_become_plain() {
    assert_eq!(bookmark(r"$\mathbold{x}+\mathdoublestruck{R}$"), "x+R");
    assert_eq!(bookmark("$\u{1D431}+\u{1D466}$"), "x+y");
  }

  #[test]
  fn bookmark_math_styled_is_transparent_to_script_base() {
    assert_eq!(bookmark(r"$\mathbold{a+b}^{2}$"), "a+b²");
  }

  #[test]
  fn bookmark_spaces_collapse_and_trim() {
    assert_eq!(bookmark(r"前 $\quad x$ 後"), "前 x 後");
    assert_eq!(bookmark(r"前半 \\ 後半"), "前半 後半");
    assert_eq!(bookmark(r"$\sin\quad$"), "sin");
    assert_eq!(bookmark(r"$\sin\text{ x}$"), "sin x");
  }

  #[test]
  fn bookmark_quantity_spaces_are_not_collapsed() {
    assert_eq!(collapse_spaces("  a \u{202F} b  "), "a \u{202F} b");
    assert_eq!(collapse_spaces("a\u{205F}\u{2004}b"), "a\u{205F}\u{2004}b");
  }

  #[test]
  fn bookmark_math_boundary_uses_the_same_rule() {
    assert_eq!(bookmark("$x^{n}$y"), "x^n y");
    assert_eq!(bookmark(r"a$\frac{b}{c}$"), "a b/c");
    assert_eq!(bookmark(r"a$\sin x$"), "a sin x");
    assert_eq!(bookmark(r"a$\text{}\sin x$"), "a sin x");
    assert_eq!(bookmark(r"$x^{n}$\bold{y}"), "x^n y");
  }

  #[test]
  fn bookmark_math_ending_with_operator_name_is_separated_from_following_word() {
    assert_eq!(bookmark(r"$\sin$x"), "sin x");
    assert_eq!(bookmark(r"$\sin$ x"), "sin x");
    assert_eq!(bookmark(r"$\sin^{2}$x"), "sin² x");
    assert_eq!(bookmark(r"$\sin_{n}$x"), "sin_n x");
    assert_eq!(bookmark(r"\bold{a $\sin$}x"), "a sin x");
    assert_eq!(bookmark(r"${\sin}x$"), "sin x");
    // 末尾に空白を足さず、英数字でない字・和文の字の前には入れない
    assert_eq!(bookmark(r"$\sin$"), "sin");
    assert_eq!(bookmark(r"$\sin$(x)"), "sin(x)");
    assert_eq!(bookmark(r"$\sin$と"), "sinと");
  }

  #[test]
  fn bookmark_math_boundary_with_japanese() {
    assert_eq!(bookmark("$x^{n}$ と"), "x^n と");
    assert_eq!(bookmark("$x^{n}$と"), "x^nと");
    assert_eq!(bookmark(r"漢$\frac{b}{c}$"), "漢b/c");
  }

  #[test]
  fn bookmark_label_does_not_double_space_after_number() {
    let record = &heading_records(&ReadStyle::default(), "\\section{$\\quad x$}\n")[0];

    assert!(!record.number.is_empty(), "既定の style で \\section は採番される");
    assert_eq!(record.label(), format!("{} x", record.number));
  }

  #[test]
  fn bookmark_line_break_becomes_space() {
    assert_eq!(bookmark(r"前半\\後半"), "前半 後半");
  }

  #[test]
  fn bookmark_math_exponent_number_is_wrapped_as_operand() {
    // 指数表記は積の記号を含むので、被演算子では 1 個に読めるよう包む
    let e3 = "2\u{205F}\u{00D7}\u{205F}10\u{00B3}";
    assert_eq!(bookmark(r"$\frac{1}{\num{2e3}}$"), format!("1/({e3})"));
    assert_eq!(bookmark(r"$\frac{\num{2e3}}{3}$"), format!("({e3})/3"));
    assert_eq!(bookmark(r"$a\frac{\num{2e3}}{3}$"), format!("a({e3})/3"));
    assert_eq!(bookmark(r"$\num{2e3}^{2}$"), format!("({e3})\u{00B2}"));
    assert_eq!(bookmark(r"$\sqrt{\num{2e3}}$"), format!("\u{221A}({e3})"));
    assert_eq!(bookmark(r"$x^{\num{1e3}}$"), "x^(1\u{205F}\u{00D7}\u{205F}10\u{00B3})");
    assert_eq!(bookmark(r"$\frac{1}{\qty{2e3}{m}}$"), format!("1/({e3}\u{202F}m)"));
  }

  #[test]
  fn bookmark_math_number_without_exponent_stays_bare() {
    assert_eq!(bookmark(r"$\frac{1}{\num{2}}$"), "1/2");
    assert_eq!(bookmark(r"$\frac{1}{\num{1.5}}$"), "1/1.5");
    // 桁区切りのアキは 1 個の数の内側で、数字の並びは積に読めないので包まない
    assert_eq!(bookmark(r"$\frac{1}{\num{12345}}$"), "1/12\u{202F}345");
  }

  #[test]
  fn bookmark_math_unit_product_and_quantity_are_wrapped_as_operand() {
    // 2 因子以上の単位は積、量は数値と単位の積なので、被演算子では 1 個に読めるよう包む
    assert_eq!(bookmark(r"$\frac{1}{\qty{2}{m}}$"), "1/(2\u{202F}m)");
    assert_eq!(bookmark(r"$\frac{1}{\unit{m.s}}$"), "1/(m\u{202F}s)");
    assert_eq!(bookmark(r"$\frac{1}{\qty{3}{m.s^{-1}}}$"), "1/(3\u{202F}m\u{202F}s\u{207B}\u{00B9})");
    assert_eq!(bookmark(r"$\frac{\unit{m.s}}{2}$"), "(m\u{202F}s)/2");
    assert_eq!(bookmark(r"$a\frac{\qty{2}{m}}{3}$"), "a(2\u{202F}m)/3");
    assert_eq!(bookmark(r"$\sqrt{\qty{2}{m}}$"), "\u{221A}(2\u{202F}m)");
    assert_eq!(bookmark(r"$\overline{\unit{m.s}}$"), "\u{00AF}(m\u{202F}s)");
    assert_eq!(bookmark(r"$x^{\unit{m.s}}$"), "x^(m\u{202F}s)");
    assert_eq!(bookmark(r"$\unit{m.s}^{2}$"), "(m\u{202F}s)\u{00B2}");
    assert_eq!(bookmark(r"$\qty{2}{m}^{2}$"), "(2\u{202F}m)\u{00B2}");
    // 平面角はアキが無くても量で、裸だと (1/30)° と読める
    assert_eq!(bookmark(r"$\frac{1}{\qty{30}{\degree}}$"), "1/(30\u{00B0})");
  }

  #[test]
  fn bookmark_math_unit_product_is_wrapped_by_structure() {
    // 判定は出力した字でなく因子の数で決まる（slash の `/` も U+22C5 の積も包む）
    let mut slash = ReadStyle::default();
    slash.quantity.negative_exponent = NegativeExponent::Slash;
    let mut dot = ReadStyle::default();
    dot.quantity.unit_product = UnitProduct::Dot;

    assert_eq!(bookmark_in(&slash, r"$\frac{1}{\unit{m.s^{-1}}}$"), "1/(m/s)");
    assert_eq!(bookmark_in(&dot, r"$\frac{1}{\unit{m.s}}$"), "1/(m\u{22C5}s)");
  }

  #[test]
  fn bookmark_math_single_factor_unit_stays_bare() {
    let mut slash = ReadStyle::default();
    slash.quantity.negative_exponent = NegativeExponent::Slash;

    assert_eq!(bookmark(r"$\frac{1}{\unit{m}}$"), "1/m");
    assert_eq!(bookmark(r"$\frac{1}{\unit{m^{2}}}$"), "1/m\u{00B2}");
    assert_eq!(bookmark_in(&slash, r"$\frac{1}{\unit{s^{-1}}}$"), "1/s\u{207B}\u{00B9}");
  }
}
