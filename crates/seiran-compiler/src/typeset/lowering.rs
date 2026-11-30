//! Lowering 層: 意味解析の成果物（`semantics::SemanticDocument`）→ `LayoutNode` 変換
//!
//! ラベル・カウンタの解決（採番・`\ref` の存在検証）は `semantics` が済ませているため、
//! この層は「確定した構造値を style の表示側フィールドで文字列にして箱に積む」だけを行う。
//!
//! 著者が書いた本文は HIR（`document::hir`）を走査し、事実は `NodeId` をキーに [`LoweringState`] の
//! query で引く。CSL 整形の生成物（書誌・引用表示）は `NodeId` を持たないので、別経路
//! （子 module `generated`）で lower する。
//! 段落の内容と段落後の固定アキは [`ParagraphLayout`] に閉じ、boxing へ明示した境界を渡す。

mod code;
mod counter;
mod figure;
mod float;
mod flush;
mod generated;
mod heading;
mod inline;
mod layout_node;
mod list;
mod math;
mod paragraph;
mod quantity;
mod quote;
mod table;
mod theorem;
mod title_page;

use std::mem;

pub(super) use heading::{running_text_style, toc_entry_style};
pub(super) use layout_node::{
  DelimiterGlyphs, Fence, ImageLayout, InlineNode, LayoutNode, MathBlockLayout, MathFormula, MathNode, MathOperator,
  ParagraphLayout, QuantityPiece, SubfigureCell, SubfiguresLayout, TableCellContent, TableColumn, TableLayout,
  TableRowLayout, TextStyle,
};
pub(super) use math::{
  CASES_DELIMITERS, delimiter_glyphs, math_text_clusters, matrix_delimiter_glyphs, translate_math_char,
};
#[cfg(test)]
pub(super) use math::{char_class, char_fence};
pub(super) use quantity::{number_pieces, quantity_pieces, unit_pieces};
pub(super) use title_page::{TitlePageMetadata, lower_title_page};
use tracing::debug;

use crate::{
  document::{HeadingLevel, HirNode, HirNodeKind, NodeId, NodeMap, Typeface},
  length::Length,
  project::config::ImageConfig,
  semantics::{BibliographyEntry, CounterValue, GeneratedInline, HeadingKey, LabelId, SemanticDocument},
  style::{OpenBracketAki, Style as ReadStyle},
  typeset::{boxes::AnchorId, error::ElementOverflow},
};

/// Lowering のコンテキスト
#[derive(Debug, Clone, Copy)]
pub(super) struct LoweringContext<'a> {
  /// スタイル設定への参照
  pub style: &'a ReadStyle,
  /// 本文段落の既定書体
  pub body_typeface: Typeface,
  /// 段落先頭行の字下げ量
  pub first_line_indent: Length,
  /// ラスタ画像埋め込み時の最大 DPI（config `[image].max_dpi` 由来）
  pub image_max_dpi: u32,
  /// ラスタ画像のダウンサンプリング可否（config `[image].downsample` 由来）
  pub image_downsample: bool,
  /// 箇条書き（`itemize` / `enumerate`）のネスト深さ（0 = 最上位）
  pub list_depth: usize,
  /// 脚注の表示番号の上書きマップ（出現 index 引き）。`None` は文書通しの連番
  pub footnote_numbers: Option<&'a [u32]>,
}

impl<'a> LoweringContext<'a> {
  /// スタイルと検証済みの画像設定（config `[image]`）から文脈を生成する
  #[must_use]
  pub(super) fn new(style: &'a ReadStyle, image: ImageConfig) -> Self {
    return LoweringContext {
      style,
      body_typeface: style.text.typeface,
      first_line_indent: style.text.first_line_indent,
      image_max_dpi: image.max_dpi,
      image_downsample: image.downsample,
      list_depth: 0,
      footnote_numbers: None,
    };
  }

  /// 脚注の表示番号の上書きマップを与えた文脈を返す
  #[must_use]
  pub(super) fn with_footnote_numbers(self, numbers: &'a [u32]) -> Self {
    return LoweringContext {
      footnote_numbers: Some(numbers),
      ..self
    };
  }

  /// 本文段落の既定書体だけを差し替えた派生文脈を返す
  #[must_use]
  fn with_body_typeface(self, body_typeface: Typeface) -> Self {
    return LoweringContext {
      body_typeface,
      ..self
    };
  }

  /// 段落先頭行の字下げ量だけを差し替えた派生文脈を返す
  #[must_use]
  fn with_first_line_indent(self, first_line_indent: Length) -> Self {
    return LoweringContext {
      first_line_indent,
      ..self
    };
  }

  /// 箇条書きのネスト深さだけを差し替えた派生文脈を返す
  #[must_use]
  fn with_list_depth(self, list_depth: usize) -> Self { return LoweringContext { list_depth, ..self }; }

  /// 既定フォントサイズ（段落本文用）を返す
  #[must_use]
  fn default_font_size(&self) -> Length { return self.style.text.font_size; }
}

/// 見出し 1 件の記録
#[derive(Debug, Clone)]
pub(super) struct HeadingRecord {
  /// 目次の行のはみ出し警告が指し、目次・柱の題目の字の問題が帰属する見出し。書誌の見出し（生成物）は `None` で、
  /// 柱はこの見出し以降を本文外として扱う
  pub node: Option<NodeId>,
  /// 見出しの文書順インデックス（0 始まり）
  pub index: usize,
  /// 見出しレベル。書誌の見出しはしおり・目次での位置のレベルで、その体裁はこの値によらない
  pub level: HeadingLevel,
  /// 書式化済みの見出し番号（無採番の見出しは空文字列）
  pub number: String,
  /// 見出しタイトルのプレーンテキスト（しおり用。`\ref` 解決済み、インライン数式は `UnicodeMath` の線形表記、`\\` は空白。
  /// 空白の連続は 1 個で、先頭と末尾に空白は無い）
  pub title_plain: String,
  /// 目次の行に組む「番号 題目」。目次の行の書体で lower 済みで、リンク・脚注・索引を含まない
  pub toc_label: Vec<InlineNode>,
  /// ヘッダーの `{chapter}` / `{section}` に組む題目（番号を含まない）。`[header]` の書体・サイズで lower 済みで、
  /// リンク・脚注・索引を含まない。`[header]` のどのスロットも題目を使わなければ空
  pub header_title: Vec<InlineNode>,
  /// フッターの `{chapter}` / `{section}` に組む題目。`[footer]` の書体・サイズで lower 済みのほかは `header_title` と同じ
  pub footer_title: Vec<InlineNode>,
  /// この見出し（題目を含む）以降に出現する最初の脚注の出現 index。書誌の見出しは文書の脚注総数で、どの脚注もこれより前
  pub footnote_start: u32,
}

impl HeadingRecord {
  /// しおりに表示する「番号 タイトル」を組む
  #[must_use]
  pub(super) fn label(&self) -> String {
    if self.number.is_empty() {
      return self.title_plain.clone();
    }
    if self.title_plain.is_empty() {
      return self.number.clone();
    }
    return format!("{} {}", self.number, self.title_plain);
  }
}

/// lowering のテスト入力を組み立てるヘルパ
#[cfg(test)]
pub(super) mod test_support {
  use super::{
    InlineNode, LayoutNode, LoweringContext, NodeId, ParagraphLayout, TextStyle, lower_sources_with_headings,
  };
  use crate::{
    document::HirDocument,
    frontend::test_support::parse_for_test,
    project::config::ImageConfig,
    semantics::{SemanticDocument, SemanticPolicy, analyze_for_test, test_support::sample_references},
    source::SourceId,
    style::Style,
  };

  /// `.sei` スニペットを parse → analyze して意味解析済みドキュメントを作る
  ///
  /// 参照定義は文献フィクスチャ（`kwan2014` / `doe2020`）で、引用の表示・書誌は持たない。
  pub(crate) fn analyzed(source: &str) -> SemanticDocument {
    let hir = HirDocument::assemble(vec![parse_for_test(source, SourceId::new(0)).expect("パースに成功するはず")]);
    return analyze_for_test(hir, &SemanticPolicy::from_style(&Style::default()), &sample_references())
      .expect("解析できる入力のはず");
  }

  /// テスト既定の画像設定で lowering の文脈を作る
  ///
  /// 値は config.toml の `[image]` 未指定時の既定（`RawImageConfig::default()`）と同じ。
  pub(super) fn context(style: &Style) -> LoweringContext<'_> {
    return LoweringContext::new(
      style,
      ImageConfig {
        max_dpi: 300,
        downsample: true,
      },
    );
  }

  /// 意味解析済みドキュメントを lower してレイアウトノード列を返す
  pub(crate) fn lower(style: &Style, document: &SemanticDocument) -> Vec<LayoutNode> {
    let (layout, _headings) = lower_sources_with_headings(&context(style), document).expect("テストが組む長さは値域内");
    return layout;
  }

  /// 段落ノードの内容と段落後のアキを取り出す
  pub(super) fn paragraph_layout(node: &LayoutNode) -> &ParagraphLayout {
    let LayoutNode::Paragraph(paragraph) = node else {
      panic!("段落が期待されます: {node:?}");
    };
    return paragraph;
  }

  /// 直下の段落のインライン列を出現順に辿る（VBox 内には降りない）
  pub(super) fn inlines(nodes: &[LayoutNode]) -> impl DoubleEndedIterator<Item = &InlineNode> {
    return nodes.iter().flat_map(|node| match node {
      LayoutNode::Paragraph(paragraph) => return paragraph.content.as_slice(),
      _ => return &[],
    });
  }

  /// 段落の起源を文書順に集める（`VBox` の中へも降りる）
  pub(super) fn paragraph_origins(nodes: &[LayoutNode]) -> Vec<Option<NodeId>> {
    let mut origins = Vec::new();
    for node in nodes {
      match node {
        LayoutNode::Paragraph(paragraph) => origins.push(paragraph.origin),
        LayoutNode::VBox { children, .. } => origins.extend(paragraph_origins(children)),
        _ => {},
      }
    }
    return origins;
  }

  /// 段落の本文系の印（`body_text`）を文書順に集める（`VBox` の中へも降りる）
  pub(super) fn paragraph_body_text_flags(nodes: &[LayoutNode]) -> Vec<bool> {
    let mut flags = Vec::new();
    for node in nodes {
      match node {
        LayoutNode::Paragraph(paragraph) => flags.push(paragraph.body_text),
        LayoutNode::VBox { children, .. } => flags.extend(paragraph_body_text_flags(children)),
        _ => {},
      }
    }
    return flags;
  }

  /// 段落のぶら下げ可否を文書順に集める（`VBox` の中へも降りる）
  pub(super) fn paragraph_hanging_flags(nodes: &[LayoutNode]) -> Vec<bool> {
    let mut flags = Vec::new();
    for node in nodes {
      match node {
        LayoutNode::Paragraph(paragraph) => flags.push(paragraph.hanging_punctuation),
        LayoutNode::VBox { children, .. } => flags.extend(paragraph_hanging_flags(children)),
        _ => {},
      }
    }
    return flags;
  }

  /// インラインの `Text` なら、その文字列とスタイルを借りる
  pub(super) fn inline_text(node: &InlineNode) -> Option<(&str, TextStyle)> {
    return match node {
      InlineNode::Text(text, style) => Some((text.as_str(), *style)),
      _ => None,
    };
  }
}

/// 走査中に更新される可変状態と、事実を引く query の窓口
pub(super) struct LoweringState<'a> {
  /// 意味解析の成果物（HIR + 事実 + CSL 生成物）
  document: &'a SemanticDocument,
  /// これまでに払い出した脚注の個数（次の脚注の出現 index になる）
  footnote_count: u32,
  /// 見出しノード → 走査で組んだ見出し記録
  heading_records: NodeMap<HeadingRecord>,
}

impl<'a> LoweringState<'a> {
  /// 入力に対する初期状態を作る
  pub(super) fn new(document: &'a SemanticDocument) -> Self {
    return LoweringState {
      document,
      footnote_count: 0,
      heading_records: NodeMap::default(),
    };
  }

  /// 脚注を 1 つ数え、その出現 index（0 起点）を返す
  pub(super) fn next_footnote_index(&mut self) -> u32 {
    let index = self.footnote_count;
    self.footnote_count += 1;
    return index;
  }

  /// これまでに払い出した脚注の個数（次の脚注の出現 index）
  pub(super) fn footnote_count(&self) -> u32 { return self.footnote_count; }

  /// 引用箇所の表示インライン列を引く
  pub(super) fn citation_display(&self, site: NodeId) -> &'a [GeneratedInline] {
    return self.document.citation_display(site);
  }

  /// `\ref` / `proof` の `[of=...]` の参照先表示文字列を作る
  ///
  /// # Panics
  ///
  /// 参照先のカウンタ値が事実に無い場合にパニックします（`analyze` の存在検証を通過した
  /// `LabelId` しか到達しないため、通常は起こりません）。
  pub(super) fn ref_display(&self, style: &ReadStyle, target: &LabelId) -> String {
    let Some(value) = self.document.counter_value_of_label(target) else {
      unreachable!("semantics::analyze guarantees that the reference target exists: {target:?}")
    };
    return counter::format_ref_display(style, value);
  }

  /// `\refs` / `\refrange` の箇所 `site` の表示を、文字列の断片の列にする（`Some` は番号の断片とそのリンク先）
  ///
  /// # Panics
  ///
  /// 次の場合にパニックします（どちらも `analyze` が確定した事実から引くため、通常は起こりません）。
  /// - `site` が `\refs` / `\refrange` の箇所として登録されていない（`document.ref_group(site)`）
  /// - 参照先のカウンタ値が事実に無い（`analyze` の存在検証を通過した `LabelId` しか到達しない）
  pub(super) fn ref_group_pieces(&self, style: &ReadStyle, site: NodeId) -> Vec<(String, Option<&'a LabelId>)> {
    let document = self.document;
    return counter::format_ref_group(style, document.ref_group(site), |label| {
      let Some(value) = document.counter_value_of_label(label) else {
        unreachable!("semantics::analyze guarantees that the reference target exists: {label:?}")
      };
      return value;
    });
  }

  /// 採番対象ノードのカウンタ構造値を引く（採番対象でなければ `None`）
  pub(super) fn counter_value(&self, node: NodeId) -> Option<&'a CounterValue> {
    return self.document.counter_value(node);
  }

  /// 見出しノードの文書順キーを引く
  pub(super) fn heading_key(&self, node: NodeId) -> HeadingKey { return self.document.heading_key(node); }

  /// ノードが宣言したラベルを引く（ラベルを持たないノードは `None`）
  pub(super) fn declared_label(&self, node: NodeId) -> Option<&'a LabelId> {
    return self.document.declared_label(node);
  }

  /// 参照箇所（`\ref` / `\hyperref` / `[of=...]`）の参照先を引く
  pub(super) fn ref_target(&self, site: NodeId) -> &'a LabelId { return self.document.ref_target(site); }

  /// 見出しノードの記録を残す
  pub(super) fn record_heading(&mut self, node: NodeId, record: HeadingRecord) {
    self.heading_records.insert(node, record);
    return;
  }

  /// 記録済みの見出し記録を引く
  ///
  /// # Panics
  ///
  /// 走査で記録していない見出しノードを渡した場合にパニックします。
  pub(super) fn heading_record(&self, node: NodeId) -> &HeadingRecord {
    let Some(record) = self.heading_records.get(node) else {
      unreachable!("a heading record is always left by the HIR walk: {node:?}")
    };
    return record;
  }
}

/// 意味解析の成果物をレイアウトノードに変換し、見出し記録も返す
pub(super) fn lower_sources_with_headings(
  ctx: &LoweringContext<'_>,
  document: &SemanticDocument,
) -> Result<(Vec<LayoutNode>, Vec<HeadingRecord>), ElementOverflow> {
  let mut state = LoweringState::new(document);
  let mut result = lower_nodes(ctx, document.hir().source_nodes().iter().flatten(), &mut state)?;

  // 書誌は本文の後ろに置き、見出しキーは本文の見出し数の続きから振る。レベルは本文の見出しから決める。
  let bibliography_level = generated::bibliography_level(document.headings().map(|heading| return heading.level));
  let (bibliography_nodes, bibliography_headings) = generated::lower_bibliography(
    ctx,
    document.bibliography(),
    bibliography_level,
    document.heading_count(),
    state.footnote_count(),
  );
  result.extend(bibliography_nodes);

  // 見出し一覧は facts の順（= `analyze` が振った `HeadingKey` の順）で組む。走査順に依存しない。
  let mut headings: Vec<HeadingRecord> =
    document.headings().map(|heading| return state.heading_record(heading.node).clone()).collect();
  headings.extend(bibliography_headings);

  let input_node_count: usize = document.hir().source_nodes().iter().map(Vec::len).sum::<usize>()
    + document.bibliography().map_or(0, <[BibliographyEntry]>::len);
  debug!(input_node_count, layout_node_count = result.len(), "lowered into layout nodes");
  return Ok((result, headings));
}

/// HIR のブロック列を変換し、水平アキを後続段落の先頭へまとめる。
///
/// 水平アキの後に段落が来なければ、ブロック境界または列の末尾でアキだけの段落を閉じる。
pub(super) fn lower_nodes<'a>(
  ctx: &LoweringContext<'_>,
  nodes: impl IntoIterator<Item = &'a HirNode>,
  state: &mut LoweringState<'_>,
) -> Result<Vec<LayoutNode>, ElementOverflow> {
  let mut result = Vec::new();
  let mut pending_space = Vec::new();
  // アキだけで閉じる段落が指す、アキ列の先頭の `Space` ノード
  let mut pending_space_origin = None;
  for node in nodes {
    let lowered = match &node.kind {
      HirNodeKind::Heading(heading) => heading::lower_hir_heading(ctx, node.id, heading, state)?,
      HirNodeKind::Paragraph(inlines) => {
        let mut paragraph = paragraph::lower_paragraph(ctx, node.id, inlines, state)?;
        if !pending_space.is_empty() {
          pending_space.append(&mut paragraph.content);
          paragraph.content = mem::take(&mut pending_space);
        }
        vec![LayoutNode::Paragraph(paragraph)]
      },
      HirNodeKind::List(list) => list::lower_list(ctx, list, state)?,
      HirNodeKind::Theorem(theorem) => theorem::lower_theorem(ctx, node.id, theorem, state)?,
      HirNodeKind::Quote(quote) => quote::lower_quote(ctx, quote, state)?,
      HirNodeKind::Flush(flush) => flush::lower_flush(ctx, flush, state)?,
      HirNodeKind::CodeBlock(text) => code::lower_code_block(ctx, node.id, text),
      HirNodeKind::PageBreak => vec![LayoutNode::PageBreak],
      HirNodeKind::Space(length) => {
        pending_space.push(InlineNode::Kern { length: *length });
        pending_space_origin.get_or_insert(node.id);
        continue;
      },
      HirNodeKind::MathBlock(math) => math::lower_math_block(ctx, node.id, math, &*state),
      HirNodeKind::Figure(figure) => figure::lower_figure(ctx, node.id, figure, state)?,
      HirNodeKind::Table(table) => table::lower_table(ctx, node.id, table, state)?,
    };
    if !lowered.is_empty() && !pending_space.is_empty() {
      result.push(LayoutNode::Paragraph(ParagraphLayout {
        origin: pending_space_origin,
        content: mem::take(&mut pending_space),
        spacing_after: Length::ZERO,
        body_text: false,
        hanging_punctuation: false,
        open_bracket_paragraph_start: OpenBracketAki::None,
        open_bracket_line_start: OpenBracketAki::None,
      }));
    }
    if !lowered.is_empty() {
      pending_space_origin = None;
    }
    result.extend(lowered);
  }
  if !pending_space.is_empty() {
    result.push(LayoutNode::Paragraph(ParagraphLayout {
      origin: pending_space_origin,
      content: pending_space,
      spacing_after: Length::ZERO,
      body_text: false,
      hanging_punctuation: false,
      open_bracket_paragraph_start: OpenBracketAki::None,
      open_bracket_line_start: OpenBracketAki::None,
    }));
  }
  return Ok(result);
}

/// ラベル付きブロック（図・表・定理・ディスプレイ数式）の先頭に `\ref` 到達先アンカーを付与する
///
/// ディスプレイ数式の行ラベルも、複数行がラベルを持つ場合を含めすべてブロック先頭座標に解決される。
fn with_label_anchors<'a>(labels: impl IntoIterator<Item = &'a LabelId>, nodes: Vec<LayoutNode>) -> Vec<LayoutNode> {
  let mut result: Vec<LayoutNode> =
    labels.into_iter().map(|label| return LayoutNode::Anchor(AnchorId::Label(label.clone()))).collect();
  if result.is_empty() {
    return nodes;
  }
  result.extend(nodes);
  return result;
}

#[cfg(test)]
mod tests {
  use super::{
    test_support::{
      analyzed, context, inlines, paragraph_body_text_flags, paragraph_hanging_flags, paragraph_layout,
      paragraph_origins,
    },
    *,
  };
  use crate::{
    document::{HirDocument, HirInlineKind},
    frontend::test_support::parse_for_test,
    semantics::{SemanticDocument, SemanticPolicy, analyze_for_test, test_support::sample_references},
    source::SourceId,
    style::OpenBracketAki,
    typeset::boxes::{AnchorId, LinkTarget},
  };

  /// 複数の `.sei` ソースを 1 つの文書として parse → analyze するテストヘルパ
  fn analyzed_sources(sources: &[&str]) -> SemanticDocument {
    let hir = HirDocument::assemble(
      sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
          return parse_for_test(source, SourceId::new(index)).expect("パースに成功するはず");
        })
        .collect(),
    );
    return analyze_for_test(hir, &SemanticPolicy::from_style(&ReadStyle::default()), &sample_references())
      .expect("解析できる入力のはず");
  }

  /// 入力を lower して、レイアウトノード列と見出し記録の両方を返すテストヘルパ
  fn lower_body(style: &ReadStyle, document: &SemanticDocument) -> (Vec<LayoutNode>, Vec<HeadingRecord>) {
    let ctx = context(style);
    return lower_sources_with_headings(&ctx, document).expect("テストが組む長さは値域内");
  }

  /// `.sei` ソース 1 本を lower して `LayoutNode` 列だけを返すテストヘルパ
  fn lower_source(style: &ReadStyle, source: &str) -> Vec<LayoutNode> {
    return test_support::lower(style, &analyzed(source));
  }

  /// レイアウトノード木を再帰的に走査し、`LineBreak` が含まれるか調べるヘルパ
  fn contains_line_break(nodes: &[LayoutNode]) -> bool {
    return nodes.iter().any(|n| match n {
      LayoutNode::Paragraph(paragraph) => return contains_line_break_inline(&paragraph.content),
      LayoutNode::VBox { children, .. } => {
        return contains_line_break(children);
      },
      LayoutNode::Table(table) => {
        return table.head.iter().chain(table.rows.iter()).any(|row| {
          return row.cells.iter().any(|cell| match &cell.content {
            TableCellContent::Inline(nodes) => return contains_line_break_inline(nodes),
            // decimal 列の値のセルは数値要素・脚注・索引語だけで、改行を持てない
            TableCellContent::Decimal { .. } => return false,
          });
        });
      },
      _ => return false,
    });
  }

  /// [`contains_line_break`] のインライン列側（`Raise` はテキストだけ、数式は `MathFormula` で `LineBreak` を持てない）
  fn contains_line_break_inline(nodes: &[InlineNode]) -> bool {
    return nodes.iter().any(|n| match n {
      InlineNode::LineBreak => return true,
      _ => return false,
    });
  }

  /// ぶら下げを有効にした style
  fn style_with_hanging() -> ReadStyle {
    let mut style = ReadStyle::default();
    style.text.hanging_punctuation = true;
    return style;
  }

  #[test]
  fn only_body_paragraphs_may_hang_punctuation() {
    // 見出し → 本文 → リスト項目 → 引用 → コード
    let source = "\\section{見出し}\n\n本文。\n\n\\begin{itemize}\n\\item{項目。}\n\\end{itemize}\n\n\\begin{quote}\n引用。\n\\end{quote}\n\n\\begin{code}\nx\n\\end{code}\n";

    let flags = paragraph_hanging_flags(&lower_source(&style_with_hanging(), source));

    assert_eq!(flags, vec![false, true, true, true, false]);
  }

  /// 段落の行頭括弧の 2 値（段落先頭, 行頭）を文書順に集める（`VBox` の中へも降りる）
  fn paragraph_open_bracket_keys(nodes: &[LayoutNode]) -> Vec<(OpenBracketAki, OpenBracketAki)> {
    let mut keys = Vec::new();
    for node in nodes {
      match node {
        LayoutNode::Paragraph(paragraph) => {
          keys.push((paragraph.open_bracket_paragraph_start, paragraph.open_bracket_line_start));
        },
        LayoutNode::VBox { children, .. } => keys.extend(paragraph_open_bracket_keys(children)),
        _ => {},
      }
    }
    return keys;
  }

  #[test]
  fn open_bracket_keys_reach_the_same_paragraphs_as_hanging_punctuation() {
    let mut style = style_with_hanging();
    style.text.open_bracket_paragraph_start = OpenBracketAki::Half;
    style.text.open_bracket_line_start = OpenBracketAki::Half;
    // 見出し → 本文 → リスト項目 → 引用 → コード → 定理（見出し段落と本文段落）
    let source = "\\section{見出し}\n\n本文。\n\n\\begin{itemize}\n\\item{項目。}\n\\end{itemize}\n\n\\begin{quote}\n引用。\n\\end{quote}\n\n\\begin{code}\nx\n\\end{code}\n\n\\begin{theorem}\n定理。\n\\end{theorem}\n";

    let nodes = lower_source(&style, source);

    let expected: Vec<(OpenBracketAki, OpenBracketAki)> = paragraph_hanging_flags(&nodes)
      .into_iter()
      .map(|body| {
        return if body {
          (OpenBracketAki::Half, OpenBracketAki::Half)
        } else {
          (OpenBracketAki::None, OpenBracketAki::None)
        };
      })
      .collect();
    assert_eq!(paragraph_open_bracket_keys(&nodes), expected);
    assert!(expected.contains(&(OpenBracketAki::None, OpenBracketAki::None)), "{expected:?}");
    assert!(expected.contains(&(OpenBracketAki::Half, OpenBracketAki::Half)), "{expected:?}");
  }

  #[test]
  fn body_text_marks_body_paragraphs_regardless_of_hanging_punctuation() {
    // 見出し → 本文 → リスト項目 → 引用 → コード → 定理（見出し段落と本文段落）。ぶら下げは既定（無効）のまま
    let source = "\\section{見出し}\n\n本文。\n\n\\begin{itemize}\n\\item{項目。}\n\\end{itemize}\n\n\\begin{quote}\n引用。\n\\end{quote}\n\n\\begin{code}\nx\n\\end{code}\n\n\\begin{theorem}\n定理。\n\\end{theorem}\n";

    let flags = paragraph_body_text_flags(&lower_source(&ReadStyle::default(), source));

    assert_eq!(flags, vec![false, true, true, true, false, false, true]);
  }

  #[test]
  fn theorem_body_paragraph_may_hang_punctuation() {
    // 定理の見出し段落は false、本文段落は true
    let flags =
      paragraph_hanging_flags(&lower_source(&style_with_hanging(), "\\begin{theorem}\n本文。\n\\end{theorem}\n"));

    assert_eq!(flags, vec![false, true]);
  }

  #[test]
  fn no_paragraph_hangs_when_the_style_is_off() {
    let flags = paragraph_hanging_flags(&lower_source(&ReadStyle::default(), "本文。\n"));

    assert_eq!(flags, vec![false]);
  }

  #[test]
  fn lower_space_becomes_horizontal_kern() {
    let style = ReadStyle::default();

    let result = lower_source(&style, r"\space{5pt}");

    let kern = inlines(&result)
      .find_map(|n| match n {
        InlineNode::Kern { length } => return Some(*length),
        _ => return None,
      })
      .expect("Kern が出力されるはず");
    assert!((kern.to_pt() - 5.0).abs() < f32::EPSILON, "{result:?}");
    assert_eq!(paragraph_layout(&result[0]).spacing_after, Length::ZERO);
  }

  #[test]
  fn horizontal_spaces_precede_the_indent_of_the_following_paragraph() {
    let mut style = ReadStyle::default();
    style.text.first_line_indent = Length::pt(10.0);

    let nodes = lower_source(&style, r"\space{5pt}\space{-2pt}body");

    assert_eq!(nodes.len(), 1);
    let paragraph = paragraph_layout(&nodes[0]);
    let [
      InlineNode::Kern { length: first },
      InlineNode::Kern { length: second },
      InlineNode::Kern { length: indent },
      InlineNode::Text(text, _),
    ] = paragraph.content.as_slice()
    else {
      panic!("水平アキ列・字下げ・本文の順に 1 段落へ入るはず: {nodes:?}");
    };
    assert_eq!((*first, *second, *indent), (Length::pt(5.0), Length::pt(-2.0), Length::pt(10.0)));
    assert_eq!(text, "body");
    assert_eq!(paragraph.spacing_after, style.text.paragraph_spacing);
  }

  #[test]
  fn horizontal_space_continues_across_sources_and_empty_lists() {
    let style = ReadStyle::default();
    let document = analyzed_sources(&[r"\space{5pt}", r"\begin{itemize}\end{itemize}body"]);

    let (nodes, _) = lower_body(&style, &document);

    assert_eq!(nodes.len(), 1);
    assert!(matches!(
      paragraph_layout(&nodes[0]).content.as_slice(),
      [InlineNode::Kern { length }, InlineNode::Text(text, _)] if *length == Length::pt(5.0) && text == "body"
    ));
  }

  #[test]
  fn horizontal_space_closes_before_a_vertical_block() {
    let style = ReadStyle::default();

    let nodes = lower_source(&style, r"\space{5pt}\pagebreak body");

    assert!(matches!(
      nodes.as_slice(),
      [
        LayoutNode::Paragraph(_),
        LayoutNode::PageBreak,
        LayoutNode::Paragraph(_)
      ]
    ));
    let paragraph = paragraph_layout(&nodes[0]);
    assert!(matches!(paragraph.content.as_slice(), [InlineNode::Kern { length }] if *length == Length::pt(5.0)));
    assert_eq!(paragraph.spacing_after, Length::ZERO);
  }

  #[test]
  fn zero_spacing_keeps_adjacent_paragraphs_separate() {
    let mut style = ReadStyle::default();
    style.text.paragraph_spacing = Length::ZERO;

    let nodes = lower_source(&style, "first\n\nsecond");

    assert_eq!(nodes.len(), 2);
    for (node, expected) in nodes.iter().zip(["first", "second"]) {
      let paragraph = paragraph_layout(node);
      assert!(matches!(paragraph.content.as_slice(), [InlineNode::Text(text, _)] if text == expected));
      assert_eq!(paragraph.spacing_after, Length::ZERO);
    }
  }

  #[test]
  fn lower_page_break() {
    let style = ReadStyle::default();

    let result = lower_source(&style, "\\pagebreak\n");

    assert_eq!(result.len(), 1);
    assert!(matches!(result[0], LayoutNode::PageBreak));
  }

  #[test]
  fn lower_math_block_wraps_with_vkerns_and_emits_no_line_break() {
    let style = ReadStyle::default();

    let out = lower_source(&style, "\\begin{equation}[numbered=false]\na\n\\end{equation}\n");

    assert_eq!(out.len(), 3, "Vkern + MathBlock + Vkern の 3 要素: {out:?}");
    assert!(matches!(out.first(), Some(LayoutNode::Vkern { .. })), "先頭は Vkern であるべき: {out:?}");
    assert!(matches!(out.get(1), Some(LayoutNode::MathBlock(_))), "中央は MathBlock であるべき: {out:?}");
    assert!(matches!(out.last(), Some(LayoutNode::Vkern { .. })), "末尾は Vkern であるべき: {out:?}");
    assert!(!inlines(&out).any(|n| matches!(n, InlineNode::LineBreak)), "LineBreak は出力されないはず: {out:?}");
  }

  #[test]
  fn lower_nodes_dispatches_each_variant_in_order() {
    let style = ReadStyle::default();

    let out = lower_source(&style, "\\section{H}\n\nP\n\n\\begin{itemize}\n\\item{L}\n\\end{itemize}\n\n\\pagebreak\n");

    let vbox_count = out.iter().filter(|n| matches!(n, LayoutNode::VBox { .. })).count();
    assert!(vbox_count >= 2, "見出しとリスト項目で VBox が複数出る: {out:?}");
    assert!(inlines(&out).any(|n| matches!(n, InlineNode::Text(t, _) if t == "P")), "段落 Text が出る: {out:?}");
    assert!(matches!(out.last(), Some(LayoutNode::PageBreak)), "末尾は PageBreak: {out:?}");
  }

  #[test]
  fn nested_heading_gets_sequential_anchor_index() {
    let style = ReadStyle::default();
    let analyzed = analyzed("\\section{Top1}\n\n\\begin{quote}\n\\section{Nested}\n\\end{quote}\n\n\\section{Top2}\n");

    let (layout, headings) = lower_body(&style, &analyzed);

    assert_eq!(headings.len(), 3, "見出しは 3 件記録されるはず: {headings:?}");
    let indices: Vec<usize> = headings.iter().map(|h| return h.index).collect();
    assert_eq!(indices, vec![0, 1, 2], "見出し index は文書順に連番のはず: {headings:?}");
    // 左辺（アンカー）は「レイアウト木を文書順に辿って現れた順」、右辺（見出し記録）は
    // 「`analyze` が facts に積んだ順」で、出所が独立している。集合一致では key の入れ替わりを
    // 検出できないため、ソートせず順序も含めて比較する。
    let anchor_keys = collect_heading_anchor_keys(&layout);
    assert_eq!(anchor_keys, indices, "アンカーの key は見出し記録の index と順序込みで一致するはず: {layout:?}");
  }

  /// レイアウトノード木から `AnchorId::Heading` の key（文書順インデックス）を集める
  fn collect_heading_anchor_keys(nodes: &[LayoutNode]) -> Vec<usize> {
    let mut keys = Vec::new();
    for node in nodes {
      match node {
        LayoutNode::Anchor(AnchorId::Heading(key)) => keys.push(key.index()),
        LayoutNode::VBox { children, .. } => {
          keys.extend(collect_heading_anchor_keys(children));
        },
        _ => {},
      }
    }
    return keys;
  }

  #[test]
  fn block_boundaries_use_no_bare_line_break() {
    let style = ReadStyle::default();

    let out =
      lower_source(&style, "\\section{Heading}\n\nPara\n\n\\begin{enumerate}\n\\item{Item}\n\\end{enumerate}\n");

    assert!(!contains_line_break(&out), "段落内 \\\\ 以外で LineBreak は出力されない: {out:?}");
  }

  #[test]
  fn footnote_indices_continue_across_sources() {
    let style = ReadStyle::default();
    let analyzed = analyzed_sources(&["one \\footnote{a}\n", "two \\footnote{b}\n"]);

    let (layout, _headings) = lower_body(&style, &analyzed);

    let indices: Vec<u32> = inlines(&layout)
      .filter_map(|n| match n {
        InlineNode::Footnote { index, .. } => return Some(*index),
        _ => return None,
      })
      .collect();
    assert_eq!(indices, vec![0, 1], "脚注の出現 index はソースを跨いで通し番号: {layout:?}");
  }

  #[test]
  fn labeled_display_math_emits_label_anchor() {
    let style = ReadStyle::default();

    let out = lower_source(&style, "\\begin{equation}[label=eq:foo]\na\n\\end{equation}\n");

    assert!(
      matches!(out.first(), Some(LayoutNode::Anchor(AnchorId::Label(l))) if l.as_str() == "eq:foo"),
      "先頭は Label アンカー: {out:?}"
    );
  }

  #[test]
  fn unlabeled_display_math_emits_no_anchor() {
    let style = ReadStyle::default();

    let out = lower_source(&style, "\\begin{equation}\na\n\\end{equation}\n");

    assert!(!out.iter().any(|n| matches!(n, LayoutNode::Anchor(_))), "アンカーは出ない: {out:?}");
  }

  #[test]
  fn display_math_row_label_anchors_are_reversed() {
    let style = ReadStyle::default();

    let out =
      lower_source(&style, "\\begin{align}\na &= b \\label{eq:first} \\\\\nc &= d \\label{eq:second}\n\\end{align}\n");

    let anchors: Vec<&str> = out
      .iter()
      .filter_map(|n| match n {
        LayoutNode::Anchor(AnchorId::Label(label)) => return Some(label.as_str()),
        _ => return None,
      })
      .collect();
    assert_eq!(anchors, vec!["eq:second", "eq:first"], "{out:?}");
    assert!(
      matches!(out.get(2), Some(LayoutNode::Vkern { .. })),
      "アンカー 2 個の直後からブロック本体が始まる: {out:?}"
    );
  }

  #[test]
  fn default_font_size_reflects_core_font_size() {
    let mut style = ReadStyle::default();
    style.text.font_size = Length::pt(18.0);

    let out = lower_source(&style, "x\n");

    let InlineNode::Text(_, text_style) = &paragraph_layout(&out[0]).content[0] else {
      panic!("先頭は Text であるべき: {out:?}");
    };
    assert_eq!(text_style.font_size, Length::pt(18.0));
  }

  #[test]
  fn numbering_continues_across_sources() {
    let style = ReadStyle::default();
    let analyzed = analyzed_sources(&["\\chapter{A}\n", "\\chapter{B}\n"]);

    let (_layout, headings) = lower_body(&style, &analyzed);

    assert_eq!(headings.len(), 2, "{headings:?}");
    assert_eq!(headings[0].number, "1", "1 ソース目の chapter は 1");
    assert_eq!(headings[1].number, "2", "2 ソース目の chapter は連番の 2: {headings:?}");
  }

  #[test]
  fn ref_resolves_across_sources() {
    fn contains_internal_link(nodes: &[LayoutNode], target: &str) -> bool {
      return nodes.iter().any(|n| match n {
        LayoutNode::Paragraph(paragraph) => return contains_internal_link_inline(&paragraph.content, target),
        LayoutNode::VBox { children, .. } => {
          return contains_internal_link(children, target);
        },
        _ => return false,
      });
    }

    /// [`contains_internal_link`] のインライン列側
    fn contains_internal_link_inline(nodes: &[InlineNode], target: &str) -> bool {
      return nodes.iter().any(|n| match n {
        InlineNode::Link {
          target: LinkTarget::Internal(t),
          ..
        } => return *t == AnchorId::Label(LabelId::new(target)),
        _ => return false,
      });
    }

    let style = ReadStyle::default();
    let analyzed = analyzed_sources(&["\\chapter[label=ch:intro]{Intro}\n", "\\ref{ch:intro}\n"]);

    let (layout, _headings) = lower_body(&style, &analyzed);

    assert!(contains_internal_link(&layout, "ch:intro"), "跨りの \\ref が解決されるはず: {layout:?}");
  }

  #[test]
  fn heading_number_uses_style_number_format() {
    let style = ReadStyle::default();
    let analyzed = analyzed("\\chapter{C}\n\n\\section{S}\n\n\\section{S2}\n");

    let (_layout, headings) = lower_body(&style, &analyzed);

    let numbers: Vec<&str> = headings.iter().map(|h| return h.number.as_str()).collect();
    assert_eq!(numbers, vec!["1", "1.1", "1.2"], "section は既定で \"{{appendix}}.{{chapter}}.{{n}}\"");
  }

  /// 本文の見出し記録の番号を文書順に並べる
  fn heading_numbers(document: &SemanticDocument) -> Vec<String> {
    let (_layout, headings) = lower_body(&ReadStyle::default(), document);
    return headings.into_iter().map(|h| return h.number).collect();
  }

  #[test]
  fn appendix_numbers_follow_chapters() {
    let analyzed = analyzed("\\chapter{C}\n\n\\section{S}\n\n\\appendix{X}\n\n\\section{T}\n\n\\appendix{Y}\n");

    assert_eq!(heading_numbers(&analyzed), vec!["1", "1.1", "A", "A.1", "B"]);
  }

  #[test]
  fn appendix_numbers_without_chapters() {
    let analyzed = analyzed("\\section{S}\n\n\\appendix{X}\n\n\\section{T}\n");

    assert_eq!(heading_numbers(&analyzed), vec!["1", "A", "A.1"]);
  }

  #[test]
  fn appendix_numbering_continues_across_sources() {
    let analyzed = analyzed_sources(&[
      "\\chapter{C}\n\n\\appendix{X}\n\n\\section{S}\n",
      "\\section{T}\n\n\\appendix{Y}\n\n\\section{U}\n",
    ]);

    assert_eq!(heading_numbers(&analyzed), vec!["1", "A", "A.1", "A.2", "B", "B.1"]);
  }

  #[test]
  fn heading_title_plain_resolves_embedded_ref() {
    let style = ReadStyle::default();
    let analyzed = analyzed("\\chapter[label=ch:intro]{Intro}\n\n\\section{見出し \\ref{ch:intro}}\n");

    let (_layout, headings) = lower_body(&style, &analyzed);

    assert_eq!(headings[1].title_plain, "見出し Chapter 1", "タイトル中の \\ref も表示文字列になる");
  }

  #[test]
  fn heading_title_plain_uses_generated_citation_display() {
    let style = ReadStyle::default();
    let analyzed = analyzed("\\section{結論 \\cite{kwan2014}}\n");
    let site = analyzed.citation_sites().next().expect("引用箇所が 1 件あるはず");
    let document =
      analyzed.with_generated_citations_for_test(vec![(site, vec![GeneratedInline::Text("[1]".to_string())])], None);
    let ctx = context(&style);

    let (_layout, headings) = lower_sources_with_headings(&ctx, &document).expect("テストが組む長さは値域内");

    assert_eq!(headings[0].title_plain, "結論 [1]", "{headings:?}");
  }

  #[test]
  fn heading_label_combines_number_and_title() {
    let record = |number: &str, title_plain: &str| {
      return HeadingRecord {
        node: None,
        index: 0,
        level: HeadingLevel::Section,
        number: number.to_string(),
        title_plain: title_plain.to_string(),
        toc_label: Vec::new(),
        header_title: Vec::new(),
        footer_title: Vec::new(),
        footnote_start: 0,
      };
    };
    assert_eq!(record("1.2", "Intro").label(), "1.2 Intro");
    assert_eq!(record("", "Intro").label(), "Intro");
    assert_eq!(record("1.2", "").label(), "1.2");
  }

  /// 1 本目のソースのトップレベル HIR ノードの ID を文書順に返す
  fn top_level_ids(document: &SemanticDocument) -> Vec<NodeId> {
    return document.hir().source_nodes()[0].iter().map(|node| return node.id).collect();
  }

  #[test]
  fn paragraph_carries_its_hir_node_id() {
    let document = analyzed("一段落目。\n\n二段落目。\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    let ids = top_level_ids(&document);
    assert_eq!(paragraph_origins(&nodes), vec![Some(ids[0]), Some(ids[1])]);
  }

  #[test]
  fn pending_space_merged_into_paragraph_keeps_paragraph_origin() {
    // 段落へ合流したアキはその段落を指し、ブロックの前で閉じたアキだけの段落は先頭の Space を指す
    let document = analyzed(r"\space{5pt}body\space{3pt}\space{4pt}\pagebreak tail");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    let hir = &document.hir().source_nodes()[0];
    let id_of = |pick: fn(&HirNodeKind) -> bool, nth: usize| {
      return hir.iter().filter(|node| return pick(&node.kind)).nth(nth).expect("ノードがあるはず").id;
    };
    let is_paragraph: fn(&HirNodeKind) -> bool = |kind| return matches!(kind, HirNodeKind::Paragraph(_));
    let is_space: fn(&HirNodeKind) -> bool = |kind| return matches!(kind, HirNodeKind::Space(_));
    assert_eq!(
      paragraph_origins(&nodes),
      vec![
        Some(id_of(is_paragraph, 0)),
        Some(id_of(is_space, 1)),
        Some(id_of(is_paragraph, 1))
      ]
    );
  }

  #[test]
  fn code_block_paragraph_points_at_the_code_environment() {
    let document = analyzed("\\begin{code}\nfn main() {}\n\\end{code}\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    assert_eq!(paragraph_origins(&nodes), vec![Some(top_level_ids(&document)[0])]);
  }

  #[test]
  fn heading_paragraph_points_at_the_heading() {
    let document = analyzed("\\section{見出し}\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    assert_eq!(paragraph_origins(&nodes), vec![Some(top_level_ids(&document)[0])]);
  }

  #[test]
  fn theorem_heading_points_at_the_theorem() {
    // 定理見出しの段落は定理環境を指し、本文の段落は自身を指す
    let document = analyzed("\\begin{theorem}\n本文。\n\\end{theorem}\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    let theorem = &document.hir().source_nodes()[0][0];
    let HirNodeKind::Theorem(body) = &theorem.kind else {
      panic!("定理が期待されます: {theorem:?}");
    };
    assert_eq!(paragraph_origins(&nodes), vec![Some(theorem.id), Some(body.body[0].id)]);
  }

  #[test]
  fn caption_paragraph_points_at_the_float() {
    let document = analyzed("\\begin{figure}\n\\image{a.png}\n\\caption{説明}\n\\end{figure}\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    assert_eq!(paragraph_origins(&nodes), vec![Some(top_level_ids(&document)[0])]);
  }

  #[test]
  fn list_marker_only_paragraph_points_at_the_item() {
    // 本体が段落で始まらない項目は、マーカーだけの段落を項目自身に帰属させる
    let document = analyzed("\\begin{itemize}\n\\item{\\begin{code}\nx\n\\end{code}}\n\\end{itemize}\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    let list = &document.hir().source_nodes()[0][0];
    let HirNodeKind::List(list) = &list.kind else {
      panic!("リストが期待されます: {list:?}");
    };
    let item = &list.items[0];
    assert_eq!(paragraph_origins(&nodes), vec![Some(item.id), Some(item.body[0].id)]);
  }

  /// 最初の画像ノードの起源を返す（`VBox` の中へも降りる）
  fn image_origin(nodes: &[LayoutNode]) -> Option<NodeId> {
    return nodes.iter().find_map(|node| match node {
      LayoutNode::Image(ImageLayout { origin, .. }) => return Some(*origin),
      LayoutNode::VBox { children, .. } => return image_origin(children),
      _ => return None,
    });
  }

  #[test]
  fn figure_image_points_at_the_image_command() {
    let document = analyzed("\\begin{figure}\n\\image{a.png}\n\\end{figure}\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    let figure = &document.hir().source_nodes()[0][0];
    let HirNodeKind::Figure(figure) = &figure.kind else {
      panic!("図が期待されます: {figure:?}");
    };
    assert_eq!(image_origin(&nodes), figure.images().next().map(|image| return image.site));
  }

  #[test]
  fn math_block_points_at_the_environment() {
    let document = analyzed("\\begin{equation}\nx\n\\end{equation}\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    let origin = nodes.iter().find_map(|node| match node {
      LayoutNode::MathBlock(block) => return Some(block.origin),
      _ => return None,
    });
    assert_eq!(origin, Some(top_level_ids(&document)[0]));
  }

  #[test]
  fn footnote_points_at_the_footnote_command() {
    let document = analyzed("本文\\footnote{注}。\n");

    let nodes = test_support::lower(&ReadStyle::default(), &document);

    let paragraph = &document.hir().source_nodes()[0][0];
    let HirNodeKind::Paragraph(hir_inlines) = &paragraph.kind else {
      panic!("段落が期待されます: {paragraph:?}");
    };
    let footnote_id = hir_inlines
      .iter()
      .find(|inline| return matches!(inline.kind, HirInlineKind::Footnote { .. }))
      .expect("脚注があるはず")
      .id;
    let origin = inlines(&nodes).find_map(|node| match node {
      InlineNode::Footnote { origin, .. } => return Some(*origin),
      _ => return None,
    });
    assert_eq!(origin, Some(footnote_id));
  }

  #[test]
  fn heading_records_carry_heading_node() {
    let document = analyzed("\\section{見出し}\n");

    let (_, headings) = lower_body(&ReadStyle::default(), &document);

    assert_eq!(
      headings.iter().map(|heading| return heading.node).collect::<Vec<_>>(),
      vec![Some(top_level_ids(&document)[0])]
    );
  }
}
