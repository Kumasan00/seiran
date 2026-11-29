//! 確定済みの描画命令を Krilla で PDF に描画する。

use krilla::{
  Document,
  action::{Action, LinkAction},
  annotation::{Annotation, LinkAnnotation, Target},
  color::rgb,
  destination::{Destination, XyzDestination},
  error::KrillaError,
  geom::{PathBuilder, Point, Rect, Size, Transform},
  outline::{Outline, OutlineNode},
  page::{Page as KrillaPage, PageSettings},
  paint::{Fill, FillRule},
  surface::{Location, Surface},
};
use krilla_svg::{SurfaceExt, SvgSettings};
use seiran_compiler::{
  Color, GlyphRun, PaintOp, Publication, PublicationDestination, PublicationImage, PublicationLink,
  PublicationLinkTarget, PublicationOutlineEntry, PublicationPoint, PublicationRect, PublicationResources, SvgParser,
};

use crate::{
  error::PdfRenderError,
  font::{KrillaFonts, convert_to_krilla_glyphs},
  image::{LoadedImage, load_image, required_pixels, resize_target},
};

/// Publication の点を Krilla の点へ渡す（すでに pt 単位の `f32` なので変換不要）。
fn to_krilla_point(point: PublicationPoint) -> Point { return Point::from_xy(point.x, point.y); }

/// `Publication` の矩形を krilla の矩形へ渡す。
///
/// # Panics
///
/// `seiran_compiler::PublicationRect` は幅・高さが非負の有限値であることを構築時に保証しており、これは
/// krilla の `Rect::from_xywh`（`left <= right` / `top <= bottom` / 有限）の受け入れ条件そのもの。
fn to_krilla_rect(rect: PublicationRect) -> Rect {
  let Some(converted) = Rect::from_xywh(rect.x(), rect.y(), rect.width(), rect.height()) else {
    unreachable!("PublicationRect::new guarantees a non-negative finite width and height: {rect:?}");
  };
  return converted;
}

/// `Publication` の到達先を krilla の `XyzDestination` へ変換する
fn to_xyz_destination(dest: PublicationDestination) -> XyzDestination {
  return XyzDestination::new(dest.page_index, to_krilla_point(dest.point));
}

/// フラットなしおりエントリから Krilla のアウトラインを構築する。
fn build_outline_from_entries(entries: &[PublicationOutlineEntry]) -> Option<Outline> {
  let mut roots: Vec<OutlineTreeNode> = Vec::new();
  for entry in entries {
    insert_outline_node(&mut roots, entry.depth, entry.text.clone(), to_xyz_destination(entry.dest));
  }
  if roots.is_empty() {
    return None;
  }
  let mut outline = Outline::new();
  for root in roots {
    outline.push_child(root.into_krilla());
  }
  return Some(outline);
}

/// アウトライン構築用の中間ツリーノード。
struct OutlineTreeNode {
  /// 見出しレベルの深さ（`HeadingLevel::depth()`、0 = Part）
  depth: u8,
  /// しおりに表示するテキスト
  text: String,
  /// ジャンプ先
  dest: XyzDestination,
  /// 子（より深いレベルの見出し）
  children: Vec<OutlineTreeNode>,
}

impl OutlineTreeNode {
  /// 中間ツリーを krilla の [`OutlineNode`] に再帰変換する
  fn into_krilla(self) -> OutlineNode {
    let mut node = OutlineNode::new(self.text, self.dest);
    for child in self.children {
      node.push_child(child.into_krilla());
    }
    return node;
  }
}

/// 見出しを深さに基づいて中間ツリーへ挿入する。
///
/// レベルが飛んだ場合も直近の浅いノードの子にする。
fn insert_outline_node(siblings: &mut Vec<OutlineTreeNode>, depth: u8, text: String, dest: XyzDestination) {
  if let Some(last) = siblings.last_mut()
    && last.depth < depth
  {
    insert_outline_node(&mut last.children, depth, text, dest);
    return;
  }
  siblings.push(OutlineTreeNode {
    depth,
    text,
    dest,
    children: Vec::new(),
  });
}

/// ページにリンク注釈を付与する。
fn add_page_links(page: &mut KrillaPage<'_>, links: &[PublicationLink]) {
  for link in links {
    let target = match &link.target {
      PublicationLinkTarget::Internal(dest) => Target::Destination(Destination::from(to_xyz_destination(*dest))),
      PublicationLinkTarget::External(uri) => Target::Action(Action::Link(LinkAction::new(uri.clone()))),
    };
    page.add_annotation(Annotation::new_link(LinkAnnotation::new(to_krilla_rect(link.rect), target), None));
  }
}

/// `PaintOp::DrawGlyphRun` を描画する。`color` が `None` のグリフ列は塗り色を設定せず、backend の既定（黒）で描く
fn draw_glyph_run(
  surface: &mut Surface<'_>,
  resources: &PublicationResources,
  fonts: &KrillaFonts,
  origin: PublicationPoint,
  run: &GlyphRun,
) {
  let font = fonts.font(run.face);
  let upem = resources.font(run.face).metrics.upem;
  let krilla_glyphs = convert_to_krilla_glyphs(&run.glyphs, upem);
  let color = run.color.map(Color::rgb);
  if let Some([r, g, b]) = color {
    surface.set_fill(Some(Fill {
      paint: rgb::Color::new(r, g, b).into(),
      ..Fill::default()
    }));
  }
  surface.draw_glyphs(to_krilla_point(origin), &krilla_glyphs, font.clone(), &run.text, run.font_size.to_pt(), false);
  if color.is_some() {
    surface.set_fill(None);
  }
}

/// `PaintOp` 1 個を描画する。画像を描いたらそのパスを `drawn_images` の末尾へ足す。
fn draw_paint_op<'publication>(
  surface: &mut Surface<'_>,
  resources: &'publication PublicationResources,
  fonts: &KrillaFonts,
  svg: &SvgParser,
  op: &PaintOp,
  drawn_images: &mut Vec<&'publication str>,
) -> Result<(), PdfRenderError> {
  match op {
    PaintOp::DrawGlyphRun { origin, run } => {
      draw_glyph_run(surface, resources, fonts, *origin, run);
    },
    PaintOp::DrawImage {
      image,
      rect,
      target_dpi,
    } => {
      draw_image(surface, svg, resources.image(*image), *rect, *target_dpi, drawn_images)?;
    },
    PaintOp::FillRect { rect, color } => {
      draw_filled_rect(surface, *rect, *color);
    },
  }
  return Ok(());
}

/// [`Publication`] を Krilla の文書へ描画する。
///
/// 描画命令に加えてリンク注釈としおりを出力する。返すのは描いた画像のパスを描いた順に並べたもので、`i` 番目
/// （0 始まり）を描く間の krilla の location は `i + 1`（[`finalize_error`] が引く）。
pub(crate) fn render_pages<'publication>(
  document: &mut Document,
  publication: &'publication Publication,
  fonts: &KrillaFonts,
) -> Result<Vec<&'publication str>, PdfRenderError> {
  let resources = publication.resources();
  let svg = resources.svg_parser();
  let mut drawn_images = Vec::new();
  for page in publication.pages() {
    let (width, height) = (page.page_box().width(), page.page_box().height());
    let Some(page_settings) = PageSettings::from_wh(width, height) else {
      unreachable!("PublicationPage::new guarantees a positive page width and height: {width} x {height}");
    };
    let mut krilla_page = document.start_page_with(page_settings);
    let mut surface = krilla_page.surface();
    for op in page.ops() {
      draw_paint_op(&mut surface, resources, fonts, &svg, op, &mut drawn_images)?;
    }
    surface.finish();
    add_page_links(&mut krilla_page, page.links());
    krilla_page.finish();
  }
  if let Some(entries) = publication.outline()
    && let Some(outline) = build_outline_from_entries(entries)
  {
    document.set_outline(outline);
  }
  return Ok(drawn_images);
}

/// 文書の最終化の失敗を診断にする。
///
/// 画像のデコードは krilla が最終化まで遅らせる（寸法ヘッダより先の壊れはここで初めて分かる）ので、その失敗は
/// location から `drawn_images`（[`render_pages`] の返り値）を引いて、描いた画像（SVG の中の画像なら参照元の SVG）の
/// [`PdfRenderError::DecodeImage`] にする。
pub(crate) fn finalize_error(source: KrillaError, drawn_images: &[&str]) -> PdfRenderError {
  return match source {
    KrillaError::Image(_, Some(location), reason) => {
      let path = usize::try_from(location.get() - 1)
        .ok()
        .and_then(|index| return drawn_images.get(index))
        .expect("draw_image sets only locations it issued for drawn_images");
      PdfRenderError::DecodeImage {
        path: (*path).to_owned(),
        reason,
      }
    },
    other => PdfRenderError::FinalizeDocument { source: other },
  };
}

/// 確定済みの矩形に画像資源を描画する。
///
/// ラスタ画像が上限 DPI を超える場合は読み込み時に縮小する（超えるかは寸法ヘッダだけで判定する）。
/// PDF は選んだ 1 ページをベクタのまま Form `XObject`（独立した透過グループ）として描き、ラスタ化・色空間の変換・
/// 中のラスタの再圧縮はしない。透過グループの色空間（`/CS`）は krilla が RGB で書くので、CMYK の図版でも透過・
/// 描画モードの合成は RGB で行われる。
/// krilla は同じバイト列の文書を同一視するので、描画ごとに開き直しても `XObject` は
/// （文書, ページ）ごとに 1 個にまとまる。
fn draw_image<'publication>(
  surface: &mut Surface<'_>,
  svg: &SvgParser,
  image: &'publication PublicationImage,
  rect: PublicationRect,
  target_dpi: Option<u32>,
  drawn_images: &mut Vec<&'publication str>,
) -> Result<(), PdfRenderError> {
  let (x, y, width, height) = (rect.x(), rect.y(), rect.width(), rect.height());
  let resize_to = target_dpi
    .and_then(|dpi| return required_pixels(width, height, dpi))
    .and_then(|target| return resize_target(image.format, &image.bytes, target));
  let loaded = load_image(&image.path, image.format, &image.bytes, resize_to, svg)?;
  let Some(size) = Size::from_wh(width, height) else {
    unreachable!("PublicationPage::new guarantees a positive image draw rect width and height: {width} x {height}");
  };
  // krilla の location は文書全体の状態なので、SVG の中の画像の描画にも同じ値が付く。値は `drawn_images` での添字 + 1
  surface.set_location(Location::MIN.saturating_add(drawn_images.len() as u64));
  drawn_images.push(&image.path);
  surface.push_transform(&Transform::from_translate(x, y));
  match loaded {
    LoadedImage::Raster(image) => {
      surface.draw_image(image, size);
    },
    LoadedImage::Svg(tree) => {
      surface.draw_svg(tree.as_ref(), size, SvgSettings::default()).ok_or_else(|| {
        return PdfRenderError::DrawSvg {
          path: image.path.clone(),
        };
      })?;
    },
    LoadedImage::Pdf(document) => {
      let Some(page_index) = image.page_index else {
        unreachable!("PublicationResources::new guarantees a PDF image resource has a page_index: {}", image.path);
      };
      // hayro-write は Form XObject の BBox に CropBox をそのまま書く（MediaBox との共通部分ではない）ので、CropBox が
      // MediaBox からはみ出すページでは描画が図の矩形の外へ出うる。図の矩形（原点から `size`）で切り抜く。図の矩形は
      // 拡大率の基準 `render_dimensions()` を写したもので、辺が 1pt 以上なら表示範囲と一致する（1pt 未満の辺は
      // hayro が 1pt 基準にするので、表示範囲の外も 1pt までは見える）
      let mut clip = PathBuilder::new();
      let Some(bounds) = Rect::from_xywh(0.0, 0.0, width, height) else {
        unreachable!("PublicationPage::new guarantees a positive image draw rect width and height: {width} x {height}");
      };
      clip.push_rect(bounds);
      let Some(clip) = clip.finish() else {
        unreachable!("a PathBuilder with one valid rect pushed always yields a path: {}", image.path);
      };
      surface.push_clip_path(&clip, &FillRule::NonZero);
      surface.draw_pdf_page(&document, size, page_index);
      surface.pop();
    },
  }
  surface.pop();
  surface.reset_location();
  return Ok(());
}

/// 塗りつぶし矩形を描画する。
///
/// # Panics
///
/// krilla が受け入れる矩形（[`to_krilla_rect`]）1 個から作るパスは必ず構築できる
/// （空でも move だけでもなく、点はすべて有限）。
fn draw_filled_rect(surface: &mut Surface<'_>, rect: PublicationRect, color: Option<[u8; 3]>) {
  let mut path_builder = PathBuilder::new();
  path_builder.push_rect(to_krilla_rect(rect));
  let Some(path) = path_builder.finish() else {
    unreachable!("a PathBuilder with one valid rect pushed always yields a path: {rect:?}");
  };
  if let Some(color) = color {
    let [r, g, b] = color;
    surface.set_fill(Some(Fill {
      paint: rgb::Color::new(r, g, b).into(),
      ..Fill::default()
    }));
    surface.draw_path(&path);
    surface.set_fill(None);
  } else {
    surface.draw_path(&path);
  }
}

#[cfg(test)]
mod tests {
  use krilla::{destination::XyzDestination, geom::Point};

  use super::{OutlineTreeNode, insert_outline_node};

  #[test]
  fn build_outline_from_entries_returns_none_for_empty_slice() {
    let outline = super::build_outline_from_entries(&[]);

    assert!(outline.is_none());
  }

  /// テスト用の到達先を返す。
  fn dummy_dest() -> XyzDestination { return XyzDestination::new(0, Point::from_xy(0.0, 0.0)); }

  #[test]
  fn insert_outline_node_nests_by_depth() {
    let mut roots: Vec<OutlineTreeNode> = Vec::new();
    for (depth, text) in [(0, "P"), (1, "C1"), (2, "S1"), (2, "S2"), (1, "C2")] {
      insert_outline_node(&mut roots, depth, text.to_string(), dummy_dest());
    }

    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].depth, 0);
    assert_eq!(roots[0].children.len(), 2, "Part の下に Chapter が 2 個");
    assert_eq!(roots[0].children[0].depth, 1);
    assert_eq!(roots[0].children[0].children.len(), 2, "最初の Chapter の下に Section が 2 個");
    assert_eq!(roots[0].children[1].depth, 1);
    assert!(roots[0].children[1].children.is_empty(), "2 番目の Chapter は子を持たない");
  }

  #[test]
  fn insert_outline_node_handles_level_skip() {
    let mut roots: Vec<OutlineTreeNode> = Vec::new();
    insert_outline_node(&mut roots, 0, "P".to_string(), dummy_dest());
    insert_outline_node(&mut roots, 2, "S".to_string(), dummy_dest());

    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].children.len(), 1);
    assert_eq!(roots[0].children[0].depth, 2);
  }
}
