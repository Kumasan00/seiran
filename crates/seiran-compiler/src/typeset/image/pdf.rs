//! PDF 図版の読込とページの選択 — hayro-syntax の使用はこの module に閉じる。
//!
//! 開く時点で暗号化（空パスワードで開けるものだけ受理）・版（PDF 2.0 は拒否）・ページ数（0 は拒否）を
//! 検査し、選んだページの自然寸法と注釈の有無を返す。版をここで拒否するので、描画側（krilla）の
//! 版の不一致エラーには到達しない。
//!
//! 自然寸法は hayro の `render_dimensions()`（`CropBox` と `MediaBox` の共通部分に `/Rotate` を適用し、
//! 1pt 未満の辺を 1pt にした寸法。pt）で、krilla の `draw_pdf_page` が拡大率の基準に読む値そのもの。辺が
//! 1/4096pt 以下のページは hayro が面積 0 とみなして A4 寸法へ差し替えるので、先に拒否する。1pt 未満の辺は
//! 1pt を基準に描かれるので、図の矩形の一部にだけ中身が載る。

use std::sync::Arc;

use hayro_syntax::{
  DecryptionError, LoadPdfError, Pdf, PdfVersion,
  object::{Array, Object, dict::keys::ANNOTS},
  page::Page,
};
use miette::SourceSpan;

use crate::{
  document::SourceLocation,
  typeset::{error::TypesetError, image::natural_size::NaturalSize},
};

/// hayro が面積 0 とみなして A4 寸法へ差し替える辺の上限（pt）。hayro-syntax の `base_dimensions` の判定と
/// 同じ値で、同じく f32 へ落としてから以下かを比べる。
const NEARLY_ZERO_EDGE: f32 = 1.0 / 4096.0;

/// 開いた PDF（版・暗号化・ページ数の検査を通ったもの）。
pub(super) struct PdfFile {
  /// hayro が解析した文書（ページが 1 枚以上ある）
  pdf: Pdf,
}

/// 選んだページについて組版が使う事実。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PdfPage {
  /// 描画の拡大率の基準と同じ寸法（pt。hayro の `render_dimensions()`）
  pub(super) natural_size: NaturalSize,
  /// ページが注釈（`/Annots` の空でない配列）を持つか
  pub(super) has_annotations: bool,
}

/// PDF のバイト列を開き、取り込める文書か検査する。`path` はエラーメッセージにのみ使う。
///
/// # Errors
///
/// 読めない・パスワードが要る / 未対応の暗号化・暗号化情報が壊れている・PDF 2.0・ページが無い場合に [`TypesetError`] を返す。
pub(super) fn open(path: &str, bytes: &Arc<[u8]>) -> Result<PdfFile, TypesetError> {
  // `Arc<[u8]>` を 1 段包むと hayro の `PdfData` が受け取る Sized な `AsRef<[u8]>` になり、バイト列を複製しない
  let pdf = Pdf::new(Arc::new(Arc::clone(bytes))).map_err(|error| {
    return match error {
      LoadPdfError::Decryption(decryption) => match decryption {
        DecryptionError::PasswordProtected => TypesetError::EncryptedPdf {
          path: path.to_string(),
          reason: "a password is required",
        },
        DecryptionError::UnsupportedAlgorithm => TypesetError::EncryptedPdf {
          path: path.to_string(),
          reason: "unsupported encryption method",
        },
        DecryptionError::InvalidEncryption | DecryptionError::MissingIDEntry => TypesetError::CorruptPdfEncryption {
          path: path.to_string(),
        },
      },
      // hayro はこれ以上の理由を報告しない
      LoadPdfError::Invalid => TypesetError::ParsePdf {
        path: path.to_string(),
      },
    };
  })?;
  if pdf.version() == PdfVersion::Pdf20 {
    return Err(TypesetError::UnsupportedPdfVersion {
      path: path.to_string(),
    });
  }
  if pdf.pages().is_empty() {
    return Err(TypesetError::EmptyPdf {
      path: path.to_string(),
    });
  }
  return Ok(PdfFile { pdf });
}

impl PdfFile {
  /// `site` の `\image` がソースに書いた `page`（1 始まり。省略は `None`）のページを選び、その事実を返す。
  ///
  /// # Errors
  ///
  /// 2 ページ以上で省略された・ページ数を超えた・表示範囲の面積が 0 の場合に、`site` を指す [`TypesetError`] を返す。
  pub(super) fn page(&self, path: &str, page: Option<u32>, site: SourceLocation) -> Result<PdfPage, TypesetError> {
    let source_id = site.source_id;
    let span = SourceSpan::from(site.span.at_start());
    let pages = self.pdf.pages();
    let page_count = pages.len();
    if page.is_none() && page_count >= 2 {
      return Err(TypesetError::PdfPageRequired {
        path: path.to_string(),
        page_count,
        source_id,
        span,
      });
    }
    // `page` は frontend が正整数だけを通す（`opt_args::positive_int`）ので 1 を引いても負にならない
    let number = page.unwrap_or(1);
    let Some(selected) = pages.get(number as usize - 1) else {
      return Err(TypesetError::PdfPageOutOfRange {
        path: path.to_string(),
        page: number,
        page_count,
        source_id,
        span,
      });
    };
    let natural_size = displayed_size(selected).ok_or_else(|| {
      return TypesetError::EmptyPdfPage {
        path: path.to_string(),
        page: number,
        source_id,
        span,
      };
    })?;
    return Ok(PdfPage {
      natural_size,
      has_annotations: has_annotations(selected),
    });
  }
}

/// 描画側（krilla の `draw_pdf_page`）が拡大率の基準に読む `render_dimensions()`。表示範囲
/// （`CropBox` ∩ `MediaBox`）の辺のどちらかが hayro のほぼ 0 以下なら `None`。
#[expect(
  clippy::cast_possible_truncation,
  reason = "hayro も表示範囲の辺を f32 へ落としてからほぼ 0 かを比べる"
)]
#[expect(
  clippy::unwrap_in_result,
  reason = "panic し得ない: ほぼ 0 を除いた後の render_dimensions は辺を max(1.0) で 1 以上にし、hayro の数値構文は指数を持たないので辺は有限"
)]
fn displayed_size(page: &Page<'_>) -> Option<NaturalSize> {
  let visible = page.intersected_crop_box();
  if visible.width() as f32 <= NEARLY_ZERO_EDGE || visible.height() as f32 <= NEARLY_ZERO_EDGE {
    return None;
  }
  let (width, height) = page.render_dimensions();
  return Some(NaturalSize::new(width, height).expect(
    "render_dimensions turns a nearly-zero side into a finite value of at least 1pt, so the natural size check passes",
  ));
}

/// ページ辞書の `/Annots` が空でない配列か。
fn has_annotations(page: &Page<'_>) -> bool {
  return page
    .raw()
    .get::<Array<'_>>(ANNOTS)
    .is_some_and(|annots| return annots.iter::<Object<'_>>().next().is_some());
}

#[cfg(test)]
mod tests {
  use std::{path::Path, sync::Arc};

  use hayro_syntax::page::A4;

  use super::{PdfFile, open};
  use crate::{
    document::SourceLocation,
    source::{SourceId, Span},
    typeset::{error::TypesetError, image::natural_size::NaturalSize},
  };

  /// テストの `\image` の位置（ここのテストは位置を読まない）
  fn site() -> SourceLocation {
    return SourceLocation {
      source_id: SourceId::new(0),
      span: Span::DUMMY,
    };
  }

  /// リポジトリ直下の `tests/image/` にある PDF fixture のバイト列を読む。
  fn fixture_bytes(name: &str) -> Arc<[u8]> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/image").join(name);
    return std::fs::read(&path)
      .unwrap_or_else(|error| panic!("fixture を読めるはず: {path:?}: {error}"))
      .into();
  }

  /// PDF fixture を開く。
  fn fixture(name: &str) -> Result<PdfFile, TypesetError> { return open(name, &fixture_bytes(name)); }

  /// 開けるはずの fixture を開く。
  fn opened(name: &str) -> PdfFile {
    return fixture(name).unwrap_or_else(|error| panic!("{name} は開けるはず: {error:?}"));
  }

  /// 選べるはずのページの自然寸法。
  fn size(name: &str, page: Option<u32>) -> NaturalSize {
    return opened(name)
      .page(name, page, site())
      .unwrap_or_else(|error| panic!("{name} {page:?}: {error:?}"))
      .natural_size;
  }

  #[test]
  fn open_accepts_single_page_vector_pdf() {
    let page = opened("vector1.pdf").page("vector1.pdf", None, site()).expect("1 ページなら page を省略できるはず");

    assert_eq!(page.natural_size, NaturalSize::new(200.0, 120.0).unwrap());
    assert!(!page.has_annotations);
  }

  #[test]
  fn open_accepts_pdf_encrypted_with_empty_user_password() {
    assert_eq!(size("encrypted_owner_only.pdf", None), NaturalSize::new(200.0, 120.0).unwrap());
  }

  #[test]
  fn open_accepts_pdf_1_4() {
    assert_eq!(size("vector1_pdf14.pdf", None), NaturalSize::new(200.0, 120.0).unwrap());
  }

  #[test]
  fn natural_size_intersects_crop_and_media_then_rotates() {
    // p2: MediaBox [0 0 200 100] ∩ CropBox [-50 10 110 160] = 110×90、/Rotate 90 で 90×110
    assert_eq!(size("vector2.pdf", Some(2)), NaturalSize::new(90.0, 110.0).unwrap());
    assert_eq!(size("vector2.pdf", Some(1)), NaturalSize::new(300.0, 150.0).unwrap());
  }

  #[test]
  fn page_requires_explicit_number_on_multi_page_pdf() {
    let result = opened("vector2.pdf").page("vector2.pdf", None, site());

    assert!(matches!(result, Err(TypesetError::PdfPageRequired { page_count: 2, .. })), "{result:?}");
  }

  #[test]
  fn page_beyond_count_reports_page_count() {
    let result = opened("vector2.pdf").page("vector2.pdf", Some(3), site());

    assert!(
      matches!(
        result,
        Err(TypesetError::PdfPageOutOfRange {
          page: 3,
          page_count: 2,
          ..
        })
      ),
      "{result:?}"
    );
  }

  #[test]
  fn page_one_is_accepted_on_single_page_pdf() {
    assert_eq!(size("vector1.pdf", Some(1)), NaturalSize::new(200.0, 120.0).unwrap());
  }

  #[test]
  fn zero_area_page_is_rejected() {
    let result = opened("zero_area.pdf").page("zero_area.pdf", None, site());

    assert!(matches!(result, Err(TypesetError::EmptyPdfPage { page: 1, .. })), "{result:?}");
  }

  #[test]
  #[expect(
    clippy::cast_possible_truncation,
    reason = "hayro の A4 定数は f64 で、render_dimensions の f32 と比べる"
  )]
  fn edge_at_hayro_threshold_is_rejected() {
    let file = opened("subpoint_edges.pdf");

    let result = file.page("subpoint_edges.pdf", Some(1), site());

    assert!(matches!(result, Err(TypesetError::EmptyPdfPage { page: 1, .. })), "{result:?}");
    // 複製したしきい値と hayro の判定が一致していること（hayro を上げてずれたらここで落ちる）
    assert_eq!(file.pdf.pages()[0].render_dimensions(), (A4.width() as f32, A4.height() as f32));
  }

  #[test]
  fn edge_just_above_threshold_uses_one_point_basis() {
    assert_eq!(size("subpoint_edges.pdf", Some(2)), NaturalSize::new(200.0, 1.0).unwrap());
  }

  #[test]
  fn subpoint_edge_uses_one_point_basis() {
    assert_eq!(size("subpoint_edges.pdf", Some(3)), NaturalSize::new(200.0, 1.0).unwrap());
  }

  #[test]
  fn subpoint_edge_rotated_swaps_basis() {
    assert_eq!(size("subpoint_edges.pdf", Some(4)), NaturalSize::new(300.0, 1.0).unwrap());
  }

  #[test]
  fn annotations_are_detected() {
    let page = opened("annotated.pdf").page("annotated.pdf", None, site()).expect("注釈付きのページも選べるはず");

    assert!(page.has_annotations);
  }

  #[test]
  fn open_rejects_password_protected_pdf() {
    let result = fixture("encrypted_user.pdf");

    assert!(
      matches!(
        result,
        Err(TypesetError::EncryptedPdf {
          reason: "a password is required",
          ..
        })
      ),
      "{:?}",
      result.err()
    );
  }

  #[test]
  fn open_rejects_unsupported_encryption() {
    let result = fixture("encrypted_unsupported.pdf");

    assert!(
      matches!(
        result,
        Err(TypesetError::EncryptedPdf {
          reason: "unsupported encryption method",
          ..
        })
      ),
      "{:?}",
      result.err()
    );
  }

  #[test]
  fn open_rejects_corrupt_encryption() {
    let result = fixture("encrypted_corrupt.pdf");

    assert!(matches!(result, Err(TypesetError::CorruptPdfEncryption { .. })), "{:?}", result.err());
  }

  #[test]
  fn open_rejects_pdf_2_0_by_header_and_by_catalog() {
    for name in ["pdf20_header.pdf", "pdf20_catalog.pdf"] {
      let result = fixture(name);

      assert!(matches!(result, Err(TypesetError::UnsupportedPdfVersion { .. })), "{name}: {:?}", result.err());
    }
  }

  #[test]
  fn open_rejects_pdf_without_pages() {
    let result = fixture("no_pages.pdf");

    assert!(matches!(result, Err(TypesetError::EmptyPdf { .. })), "{:?}", result.err());
  }

  #[test]
  fn open_rejects_non_pdf_bytes() {
    let result = fixture("png_bytes.pdf");

    assert!(matches!(result, Err(TypesetError::ParsePdf { .. })), "{:?}", result.err());
  }
}
