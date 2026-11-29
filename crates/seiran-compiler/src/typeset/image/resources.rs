//! 画像の読込・自然寸法解決と 1 画像ぶんの表示寸法確定

use std::{
  collections::{BTreeMap, HashMap},
  sync::Arc,
};

use tracing::debug;

use crate::{
  document::ImageFormat,
  failures::Failures,
  length::{Length, LengthOverflow},
  project::{ProjectPath, ProjectSource},
  publication::SvgParser,
  typeset::{
    error::TypesetError,
    image::{
      manifest::ImageRequest,
      natural_size::{self, NaturalSize},
      pdf, svg,
    },
    warning::TypesetWarning,
  },
};

/// 描画へ渡す画像ファイル 1 件（判定済みの形式 + 生バイト列）。
#[derive(Debug, Clone)]
pub(crate) struct ImageAsset {
  /// 拡張子から判定した画像形式
  pub(in crate::typeset) format: ImageFormat,
  /// ファイルから読み込んだ生バイト列（未デコード。PDF の複数ページで共有する）
  pub(in crate::typeset) bytes: Arc<[u8]>,
}

/// 図にする画像の単位（パス, PDF のページ index）ごとの自然寸法と、ファイルごとの生バイト列。
#[derive(Debug)]
pub(crate) struct ImageResources {
  /// （パス, ページ index）→ 検証済みの自然寸法（ラスタは px、SVG は usvg が報告した width / height、PDF は pt）。
  /// ページ index は [`pdf_page_index`] の値で、PDF 以外は `None`。
  natural_sizes: BTreeMap<(ProjectPath, Option<usize>), NaturalSize>,
  /// パス → 判定済みの形式と生バイト列（未デコード）。
  assets: HashMap<ProjectPath, ImageAsset>,
}

impl ImageResources {
  /// 図の単位の自然寸法を返す。`load_image_resources` に渡さなかった単位は `None`。
  fn natural_size(&self, path: &ProjectPath, page_index: Option<usize>) -> Option<NaturalSize> {
    return self.natural_sizes.get(&(path.clone(), page_index)).copied();
  }

  /// 保持していた画像資源を、図の単位ごとに（パス, ページ index）の昇順で消費して返す。
  #[must_use]
  pub(in crate::typeset) fn into_drawables(self) -> Vec<(ProjectPath, Option<usize>, ImageAsset)> {
    let ImageResources {
      natural_sizes,
      assets,
    } = self;
    return natural_sizes
      .into_keys()
      .map(|(path, page_index)| {
        let Some(asset) = assets.get(&path) else {
          unreachable!(
            "a figure whose natural size is registered has its resource registered in the same load: {path}"
          );
        };
        let asset = asset.clone();
        return (path, page_index, asset);
      })
      .collect();
  }
}

/// 図が使う PDF のページ index（0 始まり）。PDF 以外は `None`。
///
/// `page` を省略できるのは 1 ページの PDF だけなので、省略は先頭ページで、中身を読まずに決まる
/// （2 ページ以上での省略は [`load_image_resources`] が拒否する）。`page` は frontend が正整数だけを通す。
pub(in crate::typeset) fn pdf_page_index(format: ImageFormat, page: Option<u32>) -> Option<usize> {
  return match format {
    ImageFormat::Pdf => Some(page.map_or(0, |number| return number as usize - 1)),
    ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Svg => None,
  };
}

/// 画像ファイルを読み込み、自然寸法と判定済み形式・生バイト列を格納した [`ImageResources`] と、
/// 取り込みで落とした内容の警告（`\image` ごとに 1 件。パス → ページ → `\image` の文書順）を返す。
///
/// `requests` は [`super::collect_image_requests`] が作った正規化済みパスの昇順で、1 ファイルの中の
/// `page` も昇順、同じ `page` を書いた `\image` は文書順なので、失敗の報告順も決定的になる。PDF のページの
/// 検査は `\image` ごとで、失敗しても残りを続ける（互いに独立）。
///
/// SVG は `svg`（描画側と同じ設定）でパースし、文字が設定済みフォントで組めることも確かめる。
///
/// # Errors
///
/// 画像の読み込み・デコード・PDF の検査とページの選択に失敗した場合、SVG の文字のフォントが未解決か字が組めない
/// 場合と、デコーダが報告した自然寸法が有限かつ正でない場合に [`TypesetError`] を返す。
pub(crate) fn load_image_resources(
  source: &dyn ProjectSource,
  requests: &[ImageRequest],
  svg: &SvgParser,
) -> Result<(ImageResources, Vec<TypesetWarning>), Failures<TypesetError>> {
  let mut natural_sizes = BTreeMap::new();
  let mut assets = HashMap::with_capacity(requests.len());
  let mut warnings = Vec::new();
  let mut errors = Vec::new();
  for request in requests {
    let path_string = request.path.to_string();
    let bytes = match source.read_bytes(&request.path) {
      Ok(bytes) => bytes,
      Err(source) => {
        errors.push(TypesetError::ReadImage {
          path: path_string,
          source,
        });
        continue;
      },
    };
    match request.format {
      ImageFormat::Pdf => {
        let file = match pdf::open(&path_string, &bytes) {
          Ok(file) => file,
          Err(error) => {
            errors.push(error);
            continue;
          },
        };
        for (&page, sites) in &request.pages {
          for &site in sites {
            match file.page(&path_string, page, site) {
              Ok(selected) => {
                let page_index = pdf_page_index(request.format, page);
                natural_sizes.insert((request.path.clone(), page_index), selected.natural_size);
                if selected.has_annotations {
                  warnings.push(TypesetWarning::PdfAnnotationsDropped {
                    path: request.path.clone(),
                    page: page.unwrap_or(1),
                    source_id: site.source_id,
                    span: site.span.at_start().into(),
                  });
                }
              },
              Err(error) => errors.push(error),
            }
          }
        }
      },
      ImageFormat::Svg => match svg::inspect(&path_string, &bytes, svg) {
        Ok(size) => {
          natural_sizes.insert((request.path.clone(), None), size);
        },
        Err(found) => {
          errors.extend(found);
          continue;
        },
      },
      ImageFormat::Png => match natural_size::raster_natural_size(&path_string, image::ImageFormat::Png, &bytes) {
        Ok(size) => {
          natural_sizes.insert((request.path.clone(), None), size);
        },
        Err(error) => {
          errors.push(error);
          continue;
        },
      },
      ImageFormat::Jpeg => match natural_size::raster_natural_size(&path_string, image::ImageFormat::Jpeg, &bytes) {
        Ok(size) => {
          natural_sizes.insert((request.path.clone(), None), size);
        },
        Err(error) => {
          errors.push(error);
          continue;
        },
      },
    }
    assets.insert(
      request.path.clone(),
      ImageAsset {
        format: request.format,
        bytes,
      },
    );
  }
  if let Some(failures) = Failures::from_vec(errors) {
    return Err(failures);
  }
  debug!(image_count = natural_sizes.len(), "fixed the natural image sizes");
  return Ok((
    ImageResources {
      natural_sizes,
      assets,
    },
    warnings,
  ));
}

/// 図 1 件の描画寸法を、ソース指定値と自然寸法・利用幅から確定する。
///
/// `page_index` は [`pdf_page_index`] の値。`width` / `height` はソースが指定した値（省略された辺は `None`）。
/// 省略された辺を自然寸法の縦横比から、両方省略なら利用幅 `available`（段幅から引用・リストの字下げを引いた幅。
/// 字下げが使い切ったときは呼び元が段幅を渡すので正）いっぱいから埋める。自然寸法は
/// [`load_image_resources`] が検証済みなので、失敗するのは推論した辺が長さの値域を超えるときだけ。
///
/// # Errors
///
/// 推論した辺（縦横比から埋めた辺・利用幅いっぱいの辺）が長さの値域を超えたら [`LengthOverflow`]。
///
/// # Panics
///
/// （`path`, `page_index`）が `images` に無い場合に落ちる — 描画対象の図と読み込む図は同じ HIR の `Figure` から
/// 作られるので、食い違うのは収集ロジックの不具合だけ（ユーザー入力では起こせない）。
pub(in crate::typeset) fn resolve_image_size(
  images: &ImageResources,
  path: &ProjectPath,
  page_index: Option<usize>,
  width: Option<Length>,
  height: Option<Length>,
  available: Length,
) -> Result<(Length, Length), LengthOverflow> {
  let Some(natural) = images.natural_size(path, page_index) else {
    unreachable!(
      "every image to draw is collected by collect_image_requests from the Figure nodes of the same HIR and loaded by load_image_resources: {path} {page_index:?}"
    );
  };
  let (width, height) = fit_image_size(width.map(Length::to_pt), height.map(Length::to_pt), natural, available.to_pt());
  return Ok((Length::try_pt(f64::from(width))?, Length::try_pt(f64::from(height))?));
}

/// 指定値と縦横比から最終描画寸法（pt）を求める。
fn fit_image_size(width: Option<f32>, height: Option<f32>, natural: NaturalSize, available: f32) -> (f32, f32) {
  let ratio = natural.aspect_ratio();
  return match (width, height) {
    (Some(w), Some(h)) => (w, h),
    (Some(w), None) => (w, w * ratio),
    (None, Some(h)) => (h / ratio, h),
    (None, None) => (available, available * ratio),
  };
}

#[cfg(test)]
mod tests {
  use std::path::Path;

  use miette::Diagnostic;

  use super::*;
  use crate::{
    document::SourceLocation,
    project::{MemoryProjectSource, ProjectSourceError},
    publication::test_support,
    source::{SourceId, Span},
  };

  /// フォントを 1 つも持たない SVG パーサ（ここのテストは文字を含む SVG を読まない）
  fn svg_parser() -> SvgParser { return test_support::resources(Vec::new()).svg_parser(); }

  /// リポジトリ直下の `tests/image/` にある実 fixture を `CARGO_MANIFEST_DIR` 基準で読む。
  ///
  /// `crates/seiran-compiler` から見て 2 階層上がワークスペースルート。
  fn read_image_fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/image").join(name);
    return std::fs::read(&path).unwrap_or_else(|error| panic!("画像 fixture を読めるはず: {path:?}: {error}"));
  }

  /// ページを指定しない（非 PDF の）1 ファイルぶんの読込要求を組み立てる
  fn request(path: &str, format: ImageFormat) -> ImageRequest { return pdf_request(path, format, &[None]); }

  /// 診断の先頭ラベルの開始位置
  fn label_offset(diagnostic: &dyn Diagnostic) -> usize {
    return diagnostic.labels().and_then(|mut labels| return labels.next()).expect("ラベルを持つはず").offset();
  }

  /// offset `offset` から 1 バイトの `\image` の位置（ソース 0）
  fn site(offset: u32) -> SourceLocation {
    return SourceLocation {
      source_id: SourceId::new(0),
      span: Span::new(offset, offset + 1),
    };
  }

  /// `uses[i]` を offset `i` の `\image` が書いた `page` とする読込要求を組み立てる（同じ `page` の重複可）
  fn pdf_request(path: &str, format: ImageFormat, uses: &[Option<u32>]) -> ImageRequest {
    let mut pages: BTreeMap<Option<u32>, Vec<SourceLocation>> = BTreeMap::new();
    for (offset, &page) in (0u32..).zip(uses) {
      pages.entry(page).or_default().push(site(offset));
    }
    return ImageRequest {
      path: ProjectPath::new(path),
      format,
      pages,
    };
  }

  /// `tests/image/` の PDF fixture を `/project/<name>` に登録した資源と、その要求を読む
  fn load_pdf(
    name: &str,
    uses: &[Option<u32>],
  ) -> Result<(ImageResources, Vec<TypesetWarning>), Failures<TypesetError>> {
    let path = format!("/project/{name}");
    let source = MemoryProjectSource::new().with_bytes(&path, read_image_fixture(name));
    return load_image_resources(&source, &[pdf_request(&path, ImageFormat::Pdf, uses)], &svg_parser());
  }

  #[test]
  fn load_image_resources_dedupes_omitted_and_first_page() {
    // 1 ページの PDF を page 省略と page=1 で参照しても同じページなので、自然寸法は 1 件にまとまる
    let (resources, warnings) = load_pdf("vector1.pdf", &[None, Some(1)]).expect("1 ページの PDF は読めるはず");

    let drawables = resources.into_drawables();
    let keys: Vec<_> = drawables.iter().map(|(path, page_index, _)| return (path.to_string(), *page_index)).collect();
    assert_eq!(keys, vec![("/project/vector1.pdf".to_string(), Some(0))]);
    assert!(warnings.is_empty());
  }

  #[test]
  fn inspect_reports_every_bad_image_of_one_file() {
    // offset 0 と 3 が page を省略、offset 2 がページ数を超える。page の昇順 → 文書順に並ぶ
    let result = load_pdf("vector2.pdf", &[None, Some(2), Some(9), None]);

    let Err(failures) = result else {
      panic!("ページ指定の誤りを期待");
    };
    let errors: Vec<_> = failures.into_iter().collect();
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(matches!(errors[0], TypesetError::PdfPageRequired { page_count: 2, .. }), "{errors:?}");
    assert!(matches!(errors[1], TypesetError::PdfPageRequired { page_count: 2, .. }), "{errors:?}");
    assert!(
      matches!(
        errors[2],
        TypesetError::PdfPageOutOfRange {
          page: 9,
          page_count: 2,
          ..
        }
      ),
      "{errors:?}"
    );
    let offsets: Vec<_> = errors.iter().map(|error| return label_offset(error)).collect();
    assert_eq!(offsets, [0, 3, 2]);
    assert!(errors.iter().all(|error| return error.source_id() == Some(SourceId::new(0))), "{errors:?}");
  }

  #[test]
  fn reports_only_the_image_that_omits_page() {
    let result = load_pdf("vector2.pdf", &[Some(1), None]);

    let Err(failures) = result else {
      panic!("page を省略した図の誤りを期待");
    };
    let errors: Vec<_> = failures.into_iter().collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(matches!(errors[0], TypesetError::PdfPageRequired { .. }), "{errors:?}");
    assert_eq!(label_offset(&errors[0]), 1);
  }

  #[test]
  fn load_image_resources_warns_about_annotations_per_image() {
    let (_, warnings) = load_pdf("annotated.pdf", &[None, Some(1)]).expect("注釈付きの PDF も読めるはず");

    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
      warnings
        .iter()
        .all(|warning| return matches!(warning, TypesetWarning::PdfAnnotationsDropped { page: 1, .. })),
      "{warnings:?}"
    );
    let offsets: Vec<_> = warnings.iter().map(|warning| return label_offset(warning)).collect();
    assert_eq!(offsets, [0, 1]);
    assert!(warnings.iter().all(|warning| return warning.source_id() == Some(SourceId::new(0))), "{warnings:?}");
  }

  #[test]
  fn load_image_resources_keys_pdf_pages_by_index() {
    let (resources, _) = load_pdf("vector2.pdf", &[Some(1), Some(2)]).expect("2 ページとも選べるはず");

    let path = ProjectPath::new("/project/vector2.pdf");
    assert_eq!(resources.natural_size(&path, Some(0)), NaturalSize::new(300.0, 150.0));
    assert_eq!(resources.natural_size(&path, Some(1)), NaturalSize::new(90.0, 110.0));
  }

  #[test]
  fn load_image_resources_reads_through_project_source() {
    let png_bytes = read_image_fixture("testimage5.png");
    let expected_len = png_bytes.len();
    let source = MemoryProjectSource::new().with_bytes("/project/testimage5.png", png_bytes);
    let paths = vec![request("/project/testimage5.png", ImageFormat::Png)];

    let (resources, _) = load_image_resources(&source, &paths, &svg_parser()).expect("メモリ上の fixture を読めるはず");

    let natural = resources.natural_size(&ProjectPath::new("/project/testimage5.png"), None);
    assert_eq!(natural, NaturalSize::new(756.0, 1008.0), "自然寸法は fixture 実寸と一致するはず");
    let drawables = resources.into_drawables();
    assert_eq!(drawables.len(), 1);
    let (path, page_index, asset) = &drawables[0];
    assert_eq!(path, &ProjectPath::new("/project/testimage5.png"));
    assert_eq!(*page_index, None);
    assert_eq!(asset.format, ImageFormat::Png);
    assert_eq!(asset.bytes.len(), expected_len, "読み込んだバイト数は登録した fixture のバイト数と一致するはず");
  }

  #[test]
  fn load_image_resources_reads_each_format_by_its_own_reader() {
    let source = MemoryProjectSource::new()
      .with_bytes("/project/a.png", read_image_fixture("testimage5.png"))
      .with_bytes("/project/b.jpg", read_image_fixture("testimage1.jpg"))
      .with_bytes("/project/c.svg", read_image_fixture("testimage6.svg"));
    let requests = vec![
      request("/project/a.png", ImageFormat::Png),
      request("/project/b.jpg", ImageFormat::Jpeg),
      request("/project/c.svg", ImageFormat::Svg),
    ];

    let (resources, _) = load_image_resources(&source, &requests, &svg_parser()).expect("3 形式とも読めるはず");

    assert_eq!(resources.natural_size(&ProjectPath::new("/project/a.png"), None), NaturalSize::new(756.0, 1008.0));
    assert_eq!(resources.natural_size(&ProjectPath::new("/project/b.jpg"), None), NaturalSize::new(1252.0, 830.0));
    assert_eq!(resources.natural_size(&ProjectPath::new("/project/c.svg"), None), NaturalSize::new(200.0, 120.0));
    let formats: Vec<_> = resources.into_drawables().into_iter().map(|(_, _, asset)| return asset.format).collect();
    assert_eq!(formats, [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Svg]);
  }

  #[test]
  fn load_image_resources_wraps_missing_path_as_read_image_error() {
    let source = MemoryProjectSource::new();
    let paths = vec![request("/project/does-not-exist.png", ImageFormat::Png)];

    let result = load_image_resources(&source, &paths, &svg_parser());

    let Err(failures) = result else {
      panic!("読込エラーを期待");
    };
    let TypesetError::ReadImage { source, .. } = failures.first() else {
      panic!("ReadImage を期待");
    };
    assert!(matches!(source, ProjectSourceError::NotFound), "未登録パスは NotFound になるはず: {source:?}");
    assert_eq!(failures.first().source_id(), None, "ファイル単位の失敗は位置を持たないはず");
  }

  #[test]
  #[should_panic(
    expected = "every image to draw is collected by collect_image_requests from the Figure nodes of the same HIR"
  )]
  fn resolve_image_size_panics_when_path_is_absent_from_resources() {
    // `collect_image_requests` が `Figure` を取りこぼしたのと同じ状態を作る
    let (resources, _) =
      load_image_resources(&MemoryProjectSource::new(), &[], &svg_parser()).expect("画像 0 件なら成功するはず");

    let _ = resolve_image_size(
      &resources,
      &ProjectPath::new("/project/never-loaded.png"),
      None,
      None,
      None,
      Length::pt(400.0),
    );
  }

  #[test]
  fn fit_image_size_uses_specified_values_when_both_given() {
    let natural = NaturalSize::new(800.0, 600.0).expect("正の有限値");
    let (w, h) = fit_image_size(Some(80.0), Some(60.0), natural, 400.0);
    assert!((w - 80.0).abs() < 1e-4);
    assert!((h - 60.0).abs() < 1e-4);
  }

  #[test]
  fn fit_image_size_infers_height_from_aspect_when_only_width_given() {
    let natural = NaturalSize::new(800.0, 600.0).expect("正の有限値");
    let (w, h) = fit_image_size(Some(80.0), None, natural, 400.0);
    assert!((w - 80.0).abs() < 1e-4);
    assert!((h - 60.0).abs() < 1e-4);
  }

  #[test]
  fn fit_image_size_infers_width_from_aspect_when_only_height_given() {
    let natural = NaturalSize::new(800.0, 600.0).expect("正の有限値");
    let (w, h) = fit_image_size(None, Some(60.0), natural, 400.0);
    assert!((w - 80.0).abs() < 1e-4);
    assert!((h - 60.0).abs() < 1e-4);
  }

  #[test]
  fn fit_image_size_fits_to_column_when_both_omitted() {
    let natural = NaturalSize::new(800.0, 600.0).expect("正の有限値");
    let (w, h) = fit_image_size(None, None, natural, 400.0);
    assert!((w - 400.0).abs() < 1e-4);
    assert!((h - 300.0).abs() < 1e-4);
  }
}
