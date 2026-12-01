//! 縦組版 — ブロック列をページへ配置する

mod footnote_packing;
mod page_draft;
mod paragraph_plan;
mod region_cursor;

use std::fmt;

use footnote_packing::{
  FootnoteCharges, FootnoteDemand, LineFootnoteFit, fit_line_footnotes, footnote_area_full, pack_footnotes,
  split_pending,
};
use itertools::izip;
use page_draft::{PageDraft, PendingTableFragment};
use paragraph_plan::plan_paragraph_lines;
use region_cursor::RegionCursor;
use tracing::debug;

use crate::{
  document::NodeId,
  length::{Length, LengthOverflow},
  project::ProjectPath,
  typeset::{
    boxes::{
      self, Align, Block, FootnoteBody, Galley, HBox, Line, MathRowNumber, Page, PlacedBlock, PlacedMathNumber,
      PlacedTableRule, SubfigureLine, SubfiguresBox, TableBoundary, TableBox, TableRowFragment,
    },
    error::ElementOverflow,
    geometry::PageGeometry,
    observe,
  },
};

/// はみ出しとみなす超過量の下限（0.1pt。TeX の `\hfuzz` / `\vfuzz` の既定値と同じ）。
///
/// 両端揃えの伸縮を箱ごとに sp へ丸めた誤差で、段幅ちょうどの行が数 sp 超えることがあるため。
const OVERFLOW_TOLERANCE: Length = Length::from_sp(6554);

/// 内容が配置先の段・ページに収まらないまま配置された事実。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::typeset) struct Overflow {
  /// はみ出しが起きたページの 0 起点 index（この [`break_pages`] 呼び出しが返すページ列の中での位置。
  /// 前付け・後付けを連結した物理ページ番号ではない）
  pub page_index: usize,
  /// はみ出し方
  pub kind: OverflowKind,
}

/// [`Overflow`] のはみ出し方
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::typeset) enum OverflowKind {
  /// 1 行に付いた脚注群が、空のリージョンでもページ全高に収まらなかった（出現順）
  FootnoteLine {
    /// はみ出した脚注群の表示番号と、それぞれが帰属する `\footnote` コマンド
    footnotes: Vec<(u32, NodeId)>,
  },
  /// 繰越脚注の先頭 1 行がページ全高を超えた
  FootnoteSingleLine {
    /// はみ出した脚注の表示番号
    number: u32,
    /// はみ出した脚注が帰属する `\footnote` コマンド
    origin: NodeId,
  },
  /// 行（本文・合成行・脚注本体）が段の幅か実効の本文下限を超えた
  Line {
    /// 行を含む要素（脚注本体の行は `\footnote` コマンド）。単一のソース要素に対応しない生成物は `None`
    origin: Option<NodeId>,
    /// 行の内容の要約（識別用）
    excerpt: String,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
  },
  /// 画像が利用幅（段の幅から引用・リストの字下げを引いた幅）か実効の本文下限を超えた
  Image {
    /// `\image` コマンド
    origin: NodeId,
    /// 画像ファイルへのパス
    path: ProjectPath,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
  },
  /// ディスプレイ数式の本体が利用幅（段の幅から引用・リストの字下げを引いた幅）か実効の本文下限を超えた（行番号は測らない）
  Math {
    /// 数式環境
    origin: NodeId,
    /// 数式本体の要約（識別用）
    excerpt: String,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
  },
  /// 表の幅が利用幅（段の幅から引用・リストの字下げを引いた幅）を超えた（表 1 個につき 1 件。最初の行が着地したページに記録する）
  Table {
    /// 表環境
    origin: NodeId,
    /// 超過量
    excess: Length,
  },
  /// 表の行が段の幅か実効の本文下限を超えた
  TableRow {
    /// `\row`
    origin: NodeId,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
  },
}

/// はみ出しの方向
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverflowAxis {
  /// 段の右端を超えた
  Horizontal,
  /// 実効の本文下限を超えた
  Vertical,
}

impl fmt::Display for OverflowAxis {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    return f.write_str(match self {
      OverflowAxis::Horizontal => "horizontally",
      OverflowAxis::Vertical => "vertically",
    });
  }
}

/// `extent` が `limit` を [`OVERFLOW_TOLERANCE`] より大きく超えていれば、その超過量を返す
fn excess(extent: Length, limit: Length) -> Result<Option<Length>, LengthOverflow> {
  let over = extent.try_sub(limit)?;
  return Ok((over > OVERFLOW_TOLERANCE).then_some(over));
}

/// 縦組版の内部状態（組んでいる区画のジオメトリ・確定ページ列・カーソル・脚注の予約と繰越）
struct PageComposer {
  /// 確定済みページ
  pages: Vec<Page>,
  /// 現在ページの配置台帳
  draft: PageDraft,
  /// リージョン内のカーソル（位置・底辺基準フラグ・脚注予約）
  cursor: RegionCursor,
  /// 組んでいる区画のジオメトリ。区画の寸法（段数・段間・段幅を含む）はすべてここから読み、構築後は書き換えない
  geom: PageGeometry,
  /// 現在の段インデックス（0 = 左段）
  col: usize,
  /// 現在リージョン（段）に集約された脚注（出現順、行分割済み）
  region_footnotes: Vec<PendingFootnote>,
  /// 次リージョンへ繰り越す脚注の残り（出現順）。
  carry: Vec<PendingFootnote>,
  /// 収まらないまま配置した内容の記録（検出順＝ページ順）。積むのは確定した配置だけで、段落の配置計画と脚注の
  /// 詰め込みは widow / orphan 補正で立て直されるので、はみ出した事実を `bool` で返すだけにする
  overflows: Vec<Overflow>,
}

/// 現在リージョンに集約された脚注 1 個（行分割済み、未確定座標）
struct PendingFootnote {
  /// 行分割済みの本体（リージョンに積まれた時点では、そのリージョンに置く分だけに切り詰め済み）
  body: FootnoteBody,
  /// 前リージョンからの繰越（続き）か
  continued: bool,
}

impl PageComposer {
  /// 区画 `geom` の先頭ページの初期状態で `PageComposer` を生成する
  fn new(geom: PageGeometry) -> Self {
    return PageComposer {
      pages: Vec::new(),
      draft: PageDraft::new(),
      cursor: RegionCursor {
        y: geom.margin_top,
        at_edge: false,
        footnote_reserved: Length::ZERO,
      },
      geom,
      col: 0,
      region_footnotes: Vec::new(),
      carry: Vec::new(),
      overflows: Vec::new(),
    };
  }

  /// 現在の段の左端 x オフセット（本文左端基準）。段 `k` は `k * (段幅 + 段間)` だけ右へ寄る
  fn column_offset(&self) -> Result<Length, LengthOverflow> {
    #[expect(
      clippy::cast_precision_loss,
      reason = "段インデックスは実用上 0〜1 で、f32 で精度を失う桁数にならない"
    )]
    let col = self.col as f32;
    return self.geom.column_width.try_add(self.geom.column_gap)?.try_scale(f64::from(col));
  }

  /// ページ下限を超えたときの遷移。次の段があれば改段、なければ改ページし、繰越脚注を新リージョンへ詰める
  /// （内容の無いページではどちらもしない。[`PageComposer::next_region`]）。
  fn advance_region(&mut self) -> Result<(), ElementOverflow> {
    // リージョンの確定は特定の要素に帰属しない（繰越脚注の溢れだけが脚注の起点を持つ）
    let page_level = |LengthOverflow| return ElementOverflow { origin: None };
    // 下端揃えの対象は満杯で閉じるリージョンだけ（強制改ページ・最終ページは `flush = false` で閉じる）
    self.end_region(true).map_err(page_level)?;
    self.next_region().map_err(page_level)?;
    return self.seed_carry();
  }

  /// 次のリージョン（段 / ページ）へ移るだけの遷移（リージョン確定・繰越の詰め込みは行わない）。
  /// 本文 block も確定脚注も無いページでは段も進めない（白紙ページを作らないのと同じく、白紙の段を作らない）
  fn next_region(&mut self) -> Result<(), LengthOverflow> {
    if self.col + 1 < self.geom.num_columns && self.draft.has_content() {
      self.col += 1;
      self.cursor.y = self.geom.margin_top;
      self.cursor.at_edge = false;
      return Ok(());
    }
    return self.start_new_page();
  }

  /// 強制改ページ（[`Block::PageBreak`]）。新ページを開始し、繰越脚注を詰める。
  fn force_new_page(&mut self) -> Result<(), ElementOverflow> {
    self.start_new_page().map_err(|LengthOverflow| return ElementOverflow { origin: None })?;
    return self.seed_carry();
  }

  /// 繰越脚注（`carry`）を新しいリージョンの脚注エリアの先頭へ 1 リージョンぶん詰める。本文を置く前のリージョン
  /// 入口で詰めるので本文を追い出さず、先頭の脚注は収まらなくても 1 行以上置くので繰越は有限回で尽きる。
  fn seed_carry(&mut self) -> Result<(), ElementOverflow> {
    let page_level = |LengthOverflow| return ElementOverflow { origin: None };
    if self.carry.is_empty() {
      return Ok(());
    }
    let charges = FootnoteCharges::of(&self.geom);
    let demands: Vec<FootnoteDemand> =
      self.carry.iter().map(|pending| return footnote_demand(&pending.body)).collect::<Result<_, _>>()?;
    // はみ出しの記録に使う繰越先頭の表示番号と起源（`pack_footnotes` が `overflowed` を立てるのは
    // 先頭の脚注に限られる）
    let (leading_number, leading_origin) = (self.carry[0].body.number, self.carry[0].body.origin);
    // 繰越は「そのページの自前の脚注より前」に置くので、常にエリア先頭（`base_reserved` = 0）から詰める
    let Some(packing) = pack_footnotes(
      &demands,
      Length::ZERO,
      self.geom.page_limit.try_sub(self.geom.margin_top).map_err(page_level)?,
      charges,
      false,
    )
    .map_err(page_level)?
    else {
      unreachable!("packing carried-over lines forces at least one line at the start, so the result is never None");
    };
    if packing.overflowed {
      self.record(OverflowKind::FootnoteSingleLine {
        number: leading_number,
        origin: leading_origin,
      });
    }
    self.cursor.footnote_reserved = packing.height;
    let mut rest = Vec::new();
    for (pending, &placed) in std::mem::take(&mut self.carry).into_iter().zip(&packing.splits) {
      let (head, tail) = split_pending(pending, placed);
      if let Some(head) = head {
        self.push_region_footnote(head)?;
      }
      if let Some(tail) = tail {
        rest.push(tail);
      }
    }
    self.carry = rest;
    return Ok(());
  }

  /// 現在ページを確定し、新しいページを開始する
  fn start_new_page(&mut self) -> Result<(), LengthOverflow> {
    // 強制改ページは `advance_region` を経ないので、残っている脚注をここで確定させる
    // （`advance_region` 経由では確定済みで、この二重呼び出しは無害）
    self.end_region(false)?;
    // 本文 block も確定脚注も無ければ白紙ページを作らない。未解決アンカーは `draft` が持ち越す
    if !self.draft.has_content() {
      return Ok(());
    }
    self.pages.push(self.draft.take_page(&self.geom));
    self.cursor.y = self.geom.margin_top;
    self.cursor.at_edge = false;
    self.col = 0;
    return Ok(());
  }

  /// 全ブロックの配置後に最終ページを確定し、ページ列とはみ出し記録を返す
  fn finish(mut self) -> Result<(Vec<Page>, Vec<Overflow>), ElementOverflow> {
    let page_level = |LengthOverflow| return ElementOverflow { origin: None };
    // 末尾に残った未解決アンカーは現在カーソル位置（現在の段の左端）で解決する
    let x = self.column_offset().map_err(page_level)?;
    self.draft.land_anchors(x, self.cursor.y);
    self.end_region(false).map_err(page_level)?;
    // 文書末尾の行で分割された脚注の繰越を、繰越だけのリージョンへ尽きるまで出す
    // （[`PageComposer::seed_carry`] は 1 リージョンぶんしか詰めない）
    while !self.carry.is_empty() {
      self.next_region().map_err(page_level)?;
      self.seed_carry()?;
      self.end_region(false).map_err(page_level)?;
    }
    // 本文も確定脚注も無い末尾ページは push しない（`start_new_page` と同じ述語）。ただし 1 ページも
    // 確定していなければ push する（空文書でも最低 1 ページを返す `break_pages` の事後条件のため）。
    if self.pages.is_empty() || self.draft.has_content() {
      self.pages.push(self.draft.take_page(&self.geom));
    }
    return Ok((self.pages, self.overflows));
  }

  /// はみ出しを現在ページの記録として積む。
  ///
  /// `page_index` は確定済みページ数なので、改リージョン後（着地ページが確定してから）呼ぶこと。
  fn record(&mut self, kind: OverflowKind) {
    self.overflows.push(Overflow {
      page_index: self.pages.len(),
      kind,
    });
  }

  /// 幅 `available` の領域の左端を基準にした右端 `right` がその幅を、下端 `bottom` が下限 `limit` を超えていれば、
  /// 横 → 縦の順に `kind(方向, 超過量)` を記録する
  fn record_extent_overflow(
    &mut self,
    right: Length,
    available: Length,
    bottom: Length,
    limit: Length,
    kind: impl Fn(OverflowAxis, Length) -> OverflowKind,
  ) -> Result<(), LengthOverflow> {
    let overflows = [
      (OverflowAxis::Horizontal, excess(right, available)?),
      (OverflowAxis::Vertical, excess(bottom, limit)?),
    ];
    for (axis, over) in overflows {
      if let Some(excess) = over {
        self.record(kind(axis, excess));
      }
    }
    return Ok(());
  }

  /// `origin` に帰属する段左端基準の行 `line`（下端 `bottom`）のはみ出しを、下限 `limit` に対して記録する
  fn record_line_overflow(
    &mut self,
    line: &Line,
    bottom: Length,
    limit: Length,
    origin: Option<NodeId>,
  ) -> Result<(), LengthOverflow> {
    let column_width = self.geom.column_width;
    return self.record_extent_overflow(line.width_without_hanging()?, column_width, bottom, limit, |axis, excess| {
      return OverflowKind::Line {
        origin,
        excerpt: observe::summarize_line(line),
        axis,
        excess,
      };
    });
  }

  /// 現在リージョンに置く脚注を積む。本体の各行が段の幅を超えていれば記録する
  ///
  /// 脚注の行は着地したリージョンでちょうど 1 回ここを通る（繰越の残りは次のリージョンで改めて積まれる）。
  /// 縦のはみ出しは脚注の詰め込み（[`OverflowKind::FootnoteLine`] / [`OverflowKind::FootnoteSingleLine`]）が記録する。
  fn push_region_footnote(&mut self, head: PendingFootnote) -> Result<(), ElementOverflow> {
    let at = |LengthOverflow| {
      return ElementOverflow {
        origin: Some(head.body.origin),
      };
    };
    for line in &head.body.lines {
      let over = excess(line.width_without_hanging().map_err(at)?, self.geom.column_width).map_err(at)?;
      if let Some(excess) = over {
        self.record(OverflowKind::Line {
          origin: Some(head.body.origin),
          excerpt: observe::summarize_line(line),
          axis: OverflowAxis::Horizontal,
          excess,
        });
      }
    }
    self.region_footnotes.push(head);
    return Ok(());
  }

  /// 現在リージョン（段）を確定する。下端揃えの配分と脚注の確定座標化は `draft` が行う
  ///
  /// 脚注は `flush` を問わずリージョンが閉じるたびに確定する（強制改ページ・最終ページでも落とさない）。
  /// `region_footnotes` は [`pack_footnotes`] の決めた行数へ切り詰め済み。
  fn end_region(&mut self, flush: bool) -> Result<(), LengthOverflow> {
    let footnotes = std::mem::take(&mut self.region_footnotes);
    let had_footnotes = !footnotes.is_empty();
    let column_x = self.column_offset()?;
    let region_limit = self.cursor.region_limit(&self.geom)?;
    self.draft.close_region(&self.geom, column_x, region_limit, flush, footnotes)?;
    if had_footnotes {
      self.cursor.footnote_reserved = Length::ZERO;
    }
    return Ok(());
  }
}

/// ブロック列をページへ配置し、確定ページ列とはみ出し記録を返す。
///
/// はみ出しは着地が確定した行（脚注本体を含む）・画像・ディスプレイ数式について、横の上限（行は段の幅、画像・
/// 数式は字下げを引いた利用幅）と実効の本文下限を基準に軸ごとに記録する。表は利用幅に対する幅（表 1 個につき 1 件）と、行ごとの横（折り返すセルの行の超過）・縦（空の領域でも
/// 入らない行帯）を測る。
/// 表の行の脚注は本文の行と同じく `FootnoteLine` を記録する。
pub(in crate::typeset) fn break_pages(galley: Galley) -> Result<(Vec<Page>, Vec<Overflow>), ElementOverflow> {
  let (geometry, blocks) = galley.into_parts();
  let geom = &geometry;
  // 改ページの判断（生成物・ページ単位の計算）は特定の要素に帰属しない
  let page_level = |LengthOverflow| return ElementOverflow { origin: None };
  let mut composer = PageComposer::new(*geom);
  let block_count = blocks.len();
  let mut blocks = blocks;

  // 分割禁止（Block::KeepWithNext）で連結された keep グループの先頭で一度だけ、末尾ブロックの先頭が見出しと同じ
  // リージョンに乗るかを判定し、収まらなければグループごと次リージョンへ送る（内容の無いページでは送らない）
  let mut i = 0;
  let mut gated_end: Option<usize> = None;
  while i < blocks.len() {
    if gated_end.is_none_or(|e| return i > e)
      && is_content_block(&blocks[i])
      && let Some(end) = keep_group_end(&blocks, i)
    {
      if keep_group_orphaned(composer.cursor, !composer.carry.is_empty(), &composer.geom, &blocks[i..=end])?
        && !composer.cursor.at_region_top(&composer.geom)
      {
        composer.advance_region()?;
      }
      gated_end = Some(end);
    }
    // 表の後ろに分割禁止で連結された範囲（置き換えた後の `blocks[i]` は内容ブロックでないので先に取る）
    let kept_end = match blocks[i] {
      Block::Table { .. } => keep_group_end(&blocks, i),
      _ => None,
    };
    let block = std::mem::replace(
      &mut blocks[i],
      Block::Glue {
        natural: Length::ZERO,
        stretch: Length::ZERO,
      },
    );
    match block {
      Block::Paragraph {
        origin,
        lines,
        leading,
      } => {
        place_paragraph(&mut composer, lines, leading, origin)?;
      },
      Block::ComposedLine {
        origin,
        line,
        leading,
      } => {
        place_single_line(&mut composer, line, leading, origin)?;
      },
      // アキは cursor.at_edge を変えない
      Block::Glue { natural, stretch } => {
        composer.draft.pass_stretch(stretch).map_err(page_level)?;
        composer.cursor.y = composer.cursor.y.try_add(natural).map_err(page_level)?;
      },
      Block::PageBreak => composer.force_new_page()?,
      // 分割禁止は keep グループの連結マーカーで、ゲート（keep_group_*）が処理済み
      Block::KeepWithNext => {},
      Block::Image {
        origin,
        path,
        page_index,
        width,
        height,
        target_dpi,
        indent,
        right_indent,
        align,
      } => {
        let at = |LengthOverflow| {
          return ElementOverflow {
            origin: Some(origin),
          };
        };
        if composer.cursor.overflows(height, &composer.geom).map_err(at)? {
          composer.advance_region()?;
        }
        let col_off = composer.column_offset().map_err(at)?;
        let y = composer.cursor.y;
        let limit = composer.cursor.region_limit(&composer.geom).map_err(at)?;
        let available = boxes::usable_width(composer.geom.column_width, indent, right_indent).map_err(at)?;
        let offset = align.offset(available, width).map_err(at)?;
        composer
          .record_extent_overflow(
            offset.try_add(width).map_err(at)?,
            available,
            y.try_add(height).map_err(at)?,
            limit,
            |axis, excess| {
              return OverflowKind::Image {
                origin,
                path: path.clone(),
                axis,
                excess,
              };
            },
          )
          .map_err(at)?;
        let x = col_off.try_add(indent).map_err(at)?.try_add(offset).map_err(at)?;
        composer.draft.place_block(
          PlacedBlock::Image {
            path,
            page_index,
            x,
            y,
            width,
            height,
            target_dpi,
          },
          col_off,
          y,
        );
        composer.cursor = composer.cursor.below(height).map_err(at)?;
      },
      Block::Subfigures { grid, indent } => place_subfigures(&mut composer, grid, indent)?,
      Block::Table {
        table,
        indent,
        right_indent,
        align,
      } => {
        let available =
          boxes::usable_width(composer.geom.column_width, indent, right_indent).map_err(|LengthOverflow| {
            return ElementOverflow {
              origin: Some(table.origin),
            };
          })?;
        let kept_after = kept_end.map_or(&[][..], |end| return &blocks[i + 1..=end]);
        place_table(&mut composer, table, indent, available, align, kept_after)?;
        composer.cursor.at_edge = true;
      },
      Block::Math {
        origin,
        body,
        numbers,
        numbers_on_right,
        indent,
        right_indent,
        align,
      } => {
        let available =
          boxes::usable_width(composer.geom.column_width, indent, right_indent).map_err(|LengthOverflow| {
            return ElementOverflow {
              origin: Some(origin),
            };
          })?;
        place_math_block(&mut composer, body, numbers, numbers_on_right, align, indent, available, origin)?;
      },
      // アンカーはゼロサイズで、次の実ブロックの確定座標で解決する
      Block::Anchor(id) => {
        composer.draft.defer_anchor(id);
      },
    }
    i += 1;
  }

  let (pages, overflows) = composer.finish()?;
  debug!(block_count, page_count = pages.len(), "broke the pages");
  return Ok((pages, overflows));
}

/// widow/orphan 制御でまとめて送る最小行数。
const MIN_LINES_AT_BREAK: usize = 2;

/// 内容ブロック（実際の高さを占め、リージョン配置の対象になるブロック）か。
fn is_content_block(block: &Block) -> bool {
  return match block {
    Block::Paragraph { .. }
    | Block::Table { .. }
    | Block::Image { .. }
    | Block::Subfigures { .. }
    | Block::ComposedLine { .. }
    | Block::Math { .. } => true,
    Block::Glue { .. } | Block::PageBreak | Block::KeepWithNext | Block::Anchor(_) => false,
  };
}

/// `blocks[start]` が keep-with-next グループの先頭なら、グループ末尾（最後の内容ブロック）の
/// index を返す（純粋・幾何非依存）。
fn keep_group_end(blocks: &[Block], start: usize) -> Option<usize> {
  if !is_content_block(&blocks[start]) {
    return None;
  }
  let mut end = start;
  loop {
    let mut saw_forbid = false;
    let mut next_content = None;
    let mut j = end + 1;
    while j < blocks.len() {
      match &blocks[j] {
        Block::KeepWithNext => saw_forbid = true,
        Block::PageBreak => break,
        Block::Paragraph { .. }
        | Block::Table { .. }
        | Block::Image { .. }
        | Block::Subfigures { .. }
        | Block::ComposedLine { .. }
        | Block::Math { .. } => {
          next_content = Some(j);
          break;
        },
        Block::Glue { .. } | Block::Anchor(_) => {},
      }
      j += 1;
    }
    match next_content {
      Some(k) if saw_forbid => end = k,
      _ => break,
    }
  }
  return if end > start { Some(end) } else { None };
}

/// ブロックの溢れを帰属させる要素。`Glue` / `PageBreak` / `KeepWithNext` / `Anchor` は要素に帰属しない
fn block_origin(block: &Block) -> Option<NodeId> {
  return match block {
    Block::Paragraph { origin, .. } | Block::ComposedLine { origin, .. } => *origin,
    Block::Image { origin, .. } | Block::Math { origin, .. } => Some(*origin),
    Block::Table { table, .. } => Some(table.origin),
    Block::Subfigures { grid, .. } => Some(grid.origin),
    Block::Glue { .. } | Block::PageBreak | Block::KeepWithNext | Block::Anchor(_) => None,
  };
}

/// 段落以外の内容ブロック 1 個の配置判定
struct AtomicPlacement {
  /// ブロックを次リージョンへ送るか
  starts_region: bool,
  /// 送らずに置いた場合の配置後カーソル。ブロックの後ろへ続く内容をこのカーソルから計画できないときは `None`
  cursor_after: Option<RegionCursor>,
}

/// 段落以外の内容ブロック（画像・副図の並び・数式・合成行・表）をカーソル `cursor` から置くときの判定（純粋関数）。
///
/// 表と副図の並びの脚注本体（行分割済みの行の `footnotes`）は、送るかの判定と、置いた後のカーソルの脚注予約に含める
/// （実配置と同じ判定関数を通す）。
fn plan_atomic(block: &Block, cursor: RegionCursor, geom: &PageGeometry) -> Result<AtomicPlacement, ElementOverflow> {
  let at = |LengthOverflow| {
    return ElementOverflow {
      origin: block_origin(block),
    };
  };
  match block {
    Block::Image { height, .. } => {
      return Ok(AtomicPlacement {
        starts_region: cursor.overflows(*height, geom).map_err(at)?,
        cursor_after: Some(cursor.below(*height).map_err(at)?),
      });
    },
    Block::Subfigures { grid, .. } => {
      let demands = subfigure_footnote_demands(grid)?;
      return Ok(AtomicPlacement {
        starts_region: defers_unbreakable_table(cursor, grid.height, &demands, geom).map_err(at)?,
        cursor_after: below_with_footnotes(cursor, grid.height, &demands, geom).map_err(at)?,
      });
    },
    Block::Math { body, .. } => {
      let height = body.height.try_add(body.depth).map_err(at)?;
      return Ok(AtomicPlacement {
        starts_region: cursor.defers_unbreakable(height, geom).map_err(at)?,
        cursor_after: Some(cursor.below(height).map_err(at)?),
      });
    },
    Block::ComposedLine { line, leading, .. } => {
      return Ok(AtomicPlacement {
        starts_region: cursor.line_overflows(line, geom).map_err(at)?,
        cursor_after: Some(cursor.after_line(cursor.line_baseline(line).map_err(at)?, *leading).map_err(at)?),
      });
    },
    Block::Table { table, .. } => {
      let total = table.height().map_err(at)?;
      let demands = table_footnote_demands(table)?;
      // 分割可能な表は、先頭行が送られるか、ヘッダ行だけの断片が残るので表の先頭から送るかで決まる（`place_table` と
      // 同じ判定）
      let starts_region = if table.breakable {
        first_deferred_opening_row(cursor, table, geom)? == Some(0) || defers_table_head(cursor, table, geom)?
      } else {
        defers_unbreakable_table(cursor, total, &demands, geom).map_err(at)?
      };
      // 本体行が 2 行以上の分割できる表は割れると配置後のカーソルが成り立たない。表の後ろの keep は表の最終行との連結で、
      // `place_table` が最終行を置く時点で判定する（本体行が 1 行以下なら最終行を送ると前に見出しかヘッダだけが残るので、
      // 表全体を計画する）
      let cursor_after = if moves_last_row_for_kept(table) {
        None
      } else {
        below_with_footnotes(cursor, total, &demands, geom).map_err(at)?
      };
      return Ok(AtomicPlacement {
        starts_region,
        cursor_after,
      });
    },
    Block::Paragraph { .. } => {
      unreachable!("paragraphs are handled by keep_group_orphaned through plan_paragraph_lines")
    },
    Block::Glue { .. } | Block::PageBreak | Block::KeepWithNext | Block::Anchor(_) => {
      unreachable!("non-content blocks are rejected by the is_content_block guard in the caller")
    },
  }
}

/// keep グループを現在のカーソルから配置したとき、末尾の内容ブロックの先頭が見出しと別リージョンに
/// 落ちる（= 見出しが孤立する）かを返す純粋関数。リージョン改は行わず、孤立するなら `true`。判定は実配置と同じ計画
/// （段落は `plan_paragraph_lines`、それ以外は [`plan_atomic`]）を空回しして `starts_region` を読むだけで、実効下限や
/// 行送りを自前で導き直さない（脚注予約のあるリージョンでも実配置と食い違わない）。計画は配置後のカーソルを持たない
/// ブロック（[`AtomicPlacement::cursor_after`] が `None`）で打ち切り、そのブロックが送られるかだけを読む。
fn keep_group_orphaned(
  mut cursor: RegionCursor,
  mut carry_pending: bool,
  geom: &PageGeometry,
  group: &[Block],
) -> Result<bool, ElementOverflow> {
  let Some(last_content) = group.iter().rposition(is_content_block) else {
    return Ok(false);
  };
  let charges = FootnoteCharges::of(geom);
  for (gi, block) in group.iter().enumerate() {
    let at = |LengthOverflow| {
      return ElementOverflow {
        origin: block_origin(block),
      };
    };
    match block {
      Block::Glue { natural, .. } => {
        cursor.y = cursor.y.try_add(*natural).map_err(at)?;
      },
      Block::Paragraph { lines, leading, .. } => {
        let demands: Vec<Vec<FootnoteDemand>> =
          lines.iter().map(|line| return footnote_demands(&line.footnotes)).collect::<Result<_, _>>()?;
        let (plan, truncated) = plan_paragraph_lines(
          lines,
          cursor,
          *leading,
          geom.margin_top,
          geom.page_limit,
          &demands,
          charges,
          true,
          carry_pending,
        )
        .map_err(at)?;
        if gi == last_content {
          // 本文は先頭行が見出しと同じリージョンに乗るかだけを見る。先頭リージョンに最小行数を残せない
          // ときの送り（orphan）と短い段落を丸ごと送る widow 補正は、計画の `starts_region` に反映済み。
          // 計画が空（繰越で先頭行すら入らない）なら実配置は改リージョンする
          return Ok(!lines.is_empty() && plan.first().is_none_or(|placement| return placement.starts_region));
        }
        // 見出しは全行が同じリージョンに乗るか。打ち切られて残った行は実配置では次リージョンへ送られる
        if plan.len() < lines.len() || plan.iter().any(|placement| return placement.starts_region) {
          return Ok(true);
        }
        cursor = match plan.last() {
          Some(last) => RegionCursor {
            footnote_reserved: last.reserved_after,
            ..cursor
          }
          .after_line(last.baseline, *leading),
          None => cursor.after_line(cursor.y, *leading),
        }
        .map_err(at)?;
        // 最終行で脚注が分割された（打ち切られたが行は残っていない）なら、以降は繰越を抱えて計画する
        carry_pending |= truncated;
      },
      _ if is_content_block(block) => {
        let placement = plan_atomic(block, cursor, geom)?;
        match placement.cursor_after {
          Some(after) if gi != last_content && !placement.starts_region => cursor = after,
          _ => return Ok(placement.starts_region),
        }
      },
      _ => {},
    }
  }
  return Ok(false);
}

/// 1 行（または表の 1 行）に付いた脚注から、分割可能な需要を作る（`footnotes` と同順・同長）
fn footnote_demands(footnotes: &[FootnoteBody]) -> Result<Vec<FootnoteDemand>, ElementOverflow> {
  return footnotes.iter().map(footnote_demand).collect();
}

/// 行分割済みの脚注本体を、まだ分割も繰越もしていない脚注にする
fn unplaced(body: FootnoteBody) -> PendingFootnote {
  return PendingFootnote {
    body,
    continued: false,
  };
}

/// 脚注 1 個の需要を作る。行の高さの積み上げが溢れたら、その脚注の起点を返す
fn footnote_demand(footnote: &FootnoteBody) -> Result<FootnoteDemand, ElementOverflow> {
  return FootnoteDemand::new(&footnote.lines, footnote.leading).map_err(|LengthOverflow| {
    return ElementOverflow {
      origin: Some(footnote.origin),
    };
  });
}

/// 確定済みの段落の行をベースライン送りで配置する
fn place_paragraph(
  composer: &mut PageComposer,
  mut lines: Vec<Line>,
  leading: Length,
  origin: Option<NodeId>,
) -> Result<(), ElementOverflow> {
  let at = |LengthOverflow| return ElementOverflow { origin };
  // 脚注の需要は widow/orphan の再フローや chunk の再計画で再計算しない
  // （脚注の構成は改リージョン点の選び方で変わらないため）
  let charges = FootnoteCharges::of(&composer.geom);
  let mut demands: Vec<Vec<FootnoteDemand>> =
    lines.iter().map(|line| return footnote_demands(&line.footnotes)).collect::<Result<_, _>>()?;
  // 段落を前から chunk 単位で確定する。繰越が生じない段落ではループは 1 周で終わる
  let mut last_baseline = composer.cursor.y;
  let mut is_paragraph_start = true;
  while !lines.is_empty() {
    let (plan, truncated) = plan_paragraph_lines(
      &lines,
      composer.cursor,
      leading,
      composer.geom.margin_top,
      composer.geom.page_limit,
      &demands,
      charges,
      is_paragraph_start,
      !composer.carry.is_empty(),
    )
    .map_err(at)?;
    let chunk_len = plan.len();
    if chunk_len == 0 {
      // 繰越がこのリージョンを埋め尽くして先頭行すら入らない（＝本文 0 行のリージョン）。
      // 改リージョンして繰越を 1 リージョンぶん減らしてから計画し直す。`pack_footnotes` が
      // 繰越を必ず 1 行以上進めるので、この再試行は有限回で終わる
      composer.advance_region()?;
      continue;
    }
    let chunk_lines: Vec<Line> = lines.drain(..chunk_len).collect();
    demands.drain(..chunk_len);
    for (mut line, placement) in izip!(chunk_lines, plan) {
      // 脚注は行から外して予約・分割・繰越へ渡す。着地する行は脚注を持たない
      let footnotes: Vec<PendingFootnote> = std::mem::take(&mut line.footnotes).into_iter().map(unplaced).collect();
      if placement.starts_region {
        composer.advance_region()?;
      }
      if placement.overflowed {
        composer.record(OverflowKind::FootnoteLine {
          footnotes: footnotes.iter().map(|footnote| return (footnote.body.number, footnote.body.origin)).collect(),
        });
      }
      let baseline = placement.baseline;
      last_baseline = baseline;
      // 縦の下限はこの行自身の脚注予約を足す前のもの（行自身の脚注のはみ出しは `FootnoteLine` が記録する）
      let limit = composer.cursor.region_limit(&composer.geom).map_err(at)?;
      composer
        .record_line_overflow(&line, baseline.try_add(line.depth).map_err(at)?, limit, origin)
        .map_err(at)?;
      let col_off = composer.column_offset().map_err(at)?;
      line.shift_x(col_off).map_err(at)?;
      for (footnote, &placed) in footnotes.into_iter().zip(&placement.own_splits) {
        let (head, tail) = split_pending(footnote, placed);
        if let Some(head) = head {
          composer.push_region_footnote(head)?;
        }
        if let Some(tail) = tail {
          composer.carry.push(tail);
        }
      }
      composer.cursor.footnote_reserved = placement.reserved_after;
      // 行の着地が確定した。未解決アンカー（段落先頭でだけ非空）はこの行の上端で解決される
      composer.draft.place_line(line, baseline, col_off).map_err(at)?;
    }
    is_paragraph_start = false;
    // 続きが無い（段落末尾の行で分割した）場合の繰越は、次のブロックの改リージョンか
    // [`PageComposer::finish`] が拾う
    if truncated && !lines.is_empty() {
      composer.advance_region()?;
    }
  }
  composer.cursor = composer.cursor.after_line(last_baseline, leading).map_err(at)?;
  return Ok(());
}

/// 合成済みの単一行（[`Block::ComposedLine`]）を 1 行として配置する
fn place_single_line(
  composer: &mut PageComposer,
  mut line: Line,
  leading: Length,
  origin: Option<NodeId>,
) -> Result<(), ElementOverflow> {
  let at = |LengthOverflow| return ElementOverflow { origin };
  let mut baseline = composer.cursor.line_baseline(&line).map_err(at)?;
  if composer.cursor.line_overflows(&line, &composer.geom).map_err(at)? {
    composer.advance_region()?;
    baseline = composer.geom.margin_top;
  }
  let limit = composer.cursor.region_limit(&composer.geom).map_err(at)?;
  composer
    .record_line_overflow(&line, baseline.try_add(line.depth).map_err(at)?, limit, origin)
    .map_err(at)?;
  let col_off = composer.column_offset().map_err(at)?;
  line.shift_x(col_off).map_err(at)?;
  composer.draft.place_line(line, baseline, col_off).map_err(at)?;
  composer.cursor = composer.cursor.after_line(baseline, leading).map_err(at)?;
  return Ok(());
}

/// ディスプレイ数式ブロックを、字下げ `indent` から始まる幅 `available` の利用幅の中に配置する（揃え・番号の位置・
/// 横のはみ出しはこの幅で決める）
#[expect(
  clippy::too_many_arguments,
  reason = "数式本体・行番号・揃えの各値は Block::Math から分解した 1 ブロック分で、束ねる中間型を作っても呼び出し側の情報量は減らない"
)]
fn place_math_block(
  composer: &mut PageComposer,
  body: HBox,
  numbers: Vec<MathRowNumber>,
  numbers_on_right: bool,
  align: Align,
  indent: Length,
  available: Length,
  origin: NodeId,
) -> Result<(), ElementOverflow> {
  let at = |LengthOverflow| {
    return ElementOverflow {
      origin: Some(origin),
    };
  };
  let total_height = body.height.try_add(body.depth).map_err(at)?;
  if composer.cursor.defers_unbreakable(total_height, &composer.geom).map_err(at)? {
    composer.advance_region()?;
  }
  let col_off = composer.column_offset().map_err(at)?;
  let top = composer.cursor.y;
  let limit = composer.cursor.region_limit(&composer.geom).map_err(at)?;
  let body_offset = align.offset(available, body.width).map_err(at)?;
  composer
    .record_extent_overflow(
      body_offset.try_add(body.width).map_err(at)?,
      available,
      top.try_add(total_height).map_err(at)?,
      limit,
      |axis, excess| {
        return OverflowKind::Math {
          origin,
          excerpt: observe::summarize_box(&body),
          axis,
          excess,
        };
      },
    )
    .map_err(at)?;

  let number_origin_x = col_off.try_add(indent).map_err(at)?;
  let x = number_origin_x.try_add(body_offset).map_err(at)?;
  let baseline_y = top.try_add(body.height).map_err(at)?;
  let placed_numbers: Vec<PlacedMathNumber> = numbers
    .into_iter()
    .map(|n| {
      let number_x = number_origin_x.try_add(if numbers_on_right {
        available.try_sub(n.content.width)?.max(Length::ZERO)
      } else {
        Length::ZERO
      })?;
      return Ok(PlacedMathNumber {
        content: n.content,
        x: number_x,
        baseline_y: baseline_y.try_sub(n.dy)?,
      });
    })
    .collect::<Result<_, LengthOverflow>>()
    .map_err(at)?;

  // 未解決アンカーは数式の上端（`top`）で解決する（block の baseline ではない）
  composer.draft.place_block(
    PlacedBlock::MathBlock {
      body,
      x,
      baseline_y,
      numbers: placed_numbers,
    },
    col_off,
    top,
  );
  composer.cursor = composer.cursor.below(total_height).map_err(at)?;
  return Ok(());
}

/// 表の行 1 本を置くのに要る高さ `need`（[`FragmentFrame::row_need`]）・脚注の需要 `demands` をカーソルから置くとき、
/// 行と脚注を合わせてリージョンへどう収めるか。
///
/// 実配置（[`place_table_row`]）と keep-with-next の計画（[`plan_atomic`]）が共用する唯一の判定。行を本文の 1 行と同じ
/// 単位として扱い、段落の行と同じ [`fit_line_footnotes`] を通す。脚注の無い行では `Full` ⇔
/// `!cursor.overflows(need, geom)`。
fn fit_table_row(
  cursor: RegionCursor,
  need: Length,
  demands: &[FootnoteDemand],
  geom: &PageGeometry,
) -> Result<LineFootnoteFit, LengthOverflow> {
  return fit_line_footnotes(
    demands,
    cursor.footnote_reserved,
    cursor.y.try_add(need)?,
    geom.page_limit,
    FootnoteCharges::of(geom),
  );
}

/// 行の脚注の需要 `demands` を [`fit_table_row`] の判定 `fit` どおりに置いた後の、リージョンの脚注エリアの高さ。
/// 収まらない（`Rejected`）行ははみ出したまま全行を積む（[`place_table_row`] と同じ）。
fn footnote_area_after_row(
  fit: &LineFootnoteFit,
  demands: &[FootnoteDemand],
  cursor: RegionCursor,
  geom: &PageGeometry,
) -> Result<Length, LengthOverflow> {
  return match fit {
    LineFootnoteFit::Full(area) | LineFootnoteFit::Split(area, _) => Ok(*area),
    LineFootnoteFit::Rejected => footnote_area_full(demands, cursor.footnote_reserved, FootnoteCharges::of(geom)),
  };
}

/// 高さ `height` の塊を、全行の脚注の需要 `demands` を 1 行の脚注とみなした判定（[`fit_table_row`]）どおりに
/// カーソル `cursor` から置いた後のカーソル。塊だけなら予約の無い新しいリージョンに入るが、脚注を全部入れると入らない
/// ときは `None`（脚注はどのリージョンでも分割されるので、後ろへ続く内容を塊と同じリージョンへ揃えられない）。
///
/// 副図の並びは実配置（[`place_subfigures`]）と同じ判定そのもの。表は実配置（[`place_table_row`]）が行ごとに脚注を
/// 積むが、断片を開く行の上の境界は空なので最終行を置いた下端は `cursor.y + height` と一致し、前の行の脚注が全部入る
/// 限り脚注エリアも出現順の同じ詰め込みで一致する。需要が空なら予約は変わらない。
fn below_with_footnotes(
  cursor: RegionCursor,
  height: Length,
  demands: &[FootnoteDemand],
  geom: &PageGeometry,
) -> Result<Option<RegionCursor>, LengthOverflow> {
  let fresh = RegionCursor {
    y: geom.margin_top,
    footnote_reserved: Length::ZERO,
    ..cursor
  };
  let fits_alone = matches!(fit_table_row(fresh, height, &[], geom)?, LineFootnoteFit::Full(_));
  if fits_alone && !matches!(fit_table_row(fresh, height, demands, geom)?, LineFootnoteFit::Full(_)) {
    return Ok(None);
  }
  let fit = fit_table_row(cursor, height, demands, geom)?;
  return Ok(Some(RegionCursor {
    footnote_reserved: footnote_area_after_row(&fit, demands, cursor, geom)?,
    ..cursor.below(height)?
  }));
}

/// 分割可能な表の行 1 本を次リージョンへ送るべきか。`here` は現在リージョンで行を置くのに要る高さ、`fresh` は予約の
/// 無い新しいリージョンで断片を開いて置くのに要る高さ（どちらも [`FragmentFrame::row_need`]）、`demands` は行の脚注の
/// 需要。
///
/// 現在リージョンでは行と脚注が収まらず、新しいリージョンに行だけなら収まるときに送る。行だけでも収まらない行は
/// 送っても改善せず、送ると前のリージョンにヘッダだけが残るので、その場に置く。新しいリージョンで脚注を見ないのは、
/// 空のリージョンに入る行を現在リージョンの下端からはみ出させないため（脚注が入らなければ送り先で `FootnoteLine` を
/// 記録する）。判定は [`fit_table_row`] だけで行い、実配置（[`place_table_row`]）と keep-with-next の計画
/// （[`plan_atomic`]）が共用する。
fn defers_table_row(
  cursor: RegionCursor,
  here: Length,
  demands: &[FootnoteDemand],
  fresh: Length,
  geom: &PageGeometry,
) -> Result<bool, LengthOverflow> {
  let fresh_cursor = RegionCursor {
    y: geom.margin_top,
    footnote_reserved: Length::ZERO,
    ..cursor
  };
  return Ok(
    matches!(fit_table_row(cursor, here, demands, geom)?, LineFootnoteFit::Rejected)
      && !matches!(fit_table_row(fresh_cursor, fresh, &[], geom)?, LineFootnoteFit::Rejected),
  );
}

/// 分割禁止の表（高さ `table_height`、全行の脚注の需要を出現順に並べた `demands`）を次リージョンへ送るべきか。
///
/// 現在リージョンでは今の予約に全行の脚注を積んだ脚注エリアと合わせて収まらず、予約の無い新しいリージョンなら
/// 全行の脚注と合わせて収まるときだけ送る（足さないと、脚注なしでは収まる表が行ループの送りで途中から割れる。
/// 新しいリージョンでも収まらない表は送っても改善しないので、その場に置く）。実配置（[`place_table`]）と
/// keep-with-next の計画（[`plan_atomic`]）が共用する。
fn defers_unbreakable_table(
  cursor: RegionCursor,
  table_height: Length,
  demands: &[FootnoteDemand],
  geom: &PageGeometry,
) -> Result<bool, LengthOverflow> {
  let charges = FootnoteCharges::of(geom);
  let here = footnote_area_full(demands, cursor.footnote_reserved, charges)?;
  let fresh = footnote_area_full(demands, Length::ZERO, charges)?;
  return Ok(
    cursor.y.try_add(table_height)? > geom.page_limit.try_sub(here)?
      && geom.margin_top.try_add(table_height)? <= geom.page_limit.try_sub(fresh)?,
  );
}

/// 副図の並び `grid` を 1 単位としてカーソルから置き、画像と副キャプションの行へ分解する
///
/// 送るかは分割しない表と同じ判定（副キャプションの全行の脚注を含める）で、送った先の脚注エリアが繰越で埋まっていて
/// 並びの脚注が入らなければ表の行と同じくさらに送る。
fn place_subfigures(
  composer: &mut PageComposer,
  mut grid: SubfiguresBox,
  indent: Length,
) -> Result<(), ElementOverflow> {
  let origin = grid.origin;
  let at = |LengthOverflow| {
    return ElementOverflow {
      origin: Some(origin),
    };
  };
  // 副キャプションの脚注は並び全体を脚注付きの 1 行とみなして、表の行（`place_table_row`）と同じ順で予約・分割・繰越する
  let charges = FootnoteCharges::of(&composer.geom);
  let demands = subfigure_footnote_demands(&grid)?;
  // 脚注は行から外して渡す。着地する行は脚注を持たない
  let bodies: Vec<PendingFootnote> = grid
    .lines
    .iter_mut()
    .flat_map(|line| return std::mem::take(&mut line.line.footnotes))
    .map(unplaced)
    .collect();
  let mut fit = fit_table_row(composer.cursor, grid.height, &demands, &composer.geom).map_err(at)?;
  if defers_unbreakable_table(composer.cursor, grid.height, &demands, &composer.geom).map_err(at)? {
    // 新しいリージョンの脚注エリアが繰越で埋まっていて並びの脚注が入らないときは、さらに送る（繰越は送るたびに
    // 1 行以上減るので有限回で尽きる）
    loop {
      composer.advance_region()?;
      let carried = composer.cursor.footnote_reserved > Length::ZERO;
      fit = fit_table_row(composer.cursor, grid.height, &demands, &composer.geom).map_err(at)?;
      if !(carried && matches!(fit, LineFootnoteFit::Rejected)) {
        break;
      }
    }
  }
  let (area, splits) = match fit {
    LineFootnoteFit::Full(area) => (area, demands.iter().map(FootnoteDemand::line_count).collect()),
    LineFootnoteFit::Split(area, splits) => (area, splits),
    // 予約の無いリージョンでも収まらない病的ケース。送っても改善しないので、はみ出したまま置く
    LineFootnoteFit::Rejected => {
      if !bodies.is_empty() {
        composer.record(OverflowKind::FootnoteLine {
          footnotes: bodies.iter().map(|footnote| return (footnote.body.number, footnote.body.origin)).collect(),
        });
      }
      (
        footnote_area_full(&demands, composer.cursor.footnote_reserved, charges).map_err(at)?,
        demands.iter().map(FootnoteDemand::line_count).collect::<Vec<_>>(),
      )
    },
  };

  // 縦の下限は並び自身の脚注予約を足す前のもの（脚注の溢れは `FootnoteLine` が記録する）
  let limit = composer.cursor.region_limit(&composer.geom).map_err(at)?;
  let top = composer.cursor.y;
  let col_off = composer.column_offset().map_err(at)?;
  let left = col_off.try_add(indent).map_err(at)?;
  let SubfiguresBox {
    height,
    frame_width,
    images,
    lines,
    ..
  } = grid;
  for image in images {
    let y = top.try_add(image.y).map_err(at)?;
    composer
      .record_extent_overflow(image.width, frame_width, y.try_add(image.height).map_err(at)?, limit, |axis, excess| {
        return OverflowKind::Image {
          origin: image.origin,
          path: image.path.clone(),
          axis,
          excess,
        };
      })
      .map_err(at)?;
    // 未解決のアンカー（副図の label を含む）は並びの上端で解決させる
    composer.draft.place_block(
      PlacedBlock::Image {
        path: image.path,
        page_index: image.page_index,
        x: left.try_add(image.x).map_err(at)?,
        y,
        width: image.width,
        height: image.height,
        target_dpi: image.target_dpi,
      },
      col_off,
      top,
    );
  }
  for SubfigureLine {
    origin: line_origin,
    mut line,
    frame_x,
    baseline,
  } in lines
  {
    let baseline = top.try_add(baseline).map_err(at)?;
    // 副キャプションは枠の幅で組むので、横のはみ出しは画像と同じく枠に対して測る（段の幅に収まっても隣の副図に重なる）
    composer
      .record_extent_overflow(
        line.width_without_hanging().map_err(at)?,
        frame_width,
        baseline.try_add(line.depth).map_err(at)?,
        limit,
        |axis, excess| {
          return OverflowKind::Line {
            origin: Some(line_origin),
            excerpt: observe::summarize_line(&line),
            axis,
            excess,
          };
        },
      )
      .map_err(at)?;
    line.shift_x(left.try_add(frame_x).map_err(at)?).map_err(at)?;
    composer.draft.place_line(line, baseline, col_off).map_err(at)?;
  }
  for (footnote, placed) in bodies.into_iter().zip(splits) {
    let (head, tail) = split_pending(footnote, placed);
    if let Some(head) = head {
      composer.push_region_footnote(head)?;
    }
    if let Some(tail) = tail {
      composer.carry.push(tail);
    }
  }
  composer.cursor = composer.cursor.below(height).map_err(at)?;
  composer.cursor.footnote_reserved = area;
  return Ok(());
}

/// 副図の並び `grid` の副キャプションの全行の脚注の需要（出現順）
fn subfigure_footnote_demands(grid: &SubfiguresBox) -> Result<Vec<FootnoteDemand>, ElementOverflow> {
  return grid.lines.iter().flat_map(|line| return &line.line.footnotes).map(footnote_demand).collect();
}

/// 表 `table` のヘッダ行と本体行の全脚注の需要（出現順）
fn table_footnote_demands(table: &TableBox) -> Result<Vec<FootnoteDemand>, ElementOverflow> {
  return table
    .head
    .iter()
    .chain(&table.rows)
    .flat_map(|row| return &row.footnotes)
    .map(footnote_demand)
    .collect();
}

/// 表の断片の枠 — 断片を開くときに行の前へ積むもの（上端の枠罫と、本体行なら再掲ヘッダとヘッダ下の罫線）と、
/// 断片を閉じる下端の枠罫
#[derive(Clone)]
struct FragmentFrame<'a> {
  /// 上端の枠罫
  top: TableBoundary,
  /// 再掲ヘッダ（ヘッダ行を置くときは空）
  repeated_head: &'a [TableRowFragment],
  /// 再掲ヘッダの下の罫線（ヘッダ行を置くときは何も無い境界）
  head_bottom: TableBoundary,
  /// 下端の枠罫
  bottom: TableBoundary,
}

impl<'a> FragmentFrame<'a> {
  /// 表 `table` の本体行を置くときの枠
  fn of(table: &'a TableBox) -> Self {
    return FragmentFrame {
      top: table.top.clone(),
      repeated_head: &table.repeated_head,
      head_bottom: table.head_bottom.clone(),
      bottom: table.bottom.clone(),
    };
  }

  /// ヘッダ行を置くときの枠（再掲ヘッダとヘッダ下の罫線を積まない）
  fn for_head_rows(&self) -> Self {
    return FragmentFrame {
      repeated_head: &[],
      head_bottom: TableBoundary::default(),
      ..self.clone()
    };
  }

  /// 断片を開くときに行の前へ積む高さ
  fn opening_height(&self) -> Result<Length, LengthOverflow> {
    let head = self
      .repeated_head
      .iter()
      .try_fold(Length::ZERO, |sum, row| return sum.try_add(row.above.height.try_add(row.height())?))?;
    return self.top.height.try_add(head)?.try_add(self.head_bottom.height);
  }

  /// 行 `row` を積んだときにカーソルが進む高さ — 前に積むもの（`opening` なら断片の頭で、行の上の境界は捨てる。
  /// そうでなければ行の上の境界）+ 行帯
  fn row_advance(&self, row: &TableRowFragment, opening: bool) -> Result<Length, LengthOverflow> {
    let lead = if opening {
      self.opening_height()?
    } else {
      row.above.height
    };
    return lead.try_add(row.height());
  }

  /// 行 `row` を置くのに要る高さ — [`Self::row_advance`] + 下端の枠罫（どの行も断片の最後の行になりうるので予約する）
  fn row_need(&self, row: &TableRowFragment, opening: bool) -> Result<Length, LengthOverflow> {
    return self.row_advance(row, opening)?.try_add(self.bottom.height);
  }
}

/// 表を行断片の単位で配置する（断片ごとに上端・下端の枠罫を引き、改段・改ページ後の先頭に再掲ヘッダを積む）
///
/// 表固有の判断は分割してよいか（`breakable`）と断片の開閉（[`FragmentFrame`]）だけで、断片と境界の中身（列幅・
/// セル余白・罫線の太さと空き・再掲ヘッダの付随情報）は表エンジンが確定済み。ここで足すのは段オフセットと、
/// 字下げ `indent` に利用幅 `available` の中での揃えを足したオフセット（全断片で同じ）と、行の脚注の予約・配置
/// （[`place_table_row`]）。表の幅のはみ出しは利用幅に対して測る。セルの脚注本体は計測の段で区画の段幅に
/// 行分割済み。未解決アンカーは行を持つ最初の断片の着地（[`PageDraft::place_table_fragment`]）で、その断片の上端に
/// 解決する。先頭行の fit 判定より前に解決すると、先頭行が次リージョンへ送られたときアンカーが前リージョンに残る。
///
/// 本体行が 2 行以上の分割できる表は、最終行を後ろに分割禁止で連結されたブロック `kept_after`（無ければ空）と同じ
/// リージョンへ置く（[`defers_last_row_for_kept`]）。ヘッダ付きの表は、ヘッダ行と最初の本体行が別のリージョンに分かれる
/// 位置なら表の先頭から次リージョンへ送る（[`defers_table_head`]）。
fn place_table(
  composer: &mut PageComposer,
  table: TableBox,
  indent: Length,
  available: Length,
  align: Align,
  kept_after: &[Block],
) -> Result<(), ElementOverflow> {
  let table_origin = Some(table.origin);
  let at = |LengthOverflow| {
    return ElementOverflow {
      origin: table_origin,
    };
  };
  // 揃えオフセットは段内のもの（字下げを含む）。段オフセットは着地段が決まる flush 時に断片ごとに足す
  let align_offset = indent.try_add(align.offset(available, table.width).map_err(at)?).map_err(at)?;
  let moves_last_row = moves_last_row_for_kept(&table);
  let defers = if table.breakable {
    defers_table_head(composer.cursor, &table, &composer.geom)?
  } else {
    let demands = table_footnote_demands(&table)?;
    defers_unbreakable_table(composer.cursor, table.height().map_err(at)?, &demands, &composer.geom).map_err(at)?
  };
  if defers {
    composer.advance_region()?;
  }

  let TableBox {
    origin,
    width,
    top,
    head_bottom,
    bottom,
    head,
    repeated_head,
    rows,
    ..
  } = table;
  let body_frame = FragmentFrame {
    top,
    repeated_head: &repeated_head,
    head_bottom,
    bottom,
  };
  // 幅のはみ出しは表 1 個につき 1 件で、最初の断片が着地して `page_index` が着地ページになってから記録する
  // （断片が 1 つも無い表は呼び出し時点のページ）
  let mut width_excess = excess(width, available).map_err(at)?;
  let mut record_width_excess = |composer: &mut PageComposer| {
    if let Some(excess) = width_excess.take() {
      composer.record(OverflowKind::Table { origin, excess });
    }
  };
  let head_frame = body_frame.for_head_rows();
  let mut pending: Option<PendingTableFragment> = None;
  let row_count = head.len() + rows.len();
  let framed_rows = head.into_iter().map(|row| return (row, &head_frame)).chain(rows.into_iter().map(|row| {
    return (row, &body_frame);
  }));
  for (index, (row, frame)) in framed_rows.enumerate() {
    if moves_last_row
      && index + 1 == row_count
      && defers_last_row_for_kept(composer, &row, frame, pending.is_none(), kept_after)?
    {
      close_table_fragment(composer, &mut pending, &frame.bottom, align_offset).map_err(at)?;
      composer.advance_region()?;
    }
    place_table_row(composer, row, frame, &mut pending, align_offset)?;
    record_width_excess(composer);
  }
  record_width_excess(composer);
  close_table_fragment(composer, &mut pending, &body_frame.bottom, align_offset).map_err(at)?;
  return Ok(());
}

/// 開いている断片があれば、下端の枠罫 `bottom` を積んで現在の段へ着地させる（改リージョンの前に呼ぶので段オフセットは
/// 着地段のもの）
fn close_table_fragment(
  composer: &mut PageComposer,
  pending: &mut Option<PendingTableFragment>,
  bottom: &TableBoundary,
  align_offset: Length,
) -> Result<(), LengthOverflow> {
  let Some(mut fragment) = pending.take() else {
    return Ok(());
  };
  stack_boundary(&mut fragment, bottom, &mut composer.cursor.y)?;
  let column_x = composer.column_offset()?;
  return composer.draft.place_table_fragment(fragment, column_x, align_offset);
}

/// 境界 `boundary` を `y` から断片へ積み、`y` を境界の高さだけ進める
fn stack_boundary(
  fragment: &mut PendingTableFragment,
  boundary: &TableBoundary,
  y: &mut Length,
) -> Result<(), LengthOverflow> {
  fragment.rules.extend(boundary.place(Length::ZERO, *y)?);
  *y = y.try_add(boundary.height)?;
  return Ok(());
}

/// 行 `row` を行帯上端 `top` に断片へ積み、その内側の境界の罫線も同じ位置から足す
fn stack_row(fragment: &mut PendingTableFragment, row: TableRowFragment, top: Length) -> Result<(), LengthOverflow> {
  let rules = row
    .rules
    .iter()
    .map(|rule| {
      return Ok(PlacedTableRule {
        y: rule.y.try_add(top)?,
        ..*rule
      });
    })
    .collect::<Result<Vec<_>, LengthOverflow>>()?;
  fragment.rules.extend(rules);
  fragment.rows.push((row, top));
  return Ok(());
}

/// 表 `table` の後ろに分割禁止で連結された内容を、表の最終行との連結として扱うか（[`defers_last_row_for_kept`]）。
///
/// 分割できて、最終行を送っても前に本体行が残る表だけ。それ以外の表は keep グループの計画が表全体を通す。
fn moves_last_row_for_kept(table: &TableBox) -> bool { return table.breakable && table.rows.len() >= 2; }

/// 表の最終行 `row` を、後ろに分割禁止で連結されたブロック `kept_after` がこのリージョンで孤立しないよう次リージョンへ
/// 送るべきか。`opening` は `row` が新しい断片を開くか。
///
/// 行がこのリージョンに入らないときは送らない（空のリージョンに入るなら行ループ（[`defers_table_row`]）が送り、入らない
/// なら送っても改善しない）。ここに入る行は空のリージョンにも入る — 現在の断片に断片の頭（再掲ヘッダと同じ高さ）が
/// 積まれているか、行自身が断片を開くので。新しい断片をリージョン先頭で開くときも送らない（送った先もリージョン先頭で
/// 改善しない）。孤立の判定は、行を置いて断片を閉じた後のカーソルから keep グループの計画
/// （[`keep_group_orphaned`]）を空回しする。`row_need` は下端の枠罫まで含むので、そのカーソルは断片を閉じた位置と一致する。
fn defers_last_row_for_kept(
  composer: &PageComposer,
  row: &TableRowFragment,
  frame: &FragmentFrame<'_>,
  opening: bool,
  kept_after: &[Block],
) -> Result<bool, ElementOverflow> {
  let at = |LengthOverflow| {
    return ElementOverflow {
      origin: Some(row.origin),
    };
  };
  let (cursor, geom) = (composer.cursor, &composer.geom);
  if kept_after.is_empty() || (opening && cursor.at_region_top(geom)) {
    return Ok(false);
  }
  let demands = footnote_demands(&row.footnotes)?;
  let here = frame.row_need(row, opening).map_err(at)?;
  let fit = fit_table_row(cursor, here, &demands, geom).map_err(at)?;
  if matches!(fit, LineFootnoteFit::Rejected) {
    return Ok(false);
  }
  let after = RegionCursor {
    y: cursor.y.try_add(here).map_err(at)?,
    at_edge: true,
    footnote_reserved: footnote_area_after_row(&fit, &demands, cursor, geom).map_err(at)?,
  };
  let carry_pending = !composer.carry.is_empty() || matches!(fit, LineFootnoteFit::Split(..));
  return keep_group_orphaned(after, carry_pending, geom, kept_after);
}

/// 分割可能な表 `table` の断片の頭の単位（ヘッダ行すべてと最初の本体行。ヘッダが無ければ最初の本体行だけ）を
/// カーソル `cursor` から行ループ（[`place_table_row`]）と同じ判定（[`defers_table_row`]）で空回しし、最初に次リージョンへ
/// 送られる行の単位内の位置を返す（どの行も送られなければ `None`）。
///
/// 行を置いた後のカーソルは実配置と同じく、行帯の下端と、行の脚注を積んだ脚注エリア。
fn first_deferred_opening_row(
  cursor: RegionCursor,
  table: &TableBox,
  geom: &PageGeometry,
) -> Result<Option<usize>, ElementOverflow> {
  let body_frame = FragmentFrame::of(table);
  let head_frame = body_frame.for_head_rows();
  let unit = table
    .head
    .iter()
    .map(|row| return (row, &head_frame))
    .chain(table.rows.first().map(|row| return (row, &body_frame)));
  let mut cursor = cursor;
  for (index, (row, frame)) in unit.enumerate() {
    let at = |LengthOverflow| {
      return ElementOverflow {
        origin: Some(row.origin),
      };
    };
    let demands = footnote_demands(&row.footnotes)?;
    let opening = index == 0;
    let here = frame.row_need(row, opening).map_err(at)?;
    let fresh = frame.row_need(row, true).map_err(at)?;
    if defers_table_row(cursor, here, &demands, fresh, geom).map_err(at)? {
      return Ok(Some(index));
    }
    let fit = fit_table_row(cursor, here, &demands, geom).map_err(at)?;
    cursor = RegionCursor {
      y: cursor.y.try_add(frame.row_advance(row, opening).map_err(at)?).map_err(at)?,
      footnote_reserved: footnote_area_after_row(&fit, &demands, cursor, geom).map_err(at)?,
      ..cursor
    };
  }
  return Ok(None);
}

/// 分割可能な表 `table` を、前のリージョンにヘッダ行だけの断片を残さないよう表の先頭から次リージョンへ送るべきか。
///
/// 断片の頭の単位（[`first_deferred_opening_row`]）がここでは 2 行目以降で割れ、予約の無い新しいリージョンなら割れずに
/// 入るときだけ送る。先頭行自身が送られるときは行ループが送り、新しいリージョンでも割れる単位は送っても改善しないので、
/// その場に置く。実配置（[`place_table`]）と keep-with-next の計画（[`plan_atomic`]）が共用する。
fn defers_table_head(cursor: RegionCursor, table: &TableBox, geom: &PageGeometry) -> Result<bool, ElementOverflow> {
  if !first_deferred_opening_row(cursor, table, geom)?.is_some_and(|index| return index > 0) {
    return Ok(false);
  }
  let fresh = RegionCursor {
    y: geom.margin_top,
    footnote_reserved: Length::ZERO,
    ..cursor
  };
  return Ok(first_deferred_opening_row(fresh, table, geom)?.is_none());
}

/// 表の行 1 本を、その脚注（`row.footnotes`）と合わせて現在リージョンへ置く
///
/// 断片が開いていなければ開き（`frame` の上端の枠罫と、本体行なら再掲ヘッダとヘッダ下の罫線を積む）、行の上の境界は
/// 捨てる — 断片の上端は枠罫の持ち場。開いていれば行の上の境界を積む。収まりはどちらも下端の枠罫を予約して判定する。
/// 送るとき（[`defers_table_row`]）は、開いている断片を閉じて改リージョンし、新しい断片を開くとして判定し直す。
/// 新リージョンの脚注エリアが繰越で埋まっていて入らないときは、断片を開かずにさらに送る（ヘッダだけのリージョンを
/// 作って繰越の脚注と重ねない。繰越は送るたびに 1 行以上減るので有限回で尽きる）。送った先でも脚注が入らない行と、
/// 予約の無い新リージョンに行だけでも入らないので送らなかった行は、本文の行と同じくはみ出しを記録して置く。
/// 脚注の予約・分割・繰越は段落の行の確定（`place_paragraph`）と同じ順で行う。
fn place_table_row(
  composer: &mut PageComposer,
  mut row: TableRowFragment,
  frame: &FragmentFrame<'_>,
  pending: &mut Option<PendingTableFragment>,
  align_offset: Length,
) -> Result<(), ElementOverflow> {
  let row_origin = Some(row.origin);
  let at = |LengthOverflow| return ElementOverflow { origin: row_origin };
  let charges = FootnoteCharges::of(&composer.geom);
  let demands = footnote_demands(&row.footnotes)?;
  // 脚注は行から外して予約・分割・繰越へ渡す。断片へ積む行は脚注を持たない
  let bodies: Vec<PendingFootnote> = std::mem::take(&mut row.footnotes).into_iter().map(unplaced).collect();
  let height = row.height();
  let fresh = frame.row_need(&row, true).map_err(at)?;
  let here = frame.row_need(&row, pending.is_none()).map_err(at)?;
  let mut fit = fit_table_row(composer.cursor, here, &demands, &composer.geom).map_err(at)?;
  if defers_table_row(composer.cursor, here, &demands, fresh, &composer.geom).map_err(at)? {
    loop {
      close_table_fragment(composer, pending, &frame.bottom, align_offset).map_err(at)?;
      composer.advance_region()?;
      let carried = composer.cursor.footnote_reserved > Length::ZERO;
      fit = fit_table_row(composer.cursor, fresh, &demands, &composer.geom).map_err(at)?;
      if !(carried && matches!(fit, LineFootnoteFit::Rejected)) {
        break;
      }
    }
  }
  let (area, splits) = match fit {
    LineFootnoteFit::Full(area) => (area, demands.iter().map(FootnoteDemand::line_count).collect()),
    LineFootnoteFit::Split(area, splits) => (area, splits),
    // 予約の無いリージョンでも収まらない病的ケース。送っても改善しないので、はみ出したまま置く
    LineFootnoteFit::Rejected => {
      if !bodies.is_empty() {
        composer.record(OverflowKind::FootnoteLine {
          footnotes: bodies.iter().map(|footnote| return (footnote.body.number, footnote.body.origin)).collect(),
        });
      }
      (
        footnote_area_full(&demands, composer.cursor.footnote_reserved, charges).map_err(at)?,
        demands.iter().map(FootnoteDemand::line_count).collect::<Vec<_>>(),
      )
    },
  };
  // 縦は行自身の脚注予約を足す前の下限で、収まり判定と同じく下端の枠罫の予約まで測る（本文の行と同じ。脚注の
  // 溢れは `FootnoteLine` が記録する）
  let limit = composer.cursor.region_limit(&composer.geom).map_err(at)?;
  let opening = pending.is_none();
  let cursor_y = composer.cursor.y;
  let fragment = pending.get_or_insert_with(|| {
    return PendingTableFragment {
      top_y: cursor_y,
      rows: Vec::new(),
      rules: Vec::new(),
    };
  });
  let mut y = cursor_y;
  if opening {
    stack_boundary(fragment, &frame.top, &mut y).map_err(at)?;
    for head_row in frame.repeated_head {
      stack_boundary(fragment, &head_row.above, &mut y).map_err(at)?;
      stack_row(fragment, head_row.clone(), y).map_err(at)?;
      y = y.try_add(head_row.height()).map_err(at)?;
    }
    stack_boundary(fragment, &frame.head_bottom, &mut y).map_err(at)?;
  } else {
    stack_boundary(fragment, &row.above, &mut y).map_err(at)?;
  }
  let top = y;
  let (origin, overrun) = (row.origin, row.overrun);
  stack_row(fragment, row, top).map_err(at)?;
  composer.cursor.y = top.try_add(height).map_err(at)?;
  let row_overflows = [
    (OverflowAxis::Horizontal, excess(overrun, Length::ZERO).map_err(at)?),
    (
      OverflowAxis::Vertical,
      excess(top.try_add(height).map_err(at)?.try_add(frame.bottom.height).map_err(at)?, limit).map_err(at)?,
    ),
  ];
  for (axis, over) in row_overflows {
    if let Some(excess) = over {
      composer.record(OverflowKind::TableRow {
        origin,
        axis,
        excess,
      });
    }
  }
  for (footnote, placed) in bodies.into_iter().zip(splits) {
    let (head, tail) = split_pending(footnote, placed);
    if let Some(head) = head {
      composer.push_region_footnote(head)?;
    }
    if let Some(tail) = tail {
      composer.carry.push(tail);
    }
  }
  composer.cursor.footnote_reserved = area;
  return Ok(());
}

#[cfg(test)]
mod tests {
  use std::iter;

  use super::{
    ElementOverflow, FootnoteCharges, FootnoteDemand, Galley, Overflow, OverflowAxis, OverflowKind, PageGeometry,
    RegionCursor, break_pages, is_content_block, keep_group_end, pack_footnotes, page_draft::placed_block_bottom,
  };
  use crate::{
    document::NodeId,
    length::Length,
    project::{FontFace, FontType, ProjectPath},
    publication::GlyphRun,
    semantics::{HeadingKey, LabelId},
    source::SourceId,
    typeset::boxes::{
      Align, AnchorId, Block, FootnoteBody, FootnoteId, HBox, HBoxContent, IndexTerm, Line, LineLink, LinkTarget,
      MathRowNumber, Page, PlacedBlock, PlacedFootnote, PlacedHBox, PlacedLink, PlacedTableRow, PlacedTableRule,
      SubfigureImage, SubfigureLine, SubfiguresBox, TableBoundary, TableBox, TableRowFragment,
    },
  };

  /// テスト入力のブロック列と版面から区画を作る
  fn galley_of(blocks: Vec<Block>, geom: &PageGeometry) -> Galley {
    let mut galley = Galley::new(*geom);
    galley.extend(blocks);
    return galley;
  }

  /// 値域内のテスト入力を `break_pages` で組む
  fn break_pages_in_range(blocks: Vec<Block>, geom: &PageGeometry) -> (Vec<Page>, Vec<Overflow>) {
    return break_pages(galley_of(blocks, geom)).expect("テストの寸法は値域内");
  }

  /// pt 値から `Length` を作る短縮子
  fn pt(value: f32) -> Length { return Length::pt(value); }

  /// pt 値の `Vec` を `Length` の `Vec` に変換する短縮子
  fn pts(values: &[f32]) -> Vec<Length> { return values.iter().map(|v| return Length::pt(*v)).collect(); }

  /// `Length` が pt 値 `expected` に（sp 丸め精度内で）一致するか
  fn close(actual: Length, expected: f32) -> bool { return (actual.to_pt() - expected).abs() < 1e-3; }

  /// ページごとの本文行数を採取するヘルパ
  fn line_counts(pages: &[Page]) -> Vec<usize> {
    return pages.iter().map(|p| return page_baselines(p).len()).collect();
  }

  /// テスト用ジオメトリ（`margin_top=10`, `page_limit=50`、単段）
  fn test_geometry() -> PageGeometry {
    return PageGeometry {
      content_origin_x: Length::ZERO,
      margin_top: Length::pt(10.0),
      page_limit: Length::pt(50.0),
      num_columns: 1,
      column_gap: Length::pt(0.0),
      column_width: Length::pt(100.0),
      margin_right: Length::ZERO,
      flush_bottom: false,
      footnote_top_margin: Length::ZERO,
      footnote_rule_length: Length::ZERO,
      footnote_rule_thickness: Length::ZERO,
      footnote_rule_color: None,
      footnote_rule_gap: Length::pt(4.0),
      background_color: None,
    };
  }

  /// テスト用 2 段ジオメトリ（`num_columns=2`, `column_gap=10`）。
  /// 段幅 45・段オフセット(右段) 55。
  fn two_column_geometry() -> PageGeometry {
    return PageGeometry {
      num_columns: 2,
      column_gap: Length::pt(10.0),
      column_width: Length::pt(45.0),
      ..test_geometry()
    };
  }

  /// テストの段落が帰属する HIR ノードの ID
  fn paragraph_origin() -> NodeId { return NodeId::for_test(SourceId::new(0), 1); }

  /// テストの画像（[`image_block`]）が帰属する `\image` コマンドの ID
  fn image_origin() -> NodeId { return NodeId::for_test(SourceId::new(0), 2); }

  /// テストのディスプレイ数式（[`math_block`]）が帰属する数式環境の ID
  fn math_origin() -> NodeId { return NodeId::for_test(SourceId::new(0), 3); }

  /// [`footnote_item`] が作る `number` 番の脚注が帰属する `\footnote` コマンドの ID
  fn footnote_origin(number: u32) -> NodeId { return NodeId::for_test(SourceId::new(0), 100 + number); }

  /// 幅 `width`・高さ `height`・深さ `depth` の、テキストを持たない箱
  fn wide_hbox(width: f32, height: f32, depth: f32) -> HBox {
    return HBox {
      content: HBoxContent::Atom(Vec::new()),
      width: pt(width),
      height: pt(height),
      depth: pt(depth),
    };
  }

  /// 幅 `width`・高さ `height`・深さ `depth` の箱 1 個を `dx = 0` に置いた行（脚注・リンク・索引語なし）
  fn box_line(width: f32, height: f32, depth: f32) -> Line {
    return Line {
      boxes: vec![PlacedHBox {
        hbox: wide_hbox(width, height, depth),
        dx: Length::ZERO,
        dy: Length::ZERO,
      }],
      height: pt(height),
      depth: pt(depth),
      links: Vec::new(),
      footnotes: Vec::new(),
      index_marks: Vec::new(),
      hanging: Length::ZERO,
    };
  }

  /// 幅 10・高さ 8・深さ 2 の箱 1 個だけの行
  fn body_line() -> Line { return box_line(10.0, 8.0, 2.0); }

  /// `target` へのリンクが 幅 10・高さ 8・深さ 2 の箱を `count` 個（`dx = 0, 10, ...`）覆う行
  fn linked_line(target: LinkTarget, count: u8) -> Line {
    let boxes = (0..count)
      .map(|i| {
        return PlacedHBox {
          hbox: wide_hbox(10.0, 8.0, 2.0),
          dx: pt(10.0 * f32::from(i)),
          dy: Length::ZERO,
        };
      })
      .collect();
    return Line {
      boxes,
      links: vec![LineLink {
        target,
        x0: Length::ZERO,
        x1: pt(10.0 * f32::from(count)),
      }],
      ..body_line()
    };
  }

  /// 行列から行送り 12pt の段落を作る
  fn paragraph(lines: Vec<Line>) -> Block {
    return Block::Paragraph {
      origin: None,
      lines,
      leading: Length::pt(12.0),
    };
  }

  /// `n` 行の合成段落を作る
  fn paragraph_of_lines(n: usize) -> Block { return paragraph(iter::repeat_n(body_line(), n).collect()); }

  /// 行 `body` を本体に持つ脚注（`index = number - 1`）を作るテストヘルパ
  fn footnote_item(number: u32, body: Vec<Line>, leading: Length) -> FootnoteBody {
    return FootnoteBody {
      origin: footnote_origin(number),
      number,
      index: number - 1,
      lines: body,
      leading,
    };
  }

  /// ページの脚注のうち、[`footnote_item`] に渡した番号の脚注（`index = number - 1`）を返す
  fn footnote_numbered(page: &Page, number: u32) -> Option<&PlacedFootnote> {
    return page.footnotes.iter().find(|f| return f.index + 1 == number);
  }

  /// 1 行だけの段落（widow/orphan 補正の対象外）を作る。行に `footnotes` を付けられる
  fn single_line_paragraph(footnotes: Vec<FootnoteBody>) -> Block {
    return paragraph(vec![Line {
      footnotes,
      ..body_line()
    }]);
  }

  /// ページの脚注のうち、指定番号の本体行ベースライン列を返す
  fn footnote_baselines(page: &Page, number: u32) -> Vec<Length> {
    return footnote_numbered(page, number)
      .expect("指定番号の脚注があるはず")
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Line { baseline_y, .. } => return Some(*baseline_y),
        _ => return None,
      })
      .collect();
  }

  /// 索引語（`word`・読み `reading`）を作るテストヘルパ
  fn index_term(word: &str, reading: Option<&str>) -> IndexTerm {
    return IndexTerm {
      word: word.to_string(),
      reading: reading.map(str::to_string),
    };
  }

  /// 索引語を 1 つ持つ 1 行の段落を作る
  fn indexed_paragraph(word: &str, reading: Option<&str>) -> Block {
    return paragraph(vec![Line {
      index_marks: vec![index_term(word, reading)],
      ..body_line()
    }]);
  }

  #[test]
  fn index_entries_collected_per_page_in_order() {
    let geom = test_geometry();
    let blocks = vec![indexed_paragraph("A", None), indexed_paragraph("B", None)];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].index_entries.len(), 2);
    assert_eq!(pages[0].index_entries[0].word, "A");
    assert_eq!(pages[0].index_entries[1].word, "B");
  }

  #[test]
  fn index_entries_different_reading_are_separate_entries() {
    let geom = test_geometry();
    let blocks = vec![
      indexed_paragraph("語", None),
      indexed_paragraph("語", Some("よみ")),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].index_entries.len(), 2);
  }

  /// `lines` 行の脚注本体を作り、`at` 行目（0 起点）の行頭に索引マーカーを置く
  fn footnote_of_lines_with_index_at(number: u32, lines: usize, at: usize, word: &str) -> FootnoteBody {
    let body = (0..lines)
      .map(|i| {
        return if i == at {
          Line {
            index_marks: vec![index_term(word, None)],
            ..body_line()
          }
        } else {
          body_line()
        };
      })
      .collect();
    return footnote_item(number, body, pt(12.0));
  }

  #[test]
  fn index_entries_in_footnote_body_land_on_the_footnote_page() {
    let geom = test_geometry();
    let blocks = vec![single_line_paragraph(vec![
      footnote_of_lines_with_index_at(1, 1, 0, "脚注語"),
    ])];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].index_entries.len(), 1, "{:?}", pages[0].index_entries);
    assert_eq!(pages[0].index_entries[0].word, "脚注語");
  }

  #[test]
  fn index_entries_in_carried_footnote_lines_land_on_the_carry_page() {
    // 4 行の脚注は 3 行目までが 1 ページ目、4 行目が繰越
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines_with_index_at(1, 4, 3, "繰越語")]),
      single_line_paragraph(vec![]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2);
    assert!(
      pages[0].index_entries.is_empty(),
      "マーカーの行は繰越されたので 1 ページ目には無い: {:?}",
      pages[0].index_entries
    );
    assert_eq!(pages[1].index_entries.len(), 1, "{:?}", pages[1].index_entries);
    assert_eq!(pages[1].index_entries[0].word, "繰越語");
  }

  /// `lines` 行の脚注本体を作り、`at` 行目（0 起点）の箱を外部リンクで挟む
  fn footnote_of_lines_with_link_at(number: u32, lines: usize, at: usize, uri: &str) -> FootnoteBody {
    let body = (0..lines)
      .map(|i| {
        return if i == at {
          linked_line(LinkTarget::External(uri.to_string()), 1)
        } else {
          body_line()
        };
      })
      .collect();
    return footnote_item(number, body, pt(12.0));
  }

  /// ページのリンクのうち、指定 URI の外部リンクだけを返す
  fn external_links<'a>(page: &'a Page, uri: &str) -> Vec<&'a PlacedLink> {
    return page
      .links
      .iter()
      .filter(|link| return matches!(&link.target, LinkTarget::External(u) if u == uri))
      .collect();
  }

  #[test]
  fn links_in_footnote_body_land_on_the_footnote_page() {
    let geom = test_geometry();
    let blocks = vec![single_line_paragraph(vec![footnote_of_lines_with_link_at(
      1,
      1,
      0,
      "https://example.com",
    )])];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    // 本文中の脚注マーカーも内部リンクを作るので、外部リンクだけを取り出して見る
    assert_eq!(pages.len(), 1);
    let links = external_links(&pages[0], "https://example.com");
    assert_eq!(links.len(), 1, "{:?}", pages[0].links);
    let baseline = footnote_baselines(&pages[0], 1)[0];
    assert!(close(links[0].x, 0.0));
    assert!(close(links[0].y, baseline.to_pt() - 8.0), "行 box の上端に一致するはず: {:?}", links[0]);
    assert!(close(links[0].width, 10.0));
    assert!(close(links[0].height, 10.0));
  }

  #[test]
  fn links_in_carried_footnote_lines_land_on_the_carry_page() {
    // 4 行の脚注は 3 行目までが 1 ページ目、4 行目が繰越
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines_with_link_at(
        1,
        4,
        3,
        "https://example.com",
      )]),
      single_line_paragraph(vec![]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2);
    assert!(
      external_links(&pages[0], "https://example.com").is_empty(),
      "リンクの行は繰越されたので 1 ページ目には無い: {:?}",
      pages[0].links
    );
    let links = external_links(&pages[1], "https://example.com");
    assert_eq!(links.len(), 1, "{:?}", pages[1].links);
    let baseline = *footnote_baselines(&pages[1], 1).last().expect("繰越断片に行があるはず");
    assert!(close(links[0].y, baseline.to_pt() - 8.0), "繰越先の行 box の上端に一致するはず: {:?}", links[0]);
  }

  #[test]
  fn index_entries_in_table_body_cells_land_on_the_row_page() {
    // 5 行の表は 2 ページに分かれる
    let geom = test_geometry();
    let table = table_box(
      vec![table_row("HEAD")],
      (0..5).map(|i| return with_index(table_row(&format!("R{i}")), &format!("W{i}"))).collect(),
    );

    let (pages, _) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &geom,
    );

    assert_eq!(pages.len(), 2, "{pages:?}");
    let words: Vec<Vec<&str>> = pages
      .iter()
      .map(|page| return page.index_entries.iter().map(|e| return e.word.as_str()).collect())
      .collect();
    assert!(!words[0].is_empty() && !words[1].is_empty(), "両ページに行があるはず: {words:?}");
    let all: Vec<&str> = words.concat();
    assert_eq!(all, vec!["W0", "W1", "W2", "W3", "W4"], "行の順序どおりに 1 回ずつ: {words:?}");
  }

  #[test]
  fn index_entries_split_across_pages_are_not_merged() {
    let geom = test_geometry();
    let blocks = vec![
      indexed_paragraph("語", None),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      indexed_paragraph("語", None),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{:?}", line_counts(&pages));
    assert_eq!(pages[0].index_entries.len(), 1);
    assert_eq!(pages[1].index_entries.len(), 1);
  }

  #[test]
  fn index_mark_does_not_affect_page_layout() {
    let geom = test_geometry();
    let with_marks = vec![
      indexed_paragraph("A", None),
      single_line_paragraph(vec![]),
      indexed_paragraph("B", Some("びー")),
      single_line_paragraph(vec![]),
    ];
    let without_marks = vec![
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
    ];

    let (with_pages, _) = break_pages_in_range(with_marks, &geom);
    let (without_pages, _) = break_pages_in_range(without_marks, &geom);

    assert_eq!(line_counts(&with_pages), line_counts(&without_pages));
    for (with_page, without_page) in with_pages.iter().zip(&without_pages) {
      assert_eq!(page_baselines(with_page), page_baselines(without_page));
    }
  }

  #[test]
  fn footnote_places_at_page_bottom_without_overlap() {
    let geom = test_geometry();
    let blocks = vec![single_line_paragraph(vec![footnote_item(
      1,
      vec![body_line()],
      pt(12.0),
    )])];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1);
    let body_baseline = page_baselines(&pages[0])[0];
    assert!(close(body_baseline, 10.0), "body baseline={}", body_baseline.to_pt());
    let footnote_baseline = footnote_baselines(&pages[0], 1)[0];
    assert!(footnote_baseline.to_pt() > body_baseline.to_pt() + 2.0, "脚注が本文より下にあるはず");
    assert!(footnote_baseline.to_pt() <= geom.page_limit.to_pt(), "脚注が page_limit を超えないはず");
  }

  #[test]
  fn line_with_overflowing_footnote_moves_to_next_page_with_it() {
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![footnote_item(2, vec![body_line(), body_line()], pt(12.0))]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(page_baselines(&pages[0]), pts(&[10.0, 22.0, 34.0]));
    assert!(pages[0].footnotes.is_empty(), "1 ページ目に脚注が漏れてはいけない");
    let body_baseline = page_baselines(&pages[1])[0];
    assert!(close(body_baseline, 10.0), "2 ページ目先頭 baseline={}", body_baseline.to_pt());
    let footnote_lines = footnote_baselines(&pages[1], 2);
    assert_eq!(footnote_lines.len(), 2, "脚注本体は 2 行");
    assert!(footnote_lines[0].to_pt() > body_baseline.to_pt() + 2.0, "脚注が本文より下にあるはず");
    assert!(footnote_lines[1].to_pt() > footnote_lines[0].to_pt(), "脚注本体は出現順に積まれる");
    assert!(footnote_lines[1].to_pt() <= geom.page_limit.to_pt() + 1e-3, "脚注が page_limit を超えないはず");
  }

  #[test]
  fn multiple_footnotes_on_same_page_stack_in_order() {
    let geom = test_geometry();
    let blocks = vec![single_line_paragraph(vec![
      footnote_item(1, vec![body_line()], pt(12.0)),
      footnote_item(2, vec![body_line()], pt(12.0)),
    ])];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].footnotes.len(), 2);
    assert_eq!(pages[0].footnotes[0].index, 0);
    assert_eq!(pages[0].footnotes[1].index, 1);
    let first = footnote_baselines(&pages[0], 1)[0];
    let second = footnote_baselines(&pages[0], 2)[0];
    assert!(second.to_pt() > first.to_pt(), "脚注 2 は脚注 1 より下");
  }

  /// `lines` 行の本体を持つ脚注マーカーを作る（各行は [`body_line`] = 高さ 8・深さ 2）
  fn footnote_of_lines(number: u32, lines: usize) -> FootnoteBody {
    return footnote_item(number, iter::repeat_n(body_line(), lines).collect(), pt(12.0));
  }

  /// ページ 1 枚の要約: 本文行数と、脚注ごとの ([`footnote_item`] に渡した番号, 繰越か, 本体行数)
  type PageFootnoteLayout = (usize, Vec<(u32, bool, usize)>);

  /// ページごとの本文行数・脚注構成の要約（分割の連鎖を読みやすく比較する）
  fn footnote_layout(pages: &[Page]) -> Vec<PageFootnoteLayout> {
    return pages
      .iter()
      .map(|page| {
        let footnotes = page
          .footnotes
          .iter()
          .map(|f| {
            let lines = f.blocks.iter().filter(|b| return matches!(b, PlacedBlock::Line { .. })).count();
            return (f.index + 1, f.continued, lines);
          })
          .collect();
        return (page_baselines(page).len(), footnotes);
      })
      .collect();
  }

  #[test]
  fn long_footnote_splits_and_carries_remainder_to_next_page() {
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 4)]),
      single_line_paragraph(vec![]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(footnote_layout(&pages), vec![(1, vec![(1, false, 3)]), (1, vec![(1, true, 1)])], "{pages:?}");
    assert_eq!(page_baselines(&pages[0]), pts(&[10.0]));
    assert_eq!(footnote_baselines(&pages[0], 1), pts(&[24.0, 36.0, 48.0]));
    let carried = footnote_baselines(&pages[1], 1)[0];
    assert!(carried.to_pt() > 12.0, "繰越が本文と重ならないはず: {}", carried.to_pt());
    assert!(carried.to_pt() + 2.0 <= geom.page_limit.to_pt() + 1e-3, "繰越が page_limit を超えないはず");
    let anchors_on: fn(&Page) -> usize = |page| {
      return page
        .anchors
        .iter()
        .filter(|a| return matches!(&a.id, AnchorId::Footnote(id) if *id == FootnoteId::new(0)))
        .count();
    };
    assert_eq!(anchors_on(&pages[0]), 1, "{:?}", pages[0].anchors);
    assert_eq!(anchors_on(&pages[1]), 0, "繰越側にアンカーは無いはず: {:?}", pages[1].anchors);
  }

  #[test]
  fn carried_footnote_stacks_before_own_footnote_of_the_page() {
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 4)]),
      single_line_paragraph(vec![footnote_of_lines(2, 1)]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(
      footnote_layout(&pages),
      vec![
        (1, vec![(1, false, 3)]),
        (1, vec![(1, true, 1), (2, false, 1)])
      ],
      "{pages:?}"
    );
    let carried = footnote_baselines(&pages[1], 1)[0];
    let own = footnote_baselines(&pages[1], 2)[0];
    assert!(own.to_pt() > carried.to_pt(), "自前の脚注 2 は繰越より下に積まれるはず");
  }

  #[test]
  fn long_footnote_carries_across_multiple_pages() {
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 10)]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(
      footnote_layout(&pages),
      vec![
        (1, vec![(1, false, 3)]),
        (1, vec![(1, true, 3)]),
        (1, vec![(1, true, 3)]),
        (1, vec![(1, true, 1)]),
      ],
      "{pages:?}"
    );
    let total: usize =
      footnote_layout(&pages).iter().flat_map(|(_, f)| return f.clone()).map(|(_, _, n)| return n).sum();
    assert_eq!(total, 10, "脚注の行が欠落しないはず");
  }

  #[test]
  fn footnote_split_on_last_line_is_drained_at_document_end() {
    let geom = test_geometry();
    let blocks = vec![single_line_paragraph(vec![footnote_of_lines(1, 4)])];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(footnote_layout(&pages), vec![(1, vec![(1, false, 3)]), (0, vec![(1, true, 1)])], "{pages:?}");
  }

  /// 版面が 14pt しかないページ（脚注 1 行 = 10pt + 固定費 4pt すら入らない）
  fn cramped_geometry() -> PageGeometry {
    return PageGeometry {
      page_limit: pt(24.0),
      ..test_geometry()
    };
  }

  /// 高さ `height` pt・深さ 2pt の箱 1 個の行（1 行がページ全高を超える脚注を作るため）
  fn tall_line(height: f32) -> Line { return box_line(10.0, height, 2.0); }

  #[test]
  fn footnotes_on_the_same_overflowing_line_are_reported_together() {
    let geom = cramped_geometry();
    let blocks = vec![single_line_paragraph(vec![
      footnote_of_lines(1, 1),
      footnote_of_lines(2, 1),
    ])];

    let (pages, overflows) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "はみ出しても配置は続くので 1 ページに収まる: {pages:?}");
    assert_eq!(
      overflows,
      vec![Overflow {
        page_index: 0,
        kind: OverflowKind::FootnoteLine {
          footnotes: vec![(1, footnote_origin(1)), (2, footnote_origin(2))]
        },
      }],
      "1 行のはみ出しは 1 件で、その行の脚注番号を出現順に並べるはず"
    );
  }

  #[test]
  fn each_overflowing_line_is_reported_once_in_page_order() {
    // 各行に脚注が付き、widow/orphan 補正で計画が立て直される長さの段落
    let geom = cramped_geometry();
    let lines = (1..=3u32)
      .map(|number| {
        return Line {
          footnotes: vec![footnote_of_lines(number, 1)],
          ..body_line()
        };
      })
      .collect();
    let blocks = vec![paragraph(lines)];

    let (_, overflows) = break_pages_in_range(blocks, &geom);

    let recorded: Vec<(usize, Vec<u32>)> = overflows
      .iter()
      .map(|overflow| {
        let OverflowKind::FootnoteLine { footnotes } = &overflow.kind else {
          panic!("行のはみ出しとして記録されるはず: {overflow:?}");
        };
        return (overflow.page_index, footnotes.iter().map(|(number, _)| return *number).collect());
      })
      .collect();
    assert_eq!(
      recorded,
      vec![(0, vec![1]), (1, vec![2]), (2, vec![3])],
      "はみ出しは行ごとに 1 件ずつ、ページ昇順で並ぶはず"
    );
  }

  #[test]
  fn carried_footnote_line_overflow_is_reported_once_per_page_it_lands_on() {
    // 繰越の 2 行がどちらもページ全高を超える（1 ページに 1 行ずつ置かれる）
    let geom = test_geometry();
    let footnote = footnote_item(1, vec![body_line(), tall_line(40.0), tall_line(40.0)], pt(12.0));
    let blocks = vec![single_line_paragraph(vec![footnote])];

    let (pages, overflows) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 3, "繰越は次ページへ送られる: {pages:?}");
    assert_eq!(
      overflows,
      vec![
        Overflow {
          page_index: 1,
          kind: OverflowKind::FootnoteSingleLine {
            number: 1,
            origin: footnote_origin(1),
          },
        },
        Overflow {
          page_index: 2,
          kind: OverflowKind::FootnoteSingleLine {
            number: 1,
            origin: footnote_origin(1),
          },
        },
      ],
      "繰越が続く限りページごとに記録するはず"
    );
  }

  /// `lines` 行の段落を作り、`at` 行目（0 起点）に脚注を付ける
  fn paragraph_with_footnote_at(lines: usize, at: usize, footnote: FootnoteBody) -> Block {
    let mut footnote = Some(footnote);
    return paragraph(
      (0..lines)
        .map(|i| {
          return Line {
            footnotes: if i == at {
              footnote.take().into_iter().collect()
            } else {
              Vec::new()
            },
            ..body_line()
          };
        })
        .collect(),
    );
  }

  /// ページごとの「本文の下端」と「脚注エリアの上端」を返す（重なり検証用。無ければ `None`）
  fn body_bottom_and_footnote_top(page: &Page) -> (Option<Length>, Option<Length>) {
    let body_bottom = page
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Line { line, baseline_y } => return Some(*baseline_y + line.depth),
        PlacedBlock::Table { rows, .. } => return rows.last().map(|row| return row.top_y + row.height),
        _ => return None,
      })
      .reduce(Length::max);
    let footnote_top = page
      .footnotes
      .iter()
      .flat_map(|f| return &f.blocks)
      .filter_map(|b| match b {
        PlacedBlock::Line { line, baseline_y } => return Some(*baseline_y - line.height),
        PlacedBlock::Rule { y, .. } => return Some(*y),
        _ => return None,
      })
      .reduce(Length::min);
    return (body_bottom, footnote_top);
  }

  /// 全ページで本文と脚注が重なっていないことを表明する
  fn assert_no_body_footnote_overlap(pages: &[Page]) {
    for (index, page) in pages.iter().enumerate() {
      let (Some(body_bottom), Some(footnote_top)) = body_bottom_and_footnote_top(page) else {
        continue;
      };
      assert!(
        footnote_top.to_pt() >= body_bottom.to_pt() - 1e-3,
        "page {index}: 本文の下端 {} と脚注の上端 {} が重なっている",
        body_bottom.to_pt(),
        footnote_top.to_pt()
      );
    }
  }

  #[test]
  fn footnote_splits_mid_paragraph_and_remaining_lines_reflow_after_the_carry() {
    let geom = test_geometry();
    let blocks = vec![paragraph_with_footnote_at(6, 1, footnote_of_lines(1, 4))];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(
      footnote_layout(&pages),
      vec![
        (2, vec![(1, false, 2)]),
        (2, vec![(1, true, 2)]),
        (2, vec![])
      ],
      "{pages:?}"
    );
    assert_eq!(page_baselines(&pages[0]), pts(&[10.0, 22.0]));
    assert_eq!(page_baselines(&pages[1]), pts(&[10.0, 22.0]), "繰越ページでも本文は実効下限まで流れる");
    assert_no_body_footnote_overlap(&pages);
  }

  #[test]
  fn footnote_split_coexists_with_flush_bottom() {
    let geom = flush_geometry();
    let blocks = vec![
      paragraph_of_lines(1),
      Block::Glue {
        natural: Length::ZERO,
        stretch: pt(10.0),
      },
      paragraph_with_footnote_at(4, 0, footnote_of_lines(1, 4)),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let split_pages: Vec<usize> = pages
      .iter()
      .enumerate()
      .filter(|(_, p)| return p.footnotes.iter().any(|f| return f.continued))
      .map(|(i, _)| return i)
      .collect();
    assert!(!split_pages.is_empty(), "脚注が分割されるはず（空振り検知）: {:?}", footnote_layout(&pages));
    assert_no_body_footnote_overlap(&pages);
    for (index, page) in pages.iter().enumerate() {
      for block in page.footnotes.iter().flat_map(|f| return &f.blocks) {
        let bottom = block_bottom(block);
        assert!(
          bottom.to_pt() <= geom.page_limit.to_pt() + 1e-3,
          "page {index}: 脚注が page_limit を超えている: {}",
          bottom.to_pt()
        );
      }
    }
  }

  /// [`placed_block_bottom`] を値域内の入力で呼ぶ
  fn block_bottom(block: &PlacedBlock) -> Length {
    return placed_block_bottom(block).expect("テストの寸法は値域内");
  }

  /// 脚注 1 個ぶんの需要を作るテストヘルパ（各行は [`test_line`] = 高さ 8・深さ 2、行送り 12）
  fn demand_of_lines(count: usize) -> FootnoteDemand {
    return FootnoteDemand::new(&vec![test_line(); count], pt(12.0)).expect("テストの寸法は値域内");
  }

  /// `rule_gap` だけを課金する脚注パラメータ（`test_geometry` と同じ）
  fn gap_only_charges() -> FootnoteCharges {
    return FootnoteCharges {
      rule_gap: pt(4.0),
      ..no_charges()
    };
  }

  #[test]
  fn pack_footnotes_fills_budget_with_as_many_lines_as_fit() {
    let demands = vec![demand_of_lines(4)];

    let packing = pack_footnotes(&demands, Length::ZERO, pt(38.0), gap_only_charges(), true)
      .expect("テストの寸法は値域内")
      .expect("先頭 1 行は入る");

    assert_eq!(packing.splits, vec![3]);
    assert!(close(packing.height, 38.0), "{}", packing.height.to_pt());
  }

  #[test]
  fn pack_footnotes_rejects_when_first_line_does_not_fit() {
    let demands = vec![demand_of_lines(2)];

    let packing =
      pack_footnotes(&demands, Length::ZERO, pt(13.0), gap_only_charges(), true).expect("テストの寸法は値域内");

    assert!(packing.is_none());
  }

  #[test]
  fn pack_footnotes_marks_overflow_when_the_carried_first_line_does_not_fit() {
    // 繰越（`require_first_line = false`）で、先頭脚注の 1 行ぶんも無い予算
    let demands = vec![demand_of_lines(2)];

    let packing = pack_footnotes(&demands, Length::ZERO, pt(5.0), gap_only_charges(), false)
      .expect("テストの寸法は値域内")
      .expect("繰越は必ず 1 行進める");

    assert!(packing.overflowed, "はみ出したまま置いた事実を返すはず");
    assert_eq!(packing.splits, vec![1], "停止条件として 1 行だけ進める");
  }

  #[test]
  fn pack_footnotes_does_not_mark_overflow_when_lines_fit() {
    let demands = vec![demand_of_lines(2)];

    let packing = pack_footnotes(&demands, Length::ZERO, pt(38.0), gap_only_charges(), false)
      .expect("テストの寸法は値域内")
      .expect("全行が入る");

    assert!(!packing.overflowed, "収まったときは記録しないはず");
  }

  #[test]
  fn pack_footnotes_reserves_a_first_line_for_later_footnotes_on_the_same_line() {
    let demands = vec![demand_of_lines(4), demand_of_lines(1)];

    let packing = pack_footnotes(&demands, Length::ZERO, pt(38.0), gap_only_charges(), true)
      .expect("テストの寸法は値域内")
      .expect("予約すれば両方に先頭行が置ける");

    assert_eq!(packing.splits, vec![1, 1]);
    assert!(close(packing.height, 28.0), "{}", packing.height.to_pt());
  }

  /// 区切り罫線・`top_margin` を有効にしたテスト用ジオメトリ（他は `test_geometry` と同じ）
  fn geometry_with_footnote_rule() -> PageGeometry {
    return PageGeometry {
      footnote_top_margin: Length::pt(3.0),
      footnote_rule_length: Length::pt(20.0),
      footnote_rule_thickness: Length::pt(1.0),
      footnote_rule_color: Some([255, 0, 0]),
      footnote_rule_gap: Length::pt(2.0),
      ..test_geometry()
    };
  }

  /// ページ内の脚注エリアに描かれた区切り罫線（`PlacedBlock::Rule`）の総数
  fn footnote_rule_count(page: &Page) -> usize {
    return page
      .footnotes
      .iter()
      .flat_map(|f| return &f.blocks)
      .filter(|b| matches!(b, PlacedBlock::Rule { .. }))
      .count();
  }

  #[test]
  fn footnote_rule_drawn_once_before_first_footnote_in_region() {
    let geom = geometry_with_footnote_rule();
    let blocks = vec![single_line_paragraph(vec![
      footnote_item(1, vec![body_line()], pt(12.0)),
      footnote_item(2, vec![body_line()], pt(12.0)),
    ])];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1);
    assert_eq!(footnote_rule_count(&pages[0]), 1, "罫線は 1 リージョンに 1 本だけのはず");
    let first_block = pages[0].footnotes[0].blocks.first().expect("脚注 1 は空でないはず");
    assert!(
      matches!(
        first_block,
        PlacedBlock::Rule { width, height, color, .. }
        if close(*width, 20.0) && close(*height, 1.0) && *color == Some([255, 0, 0])
      ),
      "{first_block:?}"
    );
  }

  #[test]
  fn break_pages_carries_background_color_from_geometry() {
    let geom = PageGeometry {
      background_color: Some([10, 20, 30]),
      ..test_geometry()
    };
    let blocks = vec![paragraph_of_lines(1)];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages[0].background_color, Some([10, 20, 30]));
  }

  #[test]
  fn footnote_rule_reservation_does_not_overlap_when_footnote_starts_new_region() {
    let geom = geometry_with_footnote_rule();
    let blocks = vec![
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![]),
      single_line_paragraph(vec![footnote_item(2, vec![body_line(), body_line()], pt(12.0))]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(pages[0].footnotes.is_empty(), "1 ページ目に脚注が漏れてはいけない");
    assert_eq!(footnote_rule_count(&pages[1]), 1, "新リージョンにも罫線は 1 本だけのはず");
    let footnote_lines = footnote_baselines(&pages[1], 2);
    assert_eq!(footnote_lines.len(), 2, "脚注本体は 2 行");
    let last_line_bottom = footnote_lines[1] + pt(2.0); // body_line() の depth=2
    assert!(
      last_line_bottom.to_pt() <= geom.page_limit.to_pt() + 1e-3,
      "脚注の最終行が page_limit を超えないはず（見積りと配置の非対称バグの回帰）: {}",
      last_line_bottom.to_pt()
    );
  }

  /// 各ページの行ベースライン列を採取するヘルパ
  fn page_baselines(page: &Page) -> Vec<Length> {
    return page
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Line { baseline_y, .. } => return Some(*baseline_y),
        _ => return None,
      })
      .collect();
  }

  /// 高さ 8・深さ 2 の単純な行（純粋関数テスト用）
  fn test_line() -> Line {
    return Line {
      boxes: Vec::new(),
      height: Length::pt(8.0),
      depth: Length::pt(2.0),
      links: Vec::new(),
      footnotes: Vec::new(),
      index_marks: Vec::new(),
      hanging: Length::ZERO,
    };
  }

  /// 課金ゼロの脚注パラメータ
  fn no_charges() -> FootnoteCharges {
    return FootnoteCharges {
      top_margin: Length::ZERO,
      rule_thickness: Length::ZERO,
      rule_gap: Length::ZERO,
    };
  }

  #[test]
  fn short_paragraph_moves_whole_rather_than_split() {
    let geom = test_geometry();
    let blocks = vec![paragraph_of_lines(2), paragraph_of_lines(3)];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(page_baselines(&pages[0]), pts(&[10.0, 22.0]), "先行段落の 2 行だけ");
    assert_eq!(page_baselines(&pages[1]), pts(&[10.0, 22.0, 34.0]), "3 行段落は分割せず丸ごと次ページ");
  }

  #[test]
  fn oversized_paragraph_builds_without_hang() {
    let geom = test_geometry();

    let (pages, _) = break_pages_in_range(vec![paragraph_of_lines(20)], &geom);

    let total: usize = pages.iter().map(|p| return page_baselines(p).len()).sum();
    assert_eq!(total, 20, "行が欠落しない: {pages:?}");
    assert!(pages.len() >= 5, "4 行/ページなので 5 ページ以上に分かれる: {}", pages.len());
  }

  #[test]
  fn vspace_shifts_following_baseline() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(1),
      Block::fixed_space(pt(5.0)),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let baselines: Vec<Length> = pages[0]
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Line { baseline_y, .. } => return Some(*baseline_y),
        _ => return None,
      })
      .collect();
    assert_eq!(baselines, pts(&[10.0, 27.0]));
  }

  #[test]
  fn paragraph_after_image_clears_ascent() {
    let geom = test_geometry();
    let blocks = vec![
      Block::Image {
        origin: image_origin(),
        path: ProjectPath::new("x.png"),
        page_index: None,
        width: pt(20.0),
        height: pt(15.0),
        target_dpi: None,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let baseline = pages[0]
      .blocks
      .iter()
      .find_map(|b| match b {
        PlacedBlock::Line { baseline_y, .. } => return Some(*baseline_y),
        _ => return None,
      })
      .expect("行があるはず");
    assert!(close(baseline, 33.0), "baseline={}", baseline.to_pt());
  }

  #[test]
  fn oversized_image_moves_to_next_page() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(3),
      Block::Image {
        origin: image_origin(),
        path: ProjectPath::new("x.png"),
        page_index: None,
        width: pt(20.0),
        height: pt(30.0),
        target_dpi: None,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    let PlacedBlock::Image { y, .. } = pages[1].blocks.first().expect("画像があるはず") else {
      panic!("Image を期待");
    };
    assert!(close(*y, 10.0), "画像はページ先頭 (margin_top) に置かれる");
  }

  /// テキスト入り（フォント 10）の 1 セル行を作るヘルパ
  /// テキスト `text`（フォント 10・幅 20・高さ 10）の箱を作るヘルパ
  fn table_text_box(text: &str) -> HBox {
    return HBox {
      content: HBoxContent::Glyphs(GlyphRun {
        font_size: pt(10.0),
        text: text.to_string(),
        glyphs: Vec::new(),
        face: FontFace::primary(FontType::Serif),
        color: None,
      }),
      width: Length::pt(20.0),
      height: Length::pt(10.0),
      depth: Length::pt(0.0),
    };
  }

  /// テストの表（[`table_box`]）が帰属する表環境の ID
  fn table_origin() -> NodeId { return NodeId::for_test(SourceId::new(0), 4); }

  /// テストの表の行（[`table_fragment`]）が帰属する `\row` の ID
  fn table_row_origin() -> NodeId { return NodeId::for_test(SourceId::new(0), 5); }

  /// 行帯の高さ `height`・ベースライン `baseline` で、箱 `hbox` を表左端 + 余白 2 に置いた 1 列表の行断片を作るヘルパ
  fn table_fragment(hbox: HBox, height: f32, baseline: f32) -> TableRowFragment {
    return TableRowFragment {
      row: PlacedTableRow {
        top_y: Length::ZERO,
        height: pt(height),
        baseline_y: pt(baseline),
        boxes: vec![PlacedHBox {
          hbox,
          dx: pt(2.0),
          dy: Length::ZERO,
        }],
      },
      origin: table_row_origin(),
      overrun: Length::ZERO,
      rules: Vec::new(),
      above: TableBoundary::default(),
      links: Vec::new(),
      index_marks: Vec::new(),
      footnotes: Vec::new(),
    };
  }

  /// テキスト入り（フォント 10）の 1 セル行の断片を作るヘルパ（行帯 10・ベースライン 10 は既定フォントサイズ 10・
  /// 行高係数 1（`test_geometry` の本文と同じ）で表エンジンが組む行帯と同じ）
  fn table_row(text: &str) -> TableRowFragment { return table_fragment(table_text_box(text), 10.0, 10.0); }

  /// 1 列・表幅 24（内容 20 + 余白 2 × 2）の分割可能な表を作るヘルパ。再掲ヘッダは表エンジンと同じく
  /// `head` の複製から索引語を除いたもの
  fn table_box(head: Vec<TableRowFragment>, rows: Vec<TableRowFragment>) -> TableBox {
    let repeated_head = head
      .iter()
      .map(|fragment| {
        return TableRowFragment {
          index_marks: Vec::new(),
          footnotes: Vec::new(),
          ..fragment.clone()
        };
      })
      .collect();
    return TableBox {
      origin: table_origin(),
      width: pt(24.0),
      top: TableBoundary::default(),
      head_bottom: TableBoundary::default(),
      bottom: TableBoundary::default(),
      head,
      repeated_head,
      rows,
      breakable: true,
    };
  }

  /// 上端・下端の枠罫（太さ 1・空き 2 → 高さ 3）を付け、`head` があればヘッダ下の罫線（空き 2・太さ 1・空き 2 →
  /// 高さ 5）も付けて `rows[0].above` をそれにする。`head` が空なら `head_bottom` も `rows[0].above` も既定値のまま
  /// （表エンジンの `arrange` と同じ決め方）
  fn framed(mut table: TableBox) -> TableBox {
    let width = table.width;
    table.top = TableBoundary::rule(Length::ZERO, pt(1.0), pt(2.0), width, None).expect("テストが組む長さは値域内");
    table.bottom = TableBoundary::rule(pt(2.0), pt(1.0), Length::ZERO, width, None).expect("テストが組む長さは値域内");
    if !table.head.is_empty() {
      table.head_bottom =
        TableBoundary::rule(pt(2.0), pt(1.0), pt(2.0), width, None).expect("テストが組む長さは値域内");
      if let Some(first) = table.rows.first_mut() {
        first.above = table.head_bottom.clone();
      }
    }
    return table;
  }

  /// 行の上に区切りの罫線（空き 2・太さ 1・空き 2 → 高さ 5、表幅 24）を付ける
  fn separated(mut row: TableRowFragment) -> TableRowFragment {
    row.above = TableBoundary::rule(pt(2.0), pt(1.0), pt(2.0), pt(24.0), None).expect("テストが組む長さは値域内");
    return row;
  }

  /// 行の上に部分罫 2 本（帯 (0, 12) と (12, 12)・詰め 2、空き 2・太さ 1・空き 2 → 高さ 5）を付ける
  fn partially_ruled(mut row: TableRowFragment) -> TableRowFragment {
    let bands = [(Length::ZERO, pt(12.0)), (pt(12.0), pt(12.0))];
    row.above =
      TableBoundary::partial_rules(pt(2.0), pt(1.0), pt(2.0), &bands, pt(2.0), None).expect("テストが組む長さは値域内");
    return row;
  }

  /// 表だけを左揃え・段幅 100 で `test_geometry` に配置する
  fn break_table(table: TableBox) -> Vec<Page> {
    let (pages, _) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &test_geometry(),
    );
    return pages;
  }

  /// ページの表ブロックの罫線の y（pt）
  fn rule_ys(page: &Page) -> Vec<f32> {
    return page
      .blocks
      .iter()
      .filter_map(|block| match block {
        PlacedBlock::Table { rules, .. } => return Some(rules.iter().map(|rule| return rule.y.to_pt())),
        _ => return None,
      })
      .flatten()
      .collect();
  }

  /// ページの表ブロックの行帯上端の y（pt）
  fn row_tops(page: &Page) -> Vec<f32> {
    return page
      .blocks
      .iter()
      .filter_map(|block| match block {
        PlacedBlock::Table { rows, .. } => return Some(rows.iter().map(|row| return row.top_y.to_pt())),
        _ => return None,
      })
      .flatten()
      .collect();
  }

  /// pt 値の列が 1e-3 以内で一致するか
  fn all_close(actual: &[f32], expected: &[f32]) -> bool {
    return actual.len() == expected.len() && actual.iter().zip(expected).all(|(a, e)| return (a - e).abs() < 1e-3);
  }

  #[test]
  fn table_draws_top_and_bottom_rules_around_a_single_fragment() {
    // ヘッダなし 2 行: 上端の罫線 y=10、行 13 / 23、下端の罫線 y=35（行の下端 33 + 空き 2）
    let pages = break_table(framed(table_box(Vec::new(), vec![table_row("R0"), table_row("R1")])));

    assert_eq!(pages.len(), 1);
    assert!(all_close(&rule_ys(&pages[0]), &[10.0, 35.0]), "{:?}", rule_ys(&pages[0]));
    assert!(all_close(&row_tops(&pages[0]), &[13.0, 23.0]), "{:?}", row_tops(&pages[0]));
  }

  #[test]
  fn row_separator_takes_space_between_rows() {
    // 枠なし、R1 に区切り: R0 は 10、罫線 22、R1 は 25
    let pages = break_table(table_box(Vec::new(), vec![table_row("R0"), separated(table_row("R1"))]));

    assert!(all_close(&rule_ys(&pages[0]), &[22.0]), "{:?}", rule_ys(&pages[0]));
    assert!(all_close(&row_tops(&pages[0]), &[10.0, 25.0]), "{:?}", row_tops(&pages[0]));
  }

  #[test]
  fn each_fragment_is_framed_and_repeats_the_head_rule() {
    // 1 ページ目: 上端 10・HEAD 13・ヘッダ下 25・R0 28・下端 40。R1 は 38 + 10 + 3 = 51 > 50 なので送られ、
    // 2 ページ目も同じ並び（再掲 HEAD 13・ヘッダ下 25・R1 28・下端 40）
    let pages = break_table(framed(table_box(vec![table_row("HEAD")], vec![table_row("R0"), table_row("R1")])));

    assert_eq!(pages.len(), 2);
    for page in &pages {
      assert!(all_close(&rule_ys(page), &[10.0, 25.0, 40.0]), "{:?}", rule_ys(page));
      assert!(all_close(&row_tops(page), &[13.0, 28.0]), "{:?}", row_tops(page));
    }
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("HEAD"));
  }

  /// 行帯上端 + 4 に、幅 20・太さ 1 の内側の罫線を持つ行にする
  fn with_inner_rule(mut row: TableRowFragment) -> TableRowFragment {
    row.rules = vec![PlacedTableRule {
      x: pt(2.0),
      y: pt(4.0),
      width: pt(20.0),
      height: pt(1.0),
      color: None,
    }];
    return row;
  }

  #[test]
  fn inner_rules_land_with_their_row() {
    // 枠罫つき・ヘッダなし: 上端 10・R0 13・R1 23（内側の罫線 23 + 4 = 27）・下端 35
    let pages = break_table(framed(table_box(Vec::new(), vec![table_row("R0"), with_inner_rule(table_row("R1"))])));

    assert!(all_close(&rule_ys(&pages[0]), &[10.0, 27.0, 35.0]), "{:?}", rule_ys(&pages[0]));
  }

  #[test]
  fn repeated_head_carries_the_inner_rules() {
    // separator_at_the_top_of_a_continuation_fragment_is_dropped と同じく 2 ページに分かれる本体行に、内側の罫線を持つ
    // ヘッダ 1 行を付ける。どのページでも、ヘッダ行の行帯上端 + 4 に罫線がある
    let rows = (0..6).map(|i| return table_row(&format!("R{i}"))).collect();
    let pages = break_table(framed(table_box(vec![with_inner_rule(table_row("H"))], rows)));

    assert!(pages.len() >= 2);
    for page in &pages {
      let head_top = row_tops(page)[0];
      assert!(rule_ys(page).iter().any(|y| return (y - (head_top + 4.0)).abs() < 1e-3), "{:?}", rule_ys(page));
    }
  }

  #[test]
  fn separator_at_the_top_of_a_continuation_fragment_is_dropped() {
    // ヘッダなし: R1〜R3 は区切り付き。1 ページ目: 上端 10・R0 13・区切り 25・R1 28・下端 40。
    // 2 ページ目の先頭 R2 の区切りは捨てられ（罫線も空きも無い）、R3 の区切りは描く
    let rows = vec![
      table_row("R0"),
      separated(table_row("R1")),
      separated(table_row("R2")),
      separated(table_row("R3")),
    ];

    let pages = break_table(framed(table_box(Vec::new(), rows)));

    assert_eq!(pages.len(), 2);
    assert!(all_close(&rule_ys(&pages[0]), &[10.0, 25.0, 40.0]), "{:?}", rule_ys(&pages[0]));
    assert!(all_close(&rule_ys(&pages[1]), &[10.0, 25.0, 40.0]), "{:?}", rule_ys(&pages[1]));
    assert!(all_close(&row_tops(&pages[1]), &[13.0, 28.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("R2"));
  }

  #[test]
  fn partial_rules_share_one_boundary_mid_fragment() {
    // 枠なし、R1 の上に部分罫 2 本: R0 は 10、罫線 2 本とも y=22、R1 は 25
    let pages = break_table(table_box(Vec::new(), vec![table_row("R0"), partially_ruled(table_row("R1"))]));

    assert!(all_close(&rule_ys(&pages[0]), &[22.0, 22.0]), "{:?}", rule_ys(&pages[0]));
    assert!(all_close(&row_tops(&pages[0]), &[10.0, 25.0]), "{:?}", row_tops(&pages[0]));
  }

  #[test]
  fn partial_rules_at_the_top_of_a_continuation_fragment_are_dropped() {
    // 区切りの代わりに部分罫で、separator_at_the_top_of_a_continuation_fragment_is_dropped と同じ並び。
    // 2 ページ目の先頭 R2 の部分罫は捨て（罫線も空きも無い）、R3 の部分罫は描く
    let rows = vec![
      table_row("R0"),
      partially_ruled(table_row("R1")),
      partially_ruled(table_row("R2")),
      partially_ruled(table_row("R3")),
    ];

    let pages = break_table(framed(table_box(Vec::new(), rows)));

    assert_eq!(pages.len(), 2);
    assert!(all_close(&rule_ys(&pages[0]), &[10.0, 25.0, 25.0, 40.0]), "{:?}", rule_ys(&pages[0]));
    assert!(all_close(&rule_ys(&pages[1]), &[10.0, 25.0, 25.0, 40.0]), "{:?}", rule_ys(&pages[1]));
    assert!(all_close(&row_tops(&pages[1]), &[13.0, 28.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("R2"));
  }

  #[test]
  fn row_that_leaves_no_room_for_the_bottom_rule_moves_to_the_next_region() {
    // 行帯 12 × 3: R2 の帯は 37..49 に収まるが下端の枠罫 3 を足すと 52 > 50
    let row = |text: &str| return table_fragment(table_text_box(text), 12.0, 10.0);

    let pages = break_table(framed(table_box(Vec::new(), vec![row("R0"), row("R1"), row("R2")])));

    assert_eq!(pages.len(), 2);
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("R2"));
  }

  #[test]
  fn unbreakable_table_counts_the_frames_when_deferring() {
    // 高さ 10 の画像の後 y=20 から、分割禁止の 3 行（帯 10）: 帯だけなら 50 ≤ 50 だが枠込み 56 > 50。
    // 新しいページ（10 + 36 = 46）には収まるので丸ごと送る
    let table = TableBox {
      breakable: false,
      ..framed(table_box(Vec::new(), vec![table_row("R0"), table_row("R1"), table_row("R2")]))
    };

    let (pages, _) = break_pages_in_range(
      vec![
        image_block(10.0, 10.0),
        Block::Table {
          table,
          indent: Length::ZERO,
          right_indent: Length::ZERO,
          align: Align::Left,
        },
      ],
      &test_geometry(),
    );

    assert_eq!(pages.len(), 2);
    assert!(!pages[0].blocks.iter().any(|block| return matches!(block, PlacedBlock::Table { .. })));
    assert!(all_close(&row_tops(&pages[1]), &[13.0, 23.0, 33.0]), "{:?}", row_tops(&pages[1]));
  }

  /// 表の行断片に、`text` の箱（x 2..22）と行帯の全高を覆うリンク矩形を足すヘルパ
  fn with_link(mut row: TableRowFragment, target: LinkTarget) -> TableRowFragment {
    row.links.push(PlacedLink {
      target,
      x: pt(2.0),
      y: Length::ZERO,
      width: pt(20.0),
      height: row.row.height,
    });
    return row;
  }

  /// 表の行断片に索引語 `word`（読みなし）を足すヘルパ
  fn with_index(mut row: TableRowFragment, word: &str) -> TableRowFragment {
    row.index_marks.push(IndexTerm {
      word: word.to_string(),
      reading: None,
    });
    return row;
  }

  #[test]
  fn table_rows_stack_by_their_content_band() {
    // 2 行目のセルは高さ 12・深さ 6 の箱を持ち、行送り 10（フォント 10 × 係数 1）を超えて 18 を占める
    let geom = test_geometry();
    let tall = table_fragment(
      HBox {
        content: HBoxContent::Atom(Vec::new()),
        width: Length::pt(10.0),
        height: Length::pt(12.0),
        depth: Length::pt(6.0),
      },
      18.0,
      12.0,
    );
    let table = table_box(Vec::new(), vec![table_row("A"), tall, table_row("B")]);

    let (pages, _) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &geom,
    );

    let Some(PlacedBlock::Table { rows, .. }) = pages[0].blocks.iter().find(|b| matches!(b, PlacedBlock::Table { .. }))
    else {
      panic!("1 ページ目に表があるはず: {pages:?}");
    };
    assert!(close(rows[0].top_y, 10.0), "{:?}", rows[0]);
    assert!(close(rows[1].top_y, 20.0), "{:?}", rows[1]);
    assert!(close(rows[2].top_y, 38.0), "2 行目は中身の高さ + 深さ 18 を占める: {:?}", rows[2]);
    assert!(close(rows[1].height, 18.0), "{:?}", rows[1]);
    assert!(close(rows[1].baseline_y, 32.0), "余りが無いのでベースラインは上端 20 + 高さ 12: {:?}", rows[1]);
  }

  /// 本体の後ろへ分割禁止で連結した `lines` 行の下キャプション（図表の lowering が出す並び）
  fn kept_caption(lines: usize) -> [Block; 3] {
    return [
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(lines),
    ];
  }

  #[test]
  fn last_row_of_breakable_table_moves_with_the_caption_below() {
    // 段落 1 行（ベースライン 10 → カーソル 22）、R0 22〜32・R1 32〜42。キャプションのベースライン 42 + 8 = 50 の下端 52 が
    // 下限 50 を超えるので、R1 だけをキャプションと次ページへ送る（表全体は送らない）
    let mut blocks = vec![
      paragraph_of_lines(1),
      table_block(vec![table_row("R0"), table_row("R1")]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(all_close(&row_tops(&pages[0]), &[22.0]), "{:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[10.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(page_baselines(&pages[1]), pts(&[28.0]), "キャプションは R1 の下（20 + 8）");
  }

  #[test]
  fn tall_last_row_stays_and_the_caption_goes_to_the_next_page() {
    // 段落 1 行（カーソル 22）、R0 22〜32、R1 は行帯 45 で空のページ（10〜50）にも入らない。送っても改善しないので
    // R1 は 32〜77 に置いて下端 77 が下限 50 を 27 超え、キャプションだけが次ページへ
    let tall = table_fragment(table_text_box("R1"), 45.0, 10.0);
    let mut blocks = vec![
      paragraph_of_lines(1),
      table_block(vec![table_row("R0"), tall]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(all_close(&row_tops(&pages[0]), &[22.0, 32.0]), "{:?}", row_tops(&pages[0]));
    assert!(row_tops(&pages[1]).is_empty(), "表を余計に分けない: {:?}", row_tops(&pages[1]));
    assert_eq!(page_baselines(&pages[1]), pts(&[10.0]), "キャプションは次ページの先頭");
    assert_eq!(
      table_overflows(&overflows),
      vec![&Overflow {
        page_index: 0,
        kind: OverflowKind::TableRow {
          origin: table_row_origin(),
          axis: OverflowAxis::Vertical,
          excess: pt(27.0),
        },
      }]
    );
  }

  #[test]
  fn tall_last_row_under_a_repeated_head_is_not_moved_for_the_caption() {
    // 段落 1 行（カーソル 22）、H 22〜32・R0 32〜42、R1 は行帯 35。行だけなら空のページ（10〜45）に入るが、ここ
    // （42〜77）にも送り先の再掲ヘッダ H 10〜20 の下（20〜55）にも入らないので送らない
    let tall = table_fragment(table_text_box("R1"), 35.0, 10.0);
    let mut blocks = vec![
      paragraph_of_lines(1),
      headed_table_block(vec![table_row("H")], vec![table_row("R0"), tall]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(all_close(&row_tops(&pages[0]), &[22.0, 32.0, 42.0]), "{:?}", row_tops(&pages[0]));
    assert!(row_tops(&pages[1]).is_empty(), "{:?}", row_tops(&pages[1]));
  }

  #[test]
  fn tall_last_row_stays_in_its_column_for_the_caption() {
    // 2 段。左段に段落 1 行（カーソル 22）、R0 22〜32、R1 は行帯 45 で空の段にも入らない。R1 は左段に残り、
    // キャプションだけが右段へ
    let tall = table_fragment(table_text_box("R1"), 45.0, 10.0);
    let mut blocks = vec![
      paragraph_of_lines(1),
      table_block(vec![table_row("R0"), tall]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert!(all_close(&row_tops(&pages[0]), &[22.0, 32.0]), "右段へ送らない: {:?}", row_tops(&pages[0]));
  }

  #[test]
  fn heading_before_breakable_table_stays_when_only_the_caption_would_be_orphaned() {
    // 見出し → 分割できる表 → 下キャプションの連鎖。keep グループの計画は表の先頭行で打ち切るので、
    // 見出しと R0 は 1 ページ目に残り、R1 とキャプションだけが送られる
    let mut blocks = vec![
      paragraph_of_lines(1),
      Block::KeepWithNext,
      table_block(vec![table_row("R0"), table_row("R1")]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(page_baselines(&pages[0]), pts(&[10.0]), "見出しは 1 ページ目に残る");
    assert!(all_close(&row_tops(&pages[0]), &[22.0]), "{:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[10.0]), "{:?}", row_tops(&pages[1]));
  }

  #[test]
  fn single_row_breakable_table_moves_whole_with_the_caption_below() {
    // 段落 2 行（カーソル 34）、R0 34〜44、キャプション下端 54 > 50 → 表ごと次ページ
    let mut blocks = vec![paragraph_of_lines(2), table_block(vec![table_row("R0")])];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(row_tops(&pages[0]).is_empty(), "前ページに表の断片を残さない: {:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[10.0]), "{:?}", row_tops(&pages[1]));
  }

  #[test]
  fn heading_moves_with_a_single_row_breakable_table_and_its_caption() {
    // 段落 1 行・見出し 1 行（カーソル 34）、R0 34〜44、キャプション下端 54 > 50。本体行が 1 行の表は最終行を送ると見出しが
    // 孤立するので、keep グループの計画が表全体を通し、見出し・表・キャプションをまとめて次ページへ送る
    let mut blocks = vec![
      paragraph_of_lines(1),
      paragraph_of_lines(1),
      Block::KeepWithNext,
      table_block(vec![table_row("R0")]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(page_baselines(&pages[0]), pts(&[10.0]), "1 ページ目は前の段落だけ");
    assert!(row_tops(&pages[0]).is_empty(), "{:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[22.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(page_baselines(&pages[1]), pts(&[10.0, 40.0]), "見出し 10、キャプション 32 + 8");
  }

  #[test]
  fn header_is_not_left_alone_when_the_only_body_row_keeps_with_the_caption() {
    // 段落 1 行（カーソル 22）、ヘッダ H 22〜32・本体 R0 32〜42、キャプション下端 52 > 50。R0 だけを送るとヘッダだけの断片が
    // 残るので、表全体をキャプションと次ページへ送る
    let table = Block::Table {
      table: table_box(vec![table_row("H")], vec![table_row("R0")]),
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    };
    let mut blocks = vec![paragraph_of_lines(1), table];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(row_tops(&pages[0]).is_empty(), "ヘッダだけの断片を残さない: {:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[10.0, 20.0]), "{:?}", row_tops(&pages[1]));
  }

  #[test]
  fn head_moves_with_the_first_body_row_to_the_next_page() {
    // 段落 2 行（カーソル 34）、H 34〜44・R0 44〜54 > 50。R0 を送ると H だけの断片が残るので、表の先頭から送る
    let blocks = vec![
      paragraph_of_lines(2),
      headed_table_block(vec![table_row("H")], vec![table_row("R0"), table_row("R1")]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(row_tops(&pages[0]).is_empty(), "ヘッダだけの断片を残さない: {:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[10.0, 20.0, 30.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("H"));
  }

  #[test]
  fn heading_moves_with_a_table_whose_head_would_be_left_alone() {
    // 段落 1 行・見出し 1 行（カーソル 34）→ 分割禁止 → 表 H・R0。H 34〜44・R0 44〜54 > 50 で表を先頭から送るので、
    // keep グループの計画も見出しを表と一緒に送る
    let blocks = vec![
      paragraph_of_lines(1),
      paragraph_of_lines(1),
      Block::KeepWithNext,
      headed_table_block(vec![table_row("H")], vec![table_row("R0")]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(page_baselines(&pages[0]), pts(&[10.0]), "見出しは表と一緒に送る");
    assert!(row_tops(&pages[0]).is_empty(), "{:?}", row_tops(&pages[0]));
    assert_eq!(page_baselines(&pages[1]), pts(&[10.0]));
    assert!(all_close(&row_tops(&pages[1]), &[22.0, 32.0]), "{:?}", row_tops(&pages[1]));
  }

  #[test]
  fn head_rows_stay_together_with_the_first_body_row() {
    // 段落 2 行（カーソル 34）、H0 34〜44・H1 44〜54 > 50。ヘッダの途中で割らず、表の先頭から送る
    let blocks = vec![
      paragraph_of_lines(2),
      headed_table_block(vec![table_row("H0"), table_row("H1")], vec![table_row("R0")]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(row_tops(&pages[0]).is_empty(), "{:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[10.0, 20.0, 30.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("H0"));
  }

  #[test]
  fn pending_anchor_before_a_moved_head_lands_on_the_next_page() {
    // head_moves_with_the_first_body_row_to_the_next_page と同じ並びの表の直前にアンカー。表を先頭から送るので、
    // アンカーは 2 ページ目の H の上端（margin_top）で解決する
    let blocks = vec![
      paragraph_of_lines(2),
      Block::Anchor(AnchorId::Label(LabelId::new("tab:x"))),
      headed_table_block(vec![table_row("H")], vec![table_row("R0"), table_row("R1")]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(pages[0].anchors.is_empty(), "前ページにアンカーは残らない: {:?}", pages[0].anchors);
    assert_eq!(pages[1].anchors.len(), 1, "{:?}", pages[1].anchors);
    assert!(close(pages[1].anchors[0].y, 10.0), "{:?}", pages[1].anchors[0]);
  }

  #[test]
  fn head_moves_to_the_next_column_with_the_first_body_row() {
    // 2 段。左段に段落 2 行（カーソル 34）、H 34〜44・R0 44〜54 > 50。送り先は右段の先頭（次ページではない）
    let blocks = vec![
      paragraph_of_lines(2),
      headed_table_block(vec![table_row("H")], vec![table_row("R0"), table_row("R1")]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert!(
      all_close(&row_tops(&pages[0]), &[10.0, 20.0, 30.0]),
      "左段に断片を残さない: {:?}",
      row_tops(&pages[0])
    );
    assert_eq!(first_table_row_text(&pages[0]).as_deref(), Some("H"));
  }

  #[test]
  fn head_footnote_reservation_counts_when_planning_the_first_body_row() {
    // 段落 1 行（カーソル 22）、H（1 行の脚注付き）22〜32 で予約 14 → 下限 36。R0 32〜42 は単独なら入るが予約で
    // 押し出される。空のページなら H 10〜20・R0 20〜30 が予約 14 と入るので、表の先頭から送る
    let blocks = vec![
      paragraph_of_lines(1),
      headed_table_block(vec![with_footnote(table_row("H"), one_line_footnote(1))], vec![table_row("R0")]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(row_tops(&pages[0]).is_empty(), "ヘッダだけの断片を残さない: {:?}", row_tops(&pages[0]));
    assert!(pages[0].footnotes.is_empty(), "{:?}", pages[0].footnotes);
    assert!(all_close(&row_tops(&pages[1]), &[10.0, 20.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(table_footnote_indices(&pages[1]), vec![(0, false)]);
  }

  #[test]
  fn head_stays_when_its_own_footnote_would_leave_it_alone_on_any_page() {
    // 段落 1 行（カーソル 22）、H（4 行の脚注付き）22〜32。脚注はここで 1 行（予約 14）、空のページでも 2 行（予約 26）
    // だけ入り、どちらでも予約が R0 を押し出す。送ってもヘッダだけの断片が送り先へ移るだけなので、その場に置く
    let blocks = vec![
      paragraph_of_lines(1),
      headed_table_block(vec![with_footnote(table_row("H"), footnote_of_lines(1, 4))], vec![table_row("R0")]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(table_rows_of(&pages[0]), 1, "H はその場に置く: {pages:?}");
    assert_eq!(first_table_row_text(&pages[0]).as_deref(), Some("H"));
  }

  #[test]
  fn last_row_at_the_region_top_is_not_moved_again_for_the_caption() {
    // 行帯 35 の 1 行表をページ先頭に置く（10〜45）。キャプション下端 55 は空のページでも入らないが、
    // 送っても改善しないので行はその場に置き、キャプションだけが次ページへ（白紙ページを作らない）
    let tall = table_fragment(table_text_box("R0"), 35.0, 10.0);
    let mut blocks = vec![table_block(vec![tall])];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(all_close(&row_tops(&pages[0]), &[10.0]), "{:?}", row_tops(&pages[0]));
  }

  #[test]
  fn unbreakable_table_is_not_split_to_keep_the_caption() {
    // 4 行の分割しない表（10〜50）はページちょうどで、キャプションは空のページでも同じページに入らない。
    // 最終行の送りは分割できる表だけの規則なので、表は割れずに 1 ページ目に収まる
    let rows = vec![
      table_row("R0"),
      table_row("R1"),
      table_row("R2"),
      table_row("R3"),
    ];
    let mut table = table_block(rows);
    if let Block::Table { table, .. } = &mut table {
      table.breakable = false;
    }
    let mut blocks = vec![table];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(all_close(&row_tops(&pages[0]), &[10.0, 20.0, 30.0, 40.0]), "{:?}", row_tops(&pages[0]));
    assert_eq!(pages.len(), 2, "{pages:?}");
  }

  #[test]
  fn unbreakable_table_with_a_footnote_moves_with_the_caption_below() {
    // 段落 1 行（カーソル 22）、R0 22〜32 と脚注の予約 14 → 下限 36。キャプション下端 42 > 36。空のページなら
    // R0 10〜20・キャプション下端 30 が入るので、表・脚注・キャプションをまとめて送る
    let mut blocks = vec![
      paragraph_of_lines(1),
      unbreakable_table_block(vec![with_footnote(table_row("R0"), one_line_footnote(1))]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(row_tops(&pages[0]).is_empty(), "{:?}", row_tops(&pages[0]));
    assert!(footnote_numbered(&pages[0], 1).is_none());
    assert!(all_close(&row_tops(&pages[1]), &[10.0]), "{:?}", row_tops(&pages[1]));
    assert!(footnote_numbered(&pages[1], 1).is_some());
    assert_eq!(page_baselines(&pages[1]), pts(&[28.0]), "キャプションは R0 の下（20 + 8）");
  }

  #[test]
  fn heading_moves_with_a_footnoted_unbreakable_table_and_its_caption() {
    // 下限 62 のページ。段落 1 行・見出し 1 行（カーソル 34）、R0 34〜44 と予約 14 → 下限 48。キャプション下端 54 > 48。
    // 空のページなら見出し 10・R0 22〜32・キャプション下端 42 が入る
    let geom = PageGeometry {
      page_limit: pt(62.0),
      ..test_geometry()
    };
    let mut blocks = vec![
      paragraph_of_lines(1),
      paragraph_of_lines(1),
      Block::KeepWithNext,
      unbreakable_table_block(vec![with_footnote(table_row("R0"), one_line_footnote(1))]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(page_baselines(&pages[0]), pts(&[10.0]), "1 ページ目は前の段落だけ");
    assert!(all_close(&row_tops(&pages[1]), &[22.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(page_baselines(&pages[1]), pts(&[10.0, 40.0]), "見出し 10、キャプション 32 + 8");
    assert!(footnote_numbered(&pages[1], 1).is_some());
  }

  #[test]
  fn single_row_breakable_table_with_a_footnote_moves_with_the_caption_below() {
    // unbreakable_table_with_a_footnote_moves_with_the_caption_below と同じ並びの分割できる表（本体行 1 行なので
    // keep の計画が表全体を通す）
    let mut blocks = vec![
      paragraph_of_lines(1),
      table_block(vec![with_footnote(table_row("R0"), one_line_footnote(1))]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(row_tops(&pages[0]).is_empty(), "{:?}", row_tops(&pages[0]));
    assert!(all_close(&row_tops(&pages[1]), &[10.0]), "{:?}", row_tops(&pages[1]));
    assert_eq!(page_baselines(&pages[1]), pts(&[28.0]));
  }

  #[test]
  fn table_whose_footnote_splits_on_any_page_is_not_moved_for_the_caption() {
    // 4 行の脚注は空のページでも 2 行しか入らないので、表を送ってもキャプションと同じページに揃わない。表は送らずに
    // R0 22〜32 へ置き、脚注の残りとキャプションが次ページへ（送って 1 ページ増やさない）
    let mut blocks = vec![
      paragraph_of_lines(1),
      unbreakable_table_block(vec![with_footnote(table_row("R0"), footnote_of_lines(1, 4))]),
    ];
    blocks.extend(kept_caption(1));

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert!(
      !overflows.iter().any(|overflow| matches!(overflow.kind, OverflowKind::FootnoteLine { .. })),
      "{overflows:?}"
    );
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(all_close(&row_tops(&pages[0]), &[22.0]), "{:?}", row_tops(&pages[0]));
  }

  #[test]
  fn breakable_table_whose_footnote_splits_on_any_page_is_not_moved_for_the_caption() {
    // 行帯 3 の 1 行表に 3 行の脚注。空のページでも R0 10〜13 の下に脚注が全部は入らないので、表は送らずに R0 22〜25 へ
    // 置く（キャプション 2 行は 1 行目だけが 1 ページ目に入る）
    let row = with_footnote(table_fragment(table_text_box("R0"), 3.0, 3.0), footnote_of_lines(1, 3));
    let mut blocks = vec![paragraph_of_lines(1), table_block(vec![row])];
    blocks.extend(kept_caption(2));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(all_close(&row_tops(&pages[0]), &[22.0]), "{:?}", row_tops(&pages[0]));
  }

  #[test]
  fn image_moves_with_a_three_line_caption_that_would_be_orphaned() {
    // 段落 2 行（カーソル 34）、画像 2（34〜36）、3 行キャプションは 1 行目（ベースライン 44）しか入らず orphan 補正で
    // 丸ごと送られるので、画像もキャプションと次ページへ
    let mut blocks = vec![paragraph_of_lines(2), image_block(20.0, 2.0)];
    blocks.extend(kept_caption(3));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert!(
      !pages[0].blocks.iter().any(|b| matches!(b, PlacedBlock::Image { .. })),
      "画像は 1 ページ目に残らない: {:?}",
      pages[0].blocks
    );
    let Some(PlacedBlock::Image { y, .. }) = pages[1].blocks.first() else {
      panic!("2 ページ目の先頭は画像のはず: {:?}", pages[1].blocks);
    };
    assert!(close(*y, 10.0), "{y:?}");
    assert_eq!(page_baselines(&pages[1]), pts(&[20.0, 32.0, 44.0]));
  }

  #[test]
  fn image_and_caption_move_to_the_next_column_together() {
    // 段落 3 行（カーソル 46）の後の画像 2 + キャプション 1 行は左段に入らないので、ページではなく右段へ
    let mut blocks = vec![paragraph_of_lines(3), image_block(20.0, 2.0)];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(pages.len(), 1, "{pages:?}");
    let Some(PlacedBlock::Image { x, y, .. }) = pages[0].blocks.iter().find(|b| matches!(b, PlacedBlock::Image { .. }))
    else {
      panic!("画像があるはず: {:?}", pages[0].blocks);
    };
    assert!(close(*x, 55.0), "右段: {x:?}");
    assert!(close(*y, 10.0), "{y:?}");
  }

  /// ページ内の行の (段オフセット込みの左端 x, ベースライン)
  fn line_starts(page: &Page) -> Vec<(Length, Length)> {
    return page
      .blocks
      .iter()
      .filter_map(|block| match block {
        PlacedBlock::Line { line, baseline_y } => {
          return line.boxes.first().map(|placed| return (placed.dx, *baseline_y));
        },
        _ => return None,
      })
      .collect();
  }

  #[test]
  fn group_too_tall_for_an_empty_column_stays_in_the_left_column() {
    // アキ 5（カーソル 15）の後の画像 38 + キャプション 1 行は空の段（10〜50）にも入らない。右段へ送らず、画像は
    // 左段の 15〜53 に置いて下限 50 を 3 超え、キャプションだけが右段の先頭へ
    let mut blocks = vec![Block::fixed_space(pt(5.0)), fixed_block(38.0)];
    blocks.extend(kept_caption(1));

    let (pages, overflows) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(image_positions(&pages[0]), [(pt(0.0), pt(15.0))]);
    assert_eq!(line_starts(&pages[0]), [(pt(55.0), pt(10.0))]);
    assert!(
      matches!(
        overflows.as_slice(),
        [Overflow {
          page_index: 0,
          kind: OverflowKind::Image {
            axis: OverflowAxis::Vertical,
            excess,
            ..
          },
        }] if *excess == pt(3.0)
      ),
      "{overflows:?}"
    );
  }

  #[test]
  fn fitting_group_after_leading_space_splits_like_a_single_column() {
    // 画像 30 + キャプションは空の段なら入るが、アキ 5 の後には入らない。単段組みと同じく、ページ先頭のアキからは
    // 送らない
    let mut blocks = vec![Block::fixed_space(pt(5.0)), fixed_block(30.0)];
    blocks.extend(kept_caption(1));

    let (pages, overflows) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(image_positions(&pages[0]), [(pt(0.0), pt(15.0))]);
    assert_eq!(line_starts(&pages[0]), [(pt(55.0), pt(10.0))]);
    assert!(overflows.is_empty(), "{overflows:?}");
  }

  #[test]
  fn lone_image_after_leading_space_stays_in_the_left_column() {
    let blocks = vec![Block::fixed_space(pt(5.0)), fixed_block(38.0)];

    let (pages, overflows) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(image_positions(&pages[0]), [(pt(0.0), pt(15.0))]);
    assert_eq!(overflows.len(), 1, "{overflows:?}");
  }

  #[test]
  fn carried_footnotes_alone_still_let_the_left_column_advance() {
    // 脚注 8 行は 1 ページ目に収まらず繰り越す。強制改ページ後の左段は繰越脚注だけを持ち、その予約で画像 38 が
    // 入らないので、これまでどおり右段へ進む
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 8)]),
      Block::PageBreak,
      fixed_block(38.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(image_positions(&pages[1]), [(pt(55.0), pt(10.0))]);
  }

  /// ページ内の最初の表ブロックの先頭行セルのテキストを取り出すヘルパ
  fn first_table_row_text(page: &Page) -> Option<String> {
    for block in &page.blocks {
      if let PlacedBlock::Table { rows, .. } = block
        && let Some(first) = rows.first()
        && let Some(placed) = first.boxes.first()
        && let HBoxContent::Glyphs(run) = &placed.hbox.content
      {
        return Some(run.text.clone());
      }
    }
    return None;
  }

  #[test]
  fn consecutive_page_breaks_without_content_collapse() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(1),
      Block::PageBreak,
      Block::PageBreak,
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "中間に白紙ページは生じない: {pages:?}");
    assert_eq!(pages[0].blocks.len(), 1);
    assert_eq!(pages[1].blocks.len(), 1);
  }

  #[test]
  fn trailing_page_break_does_not_create_blank_page() {
    let geom = test_geometry();
    let blocks = vec![paragraph_of_lines(1), Block::PageBreak];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(pages[0].blocks.len(), 1);
  }

  #[test]
  fn page_break_only_input_returns_single_empty_page() {
    let geom = test_geometry();
    let blocks = vec![Block::PageBreak];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert!(pages[0].blocks.is_empty());
  }

  #[test]
  fn leading_page_break_does_not_create_blank_page() {
    let geom = test_geometry();
    let blocks = vec![Block::PageBreak, paragraph_of_lines(1)];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "文書先頭の強制改ページは白紙ページを作らない: {pages:?}");
    assert_eq!(pages[0].blocks.len(), 1);
  }

  #[test]
  fn breakable_table_splits_across_pages_and_redraws_header() {
    let geom = test_geometry();
    let table = table_box(vec![table_row("HEAD")], (0..5).map(|i| return table_row(&format!("R{i}"))).collect());

    let (pages, _) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &geom,
    );

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(first_table_row_text(&pages[0]).as_deref(), Some("HEAD"), "1 ページ目もヘッダ始まり");
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("HEAD"), "2 ページ目はヘッダ再描画");
  }

  /// 1 列 1 行、セル内容がまるごとリンク（`LinkStart`, box(幅20), `LinkEnd`）の表を作る
  fn single_cell_link_table(target: LinkTarget) -> TableBox {
    return table_box(Vec::new(), vec![with_link(table_row("リンク"), target)]);
  }

  #[test]
  fn table_cell_link_becomes_placed_link_on_page() {
    let geom = test_geometry();
    let target = LinkTarget::External("https://example.com".to_string());
    let table = single_cell_link_table(target.clone());

    let (pages, _) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &geom,
    );

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(pages[0].links.len(), 1, "{:?}", pages[0].links);
    let link = &pages[0].links[0];
    assert_eq!(link.target, target);
    assert!(close(link.x, 2.0), "{link:?}");
    assert!(close(link.y, 10.0), "{link:?}");
    assert!(close(link.width, 20.0), "{link:?}");
  }

  #[test]
  fn place_table_shifts_rules_and_boxes_to_the_landing_point() {
    // 罫線は境界上端・表左端、箱は表左端・行帯上端を原点に確定済みで、配置は着地点（段オフセット 0・上端 10）を足すだけ
    let table = TableBox {
      top: TableBoundary::rule(Length::ZERO, pt(1.5), Length::ZERO, pt(24.0), Some([9, 9, 9]))
        .expect("テストが組む長さは値域内"),
      breakable: false,
      ..table_box(Vec::new(), vec![table_row("R0")])
    };

    let pages = break_table(table);

    let PlacedBlock::Table { rows, rules } =
      pages[0].blocks.iter().find(|b| matches!(b, PlacedBlock::Table { .. })).expect("表があるはず")
    else {
      unreachable!("直前の matches! で確認済み");
    };
    assert!(close(rows[0].boxes[0].dx, 2.0), "箱の x は断片の値のまま: {:?}", rows[0]);
    assert!(close(rows[0].top_y, 11.5), "行は上端の枠罫の下: {:?}", rows[0]);
    assert_eq!(rules.len(), 1, "{rules:?}");
    let rule = rules[0];
    assert!(close(rule.x, 0.0) && close(rule.y, 10.0), "{rule:?}");
    assert!(close(rule.width, 24.0) && close(rule.height, 1.5), "{rule:?}");
    assert_eq!(rule.color, Some([9, 9, 9]));
  }

  #[test]
  fn table_rules_shift_with_their_rows_under_flush_bottom() {
    // 枠付きの 1 行表（上端 22・罫線 22 / 35・行 25..35・下端の罫線の下端 38）は、不足 50 - 38 = 12 だけ下がる。
    // 下端の罫線の下端がブロックの底なので、行の下端 35 で測ると 15 下がって版面からはみ出す
    let blocks = vec![
      fixed_block(8.0),
      Block::stretchable_space(pt(4.0), pt(4.0)),
      Block::Table {
        table: framed(table_box(Vec::new(), vec![table_row("R0")])),
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
      fixed_block(40.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &flush_geometry());

    assert!(all_close(&rule_ys(&pages[0]), &[34.0, 49.0]), "{:?}", rule_ys(&pages[0]));
    assert!(all_close(&row_tops(&pages[0]), &[37.0]), "{:?}", row_tops(&pages[0]));
  }

  #[test]
  fn table_link_shifts_with_its_row_under_flush_bottom() {
    let geom = flush_geometry();
    let target = LinkTarget::Internal(AnchorId::Label(LabelId::new("fig:1")));
    let table = single_cell_link_table(target.clone());
    let blocks = vec![
      fixed_block(8.0),                           // idx0, bottom=18（シフト対象外）
      Block::stretchable_space(pt(4.0), pt(4.0)), // stretch アキ
      Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }, // idx1, 行高10。glue 後の y=22、bottom=32
      fixed_block(40.0),                          // 溢れて改ページ（不足 50-32=18 を配分）
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(fixed_block_ys(&pages[0]), vec![Length::pt(10.0)], "先頭のブロックはシフトされない");
    let PlacedBlock::Table { rows, .. } =
      pages[0].blocks.iter().find(|b| matches!(b, PlacedBlock::Table { .. })).expect("表があるはず")
    else {
      unreachable!("直前の matches! で確認済み");
    };
    let row_top_y = rows[0].top_y;
    assert!(close(row_top_y, 40.0), "行帯下端が 50 に達するよう +18 シフトされるはず: {row_top_y:?}");
    assert_eq!(pages[0].links.len(), 1, "{:?}", pages[0].links);
    let link = &pages[0].links[0];
    assert_eq!(link.target, target);
    assert!(close(link.y, row_top_y.to_pt()), "リンクは行と同量シフトされ揃ったままのはず: {link:?}");
  }

  #[test]
  fn pending_anchor_resolves_to_next_paragraph_top() {
    let geom = test_geometry();
    let blocks = vec![
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].anchors.len(), 1, "{:?}", pages[0].anchors);
    assert!(close(pages[0].anchors[0].y, 2.0));
    assert!(close(pages[0].anchors[0].x, 0.0));
    assert!(matches!(pages[0].anchors[0].id, AnchorId::Heading(_)));
  }

  #[test]
  fn consecutive_anchors_resolve_to_the_same_point() {
    // ラベル付き見出しと同じ並び（見出しキー → ラベル → 内容）
    let geom = test_geometry();
    let blocks = vec![
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      Block::Anchor(AnchorId::Label(LabelId::new("sec:x"))),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let anchors = &pages[0].anchors;
    assert_eq!(anchors.len(), 2, "{anchors:?}");
    assert_eq!(anchors[0].id, AnchorId::Heading(HeadingKey::new(0)));
    assert_eq!(anchors[1].id, AnchorId::Label(LabelId::new("sec:x")));
    assert_eq!((anchors[0].x, anchors[0].y), (anchors[1].x, anchors[1].y), "同じ座標で解決される");
  }

  #[test]
  fn pending_anchor_resolves_on_page_after_break() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(4),
      Block::Anchor(AnchorId::Label(LabelId::new("tab:x"))),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(pages[0].anchors.is_empty(), "ページ 1 にアンカーは無い: {:?}", pages[0].anchors);
    assert_eq!(pages[1].anchors.len(), 1, "{:?}", pages[1].anchors);
    assert!(close(pages[1].anchors[0].y, 2.0));
  }

  #[test]
  fn heading_landing_on_the_first_block_opens_the_page() {
    let geom = test_geometry();
    let blocks = vec![
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages[0].opening_headings, vec![HeadingKey::new(0)]);
  }

  #[test]
  fn heading_after_the_first_block_does_not_open_the_page() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(1),
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert!(pages[0].opening_headings.is_empty(), "{:?}", pages[0].opening_headings);
    assert!(pages[0].anchors.iter().any(|anchor| return anchor.id == AnchorId::Heading(HeadingKey::new(0))));
  }

  #[test]
  fn heading_carried_to_the_next_page_opens_that_page() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(4),
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(pages[0].opening_headings.is_empty(), "{:?}", pages[0].opening_headings);
    assert_eq!(pages[1].opening_headings, vec![HeadingKey::new(0)]);
  }

  #[test]
  fn heading_at_the_top_of_the_second_column_does_not_open_the_page() {
    let geom = two_column_geometry();
    let blocks = vec![
      paragraph_of_lines(4),
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "2 段目に収まるはず: {pages:?}");
    assert!(pages[0].opening_headings.is_empty(), "{:?}", pages[0].opening_headings);
    assert!(pages[0].anchors.iter().any(|anchor| return anchor.id == AnchorId::Heading(HeadingKey::new(0))));
  }

  #[test]
  fn paragraph_link_becomes_placed_link() {
    use crate::typeset::boxes::LinkTarget;
    let geom = test_geometry();
    let blocks = vec![paragraph(vec![linked_line(
      LinkTarget::External("https://example.com".to_string()),
      2,
    )])];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages[0].links.len(), 1, "{:?}", pages[0].links);
    let link = &pages[0].links[0];
    assert!(matches!(&link.target, LinkTarget::External(uri) if uri == "https://example.com"));
    assert!(close(link.x, 0.0));
    assert!(close(link.y, 2.0));
    assert!(close(link.width, 20.0));
    assert!(close(link.height, 10.0));
  }

  /// ページ内の最初の `PlacedBlock::Image` を取り出すヘルパ
  fn first_image(page: &Page) -> &PlacedBlock {
    return page.blocks.iter().find(|b| matches!(b, PlacedBlock::Image { .. })).expect("画像があるはず");
  }

  #[test]
  fn centered_image_shifts_x_to_horizontal_center() {
    let geom = test_geometry();
    let blocks = vec![Block::Image {
      origin: image_origin(),
      path: ProjectPath::new("x.png"),
      page_index: None,
      width: pt(20.0),
      height: pt(15.0),
      target_dpi: None,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Center,
    }];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let PlacedBlock::Image { x, .. } = first_image(&pages[0]) else {
      unreachable!()
    };
    assert!(close(*x, 40.0), "image.x={}", x.to_pt());
  }

  #[test]
  fn right_aligned_image_shifts_x_to_right_edge() {
    let geom = test_geometry();
    let blocks = vec![Block::Image {
      origin: image_origin(),
      path: ProjectPath::new("x.png"),
      page_index: None,
      width: pt(20.0),
      height: pt(15.0),
      target_dpi: None,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Right,
    }];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let PlacedBlock::Image { x, .. } = first_image(&pages[0]) else {
      unreachable!()
    };
    assert!(close(*x, 80.0), "image.x={}", x.to_pt());
  }

  #[test]
  fn centered_table_shifts_all_rows_x() {
    let geom = test_geometry();
    let table = table_box(vec![table_row("HEAD")], vec![table_row("R0")]);
    let blocks = vec![Block::Table {
      table,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Center,
    }];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let PlacedBlock::Table { rows, .. } =
      pages[0].blocks.iter().find(|b| matches!(b, PlacedBlock::Table { .. })).expect("表があるはず")
    else {
      unreachable!()
    };
    assert!(close(rows[0].boxes[0].dx, 40.0), "cell.x={}", rows[0].boxes[0].dx.to_pt());
  }

  #[test]
  fn full_width_table_is_not_shifted_by_center() {
    let geom = test_geometry();
    // 表幅が段幅（100）いっぱいの表
    let table = TableBox {
      width: pt(100.0),
      ..table_box(vec![table_row("HEAD")], vec![table_row("R0")])
    };
    let blocks = vec![Block::Table {
      table,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Center,
    }];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let PlacedBlock::Table { rows, .. } =
      pages[0].blocks.iter().find(|b| matches!(b, PlacedBlock::Table { .. })).expect("表があるはず")
    else {
      unreachable!()
    };
    assert!(close(rows[0].boxes[0].dx, 2.0), "cell.x={}", rows[0].boxes[0].dx.to_pt());
  }

  #[test]
  fn no_line_baseline_exceeds_page_limit() {
    let geom = test_geometry();

    let (pages, _) = break_pages_in_range(vec![paragraph_of_lines(12)], &geom);

    assert!(pages.len() >= 2, "複数ページに分かれる: {}", pages.len());
    for page in &pages {
      for block in &page.blocks {
        if let PlacedBlock::Line { line, baseline_y } = block {
          assert!(
            (*baseline_y + line.depth).to_pt() <= geom.page_limit.to_pt() + f32::EPSILON,
            "baseline={} depth={} が page_limit={} を超えた",
            baseline_y.to_pt(),
            line.depth.to_pt(),
            geom.page_limit.to_pt()
          );
        }
      }
    }
  }

  /// 合成済み単一行（[`Block::ComposedLine`]）のテスト用ヘルパ。幅・高さ・深さと任意のリンクを持つ
  fn composed_line(width: f32, height: f32, depth: f32, link: Option<LinkTarget>) -> Block {
    let width = pt(width);
    let height = pt(height);
    let depth = pt(depth);
    let links = link.map_or_else(Vec::new, |target| {
      return vec![LineLink {
        target,
        x0: Length::ZERO,
        x1: width,
      }];
    });
    return Block::ComposedLine {
      origin: None,
      line: Line {
        boxes: vec![PlacedHBox {
          hbox: HBox {
            content: HBoxContent::Atom(Vec::new()),
            width,
            height,
            depth,
          },
          dx: Length::ZERO,
          dy: Length::ZERO,
        }],
        height,
        depth,
        links,
        footnotes: Vec::new(),
        index_marks: Vec::new(),
        hanging: Length::ZERO,
      },
      leading: Length::pt(12.0),
    };
  }

  #[test]
  fn composed_line_places_at_baseline_with_leading() {
    let geom = test_geometry();
    let blocks = vec![
      composed_line(20.0, 8.0, 2.0, None),
      composed_line(20.0, 8.0, 2.0, None),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    let baselines: Vec<Length> = pages[0]
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Line { baseline_y, .. } => return Some(*baseline_y),
        _ => return None,
      })
      .collect();
    assert_eq!(baselines, pts(&[10.0, 22.0]));
  }

  #[test]
  fn composed_line_resolves_anchor_and_collects_link() {
    let geom = test_geometry();
    let blocks = vec![
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      composed_line(20.0, 8.0, 2.0, Some(LinkTarget::Internal(AnchorId::Heading(HeadingKey::new(5))))),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages[0].anchors.len(), 1, "{:?}", pages[0].anchors);
    assert!(close(pages[0].anchors[0].y, 2.0));
    assert_eq!(pages[0].links.len(), 1, "{:?}", pages[0].links);
    assert!(
      matches!(&pages[0].links[0].target, LinkTarget::Internal(k) if *k == AnchorId::Heading(HeadingKey::new(5)))
    );
    assert!(close(pages[0].links[0].y, 2.0));
    assert!(close(pages[0].links[0].height, 10.0));
  }

  #[test]
  fn composed_lines_break_across_pages() {
    let geom = test_geometry();
    let blocks: Vec<Block> = iter::repeat_n(composed_line(20.0, 8.0, 2.0, None), 5).collect();

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    let PlacedBlock::Line { baseline_y, .. } = pages[1].blocks.first().expect("2 ページ目に行があるはず")
    else {
      panic!("Line を期待");
    };
    assert!(close(*baseline_y, 10.0));
  }

  #[test]
  fn two_column_flow_fills_left_then_right_then_next_page() {
    let geom = two_column_geometry();

    let (pages, _) = break_pages_in_range(vec![paragraph_of_lines(9)], &geom);

    let page_lines = |page: &Page| -> Vec<(f32, f32)> {
      return page
        .blocks
        .iter()
        .filter_map(|b| match b {
          PlacedBlock::Line { line, baseline_y } => return Some(((*baseline_y).to_pt(), line.boxes[0].dx.to_pt())),
          _ => return None,
        })
        .collect();
    };
    assert_eq!(pages.len(), 2, "{pages:?}");
    let p0 = page_lines(&pages[0]);
    assert_eq!(p0.len(), 7, "1 ページ目は左段 4 行 + 右段 3 行（widow 制御で右段の 4 行目が繰り下がる）: {p0:?}");
    assert_eq!(p0[0..4], [(10.0, 0.0), (22.0, 0.0), (34.0, 0.0), (46.0, 0.0)], "左段は x=0 で 10,22,34,46");
    assert_eq!(
      p0[4..7],
      [(10.0, 55.0), (22.0, 55.0), (34.0, 55.0)],
      "右段は x=55 で baseline がリセットされ、末尾 2 行を送るため 3 行"
    );
    let p1 = page_lines(&pages[1]);
    assert_eq!(p1, [(10.0, 0.0), (22.0, 0.0)], "末尾 2 行（8・9 行目）が次ページ左段に揃う");
  }

  #[test]
  fn two_column_paragraph_link_rect_uses_column_offset() {
    use crate::typeset::boxes::LinkTarget;
    let geom = two_column_geometry();
    let link_para = paragraph(vec![linked_line(
      LinkTarget::External("https://example.com".to_string()),
      2,
    )]);
    let blocks = vec![paragraph_of_lines(5), link_para];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "全行が 1 ページの 2 段に収まる: {pages:?}");
    let link = pages[0]
      .links
      .iter()
      .find(|l| matches!(&l.target, LinkTarget::External(uri) if uri == "https://example.com"))
      .expect("External リンクがあるはず");
    assert!(close(link.x, 55.0), "リンク x={} は段オフセット 55", link.x.to_pt());
    assert!(close(link.width, 20.0), "リンク幅={}", link.width.to_pt());
  }

  #[test]
  fn breakable_table_spans_columns_uses_column_offset() {
    let geom = two_column_geometry();
    let table = table_box(Vec::new(), (0..6).map(|i| return table_row(&format!("R{i}"))).collect());

    let (pages, _) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &geom,
    );

    assert_eq!(pages.len(), 1, "{pages:?}");
    let xs: Vec<Length> = pages[0]
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Table { rows, .. } => return rows.first()?.boxes.first().map(|placed| return placed.dx),
        _ => return None,
      })
      .collect();
    assert_eq!(xs.len(), 2, "左段断片 + 右段断片の 2 つ: {xs:?}");
    assert!(close(xs[0], 2.0), "1 つ目（左段）のセル x={}", xs[0].to_pt());
    assert!(close(xs[1], 57.0), "2 つ目（右段）のセル x={}", xs[1].to_pt());
  }

  /// 2 段組みで区切り罫線も出すテスト用ジオメトリ（段幅 45・右段オフセット 55）
  fn two_column_geometry_with_footnote_rule() -> PageGeometry {
    return PageGeometry {
      num_columns: 2,
      column_gap: Length::pt(10.0),
      column_width: Length::pt(45.0),
      ..geometry_with_footnote_rule()
    };
  }

  /// 左段と右段の両方に脚注が付く 8 行段落を作る（`two_column_geometry_with_footnote_rule` 前提）
  ///
  /// 脚注の予約でリージョンが縮むため、この版面では 0 行目が左段・2 行目が右段に着地する。
  fn paragraph_with_footnotes_in_both_columns(left: FootnoteBody, right: FootnoteBody) -> Block {
    let mut left = Some(left);
    let mut right = Some(right);
    return paragraph(
      (0..8)
        .map(|i| {
          let footnote = match i {
            0 => left.take(),
            2 => right.take(),
            _ => None,
          };
          return Line {
            footnotes: footnote.into_iter().collect(),
            ..body_line()
          };
        })
        .collect(),
    );
  }

  /// ページの脚注のうち、指定番号の区切り罫線の x（罫線が無ければ `None`）
  fn footnote_rule_x(page: &Page, number: u32) -> Option<Length> {
    return footnote_numbered(page, number)?.blocks.iter().find_map(|b| match b {
      PlacedBlock::Rule { x, .. } => return Some(*x),
      _ => return None,
    });
  }

  /// ページの脚注のうち、指定番号の本体行の先頭ボックスの x 列
  fn footnote_line_xs(page: &Page, number: u32) -> Vec<Length> {
    return footnote_numbered(page, number)
      .expect("指定番号の脚注があるはず")
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Line { line, .. } => return line.boxes.first().map(|placed| return placed.dx),
        _ => return None,
      })
      .collect();
  }

  #[test]
  fn two_column_footnote_link_rect_uses_column_offset() {
    let geom = two_column_geometry_with_footnote_rule();
    let blocks = vec![paragraph_with_footnotes_in_both_columns(
      footnote_of_lines_with_link_at(1, 1, 0, "https://left.example"),
      footnote_of_lines_with_link_at(2, 1, 0, "https://right.example"),
    )];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    // 空振り検知。罫線の x は段オフセットを持つので、
    // 「左段と右段の両方に脚注が着地した」ことの前提条件として使える
    let left_rule = footnote_rule_x(&pages[0], 1).expect("左段の脚注 1 に区切り罫線があるはず");
    let right_rule = footnote_rule_x(&pages[0], 2).expect("右段の脚注 2 に区切り罫線があるはず");
    assert!(close(left_rule, 0.0), "脚注 1 が左段に着地していない（罫線 x={}）", left_rule.to_pt());
    assert!(close(right_rule, 55.0), "脚注 2 が右段に着地していない（罫線 x={}）", right_rule.to_pt());

    for (number, uri, expected) in [
      (1u32, "https://left.example", 0.0),
      (2u32, "https://right.example", 55.0),
    ] {
      let links = external_links(&pages[0], uri);
      assert_eq!(links.len(), 1, "{uri} のクリック矩形は 1 つのはず: {links:?}");
      assert!(
        close(links[0].x, expected),
        "{uri} の矩形 x={} は段オフセット {expected} のはず",
        links[0].x.to_pt()
      );
      let xs = footnote_line_xs(&pages[0], number);
      assert_eq!(xs.first().copied(), Some(links[0].x), "矩形 x が脚注本体のテキスト位置と一致するはず");
    }
  }

  #[test]
  fn is_content_block_classifies_variants() {
    assert!(is_content_block(&paragraph_of_lines(1)));
    assert!(is_content_block(&fixed_block(1.0)));
    assert!(!is_content_block(&Block::fixed_space(pt(5.0))));
    assert!(!is_content_block(&Block::KeepWithNext));
    assert!(!is_content_block(&Block::PageBreak));
  }

  /// 位置 `y`・脚注予約 `reserved` のカーソル
  fn cursor(y: f32, at_edge: bool, reserved: f32) -> RegionCursor {
    return RegionCursor {
      y: pt(y),
      at_edge,
      footnote_reserved: pt(reserved),
    };
  }

  /// 高さ 8・深さ 2 の空行（カーソル判定のテスト用）
  fn bare_line() -> Line {
    return Line {
      boxes: Vec::new(),
      height: pt(8.0),
      depth: pt(2.0),
      links: Vec::new(),
      footnotes: Vec::new(),
      index_marks: Vec::new(),
      hanging: Length::ZERO,
    };
  }

  #[test]
  fn region_limit_subtracts_footnote_reservation() {
    assert_eq!(cursor(10.0, false, 14.0).region_limit(&test_geometry()), Ok(pt(36.0)));
  }

  #[test]
  fn overflows_uses_the_reserved_limit() {
    let geom = test_geometry();

    assert_eq!(cursor(26.0, false, 14.0).overflows(pt(10.0), &geom), Ok(false), "下端 36 は下限 36 に収まる");
    assert_eq!(cursor(26.0, false, 14.0).overflows(pt(11.0), &geom), Ok(true), "下端 37 は下限 36 を超える");
  }

  #[test]
  fn defers_unbreakable_only_when_an_empty_region_would_hold_it() {
    let geom = test_geometry();

    assert_eq!(
      cursor(30.0, false, 0.0).defers_unbreakable(pt(30.0), &geom),
      Ok(true),
      "空リージョンなら 40 ≤ 50 で収まる"
    );
    assert_eq!(
      cursor(30.0, false, 0.0).defers_unbreakable(pt(45.0), &geom),
      Ok(false),
      "空リージョンでも収まらないなら送らない"
    );
    assert_eq!(cursor(10.0, false, 0.0).defers_unbreakable(pt(30.0), &geom), Ok(false), "収まるなら送らない");
  }

  #[test]
  fn line_baseline_drops_by_ascent_after_an_edge_block() {
    assert_eq!(cursor(20.0, false, 0.0).line_baseline(&bare_line()), Ok(pt(20.0)));
    assert_eq!(cursor(20.0, true, 0.0).line_baseline(&bare_line()), Ok(pt(28.0)));
  }

  #[test]
  fn line_overflows_compares_descender_with_the_reserved_limit() {
    let geom = test_geometry();

    assert_eq!(
      cursor(34.0, false, 14.0).line_overflows(&bare_line(), &geom),
      Ok(false),
      "下端 36 は下限 36 に収まる"
    );
    assert_eq!(
      cursor(34.0, false, 26.0).line_overflows(&bare_line(), &geom),
      Ok(true),
      "下端 36 は下限 24 を超える"
    );
  }

  #[test]
  fn below_and_after_line_keep_the_reservation() {
    let start = cursor(20.0, false, 14.0);

    assert_eq!(start.below(pt(5.0)), Ok(cursor(25.0, true, 14.0)));
    assert_eq!(start.after_line(pt(22.0), pt(12.0)), Ok(cursor(34.0, false, 14.0)));
  }

  #[test]
  fn break_pages_attributes_a_placement_overflow_to_the_image_that_overflowed() {
    let Block::Image {
      origin,
      path,
      page_index,
      width,
      target_dpi,
      indent,
      right_indent,
      align,
      ..
    } = image_block(10.0, 10.0)
    else {
      unreachable!("image_block は Block::Image を返す");
    };
    let blocks = vec![Block::Image {
      origin,
      path,
      page_index,
      width,
      height: Length::from_sp(i64::MAX),
      target_dpi,
      indent,
      right_indent,
      align,
    }];

    let result = break_pages(galley_of(blocks, &test_geometry()));

    assert_eq!(
      result.err(),
      Some(ElementOverflow {
        origin: Some(image_origin())
      })
    );
  }

  #[test]
  fn break_pages_attributes_an_overflowing_glue_to_no_element() {
    let blocks = vec![Block::Glue {
      natural: Length::from_sp(i64::MAX),
      stretch: Length::ZERO,
    }];

    let result = break_pages(galley_of(blocks, &test_geometry()));

    assert_eq!(result.err(), Some(ElementOverflow { origin: None }));
  }

  #[test]
  fn keep_group_end_links_heading_to_following_block() {
    let blocks = vec![
      paragraph_of_lines(1),
      Block::fixed_space(pt(3.0)),
      Block::KeepWithNext,
      paragraph_of_lines(2),
    ];

    assert_eq!(keep_group_end(&blocks, 0), Some(3));
  }

  #[test]
  fn keep_group_end_none_without_forbid() {
    let blocks = vec![
      paragraph_of_lines(1),
      Block::fixed_space(pt(3.0)),
      paragraph_of_lines(2),
    ];

    assert_eq!(keep_group_end(&blocks, 0), None);
  }

  #[test]
  fn keep_group_end_chains_consecutive_headings() {
    let blocks = vec![
      paragraph_of_lines(1),
      Block::fixed_space(pt(3.0)),
      Block::KeepWithNext,
      paragraph_of_lines(1),
      Block::fixed_space(pt(3.0)),
      Block::KeepWithNext,
      paragraph_of_lines(2),
    ];

    assert_eq!(keep_group_end(&blocks, 0), Some(6));
  }

  #[test]
  fn keep_group_end_forbid_then_forced_break_ends_group() {
    // 見出しの直後に \pagebreak が来る列: 分割禁止があっても強制改ページで keep グループは切れる
    let blocks = vec![
      paragraph_of_lines(1),
      Block::KeepWithNext,
      Block::PageBreak,
      paragraph_of_lines(2),
    ];

    assert_eq!(keep_group_end(&blocks, 0), None);
  }

  #[test]
  fn keep_group_end_skips_anchor() {
    let blocks = vec![
      paragraph_of_lines(1),
      Block::KeepWithNext,
      Block::Anchor(AnchorId::Heading(HeadingKey::new(0))),
      paragraph_of_lines(2),
    ];

    assert_eq!(keep_group_end(&blocks, 0), Some(3));
  }

  #[test]
  fn heading_kept_with_body_moves_to_next_page() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(3), // filler
      paragraph_of_lines(1), // 見出し
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(2), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![3, 3], "{pages:?}");
  }

  #[test]
  fn heading_without_keep_marker_is_orphaned() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(3),
      paragraph_of_lines(1),
      Block::fixed_space(pt(0.0)),
      paragraph_of_lines(2),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![4, 2], "{pages:?}");
  }

  #[test]
  fn consecutive_headings_move_together() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(3),
      paragraph_of_lines(1), // 見出し 1
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(1), // 見出し 2
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(2), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![3, 4], "{pages:?}");
  }

  #[test]
  fn heading_with_fitting_body_stays_in_place() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(1), // filler → y=22
      paragraph_of_lines(1), // 見出し
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(2), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![4], "{pages:?}");
  }

  #[test]
  fn doc_final_heading_without_body_does_not_hang() {
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(3),
      paragraph_of_lines(1),
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![4], "{pages:?}");
  }

  #[test]
  fn unavoidable_keep_at_region_top_does_not_add_blank_page() {
    let geom = PageGeometry {
      page_limit: Length::pt(30.0),
      ..test_geometry()
    };
    let blocks = vec![
      paragraph_of_lines(1), // 見出し（ページ先頭）
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(2), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![1, 2], "{pages:?}");
  }

  #[test]
  fn heading_kept_with_body_when_footnote_reservation_shrinks_region() {
    // 1 行目の脚注 2 行でエリア 26 → 実効下限 24。見出し（ベースライン 22）は収まるが、
    // 本文 1 行目（ベースライン 34）は収まらない
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 2)]),
      paragraph_of_lines(1), // 見出し
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(2), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![1, 3], "{pages:?}");
    assert_eq!(pages[0].footnotes.len(), 1, "脚注は参照行と同じ 1 ページ目に残る");
  }

  #[test]
  fn heading_kept_with_body_whose_first_line_carries_a_footnote() {
    // 本文 1 行目（ベースライン 46）は自前の脚注（エリア 14）込みでは下限 36 を超える
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(2), // filler
      paragraph_of_lines(1), // 見出し
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      single_line_paragraph(vec![footnote_of_lines(1, 1)]), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![2, 2], "{pages:?}");
    assert_eq!(pages[1].footnotes.len(), 1, "脚注は本文と一緒に 2 ページ目へ移る");
  }

  #[test]
  fn heading_kept_with_image_when_footnote_reservation_shrinks_region() {
    // 見出しの後の画像（y 34 から高さ 10 → 下端 44）は実効下限 24 を超える
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 2)]),
      paragraph_of_lines(1), // 見出し
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      fixed_block(10.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![1, 1], "{pages:?}");
    assert_eq!(fixed_block_ys(&pages[1]), pts(&[22.0]), "画像は見出し（ベースライン 10）の 1 行送り下");
  }

  #[test]
  fn heading_kept_with_short_body_that_widow_control_sends_whole() {
    // 脚注なし。本文 3 行のうち 2 行は収まるが、widow 補正が 4 行未満の段落を丸ごと送る
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(1), // filler
      paragraph_of_lines(1), // 見出し
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(3), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![1, 4], "{pages:?}");
  }

  #[test]
  fn heading_with_body_fitting_under_footnote_reservation_stays_in_place() {
    // 脚注 1 行でエリア 14 → 実効下限 36。本文（ベースライン 34・下端 36）はちょうど収まる
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 1)]),
      paragraph_of_lines(1), // 見出し
      Block::fixed_space(pt(0.0)),
      Block::KeepWithNext,
      paragraph_of_lines(1), // 本文
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(line_counts(&pages), vec![3], "{pages:?}");
  }

  /// 下端揃えを有効にしたテスト用ジオメトリ（他は `test_geometry` と同じ）
  fn flush_geometry() -> PageGeometry {
    return PageGeometry {
      flush_bottom: true,
      ..test_geometry()
    };
  }

  /// 高さ `height` の内容ブロック（幅 10・左揃えの画像）
  fn fixed_block(height: f32) -> Block {
    return Block::Image {
      origin: image_origin(),
      path: ProjectPath::new("fixture.png"),
      page_index: None,
      width: Length::pt(10.0),
      height: pt(height),
      target_dpi: None,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    };
  }

  /// ページ内の [`fixed_block`] の上端 y を上から順に集める
  fn fixed_block_ys(page: &Page) -> Vec<Length> {
    return page
      .blocks
      .iter()
      .filter_map(|b| match b {
        PlacedBlock::Image { y, .. } => return Some(*y),
        _ => return None,
      })
      .collect();
  }

  /// ページ内ブロックの底辺の最大値（版面下端に達したかの確認用）
  fn max_block_bottom(page: &Page) -> f32 {
    return page
      .blocks
      .iter()
      .map(block_bottom)
      .max()
      .expect("版面下端の確認はブロックを持つページだけに使う")
      .to_pt();
  }

  /// 2 つの `f32` がほぼ等しいか（配置座標の比較用）
  fn approx(a: f32, b: f32) -> bool { return (a - b).abs() < 1e-3; }

  #[test]
  fn flush_bottom_distributes_deficit_into_stretch_glue() {
    let geom = flush_geometry();
    let blocks = vec![
      fixed_block(10.0),                          // y=10..20
      Block::stretchable_space(pt(4.0), pt(4.0)), // 24
      fixed_block(10.0),                          // y=24..34
      Block::stretchable_space(pt(4.0), pt(4.0)), // 38
      fixed_block(10.0),                          // y=38..48（不足 2pt）
      fixed_block(10.0),                          // 溢れて改ページ（1 ページ目を確定＝下端揃え発火）
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2);
    assert_eq!(fixed_block_ys(&pages[0]), pts(&[10.0, 25.0, 40.0]));
    assert!(approx(max_block_bottom(&pages[0]), 50.0), "{:?}", pages[0]);
    assert_eq!(fixed_block_ys(&pages[1]), pts(&[10.0]));
  }

  #[test]
  fn flush_bottom_disabled_keeps_ragged_bottom() {
    let geom = test_geometry();
    let blocks = vec![
      fixed_block(10.0),
      Block::stretchable_space(pt(4.0), pt(4.0)),
      fixed_block(10.0),
      Block::stretchable_space(pt(4.0), pt(4.0)),
      fixed_block(10.0),
      fixed_block(10.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(fixed_block_ys(&pages[0]), pts(&[10.0, 24.0, 38.0]));
    assert!(approx(max_block_bottom(&pages[0]), 48.0));
  }

  #[test]
  fn flush_bottom_skips_page_before_forced_break() {
    let geom = flush_geometry();
    let blocks = vec![
      fixed_block(10.0),
      Block::stretchable_space(pt(4.0), pt(4.0)),
      fixed_block(10.0),
      Block::PageBreak, // このページは強制改ページで終わる → 揃えない
      fixed_block(10.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2);
    assert_eq!(fixed_block_ys(&pages[0]), pts(&[10.0, 24.0]));
    assert_eq!(fixed_block_ys(&pages[1]), pts(&[10.0]));
  }

  #[test]
  fn flush_bottom_shifts_each_element_by_its_own_preceding_stretch() {
    // 伸縮アキ 2 個の前・間・後に行（リンク付き）とアンカーを置く。
    // 不足 = 50 − 44 = 6、分母 = 末尾行より前の stretch 8 → ratio 0.75。
    // 先行 stretch が 0 / 4 / 8 の要素はそれぞれ +0 / +3 / +6 動く
    let geom = flush_geometry();
    let link = || return Some(LinkTarget::External("https://example.com".to_string()));
    let blocks = vec![
      Block::Anchor(AnchorId::Label(LabelId::new("a0"))),
      composed_line(20.0, 8.0, 2.0, link()), // baseline 10（先行 stretch 0）
      Block::stretchable_space(pt(4.0), pt(4.0)),
      Block::Anchor(AnchorId::Label(LabelId::new("a1"))),
      composed_line(20.0, 8.0, 2.0, link()), // baseline 26（先行 stretch 4）
      Block::stretchable_space(pt(4.0), pt(4.0)),
      composed_line(20.0, 8.0, 2.0, link()), // baseline 42・下端 44（先行 stretch 8）
      fixed_block(30.0),                     // 溢れて改ページ（1 ページ目を確定＝下端揃え発火）
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(page_baselines(&pages[0]), pts(&[10.0, 29.0, 48.0]));
    let anchor_ys: Vec<Length> = pages[0].anchors.iter().map(|a| return a.y).collect();
    assert_eq!(anchor_ys, pts(&[2.0, 21.0]), "アンカーは同じ着地の行と同量だけ動く: {:?}", pages[0].anchors);
    let link_ys: Vec<Length> = pages[0].links.iter().map(|l| return l.y).collect();
    assert_eq!(link_ys, pts(&[2.0, 21.0, 40.0]), "リンク矩形は自分の行と同量だけ動く: {:?}", pages[0].links);
  }

  #[test]
  fn flush_bottom_leaves_footnote_links_and_anchors_unshifted() {
    // 2 行目は本文リンクと 1 行脚注（リンク付き）を持つ。脚注エリア 14（gap 4 + 行 10）で
    // region_limit = 36、不足 = 36 − 28 = 8、分母 = 先行 stretch 4 → ratio 2、2 行目は +8。
    // 脚注は region_limit 36 + gap 4 = 40 から組まれ、揃えでは動かない
    let geom = flush_geometry();
    let blocks = vec![
      paragraph_of_lines(1), // baseline 10
      Block::stretchable_space(pt(4.0), pt(4.0)),
      paragraph(vec![Line {
        footnotes: vec![footnote_of_lines_with_link_at(
          1,
          1,
          0,
          "https://example.com",
        )],
        ..linked_line(LinkTarget::Internal(AnchorId::Label(LabelId::new("body"))), 1)
      }]), // baseline 26 → 揃え後 34
      fixed_block(30.0), // 溢れて改ページ
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(page_baselines(&pages[0]), pts(&[10.0, 34.0]));
    let body_link = pages[0]
      .links
      .iter()
      .find(|l| return matches!(l.target, LinkTarget::Internal(_)))
      .expect("本文リンクがあるはず");
    assert!(close(body_link.y, 26.0), "本文リンクは行と一緒に +8 動く: {body_link:?}");
    assert_eq!(footnote_baselines(&pages[0], 1), pts(&[48.0]), "脚注本体は揃えで動かない");
    let footnote_links = external_links(&pages[0], "https://example.com");
    assert_eq!(footnote_links.len(), 1, "{:?}", pages[0].links);
    assert!(close(footnote_links[0].y, 40.0), "脚注のリンクは脚注行の上端のまま: {:?}", footnote_links[0]);
    let footnote_anchor = pages[0]
      .anchors
      .iter()
      .find(|a| return matches!(a.id, AnchorId::Footnote(_)))
      .expect("脚注先頭のアンカーがあるはず");
    assert!(close(footnote_anchor.y, 40.0), "脚注のアンカーは脚注の上端のまま: {footnote_anchor:?}");
  }

  #[test]
  fn table_redraws_the_repeated_head_after_a_break() {
    // head 1 行 + 本体 5 行（行高 10）は 2 ページに割れ、2 ページ目の先頭に再掲ヘッダが積まれる。
    // 再掲ヘッダの断片はリンクだけを持ち（索引語は表エンジンが除く）、初出の断片の索引語は 1 ページ目に帰属する
    let geom = test_geometry();
    let head =
      with_index(with_link(table_row("HEAD"), LinkTarget::External("https://example.com".to_string())), "ヘッダ語");
    let table = table_box(vec![head], (0..5).map(|i| return table_row(&format!("R{i}"))).collect());

    let (pages, _) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &geom,
    );

    assert_eq!(pages.len(), 2, "{pages:?}");
    for (index, page) in pages.iter().enumerate() {
      assert_eq!(first_table_row_text(page).as_deref(), Some("HEAD"), "page {index}: 先頭行はヘッダ");
      let links = external_links(page, "https://example.com");
      assert_eq!(links.len(), 1, "page {index}: head のリンクは断片ごとに 1 つ: {:?}", page.links);
      assert!(close(links[0].y, 10.0), "page {index}: head は各断片の先頭行: {:?}", links[0]);
      assert!(close(links[0].height, 10.0), "page {index}: {:?}", links[0]);
    }
    let words: Vec<Vec<&str>> = pages
      .iter()
      .map(|page| return page.index_entries.iter().map(|e| return e.word.as_str()).collect())
      .collect();
    assert_eq!(words, vec![vec!["ヘッダ語"], vec![]], "索引語は初出の断片のページだけ");
  }

  #[test]
  fn pending_anchor_before_breakable_table_lands_with_the_first_row_on_the_next_page() {
    // 3 行段落の後（y=46）で表を開始するが、最初の行（高さ 10）は収まらず次ページへ送られる。
    // アンカーは表の実配置（2 ページ目の先頭行上端 = margin_top）で解決し、1 ページ目には残らない
    let geom = test_geometry();
    let table = table_box(Vec::new(), vec![table_row("R0"), table_row("R1")]);
    let blocks = vec![
      paragraph_of_lines(3),
      Block::Anchor(AnchorId::Label(LabelId::new("tab:x"))),
      Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(first_table_row_text(&pages[0]), None, "表は 1 ページ目に無い");
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("R0"));
    assert!(pages[0].anchors.is_empty(), "前ページにアンカーは残らない: {:?}", pages[0].anchors);
    assert_eq!(pages[1].anchors.len(), 1, "{:?}", pages[1].anchors);
    assert!(close(pages[1].anchors[0].x, 0.0), "{:?}", pages[1].anchors[0]);
    assert!(close(pages[1].anchors[0].y, 10.0), "先頭行の上端 = margin_top: {:?}", pages[1].anchors[0]);
  }

  #[test]
  fn pending_anchor_before_breakable_table_lands_in_the_column_of_the_first_row() {
    // 2 段。左段 3 行（y=46）の後の表の先頭行（高さ 10）が収まらず右段へ送られる。
    // アンカーの x は着地段（右段）のオフセット 55、y は右段先頭 = margin_top
    let geom = two_column_geometry();
    let table = table_box(Vec::new(), vec![table_row("R0"), table_row("R1")]);
    let blocks = vec![
      paragraph_of_lines(3),
      Block::Anchor(AnchorId::Label(LabelId::new("tab:x"))),
      Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(first_table_row_text(&pages[0]).as_deref(), Some("R0"));
    let PlacedBlock::Table { rows, .. } =
      pages[0].blocks.iter().find(|b| matches!(b, PlacedBlock::Table { .. })).expect("表があるはず")
    else {
      unreachable!("直前の matches! で確認済み");
    };
    assert!(close(rows[0].boxes[0].dx, 57.0), "先頭行は右段（55 + padding 2）: {:?}", rows[0].boxes[0]);
    assert_eq!(pages[0].anchors.len(), 1, "{:?}", pages[0].anchors);
    assert!(close(pages[0].anchors[0].x, 55.0), "右段のオフセット: {:?}", pages[0].anchors[0]);
    assert!(close(pages[0].anchors[0].y, 10.0), "右段の先頭: {:?}", pages[0].anchors[0]);
  }

  #[test]
  fn pending_anchor_before_unbreakable_table_moves_with_the_whole_table() {
    // 分割禁止の表（高さ 20）は y=46 に収まらず、先読みで表ごと次ページへ送られる。
    // アンカーは 2 ページ目の表先頭で解決する
    let geom = test_geometry();
    let table = TableBox {
      breakable: false,
      ..table_box(Vec::new(), vec![table_row("R0"), table_row("R1")])
    };
    let blocks = vec![
      paragraph_of_lines(3),
      Block::Anchor(AnchorId::Label(LabelId::new("tab:x"))),
      Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(first_table_row_text(&pages[1]).as_deref(), Some("R0"));
    assert!(pages[0].anchors.is_empty(), "{:?}", pages[0].anchors);
    assert_eq!(pages[1].anchors.len(), 1, "{:?}", pages[1].anchors);
    assert!(close(pages[1].anchors[0].x, 0.0), "{:?}", pages[1].anchors[0]);
    assert!(close(pages[1].anchors[0].y, 10.0), "{:?}", pages[1].anchors[0]);
  }

  #[test]
  fn pending_anchor_survives_suppressed_blank_page() {
    // アンカーの後ろに強制改ページが 2 連続。1 つ目で 1 ページ目が確定し、2 つ目は内容が無いので
    // 白紙ページを作らない。その間アンカーは未解決のまま保持され、次の段落の先頭で 2 ページ目に解決する
    let geom = test_geometry();
    let blocks = vec![
      paragraph_of_lines(1),
      Block::Anchor(AnchorId::Label(LabelId::new("x"))),
      Block::PageBreak,
      Block::PageBreak,
      paragraph_of_lines(1),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(pages[0].anchors.is_empty(), "{:?}", pages[0].anchors);
    assert_eq!(pages[1].anchors.len(), 1, "{:?}", pages[1].anchors);
    assert!(close(pages[1].anchors[0].y, 2.0), "{:?}", pages[1].anchors[0]);
  }

  /// 幅 `width`・高さ `height`・深さ `depth` の箱 1 つだけの段落（[`paragraph_origin`] に帰属する）
  fn one_box_paragraph(width: f32, height: f32, depth: f32) -> Block {
    return Block::Paragraph {
      origin: Some(paragraph_origin()),
      lines: vec![box_line(width, height, depth)],
      leading: pt(12.0),
    };
  }

  /// 抜粋が空（テキストを持たない箱）で `origin` に帰属する行のはみ出し記録
  fn line_overflow(page_index: usize, axis: OverflowAxis, excess: f32, origin: Option<NodeId>) -> Overflow {
    return Overflow {
      page_index,
      kind: OverflowKind::Line {
        origin,
        excerpt: String::new(),
        axis,
        excess: pt(excess),
      },
    };
  }

  #[test]
  fn line_wider_than_column_is_recorded_once_with_its_excess() {
    let blocks = vec![one_box_paragraph(130.0, 8.0, 2.0)];

    let (_, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(
      overflows,
      vec![line_overflow(
        0,
        OverflowAxis::Horizontal,
        30.0,
        Some(paragraph_origin())
      )]
    );
  }

  /// 幅 `width` の箱 1 個の行のうち、末尾の `hanging` をぶら下げた句読点とした行
  fn hanging_line(width: f32, hanging: f32) -> Line {
    return Line {
      hanging: pt(hanging),
      ..box_line(width, 8.0, 2.0)
    };
  }

  #[test]
  fn line_overflow_ignores_the_hanging_comma_only() {
    let fits = Block::Paragraph {
      origin: Some(paragraph_origin()),
      lines: vec![hanging_line(106.0, 6.0)],
      leading: pt(12.0),
    };
    let overflowing = Block::Paragraph {
      origin: Some(paragraph_origin()),
      lines: vec![hanging_line(108.0, 6.0)],
      leading: pt(12.0),
    };

    let (_, fits_overflows) = break_pages_in_range(vec![fits], &test_geometry());
    let (_, overflowing_overflows) = break_pages_in_range(vec![overflowing], &test_geometry());

    assert!(fits_overflows.is_empty(), "{fits_overflows:?}");
    assert_eq!(
      overflowing_overflows,
      vec![line_overflow(
        0,
        OverflowAxis::Horizontal,
        2.0,
        Some(paragraph_origin())
      )]
    );
  }

  #[test]
  fn footnote_line_overflow_ignores_the_hanging_comma_only() {
    let paragraph_with = |line: Line| {
      return single_line_paragraph(vec![footnote_item(1, vec![line], pt(12.0))]);
    };

    let (_, fits_overflows) = break_pages_in_range(vec![paragraph_with(hanging_line(106.0, 6.0))], &test_geometry());
    let (_, overflowing_overflows) =
      break_pages_in_range(vec![paragraph_with(hanging_line(108.0, 6.0))], &test_geometry());

    assert!(fits_overflows.is_empty(), "{fits_overflows:?}");
    assert_eq!(
      overflowing_overflows,
      vec![line_overflow(
        0,
        OverflowAxis::Horizontal,
        2.0,
        Some(footnote_origin(1))
      )]
    );
  }

  #[test]
  fn overflow_within_tolerance_is_not_recorded() {
    for width in [100.0, 100.05] {
      let blocks = vec![one_box_paragraph(width, 8.0, 2.0)];

      let (_, overflows) = break_pages_in_range(blocks, &test_geometry());

      assert!(overflows.is_empty(), "許容量 0.1pt 以下は記録しないはず: width={width} {overflows:?}");
    }
  }

  #[test]
  fn line_wider_than_its_column_is_recorded_in_two_columns() {
    // 幅 50 は 2 段の段幅 45 を超えるが、単段（段幅 100）なら収まる
    let blocks = vec![one_box_paragraph(50.0, 8.0, 2.0)];

    let (_, overflows) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(
      overflows,
      vec![line_overflow(
        0,
        OverflowAxis::Horizontal,
        5.0,
        Some(paragraph_origin())
      )]
    );
  }

  #[test]
  fn composed_line_wider_than_column_is_recorded() {
    let line = Line {
      boxes: vec![PlacedHBox {
        hbox: HBox {
          content: HBoxContent::Atom(Vec::new()),
          width: pt(120.0),
          height: pt(8.0),
          depth: pt(2.0),
        },
        dx: Length::ZERO,
        dy: Length::ZERO,
      }],
      ..test_line()
    };
    // 目次の行のように元の要素を持つ合成行は、その要素を指す
    let blocks = vec![
      Block::ComposedLine {
        origin: Some(paragraph_origin()),
        line: line.clone(),
        leading: pt(12.0),
      },
      Block::ComposedLine {
        origin: None,
        line,
        leading: pt(12.0),
      },
    ];

    let (_, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(
      overflows,
      vec![
        line_overflow(0, OverflowAxis::Horizontal, 20.0, Some(paragraph_origin())),
        line_overflow(0, OverflowAxis::Horizontal, 20.0, None),
      ]
    );
  }

  #[test]
  fn line_deeper_than_region_is_recorded_as_vertical() {
    // ベースライン 10 + 深さ 45 = 55 が page_limit 50 を超える。送っても改善しないのでその場に置く
    let blocks = vec![one_box_paragraph(10.0, 8.0, 45.0)];

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(
      overflows,
      vec![line_overflow(
        0,
        OverflowAxis::Vertical,
        5.0,
        Some(paragraph_origin())
      )]
    );
  }

  #[test]
  fn footnote_body_line_overflow_points_at_the_footnote() {
    // 本文段落ではなく、はみ出した本体行を持つ脚注を指す。記録はその脚注が着地したページで 1 回
    let footnote = footnote_item(1, vec![box_line(130.0, 8.0, 2.0)], pt(12.0));
    let mut paragraph = single_line_paragraph(vec![footnote]);
    if let Block::Paragraph { origin, .. } = &mut paragraph {
      *origin = Some(paragraph_origin());
    }

    let (_, overflows) = break_pages_in_range(vec![paragraph], &test_geometry());

    assert_eq!(
      overflows,
      vec![line_overflow(
        0,
        OverflowAxis::Horizontal,
        30.0,
        Some(footnote_origin(1))
      )]
    );
  }

  #[test]
  fn carried_footnote_line_is_recorded_on_the_page_it_lands_on() {
    // 4 行の脚注のうち 3 行が 1 ページ目、幅 130 の最終行が 2 ページ目へ繰り越される
    let body = vec![
      body_line(),
      body_line(),
      body_line(),
      box_line(130.0, 8.0, 2.0),
    ];
    let blocks = vec![
      single_line_paragraph(vec![footnote_item(1, body, pt(12.0))]),
      single_line_paragraph(vec![]),
    ];

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(footnote_layout(&pages), vec![(1, vec![(1, false, 3)]), (1, vec![(1, true, 1)])], "{pages:?}");
    assert_eq!(
      overflows,
      vec![line_overflow(
        1,
        OverflowAxis::Horizontal,
        30.0,
        Some(footnote_origin(1))
      )]
    );
  }

  /// 幅 `width`・高さ `height` の左揃え画像（`x.png`）
  fn image_block(width: f32, height: f32) -> Block {
    return Block::Image {
      origin: image_origin(),
      path: ProjectPath::new("x.png"),
      page_index: None,
      width: pt(width),
      height: pt(height),
      target_dpi: None,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    };
  }

  /// `x.png` のはみ出し記録
  fn image_overflow(page_index: usize, axis: OverflowAxis, excess: f32) -> Overflow {
    return Overflow {
      page_index,
      kind: OverflowKind::Image {
        origin: image_origin(),
        path: ProjectPath::new("x.png"),
        axis,
        excess: pt(excess),
      },
    };
  }

  /// 本体が幅 `width`・高さ `height`・深さ `depth` の中央揃えディスプレイ数式（番号なし）
  fn math_block(width: f32, height: f32, depth: f32) -> Block {
    return Block::Math {
      origin: math_origin(),
      body: HBox {
        content: HBoxContent::Atom(Vec::new()),
        width: pt(width),
        height: pt(height),
        depth: pt(depth),
      },
      numbers: Vec::new(),
      numbers_on_right: true,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Center,
    };
  }

  /// 抜粋が空（テキストを持たない本体）のディスプレイ数式のはみ出し記録
  fn math_overflow(page_index: usize, axis: OverflowAxis, excess: f32) -> Overflow {
    return Overflow {
      page_index,
      kind: OverflowKind::Math {
        origin: math_origin(),
        excerpt: String::new(),
        axis,
        excess: pt(excess),
      },
    };
  }

  #[test]
  fn image_taller_than_region_is_recorded_once() {
    // 先頭 y=10 に置かれ下端 70 が page_limit 50 を超える
    let (pages, overflows) = break_pages_in_range(vec![image_block(20.0, 60.0)], &test_geometry());

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(overflows, vec![image_overflow(0, OverflowAxis::Vertical, 20.0)]);
  }

  #[test]
  fn image_overflowing_both_axes_is_recorded_horizontal_then_vertical() {
    let (_, overflows) = break_pages_in_range(vec![image_block(130.0, 60.0)], &test_geometry());

    assert_eq!(
      overflows,
      vec![
        image_overflow(0, OverflowAxis::Horizontal, 30.0),
        image_overflow(0, OverflowAxis::Vertical, 20.0)
      ]
    );
  }

  #[test]
  fn image_wider_than_its_column_is_recorded_in_two_columns() {
    // 幅 50 は 2 段の段幅 45 を超えるが、単段（段幅 100）なら収まる
    let (_, overflows) = break_pages_in_range(vec![image_block(50.0, 20.0)], &two_column_geometry());

    assert_eq!(overflows, vec![image_overflow(0, OverflowAxis::Horizontal, 5.0)]);
  }

  #[test]
  fn math_block_wider_than_column_is_recorded() {
    let (_, overflows) = break_pages_in_range(vec![math_block(130.0, 8.0, 2.0)], &test_geometry());

    assert_eq!(overflows, vec![math_overflow(0, OverflowAxis::Horizontal, 30.0)]);
  }

  #[test]
  fn math_block_taller_than_region_is_recorded() {
    // 先頭 top=10 で下端 70。先頭からでも収まらないので送らずその場に置く
    let (_, overflows) = break_pages_in_range(vec![math_block(20.0, 50.0, 10.0)], &test_geometry());

    assert_eq!(overflows, vec![math_overflow(0, OverflowAxis::Vertical, 20.0)]);
  }

  #[test]
  fn fitting_blocks_record_nothing() {
    // 画像は次ページへ送られて収まり、数式は下端がちょうど page_limit に乗る
    let blocks = vec![
      paragraph_of_lines(3),
      image_block(20.0, 30.0),
      math_block(20.0, 8.0, 2.0),
    ];

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(overflows.is_empty(), "{overflows:?}");
  }

  /// 画像・表・数式のブロック `block` の字下げを `indent` / `right_indent` に書き換える
  fn indented(mut block: Block, indent: f32, right_indent: f32) -> Block {
    match &mut block {
      Block::Image {
        indent: left,
        right_indent: right,
        ..
      }
      | Block::Table {
        indent: left,
        right_indent: right,
        ..
      }
      | Block::Math {
        indent: left,
        right_indent: right,
        ..
      } => (*left, *right) = (pt(indent), pt(right_indent)),
      _ => unreachable!("このヘルパは画像・表・数式のブロックだけを受け取る"),
    }
    return block;
  }

  /// 画像・表・数式のブロック `block` の揃えを `align` に書き換える
  fn aligned(mut block: Block, align: Align) -> Block {
    match &mut block {
      Block::Image { align: slot, .. } | Block::Table { align: slot, .. } | Block::Math { align: slot, .. } => {
        *slot = align;
      },
      _ => unreachable!("このヘルパは画像・表・数式のブロックだけを受け取る"),
    }
    return block;
  }

  /// ページの最初の画像の x
  fn first_image_x(page: &Page) -> Length {
    return page
      .blocks
      .iter()
      .find_map(|block| match block {
        PlacedBlock::Image { x, .. } => return Some(*x),
        _ => return None,
      })
      .expect("画像があるはず");
  }

  /// ページの最初の表の先頭行の最初のセルの箱の x
  fn first_table_cell_x(page: &Page) -> Length {
    return page
      .blocks
      .iter()
      .find_map(|block| match block {
        PlacedBlock::Table { rows, .. } => return Some(rows[0].boxes[0].dx),
        _ => return None,
      })
      .expect("表があるはず");
  }

  /// ページの最初のディスプレイ数式の本体の x と、番号の x の列
  fn first_math_xs(page: &Page) -> (Length, Vec<Length>) {
    return page
      .blocks
      .iter()
      .find_map(|block| match block {
        PlacedBlock::MathBlock { x, numbers, .. } => {
          return Some((*x, numbers.iter().map(|number| return number.x).collect()));
        },
        _ => return None,
      })
      .expect("ディスプレイ数式があるはず");
  }

  /// 幅 `width` の番号 1 つを持つ数式（本体は `math_block(20, 8, 2)`）
  fn numbered_math_block(numbers_on_right: bool, width: f32) -> Block {
    let Block::Math {
      origin,
      body,
      indent,
      right_indent,
      align,
      ..
    } = math_block(20.0, 8.0, 2.0)
    else {
      unreachable!("math_block は Block::Math を返す");
    };
    return Block::Math {
      origin,
      body,
      numbers: vec![MathRowNumber {
        content: HBox {
          content: HBoxContent::Atom(Vec::new()),
          width: pt(width),
          height: pt(8.0),
          depth: pt(2.0),
        },
        dy: Length::ZERO,
      }],
      numbers_on_right,
      indent,
      right_indent,
      align,
    };
  }

  #[test]
  fn indented_blocks_are_aligned_within_the_usable_width() {
    // 段幅 100・字下げ 30 / 右 10 で利用幅 60。画像と数式は幅 20、表は幅 24 でセルの箱は表左端 + 2
    for (align, image_x, cell_x, math_x) in [
      (Align::Left, 30.0, 32.0, 30.0),
      (Align::Center, 50.0, 50.0, 50.0),
      (Align::Right, 70.0, 68.0, 70.0),
    ] {
      let image = indented(aligned(image_block(20.0, 10.0), align), 30.0, 10.0);
      let table = indented(aligned(table_block(vec![table_row("R0")]), align), 30.0, 10.0);
      let math = indented(aligned(math_block(20.0, 8.0, 2.0), align), 30.0, 10.0);

      let (image_pages, _) = break_pages_in_range(vec![image], &test_geometry());
      let (table_pages, _) = break_pages_in_range(vec![table], &test_geometry());
      let (math_pages, _) = break_pages_in_range(vec![math], &test_geometry());

      assert!(close(first_image_x(&image_pages[0]), image_x), "{align:?} 画像");
      assert!(close(first_table_cell_x(&table_pages[0]), cell_x), "{align:?} 表");
      assert!(close(first_math_xs(&math_pages[0]).0, math_x), "{align:?} 数式");
    }
  }

  #[test]
  fn math_numbers_sit_at_the_edges_of_the_usable_width() {
    // 利用幅 60（30..90）。幅 6 の番号は右なら 84、左なら 30
    for (numbers_on_right, number_x) in [(true, 84.0), (false, 30.0)] {
      let block = indented(numbered_math_block(numbers_on_right, 6.0), 30.0, 10.0);

      let (pages, _) = break_pages_in_range(vec![block], &test_geometry());

      let (_, numbers) = first_math_xs(&pages[0]);
      assert_eq!(numbers.len(), 1);
      assert!(close(numbers[0], number_x), "右={numbers_on_right}: x={}", numbers[0].to_pt());
    }
  }

  #[test]
  fn indented_blocks_overflow_against_the_usable_width() {
    // 利用幅 60 ちょうどは記録なし。65 は段幅 100 に収まるが利用幅を 5 超える
    let fitting = vec![
      indented(image_block(60.0, 5.0), 30.0, 10.0),
      indented(
        Block::Table {
          table: TableBox {
            width: pt(60.0),
            ..table_box(Vec::new(), vec![table_row("R0")])
          },
          indent: Length::ZERO,
          right_indent: Length::ZERO,
          align: Align::Left,
        },
        30.0,
        10.0,
      ),
      indented(math_block(60.0, 4.0, 1.0), 30.0, 10.0),
    ];
    let (_, fitting_overflows) = break_pages_in_range(fitting, &test_geometry());
    let wide_image = indented(aligned(image_block(65.0, 5.0), Align::Center), 30.0, 10.0);
    let wide_table = indented(
      Block::Table {
        table: TableBox {
          width: pt(65.0),
          ..table_box(Vec::new(), vec![table_row("R0")])
        },
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
      30.0,
      10.0,
    );
    let wide_math = indented(math_block(65.0, 4.0, 1.0), 30.0, 10.0);

    let (image_pages, image_overflows) = break_pages_in_range(vec![wide_image], &test_geometry());
    let (_, table_overflows) = break_pages_in_range(vec![wide_table], &test_geometry());
    let (_, math_overflows) = break_pages_in_range(vec![wide_math], &test_geometry());

    assert!(fitting_overflows.is_empty(), "{fitting_overflows:?}");
    assert_eq!(image_overflows, vec![image_overflow(0, OverflowAxis::Horizontal, 5.0)]);
    // 中央揃えでも利用幅より広ければずらしは 0 で、左端は字下げ
    assert!(close(first_image_x(&image_pages[0]), 30.0));
    assert_eq!(
      table_overflows,
      vec![Overflow {
        page_index: 0,
        kind: OverflowKind::Table {
          origin: table_origin(),
          excess: pt(5.0),
        },
      }]
    );
    assert_eq!(math_overflows, vec![math_overflow(0, OverflowAxis::Horizontal, 5.0)]);
  }

  #[test]
  fn blocks_in_exhausted_indents_overflow_by_their_whole_width() {
    // 字下げ 60 / 右 60 は段幅 100 を使い切り、利用幅は 0
    let block = indented(image_block(20.0, 10.0), 60.0, 60.0);

    let (pages, overflows) = break_pages_in_range(vec![block], &test_geometry());

    assert!(close(first_image_x(&pages[0]), 60.0));
    assert_eq!(overflows, vec![image_overflow(0, OverflowAxis::Horizontal, 20.0)]);
  }

  #[test]
  fn indented_table_keeps_its_indent_on_every_fragment() {
    // 版面の高さ 40 に 4 行入るので 5 行表は 2 ページにまたがる
    let rows = (0..5).map(|i| return table_row(&format!("R{i}"))).collect();
    let block = indented(table_block(rows), 30.0, 10.0);

    let (pages, _) = break_pages_in_range(vec![block], &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    for page in &pages {
      assert!(close(first_table_cell_x(page), 32.0), "x={}", first_table_cell_x(page).to_pt());
    }
  }

  #[test]
  fn indented_table_footnote_line_is_measured_against_the_column_width() {
    // 脚注本体の行の幅 80 は利用幅 60 を超えるが段幅 100 に収まる（脚注は字下げされない）
    let footnote = footnote_item(1, vec![box_line(80.0, 8.0, 2.0)], pt(12.0));
    let block = indented(table_block(vec![with_footnote(table_row("A"), footnote)]), 30.0, 10.0);

    let (pages, overflows) = break_pages_in_range(vec![block], &test_geometry());

    assert!(overflows.is_empty(), "{overflows:?}");
    assert_eq!(footnote_baselines(&pages[0], 1).len(), 1, "脚注は 1 行");
  }

  #[test]
  fn line_in_the_right_column_is_measured_against_its_column() {
    // 左段を 4 行で埋め、箱 1 つの段落を右段（段オフセット 55・段幅 45）へ送る
    for (width, expected) in [
      (44.0, vec![]),
      (
        50.0,
        vec![line_overflow(
          0,
          OverflowAxis::Horizontal,
          5.0,
          Some(paragraph_origin()),
        )],
      ),
    ] {
      let blocks = vec![paragraph_of_lines(4), one_box_paragraph(width, 8.0, 2.0)];

      let (pages, overflows) = break_pages_in_range(blocks, &two_column_geometry());

      assert_eq!(pages.len(), 1, "{pages:?}");
      assert_eq!(overflows, expected, "width={width}");
    }
  }

  /// 表の行断片に脚注（[`footnote_item`] / [`footnote_of_lines`] が作る脚注）を足すヘルパ
  fn with_footnote(mut row: TableRowFragment, footnote: FootnoteBody) -> TableRowFragment {
    row.footnotes.push(footnote);
    return row;
  }

  /// ページの脚注断片の `(出現 index, 繰越か)` 列
  fn table_footnote_indices(page: &Page) -> Vec<(u32, bool)> {
    return page.footnotes.iter().map(|footnote| return (footnote.index, footnote.continued)).collect();
  }

  /// ページに置かれた表の行数（表ブロックをまたいだ合計）
  fn table_rows_of(page: &Page) -> usize {
    return page
      .blocks
      .iter()
      .map(|block| match block {
        PlacedBlock::Table { rows, .. } => return rows.len(),
        _ => return 0,
      })
      .sum();
  }

  /// 本文行の表（ヘッダなし・分割可能）1 個のブロック
  fn table_block(rows: Vec<TableRowFragment>) -> Block {
    return Block::Table {
      table: table_box(Vec::new(), rows),
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    };
  }

  /// 本文行の表（ヘッダなし・分割禁止）1 個のブロック
  fn unbreakable_table_block(rows: Vec<TableRowFragment>) -> Block {
    return Block::Table {
      table: TableBox {
        breakable: false,
        ..table_box(Vec::new(), rows)
      },
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    };
  }

  /// 本文行の表（ヘッダ付き・分割可能）1 個のブロック
  fn headed_table_block(head: Vec<TableRowFragment>, rows: Vec<TableRowFragment>) -> Block {
    return Block::Table {
      table: table_box(head, rows),
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    };
  }

  /// 本体 1 行（高さ 10。`test_geometry` の予約は 4 + 10 = 14）の脚注マーカー
  fn one_line_footnote(number: u32) -> FootnoteBody { return footnote_item(number, vec![body_line()], pt(12.0)); }

  #[test]
  fn table_row_footnote_lands_below_the_table_in_the_row_page() {
    let geom = test_geometry();
    let blocks = vec![table_block(vec![with_footnote(
      table_row("A"),
      one_line_footnote(1),
    )])];

    let (pages, overflows) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(table_footnote_indices(&pages[0]), vec![(0, false)]);
    assert!(footnote_baselines(&pages[0], 1)[0] > pt(20.0), "脚注は表の行（10..20）より下");
    assert!(overflows.is_empty(), "{overflows:?}");
  }

  #[test]
  fn table_row_with_footnote_moves_to_next_page_without_leaving_reservation() {
    // 3 行で y = 40。4 行目は単独なら 40..50 に収まるが、脚注の予約 14 を足すと収まらない
    let geom = test_geometry();
    let mut rows: Vec<TableRowFragment> = (0..3).map(|i| return table_row(&format!("R{i}"))).collect();
    rows.push(with_footnote(table_row("R3"), one_line_footnote(1)));

    let (pages, _) = break_pages_in_range(vec![table_block(rows)], &geom);

    assert!(pages[0].footnotes.is_empty(), "元のページに脚注エリアを残さない");
    assert_eq!(table_rows_of(&pages[0]), 3);
    assert_eq!(table_rows_of(&pages[1]), 1);
    assert_eq!(table_footnote_indices(&pages[1]), vec![(0, false)]);
  }

  #[test]
  fn footnotes_in_one_table_row_stack_in_source_order() {
    let geom = test_geometry();
    let row = with_footnote(with_footnote(table_row("A"), one_line_footnote(1)), one_line_footnote(2));

    let (pages, _) = break_pages_in_range(vec![table_block(vec![row])], &geom);

    assert_eq!(table_footnote_indices(&pages[0]), vec![(0, false), (1, false)]);
    assert!(footnote_baselines(&pages[0], 2)[0] > footnote_baselines(&pages[0], 1)[0], "出現順に積む");
  }

  #[test]
  fn long_table_row_footnote_carries_to_next_page() {
    let geom = test_geometry();
    let row = with_footnote(table_row("A"), footnote_of_lines(1, 4));

    let (pages, _) = break_pages_in_range(vec![table_block(vec![row])], &geom);

    assert_eq!(table_footnote_indices(&pages[0]), vec![(0, false)]);
    assert_eq!(table_footnote_indices(&pages[1]), vec![(0, true)]);
    assert_no_body_footnote_overlap(&pages);
  }

  #[test]
  fn head_footnote_is_placed_once_on_the_first_head_page() {
    // ヘッダ 1 行（脚注付き）+ 本文 6 行で 2 ページにまたがる
    let geom = test_geometry();
    let head = vec![with_footnote(table_row("H"), one_line_footnote(1))];
    let rows = (0..6).map(|i| return table_row(&format!("R{i}"))).collect();
    let blocks = vec![Block::Table {
      table: table_box(head, rows),
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    }];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert!(pages.len() >= 2, "表が改ページするはず（空振り検知）: {pages:?}");
    let placed: Vec<usize> = pages
      .iter()
      .enumerate()
      .filter(|(_, page)| return !page.footnotes.is_empty())
      .map(|(index, _)| return index)
      .collect();
    assert_eq!(placed, vec![0], "本体は初出ヘッダのページにだけ出る");
  }

  #[test]
  fn head_footnote_moves_with_the_head_to_next_page() {
    // 3 行の表で y = 40。次の表のヘッダ行は単独なら 40..50 に収まるが、脚注の予約 14 を足すと収まらない
    let geom = test_geometry();
    let filler = (0..3).map(|i| return table_row(&format!("F{i}"))).collect();
    let head = vec![with_footnote(table_row("H"), one_line_footnote(1))];
    let blocks = vec![
      table_block(filler),
      Block::Table {
        table: table_box(head, vec![table_row("R0")]),
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert!(pages[0].footnotes.is_empty(), "{:?}", pages[0].footnotes);
    assert_eq!(table_rows_of(&pages[0]), 3);
    assert_eq!(table_footnote_indices(&pages[1]), vec![(0, false)]);
  }

  #[test]
  fn table_row_footnote_overflow_is_reported_like_a_body_line() {
    // 空のページでも行 10 + 予約（4 + 本体 52）が page_limit 50 を超える
    let geom = test_geometry();
    let row = with_footnote(table_row("A"), footnote_item(1, vec![tall_line(50.0)], pt(12.0)));

    let (pages, overflows) = break_pages_in_range(vec![table_block(vec![row])], &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(table_footnote_indices(&pages[0]), vec![(0, false)], "はみ出したまま置く");
    let expected = OverflowKind::FootnoteLine {
      footnotes: vec![(1, footnote_origin(1))],
    };
    assert!(overflows.iter().any(|overflow| return overflow.kind == expected), "{overflows:?}");
  }

  #[test]
  fn row_fitting_an_empty_region_moves_even_if_its_footnote_never_fits() {
    // 3 行で y = 40。4 行目（行帯 15）は 40..55 で下限 50 を超えるが、空の版面（10..50）なら単独で入る。
    // 脚注（本体 50）は空のページでも入らないが、行を残すより送るほうがはみ出しが小さい
    let geom = test_geometry();
    let mut rows: Vec<TableRowFragment> = (0..3).map(|i| return table_row(&format!("R{i}"))).collect();
    rows.push(with_footnote(
      table_fragment(table_text_box("R3"), 15.0, 10.0),
      footnote_item(1, vec![tall_line(50.0)], pt(12.0)),
    ));

    let (pages, overflows) = break_pages_in_range(vec![table_block(rows)], &geom);

    assert_eq!(table_rows_of(&pages[0]), 3);
    assert_eq!(table_rows_of(&pages[1]), 1);
    assert_eq!(
      overflows,
      vec![Overflow {
        page_index: 1,
        kind: OverflowKind::FootnoteLine {
          footnotes: vec![(1, footnote_origin(1))],
        },
      }]
    );
  }

  #[test]
  fn heading_moves_with_table_whose_first_row_footnote_does_not_fit() {
    // 1 行目（baseline 10）の後、見出し役の 1 行段落（baseline 22）→ 分割禁止 → 表。
    // 表の先頭行は y = 34 から 44 で単独なら収まるが、予約 14 を足すと収まらない
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(Vec::new()),
      single_line_paragraph(Vec::new()),
      Block::KeepWithNext,
      table_block(vec![with_footnote(table_row("A"), one_line_footnote(1))]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(page_baselines(&pages[0]).len(), 1, "見出し役の行は表と一緒に次ページへ");
    assert_eq!(page_baselines(&pages[1]).len(), 1);
    assert_eq!(table_rows_of(&pages[1]), 1);
    assert_eq!(table_footnote_indices(&pages[1]), vec![(0, false)]);
  }

  #[test]
  fn unbreakable_table_defers_whole_when_its_footnotes_do_not_fit() {
    // 1 行段落の後 y = 22。分割禁止の 2 行表（高さ 20）は単独なら 42 で収まるが、予約 14 を足すと収まらない
    let geom = test_geometry();
    let rows = vec![
      table_row("R0"),
      with_footnote(table_row("R1"), one_line_footnote(1)),
    ];
    let table = TableBox {
      breakable: false,
      ..table_box(Vec::new(), rows)
    };
    let blocks = vec![
      single_line_paragraph(Vec::new()),
      Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(table_rows_of(&pages[0]), 0, "表は途中で割れずに丸ごと送られる");
    assert_eq!(table_rows_of(&pages[1]), 2);
    assert_eq!(table_footnote_indices(&pages[1]), vec![(0, false)]);
  }

  #[test]
  fn table_row_after_carry_does_not_overlap_carried_footnote() {
    // 1 行段落の 4 行脚注がページ 0 で分割され、残りがページ 1 の脚注エリア先頭を占める。
    // 続く表の脚注付きの行は、繰越と自分の脚注が同じリージョンに入らなければさらに送られる
    let geom = test_geometry();
    let rows = (0..4u32)
      .map(|i| return with_footnote(table_row(&format!("R{i}")), footnote_of_lines(i + 2, 1)))
      .collect();
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 4)]),
      table_block(rows),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert!(
      pages.iter().any(|page| return page.footnotes.iter().any(|footnote| return footnote.continued)),
      "繰越が起きるはず（空振り検知）: {:?}",
      footnote_layout(&pages)
    );
    assert_eq!(pages.iter().map(table_rows_of).sum::<usize>(), 4);
    assert_no_body_footnote_overlap(&pages);
  }

  #[test]
  fn table_row_footnote_lands_in_the_column_of_its_row() {
    // 2 段（段幅 45・右段オフセット 55）。左段に 3 行 → 4 行目（脚注付き）は右段へ
    let geom = two_column_geometry();
    let mut rows: Vec<TableRowFragment> = (0..3).map(|i| return table_row(&format!("R{i}"))).collect();
    rows.push(with_footnote(table_row("R3"), one_line_footnote(1)));

    let (pages, _) = break_pages_in_range(vec![table_block(rows)], &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    let footnote = footnote_numbered(&pages[0], 1).expect("右段の脚注エリアに置かれるはず");
    let xs: Vec<Length> = footnote
      .blocks
      .iter()
      .filter_map(|block| match block {
        PlacedBlock::Line { line, .. } => return line.boxes.first().map(|placed| return placed.dx),
        _ => return None,
      })
      .collect();
    assert_eq!(xs, vec![pt(55.0)], "本体の行は右段の左端から");
  }

  #[test]
  fn table_footnote_coexists_with_flush_bottom() {
    let geom = flush_geometry();
    let rows = (0..6u32)
      .map(|i| return with_footnote(table_row(&format!("R{i}")), footnote_of_lines(i + 1, 1)))
      .collect();
    let blocks = vec![
      paragraph_of_lines(1),
      Block::Glue {
        natural: Length::ZERO,
        stretch: pt(10.0),
      },
      table_block(rows),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert!(pages.len() >= 2, "満杯で閉じるリージョンがあるはず（空振り検知）: {pages:?}");
    assert_eq!(pages.iter().map(|page| return page.footnotes.len()).sum::<usize>(), 6);
    assert_no_body_footnote_overlap(&pages);
  }

  #[test]
  fn repeated_head_is_not_stacked_onto_a_region_filled_by_carry() {
    // R0 の 8 行脚注がページ 0 で分割され、残りが後続ページの脚注エリアを埋める。再掲ヘッダは R1 と一緒に
    // 入るリージョンにだけ積み、繰越で埋まったリージョンにヘッダだけを置いて脚注と重ねない
    let geom = test_geometry();
    let head = vec![table_row("H")];
    let rows = vec![
      with_footnote(table_row("R0"), footnote_of_lines(1, 8)),
      table_row("R1"),
    ];
    let blocks = vec![Block::Table {
      table: table_box(head, rows),
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    }];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert!(
      pages.iter().any(|page| return page.footnotes.iter().any(|footnote| return footnote.continued)),
      "繰越が起きるはず（空振り検知）"
    );
    assert_no_body_footnote_overlap(&pages);
    let rows_per_page: Vec<usize> = pages.iter().map(table_rows_of).collect();
    assert!(
      rows_per_page.iter().all(|&rows| return rows != 1),
      "ヘッダだけのページを作らない: {rows_per_page:?}"
    );
  }

  #[test]
  fn unbreakable_table_moves_whole_past_a_page_with_footnote_reservation() {
    // 1 行段落の脚注で予約 14 のページに、分割禁止の 2 行表（2 行目に脚注）。ここには入らないが、予約の無い
    // 新しいページなら 10 + 20 + 14 = 44 ≤ 50 で丸ごと入る
    let geom = test_geometry();
    let rows = vec![
      table_row("R0"),
      with_footnote(table_row("R1"), one_line_footnote(2)),
    ];
    let table = TableBox {
      breakable: false,
      ..table_box(Vec::new(), rows)
    };
    let blocks = vec![
      single_line_paragraph(vec![one_line_footnote(1)]),
      Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      },
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(table_rows_of(&pages[0]), 0, "表は途中で割れずに丸ごと送られる");
    assert_eq!(table_rows_of(&pages[1]), 2);
  }

  /// 表の記録だけを取り出すヘルパ（表の行と表自体の記録）
  fn table_overflows(overflows: &[Overflow]) -> Vec<&Overflow> {
    return overflows
      .iter()
      .filter(|overflow| {
        return matches!(overflow.kind, OverflowKind::Table { .. } | OverflowKind::TableRow { .. });
      })
      .collect();
  }

  #[test]
  fn wide_table_is_reported_once_on_the_page_of_its_first_row() {
    // 版面の高さ 40 に 4 行入るので 5 行表は 2 ページにまたがる。表幅 130 は段幅 100 を 30 超える
    let table = TableBox {
      width: pt(130.0),
      ..table_box(Vec::new(), (0..5).map(|i| return table_row(&format!("R{i}"))).collect())
    };
    let blocks = vec![Block::Table {
      table,
      indent: Length::ZERO,
      right_indent: Length::ZERO,
      align: Align::Left,
    }];

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(
      overflows,
      vec![Overflow {
        page_index: 0,
        kind: OverflowKind::Table {
          origin: table_origin(),
          excess: pt(30.0),
        },
      }]
    );
  }

  #[test]
  fn row_overrun_is_reported_on_the_page_where_the_row_lands() {
    let mut rows: Vec<TableRowFragment> = (0..5).map(|i| return table_row(&format!("R{i}"))).collect();
    rows[4].overrun = pt(5.0);

    let (pages, overflows) = break_pages_in_range(vec![table_block(rows)], &test_geometry());

    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(
      overflows,
      vec![Overflow {
        page_index: 1,
        kind: OverflowKind::TableRow {
          origin: table_row_origin(),
          axis: OverflowAxis::Horizontal,
          excess: pt(5.0),
        },
      }]
    );
  }

  #[test]
  fn row_taller_than_an_empty_region_is_reported_vertically() {
    // 行帯 60 は版面（10..50）の高さ 40 に入らない。下端 70 が下限 50 を 20 超える
    let tall = table_fragment(table_text_box("T"), 60.0, 10.0);

    let (_, overflows) = break_pages_in_range(vec![table_block(vec![tall])], &test_geometry());

    assert_eq!(
      overflows,
      vec![Overflow {
        page_index: 0,
        kind: OverflowKind::TableRow {
          origin: table_row_origin(),
          axis: OverflowAxis::Vertical,
          excess: pt(20.0),
        },
      }]
    );
  }

  #[test]
  fn row_taller_than_an_empty_region_stays_on_the_page_of_its_head() {
    // 行帯 60 は再掲ヘッダの下（20..）どころか空の版面（10..50）にも入らないので、送らずヘッダ（10..20）の
    // 直下に置く。下端 80 が下限 50 を 30 超える
    let tall = table_fragment(table_text_box("T"), 60.0, 10.0);
    let table = table_box(vec![table_row("HEAD")], vec![tall]);

    let (pages, overflows) = break_pages_in_range(
      vec![Block::Table {
        table,
        indent: Length::ZERO,
        right_indent: Length::ZERO,
        align: Align::Left,
      }],
      &test_geometry(),
    );

    assert_eq!(pages.len(), 1, "ヘッダだけのページを作らない: {pages:?}");
    assert_eq!(table_rows_of(&pages[0]), 2);
    assert_eq!(
      overflows,
      vec![Overflow {
        page_index: 0,
        kind: OverflowKind::TableRow {
          origin: table_row_origin(),
          axis: OverflowAxis::Vertical,
          excess: pt(30.0),
        },
      }]
    );
  }

  #[test]
  fn heading_stays_with_table_whose_first_row_is_taller_than_an_empty_region() {
    // 見出し役の行（baseline 22）の後 y = 34。先頭行（行帯 60）は空の版面にも入らないので実配置は送らず、
    // keep-with-next の計画も見出しを送らない
    let geom = test_geometry();
    let blocks = vec![
      single_line_paragraph(Vec::new()),
      single_line_paragraph(Vec::new()),
      Block::KeepWithNext,
      table_block(vec![table_fragment(table_text_box("T"), 60.0, 10.0)]),
    ];

    let (pages, _) = break_pages_in_range(blocks, &geom);

    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(page_baselines(&pages[0]).len(), 2);
    assert_eq!(table_rows_of(&pages[0]), 1);
  }

  #[test]
  fn fitting_table_reports_nothing() {
    let rows = (0..5).map(|i| return table_row(&format!("R{i}"))).collect();

    let (_, overflows) = break_pages_in_range(vec![table_block(rows)], &test_geometry());

    assert!(table_overflows(&overflows).is_empty(), "{overflows:?}");
  }

  /// 副図の並びが帰属する `figure` 環境の ID
  fn grid_origin() -> NodeId { return NodeId::for_test(SourceId::new(0), 4); }

  /// 局所座標 (x, y) に幅 `width`・高さ `height` で置く `x.png` の画像
  fn grid_image(x: f32, y: f32, width: f32, height: f32) -> SubfigureImage {
    return SubfigureImage {
      origin: image_origin(),
      path: ProjectPath::new("x.png"),
      page_index: None,
      target_dpi: None,
      x: pt(x),
      y: pt(y),
      width: pt(width),
      height: pt(height),
    };
  }

  /// 枠の左端 `frame_x`・局所ベースライン `baseline` に置く副キャプションの行
  fn grid_line(line: Line, frame_x: f32, baseline: f32) -> SubfigureLine {
    return SubfigureLine {
      origin: paragraph_origin(),
      line,
      frame_x: pt(frame_x),
      baseline: pt(baseline),
    };
  }

  /// 高さ `height`・枠の幅 `frame_width`、左字下げ `indent` の副図の並び
  fn subfigures_block(
    images: Vec<SubfigureImage>,
    lines: Vec<SubfigureLine>,
    height: f32,
    frame_width: f32,
    indent: f32,
  ) -> Block {
    return Block::Subfigures {
      grid: SubfiguresBox {
        origin: grid_origin(),
        height: pt(height),
        frame_width: pt(frame_width),
        images,
        lines,
      },
      indent: pt(indent),
    };
  }

  /// ページの画像の (x, y)
  fn image_positions(page: &Page) -> Vec<(Length, Length)> {
    return page
      .blocks
      .iter()
      .filter_map(|block| match block {
        PlacedBlock::Image { x, y, .. } => return Some((*x, *y)),
        _ => return None,
      })
      .collect();
  }

  #[test]
  fn subfigures_are_placed_as_one_unit() {
    // 2 行の段落でカーソルは 34pt。高さ 30pt の並びは残り 16pt に入らない
    let blocks = vec![
      paragraph_of_lines(2),
      subfigures_block(
        vec![
          grid_image(0.0, 0.0, 40.0, 10.0),
          grid_image(50.0, 20.0, 40.0, 10.0),
        ],
        Vec::new(),
        30.0,
        45.0,
        0.0,
      ),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2);
    assert_eq!(image_positions(&pages[0]), []);
    assert_eq!(image_positions(&pages[1]), [(pt(0.0), pt(10.0)), (pt(50.0), pt(30.0))]);
  }

  #[test]
  fn subfigures_decompose_into_images_and_lines() {
    let blocks = vec![subfigures_block(
      vec![
        grid_image(0.0, 0.0, 40.0, 10.0),
        grid_image(50.0, 0.0, 40.0, 10.0),
      ],
      vec![grid_line(body_line(), 0.0, 24.0)],
      26.0,
      45.0,
      5.0,
    )];

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(image_positions(&pages[0]), [(pt(5.0), pt(10.0)), (pt(55.0), pt(10.0))]);
    let baselines = page_baselines(&pages[0]);
    assert_eq!(baselines, [pt(34.0)]);
    assert!(overflows.is_empty(), "{overflows:?}");
  }

  #[test]
  fn image_wider_than_frame_is_recorded() {
    let blocks = vec![subfigures_block(
      vec![grid_image(0.0, 0.0, 50.0, 10.0)],
      Vec::new(),
      10.0,
      40.0,
      0.0,
    )];

    let (_, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(overflows, [image_overflow(0, OverflowAxis::Horizontal, 10.0)]);
  }

  #[test]
  fn subcaption_line_wider_than_frame_is_recorded() {
    // 枠 45pt の副キャプションに幅 60pt の分割できない行。段の幅 100pt には収まるが、枠からは 15pt はみ出して隣の副図に重なる
    let blocks = vec![subfigures_block(
      vec![grid_image(0.0, 0.0, 40.0, 10.0)],
      vec![grid_line(box_line(60.0, 8.0, 2.0), 0.0, 24.0)],
      26.0,
      45.0,
      0.0,
    )];

    let (_, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(
      overflows,
      [Overflow {
        page_index: 0,
        kind: OverflowKind::Line {
          origin: Some(paragraph_origin()),
          excerpt: String::new(),
          axis: OverflowAxis::Horizontal,
          excess: pt(15.0),
        },
      }]
    );
  }

  #[test]
  fn subcaption_lines_start_at_their_frame() {
    let blocks = vec![subfigures_block(
      vec![grid_image(0.0, 0.0, 40.0, 10.0)],
      vec![grid_line(body_line(), 50.0, 24.0)],
      26.0,
      45.0,
      5.0,
    )];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    let line_x = pages[0].blocks.iter().find_map(|block| match block {
      PlacedBlock::Line { line, .. } => return line.boxes.first().map(|placed| return placed.dx),
      _ => return None,
    });
    assert_eq!(line_x, Some(pt(55.0)));
  }

  #[test]
  fn heading_moves_with_subfigures_that_do_not_fit() {
    // 1 行目（baseline 10）の後、見出し役の 1 行段落（baseline 22）→ 分割禁止 → 高さ 20pt の並び。並びは 34pt から 54pt で
    // 下限 50pt を超えるので次ページへ送られ、見出し役の行も一緒に送られる
    let blocks = vec![
      single_line_paragraph(Vec::new()),
      single_line_paragraph(Vec::new()),
      Block::KeepWithNext,
      subfigures_block(vec![grid_image(0.0, 0.0, 40.0, 20.0)], Vec::new(), 20.0, 45.0, 0.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(page_baselines(&pages[0]).len(), 1, "見出し役の行は並びと一緒に次ページへ");
    assert_eq!(page_baselines(&pages[1]), [pt(10.0)]);
    assert_eq!(image_positions(&pages[1]), [(pt(0.0), pt(22.0))]);
  }

  #[test]
  fn subcaption_index_terms_belong_to_the_grid_page() {
    let indexed = Line {
      index_marks: vec![index_term("副図", None)],
      ..body_line()
    };
    let blocks = vec![
      paragraph_of_lines(2),
      subfigures_block(vec![grid_image(0.0, 0.0, 40.0, 20.0)], vec![grid_line(indexed, 0.0, 28.0)], 30.0, 45.0, 0.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].index_entries, []);
    assert_eq!(pages[1].index_entries, [index_term("副図", None)]);
  }

  #[test]
  fn subfigures_taller_than_page_stay_and_overflow() {
    // 空のリージョンでも入らない並びは、分割しない表と同じく送らずその場に置く
    let blocks = vec![
      paragraph_of_lines(1),
      subfigures_block(vec![grid_image(0.0, 0.0, 40.0, 60.0)], Vec::new(), 60.0, 45.0, 0.0),
    ];

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 1);
    // 1 行の段落の後のカーソル 22pt から高さ 60pt で下端 82pt、下限 50pt を 32pt 超える
    assert_eq!(overflows, [image_overflow(0, OverflowAxis::Vertical, 32.0)]);
  }

  #[test]
  fn subfigures_in_second_column_start_at_column_offset() {
    let blocks = vec![
      paragraph_of_lines(3),
      subfigures_block(vec![grid_image(2.0, 0.0, 20.0, 20.0)], Vec::new(), 20.0, 20.0, 0.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &two_column_geometry());

    assert_eq!(pages.len(), 1);
    assert_eq!(image_positions(&pages[0]), [(pt(57.0), pt(10.0))]);
  }

  #[test]
  fn subcaption_footnote_lands_on_the_grid_page() {
    // 並びだけなら 34 + 5 = 39pt で入るが、副キャプションの脚注と合わせると入らないので並びごと次ページへ送る
    let footnoted = Line {
      footnotes: vec![footnote_item(1, vec![body_line()], pt(12.0))],
      ..body_line()
    };
    let blocks = vec![
      paragraph_of_lines(2),
      subfigures_block(Vec::new(), vec![grid_line(footnoted, 0.0, 3.0)], 5.0, 45.0, 0.0),
    ];

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(pages.len(), 2);
    assert!(footnote_numbered(&pages[0], 1).is_none());
    assert!(footnote_numbered(&pages[1], 1).is_some());
    assert_eq!(page_baselines(&pages[1]), [pt(13.0)]);
  }

  #[test]
  fn subfigures_with_a_footnote_move_with_the_caption_below() {
    // 段落 1 行（カーソル 22）、並び 22〜27 と脚注の予約 14 → 下限 36。キャプション下端 37 > 36。空のページなら
    // 並び 10〜15・キャプション下端 25 が入る
    let footnoted = Line {
      footnotes: vec![one_line_footnote(1)],
      ..body_line()
    };
    let mut blocks = vec![
      paragraph_of_lines(1),
      subfigures_block(Vec::new(), vec![grid_line(footnoted, 0.0, 3.0)], 5.0, 45.0, 0.0),
    ];
    blocks.extend(kept_caption(1));

    let (pages, _) = break_pages_in_range(blocks, &test_geometry());

    assert_eq!(page_baselines(&pages[0]), pts(&[10.0]));
    assert!(footnote_numbered(&pages[0], 1).is_none());
    assert_eq!(page_baselines(&pages[1]), pts(&[13.0, 23.0]), "副キャプション 10 + 3、キャプション 15 + 8");
    assert!(footnote_numbered(&pages[1], 1).is_some());
  }

  #[test]
  fn subfigures_are_not_stacked_onto_a_region_filled_by_carry() {
    // 1 行目の 8 行脚注がページ 0 で分割され、残りが後続ページの脚注エリアを埋める。副キャプションに脚注を持つ並びは、
    // 繰越で埋まったリージョンに脚注を入れられないので、表の行と同じく入るリージョンまで送る
    let footnoted = Line {
      footnotes: vec![footnote_item(2, vec![body_line()], pt(12.0))],
      ..body_line()
    };
    let blocks = vec![
      single_line_paragraph(vec![footnote_of_lines(1, 8)]),
      subfigures_block(Vec::new(), vec![grid_line(footnoted, 0.0, 3.0)], 5.0, 45.0, 0.0),
    ];

    let (pages, overflows) = break_pages_in_range(blocks, &test_geometry());

    assert!(
      !overflows.iter().any(|overflow| matches!(overflow.kind, OverflowKind::FootnoteLine { .. })),
      "{overflows:?}"
    );
    let grid_page = pages.iter().position(|page| return page_baselines(page).contains(&pt(13.0))).expect("並びの行");
    assert!(footnote_numbered(&pages[grid_page], 2).is_some(), "{pages:?}");
  }
}
