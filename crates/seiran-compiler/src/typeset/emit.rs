//! 組版の出口 — 確定ページ列と資源から [`Publication`] を構築する。
//!
//! `crate::publication` の座標は pt 単位の `f32` で、`crate::length::Length::to_pt()` は描画命令へ載せる
//! 直前の単位変換。

use std::{collections::HashMap, mem};

use crate::{
  color::Color,
  length::{Length, LengthOverflow},
  project::{FaceMap, FontData, ProjectPath, config::ProjectConfig},
  publication::{
    PaintOp, Publication, PublicationDestination, PublicationFont, PublicationImage, PublicationLink,
    PublicationLinkTarget, PublicationMetadata, PublicationOutlineEntry, PublicationPage, PublicationPoint,
    PublicationRect, PublicationResources,
  },
  typeset::{
    LaidOutDocument,
    boxes::{AnchorId, HBox, HBoxContent, LinkTarget as TypesetLinkTarget, Page, PlacedBlock, PlacedTableRow},
    font::FontSystem,
    image::ImageAsset,
  },
};

/// 組版の確定結果と読込済み資源から描画直前の [`Publication`] を構築する。
///
/// # Errors
///
/// 確定座標から描画矩形を求める差・和が長さの値域に収まらないとき [`LengthOverflow`]。
pub(super) fn emit(
  config: &ProjectConfig,
  fonts: FaceMap<PublicationFont>,
  mut laid_out: LaidOutDocument,
) -> Result<Publication, LengthOverflow> {
  let images = mem::take(&mut laid_out.images);
  let resources = build_resources(fonts, images);
  return build_publication(config, resources, laid_out);
}

/// 読み込み済みのフォント資源から、全実体ぶんの描画資源（バイト列・構築設定・計測値）を組み立てる。
///
/// 組版段は SVG の検査（[`crate::publication::SvgParser`]）にも同じ値を使う。
pub(super) fn publication_fonts(font_data: &FontData, font_resources: &FontSystem) -> FaceMap<PublicationFont> {
  return font_resources.face_configs().map(|face, face_config| {
    return PublicationFont {
      bytes: font_data.shared_bytes(face),
      face: face_config.clone(),
      metrics: font_resources.metrics(face),
    };
  });
}

/// フォントと画像資源から `Publication` の描画資源を組み立てる。
///
/// 画像は組版段が（パス, ページ index）昇順に並べた順のまま渡す — `ImageRef` は配列添字なので、順序が
/// 決定的でないと同じ入力から作った `Publication` が実行ごとに違う値になってしまう。
fn build_resources(
  fonts: FaceMap<PublicationFont>,
  images: Vec<(ProjectPath, Option<usize>, ImageAsset)>,
) -> PublicationResources {
  let images = images
    .into_iter()
    .map(|(path, page_index, asset)| {
      return PublicationImage {
        path: path.to_string(),
        format: asset.format,
        page_index,
        bytes: asset.bytes,
      };
    })
    .collect();
  return PublicationResources::new(fonts, images);
}

/// 確定ページ列としおりエントリ、描画資源から [`Publication`] を構築する。
fn build_publication(
  config: &ProjectConfig,
  resources: PublicationResources,
  laid_out: LaidOutDocument,
) -> Result<Publication, LengthOverflow> {
  let (dest_by_id, heading_dests) = build_destination_index(&laid_out.pages);
  let LaidOutDocument {
    pages,
    outline_entries,
    image_paths: _,
    images: _,
  } = laid_out;

  let mut publication_pages = Vec::with_capacity(pages.len());
  for page in pages {
    publication_pages.push(build_page(config, page, &dest_by_id, &resources)?);
  }

  let outline = if config.pdf.show_bookmarks {
    let entries: Vec<PublicationOutlineEntry> = outline_entries
      .into_iter()
      .zip(heading_dests)
      .map(|(entry, dest)| {
        return PublicationOutlineEntry {
          depth: entry.level.depth(),
          text: entry.text,
          dest,
        };
      })
      .collect();
    if entries.is_empty() {
      None
    } else {
      Some(entries)
    }
  } else {
    None
  };

  let metadata = PublicationMetadata {
    title: config.document.title.clone().unwrap_or_else(|| return config.output.name.clone()),
    author: config.document.author.clone(),
    subject: config.document.subject.clone(),
    language: config.document.language.clone(),
    keywords: config.document.keywords.clone(),
  };

  let Some(publication) = Publication::new(publication_pages, outline, metadata, resources) else {
    unreachable!(
      "internal link and bookmark destinations are built by build_destination_index from the anchors of actual pages"
    );
  };
  return Ok(publication);
}

/// 1 ページぶんの `PublicationPage` を構築する
fn build_page(
  config: &ProjectConfig,
  page: Page,
  dest_by_id: &HashMap<AnchorId, PublicationDestination>,
  resources: &PublicationResources,
) -> Result<PublicationPage, LengthOverflow> {
  let origin_x = page.content_origin_x;
  let page_box = rect(0.0, 0.0, config.pdf.width.to_pt(), config.pdf.height.to_pt());

  let mut ops = Vec::new();
  if let Some(color) = page.background_color {
    ops.push(PaintOp::FillRect {
      rect: page_box,
      color: Some(color),
    });
  }
  let origin_x_pt = origin_x.to_pt();
  for block in page
    .blocks
    .into_iter()
    .chain(page.header)
    .chain(page.footer)
    .chain(page.footnotes.into_iter().flat_map(|f| return f.blocks))
  {
    push_placed_block_ops(&mut ops, origin_x_pt, block, resources)?;
  }

  let mut links = Vec::new();
  for link in page.links {
    let target = match link.target {
      TypesetLinkTarget::External(uri) => PublicationLinkTarget::External(uri),
      TypesetLinkTarget::Internal(id) => {
        let Some(dest) = dest_by_id.get(&id) else {
          continue;
        };
        PublicationLinkTarget::Internal(*dest)
      },
    };
    links.push(PublicationLink {
      target,
      rect: rect(add_origin_x(origin_x, link.x), link.y.to_pt(), link.width.to_pt(), link.height.to_pt()),
    });
  }

  let Some(publication_page) = PublicationPage::new(page_box, ops, links) else {
    unreachable!(
      "page rectangles are positive by config.pdf.width / height (garde positive), and image draw rectangles by \\image's width / height (frontend positive-value check) or by inference from the natural size relative to a positive available width or, when indentation uses it up, the column width"
    );
  };
  return Ok(publication_page);
}

/// 検証済みの [`PublicationRect`] を作る。
///
/// [`PublicationRect::new`] が `None` を返すのは幅・高さが負か座標が非有限のときだけで、`Publication` へ載る
/// 値ではどちらも起こらない — `Length` は sp の `i64` なので非有限を表現できず、幅・高さは
/// style.toml 側の garde（`non_negative`）・`typeset::geometry::PreparedGeometry::prepare`（段幅は正）・
/// 罫線生成時の `is_positive()` ゲート・リンク収集時の `x1 <= x0` スキップ・数式の罫の幅の 0 止めと
/// `font::validation` の罫の太さの検査が非負を保証している。
fn rect(x: f32, y: f32, width: f32, height: f32) -> PublicationRect {
  let Some(rect) = PublicationRect::new(x, y, width, height) else {
    unreachable!(
      "draw rectangle width and height are guaranteed non-negative by the style garde (non_negative), PreparedGeometry::prepare, the is_positive gate on rules, skipping links with x1 <= x0, clamping math rule widths at 0 and the rule thickness check in font::validation: x={x} y={y} width={width} height={height}"
    );
  };
  return rect;
}

/// 全ページのアンカーからリンク索引と文書順の見出し到達先を構築する。
///
/// 内部リンクの前方参照に対応するため、描画命令より先に全ページを走査する。
fn build_destination_index(pages: &[Page]) -> (HashMap<AnchorId, PublicationDestination>, Vec<PublicationDestination>) {
  let mut dest_by_id: HashMap<AnchorId, PublicationDestination> = HashMap::new();
  let mut heading_dests: Vec<PublicationDestination> = Vec::new();
  for (page_index, page) in pages.iter().enumerate() {
    for anchor in &page.anchors {
      let dest = PublicationDestination {
        page_index,
        point: PublicationPoint {
          x: add_origin_x(page.content_origin_x, anchor.x),
          y: anchor.y.to_pt(),
        },
      };
      dest_by_id.insert(anchor.id.clone(), dest);
      // 見出しアンカーは見出し 1 件につき 1 個なので、文書順に拾えばしおりと 1:1 に対応する
      if matches!(anchor.id, AnchorId::Heading(_)) {
        heading_dests.push(dest);
      }
    }
  }
  return (dest_by_id, heading_dests);
}

/// Krilla と同じ `f32` の演算順序でページの本文原点を加える（pt 単位）。
///
/// sp のまま加算すると PDF 座標の丸めが変わるため、pt へ変換してから加算する。
fn add_origin_x(origin_x: Length, x: Length) -> f32 { return origin_x.to_pt() + x.to_pt(); }

/// 配置済みブロックの描画命令を追加する。
///
/// PDF 出力と同じ丸め順序を保つため、座標計算は pt の `f32` で行う。
fn push_placed_block_ops(
  ops: &mut Vec<PaintOp>,
  origin_x: f32,
  block: PlacedBlock,
  resources: &PublicationResources,
) -> Result<(), LengthOverflow> {
  match block {
    PlacedBlock::Line { line, baseline_y } => {
      for placed in line.boxes {
        push_box_ops(ops, origin_x + placed.dx.to_pt(), baseline_y.try_sub(placed.dy)?.to_pt(), placed.hbox)?;
      }
    },
    PlacedBlock::Table { rows, rules } => {
      for rule in rules {
        ops.push(PaintOp::FillRect {
          rect: rect(origin_x + rule.x.to_pt(), rule.y.to_pt(), rule.width.to_pt(), rule.height.to_pt()),
          color: rule.color,
        });
      }
      for placed_row in rows {
        push_table_row_ops(ops, placed_row, origin_x)?;
      }
    },
    PlacedBlock::MathBlock {
      body,
      x,
      baseline_y,
      numbers,
    } => {
      push_box_ops(ops, origin_x + x.to_pt(), baseline_y.to_pt(), body)?;
      for number in numbers {
        push_box_ops(ops, origin_x + number.x.to_pt(), number.baseline_y.to_pt(), number.content)?;
      }
    },
    PlacedBlock::Image {
      path,
      page_index,
      x,
      y,
      width,
      height,
      target_dpi,
    } => {
      let path = path.to_string();
      let Some(image) = resources.image_ref(&path, page_index) else {
        unreachable!(
          "every image to draw is collected by typeset::image::collect_image_requests and put into PublicationResources: {path} {page_index:?}"
        );
      };
      ops.push(PaintOp::DrawImage {
        image,
        rect: rect(origin_x + x.to_pt(), y.to_pt(), width.to_pt(), height.to_pt()),
        target_dpi,
      });
    },
    PlacedBlock::Rule {
      x,
      y,
      width,
      height,
      color,
    } => {
      ops.push(PaintOp::FillRect {
        rect: rect(origin_x + x.to_pt(), y.to_pt(), width.to_pt(), height.to_pt()),
        color,
      });
    },
  }
  return Ok(());
}

/// 箱の描画命令を基準座標（左端・ベースライン）から追加する。
fn push_box_ops(ops: &mut Vec<PaintOp>, x: f32, baseline_y: f32, hbox: HBox) -> Result<(), LengthOverflow> {
  match hbox.content {
    HBoxContent::Glyphs(run) => {
      ops.push(PaintOp::DrawGlyphRun {
        origin: PublicationPoint { x, y: baseline_y },
        run,
      });
    },
    HBoxContent::Atom(children) => {
      for child in children {
        push_box_ops(ops, x + child.dx.to_pt(), baseline_y - child.dy.to_pt(), child.hbox)?;
      }
    },
    HBoxContent::Rule { color } => {
      ops.push(PaintOp::FillRect {
        rect: rect(x, baseline_y - hbox.height.to_pt(), hbox.width.to_pt(), hbox.height.try_add(hbox.depth)?.to_pt()),
        color: color.map(Color::rgb),
      });
    },
  }
  return Ok(());
}

/// 位置確定済みの表の 1 行から描画命令を追加する。
fn push_table_row_ops(ops: &mut Vec<PaintOp>, placed_row: PlacedTableRow, origin_x: f32) -> Result<(), LengthOverflow> {
  let baseline_y = placed_row.baseline_y;
  for placed in placed_row.boxes {
    push_box_ops(ops, origin_x + placed.dx.to_pt(), baseline_y.try_sub(placed.dy)?.to_pt(), placed.hbox)?;
  }
  return Ok(());
}

#[cfg(test)]
mod tests {
  use std::{path::PathBuf, sync::Arc};

  use super::build_publication;
  use crate::{
    document::{HeadingLevel, ImageFormat},
    length::Length,
    project::{
      FaceMap, FontConfig, ProjectPath,
      config::{DocumentConfig, ImageConfig, OutputConfig, PdfConfig, ProjectConfig},
    },
    publication::{
      PaintOp, Publication, PublicationImage, PublicationLinkTarget, PublicationPoint, PublicationRect,
      PublicationResources, test_support::resources,
    },
    semantics::{HeadingKey, LabelId},
    typeset::{
      boxes::{AnchorId, Page, PlacedTableRule},
      test_support::{
        BoxSize, PageBuilder, TableRowSpec, atom_line, glyph_line, glyph_run, image_block, laid_out, math_block,
        rule_block, table_block,
      },
    },
  };

  /// テスト用の最小フォント設定を返す（実ファイルは読まない）。
  fn test_font_config() -> FontConfig {
    return FontConfig {
      font_path: ProjectPath::new("vendor/fonts/STIXTwoMath-Regular.ttf"),
      font_index: 0,
      variation_axes: None,
      script: None,
      language: None,
      ot_language_tag: None,
      direction: None,
      features: None,
    };
  }

  /// テスト用の最小設定を返す。
  fn test_config() -> ProjectConfig {
    return ProjectConfig {
      document: DocumentConfig {
        title: None,
        author: None,
        date: None,
        subject: None,
        language: None,
        keywords: None,
      },
      output: OutputConfig {
        name: "out".to_string(),
        output_dir: PathBuf::from("."),
      },
      pdf: PdfConfig {
        height: Length::pt(842.0),
        width: Length::pt(595.0),
        show_bookmarks: false,
      },
      image: ImageConfig {
        max_dpi: 300,
        downsample: false,
      },
      font_configs: FaceMap::uniform(&test_font_config()),
      sources: Vec::new(),
      style_path: None,
      references_path: None,
    };
  }

  /// テスト用の描画資源を返す（指定パスの画像だけを 1 バイトずつ持つ）。
  ///
  /// `build_publication` はフォントを素通しするだけで中身を読まないため、実フォントは要らない。
  /// 画像だけは `ImageRef` の発行元になるので、描画命令が参照するパスを登録しておく。
  fn test_resources(image_paths: &[&str]) -> PublicationResources {
    let images = image_paths
      .iter()
      .map(|path| {
        return PublicationImage {
          path: (*path).to_string(),
          format: ImageFormat::Png,
          page_index: None,
          bytes: Arc::from(vec![0]),
        };
      })
      .collect();
    return resources(images);
  }

  /// テスト用ページの本文水平原点（用紙左端から本文左端まで、pt）。
  ///
  /// `build_publication` が `config` ではなくページの値を使うことを固定するため、
  /// config には無い原点を明示的に載せる。
  const ORIGIN_X_PT: f32 = 50.0;

  /// 本文原点を [`ORIGIN_X_PT`] に設定したページビルダを返す。
  fn page_builder() -> PageBuilder { return PageBuilder::new().content_origin_x(Length::pt(ORIGIN_X_PT)); }

  /// 何も置かれていないページを返す。
  fn empty_page() -> Page { return page_builder().build(); }

  /// 確定レイアウトを `Publication` へ写す（`outline` は `(見出しレベル, 表示テキスト)` の並び）。
  fn build(config: &ProjectConfig, pages: Vec<Page>, outline: Vec<(HeadingLevel, String)>) -> Publication {
    return build_with_images(config, pages, outline, &[]);
  }

  /// 画像資源を指定して確定レイアウトを `Publication` へ写す。
  fn build_with_images(
    config: &ProjectConfig,
    pages: Vec<Page>,
    outline: Vec<(HeadingLevel, String)>,
    image_paths: &[&str],
  ) -> Publication {
    return build_publication(config, test_resources(image_paths), laid_out(pages, outline))
      .expect("テストが組む長さは値域内");
  }

  #[test]
  fn build_flattens_single_glyph_run_line() {
    let config = test_config();
    let run = glyph_run("hello");
    let page = page_builder()
      .block(glyph_line(run.clone(), Length::pt(5.0), Length::pt(0.0), Length::pt(100.0)))
      .build();

    let publication = build(&config, vec![page], vec![]);

    assert_eq!(publication.pages().len(), 1, "ページは 1 枚");
    let ops = &publication.pages()[0].ops();
    assert_eq!(ops.len(), 1, "背景なし・ブロック 1 個のみなので op は 1 個");
    assert_eq!(
      ops[0],
      PaintOp::DrawGlyphRun {
        origin: PublicationPoint {
          x: ORIGIN_X_PT + 5.0,
          y: 100.0
        },
        run
      }
    );
  }

  #[test]
  fn build_flattens_atom_children_recursively() {
    let config = test_config();
    let run_a = glyph_run("a");
    let run_b = glyph_run("b");
    let children = vec![
      (run_a.clone(), BoxSize::pt(5.0, 10.0, 0.0), Length::pt(0.0), Length::pt(3.0)),
      (run_b.clone(), BoxSize::pt(5.0, 10.0, 0.0), Length::pt(5.0), Length::pt(0.0)),
    ];
    let page = page_builder()
      .block(atom_line(children, Length::pt(10.0), Length::pt(0.0), Length::pt(100.0)))
      .build();

    let publication = build(&config, vec![page], vec![]);

    let ops = &publication.pages()[0].ops();
    assert_eq!(ops.len(), 2);
    assert_eq!(
      ops[0],
      PaintOp::DrawGlyphRun {
        origin: PublicationPoint {
          x: ORIGIN_X_PT + 10.0,
          y: 97.0
        },
        run: run_a
      }
    );
    assert_eq!(
      ops[1],
      PaintOp::DrawGlyphRun {
        origin: PublicationPoint {
          x: ORIGIN_X_PT + 15.0,
          y: 100.0
        },
        run: run_b
      }
    );
  }

  #[test]
  fn build_places_background_fill_first_when_style_has_background_color() {
    let config = test_config();
    let page = page_builder()
      .background_color([200, 200, 200])
      .block(rule_block(Length::pt(0.0), Length::pt(0.0), Length::pt(10.0), Length::pt(1.0), None))
      .build();

    let publication = build(&config, vec![page], vec![]);

    let ops = &publication.pages()[0].ops();
    assert_eq!(ops.len(), 2, "背景 1 個 + 本文 Rule 1 個");
    assert_eq!(
      ops[0],
      PaintOp::FillRect {
        rect: PublicationRect::new(0.0, 0.0, config.pdf.width.to_pt(), config.pdf.height.to_pt()).unwrap(),
        color: Some([200, 200, 200]),
      }
    );
  }

  #[test]
  fn build_flattens_image_block() {
    let config = test_config();
    let page = page_builder()
      .block(image_block(
        ProjectPath::new("figures/a.png"),
        Length::pt(10.0),
        Length::pt(20.0),
        Length::pt(100.0),
        Length::pt(50.0),
        Some(300),
      ))
      .build();

    let publication = build_with_images(&config, vec![page], vec![], &["figures/a.png"]);

    let image = publication.resources().image_ref("figures/a.png", None).expect("登録した画像は参照を得られるはず");
    assert_eq!(
      publication.pages()[0].ops()[0],
      PaintOp::DrawImage {
        image,
        rect: PublicationRect::new(ORIGIN_X_PT + 10.0, 20.0, 100.0, 50.0).unwrap(),
        target_dpi: Some(300),
      }
    );
  }

  #[test]
  fn build_flattens_math_block_body_before_numbers() {
    let config = test_config();
    let body_run = glyph_run("x=1");
    let number_run = glyph_run("(1)");
    let page = page_builder()
      .block(math_block(
        (body_run.clone(), BoxSize::pt(20.0, 10.0, 0.0)),
        Length::pt(10.0),
        Length::pt(200.0),
        vec![(number_run.clone(), BoxSize::pt(15.0, 10.0, 0.0), Length::pt(300.0), Length::pt(200.0))],
      ))
      .build();

    let publication = build(&config, vec![page], vec![]);

    let ops = &publication.pages()[0].ops();
    assert_eq!(ops.len(), 2);
    assert_eq!(
      ops[0],
      PaintOp::DrawGlyphRun {
        origin: PublicationPoint {
          x: ORIGIN_X_PT + 10.0,
          y: 200.0
        },
        run: body_run
      }
    );
    assert_eq!(
      ops[1],
      PaintOp::DrawGlyphRun {
        origin: PublicationPoint {
          x: ORIGIN_X_PT + 300.0,
          y: 200.0
        },
        run: number_run
      }
    );
  }

  #[test]
  fn build_flattens_table_rules_then_cell_content() {
    let config = test_config();
    let cell_run = glyph_run("cell");
    let row = TableRowSpec {
      top_y: Length::pt(40.0),
      height: Length::pt(10.0),
      baseline: Length::pt(10.0),
      cells: vec![vec![(cell_run, BoxSize::pt(30.0, 10.0, 0.0))]],
    };
    let rule = PlacedTableRule {
      x: Length::ZERO,
      y: Length::pt(38.0),
      width: Length::pt(100.0),
      height: Length::pt(0.5),
      color: None,
    };
    let page = page_builder()
      .block(table_block(Length::pt(0.0), &[Length::pt(100.0)], vec![row], Length::pt(4.0), vec![rule]))
      .build();

    let publication = build(&config, vec![page], vec![]);

    let ops = &publication.pages()[0].ops();
    assert_eq!(ops.len(), 2, "罫線 1 個 + セル内容 1 個");
    // 表は本文左端（x = 0pt）に置いたので、罫線には原点がそのまま、セル内容には原点 + セル余白
    // （4pt）が乗る。どちらも原点はちょうど 1 回
    let PaintOp::FillRect { rect, .. } = ops[0] else {
      panic!("先頭は表の罫線（FillRect）のはず")
    };
    assert!((rect.x() - ORIGIN_X_PT).abs() < f32::EPSILON, "罫線に原点が 1 回だけ乗るはず: {}", rect.x());
    let PaintOp::DrawGlyphRun { origin, .. } = ops[1] else {
      panic!("2 番目はセル内容（DrawGlyphRun）のはず")
    };
    assert!(
      (origin.x - (ORIGIN_X_PT + 4.0)).abs() < f32::EPSILON,
      "セル内容に原点が 1 回だけ乗るはず（+ セル余白 4pt）: {}",
      origin.x
    );
  }

  #[test]
  fn build_walks_blocks_header_footer_footnotes_in_render_order() {
    let config = test_config();
    let rule_at = |y: f32| {
      return rule_block(Length::pt(0.0), Length::pt(y), Length::pt(1.0), Length::pt(1.0), None);
    };
    let page = page_builder()
      .block(rule_at(1.0))
      .header_block(rule_at(2.0))
      .footer_block(rule_at(3.0))
      .footnote(vec![rule_at(4.0)])
      .build();

    let publication = build(&config, vec![page], vec![]);

    let ops = &publication.pages()[0].ops();
    let ys: Vec<f32> = ops
      .iter()
      .map(|op| {
        let PaintOp::FillRect { rect, .. } = op else {
          panic!("Rule は FillRect になるはず")
        };
        return rect.y();
      })
      .collect();
    assert_eq!(ys, vec![1.0, 2.0, 3.0, 4.0]);
  }

  #[test]
  fn build_keeps_external_link() {
    let config = test_config();
    let page = page_builder()
      .external_link("https://example.com", Length::pt(1.0), Length::pt(2.0), Length::pt(3.0), Length::pt(4.0))
      .build();

    let publication = build(&config, vec![page], vec![]);

    assert_eq!(publication.pages()[0].links().len(), 1);
    assert!(
      matches!(&publication.pages()[0].links()[0].target, PublicationLinkTarget::External(uri) if uri == "https://example.com")
    );
  }

  #[test]
  fn build_resolves_internal_link_with_matching_anchor() {
    let config = test_config();
    let label = LabelId::new("fig:1");
    let page = page_builder()
      .label_anchor(label.clone(), Length::pt(0.0), Length::pt(50.0))
      .internal_link(AnchorId::Label(label), Length::pt(1.0), Length::pt(2.0), Length::pt(3.0), Length::pt(4.0))
      .build();

    let publication = build(&config, vec![page], vec![]);

    assert_eq!(publication.pages()[0].links().len(), 1);
    assert!(
      matches!(publication.pages()[0].links()[0].target, PublicationLinkTarget::Internal(dest) if dest.page_index == 0)
    );
  }

  #[test]
  fn build_drops_internal_link_with_no_matching_anchor() {
    let config = test_config();
    let page = page_builder()
      .internal_link(
        AnchorId::Label(LabelId::new("missing")),
        Length::pt(1.0),
        Length::pt(2.0),
        Length::pt(3.0),
        Length::pt(4.0),
      )
      .build();
    let publication = build(&config, vec![page], vec![]);
    assert_eq!(publication.pages()[0].links(), []);
  }

  #[test]
  fn build_produces_outline_entries_when_bookmarks_enabled_and_headings_present() {
    let mut config = test_config();
    config.pdf.show_bookmarks = true;
    let key = HeadingKey::new(0);
    let page = page_builder().heading_anchor(key, Length::pt(0.0), Length::pt(10.0)).build();
    let outline_entries = vec![(HeadingLevel::Chapter, "第一章".to_string())];

    let publication = build(&config, vec![page], outline_entries);

    let outline = publication.outline().expect("エントリがあるので Some のはず");
    assert_eq!(outline.len(), 1);
    assert_eq!(outline[0].text, "第一章");
    assert_eq!(outline[0].depth, HeadingLevel::Chapter.depth());
  }

  #[test]
  fn appendix_outline_entry_has_chapter_depth() {
    let mut config = test_config();
    config.pdf.show_bookmarks = true;
    let key = HeadingKey::new(0);
    let page = page_builder().heading_anchor(key, Length::pt(0.0), Length::pt(10.0)).build();
    let outline_entries = vec![(HeadingLevel::Appendix, "付録".to_string())];

    let publication = build(&config, vec![page], outline_entries);

    let outline = publication.outline().expect("エントリがあるので Some のはず");
    assert_eq!(outline[0].depth, HeadingLevel::Chapter.depth());
  }

  #[test]
  fn build_omits_outline_when_bookmarks_disabled() {
    let config = test_config();
    let key = HeadingKey::new(0);
    let page = page_builder().heading_anchor(key, Length::pt(0.0), Length::pt(10.0)).build();
    let outline_entries = vec![(HeadingLevel::Chapter, "第一章".to_string())];
    let publication = build(&config, vec![page], outline_entries);
    assert!(publication.outline().is_none());
  }

  #[test]
  fn build_omits_outline_when_no_heading_anchors_even_if_bookmarks_enabled() {
    let mut config = test_config();
    config.pdf.show_bookmarks = true;
    let page = empty_page();
    let outline_entries = vec![(HeadingLevel::Chapter, "第一章".to_string())];
    let publication = build(&config, vec![page], outline_entries);
    assert!(publication.outline().is_none());
  }

  #[test]
  fn build_resolves_title_from_document_title_when_present() {
    let mut config = test_config();
    config.document.title = Some("本のタイトル".to_string());
    let page = empty_page();
    let publication = build(&config, vec![page], vec![]);
    assert_eq!(publication.metadata().title, "本のタイトル");
  }

  #[test]
  fn build_falls_back_title_to_output_name_when_document_title_absent() {
    let config = test_config();
    let page = empty_page();
    let publication = build(&config, vec![page], vec![]);
    assert_eq!(
      publication.metadata().title,
      "out",
      "document.title 未設定時は output.name にフォールバックするはず"
    );
  }

  #[test]
  fn build_applies_each_page_own_origin_to_content_links_and_anchors() {
    // 2 ページに別々の本文原点を与える（全ページ共通の左余白へ退行すると 2 ページ目の座標がずれて落ちる）
    let mut config = test_config();
    config.pdf.show_bookmarks = true;
    let run = glyph_run("x");
    let key = HeadingKey::new(0);
    let first = page_builder()
      .block(glyph_line(run.clone(), Length::pt(5.0), Length::pt(0.0), Length::pt(100.0)))
      .build();
    let second = PageBuilder::new()
      .content_origin_x(Length::pt(120.0))
      .block(glyph_line(run, Length::pt(5.0), Length::pt(0.0), Length::pt(100.0)))
      .heading_anchor(key, Length::pt(7.0), Length::pt(10.0))
      .external_link("https://example.com", Length::pt(1.0), Length::pt(2.0), Length::pt(3.0), Length::pt(4.0))
      .build();
    let outline_entries = vec![(HeadingLevel::Chapter, "第一章".to_string())];

    let publication = build(&config, vec![first, second], outline_entries);

    let PaintOp::DrawGlyphRun { origin, .. } = publication.pages()[0].ops()[0] else {
      panic!("グリフ行は DrawGlyphRun になるはず")
    };
    assert!((origin.x - (ORIGIN_X_PT + 5.0)).abs() < f32::EPSILON);
    let PaintOp::DrawGlyphRun { origin, .. } = publication.pages()[1].ops()[0] else {
      panic!("グリフ行は DrawGlyphRun になるはず")
    };
    assert!((origin.x - 125.0).abs() < f32::EPSILON);
    assert!((publication.pages()[1].links()[0].rect.x() - 121.0).abs() < f32::EPSILON);
    let outline = publication.outline().expect("見出しがあるので Some のはず");
    assert!((outline[0].dest.point.x - 127.0).abs() < f32::EPSILON);
  }

  #[test]
  fn build_carries_author_subject_language_keywords_through() {
    let mut config = test_config();
    config.document.author = Some("著者".to_string());
    config.document.subject = Some("主題".to_string());
    config.document.language = Some("ja".to_string());
    config.document.keywords = Some(vec!["a".to_string(), "b".to_string()]);
    let page = empty_page();

    let publication = build(&config, vec![page], vec![]);

    assert_eq!(publication.metadata().author, Some("著者".to_string()));
    assert_eq!(publication.metadata().subject, Some("主題".to_string()));
    assert_eq!(publication.metadata().language, Some("ja".to_string()));
    assert_eq!(publication.metadata().keywords, Some(vec!["a".to_string(), "b".to_string()]));
  }
}
