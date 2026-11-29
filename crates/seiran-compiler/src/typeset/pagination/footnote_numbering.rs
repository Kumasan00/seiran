//! 脚注のページ単位採番（`crate::style::FootnoteNumbering::PerPage`）の不動点 solver

use tracing::debug;

use crate::{
  failures::Failures,
  typeset::{
    boxes::Page,
    error::{ComposeError, TypesetError},
    pagination::body::BodyLayout,
  },
};

/// 脚注のページ単位採番で本文パスを回す上限回数。
///
/// 通常は下見と番号反映の 2 回で収束し、残りはページ境界が動く場合の余裕とする。
const MAX_FOOTNOTE_NUMBERING_PASSES: u32 = 4;

/// 脚注のページ単位採番を不動点まで反復して本文ページを確定する。
///
/// 空の番号列（全脚注が通し番号）から始め、ページ列から再計算した番号が入力番号と一致すれば、不動点として確定する。
/// 番号を入れ替えて組み直せるのは、番号が表示値しか変えないから — どの脚注が存在するか・その文書順は番号に依存せず、
/// ページ内番号は通し番号以下なのでマーカーは縮むか同じ。
///
/// # Errors
///
/// 上限回数（`MAX_FOOTNOTE_NUMBERING_PASSES`）までに収束しない場合にエラーを返す。本文パスの失敗（寸法の溢れ）は
/// 非収束とは別にそのまま返す。
pub(super) fn solve_per_page_numbering(
  body_pass: &impl Fn(Option<&[u32]>) -> Result<BodyLayout, ComposeError>,
) -> Result<BodyLayout, ComposeError> {
  // 1 回目は空の番号列＝全脚注が通し番号へフォールバックする（＝ページ割り当てを知るための下見）。
  let mut numbers: Vec<u32> = Vec::new();
  let mut pass: u32 = 1;
  loop {
    let layout = body_pass(Some(&numbers))?;
    let next = per_page_footnote_numbers(&layout.pages);
    if next == numbers {
      debug!(pass_count = pass, "per-page footnote numbering converged");
      return Ok(layout);
    }
    if pass == MAX_FOOTNOTE_NUMBERING_PASSES {
      return Err(ComposeError::Typeset(Failures::single(TypesetError::PerPageFootnoteNotConverged {
        passes: MAX_FOOTNOTE_NUMBERING_PASSES,
      })));
    }
    numbers = next;
    pass += 1;
  }
}

/// 確定したページ列から、脚注のページ単位表示番号を割り当てる
///
/// # Panics
///
/// 文書中の脚注数、または 1 ページの脚注数が `u32` に収まらない場合にパニックします。
#[must_use]
fn per_page_footnote_numbers(pages: &[Page]) -> Vec<u32> {
  let mut numbers: Vec<u32> = Vec::new();
  for page in pages {
    // 繰越（前ページからの続き）はこのページで「始まった」脚注ではないので数えない。
    // 数えると (a) 自分自身が本体を置いた前ページの番号を上書きし、(b) このページの本当の
    // 1 個目を 2 番へずらす。
    for (position, footnote) in page.footnotes.iter().filter(|footnote| return !footnote.continued).enumerate() {
      let index = usize::try_from(footnote.index).expect("footnote occurrence index is assumed to fit in usize");
      // 目的の index まで通し値で伸ばしてから、配置が分かっている脚注だけを上書きする。
      // 伸ばした途中の穴（未配置の脚注）は通し値のまま残る。
      while numbers.len() <= index {
        let continuous = u32::try_from(numbers.len() + 1).expect("footnote count is assumed to fit in u32");
        numbers.push(continuous);
      }
      numbers[index] = u32::try_from(position + 1).expect("footnote count per page is assumed to fit in u32");
    }
  }
  return numbers;
}

#[cfg(test)]
mod tests {
  use std::cell::RefCell;

  use miette::Diagnostic;

  use super::{BodyLayout, MAX_FOOTNOTE_NUMBERING_PASSES, per_page_footnote_numbers, solve_per_page_numbering};
  use crate::{
    length::Length,
    typeset::{
      boxes::{Page, PlacedFootnote},
      error::ComposeError,
    },
  };

  /// 指定した出現 index の脚注だけを載せたページを作るテストヘルパ
  fn page_with_footnotes(indices: &[u32]) -> Page {
    return page_with_footnote_fragments(&indices.iter().map(|index| return (*index, false)).collect::<Vec<_>>());
  }

  /// 出現 index と「繰越（前ページからの続き）か」の組から 1 ページを作るテストヘルパ
  fn page_with_footnote_fragments(fragments: &[(u32, bool)]) -> Page {
    return Page {
      blocks: Vec::new(),
      header: Vec::new(),
      footer: Vec::new(),
      footnotes: fragments
        .iter()
        .map(|(index, continued)| {
          return PlacedFootnote {
            index: *index,
            continued: *continued,
            blocks: Vec::new(),
          };
        })
        .collect(),
      anchors: Vec::new(),
      opening_headings: Vec::new(),
      links: Vec::new(),
      index_entries: Vec::new(),
      background_color: None,
      content_origin_x: Length::ZERO,
    };
  }

  #[test]
  fn per_page_footnote_passes_stop_at_fixed_point() {
    // ページ割り当てが番号に依らず安定している本文パスを模す（実文書の通常ケース）。
    let calls = RefCell::new(0u32);
    let body_pass = |_numbers: Option<&[u32]>| {
      *calls.borrow_mut() += 1;
      return Ok(BodyLayout {
        pages: vec![page_with_footnotes(&[0, 1]), page_with_footnotes(&[2])],
        headings: Vec::new(),
        overflows: Vec::new(),
      });
    };

    let layout = solve_per_page_numbering(&body_pass).expect("収束するはず");

    // 1 回目でページ割り当てを知り、2 回目でページ単位番号を反映して不動点に達する。
    assert_eq!(*calls.borrow(), 2, "実質 2 回で収束するはず");
    assert_eq!(layout.pages.len(), 2);
  }

  #[test]
  fn per_page_footnote_passes_report_diagnostic_when_not_converged() {
    // 番号を与えるたびにページ割り当てが変わり続けて収束しない本文パスを模す。
    let calls = RefCell::new(0u32);
    let body_pass = |_numbers: Option<&[u32]>| {
      let call = {
        let mut c = calls.borrow_mut();
        *c += 1;
        *c
      };
      let pages = if call % 2 == 0 {
        vec![page_with_footnotes(&[0]), page_with_footnotes(&[1])]
      } else {
        vec![page_with_footnotes(&[0, 1]), page_with_footnotes(&[])]
      };
      return Ok(BodyLayout {
        pages,
        headings: Vec::new(),
        overflows: Vec::new(),
      });
    };

    let error = solve_per_page_numbering(&body_pass).expect_err("収束しない場合は診断を返すはず");

    assert_eq!(*calls.borrow(), MAX_FOOTNOTE_NUMBERING_PASSES, "上限回数で打ち切るはず");
    let ComposeError::Typeset(failures) = error else {
      panic!("非収束は Typeset の腕のはず: {error:?}");
    };
    assert_eq!(
      failures.first().code().expect("診断コードを持つはず").to_string(),
      "typeset::footnote::per_page_not_converged",
      "回避策付きの専用診断になるはず"
    );
  }

  #[test]
  fn per_page_numbers_restart_from_one_on_each_page() {
    let pages = vec![
      page_with_footnotes(&[0, 1, 2]),
      page_with_footnotes(&[]),
      page_with_footnotes(&[3, 4]),
    ];
    let numbers = per_page_footnote_numbers(&pages);
    assert_eq!(numbers, vec![1, 2, 3, 1, 2]);
  }

  #[test]
  fn per_page_numbers_ignore_carried_over_fragments() {
    let pages = vec![
      page_with_footnote_fragments(&[(0, false)]),
      page_with_footnote_fragments(&[(0, true), (1, false)]),
    ];
    let numbers = per_page_footnote_numbers(&pages);
    assert_eq!(numbers, vec![1, 1]);
  }

  #[test]
  fn per_page_numbers_fill_unplaced_footnotes_with_continuous_value() {
    let pages = vec![page_with_footnotes(&[0, 2])];
    let numbers = per_page_footnote_numbers(&pages);
    assert_eq!(numbers, vec![1, 2, 2]);
  }

  #[test]
  fn per_page_numbers_are_empty_without_footnotes() {
    let numbers = per_page_footnote_numbers(&[page_with_footnotes(&[])]);

    assert_eq!(numbers, Vec::<u32>::new());
  }
}
