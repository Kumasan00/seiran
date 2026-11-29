//! 確定ページ列の組み立て — 本文・前付け・後付け・ページラベル・走り文・outline の段順序

mod back_matter;
mod body;
mod context;
mod footnote_numbering;
mod front_matter;
mod index;
mod page_values;
mod running;
mod toc;

pub(super) use context::TypesetContext;
use miette::{LabeledSpan, SourceSpan};
use tracing::debug;

use crate::{
  document::{HeadingLevel, SourceLocation, SourceMap},
  project::ProjectPath,
  semantics::SemanticDocument,
  typeset::{
    boxes::Page,
    breaking::{Overflow, OverflowKind},
    error::ComposeError,
    image::{ImageAsset, ImageResources},
    lowering::HeadingRecord,
    pagination::{body::BodyLayout, context::BodyPageFacts, page_values::PageLabels},
    warning::TypesetWarning,
  },
};

/// PDF のしおりに使う見出し。
#[derive(Debug, Clone)]
pub(super) struct OutlineEntry {
  /// 見出しレベル（ネストの深さに使う）
  pub(super) level: HeadingLevel,
  /// しおりに表示するテキスト（[`HeadingRecord::label`]）
  pub(super) text: String,
}

/// 描画パスへ渡すフォント非依存の確定レイアウトと、描画が要る画像資源。
pub(crate) struct LaidOutDocument {
  /// 前付け + 本文 + 後付けを連結した確定ページ列（走り文配置済み）
  pub(crate) pages: Vec<Page>,
  /// PDF しおり用の見出し情報（文書順）
  pub(super) outline_entries: Vec<OutlineEntry>,
  /// 文書が参照した画像ファイルのパス一覧（重複なし・昇順）
  pub(super) image_paths: Vec<ProjectPath>,
  /// 図の単位（パス, PDF のページ index）ごとの形式と生バイト列（（パス, ページ index）昇順）
  pub(super) images: Vec<(ProjectPath, Option<usize>, ImageAsset)>,
}

/// 不変な入力から描画直前の確定レイアウトを構築する。
///
/// 組版を止めないがユーザーが直せる問題（内容のはみ出し）は [`TypesetWarning`] として一緒に返す。
///
/// # Errors
///
/// 脚注採番に失敗した場合、または寸法が長さの値域を超えた場合にエラーを返す（画像の描画寸法は `build_blocks` が確定させ、
/// ラベル・`\ref`・引用の解決は上流の `semantics::analyze` が既に完了している）。
pub(super) fn paginate(
  ctx: &TypesetContext<'_>,
  document: &SemanticDocument,
  images: ImageResources,
  image_paths: Vec<ProjectPath>,
) -> Result<(LaidOutDocument, Vec<TypesetWarning>), ComposeError> {
  // phase 1: 本文を組版する
  let BodyLayout {
    pages: mut body_pages,
    headings,
    overflows: body_overflows,
  } = body::paginate(ctx, document, &images)?;

  // phase 2: 本文のページ事実を確定する
  let facts = BodyPageFacts::new(&body_pages, headings, &ctx.style.page_numbering);

  // phase 3: 前付けを組版する
  let source_map = document.hir().source_map();
  let (front_pages, front_overflows) = front_matter::paginate(ctx, &facts, &images)
    .map_err(|overflow| return ComposeError::Dimension(overflow.locate(source_map)))?;

  // phase 4: 後付けを組版する
  let (back_pages, back_overflows) = back_matter::paginate(ctx, &mut body_pages, &facts)
    .map_err(|overflow| return ComposeError::Dimension(overflow.locate(source_map)))?;

  // phase 5: 全ページラベルを確定して連結する
  let BodyPageFacts {
    page_values,
    headings,
  } = facts;
  let page_labels = page_values.with_back_matter(&back_pages).finalize(&front_pages);
  let (front_count, body_count) = (front_pages.len(), body_pages.len());
  let mut pages = concat_pages(front_pages, body_pages, back_pages);
  if page_labels.len() != pages.len() {
    unreachable!(
      "the page label list is built from the front matter, body and back matter page lists themselves, so it matches the total physical page count: labels={} pages={}",
      page_labels.len(),
      pages.len()
    )
  }
  // 前付け → 本文 → 後付けの順に並べるので、警告の表示順は物理ページの昇順で決定的になる
  let warnings = overflow_warnings(
    &page_labels,
    source_map,
    [
      (front_overflows, 0),
      (body_overflows, front_count),
      (back_overflows, front_count + body_count),
    ],
  );

  // phase 6: 走り文を配置する
  running::place_running_content(ctx, &mut pages, page_labels, &headings, front_count..front_count + body_count)
    .map_err(|overflow| return ComposeError::Dimension(overflow.locate(source_map)))?;

  // phase 7: PDF しおりを組み立てる
  let outline_entries = collect_outline_entries(&headings);

  return Ok((
    LaidOutDocument {
      pages,
      outline_entries,
      image_paths,
      images: images.into_drawables(),
    },
    warnings,
  ));
}

/// 見出し記録から PDF しおりを文書順に組み立てる。
fn collect_outline_entries(headings: &[HeadingRecord]) -> Vec<OutlineEntry> {
  return headings
    .iter()
    .map(|info| {
      return OutlineEntry {
        level: info.level,
        text: info.label(),
      };
    })
    .collect();
}

/// セクションごとのはみ出し記録を、物理ページの印字ラベルとソース位置付きの警告診断へ写す。
///
/// `sections` は（そのセクションの記録, 連結後の先頭物理ページ index）の組を文書順に並べたもの。起源の
/// `NodeId` は `source_map` で引き、ラベルは要素の開始位置に長さ 0 で置く。
fn overflow_warnings(
  page_labels: &PageLabels,
  source_map: &SourceMap,
  sections: [(Vec<Overflow>, usize); 3],
) -> Vec<TypesetWarning> {
  let mut warnings = Vec::new();
  for (overflows, offset) in sections {
    for overflow in overflows {
      let page = page_labels.page_label(offset + overflow.page_index).to_owned();
      warnings.push(match overflow.kind {
        OverflowKind::FootnoteLine { footnotes } => {
          let locations: Vec<SourceLocation> =
            footnotes.iter().map(|&(_, origin)| return source_map.location(origin)).collect();
          let Some(first) = locations.first() else {
            unreachable!(
              "footnote group overflow is only recorded on lines carrying footnotes (plan_paragraph_lines sets overflowed only when the line's footnote demand is non-empty)"
            )
          };
          let source_id = first.source_id;
          if locations.iter().any(|location| return location.source_id != source_id) {
            unreachable!("the footnotes of one line belong to the same paragraph, and a paragraph stays within one source's HIR")
          }
          TypesetWarning::FootnoteOverflow {
            page,
            numbers: footnotes.iter().map(|&(number, _)| return number).collect(),
            source_id,
            footnotes: footnotes
              .iter()
              .zip(&locations)
              .map(|(&(number, _), &location)| {
                return LabeledSpan::new_with_span(
                  Some(format!("footnote {number}")),
                  SourceSpan::from(location.span.at_start()),
                );
              })
              .collect(),
          }
        },
        OverflowKind::FootnoteSingleLine { number, origin } => {
          let location = source_map.location(origin);
          TypesetWarning::FootnoteLineOverflow {
            page,
            number,
            source_id: location.source_id,
            span: location.span.at_start().into(),
          }
        },
        OverflowKind::Line {
          origin,
          excerpt,
          axis,
          excess,
        } => {
          let location = origin.map(|origin| return source_map.location(origin));
          TypesetWarning::LineOverflow {
            page,
            excerpt,
            axis,
            excess,
            source_id: location.map(|location| return location.source_id),
            span: location.map(|location| return location.span.at_start().into()),
          }
        },
        OverflowKind::Image {
          origin,
          path,
          axis,
          excess,
        } => {
          let location = source_map.location(origin);
          TypesetWarning::ImageOverflow {
            page,
            path,
            axis,
            excess,
            source_id: location.source_id,
            span: location.span.at_start().into(),
          }
        },
        OverflowKind::Math {
          origin,
          excerpt,
          axis,
          excess,
        } => {
          let location = source_map.location(origin);
          TypesetWarning::MathOverflow {
            page,
            excerpt,
            axis,
            excess,
            source_id: location.source_id,
            span: location.span.at_start().into(),
          }
        },
        OverflowKind::Table { origin, excess } => {
          let location = source_map.location(origin);
          TypesetWarning::TableOverflow {
            page,
            excess,
            source_id: location.source_id,
            span: location.span.at_start().into(),
          }
        },
        OverflowKind::TableRow {
          origin,
          axis,
          excess,
        } => {
          let location = source_map.location(origin);
          TypesetWarning::TableRowOverflow {
            page,
            axis,
            excess,
            source_id: location.source_id,
            span: location.span.at_start().into(),
          }
        },
      });
    }
  }
  return warnings;
}

/// 前付け、本文、後付けの順にページ列を連結する。
fn concat_pages(front_pages: Vec<Page>, body_pages: Vec<Page>, back_pages: Vec<Page>) -> Vec<Page> {
  let mut pages = front_pages;
  pages.extend(body_pages);
  pages.extend(back_pages);
  debug!(page_count = pages.len(), "joined the front matter, body, and back matter pages");
  return pages;
}
