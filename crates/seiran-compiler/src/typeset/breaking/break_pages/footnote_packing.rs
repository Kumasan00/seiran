//! 脚注エリアへの詰め込み計算 — 純粋関数・データのみ。

use super::PendingFootnote;
use crate::{
  length::{Length, LengthOverflow},
  typeset::{
    boxes::{FootnoteBody, Line},
    geometry::PageGeometry,
  },
};

/// `demands` を全行そのまま積んだときの脚注エリアの高さ（固定費込み）を返す
pub(super) fn footnote_area_full(
  demands: &[FootnoteDemand],
  reserved: Length,
  charges: FootnoteCharges,
) -> Result<Length, LengthOverflow> {
  let mut area = reserved;
  for demand in demands {
    area = area.try_add(charges.entry_overhead(area)?.try_add(demand.full_height())?)?;
  }
  return Ok(area);
}

/// 行 1 個の脚注を、リージョンの脚注エリアへどう収めるかの判定結果
pub(super) enum LineFootnoteFit {
  /// 全部そのまま入る。値はエリアの新しい高さ
  Full(Length),
  /// 入り切らないので、行の下端までの予算に入るだけ入れて分割する（次の行は通常の収まり判定だけで次のリージョンへ移る）。
  /// エリアの新しい高さと脚注ごとの配置行数
  Split(Length, Vec<usize>),
  /// この行はこのリージョンに置けない（脚注の先頭 1 行すら入らない、または行自体が入らない）
  Rejected,
}

/// 行をベースライン基準で置いたとき、その行の脚注をリージョンの脚注エリアへどう収めるかを決める
pub(super) fn fit_line_footnotes(
  demands: &[FootnoteDemand],
  reserved: Length,
  body_bottom: Length,
  page_limit: Length,
  charges: FootnoteCharges,
) -> Result<LineFootnoteFit, LengthOverflow> {
  let full = footnote_area_full(demands, reserved, charges)?;
  if body_bottom <= page_limit.try_sub(full)? {
    return Ok(LineFootnoteFit::Full(full));
  }
  if demands.is_empty() {
    // 脚注が無いのに収まらない = 行自体がリージョンに入らない（分割する余地は無い）
    return Ok(LineFootnoteFit::Rejected);
  }
  let budget = page_limit.try_sub(body_bottom)?.try_sub(reserved)?;
  return Ok(match pack_footnotes(demands, reserved, budget, charges, true)? {
    Some(packing) => LineFootnoteFit::Split(reserved.try_add(packing.height)?, packing.splits),
    None => LineFootnoteFit::Rejected,
  });
}

/// 脚注エリアの高さ課金パラメータ（`style.footnote` 由来）
#[derive(Debug, Clone, Copy)]
pub(super) struct FootnoteCharges {
  /// 本文と区切り罫線の間隔（`style.footnote.top_margin`）
  pub(super) top_margin: Length,
  /// 区切り罫線の太さ（0 のとき描画しない、`style.footnote.rule_thickness`）
  pub(super) rule_thickness: Length,
  /// 区切り罫線〜最初の脚注、および脚注どうしの間隔（`style.footnote.rule_gap`）
  pub(super) rule_gap: Length,
}

impl FootnoteCharges {
  /// ページジオメトリから課金パラメータを取り出す
  pub(super) fn of(geom: &PageGeometry) -> Self {
    return FootnoteCharges {
      top_margin: geom.footnote_top_margin,
      rule_thickness: geom.footnote_rule_thickness,
      rule_gap: geom.footnote_rule_gap,
    };
  }

  /// 脚注エリアを `base_reserved` まで確保済みのリージョンへ、脚注 1 個を新たに置くときの固定費
  fn entry_overhead(self, base_reserved: Length) -> Result<Length, LengthOverflow> {
    if base_reserved == Length::ZERO {
      return self.top_margin.try_add(self.rule_thickness)?.try_add(self.rule_gap);
    }
    return Ok(self.rule_gap);
  }
}

/// 脚注 1 個の分割可能な需要（純粋データ）
pub(super) struct FootnoteDemand {
  /// 先頭 `k` 行の積み上げ高さ（長さ = 行数 + 1）
  prefix: Vec<Length>,
}

impl FootnoteDemand {
  /// 行分割済みの脚注本体から需要を組み立てる
  pub(super) fn new(lines: &[Line], leading: Length) -> Result<Self, LengthOverflow> {
    let mut prefix = Vec::with_capacity(lines.len() + 1);
    prefix.push(Length::ZERO);
    let mut baseline = Length::ZERO;
    let mut prev_depth = Length::ZERO;
    for (i, line) in lines.iter().enumerate() {
      if i == 0 {
        baseline = line.height;
      } else {
        baseline = baseline.try_add(leading.max(prev_depth.try_add(line.height)?))?;
      }
      prev_depth = line.depth;
      prefix.push(baseline.try_add(prev_depth)?);
    }
    return Ok(FootnoteDemand { prefix });
  }

  /// 本体の行数
  pub(super) fn line_count(&self) -> usize { return self.prefix.len() - 1; }

  /// 全行を置くのに要する本体高さ
  fn full_height(&self) -> Length { return *self.prefix.last().expect("prefix always has prefix[0]"); }

  /// 先頭 1 行だけを置くのに要する本体高さ。行が無ければ 0
  fn first_line_height(&self) -> Length { return self.prefix.get(1).copied().unwrap_or(Length::ZERO); }

  /// 高さ `allowance` に収まる最大の行数を返す（`prefix` の単調増加性を使う）
  fn fit_lines(&self, allowance: Length) -> usize {
    let mut fit = 0;
    for (k, height) in self.prefix.iter().enumerate().skip(1) {
      if *height > allowance {
        break;
      }
      fit = k;
    }
    return fit;
  }
}

/// 脚注エリアへの詰め込み結果
pub(super) struct FootnotePacking {
  /// 脚注ごとの、このリージョンへ置く行数（入力 `demands` と同順・同長）。
  /// 行数未満なら残りは繰り越す
  pub(super) splits: Vec<usize>,
  /// この詰め込みで脚注エリアに追加される高さ（固定費込み）
  pub(super) height: Length,
  /// 先頭の脚注の 1 行がリージョン全体を超えたまま置いたか（`require_first_line = false` の
  /// 繰越詰め込みでのみ起こる病的ケース）
  pub(super) overflowed: bool,
}

/// 脚注エリアの「予算に対して何行入るか」を決める唯一の純粋関数
pub(super) fn pack_footnotes(
  demands: &[FootnoteDemand],
  base_reserved: Length,
  budget: Length,
  charges: FootnoteCharges,
  require_first_line: bool,
) -> Result<Option<FootnotePacking>, LengthOverflow> {
  let mut splits = Vec::with_capacity(demands.len());
  let mut height = Length::ZERO;
  let mut overflowed = false;
  for (j, demand) in demands.iter().enumerate() {
    let overhead = charges.entry_overhead(base_reserved.try_add(height)?)?;
    // 後続の脚注に最低 1 行ずつ残す（`require_first_line` のときのみ）。この脚注を置いた後なので
    // 後続の固定費は `rule_gap` だけになる
    let rest_min: Length = if require_first_line {
      demands[j + 1..]
        .iter()
        .try_fold(Length::ZERO, |sum, rest| return sum.try_add(charges.rule_gap.try_add(rest.first_line_height())?))?
    } else {
      Length::ZERO
    };
    let mut placed = demand.fit_lines(budget.try_sub(height)?.try_sub(overhead)?.try_sub(rest_min)?);
    if placed == 0 && demand.line_count() > 0 {
      if require_first_line {
        // この行の脚注は先頭 1 行すら置けない
        return Ok(None);
      }
      if j > 0 {
        // 繰越: 手前の脚注で予算が尽きた。以降はこのリージョンに置かない（出現順を保つ）
        splits.extend(std::iter::repeat_n(0, demands.len() - j));
        return Ok(Some(FootnotePacking {
          splits,
          height,
          overflowed,
        }));
      }
      // 繰越の先頭が 1 行も入らない病的ケース。次リージョンへ送っても改善しないので、
      // オーバーフローを許容して 1 行進める（[`super::PageComposer::seed_carry`] のループの停止条件）
      overflowed = true;
      placed = 1;
    }
    height = height.try_add(overhead.try_add(demand.prefix[placed])?)?;
    splits.push(placed);
    // 分割された脚注より後ろをこのリージョンに置くと繰越と出現順が入れ替わる。`require_first_line` の
    // ときは後続の最低 1 行を予約済みなので、そのまま詰め続けてよい
    if placed < demand.line_count() && !require_first_line {
      splits.extend(std::iter::repeat_n(0, demands.len() - j - 1));
      return Ok(Some(FootnotePacking {
        splits,
        height,
        overflowed,
      }));
    }
  }
  return Ok(Some(FootnotePacking {
    splits,
    height,
    overflowed,
  }));
}

/// 脚注を「先頭 `placed` 行」と「残り」に分ける
pub(super) fn split_pending(
  mut footnote: PendingFootnote,
  placed: usize,
) -> (Option<PendingFootnote>, Option<PendingFootnote>) {
  if placed >= footnote.body.lines.len() {
    return (Some(footnote), None);
  }
  let rest = footnote.body.lines.split_off(placed);
  let tail = PendingFootnote {
    body: FootnoteBody {
      origin: footnote.body.origin,
      number: footnote.body.number,
      index: footnote.body.index,
      lines: rest,
      leading: footnote.body.leading,
    },
    continued: true,
  };
  if placed == 0 {
    return (None, Some(tail));
  }
  return (Some(footnote), Some(tail));
}
