//! 描画直前の確定済み中間表現 [`Publication`] — compile の成果物。
//!
//! 座標は pt 単位の `f32`、描画順は配列順で確定している。描画バックエンド（`seiran-pdf` / krilla）の
//! ハンドルは含まず、フォント・画像は生バイト列と構築設定のまま持つ。
//!
//! 描画契約の値型 — シェーピング結果 [`GlyphRun`] / [`Glyph`]、フォント計測値 [`FontMetrics`]、フォント
//! 構築設定 [`FontFaceConfig`] — は子 module（`glyph` / `font`）が持つ。画像形式は HIR の語彙
//! （[`crate::document::ImageFormat`]）をそのまま載せる。SVG のパース設定 [`SvgParser`]（SVG 内の文字を全実体の
//! フォントで組む規則）は子 module `svg` が持ち、[`PublicationResources::svg_parser`] で組版段と描画側へ同じ値を渡す。
//!
//! 文書を組み立てる型（[`Publication`] / [`PublicationPage`] / [`PublicationResources`]）と、
//! 不変条件を持つ値（[`PublicationRect`] / [`ImageRef`]）はフィールドを非公開にし、構築経路を検証付きの `pub(crate)`
//! コンストラクタへ限定してある。

mod font;
mod glyph;
mod svg;

use std::{
  fmt::{self, Debug, Formatter},
  sync::Arc,
};

pub use font::{FontFaceConfig, FontMetrics};
pub use glyph::{Glyph, GlyphRun};
pub use svg::SvgParser;

use crate::{
  document::ImageFormat,
  project::{FaceMap, FontFace},
};

/// 座標と描画順が確定した文書。
#[derive(Debug, Clone, PartialEq)]
pub struct Publication {
  /// 確定ページ列（文書順）
  pages: Vec<PublicationPage>,
  /// PDF しおりのフラット列。出力しない場合は `None`
  outline: Option<Vec<PublicationOutlineEntry>>,
  /// PDF メタデータ（`config.document` から前倒し解決済み）
  metadata: PublicationMetadata,
  /// 描画に必要なフォント・画像資源
  resources: PublicationResources,
}

impl Publication {
  /// 確定ページ列・しおり・メタデータ・描画資源から [`Publication`] を構築する。
  ///
  /// 内部リンクとしおりの到達先が実在するページを指していなければ `None` を返す。
  pub(crate) fn new(
    pages: Vec<PublicationPage>,
    outline: Option<Vec<PublicationOutlineEntry>>,
    metadata: PublicationMetadata,
    resources: PublicationResources,
  ) -> Option<Self> {
    let page_count = pages.len();
    let links_resolve = pages.iter().flat_map(|page| return &page.links).all(|link| {
      return match &link.target {
        PublicationLinkTarget::Internal(dest) => dest.page_index < page_count,
        PublicationLinkTarget::External(_) => true,
      };
    });
    if !links_resolve {
      return None;
    }
    if let Some(entries) = &outline
      && !entries.iter().all(|entry| return entry.dest.page_index < page_count)
    {
      return None;
    }
    return Some(Publication {
      pages,
      outline,
      metadata,
      resources,
    });
  }

  /// 確定ページ列（文書順）を返す。
  #[must_use]
  pub fn pages(&self) -> &[PublicationPage] { return &self.pages; }

  /// PDF しおりのフラット列を返す。出力しない場合は `None`。
  #[must_use]
  pub fn outline(&self) -> Option<&[PublicationOutlineEntry]> { return self.outline.as_deref(); }

  /// PDF メタデータを返す。
  #[must_use]
  pub fn metadata(&self) -> &PublicationMetadata { return &self.metadata; }

  /// 描画に必要なフォント・画像資源を返す。
  #[must_use]
  pub fn resources(&self) -> &PublicationResources { return &self.resources; }
}

/// 描画に必要なフォント・画像資源（すべて生データ）。
///
/// フォントは全実体（19 種別 × 候補）ぶんが必ず揃う（[`FaceMap`] は全種別を持ち、本文の種別は 1 候補以上・`math` は
/// 1 候補の形を構築時に検査する）。組版に使わなかった候補の資源も持つ。
#[derive(Debug, Clone, PartialEq)]
pub struct PublicationResources {
  /// 実体ごとの描画資源
  fonts: FaceMap<PublicationFont>,
  /// 描画対象の画像（（パス, ページ index）昇順。[`ImageRef`] はこの配列の添字）
  images: Vec<PublicationImage>,
}

impl PublicationResources {
  /// フォント・画像資源から [`PublicationResources`] を構築する。
  ///
  /// `images` は表示順に依存しない決定的な順序（（パス, ページ index）昇順）で渡す。
  ///
  /// # Panics
  ///
  /// `page_index` が「PDF のときだけ `Some`」でない画像があると落ちる — `typeset::emit` は組版段の
  /// `pdf_page_index`（PDF だけにページ index を与える）の値をそのまま載せるので、破れるのは compiler の不具合だけ。
  pub(crate) fn new(fonts: FaceMap<PublicationFont>, images: Vec<PublicationImage>) -> Self {
    for image in &images {
      assert!(
        image.page_index.is_some() == (image.format == ImageFormat::Pdf),
        "page_index belongs only to PDF image resources (emit sets the value of \
         typeset::image::pdf_page_index): {image:?}"
      );
    }
    return PublicationResources { fonts, images };
  }

  /// 指定実体の描画資源を返す。
  ///
  /// # Panics
  ///
  /// [`FontFace`] は crate の外では作れず、[`PublicationResources::faces`] か同じ `Publication` の
  /// [`GlyphRun::face`](crate::GlyphRun::face) から得るので、資源に無い実体は渡らない。
  #[must_use]
  pub fn font(&self, face: FontFace) -> &PublicationFont { return &self.fonts[face]; }

  /// 資源を持つ全実体を、フォント種別の宣言順・種別の中は候補の順に返す。
  pub fn faces(&self) -> impl Iterator<Item = FontFace> + '_ { return self.fonts.faces(); }

  /// 全実体のフォントで SVG を読むパーサを作る（compiler が SVG を検査したのと同じ設定）。
  #[must_use]
  pub fn svg_parser(&self) -> SvgParser { return SvgParser::new(&self.fonts); }

  /// 指定パス（PDF はそのページ index）の画像への参照を返す。保持していないものは `None`。
  pub(crate) fn image_ref(&self, path: &str, page_index: Option<usize>) -> Option<ImageRef> {
    return self
      .images
      .iter()
      .position(|image| return image.path == path && image.page_index == page_index)
      .map(ImageRef);
  }

  /// 参照先の画像を返す。
  ///
  /// # Panics
  ///
  /// [`ImageRef`] の発行経路は [`PublicationResources::image_ref`] だけで、`images` は構築後に
  /// 変更されないため添字は必ず有効。
  #[must_use]
  pub fn image(&self, image_ref: ImageRef) -> &PublicationImage {
    let Some(image) = self.images.get(image_ref.0) else {
      unreachable!("ImageRef holds only indices issued by PublicationResources::image_ref: {image_ref:?}");
    };
    return image;
  }
}

/// 描画対象の画像 1 件（形式判定済みの生バイト列。PDF は選んだ 1 ページ）。
#[derive(Clone, PartialEq, Eq)]
pub struct PublicationImage {
  /// 画像ファイルへのパス（診断メッセージ用）
  pub path: String,
  /// 判定済みの画像形式
  pub format: ImageFormat,
  /// 描画する PDF のページ index（0 始まり）。`format` が [`ImageFormat::Pdf`] のときだけ `Some`
  /// （[`PublicationResources`] の構築時に検査済み）
  pub page_index: Option<usize>,
  /// ファイルの生バイト列（未デコード。同じ PDF の別ページは同じバイト列を共有する）
  pub bytes: Arc<[u8]>,
}

impl Debug for PublicationImage {
  fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
    return formatter
      .debug_struct("PublicationImage")
      .field("path", &self.path)
      .field("format", &self.format)
      .field("page_index", &self.page_index)
      .field("bytes_len", &self.bytes.len())
      .finish();
  }
}

/// [`PublicationResources`] が保持する画像への参照。
///
/// 中身（配列添字）は非公開で、発行経路は [`PublicationResources::image_ref`] だけ。
/// 外部 crate はこの値を作れないので、資源に無い画像を指す描画命令を構築できない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageRef(usize);

/// 1 実体ぶんの描画資源（バイト列 + 構築設定 + 計測値）。
#[derive(Clone, PartialEq)]
pub struct PublicationFont {
  /// フォントファイルのバイト列（同じファイルを指す実体は同一の `Arc` を共有する）
  pub bytes: Arc<[u8]>,
  /// krilla フォント構築に必要な設定（TTC インデックス・バリアブルフォント軸）
  pub face: FontFaceConfig,
  /// 基本メトリクス（フォントユニット系）
  pub metrics: FontMetrics,
}

impl PublicationFont {
  /// バイト列を複製せず、krilla の `Data` と fontdb の `Source::Binary` が受け取る共有ハンドルにする。
  #[must_use]
  pub fn shared_bytes(&self) -> Arc<dyn AsRef<[u8]> + Send + Sync> {
    // `Arc<[u8]>` を 1 段包むと `dyn AsRef<[u8]>` へ unsize できる Sized な `AsRef<[u8]>` になる
    return Arc::new(Arc::clone(&self.bytes));
  }
}

impl Debug for PublicationFont {
  fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
    return formatter
      .debug_struct("PublicationFont")
      .field("bytes_len", &self.bytes.len())
      .field("face", &self.face)
      .field("metrics", &self.metrics)
      .finish();
  }
}

/// 解決済みの PDF メタデータ。
///
/// `title` は `document.title` を優先し、未設定なら `output.name` にフォールバック済み。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationMetadata {
  /// 文書タイトル
  pub title: String,
  /// 著者名
  pub author: Option<String>,
  /// 主題
  pub subject: Option<String>,
  /// 文書全体の言語（BCP 47）
  pub language: Option<String>,
  /// キーワード
  pub keywords: Option<Vec<String>>,
}

/// 1 ページぶんの確定描画データ
#[derive(Debug, Clone, PartialEq)]
pub struct PublicationPage {
  /// ページ全体の矩形（左上原点）
  page_box: PublicationRect,
  /// 背面から前面への描画順（配列順がそのまま描画順）
  ops: Vec<PaintOp>,
  /// このページのクリック可能なリンク領域（解決済み。到達先の見つからない内部リンクは含まない）
  links: Vec<PublicationLink>,
}

impl PublicationPage {
  /// ページ矩形・描画命令・リンク領域から [`PublicationPage`] を構築する。
  ///
  /// 次のいずれかを満たさない場合は `None` を返す（krilla が `Size::from_wh` で 0 も拒否するため、
  /// [`PublicationRect`] の非負より強い「正」をここで要求する）:
  ///
  /// - ページ矩形の幅・高さが正
  /// - [`PaintOp::DrawImage`] の描画矩形の幅・高さが正
  pub(crate) fn new(page_box: PublicationRect, ops: Vec<PaintOp>, links: Vec<PublicationLink>) -> Option<Self> {
    if !is_positive_size(page_box) {
      return None;
    }
    let image_rects_positive = ops.iter().all(|op| {
      return match op {
        PaintOp::DrawImage { rect, .. } => is_positive_size(*rect),
        PaintOp::DrawGlyphRun { .. } | PaintOp::FillRect { .. } => true,
      };
    });
    if !image_rects_positive {
      return None;
    }
    return Some(PublicationPage {
      page_box,
      ops,
      links,
    });
  }

  /// ページ全体の矩形（左上原点）を返す。
  #[must_use]
  pub fn page_box(&self) -> PublicationRect { return self.page_box; }

  /// 背面から前面への描画命令列を返す。
  #[must_use]
  pub fn ops(&self) -> &[PaintOp] { return &self.ops; }

  /// このページのクリック可能なリンク領域を返す。
  #[must_use]
  pub fn links(&self) -> &[PublicationLink] { return &self.links; }
}

/// 矩形の幅・高さがともに正かを返す（krilla の `Size::from_wh` の受け入れ条件）。
fn is_positive_size(rect: PublicationRect) -> bool { return rect.width > 0.0 && rect.height > 0.0; }

/// 描画命令。
#[derive(Debug, Clone, PartialEq)]
pub enum PaintOp {
  /// シェーピング済みグリフ列の描画
  DrawGlyphRun {
    /// 描画原点（ページ左上基準、ベースライン位置）
    origin: PublicationPoint,
    /// シェーピング結果
    run: GlyphRun,
  },
  /// 画像の描画
  DrawImage {
    /// 描画する画像（[`PublicationResources`] の画像を指す）
    image: ImageRef,
    /// 描画矩形（幅・高さは正）
    rect: PublicationRect,
    /// ラスタ画像のダウンサンプリング上限 DPI（`None` はリサイズなし）
    target_dpi: Option<u32>,
  },
  /// 塗りつぶし矩形（罫線・背景の両方をこれで表す）
  FillRect {
    /// 矩形
    rect: PublicationRect,
    /// 塗り色（RGB）。`None` は既定色（黒）
    color: Option<[u8; 3]>,
  },
}

/// ページ左上原点、右向き・下向きを正とする点（単位: pt）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PublicationPoint {
  /// 水平座標（pt）
  pub x: f32,
  /// 垂直座標（pt）
  pub y: f32,
}

/// ページ左上原点の矩形（左上角 + 幅 + 高さ、単位: pt）。
///
/// 座標が有限で、幅・高さが非負の有限値であることが構築時に保証される（krilla の `Rect::from_xywh` の
/// 受け入れ条件と同じ）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PublicationRect {
  /// 左端の水平座標（pt）
  x: f32,
  /// 上端の垂直座標（pt）
  y: f32,
  /// 幅（pt、非負）
  width: f32,
  /// 高さ（pt、非負）
  height: f32,
}

impl PublicationRect {
  /// 左上角・幅・高さから [`PublicationRect`] を構築する。
  ///
  /// 座標が非有限、または幅・高さが負の場合は `None` を返す。
  pub(crate) fn new(x: f32, y: f32, width: f32, height: f32) -> Option<Self> {
    if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
      return None;
    }
    if width < 0.0 || height < 0.0 {
      return None;
    }
    return Some(PublicationRect {
      x,
      y,
      width,
      height,
    });
  }

  /// 左端の水平座標（pt）を返す。
  #[must_use]
  pub fn x(&self) -> f32 { return self.x; }

  /// 上端の垂直座標（pt）を返す。
  #[must_use]
  pub fn y(&self) -> f32 { return self.y; }

  /// 幅（pt、非負）を返す。
  #[must_use]
  pub fn width(&self) -> f32 { return self.width; }

  /// 高さ（pt、非負）を返す。
  #[must_use]
  pub fn height(&self) -> f32 { return self.height; }
}

/// 解決済みのクリック可能なリンク領域
#[derive(Debug, Clone, PartialEq)]
pub struct PublicationLink {
  /// リンクの行き先
  pub target: PublicationLinkTarget,
  /// クリック可能な矩形
  pub rect: PublicationRect,
}

/// 解決済みのリンク行き先
#[derive(Debug, Clone, PartialEq)]
pub enum PublicationLinkTarget {
  /// 文書内到達先（ページ index + 座標まで解決済み）
  Internal(PublicationDestination),
  /// 外部 URI
  External(String),
}

/// 文書内到達先（ページ index + 点）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PublicationDestination {
  /// 0 起点のページ index
  pub page_index: usize,
  /// ページ内の到達先座標
  pub point: PublicationPoint,
}

/// PDF しおりのフラットなエントリ。
#[derive(Debug, Clone, PartialEq)]
pub struct PublicationOutlineEntry {
  /// 見出しレベルの深さ（`HeadingLevel::depth()`、0 = Part）
  pub depth: u8,
  /// しおりに表示するテキスト
  pub text: String,
  /// ジャンプ先
  pub dest: PublicationDestination,
}

/// テストが描画資源を組み立てるための fixture。
#[cfg(test)]
pub(crate) mod test_support {
  use std::sync::Arc;

  use super::{FontFaceConfig, FontMetrics, PublicationFont, PublicationImage, PublicationResources};
  use crate::project::FaceMap;

  /// 指定した画像だけを持つ描画資源を返す（フォントは全種別 1 候補で、ダミーのバイト列 0 個）。
  pub(crate) fn resources(images: Vec<PublicationImage>) -> PublicationResources {
    let font = PublicationFont {
      bytes: Arc::from(Vec::new()),
      face: FontFaceConfig {
        font_index: 0,
        variation_axes: None,
      },
      metrics: FontMetrics {
        upem: 1000.0,
        ascender: 800.0,
        descender: -200.0,
      },
    };
    let fonts = FaceMap::uniform(&font);
    return PublicationResources::new(fonts, images);
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use super::{
    FontFaceConfig, FontMetrics, ImageFormat, ImageRef, PaintOp, Publication, PublicationDestination, PublicationFont,
    PublicationImage, PublicationLink, PublicationLinkTarget, PublicationMetadata, PublicationOutlineEntry,
    PublicationPage, PublicationPoint, PublicationRect, PublicationResources, test_support::resources,
  };
  use crate::project::{FaceMap, FontFace, FontMap, FontType};

  /// 検証用の最小メタデータを返す。
  fn metadata() -> PublicationMetadata {
    return PublicationMetadata {
      title: "t".to_string(),
      author: None,
      subject: None,
      language: None,
      keywords: None,
    };
  }

  /// A4 相当の正しいページ矩形を返す。
  fn page_box() -> PublicationRect { return PublicationRect::new(0.0, 0.0, 595.0, 842.0).unwrap(); }

  #[test]
  fn rect_new_accepts_only_finite_non_negative_values() {
    assert!(PublicationRect::new(0.0, 0.0, -1.0, 10.0).is_none(), "負の幅は構築できないはず");
    assert!(PublicationRect::new(0.0, 0.0, 10.0, -1.0).is_none(), "負の高さは構築できないはず");
    assert!(PublicationRect::new(f32::NAN, 0.0, 1.0, 1.0).is_none(), "NaN 座標は構築できないはず");
    assert!(PublicationRect::new(0.0, 0.0, f32::INFINITY, 1.0).is_none(), "無限大の幅は構築できないはず");
    assert!(
      PublicationRect::new(0.0, 0.0, 0.0, 0.0).is_some(),
      "0 は krilla の Rect::from_xywh が受け付けるので構築できるはず"
    );
  }

  #[test]
  fn page_new_requires_positive_size_only_for_page_box_and_image_rect() {
    let zero_width_page_box = PublicationRect::new(0.0, 0.0, 0.0, 842.0).unwrap();
    let zero_height_image = vec![PaintOp::DrawImage {
      image: ImageRef(0),
      rect: PublicationRect::new(0.0, 0.0, 10.0, 0.0).unwrap(),
      target_dpi: None,
    }];
    // 太さ 0 の罫線（style.toml が非負を許す）は描画されないだけで不正ではない
    let zero_height_fill = vec![PaintOp::FillRect {
      rect: PublicationRect::new(10.0, 10.0, 100.0, 0.0).unwrap(),
      color: None,
    }];

    let degenerate_page = PublicationPage::new(zero_width_page_box, Vec::new(), Vec::new());
    let degenerate_image = PublicationPage::new(page_box(), zero_height_image, Vec::new());
    let degenerate_fill = PublicationPage::new(page_box(), zero_height_fill, Vec::new());

    assert!(degenerate_page.is_none(), "幅 0 のページ矩形は構築できないはず");
    assert!(degenerate_image.is_none(), "高さ 0 の画像矩形は構築できないはず");
    assert!(degenerate_fill.is_some(), "0 高さの塗りつぶし矩形は許されるはず");
  }

  #[test]
  fn publication_new_rejects_destination_to_missing_page() {
    let missing_page = |page_index| {
      return PublicationDestination {
        page_index,
        point: PublicationPoint { x: 0.0, y: 0.0 },
      };
    };
    let link = PublicationLink {
      target: PublicationLinkTarget::Internal(missing_page(1)),
      rect: PublicationRect::new(0.0, 0.0, 10.0, 10.0).unwrap(),
    };
    let linked_pages = vec![PublicationPage::new(page_box(), Vec::new(), vec![link]).unwrap()];
    let plain_pages = vec![PublicationPage::new(page_box(), Vec::new(), Vec::new()).unwrap()];
    let outline = Some(vec![PublicationOutlineEntry {
      depth: 0,
      text: "見出し".to_string(),
      dest: missing_page(3),
    }]);

    let with_link = Publication::new(linked_pages, None, metadata(), resources(Vec::new()));
    let with_outline = Publication::new(plain_pages, outline, metadata(), resources(Vec::new()));

    assert!(with_link.is_none(), "存在しないページを指す内部リンクは構築できないはず");
    assert!(with_outline.is_none(), "存在しないページを指すしおりは構築できないはず");
  }

  #[test]
  fn resources_return_the_font_of_each_face() {
    let font = |font_index: u32| {
      return PublicationFont {
        bytes: Arc::from(Vec::new()),
        face: FontFaceConfig {
          font_index,
          variation_axes: None,
        },
        metrics: FontMetrics {
          upem: 1000.0,
          ascender: 800.0,
          descender: -200.0,
        },
      };
    };
    let fonts = FaceMap::from_slots(FontMap::from_fn(|font_type| {
      return if font_type == FontType::Serif {
        vec![font(0), font(1)]
      } else {
        vec![font(0)]
      };
    }))
    .expect("本文は 1 候補以上・math は 1 候補なので形は正しいはず");
    let second = FontFace::new(FontType::Serif, 1);

    let resources = PublicationResources::new(fonts, Vec::new());

    assert_eq!(resources.font(second).face.font_index, 1);
    assert!(resources.faces().any(|face| return face == second), "faces() は全実体を列挙するはず");
  }

  #[test]
  fn shared_bytes_shares_the_font_bytes_without_copying() {
    let font = PublicationFont {
      bytes: Arc::from(&b"font"[..]),
      face: FontFaceConfig {
        font_index: 0,
        variation_axes: None,
      },
      metrics: FontMetrics {
        upem: 1000.0,
        ascender: 800.0,
        descender: -200.0,
      },
    };

    let shared = font.shared_bytes();

    assert_eq!(Arc::strong_count(&font.bytes), 2, "共有ハンドルは元のバイト列の参照カウントを増やすだけのはず");
    assert_eq!((*shared).as_ref().as_ptr(), font.bytes.as_ptr(), "共有ハンドルは元のバイト列と同じ領域を指すはず");
  }

  #[test]
  fn image_ref_resolves_only_registered_paths() {
    let resources = resources(vec![PublicationImage {
      path: "a.png".to_string(),
      format: ImageFormat::Png,
      page_index: None,
      bytes: Arc::from(vec![1, 2, 3]),
    }]);

    let registered = resources.image_ref("a.png", None);
    let missing = resources.image_ref("b.png", None);

    assert!(missing.is_none(), "登録していないパスは ImageRef を得られないはず");
    let image = resources.image(registered.expect("登録済みパスは ImageRef を得られるはず"));
    assert_eq!(&*image.bytes, &[1, 2, 3]);
    assert_eq!(image.format, ImageFormat::Png);
  }

  #[test]
  fn image_ref_distinguishes_pages_of_one_pdf() {
    let bytes: Arc<[u8]> = Arc::from(vec![9]);
    let page = |page_index| {
      return PublicationImage {
        path: "a.pdf".to_string(),
        format: ImageFormat::Pdf,
        page_index: Some(page_index),
        bytes: Arc::clone(&bytes),
      };
    };
    let resources = resources(vec![page(0), page(1)]);

    let first = resources.image_ref("a.pdf", Some(0)).expect("1 ページ目は登録済み");
    let second = resources.image_ref("a.pdf", Some(1)).expect("2 ページ目は登録済み");

    assert_ne!(first, second, "同じ PDF の別ページは別の資源");
    assert_eq!(resources.image(second).page_index, Some(1));
    assert!(resources.image_ref("a.pdf", Some(2)).is_none());
  }

  #[test]
  #[should_panic(expected = "page_index belongs only to PDF image resources")]
  fn resources_reject_page_index_on_non_pdf() {
    let _ = resources(vec![PublicationImage {
      path: "a.png".to_string(),
      format: ImageFormat::Png,
      page_index: Some(0),
      bytes: Arc::from(vec![1]),
    }]);
  }

  #[test]
  #[should_panic(expected = "page_index belongs only to PDF image resources")]
  fn resources_reject_pdf_without_page_index() {
    let _ = resources(vec![PublicationImage {
      path: "a.pdf".to_string(),
      format: ImageFormat::Pdf,
      page_index: None,
      bytes: Arc::from(vec![1]),
    }]);
  }
}
