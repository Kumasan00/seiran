//! 計測 — テキスト・数式・約物を寸法確定済みの箱へ変換する仕組み
//!
//! 本文の入口は [`build_blocks`]（`LayoutNode` → [`Galley`] へブロックを積む）。生成コンテンツ（目次・索引・
//! 走り文）向けには [`Shaper`] と [`LineAccum`] と、インライン列を本文と同じ規則で自然幅の閉じた箱にする
//! [`inline_atom`] を出し、機能固有の入力型・並び順・区分は持たない。
//!
//! [`build_blocks`] は画像ブロックの描画寸法の確定も兼ねる（`typeset::image` の `ImageResources` /
//! `resolve_image_size` に依存し、推論した辺が長さの値域を超えたら失敗する）。段幅はこの入口が受け取る [`Galley`] の版面から読み、寸法を省略した画像と表の `Ratio` /
//! `Flex` 列はそこから囲む引用・リストの字下げを引いた利用幅（`boxes::usable_width`。配置の `break_pages` と同じ式）を
//! 基準にする。確定済みの寸法だけが `Block::Image` として下流へ渡る。
//! 段落は [`ParagraphLayout`] ごとに水平リストを計測して使える幅（段幅から字下げを引いた `boxes::usable_width`）で行分割し（左字下げまでずらした行を `Block::Paragraph` が持つ）、内容が空でも段落後の固定アキを残す。
//! 両端揃えの本文系段落は行末の句読点を右字下げと段の外の幅（版面の `right_clearance`）の範囲でぶら下げてよい。
//!
//! 子 module のうち `Measurer` の `impl` を続けるのは `text_run`（テキストのスクリプト分割・break 注入と、数式内の文章をその水平リストの自然幅で閉じた箱に並べる処理）と
//! `math`（数式エンジン — インライン・ディスプレイ数式の段・アキ・分割候補の組み立てと、構造ごとの計測・配置）と
//! `table`（表エンジン。後述）の 3 つ。`shaping` はシェーピングの部品 [`Shaper`] とシェーピング結果
//! `ShapedRun`（グリフ列 + 確定寸法）を持ち、**箱の寸法を求める処理はここ 1 箇所**。`script`（スクリプト分類と
//! フォント種別の解決）と `yakumono`（和文約物のクラスと前後アキ）は `text_run` とこの module 本体の両方が、
//! `break_opportunities`（分割機会）は `text_run` が使う規則。`hyphenation`（欧文語中の分割点）は
//! `break_opportunities` が使い、言語の解決（`build_blocks`）だけこの module 本体も使う。`composed_line` は
//! 生成コンテンツと表のセルが使う 1 行組み立ての仕組み（[`LineAccum`] / [`inline_atom`] と自然幅の 1 行）。`quantity` は数値・単位・量（`\num` / `\unit` / `\qty`）の閉じた箱を本文・数式の
//! 両方へ組む `Measurer` の `impl`。`table`（表エンジン — 列幅の決定・セルの組版と計測・
//! `auto` 以外の列のセルの折り返し・行断片の生成）も `Measurer` の `impl` を続け、セルの折り返しには
//! 本文の段落と同じ行分割（`break_lines`。`boxing` の非公開 module）を使う。`hlist` は本文・脚注本文・表のセルの水平リストの
//! 積み場所で、run をまたぐ境界（和文 run の端の約物と、数式・欧文・別スタイル・コード・別の和文 run との間）の
//! 約物アキと、run 境界の和欧文間アキを解決する。この module 本体は縦リストの走査
//! （`LayoutNode` → `Block`・`Atom` 化）と、和欧文間アキ・約物境界のアキの規則（`Glue` の値として返す）と
//! 伸縮率の定数を持つ。`subfigures`（副図の並び — 枠の幅・画像の寸法・副キャプションの行分割・行内の揃えを並びの
//! 局所座標で確定する）は `BlockBuilder` の `impl` を続ける。

mod break_lines;
mod break_opportunities;
mod composed_line;
mod hlist;
mod hyphenation;
mod math;
mod quantity;
mod script;
mod shaping;
mod subfigures;
mod table;
mod text_run;
mod yakumono;

use std::borrow::Cow;

use break_lines::AdjustmentOrder;
pub(super) use composed_line::{LineAccum, compose_left_line, inline_atom, row_width};
use hlist::HList;
use hyphenation::Lang;
pub(super) use math::{FENCE_DIVIDER, RADICAL_SIGN};
pub(super) use quantity::quantity_font_type;
pub(super) use script::char_font_type;
pub(super) use shaping::Shaper;
use tracing::debug;

use crate::{
  document::{NodeId, TextAlignment},
  length::{Length, LengthOverflow},
  style::OpenBracketAki,
  typeset::{
    boxes::{self, Align, Block, FootnoteBody, Galley, GlueKind, HBox, HBoxContent, HItem, Line, PlacedHBox},
    error::ElementOverflow,
    font::FontSystem,
    glyph_issues::{Generated, GlyphIssues, GlyphOrigin},
    image::{ImageResources, resolve_image_size},
    lowering::{ImageLayout, InlineNode, LayoutNode, ParagraphLayout, TextStyle},
  },
};

/// 和文字間の伸長能力（フォントサイズに対する倍率）
const CJK_STRETCH_RATIO: f32 = 0.05;

/// 和欧文間アキ（四分アキ）の自然幅（フォントサイズに対する倍率）
const JA_LATIN_AKI_RATIO: f32 = 0.25;

/// 和欧文間アキの伸長能力（フォントサイズに対する倍率）
const JA_LATIN_AKI_STRETCH_RATIO: f32 = 0.05;

/// テキスト中の改行を空白 1 個へ畳む。
///
/// ソース上の改行は語の区切りであって行分割の指示ではないため、シェーピング前に空白へ均す。
fn fold_newlines(text: &str) -> Cow<'_, str> {
  if text.contains('\n') {
    return Cow::Owned(text.replace('\n', " "));
  }
  return Cow::Borrowed(text);
}

/// [`build_blocks`] の入力 — 文書全体で固定の資源と設定。
pub(super) struct BlockBuildInputs<'a> {
  /// シェイプ・メトリクス取得の窓口
  pub(super) fonts: &'a FontSystem,
  /// 組めなかった字の収集器（組版全体で共有）
  pub(super) issues: &'a GlyphIssues,
  /// 要素に帰属しない段落（`ParagraphLayout::origin` が `None`）を生成した内容の種類
  pub(super) generated: Generated,
  /// 読込済みの画像資源（自然寸法の参照元）
  pub(super) images: &'a ImageResources,
  /// 既定のフォントサイズ
  pub(super) default_font_size: Length,
  /// 行送りに掛ける倍率
  pub(super) line_height_factor: f32,
  /// 欧文ハイフネーションの言語（`None` ならハイフネーションなし）
  pub(super) language: Option<&'a str>,
  /// JIS X 4051 のアキ調整（和文約物アキ・和欧文間アキ）を行うか
  pub(super) punctuation_spacing: bool,
  /// 最上位の縦リストの段落の揃え（`[text].alignment`）
  pub(super) alignment: TextAlignment,
  /// 伸縮字形の縦の大きさの上限（本文領域の高さ）
  pub(super) stretch_limit: Length,
}

/// レイアウトノードを計測済みのブロック列に変換し、`galley` へ積む
///
/// 段幅は `galley` の版面の 1 段の幅で、寸法を省略した画像と表の `Ratio` / `Flex` 列の基準の利用幅は、ここから字下げを引く。
///
/// # Errors
///
/// 行送りの計算が長さの値域を超えたら、その要素を [`ElementOverflow`] で返す。
pub(super) fn build_blocks(
  layout_nodes: Vec<LayoutNode>,
  inputs: &BlockBuildInputs<'_>,
  galley: &mut Galley,
) -> Result<(), ElementOverflow> {
  let hyphenation = hyphenation::resolve(inputs.language);
  let mut builder = BlockBuilder {
    measurer: Measurer::new(
      Shaper::new(inputs.fonts, inputs.issues, GlyphOrigin::Generated(inputs.generated)),
      inputs.default_font_size,
      inputs.line_height_factor,
      hyphenation,
      inputs.punctuation_spacing,
      inputs.stretch_limit,
      galley.column_width(),
    ),
    images: inputs.images,
    column_width: galley.column_width(),
    right_clearance: galley.right_clearance(),
  };
  let mut blocks: Vec<Block> = Vec::new();
  builder.walk_vertical(layout_nodes, &mut blocks, Length::ZERO, Length::ZERO, inputs.alignment)?;
  let image_count: usize = blocks
    .iter()
    .map(|block| match block {
      Block::Image { .. } => return 1,
      Block::Subfigures { grid, .. } => return grid.images.len(),
      _ => return 0,
    })
    .sum();
  debug!(block_count = blocks.len(), image_count, "built the blocks");
  galley.extend(blocks);
  return Ok(());
}

/// 縦リストの走査で使う状態 — 計測器と、画像寸法の確定に要る資源。
struct BlockBuilder<'a> {
  /// シェーピング・計測の状態
  measurer: Measurer<'a>,
  /// 読込済みの画像資源（自然寸法の参照元）
  images: &'a ImageResources,
  /// この縦リストを組む段の幅
  column_width: Length,
  /// 段の右端の外で、どの段に着地しても隣の段・用紙端に届かない幅（句読点をぶら下げてよい幅の、字下げ以外の分）
  right_clearance: Length,
}

impl BlockBuilder<'_> {
  /// 縦リストを走査してブロック列を構築する（`VBox` に再帰適用）
  fn walk_vertical(
    &mut self,
    nodes: Vec<LayoutNode>,
    blocks: &mut Vec<Block>,
    indent: Length,
    right_indent: Length,
    alignment: TextAlignment,
  ) -> Result<(), ElementOverflow> {
    for node in nodes {
      match node {
        LayoutNode::Paragraph(paragraph) => {
          let spacing = paragraph.spacing_after;
          if let Some(block) = self.build_paragraph(paragraph, indent, right_indent, alignment)? {
            blocks.push(block);
          }
          if spacing != Length::ZERO {
            blocks.push(Block::fixed_space(spacing));
          }
        },
        LayoutNode::Anchor(id) => {
          blocks.push(Block::Anchor(id));
        },
        LayoutNode::VBox {
          children,
          margin_bottom,
          indent: vbox_indent,
          right_indent: vbox_right_indent,
          alignment: vbox_alignment,
        } => {
          // VBox は副縦リスト: 中の画像・キャプション・ネストリストがそれぞれ独立 Block になる。
          let child_indent =
            indent.try_add(vbox_indent).map_err(|LengthOverflow| return ElementOverflow { origin: None })?;
          let child_right_indent = right_indent
            .try_add(vbox_right_indent)
            .map_err(|LengthOverflow| return ElementOverflow { origin: None })?;
          let child_alignment = vbox_alignment.unwrap_or(alignment);
          self.walk_vertical(children, blocks, child_indent, child_right_indent, child_alignment)?;
          let natural = margin_bottom;
          // ブロック間アキ（`VBox::margin_bottom`）の伸長能力は自然値と同じ
          blocks.push(Block::stretchable_space(natural, natural));
        },
        LayoutNode::Vkern { length } => {
          blocks.push(Block::fixed_space(length));
        },
        LayoutNode::Image(image) => {
          // 字下げが段の幅を使い切ると利用幅は 0 で、そこから広げると 0×0 の画像になって消える。段の幅（検証済みで正）を
          // 基準にして描画矩形を正に保ち、字下げからのはみ出しとして記録させる
          let available = boxes::usable_width(self.column_width, indent, right_indent).map_err(|LengthOverflow| {
            return ElementOverflow {
              origin: Some(image.origin),
            };
          })?;
          let basis = if available > Length::ZERO {
            available
          } else {
            self.column_width
          };
          let (width, height) = self.resolve_image(&image, basis)?;
          let ImageLayout {
            origin,
            path,
            page_index,
            target_dpi,
            ..
          } = image;
          blocks.push(Block::Image {
            origin,
            path,
            page_index,
            width,
            height,
            target_dpi,
            indent,
            right_indent,
            align: Align::from(alignment),
          });
        },
        LayoutNode::Subfigures(grid) => {
          blocks.push(self.build_subfigures(grid, indent, right_indent)?);
        },
        LayoutNode::Table(table) => {
          let available = boxes::usable_width(self.column_width, indent, right_indent).map_err(|LengthOverflow| {
            return ElementOverflow {
              origin: Some(table.origin),
            };
          })?;
          blocks.push(Block::Table {
            table: self.measurer.build_table(table, available)?,
            indent,
            right_indent,
            align: Align::from(alignment),
          });
        },
        LayoutNode::MathBlock(block) => {
          let origin = block.origin;
          let math = self.measurer.within(origin, |measurer| {
            return measurer.build_math_block(block, indent, right_indent).map_err(|LengthOverflow| {
              return ElementOverflow {
                origin: Some(origin),
              };
            });
          })?;
          blocks.push(math);
        },
        LayoutNode::PageBreak => {
          blocks.push(Block::PageBreak);
        },
        // keep-with-next（見出しの直後・図表の本体とキャプションの間の分割禁止）: 直前ブロックと直後ブロックの間の改ページを禁止する
        LayoutNode::KeepWithNext => {
          blocks.push(Block::KeepWithNext);
        },
      }
    }
    return Ok(());
  }

  /// 画像 `image` の描画寸法を、省略した辺を基準幅 `basis` と縦横比から埋めて確定する
  ///
  /// # Errors
  ///
  /// 推論した辺が長さの値域を超えたら、`\image` を起点に [`ElementOverflow`] で返す。
  fn resolve_image(&self, image: &ImageLayout, basis: Length) -> Result<(Length, Length), ElementOverflow> {
    return resolve_image_size(self.images, &image.path, image.page_index, image.width, image.height, basis).map_err(
      |LengthOverflow| {
        return ElementOverflow {
          origin: Some(image.origin),
        };
      },
    );
  }

  /// 段落を計測する。計測後の水平リストが空なら本文ブロックを作らない
  ///
  /// # Errors
  ///
  /// 段落の計測か行送りの計算が長さの値域を超えたら、段落の起点を [`ElementOverflow`] で返す。
  fn build_paragraph(
    &mut self,
    paragraph: ParagraphLayout,
    indent: Length,
    right_indent: Length,
    alignment: TextAlignment,
  ) -> Result<Option<Block>, ElementOverflow> {
    let collect = |measurer: &mut Measurer<'_>| -> Result<HList, ElementOverflow> {
      let mut list = HList::default();
      for inline in paragraph.content {
        measurer.collect_inline(inline, &mut list)?;
      }
      return Ok(list);
    };
    // 要素に帰属しない段落は、組み始めの起点（生成した内容の種類）のまま組む
    let list = match paragraph.origin {
      Some(origin) => self.measurer.within(origin, collect),
      None => collect(&mut self.measurer),
    };
    let list = list?;
    if list.is_empty() {
      return Ok(None);
    }
    let items = drop_glue_after_leading_kerns(list.into_items());
    let dominant_font_size = max_font_size_in_items(&items).unwrap_or(self.measurer.default_font_size);
    let leading =
      dominant_font_size
        .try_scale(f64::from(self.measurer.line_height_factor))
        .map_err(|LengthOverflow| {
          return ElementOverflow {
            origin: paragraph.origin,
          };
        })?;
    let overflow = |LengthOverflow| {
      return ElementOverflow {
        origin: paragraph.origin,
      };
    };
    let hang_room = if paragraph.hanging_punctuation && alignment == TextAlignment::Justify {
      right_indent.try_add(self.right_clearance).map_err(overflow)?
    } else {
      Length::ZERO
    };
    // 種類ごとの順位は約物アキ調整（約物・和欧文間のアキの種類分け）を前提にする
    let order = if self.measurer.punctuation_spacing {
      AdjustmentOrder::ByKind
    } else {
      AdjustmentOrder::Uniform
    };
    let lines = break_paragraph(
      &items,
      self.column_width,
      indent,
      right_indent,
      alignment,
      hang_room,
      order,
      paragraph.open_bracket_paragraph_start,
      paragraph.open_bracket_line_start,
      paragraph.body_text.then_some(dominant_font_size),
    )
    .map_err(overflow)?;
    return Ok(Some(Block::Paragraph {
      origin: paragraph.origin,
      lines,
      leading,
    }));
  }
}

/// 段落を段幅・インデント・揃えに従って行に割り、左インデントまで加えた行列を返す。
///
/// `hang_room` は両端揃えの行末の句読点を利用幅の外へぶら下げてよい幅（0 ならぶら下げない）。`order` は両端揃えの行の
/// 伸縮を配る順序。`paragraph_start` / `line_start` は段落先頭 / それ以外の行頭の始め括弧の前アキ。`last_line_em` は
/// 両端揃えの段落末尾の行の短さを測る em（`None` なら測らない）。
/// 揃えのずらしは行分割が利用可能幅の中で済ませる。段オフセットは段をまたぐと行ごとに変わるため、
/// ここでは足さず着地段が決まってから足す。
///
/// # Errors
///
/// 利用幅・行の幅の計算が長さの値域を超えたら [`LengthOverflow`]。
#[expect(
  clippy::too_many_arguments,
  reason = "段落 1 つの組み方を決める互いに独立な値で、束ねても守る不変条件が無い"
)]
fn break_paragraph(
  items: &[HItem],
  column_width: Length,
  indent: Length,
  right_indent: Length,
  alignment: TextAlignment,
  hang_room: Length,
  order: AdjustmentOrder,
  paragraph_start: OpenBracketAki,
  line_start: OpenBracketAki,
  last_line_em: Option<Length>,
) -> Result<Vec<Line>, LengthOverflow> {
  let available = boxes::usable_width(column_width, indent, right_indent)?;
  let mut lines =
    break_lines::break_lines(items, available, alignment, hang_room, order, paragraph_start, line_start, last_line_em)?;
  for line in &mut lines {
    line.shift_x(indent)?;
  }
  return Ok(lines);
}

/// 段落の先頭の固定カーン（字下げ・明示アキ）と幅 0 の運搬マーカーに続く breakable glue を除く
///
/// 行頭の breakable glue は行分割が落とすが、行分割は先頭のカーンの後ろを行頭と見ない。段落先頭の空白（全角空白を含む）を
/// 字下げの有無によらず落とすため、カーンの後ろの分をここで除く。
fn drop_glue_after_leading_kerns(mut items: Vec<HItem>) -> Vec<HItem> {
  let mut index = 0;
  while let Some(item) = items.get(index) {
    match item {
      HItem::Glue {
        breakable: true, ..
      } => {
        items.remove(index);
      },
      HItem::Kern(_) | HItem::LinkStart(_) | HItem::LinkEnd | HItem::IndexMark(_) | HItem::Footnote(_) => index += 1,
      _ => break,
    }
  }
  return items;
}

/// 段落構築のポリシーを持つ計測器
struct Measurer<'a> {
  /// シェーピングの部品（[`FontSystem`] と再利用バッファ）
  shaper: Shaper<'a>,
  /// 既定のフォントサイズ
  default_font_size: Length,
  /// 行送りに掛ける倍率
  line_height_factor: f32,
  /// 欧文ハイフネーション言語。`None` ならハイフネーションなし
  hyphenation: Option<Lang>,
  /// JIS X 4051 のアキ調整（和文約物アキ・和欧文間アキ）を行うか
  punctuation_spacing: bool,
  /// 伸縮字形の縦の大きさの上限（本文領域の高さ）
  stretch_limit: Length,
  /// 脚注本体を行分割する幅（区画の 1 段の幅）
  footnote_width: Length,
}

impl<'a> Measurer<'a> {
  /// シェーピングの部品 `shaper` とポリシーから新しい `Measurer` を生成する
  fn new(
    shaper: Shaper<'a>,
    default_font_size: Length,
    line_height_factor: f32,
    hyphenation: Option<Lang>,
    punctuation_spacing: bool,
    stretch_limit: Length,
    footnote_width: Length,
  ) -> Self {
    return Measurer {
      shaper,
      default_font_size,
      line_height_factor,
      hyphenation,
      punctuation_spacing,
      stretch_limit,
      footnote_width,
    };
  }

  /// いま組んでいる要素（生成内容なら `None`）で長さが溢れたことを表す
  fn overflow(&self) -> ElementOverflow {
    return ElementOverflow {
      origin: self.shaper.current_element(),
    };
  }

  /// 要素 `origin` の中身を `build` で組む（その間に組めなかった字は `origin` に帰属させ、組み終えたら起点を戻す）
  fn within<R>(&mut self, origin: NodeId, build: impl FnOnce(&mut Self) -> R) -> R {
    let previous = self.shaper.set_origin(GlyphOrigin::Element(origin));
    let built = build(self);
    self.shaper.set_origin(previous);
    return built;
  }

  /// インライン要素を水平リストへ変換して `out` に追加する
  ///
  /// # Errors
  ///
  /// 計測した寸法が長さの値域を超えたら、いま組んでいる要素（脚注の中なら脚注、無ければ段落）を [`ElementOverflow`] で返す。
  fn collect_inline(&mut self, node: InlineNode, out: &mut HList) -> Result<(), ElementOverflow> {
    match node {
      InlineNode::Text(text, style) => {
        self.push_text_items(&text, style, out).map_err(|LengthOverflow| {
          return self.overflow();
        })?;
      },
      // コード: `text_box` で閉じた箱にするので空白は glue にならない。端は文字を持たない箱なので和欧文間アキも受けない
      InlineNode::TextAtom(text, style) => {
        out.push_box(self.text_atom(&text, style).map_err(|LengthOverflow| {
          return self.overflow();
        })?);
      },
      InlineNode::Kern { length } => {
        out.push_absorbing(HItem::Kern(length));
      },
      InlineNode::LineBreak => {
        out.push_absorbing(HItem::ForcedBreak);
      },
      // 脚注マーカーは直前の字に付ける — 約物アキはマーカーの後ろに入り、アキの分割点で字から離れない
      InlineNode::Raise {
        offset,
        text,
        style,
      } => {
        out.push_marker(HItem::Box(self.text_box(&text, style, offset).map_err(|LengthOverflow| {
          return self.overflow();
        })?));
      },
      InlineNode::Math(formula) => {
        self.push_inline_math(&formula, out).map_err(|LengthOverflow| {
          return self.overflow();
        })?;
      },
      InlineNode::Quantity { pieces, style } => {
        self.push_quantity(&pieces, style, out).map_err(|LengthOverflow| {
          return self.overflow();
        })?;
      },
      // 直前の Penalty が分割機会になり、折り返し時は QED マークだけが次行へ運ばれる
      InlineNode::FlushRight(text, style) => {
        let flush_box = self.text_box(&text, style, Length::ZERO).map_err(|LengthOverflow| {
          return self.overflow();
        })?;
        out.push_absorbing(HItem::Penalty { value: 0 });
        out.push_absorbing(HItem::FlushRight(flush_box));
      },
      InlineNode::Link { target, children } => {
        out.push_marker(HItem::LinkStart(target));
        for child in children {
          self.collect_inline(child, out)?;
        }
        out.push_marker(HItem::LinkEnd);
      },
      // 本文中の上付きマーカーは lowering がこの variant の手前に別ノードとして発行済み
      InlineNode::Footnote {
        origin,
        number,
        index,
        body,
      } => {
        let items = self.within(origin, |measurer| -> Result<Vec<HItem>, ElementOverflow> {
          let mut body_list = HList::default();
          for child in body {
            measurer.collect_inline(child, &mut body_list)?;
          }
          return Ok(body_list.into_items());
        })?;
        let dominant_font_size = max_font_size_in_items(&items).unwrap_or(self.default_font_size);
        let leading = dominant_font_size.try_scale(f64::from(self.line_height_factor)).map_err(|LengthOverflow| {
          return ElementOverflow {
            origin: Some(origin),
          };
        })?;
        let lines = break_lines::break_lines(
          &items,
          self.footnote_width,
          TextAlignment::Left,
          Length::ZERO,
          AdjustmentOrder::Uniform,
          OpenBracketAki::None,
          OpenBracketAki::None,
          None,
        )
        .map_err(|LengthOverflow| {
          return ElementOverflow {
            origin: Some(origin),
          };
        })?;
        out.push_marker(HItem::Footnote(FootnoteBody {
          origin,
          number,
          index,
          lines,
          leading,
        }));
      },
      InlineNode::IndexMark(term) => {
        out.push_marker(HItem::IndexMark(term));
      },
    }
    return Ok(());
  }

  /// テキスト 1 塊を閉じた箱（Atom）にする
  ///
  /// 空文字列（コードの空行）でも、同じ書体・サイズの空セグメント（高さ・深さはフォントの
  /// ascender / descender から決まる）を測って 1 行ぶんの高さ・深さを持たせる。
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  fn text_atom(&mut self, text: &str, style: TextStyle) -> Result<HBox, LengthOverflow> {
    let is_empty = text.is_empty();
    let mut atom = self.text_box(text, style, Length::ZERO)?;
    if is_empty {
      let font_type = script::resolve_font_type(style.typeface, script::ScriptCategory::Latin);
      let strut = self.shaper.shape_segment("", font_type, style.font_size, None, None)?;
      atom.height = strut.height();
      atom.depth = strut.depth();
    }
    return Ok(atom);
  }

  /// テキストを縦に `dy` ずらして閉じた箱（Atom）にする
  ///
  /// 幅は送り幅の和、高さ・深さは字の箱から決める。
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  fn text_box(&mut self, text: &str, style: TextStyle, dy: Length) -> Result<HBox, LengthOverflow> {
    let mut placed: Vec<PlacedHBox> = Vec::new();
    let mut dx = Length::ZERO;
    for hbox in self.shaper.shape_text(text, style)? {
      let width = hbox.width;
      placed.push(PlacedHBox { hbox, dx, dy });
      dx = dx.try_add(width)?;
    }
    let mut atom = HBox::atom(placed)?;
    atom.width = dx;
    return Ok(atom);
  }
}

/// アイテム列に含まれるテキストの最大フォントサイズを返す（テキストがなければ `None`）
fn max_font_size_in_items(items: &[HItem]) -> Option<Length> {
  return items
    .iter()
    .filter_map(|item| match item {
      HItem::Box(hbox) | HItem::Comma(hbox) | HItem::OpenBracket { hbox, .. } | HItem::FlushRight(hbox) => {
        return max_font_size_in_content(&hbox.content);
      },
      // グリフを内包しないアイテムはフォントサイズを持たない。`Discretionary` のハイフン箱と
      // `Footnote` の本体は支配的サイズには数えない（行送りは本文側で決まる）。
      HItem::Glue { .. }
      | HItem::Kern(_)
      | HItem::MathBreak { .. }
      | HItem::Penalty { .. }
      | HItem::Discretionary { .. }
      | HItem::ForcedBreak
      | HItem::LinkStart(_)
      | HItem::LinkEnd
      | HItem::Footnote(_)
      | HItem::IndexMark(_) => return None,
    })
    .reduce(Length::max);
}

/// ボックス内容に含まれるテキストの最大フォントサイズを返す
fn max_font_size_in_content(content: &HBoxContent) -> Option<Length> {
  return match content {
    HBoxContent::Glyphs(run) => Some(run.font_size),
    HBoxContent::Atom(children) => children
      .iter()
      .filter_map(|child| return max_font_size_in_content(&child.hbox.content))
      .reduce(Length::max),
    HBoxContent::Rule { .. } => None,
  };
}

/// `length` の `ratio` 倍（`ratio` の絶対値は 1 未満）
///
/// em に対する約物・アキの比のように 1 未満の倍率は、値域内の長さを縮めるだけなので溢れない。
fn fraction_of(length: Length, ratio: f32) -> Length {
  debug_assert!(ratio.abs() < 1.0, "a ratio {ratio} of 1 or more can overflow, so it is checked with try_scale");
  return length
    .try_scale(f64::from(ratio))
    .expect("the ratio's magnitude is below 1, so the product with an in-range length stays in range");
}

/// 伸縮アキの値（`HItem::Glue` になる前の形）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Glue {
  /// 自然幅
  natural: Length,
  /// 伸長能力
  stretch: Length,
  /// 収縮能力
  shrink: Length,
  /// 行分割の候補点になるか
  breakable: bool,
  /// glue を生んだ規則
  kind: GlueKind,
}

impl Glue {
  /// 水平リストのアイテムにする
  fn into_item(self) -> HItem {
    return HItem::Glue {
      natural: self.natural,
      stretch: self.stretch,
      shrink: self.shrink,
      breakable: self.breakable,
      kind: self.kind,
    };
  }
}

/// 和欧文間アキ（四分アキ）の glue を作る（JIS X 4051）
fn ja_latin_aki(font_size: Length) -> Glue {
  return Glue {
    natural: fraction_of(font_size, JA_LATIN_AKI_RATIO),
    stretch: fraction_of(font_size, JA_LATIN_AKI_STRETCH_RATIO),
    shrink: Length::ZERO,
    breakable: false,
    kind: GlueKind::JaLatinAki,
  };
}

/// 和文字間の分割可能位置に置く幅 0・微小伸長の glue を作る
fn cjk_stretch_glue(em: Length) -> Glue {
  return Glue {
    natural: Length::ZERO,
    stretch: fraction_of(em, CJK_STRETCH_RATIO),
    shrink: Length::ZERO,
    breakable: true,
    kind: GlueKind::InterCharacter,
  };
}

/// 和文文字と欧文文字が直接隣接する境界か（四分アキ挿入の判定）
fn is_ja_latin_letter_boundary(
  left_category: script::ScriptCategory,
  left_char: char,
  right_category: script::ScriptCategory,
  right_char: char,
) -> bool {
  return left_category != right_category && left_char.is_alphanumeric() && right_char.is_alphanumeric();
}

/// 隣接する実効約物クラス対（`left` → `right`）の境界に挿む glue を決める
fn boundary_glue(
  left: yakumono::YakumonoClass,
  right: yakumono::YakumonoClass,
  em: Length,
  breakable: bool,
) -> Option<Glue> {
  use yakumono::YakumonoClass::Normal;

  if left != Normal || right != Normal {
    return yakumono::gap(left, right).map(|aki| {
      return Glue {
        natural: fraction_of(em, aki.natural_em),
        stretch: Length::ZERO,
        shrink: fraction_of(em, aki.shrink_em),
        breakable,
        kind: aki.kind,
      };
    });
  }
  if breakable {
    return Some(cjk_stretch_glue(em));
  }
  return None;
}

#[cfg(test)]
mod boundary_glue_tests {
  use super::{
    CJK_STRETCH_RATIO, Glue, boundary_glue, cjk_stretch_glue,
    yakumono::YakumonoClass::{Close, Comma, FullStop, MiddleDot, Normal, Open},
  };
  use crate::{
    length::Length,
    typeset::boxes::{GlueKind, HItem},
  };

  const EM: Length = Length::from_sp(10 * 65536);

  #[test]
  fn punctuation_boundary_carries_nibu_natural_and_shrink_no_stretch() {
    let front = boundary_glue(Normal, Open, EM, true);
    let back = boundary_glue(Close, Normal, EM, true);

    let nibu = Glue {
      natural: Length::pt(5.0),
      stretch: Length::ZERO,
      shrink: Length::pt(5.0),
      breakable: true,
      kind: GlueKind::PunctuationAki,
    };
    assert_eq!(front, Some(nibu), "前アキ二分・詰め代二分・伸長なし");
    assert_eq!(back, Some(nibu), "後アキ二分・詰め代二分・伸長なし");
  }

  #[test]
  fn each_glue_rule_names_its_kind() {
    let kind = |left, right| return boundary_glue(left, right, EM, true).map(|glue| return glue.kind);

    assert_eq!(kind(Normal, Open), Some(GlueKind::PunctuationAki), "kanji「");
    assert_eq!(kind(Comma, Normal), Some(GlueKind::PunctuationAki), "、kanji");
    assert_eq!(kind(Normal, MiddleDot), Some(GlueKind::MiddleDotAki), "kanji・");
    assert_eq!(kind(FullStop, MiddleDot), Some(GlueKind::MiddleDotAki), "。・");
    assert_eq!(kind(Normal, Normal), Some(GlueKind::InterCharacter), "kanji kanji");
  }

  #[test]
  fn full_stop_boundary_keeps_its_aki_unshrinkable() {
    assert_eq!(
      boundary_glue(FullStop, Normal, EM, true),
      Some(Glue {
        natural: Length::pt(5.0),
        stretch: Length::ZERO,
        shrink: Length::ZERO,
        breakable: true,
        kind: GlueKind::PunctuationAki,
      })
    );
  }

  #[test]
  fn consecutive_punctuation_has_no_glue() {
    assert_eq!(boundary_glue(Comma, Close, EM, true), None);
  }

  #[test]
  fn breakable_flag_propagates_to_punctuation_glue() {
    assert_eq!(
      boundary_glue(Normal, Open, EM, false),
      Some(Glue {
        natural: Length::pt(5.0),
        stretch: Length::ZERO,
        shrink: Length::pt(5.0),
        breakable: false,
        kind: GlueKind::PunctuationAki,
      })
    );
  }

  #[test]
  fn normal_pair_gets_cjk_stretch_only_at_break_points() {
    let at_break = boundary_glue(Normal, Normal, EM, true);
    let no_break = boundary_glue(Normal, Normal, EM, false);

    assert_eq!(
      at_break,
      Some(Glue {
        natural: Length::ZERO,
        stretch: EM * CJK_STRETCH_RATIO,
        shrink: Length::ZERO,
        breakable: true,
        kind: GlueKind::InterCharacter,
      })
    );
    assert_eq!(no_break, None);
  }

  #[test]
  fn into_item_maps_every_field_to_the_glue_variant() {
    let glue = cjk_stretch_glue(EM);

    let HItem::Glue {
      natural,
      stretch,
      shrink,
      breakable,
      kind,
    } = glue.into_item()
    else {
      panic!("Glue バリアントになるはず");
    };
    assert_eq!(
      (natural, stretch, shrink, breakable, kind),
      (glue.natural, glue.stretch, glue.shrink, glue.breakable, glue.kind)
    );
  }
}

#[cfg(test)]
mod ja_latin_aki_tests {
  use super::{
    JA_LATIN_AKI_RATIO, JA_LATIN_AKI_STRETCH_RATIO, is_ja_latin_letter_boundary, ja_latin_aki,
    script::ScriptCategory::{Japanese, Latin},
  };
  use crate::{length::Length, typeset::boxes::GlueKind};
  const EM: Length = Length::from_sp(10 * 65536);

  #[test]
  fn aki_is_quarter_em_stretch_only_and_non_breakable() {
    let aki = ja_latin_aki(EM);

    assert_eq!(aki.natural, EM * JA_LATIN_AKI_RATIO, "四分 = 0.25em");
    assert_eq!(aki.stretch, EM * JA_LATIN_AKI_STRETCH_RATIO, "微小伸長");
    assert_eq!(aki.shrink, Length::ZERO, "収縮なし");
    assert!(!aki.breakable, "分割不可（境界に分割点を作らない）");
    assert_eq!(aki.kind, GlueKind::JaLatinAki);
  }

  #[test]
  fn boundary_true_between_letters_and_digits_both_directions() {
    assert!(is_ja_latin_letter_boundary(Japanese, '文', Latin, 'a'), "文→a");
    assert!(is_ja_latin_letter_boundary(Latin, 'c', Japanese, '和'), "c→和");
    assert!(is_ja_latin_letter_boundary(Japanese, '語', Latin, '1'), "語→1（数字）");
    assert!(is_ja_latin_letter_boundary(Latin, '3', Japanese, '文'), "3→文（数字）");
    assert!(is_ja_latin_letter_boundary(Japanese, '数', Latin, 'α'), "数→α（ギリシャ）");
    assert!(is_ja_latin_letter_boundary(Latin, 'я', Japanese, '文'), "я→文（キリル）");
  }

  #[test]
  fn boundary_false_for_punctuation_space_and_same_category() {
    assert!(!is_ja_latin_letter_boundary(Japanese, '」', Latin, 'a'), "」→a は約物側で除外");
    assert!(!is_ja_latin_letter_boundary(Latin, 'c', Japanese, '「'), "c→「 は約物側で除外");
    assert!(!is_ja_latin_letter_boundary(Japanese, '。', Latin, '1'), "。→1 は約物側で除外");
    assert!(!is_ja_latin_letter_boundary(Latin, ' ', Japanese, '文'), "空白→文 は空白側で除外");
    assert!(!is_ja_latin_letter_boundary(Japanese, '文', Japanese, '字'), "和文どうし");
    assert!(!is_ja_latin_letter_boundary(Latin, 'a', Latin, 'b'), "欧文どうし");
  }
}

#[cfg(test)]
mod max_font_size_tests {
  use super::max_font_size_in_items;
  use crate::{
    length::Length,
    project::{FontFace, FontType},
    publication::GlyphRun,
    typeset::boxes::{HBox, HBoxContent, HItem, PlacedHBox},
  };

  /// 指定幅・指定フォントサイズの Glyphs ボックスを作る
  fn glyph_box(width: f32, font_size: f32) -> HItem {
    return HItem::Box(HBox {
      content: HBoxContent::Glyphs(GlyphRun {
        font_size: Length::pt(font_size),
        text: "x".to_string(),
        glyphs: Vec::new(),
        face: FontFace::primary(FontType::Serif),
        color: None,
      }),
      width: Length::pt(width),
      height: Length::pt(font_size),
      depth: Length::ZERO,
    });
  }

  /// 指定幅の、テキストを含まないボックスを作る
  fn text_free_box(width: f32) -> HItem {
    return HItem::Box(HBox {
      content: HBoxContent::Atom(Vec::new()),
      width: Length::pt(width),
      height: Length::pt(1.0),
      depth: Length::ZERO,
    });
  }

  #[test]
  fn max_font_size_in_items_returns_largest_text_size() {
    let items = vec![
      glyph_box(20.0, 10.0),
      text_free_box(5.0),
      glyph_box(20.0, 14.0),
    ];

    assert_eq!(max_font_size_in_items(&items), Some(Length::pt(14.0)));
  }

  #[test]
  fn max_font_size_in_items_none_without_text() {
    assert_eq!(max_font_size_in_items(&[text_free_box(5.0)]), None);
  }

  #[test]
  fn max_font_size_in_items_recurses_into_atom() {
    let inner = HBox {
      content: HBoxContent::Glyphs(GlyphRun {
        font_size: Length::pt(20.0),
        text: "y".to_string(),
        glyphs: Vec::new(),
        face: FontFace::MATH,
        color: None,
      }),
      width: Length::pt(8.0),
      height: Length::pt(20.0),
      depth: Length::ZERO,
    };
    let atom = HBox::atom(vec![PlacedHBox {
      hbox: inner,
      dx: Length::ZERO,
      dy: Length::ZERO,
    }])
    .expect("値域内");

    assert_eq!(max_font_size_in_items(&[HItem::Box(atom)]), Some(Length::pt(20.0)));
  }
}

#[cfg(test)]
mod tests {
  use super::{AdjustmentOrder, OpenBracketAki, break_paragraph};
  use crate::{
    document::TextAlignment,
    length::{Length, LengthOverflow},
    typeset::{
      boxes::{HItem, LinkTarget},
      boxing::break_lines::test_support::{box_width, space_glue, stretch_glue, test_box},
    },
  };

  /// `Length` が pt 値 `expected` に（sp 丸め精度内で）一致するか
  fn close(actual: Length, expected: f32) -> bool { return (actual.to_pt() - expected).abs() < 1e-3; }

  /// 箱 3 個を伸縮 glue 2 個で並べた、段幅 27 で 2 行に折り返す入力（1 行目自然幅 25）
  fn stretchable_items() -> Vec<HItem> {
    return vec![
      test_box(),
      stretch_glue(),
      test_box(),
      stretch_glue(),
      test_box(),
    ];
  }

  /// 箱 3 個を伸縮なし glue 2 個で並べた入力
  fn rigid_items() -> Vec<HItem> {
    return vec![
      test_box(),
      space_glue(),
      test_box(),
      space_glue(),
      test_box(),
    ];
  }

  #[test]
  fn right_indent_narrows_the_line_width() {
    let mut items = Vec::new();
    for i in 0..6 {
      if i > 0 {
        items.push(space_glue());
      }
      items.push(test_box());
    }

    let lines = break_paragraph(
      &items,
      Length::pt(60.0),
      Length::pt(10.0),
      Length::pt(10.0),
      TextAlignment::Left,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    )
    .expect("値域内");

    assert!(lines.len() >= 2, "利用可能幅 40 で折り返すはず: {} 行", lines.len());
    for line in &lines {
      let first = line.boxes.first().expect("各行にボックスがあるはず");
      assert!(first.dx.to_pt() >= 10.0 - f32::EPSILON, "先頭ボックス x={} は indent(10) 以上", first.dx.to_pt());
      for placed in &line.boxes {
        assert!(
          (placed.dx + placed.hbox.width).to_pt() <= 50.0 + f32::EPSILON,
          "x+width={} <= 段幅 - right_indent = 50",
          (placed.dx + placed.hbox.width).to_pt()
        );
      }
    }
  }

  #[test]
  fn indent_shifts_boxes_and_links() {
    let items = vec![
      HItem::LinkStart(LinkTarget::External("https://example.com".to_string())),
      test_box(),
      test_box(),
      HItem::LinkEnd,
    ];

    let lines = break_paragraph(
      &items,
      Length::pt(100.0),
      Length::pt(15.0),
      Length::ZERO,
      TextAlignment::Left,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    )
    .expect("値域内");

    assert_eq!(lines.len(), 1);
    let links = &lines[0].links;
    assert_eq!(links.len(), 1, "{links:?}");
    assert!(close(links[0].x0, 15.0), "link.x0={}", links[0].x0.to_pt());
    assert!(close(links[0].x1 - links[0].x0, 20.0), "link 幅={}", (links[0].x1 - links[0].x0).to_pt());
  }

  #[test]
  fn right_alignment_moves_the_line_to_the_right_edge() {
    let items = vec![test_box()];

    let lines = break_paragraph(
      &items,
      Length::pt(100.0),
      Length::ZERO,
      Length::ZERO,
      TextAlignment::Right,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    )
    .expect("値域内");

    assert!(close(lines[0].boxes[0].dx, 90.0), "box.x={}", lines[0].boxes[0].dx.to_pt());
  }

  #[test]
  fn justify_stretches_glue_to_the_width() {
    let items = stretchable_items();

    let lines = break_paragraph(
      &items,
      Length::pt(27.0),
      Length::ZERO,
      Length::ZERO,
      TextAlignment::Justify,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    )
    .expect("値域内");

    let boxes = &lines[0].boxes;
    assert!(close(boxes[1].dx + boxes[1].hbox.width, 27.0), "{boxes:?}");
  }

  #[test]
  fn center_keeps_glue_natural() {
    let items = stretchable_items();

    let lines = break_paragraph(
      &items,
      Length::pt(27.0),
      Length::ZERO,
      Length::ZERO,
      TextAlignment::Center,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    )
    .expect("値域内");

    let boxes = &lines[0].boxes;
    assert!(close(boxes[0].dx, 1.0), "{boxes:?}");
    assert!(close(boxes[1].dx - boxes[0].dx, 15.0), "glue は自然幅のまま: {boxes:?}");
  }

  #[test]
  fn centered_overflowing_line_is_not_shifted_negative() {
    let items = vec![box_width(50.0)];

    let lines = break_paragraph(
      &items,
      Length::pt(30.0),
      Length::ZERO,
      Length::ZERO,
      TextAlignment::Center,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    )
    .expect("値域内");

    assert!(close(lines[0].boxes[0].dx, 0.0), "box.x={}", lines[0].boxes[0].dx.to_pt());
  }

  #[test]
  fn centered_wrapped_lines_are_each_independently_centered() {
    let items = rigid_items();

    let lines = break_paragraph(
      &items,
      Length::pt(35.0),
      Length::ZERO,
      Length::ZERO,
      TextAlignment::Center,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    )
    .expect("値域内");

    assert_eq!(lines.len(), 2, "段幅 35 で 2 行に折り返すはず: {} 行", lines.len());
    assert!(close(lines[0].boxes[0].dx, 5.0), "1 行目先頭 x={}", lines[0].boxes[0].dx.to_pt());
    assert!(close(lines[1].boxes[0].dx, 12.5), "2 行目先頭 x={}", lines[1].boxes[0].dx.to_pt());
  }

  #[test]
  fn break_paragraph_rejects_shift_outside_the_length_range() {
    let items = vec![test_box(), test_box()];
    // 2 個目の箱の位置（10pt）に足すと値域の上端を超える字下げ
    let indent = Length::from_sp(i64::MAX) - Length::pt(5.0);

    let result = break_paragraph(
      &items,
      Length::pt(100.0),
      indent,
      Length::ZERO,
      TextAlignment::Left,
      Length::ZERO,
      AdjustmentOrder::Uniform,
      OpenBracketAki::None,
      OpenBracketAki::None,
      None,
    );

    assert_eq!(result.map(|lines| return lines.len()), Err(LengthOverflow));
  }
}
