//! 数式エンジン — lowering が内容を解決した数式（`MathNode`）の段・アキ・分割候補を組み立て、構造ごとに計測・配置する
//!
//! 入口は 2 つ。インライン数式（`InlineNode::Math`）は [`Measurer::push_inline_math`] が箱と分割候補を段落の水平リストへ
//! 積み、表示数式（`LayoutNode::MathBlock` → `Block::Math`）は [`Measurer::build_math_block`] が組む。段・cramped・アキ・
//! 分割候補はフォントに触れない子 module `arrange`（アキ表は孫 `arrange::spacing`）が計測前の木にし、この module と
//! 構造ごとの子 module がそれを計測して配置する。セルの列内揃えと本体を囲む区切り括弧グリフは
//! `crate::typeset::lowering` が環境種別から解決済みで、HIR の数式語彙（`document::MathBlockKind` 等）はここまで届かない。
//!
//! 上付き・下付き（`MathScripts`）のシフト量は、基底とスクリプトのインク（グリフの形の範囲）と数式フォントの
//! MATH 定数から決める。片側だけのシフトは `MathML Core` のスクリプト配置の規則に、上下付き同時のギャップは OpenType MATH の
//! `SuperscriptBottomMaxWithSubscript` の定義（先に上付きを上げ、残りを下付きを下げて埋める）に従う。箱の高さ・深さはフォント
//! 全体の ascender / descender なので、基底やスクリプトの大きさを見るのにはインクを使う。
//! 横位置は基底の末尾の字（テキストは基底と結合文字のクラスタ）のイタリック補正で決める（上付きは基底の右端、下付きは
//! 補正ぶん戻す — 演算子でない基底は補正が送り幅に入っているので `MathML Core` の `msub` / `msup` の規則と同じ位置になる。
//! 演算子名の語は補正を送り幅に入れたうえで 0 として扱う）。
//! 基底が 1 字（書記素クラスタ 1 つのテキストか大型演算子）で、その字とスクリプトの先頭が数式フォントのグリフなら、
//! OpenType MATH の math kern（2 つの補正の高さで隅の kern を足した小さい方。補正の高さはその 2 つのグリフそれぞれ 1 つの、
//! 0 に切らないインクの端で、表はそれぞれのグリフ自身のベースラインからの高さで引く）でさらに寄せる。複数の字・箱の基底には
//! 効かせない（TeX / `LuaTeX` と同じく math kern は字の核の値）。
//!
//! 分数・二項係数の積み（`MathFraction`）・根号（`MathRadical`）・アクセント（`MathAccent`）・上下線（`MathBar`）・伸縮括弧（`MathFenced`）・
//! 数式に埋め込んだ行列・場合分け（`MathArray`）・display 段の大型演算子（`ArrangedNode::LargeOperator`）・上下に積む上付き・
//! 下付き（`MathScripts` の `limits` が真）の配置は子 module `fraction` / `radical` / `accent` / `bar` / `fenced` /
//! `array` / `large_operator` / `limits` が行い、分数・根号・アクセント・上下線・伸縮括弧・行列は閉じた Atom 1 つに組む
//! （罫・横線・上下線は `HBoxContent::Rule`）。表示数式ブロックと埋め込んだ行列は、グリッド組み（[`Measurer::build_grid`]）と
//! 括弧の包み直し（[`Measurer::wrap_with_delimiters`]）を共有する。子 module が「目標以上へ縦に伸ばす」字形（区切り括弧・
//! 行列の枠・根号記号・大型演算子）は、どれも目標を本文領域の高さで止める（[`Measurer::stretch_vertically`]）。

mod accent;
mod arrange;
mod array;
mod bar;
mod fenced;
mod fraction;
mod large_operator;
mod limits;
mod radical;

pub(super) use arrange::space_width;
use arrange::{ArrangedInline, ArrangedNode, MathScripts};
pub(in crate::typeset) use fenced::FENCE_DIVIDER;
pub(in crate::typeset) use radical::RADICAL_SIGN;
use read_fonts::tables::math::{MathConstant, MathKernCorner};

use crate::{
  color::Color,
  length::{Length, LengthOverflow},
  publication::Glyph,
  typeset::{
    boxes::{Align, Block, HBox, HItem, MathRowNumber, PlacedHBox},
    boxing::{
      Measurer, Shaper,
      hlist::{self, BOX_EDGE_CHAR, Edge, HList},
      shaping, text_run,
    },
    font::ScriptLevel,
    lowering::{self, DelimiterGlyphs, MathBlockLayout, MathFormula, MathOperator},
  },
};

/// セルを measure したあとの中間表現
struct MeasuredCell {
  /// 閉じた Atom
  content: HBox,
  /// 列内での水平揃え（lowering が解決済み）
  align: Align,
}

/// 原点（`dx` = 0・`dy` = 0）から仮に配置した数式の断片（基底・上付き・下付き）とその寸法
struct Detached {
  /// 原点基準で配置した箱
  boxes: Vec<PlacedHBox>,
  /// 送り幅（末尾のアキを含む）
  width: Length,
  /// インクのベースラインより上の高さ（0 以上）
  ink_height: Length,
  /// インクのベースラインより下の深さ（0 以上）
  ink_depth: Length,
  /// ノード列が 1 字（書記素クラスタ 1 つのテキストか大型演算子のノード 1 個）で、そのノードが出した最後の箱が数式フォントの
  /// グリフ列のとき、その字（テキストは基底と結合文字のクラスタ、大型演算子は最後の字形）の先頭の字形（gid・run の
  /// フォントサイズ・その字形のベースラインの高さ）。高さは原点のベースライン基準で、テキストは GPOS が縦にずらした字形の
  /// `y_offset`、それ以外は 0、display 段の大型演算子は数式軸へ合わせたずれ（glyph assembly ならパーツの位置も足す）。
  /// 1 字でない・空・数式フォント以外は `None`（math kern 0）
  trailing_glyph: Option<(u32, Length, Length)>,
  /// 末尾のノードがテキストか大型演算子で、そのノードが出した最後の箱が数式フォントのグリフ列のとき、その末尾の字の
  /// イタリック補正（構成字形の補正の和。演算子名の語は 0）。それ以外は 0。ノード列が 1 字でなくても末尾の字の補正を
  /// 引き継ぐ（MathML Core の `mrow`）
  trailing_correction: Length,
  /// 先頭のノードがテキストか大型演算子で、そのノードが出した最初の箱が数式フォントのグリフ列のとき、その先頭の字
  /// （先頭のクラスタ）の先頭の字形（`trailing_glyph` と同じ組）。それ以外は `None`（math kern 0）
  leading_glyph: Option<(u32, Length, Length)>,
}

/// 上付き・下付きの配置に使う MATH 定数（基底の段のフォントサイズで長さへ換算済み）
#[derive(Debug, Clone, Copy)]
struct ScriptConstants {
  /// `SuperscriptShiftUp`
  superscript_shift_up: Length,
  /// `SuperscriptShiftUpCramped`
  superscript_shift_up_cramped: Length,
  /// `SubscriptShiftDown`
  subscript_shift_down: Length,
  /// `SuperscriptBaselineDropMax`
  superscript_baseline_drop_max: Length,
  /// `SubscriptBaselineDropMin`
  subscript_baseline_drop_min: Length,
  /// `SuperscriptBottomMin`
  superscript_bottom_min: Length,
  /// `SubscriptTopMax`
  subscript_top_max: Length,
  /// `SubSuperscriptGapMin`
  sub_superscript_gap_min: Length,
  /// `SuperscriptBottomMaxWithSubscript`
  superscript_bottom_max_with_subscript: Length,
  /// `SpaceAfterScript`
  space_after_script: Length,
}

impl ScriptConstants {
  /// 数式フォントの MATH 定数を `font_size` で長さへ換算する
  ///
  /// # Errors
  ///
  /// 換算した長さが値域を超えたら [`LengthOverflow`]。
  fn new(shaper: &Shaper<'_>, font_size: Length) -> Result<Self, LengthOverflow> {
    let at = |constant: MathConstant| return shaper.math_constant(constant, font_size);
    return Ok(ScriptConstants {
      superscript_shift_up: at(MathConstant::SuperscriptShiftUp)?,
      superscript_shift_up_cramped: at(MathConstant::SuperscriptShiftUpCramped)?,
      subscript_shift_down: at(MathConstant::SubscriptShiftDown)?,
      superscript_baseline_drop_max: at(MathConstant::SuperscriptBaselineDropMax)?,
      subscript_baseline_drop_min: at(MathConstant::SubscriptBaselineDropMin)?,
      superscript_bottom_min: at(MathConstant::SuperscriptBottomMin)?,
      subscript_top_max: at(MathConstant::SubscriptTopMax)?,
      sub_superscript_gap_min: at(MathConstant::SubSuperscriptGapMin)?,
      superscript_bottom_max_with_subscript: at(MathConstant::SuperscriptBottomMaxWithSubscript)?,
      space_after_script: at(MathConstant::SpaceAfterScript)?,
    });
  }

  /// 上付きを基底のベースラインから上げる量
  ///
  /// 標準のシフト（cramped なら低い方）・背の高い基底からの降下・上付きの底の下限のうち最大。
  ///
  /// # Errors
  ///
  /// 結果が値域を超えたら [`LengthOverflow`]。
  fn superscript_shift(
    &self,
    base_ink_height: Length,
    sup_ink_depth: Length,
    cramped: bool,
  ) -> Result<Length, LengthOverflow> {
    let standard = if cramped {
      self.superscript_shift_up_cramped
    } else {
      self.superscript_shift_up
    };
    return Ok(
      standard
        .max(base_ink_height.try_sub(self.superscript_baseline_drop_max)?)
        .max(self.superscript_bottom_min.try_add(sup_ink_depth)?),
    );
  }

  /// 下付きを基底のベースラインから下げる量
  ///
  /// 標準のシフト・深い基底からの降下・下付きの頂の上限のうち最大。
  ///
  /// # Errors
  ///
  /// 結果が値域を超えたら [`LengthOverflow`]。
  fn subscript_shift(&self, base_ink_depth: Length, sub_ink_height: Length) -> Result<Length, LengthOverflow> {
    return Ok(
      self
        .subscript_shift_down
        .max(base_ink_depth.try_add(self.subscript_baseline_drop_min)?)
        .max(sub_ink_height.try_sub(self.subscript_top_max)?),
    );
  }

  /// 上下付き同時のとき、上付きの底と下付きの頂の間を `SubSuperscriptGapMin` 以上に広げたシフト量の組
  /// （上付き, 下付き）を返す
  ///
  /// 足りない分は、まず上付きの底が `SuperscriptBottomMaxWithSubscript` を超えない範囲で上付きを上げ、残りを
  /// 下付きを下げて埋める。
  ///
  /// # Errors
  ///
  /// 結果が値域を超えたら [`LengthOverflow`]。
  fn separate(
    &self,
    sup_shift: Length,
    sup_ink_depth: Length,
    sub_shift: Length,
    sub_ink_height: Length,
  ) -> Result<(Length, Length), LengthOverflow> {
    let sup_bottom = sup_shift.try_sub(sup_ink_depth)?;
    let deficit = self.sub_superscript_gap_min.try_sub(sup_bottom.try_sub(sub_ink_height.try_sub(sub_shift)?)?)?;
    if !deficit.is_positive() {
      return Ok((sup_shift, sub_shift));
    }
    let room = self.superscript_bottom_max_with_subscript.try_sub(sup_bottom)?.max(Length::ZERO);
    let raise = deficit.min(room);
    return Ok((sup_shift.try_add(raise)?, sub_shift.try_add(deficit)?.try_sub(raise)?));
  }
}

impl Measurer<'_> {
  /// インライン数式を組み立てて計測し、箱と分割候補を段落の水平リスト `out` に積む
  ///
  /// トップレベルのテキストは数式フォントの run ごとの箱、文章は端の約物の性質を添えた閉じた箱（段落の隣の約物と
  /// 本文の規則でアキを解決する）、アキはアキを打ち消す Kern、分割候補は [`HItem::MathBreak`]、構造は閉じた箱 1 つにする。
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  pub(super) fn push_inline_math(&mut self, formula: &MathFormula, out: &mut HList) -> Result<(), LengthOverflow> {
    for piece in arrange::arrange_inline(formula, self.shaper.script_scale())? {
      match piece {
        ArrangedInline::Break { spacing, penalty } => {
          out.push_absorbing(HItem::MathBreak { spacing, penalty });
        },
        ArrangedInline::Node(ArrangedNode::Text(text, style)) => {
          self.push_text_items(&text, style, out)?;
        },
        ArrangedInline::Node(ArrangedNode::Prose(text, style)) => {
          let (atom, leading, trailing) = self.prose_atom(&text, style)?;
          out.push(leading, vec![HItem::Box(atom)], trailing);
        },
        ArrangedInline::Node(ArrangedNode::Kern { length }) => {
          out.push_absorbing(HItem::Kern(length));
        },
        ArrangedInline::Node(ArrangedNode::Quantity(pieces, style)) => {
          out.push_math_box(self.quantity_box(&pieces, style)?);
        },
        ArrangedInline::Node(
          node @ (ArrangedNode::Scripts(_)
          | ArrangedNode::Fraction(_)
          | ArrangedNode::Radical(_)
          | ArrangedNode::Accent(_)
          | ArrangedNode::Fenced(_)
          | ArrangedNode::Bar(_)
          | ArrangedNode::Array(_)
          | ArrangedNode::LargeOperator { .. }),
        ) => {
          out.push_math_box(self.build_math_atom(vec![node])?);
        },
      }
    }
    return Ok(());
  }

  /// `LayoutNode::MathBlock` を measure して、囲む引用・リストの字下げの和 `indent` / `right_indent` を持つ `Block::Math` に合成する
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  pub(super) fn build_math_block(
    &mut self,
    block: MathBlockLayout,
    indent: Length,
    right_indent: Length,
  ) -> Result<Block, LengthOverflow> {
    let MathBlockLayout {
      origin,
      rows,
      env_number,
      align,
      numbers_on_right,
      row_gap,
      column_gap,
      delimiters,
      display,
    } = block;

    let script_scale = self.shaper.script_scale();
    let mut cells = Vec::with_capacity(rows.len());
    let mut row_numbers = Vec::with_capacity(rows.len());
    for row in rows {
      let measured = row
        .cells
        .into_iter()
        .map(|cell| {
          let content = arrange::arrange_cell(&cell.content, self.default_font_size, display, script_scale)?;
          return Ok(MeasuredCell {
            content: self.build_math_atom(content)?,
            align: cell.align,
          });
        })
        .collect::<Result<_, LengthOverflow>>()?;
      cells.push(measured);
      row_numbers.push(row.number);
    }
    let (mut body, baselines) = Self::build_grid(cells, row_gap, column_gap)?;
    let mut numbers: Vec<MathRowNumber> = Vec::new();
    for (number, dy) in row_numbers.into_iter().zip(baselines) {
      if let Some((text, style)) = number {
        numbers.push(MathRowNumber {
          content: self.text_box(&text, style, Length::ZERO)?,
          dy,
        });
      }
    }

    // `dy` は上向きなので、番号の視覚中央を本体中央へ合わせる。
    if let Some((text, style)) = env_number {
      let number = self.text_box(&text, style, Length::ZERO)?;
      let center_dy = body
        .height
        .try_sub(body.depth)?
        .try_div(2.0)?
        .try_sub(number.height.try_sub(number.depth)?.try_div(2.0)?)?;
      numbers.push(MathRowNumber {
        content: number,
        dy: center_dy,
      });
    }

    if delimiters.is_present() {
      // グリッドの縦中央を数式軸に載せる。行番号の `dy` は本体のベースライン基準なので、グリッドと同じだけ動かす
      let axis = self.shaper.math_constant(MathConstant::AxisHeight, self.default_font_size)?;
      let grid_dy = axis.try_sub(body.height.try_sub(body.depth)?.try_div(2.0)?)?;
      for number in &mut numbers {
        number.dy = number.dy.try_add(grid_dy)?;
      }
      body = self.wrap_with_delimiters(body, grid_dy, axis, delimiters, self.default_font_size, None, None)?;
    }

    return Ok(Block::Math {
      origin,
      body,
      numbers,
      numbers_on_right,
      indent,
      right_indent,
      align,
    });
  }

  /// 測り済みのセルのグリッド `measured` の列幅・行送りを決めて閉じた Atom 1 つに組む
  ///
  /// 列幅は列内のセル幅の最大値、隣り合う行は前の行の深さ・`row_gap`・次の行の高さだけベースラインを離す。1 行目の
  /// ベースラインが Atom のベースラインで、返り値の 2 つ目は各行のベースラインの `dy`（上向き正。1 行目は 0）。
  ///
  /// # Errors
  ///
  /// 寸法が値域を超えたら [`LengthOverflow`]。
  fn build_grid(
    measured: Vec<Vec<MeasuredCell>>,
    row_gap: Length,
    column_gap: Length,
  ) -> Result<(HBox, Vec<Length>), LengthOverflow> {
    let ncols = measured.iter().map(Vec::len).max().unwrap_or(0);
    let mut col_widths = vec![Length::ZERO; ncols];
    for row in &measured {
      for (c, cell) in row.iter().enumerate() {
        col_widths[c] = col_widths[c].max(cell.content.width);
      }
    }
    let mut col_x = vec![Length::ZERO; ncols];
    let mut acc = Length::ZERO;
    for c in 0..ncols {
      col_x[c] = acc;
      acc = acc.try_add(col_widths[c].try_add(column_gap)?)?;
    }

    let mut placed: Vec<PlacedHBox> = Vec::new();
    let mut baselines: Vec<Length> = Vec::with_capacity(measured.len());
    let mut baseline_dy = Length::ZERO;
    let mut prev_depth = Length::ZERO;
    for (i, row) in measured.into_iter().enumerate() {
      let row_height = row.iter().map(|cell| return cell.content.height).fold(Length::ZERO, Length::max);
      let row_depth = row.iter().map(|cell| return cell.content.depth).fold(Length::ZERO, Length::max);
      if i > 0 {
        baseline_dy = baseline_dy.try_sub(prev_depth.try_add(row_gap)?.try_add(row_height)?)?;
      }
      for (c, cell) in row.into_iter().enumerate() {
        // 列幅は列内のセル幅の最大値なので、`Align::offset` の 0 へのクランプは到達しない。
        let intra = cell.align.offset(col_widths[c], cell.content.width)?;
        placed.push(PlacedHBox {
          hbox: cell.content,
          dx: col_x[c].try_add(intra)?,
          dy: baseline_dy,
        });
      }
      baselines.push(baseline_dy);
      prev_depth = row_depth;
    }

    return Ok((HBox::atom(placed)?, baselines));
  }

  /// 伸縮グリフ 1 字 `text` を縦に伸ばした箱とインクの上端・下端（[`Shaper::shape_vertical_delimiter`]）
  ///
  /// 目標 `target` は本文領域の高さ（`stretch_limit`）で止める。それより高い字形はどのページにも収まらず、止めることで、
  /// 数式軸を中心に対称に伸ばす括弧の入れ子が段ごとに定数倍で大きくなるのを加算に抑える。上限以下の目標はそのまま渡す。
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  fn stretch_vertically(
    &mut self,
    text: &str,
    font_size: Length,
    script_level: Option<ScriptLevel>,
    target: Length,
    color: Option<Color>,
  ) -> Result<(HBox, (Length, Length)), LengthOverflow> {
    return self
      .shaper
      .shape_vertical_delimiter(text, font_size, script_level, target.min(self.stretch_limit), color);
  }

  /// 本体 Atom を `grid_dy` だけ上げて置き、左右の区切り括弧で挟んで包み直す
  ///
  /// 本体は縦中央が数式軸 `axis` に載る位置にあるので、括弧は本体の高さ + 深さ以上へ縦に伸ばし、インクの縦中央を
  /// `axis` に合わせる（MathML Core の対称な伸縮）。括弧は段のフォントサイズ `font_size`・スクリプト段 `script_level`・
  /// 塗り色 `color`（`None` は既定色）で組み、本体との間に `font_size` の 0.15 倍のアキを置く。
  #[expect(
    clippy::too_many_arguments,
    reason = "括弧の字形を決める段の 3 値は呼び元（表示数式ブロック・数式内の行列）ごとに出どころが違い、束ねる型に依存するコードが無い"
  )]
  fn wrap_with_delimiters(
    &mut self,
    body: HBox,
    grid_dy: Length,
    axis: Length,
    delimiters: DelimiterGlyphs,
    font_size: Length,
    script_level: Option<ScriptLevel>,
    color: Option<Color>,
  ) -> Result<HBox, LengthOverflow> {
    let target = body.height.try_add(body.depth)?;
    let body_width = body.width;
    let gap = font_size.try_scale(0.15)?;

    let mut children: Vec<PlacedHBox> = Vec::new();
    let mut dx = Length::ZERO;
    if let Some(ch) = delimiters.left {
      let (delim, (top, bottom)) = self.stretch_vertically(ch, font_size, script_level, target, color)?;
      let center = top.try_add(bottom)?.try_div(2.0)?;
      let width = delim.width;
      children.push(PlacedHBox {
        hbox: delim,
        dx,
        dy: axis.try_sub(center)?,
      });
      dx = dx.try_add(width.try_add(gap)?)?;
    }
    children.push(PlacedHBox {
      hbox: body,
      dx,
      dy: grid_dy,
    });
    dx = dx.try_add(body_width.try_add(gap)?)?;
    if let Some(ch) = delimiters.right {
      let (delim, (top, bottom)) = self.stretch_vertically(ch, font_size, script_level, target, color)?;
      let center = top.try_add(bottom)?.try_div(2.0)?;
      children.push(PlacedHBox {
        hbox: delim,
        dx,
        dy: axis.try_sub(center)?,
      });
    }
    return HBox::atom(children);
  }

  /// 基底に上付き・下付きを付けて、水平カーソル `dx`・縦オフセット `dy` から絶対配置する
  ///
  /// 上付きは基底の右端、下付きは基底の右端から基底の末尾の字のイタリック補正ぶん戻した位置に置き、
  /// 基底が 1 字ならどちらも math kern（`cut_in`）ぶん寄せる。演算子でない基底は補正が送り幅に入っている
  /// （`Shaper::add_italic_corrections`）ので、これは `MathML Core` の規則（演算子でない基底は上付きを補正ぶん前へ、
  /// 演算子は下付きを補正ぶん手前へ。補正を持つ演算子はすべて `MathML Core` の大型演算子と同じに扱う）と同じ位置に
  /// なる。後ろのカーソルは基底の右端と各スクリプトの右端のうち最も右から `SpaceAfterScript` のアキを空ける。
  fn place_scripts(
    &mut self,
    scripts: MathScripts,
    dy: Length,
    dx: &mut Length,
    out: &mut Vec<PlacedHBox>,
  ) -> Result<(), LengthOverflow> {
    let MathScripts {
      base,
      superscript,
      subscript,
      font_size,
      cramped,
      // 上下に積むものは place_atom_node が place_limits へ振り分け済み
      limits: _,
    } = scripts;
    let constants = ScriptConstants::new(&self.shaper, font_size)?;
    let base = self.detach(base)?;
    let superscript = superscript.map(|nodes| return self.detach(nodes)).transpose()?;
    let subscript = subscript.map(|nodes| return self.detach(nodes)).transpose()?;

    let (sup_shift, sub_shift) = match (&superscript, &subscript) {
      (Some(sup), Some(sub)) => constants.separate(
        constants.superscript_shift(base.ink_height, sup.ink_depth, cramped)?,
        sup.ink_depth,
        constants.subscript_shift(base.ink_depth, sub.ink_height)?,
        sub.ink_height,
      )?,
      (Some(sup), None) => (constants.superscript_shift(base.ink_height, sup.ink_depth, cramped)?, Length::ZERO),
      (None, Some(sub)) => (Length::ZERO, constants.subscript_shift(base.ink_depth, sub.ink_height)?),
      (None, None) => unreachable!(
        "only spacing::attach builds MathScripts, and attach always fills at least one side, so at least one is Some"
      ),
    };

    let correction = base.trailing_correction;
    let base_end = dx.try_add(base.width)?;
    translate_into(out, base.boxes, *dx, dy)?;
    let mut end = base_end;
    if let Some(sup) = superscript {
      let kern = self.cut_in(
        base.trailing_glyph,
        MathKernCorner::TopRight,
        sup.leading_glyph,
        MathKernCorner::BottomLeft,
        sup_shift,
      )?;
      let sup_x = base_end.try_add(kern)?;
      end = end.max(sup_x.try_add(sup.width)?);
      translate_into(out, sup.boxes, sup_x, dy.try_add(sup_shift)?)?;
    }
    if let Some(sub) = subscript {
      let kern = self.cut_in(
        base.trailing_glyph,
        MathKernCorner::BottomRight,
        sub.leading_glyph,
        MathKernCorner::TopLeft,
        -sub_shift,
      )?;
      let sub_x = base_end.try_sub(correction)?.try_add(kern)?;
      end = end.max(sub_x.try_add(sub.width)?);
      translate_into(out, sub.boxes, sub_x, dy.try_sub(sub_shift)?)?;
    }
    *dx = end.try_add(constants.space_after_script)?;
    return Ok(());
  }

  /// 組み立てた数式の要素列を絶対配置（`dx` / `dy`）の Atom に畳む
  ///
  /// 幅は末尾のアキを含む送り幅そのもの（`detach` と同じ。子の箱のはみ出しは数えない）— アキは子の箱を持たないので
  /// 子の範囲では決まらない。送り幅が子の箱の右端を下回るのは、この列か子の部分リスト（スクリプト・伸縮括弧の中身・
  /// 上下の範囲）の末尾に負の明示アキがあるときだけ。高さ・深さは子の箱から決める。
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  fn build_math_atom(&mut self, nodes: Vec<ArrangedNode>) -> Result<HBox, LengthOverflow> {
    let mut placed: Vec<PlacedHBox> = Vec::new();
    let mut dx = Length::ZERO;
    let mut edge = Edge::Absorb;
    for node in nodes {
      self.place_arranged_child(node, Length::ZERO, &mut dx, &mut placed, &mut edge)?;
    }
    let mut atom = HBox::atom(placed)?;
    atom.width = dx;
    return Ok(atom);
  }

  /// Atom の子の並びの 1 つを、直前の子の右端 `edge` との約物アキを足してから絶対配置し、`edge` を更新する
  ///
  /// 子の並びで約物の端を持つのは数式内の文章だけ — ほかの子は数式の字（明示アキはアキを打ち消す）として読む。
  /// 並びの両端は外の相手を持たないのでアキを足さない。両側とも数式の中なので、アキは伸縮しない固定幅。
  fn place_arranged_child(
    &mut self,
    node: ArrangedNode,
    dy: Length,
    dx: &mut Length,
    out: &mut Vec<PlacedHBox>,
    edge: &mut Edge,
  ) -> Result<(), LengthOverflow> {
    let aki_width = |left: Edge, right: Edge| -> Length {
      return hlist::aki_between(left, right).map_or(Length::ZERO, |item| return item.natural_width());
    };
    if let ArrangedNode::Prose(text, style) = node {
      let list = self.prose_list(&text, style)?;
      let (leading, trailing) = list.edges();
      *dx = dx.try_add(aki_width(*edge, leading.in_math()))?;
      text_run::place_prose(list, dy, dx, out)?;
      *edge = trailing.in_math();
      return Ok(());
    }
    let next = if matches!(node, ArrangedNode::Kern { .. }) {
      Edge::Absorb
    } else {
      Edge::letter(BOX_EDGE_CHAR).in_math()
    };
    *dx = dx.try_add(aki_width(*edge, next))?;
    *edge = next;
    return self.place_arranged_node(node, dy, dx, out);
  }

  /// Atom の子要素 1 つを水平カーソル `dx` と縦オフセット `dy` で絶対配置する
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  fn place_arranged_node(
    &mut self,
    node: ArrangedNode,
    dy: Length,
    dx: &mut Length,
    out: &mut Vec<PlacedHBox>,
  ) -> Result<(), LengthOverflow> {
    match node {
      ArrangedNode::Text(text, style) => {
        for hbox in self.shaper.shape_text(&text, style)? {
          let width = hbox.width;
          out.push(PlacedHBox { hbox, dx: *dx, dy });
          *dx = dx.try_add(width)?;
        }
      },
      ArrangedNode::Prose(..) => {
        unreachable!("text inside math is placed by place_arranged_child together with the edge punctuation spacing");
      },
      ArrangedNode::Kern { length } => {
        *dx = dx.try_add(length)?;
      },
      ArrangedNode::Quantity(pieces, style) => {
        let hbox = self.quantity_box(&pieces, style)?;
        let width = hbox.width;
        out.push(PlacedHBox { hbox, dx: *dx, dy });
        *dx = dx.try_add(width)?;
      },
      ArrangedNode::Scripts(scripts) => {
        if scripts.limits {
          self.place_limits(scripts, dy, dx, out)?;
        } else {
          self.place_scripts(scripts, dy, dx, out)?;
        }
      },
      ArrangedNode::Fraction(fraction) => {
        self.place_fraction(fraction, dy, dx, out)?;
      },
      ArrangedNode::Radical(radical) => {
        self.place_radical(radical, dy, dx, out)?;
      },
      ArrangedNode::Accent(accent) => {
        self.place_accent(accent, dy, dx, out)?;
      },
      ArrangedNode::Fenced(fenced) => {
        self.place_fenced(fenced, dy, dx, out)?;
      },
      ArrangedNode::Bar(bar) => {
        self.place_bar(bar, dy, dx, out)?;
      },
      ArrangedNode::Array(array) => {
        self.place_array(array, dy, dx, out)?;
      },
      ArrangedNode::LargeOperator { symbol, font_size } => {
        self.place_large_operator(&symbol, font_size, dy, dx, out)?;
      },
    }
    return Ok(());
  }

  /// ノード列を原点から仮に配置し、送り幅とインクの寸法、両端の数式フォントのグリフを測る
  ///
  /// ノードはそれぞれ専用の `Vec` に配置し、端のグリフは端のノードが出した箱だけから取る。スクリプトのノードも
  /// グリフ列の箱を出すが、それはスクリプトの字形で基底の端ではないので、テキストと大型演算子のノードに限る。
  ///
  /// # Errors
  ///
  /// 箱の寸法が長さの値域を超えたら [`LengthOverflow`]。
  fn detach(&mut self, nodes: Vec<ArrangedNode>) -> Result<Detached, LengthOverflow> {
    let last = nodes.len().saturating_sub(1);
    // math kern は 1 字の核にだけ効く（TeX / `LuaTeX` と同じく、複数の字・箱の核には効かせない）。1 字は書記素クラスタ
    // 1 つのテキスト（lowering がアイテムに分ける単位）か大型演算子のノード 1 個
    let sole_char = match nodes.as_slice() {
      [ArrangedNode::Text(text, _)] => lowering::math_text_clusters(text).nth(1).is_none(),
      [ArrangedNode::LargeOperator { .. }] => true,
      _ => false,
    };
    let mut boxes = Vec::new();
    let mut width = Length::ZERO;
    let mut leading_glyph = None;
    let mut trailing_glyph = None;
    let mut trailing_correction = Length::ZERO;
    let mut edge = Edge::Absorb;
    for (index, node) in nodes.into_iter().enumerate() {
      let yields_glyphs = matches!(node, ArrangedNode::Text(..) | ArrangedNode::LargeOperator { .. });
      // 末尾の字: テキストは基底と結合文字のクラスタ（`Shaper::add_italic_corrections` が補正を足す単位）、大型演算子は
      // 最後の字形（glyph assembly なら最上段のパーツ。パーツは全部が演算子 1 字のクラスタに属する）
      let trailing_char: fn(&[Glyph]) -> &[Glyph] = if matches!(node, ArrangedNode::LargeOperator { .. }) {
        shaping::last_glyph
      } else {
        shaping::last_cluster
      };
      // 演算子名の語は最後の字の補正を送り幅に入れ済みで、核は 1 字ではないので補正を 0 とする（`MathOperator::Name`）
      let operator_name =
        matches!(&node, ArrangedNode::Text(_, style) if style.math_operator == Some(MathOperator::Name));
      let mut own = Vec::new();
      self.place_arranged_child(node, Length::ZERO, &mut width, &mut own, &mut edge)?;
      if yields_glyphs && index == 0 {
        leading_glyph = own
          .first()
          .map(|placed| return self.shaper.placed_math_char(placed, shaping::first_cluster))
          .transpose()?
          .flatten()
          .map(|(glyph, _)| return glyph);
      }
      if yields_glyphs
        && index == last
        && let Some((glyph, correction)) = own
          .last()
          .map(|placed| return self.shaper.placed_math_char(placed, trailing_char))
          .transpose()?
          .flatten()
      {
        trailing_glyph = Some(glyph);
        trailing_correction = if operator_name {
          Length::ZERO
        } else {
          correction
        };
      }
      boxes.append(&mut own);
    }
    let (ink_height, ink_depth) = self.shaper.ink_extent(&boxes)?;
    return Ok(Detached {
      boxes,
      width,
      ink_height,
      ink_depth,
      trailing_glyph: trailing_glyph.filter(|_| return sole_char),
      trailing_correction,
      leading_glyph,
    });
  }

  /// 基底の末尾の字とスクリプトの先頭の字の、それぞれ先頭の字形の math kern（OpenType MATH の算法）
  ///
  /// 補正の高さは 2 つ（基底のベースライン基準）— 基底の字形の隅 `base_corner` の側のインクの端と、スクリプトの字形の隅
  /// `script_corner` の側のインクの端（[`corner_edge`]。右上・左上なら頂、右下・左下なら底）。端はそれぞれの字形 1 つの
  /// インクで、ベースラインの反対側へ出ない端も 0 に切らない（MATH の定義はグリフのバウンディングボックス）。それぞれの
  /// 高さで両方の隅の kern を足し、小さい方を返す。kern はそれぞれのグリフ自身のベースラインからの高さで引く — 基底の
  /// グリフのベースラインは基底のベースラインから `Detached` の高さぶん、スクリプトのグリフのベースラインはスクリプトの
  /// ベースライン（基底のベースラインから `script_baseline` 上）からさらにその高さぶん上にある。どちらかのグリフが無い
  /// （基底が 1 字でない・箱・空・数式フォント以外）か、インクを読めないときは 0。
  ///
  /// # Errors
  ///
  /// 結果が値域を超えたら [`LengthOverflow`]。
  fn cut_in(
    &self,
    base_glyph: Option<(u32, Length, Length)>,
    base_corner: MathKernCorner,
    script_glyph: Option<(u32, Length, Length)>,
    script_corner: MathKernCorner,
    script_baseline: Length,
  ) -> Result<Length, LengthOverflow> {
    let (Some((base_gid, base_size, base_rise)), Some((script_gid, script_size, script_rise))) =
      (base_glyph, script_glyph)
    else {
      return Ok(Length::ZERO);
    };
    let (Some(base_ink), Some(script_ink)) = (
      self.shaper.math_glyph_ink(base_gid, base_size)?,
      self.shaper.math_glyph_ink(script_gid, script_size)?,
    ) else {
      return Ok(Length::ZERO);
    };
    let kern_at = |height: Length| -> Result<Length, LengthOverflow> {
      return self.shaper.math_kern(base_gid, base_size, base_corner, height.try_sub(base_rise)?)?.try_add(
        self.shaper.math_kern(
          script_gid,
          script_size,
          script_corner,
          height.try_sub(script_baseline)?.try_sub(script_rise)?,
        )?,
      );
    };
    let first = kern_at(base_rise.try_add(corner_edge(base_ink, base_corner))?)?;
    let second = kern_at(script_baseline.try_add(script_rise)?.try_add(corner_edge(script_ink, script_corner))?)?;
    return Ok(first.min(second));
  }
}

/// 原点基準で配置した箱を (`dx`, `dy`) だけずらして `out` へ移す
///
/// # Errors
///
/// ずらした位置が値域を超えたら [`LengthOverflow`]。
fn translate_into(
  out: &mut Vec<PlacedHBox>,
  boxes: Vec<PlacedHBox>,
  dx: Length,
  dy: Length,
) -> Result<(), LengthOverflow> {
  for placed in boxes {
    out.push(PlacedHBox {
      hbox: placed.hbox,
      dx: placed.dx.try_add(dx)?,
      dy: placed.dy.try_add(dy)?,
    });
  }
  return Ok(());
}

/// グリフのインクの上端と下端 `ink` のうち、math kern の隅 `corner` の側の端
fn corner_edge((top, bottom): (Length, Length), corner: MathKernCorner) -> Length {
  return match corner {
    MathKernCorner::TopRight | MathKernCorner::TopLeft => top,
    MathKernCorner::BottomRight | MathKernCorner::BottomLeft => bottom,
  };
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::typeset::{
    glyph_issues::{Generated, GlyphIssues, GlyphOrigin},
    test_support,
  };

  /// STIX Two Math の値をフォント単位 1 = 1pt で写した定数（基底 1000pt 相当）
  fn constants() -> ScriptConstants {
    return ScriptConstants {
      superscript_shift_up: Length::pt(360.0),
      superscript_shift_up_cramped: Length::pt(252.0),
      subscript_shift_down: Length::pt(210.0),
      superscript_baseline_drop_max: Length::pt(230.0),
      subscript_baseline_drop_min: Length::pt(160.0),
      superscript_bottom_min: Length::pt(120.0),
      subscript_top_max: Length::pt(368.0),
      sub_superscript_gap_min: Length::pt(150.0),
      superscript_bottom_max_with_subscript: Length::pt(380.0),
      space_after_script: Length::pt(40.0),
    };
  }

  #[test]
  fn superscript_shift_takes_the_largest_of_the_three_rules() {
    let c = constants();

    assert_eq!(
      c.superscript_shift(Length::pt(479.0), Length::ZERO, false),
      Ok(Length::pt(360.0)),
      "短い基底は標準のシフト"
    );
    assert_eq!(
      c.superscript_shift(Length::pt(479.0), Length::ZERO, true),
      Ok(Length::pt(252.0)),
      "cramped は低いシフト"
    );
    assert_eq!(
      c.superscript_shift(Length::pt(736.0), Length::ZERO, false),
      Ok(Length::pt(506.0)),
      "背の高い基底は 基底の高さ − 降下の上限"
    );
    assert_eq!(
      c.superscript_shift(Length::ZERO, Length::pt(300.0), false),
      Ok(Length::pt(420.0)),
      "深い上付きは底を下限に揃える"
    );
  }

  #[test]
  fn subscript_shift_takes_the_largest_of_the_three_rules() {
    let c = constants();

    assert_eq!(
      c.subscript_shift(Length::pt(10.0), Length::pt(400.0)),
      Ok(Length::pt(210.0)),
      "短い基底は標準のシフト"
    );
    assert_eq!(
      c.subscript_shift(Length::pt(196.0), Length::ZERO),
      Ok(Length::pt(356.0)),
      "深い基底は 基底の深さ + 降下の下限"
    );
    assert_eq!(
      c.subscript_shift(Length::ZERO, Length::pt(700.0)),
      Ok(Length::pt(332.0)),
      "背の高い下付きは頂を上限に揃える"
    );
  }

  #[test]
  fn shifts_beyond_the_representable_range_are_errors() {
    let c = constants();
    let huge = Length::from_sp(i64::MAX);

    // 結果そのものが値域を超える入力（基底のインクの高さ − 降下の上限、基底の深さ + 降下の下限）
    assert_eq!(c.superscript_shift(-huge, Length::ZERO, false), Err(LengthOverflow));
    assert_eq!(c.subscript_shift(huge, Length::ZERO), Err(LengthOverflow));
  }

  #[test]
  fn separate_keeps_shifts_with_enough_gap() {
    // 上付きの底 360・下付きの頂 200 − 210 = −10 → ギャップ 370
    let shifts = constants().separate(Length::pt(360.0), Length::ZERO, Length::pt(210.0), Length::pt(200.0));

    assert_eq!(shifts, Ok((Length::pt(360.0), Length::pt(210.0))));
  }

  #[test]
  fn separate_raises_superscript_up_to_its_limit_then_lowers_subscript() {
    // 上付きの底 360・下付きの頂 503 − 210 = 293 → ギャップ 67・不足 83。上付きは底 380 までの 20、残り 63 は下付き
    let shifts = constants().separate(Length::pt(360.0), Length::ZERO, Length::pt(210.0), Length::pt(503.0));

    assert_eq!(shifts, Ok((Length::pt(380.0), Length::pt(273.0))));
  }

  #[test]
  fn separate_lowers_only_subscript_when_superscript_is_above_its_limit() {
    // 上付きの底 400 は上限 380 より上なので上付きは動かさず、不足 43 をすべて下付きへ
    let shifts = constants().separate(Length::pt(400.0), Length::ZERO, Length::pt(210.0), Length::pt(503.0));

    assert_eq!(shifts, Ok((Length::pt(400.0), Length::pt(253.0))));
  }

  /// 上限 `stretch_limit` の Measurer で 10pt の `(` を縦に `target` 以上へ伸ばしたときのインクの高さ + 深さ
  fn stretched_paren_extent(stretch_limit: Length, target: Length) -> Length {
    let fonts = test_support::vendor_font_system(|_| return None);
    let issues = GlyphIssues::default();
    let shaper = Shaper::new(&fonts, &issues, GlyphOrigin::Generated(Generated::Bibliography));
    let mut measurer = Measurer::new(shaper, Length::pt(10.0), 1.2, None, true, stretch_limit, Length::pt(100_000.0));
    let (_, (top, bottom)) = measurer
      .stretch_vertically("(", Length::pt(10.0), None, target, None)
      .expect("テストの寸法は値域内");
    return top - bottom;
  }

  #[test]
  fn stretched_glyph_stops_at_the_stretch_limit() {
    let limit = Length::pt(50.0);

    let stopped = stretched_paren_extent(limit, Length::pt(500.0));

    assert!(stopped >= limit, "上限までは覆う: {stopped:?}");
    assert!(stopped < Length::pt(500.0), "目標までは伸ばさない: {stopped:?}");
  }

  #[test]
  fn target_within_the_stretch_limit_is_unchanged() {
    // 上限が目標以上なら、上限を無いのと同じ（十分大きい）にしたときと同じ字形
    let target = Length::pt(50.0);

    assert_eq!(stretched_paren_extent(target, target), stretched_paren_extent(Length::pt(100_000.0), target));
  }
}
