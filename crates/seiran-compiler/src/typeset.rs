//! 組版 module — 意味解析の成果物（`semantics::SemanticDocument`）を、描画直前の [`Publication`]
//! へ変換する。
//!
//! 段順序はフォント資源の構築（解析 → メトリクス → 検証 → シェーパー）→ 数式フォントの字・数値・単位の上付きの指標の検査（後者が失敗すれば組版に進まない） → 画像パス収集 → 画像読込 →
//! lowering → 計測（画像の描画寸法と段落・脚注本体・表セルの行を確定）→ 改ページ（本文の欠字と代替の候補の書字方向の不一致は配置中に集め、その後に報告する）→ 前付け・後付け → ページラベル →
//! 走り文 → outline → 確定座標の描画命令への変換。
//!
//! 組版中間型（`Block` / `HItem` / `HBox` / `Line` / `Page` / `TableBox` 系）は子 module `boxes` が
//! 所有する。
//!
//! フォント処理（OpenType 解析・検証・メトリクス・シェイピング）は子 module `font` が持つ。

mod boxes;
mod boxing;
mod breaking;
#[cfg(test)]
mod dump;
mod emit;
mod error;
mod font;
mod geometry;
mod glyph_issues;
mod image;
mod lowering;
mod math_glyphs;
mod observe;
mod pagination;
mod quantity_check;
#[cfg(test)]
mod test_support;
mod warning;

use std::mem;

#[cfg(test)]
pub(crate) use boxes::{AnchorId, FootnoteId, HBoxContent, Line, LinkTarget, Page, PlacedBlock, PlacedTableRow};
#[cfg(test)]
pub(crate) use dump::dump_pages;
pub(crate) use error::ComposeError;
use error::{DimensionOverflow, TypesetError};
use font::{FontSystem, FontWarning};
pub(crate) use geometry::{GeometryValidationError, PreparedGeometry};
use glyph_issues::{TextGlyphError, VariationSequenceFallback};
// `#[cfg(test)]` を付けない — 本体コード（`compose` / `lay_out`）もこの名前を使い、条件付きの
// 再エクスポートと本体用の `use` を並べるとテストビルドで E0252（同名の重複定義）になる。
pub(crate) use pagination::LaidOutDocument;
#[cfg(test)]
pub(crate) use test_support::layout_for_test;
use tracing::{debug, info_span};
use warning::TypesetWarning;

use crate::{
  failures::Failures,
  length::LengthOverflow,
  phase::Phase,
  project::{FaceMap, FontData, FontFace, ProjectPath, ProjectSource, config::ProjectConfig},
  publication::{Publication, PublicationFont, SvgParser},
  semantics::SemanticDocument,
  style::Style,
};

/// [`compose`] の成果物 — 描画直前の出版物と、それに付随する情報。
#[derive(Debug)]
pub(crate) struct TypesetOutput {
  /// 座標と描画順が確定した文書
  pub(crate) publication: Publication,
  /// 文書が参照した画像ファイルのパス一覧（重複なし・昇順）
  pub(crate) image_paths: Vec<ProjectPath>,
}

/// 意味解析の成果物を、描画直前の [`Publication`] へ組版する。
///
/// 画像は `document` が参照しているぶんだけを `source` 経由で読み込む（読込は 1 回だけ）。
///
/// 組版を止めないがユーザーが直せる問題（フォント設定の警告・内容のはみ出し）は [`TypesetWarning`] として
/// 組の第 2 要素で、フォント → 本体の順に返す。フォントの警告は配置が失敗しても返し、配置由来の警告は
/// 配置が成功したときだけ返す。
///
/// `geometry` は、ここで渡す `config` / `style` と同じ組から `PreparedGeometry::prepare` した値でなければ
/// ならない（型ではこの一致を強制していない）。
///
/// # Errors
///
/// フォントの解析・メトリクス取得・設定検証・シェーパー構築、画像の読込・デコード・寸法確定と SVG の文字の検査・PDF 図版の検査・ページの
/// 選択、文書が使った字のフォントでの欠落（数式フォントと本文の枠）、または脚注のページ単位採番の収束に失敗、または組版で求めた寸法が長さの値域を超えた場合（`Dimension` の 1 件）に、組の第 1 要素が、
/// その段で見つかった失敗を非空集合で持つ（フォント・画像はそれぞれ独立に検査できるので段の中では全件、段の間は
/// 早期 return する。字の欠落は組版を最後まで進めて全件集め、ソース位置を持ちうるので [`ComposeError`] の別の腕で
/// 運ぶ）。
pub(crate) fn compose(
  source: &dyn ProjectSource,
  config: &ProjectConfig,
  style: &Style,
  geometry: &PreparedGeometry,
  font_data: &FontData,
  document: &SemanticDocument,
) -> (Result<TypesetOutput, ComposeError>, Vec<TypesetWarning>) {
  let (font_resources, font_warnings) = load_fonts(config, font_data);
  let mut warnings: Vec<TypesetWarning> = font_warnings.into_iter().map(TypesetWarning::Font).collect();
  let font_resources = match font_resources {
    Ok(font_resources) => font_resources,
    Err(failures) => return (Err(ComposeError::Typeset(failures)), warnings),
  };

  let phase = Phase::enter(info_span!(target: Phase::TARGET, "typeset"), "typesetting the document");
  let fonts = emit::publication_fonts(font_data, &font_resources);
  let font_warning_count = warnings.len();
  let (laid_out, content_warnings) = lay_out(source, config, style, geometry, &font_resources, &fonts, document);
  warnings.extend(content_warnings);
  let (mut laid_out, layout_warnings) = match laid_out {
    Ok(laid_out) => laid_out,
    Err(error) => return (Err(error), warnings),
  };
  warnings.extend(layout_warnings);
  let image_paths = mem::take(&mut laid_out.image_paths);
  // 確定座標には起源の要素が無いので、溢れは位置のない診断にする
  let publication = match emit::emit(config, fonts, laid_out) {
    Ok(publication) => publication,
    Err(LengthOverflow) => return (Err(ComposeError::Dimension(DimensionOverflow::new(None))), warnings),
  };
  debug!(
    page_count = publication.pages().len(),
    warning_count = warnings.len() - font_warning_count,
    "typeset the document"
  );
  phase.succeed();

  return (
    Ok(TypesetOutput {
      publication,
      image_paths,
    }),
    warnings,
  );
}

/// フォント資源を構築する（`font` phase）。
///
/// 検証で確定した警告は、構築が失敗しても組の第 2 要素で返す。
///
/// # Errors
///
/// フォント解析・メトリクス取得・設定検証・シェーパー初期化のいずれかに失敗した場合に、組の第 1 要素が、その段で見つかった
/// 違反を [`TypesetError::Font`] の非空集合として持つ。
fn load_fonts(
  config: &ProjectConfig,
  font_data: &FontData,
) -> (Result<FontSystem, Failures<TypesetError>>, Vec<FontWarning>) {
  let phase = Phase::enter(info_span!(target: Phase::TARGET, "font"), "preparing fonts for typesetting");
  let (font_resources, font_warnings) = FontSystem::load(&config.font_configs, font_data);
  let font_resources = font_resources.map_err(|failures| return failures.map(TypesetError::from));
  if font_resources.is_ok() {
    debug!(warning_count = font_warnings.len(), "built the font resources");
    phase.succeed();
  }
  return (font_resources, font_warnings);
}

/// [`lay_out`] の成否。成功は確定レイアウトと配置由来の警告。
type LayOutResult = Result<(LaidOutDocument, Vec<TypesetWarning>), ComposeError>;

/// 意味解析の成果物を確定レイアウトへ組版する（`typeset` phase の前半）。
///
/// 数式フォントの字の欠落が見つかっても組版を続け、本文の枠の字の欠落と合わせて報告する。組の第 2 要素の警告は、画像の警告
/// （`\image` ごとに 1 件。パス → ページ → `\image` の文書順）→ 異体字列の代替（数式・本文をまとめて要素の位置順、生成内容はその後ろ）の順。画像の読込に失敗した
/// ときと、数値・単位の上付きの指標が欠けたときは本文を組まないので、数式の異体字列の代替だけを返す。配置由来の警告は成功の値が持つ。
/// `fonts`（描画資源と同じフォント）は SVG のパースと文字の検査に使う。
///
/// # Errors
///
/// 数値・単位の指数を組む本文用の枠の第 1 候補に上付きの指標が無い場合は、画像を読まず組版にも進まずに、数式フォントの欠落
/// （文書順）→ 上付きの指標の欠落（ソースの宣言順）の全件を返す（本文の枠の字の欠落は報告しない）。
/// 画像の読込・デコード・自然寸法の検証、SVG の文字の検査（未解決の `font-family`・組めない字）、または PDF 図版の検査（暗号化・版・ページ数 0）とページの選択（省略・範囲外・表示範囲の
/// 面積 0）に失敗した場合はその全件を返す（組版に進まないので字の欠落は報告しない）。
/// 文書が使った字がフォントに無かったか、書字方向の違う代替の候補を使おうとした場合は、数式フォントの欠落（文書順）→
/// 本文の枠の欠落・方向の不一致（要素の位置順、生成内容はその後ろ）の全件を返す。字の欠落が無く脚注のページ単位採番が収束しなかった場合は、その失敗を返す。
fn lay_out(
  source: &dyn ProjectSource,
  config: &ProjectConfig,
  style: &Style,
  geometry: &PreparedGeometry,
  font_resources: &FontSystem,
  fonts: &FaceMap<PublicationFont>,
  document: &SemanticDocument,
) -> (LayOutResult, Vec<TypesetWarning>) {
  let (math_glyphs, math_warnings) = math_glyphs::check(
    document.hir(),
    style,
    &|ch| return font_resources.has_math_glyph(ch),
    &|base, selector| return font_resources.has_math_variation(base, selector),
    &config.font_configs[FontFace::MATH].font_path,
  );
  // 数値・単位の指数を組めない文書は組版に進まない（boxing は本文用の枠の上付きの指標がある前提で組む）
  let quantity_face = FontFace::primary(boxing::quantity_font_type(style.quantity.typeface));
  let superscripts = quantity_check::check(
    document.hir(),
    &style.quantity,
    quantity_face,
    font_resources.superscript_metrics(quantity_face).is_some(),
    &config.font_configs[quantity_face].font_path,
  );
  if let Err(superscripts) = superscripts {
    let errors: Vec<TextGlyphError> = math_glyphs
      .err()
      .into_iter()
      .flatten()
      .map(TextGlyphError::Math)
      .chain(superscripts.into_iter().map(TextGlyphError::SuperscriptMetrics))
      .collect();
    let Some(failures) = Failures::from_vec(errors) else {
      unreachable!("the superscript metrics check failed, so it reported at least one error")
    };
    return (Err(ComposeError::Glyphs(failures)), into_variation_warnings(math_warnings));
  }
  let image_requests = image::collect_image_requests(document.hir());
  let svg = SvgParser::new(fonts);
  let (images, image_warnings) = match image::load_image_resources(source, &image_requests, &svg) {
    Ok(loaded) => loaded,
    Err(failures) => return (Err(ComposeError::Typeset(failures)), into_variation_warnings(math_warnings)),
  };
  let ctx = pagination::TypesetContext::new(config, style, geometry, font_resources);
  let image_paths = image_requests.into_iter().map(|request| return request.path).collect();
  let laid_out = pagination::paginate(&ctx, document, images, image_paths);

  let mut glyph_errors: Vec<TextGlyphError> = match math_glyphs {
    Ok(()) => Vec::new(),
    Err(failures) => failures.into_iter().map(TextGlyphError::Math).collect(),
  };
  let (text_errors, text_warnings) = ctx.glyph_issues.report(document.hir().source_map(), &config.font_configs);
  glyph_errors.extend(text_errors);
  let mut variation_warnings = math_warnings;
  variation_warnings.extend(text_warnings);
  // 同じ位置のものは数式（事前検査）が先のまま
  variation_warnings.sort_by_key(VariationSequenceFallback::order_key);
  // 画像の警告（パス → ページ → `\image` の文書順）を先に、字の警告をその後に並べる
  let mut warnings = image_warnings;
  warnings.extend(into_variation_warnings(variation_warnings));
  if let Some(failures) = Failures::from_vec(glyph_errors) {
    return (Err(ComposeError::Glyphs(failures)), warnings);
  }
  return match laid_out {
    Ok(laid_out) => (Ok(laid_out), warnings),
    Err(error) => (Err(error), warnings),
  };
}

/// 異体字列の代替を [`TypesetWarning`] の列にする。
fn into_variation_warnings(warnings: Vec<VariationSequenceFallback>) -> Vec<TypesetWarning> {
  return warnings.into_iter().map(TypesetWarning::VariationSequenceFallback).collect();
}
