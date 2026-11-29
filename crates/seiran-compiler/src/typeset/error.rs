//! 組版パスのエラー型 [`TypesetError`] と [`ComposeError`]
//!
//! フォント資源の構築・画像資源の読込 / デコード / PDF のページ選択 / 自然寸法の検証・ページ単位脚注採番の非収束で起きる失敗
//! [`TypesetError`] と、`compose` の失敗を運ぶ [`ComposeError`] を持つ。長さの演算の溢れは、組版の内側では要素の
//! 起点だけを運ぶ [`ElementOverflow`] で伝え、`pagination::paginate` が要素の起点から位置を解決して [`DimensionOverflow`] にする（emit の溢れは起点を持たず、`typeset.rs` が位置なしで作る）。

use miette::{Diagnostic, SourceSpan};
use thiserror::Error;

use crate::{
  document::{NodeId, SourceLocation, SourceMap},
  failures::Failures,
  length::MAX_ABS_PT,
  project::ProjectSourceError,
  source::SourceId,
  typeset::{font::FontSystemError, glyph_issues::TextGlyphError},
};

/// [`compose`](fn@crate::typeset::compose) の失敗
///
/// 組版の失敗（`\image` のページの選択の誤りだけが位置を持つ。[`TypesetError::source_id`]）と、字の欠落
/// （[`TextGlyphError::source_id`]）・寸法の溢れ（[`DimensionOverflow::source_id`]）を分けて運ぶ制御フロー型で、表示単位
/// ではない（`miette::Diagnostic` を実装しない）。どの腕も位置を持つものだけに `compiler` がソース本文を添える。
#[derive(Debug)]
pub(crate) enum ComposeError {
  /// フォント資源の構築・画像資源（PDF のページの選択の誤りは `\image` の位置付き）・ページ単位脚注採番の失敗
  Typeset(Failures<TypesetError>),
  /// 文書が使った字のフォントでの欠落（数式フォントの欠落を文書順に、続けて本文の枠の欠落）
  Glyphs(Failures<TextGlyphError>),
  /// 組版で求めた寸法が長さの値域に収まらなかった（溢れた時点で組版を止めるので 1 件）
  Dimension(DimensionOverflow),
}

/// 長さの演算が溢れた要素 — 組版の内側で溢れを運ぶ型
///
/// 位置の解決は `pagination::paginate` がはみ出し警告と同じ `SourceMap` で行う（[`ElementOverflow::locate`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::typeset) struct ElementOverflow {
  /// 溢れた要素。生成物・ページ単位の計算・emit での溢れは `None`
  pub(in crate::typeset) origin: Option<NodeId>,
}

impl ElementOverflow {
  /// 起点の要素を `source_map` で引いて、位置付きの診断にする
  pub(in crate::typeset) fn locate(self, source_map: &SourceMap) -> DimensionOverflow {
    return DimensionOverflow::new(self.origin.map(|origin| return source_map.location(origin)));
  }
}

/// 組版で求めた寸法が、長さの値域に収まりませんでした。
#[derive(Debug, Error, Diagnostic)]
#[error("a dimension computed during typesetting is out of range (its absolute value must be less than {max}pt)", max = MAX_ABS_PT)]
#[diagnostic(
  code(typeset::length::out_of_range),
  help(
    "reduce length arguments (such as `\\space`), the font sizes, line height factors (such as `[text] line_height_factor`) or spacing in style.toml, or the paper size in config.toml"
  )
)]
pub(crate) struct DimensionOverflow {
  /// 溢れた要素が帰属するソース。要素に帰属しない溢れは `None`
  source_id: Option<SourceId>,
  /// 要素の開始位置（`source_id` と同時に `None`）
  #[label("a dimension overflowed while typesetting this element")]
  at: Option<SourceSpan>,
}

impl DimensionOverflow {
  /// 要素の位置 `location`（要素に帰属しない溢れは `None`）から作る。ラベルは開始位置に長さ 0 で置く
  pub(crate) fn new(location: Option<SourceLocation>) -> Self {
    return DimensionOverflow {
      source_id: location.map(|location| return location.source_id),
      at: location.map(|location| return location.span.at_start().into()),
    };
  }

  /// 溢れた要素が帰属するソース。要素に帰属しない溢れは `None`
  pub(crate) fn source_id(&self) -> Option<SourceId> { return self.source_id; }
}

/// 組版パス（画像資源の解決を含む）で起きるエラー型。
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum TypesetError {
  /// フォント資源の構築（`font::FontSystem::load`）の失敗。
  ///
  /// `transparent` でメッセージ・code・help・label・related をすべて内側へ委譲し、
  /// 診断の出方を変えない。
  #[error(transparent)]
  #[diagnostic(transparent)]
  Font(#[from] FontSystemError),

  /// 脚注のページ単位採番が上限回数で収束しないエラー
  ///
  /// 収束しなかったページ列は採用しない。
  #[error("page-based footnote numbering did not converge after {passes} typesetting passes")]
  #[diagnostic(
    code(typeset::footnote::per_page_not_converged),
    help(
      "switch `[footnote]` in style.toml to `numbering = \"continuous\"` (numbering through the whole document), or adjust the amount of body text and the length of footnotes where footnotes cluster at page boundaries"
    )
  )]
  PerPageFootnoteNotConverged {
    /// 打ち切った組版パスの回数
    passes: u32,
  },

  /// 画像ファイルを読み込めませんでした。
  #[error("failed to read image file `{path}`")]
  #[diagnostic(code(typeset::image::read_image), help("check the image file path and read permission"))]
  ReadImage {
    /// 画像ファイルのパス。
    path: String,
    /// 元の読込エラー（低水準 cause）。
    #[source]
    source: ProjectSourceError,
  },

  /// ラスタ画像のデコードに失敗しました。
  #[error("failed to decode image file `{path}`")]
  #[diagnostic(code(typeset::image::decode_image), help("check that the image file is not corrupted"))]
  DecodeImage {
    /// 画像ファイルのパス。
    path: String,
    /// 元の image クレートのエラー。
    #[source]
    source: image::ImageError,
  },

  /// SVG のパースに失敗しました。
  #[error("failed to parse SVG `{path}`")]
  #[diagnostic(code(typeset::image::parse_svg), help("check that the SVG file is valid XML / SVG"))]
  ParseSvg {
    /// 画像ファイルのパス。
    path: String,
    /// 元の usvg エラー。
    #[source]
    source: usvg::Error,
  },

  /// SVG が data URI でない画像（外部のファイル・URL・`#id` など）を参照しています。
  #[error("images in an SVG must be embedded as data URIs: `{path}` (reference: `{href}`)")]
  #[diagnostic(
    code(typeset::image::svg_external_reference),
    help(
      "export the SVG again with images embedded as data URIs (in Inkscape or Illustrator, choose to embed images when exporting); if the reference is not in the SVG file itself, it is inside an SVG embedded as a data URI"
    )
  )]
  SvgExternalReference {
    /// 画像ファイルのパス。
    path: String,
    /// 書かれた参照の字面。
    href: String,
  },

  /// SVG が対応していない形式の画像を data URI で埋め込んでいます。
  #[error("an image embedded in SVG `{path}` has an unsupported type `{mime}`")]
  #[diagnostic(
    code(typeset::image::svg_unsupported_image_type),
    help(
      "embed the image as PNG, JPEG, GIF, WebP or SVG; if the image is not in the SVG file itself, it is inside an SVG embedded as a data URI"
    )
  )]
  SvgUnsupportedImageType {
    /// 画像ファイルのパス。
    path: String,
    /// data URI の MIME 型（`type/subtype`）。
    mime: String,
  },

  /// SVG に data URI で埋め込んだ画像を読めませんでした（base64 を復号できない・中身が壊れている）。
  #[error("failed to read an image embedded in SVG `{path}` as `{mime}`: {reason}")]
  #[diagnostic(
    code(typeset::image::svg_unreadable_image),
    help(
      "the embedded data is broken (invalid base64 or corrupted content); export the SVG again with the image embedded; if the image is not in the SVG file itself, it is inside an SVG embedded as a data URI"
    )
  )]
  SvgUnreadableImage {
    /// 画像ファイルのパス。
    path: String,
    /// data URI の MIME 型（`type/subtype`）。
    mime: String,
    /// 復号・デコーダが報告した理由。
    reason: String,
  },

  /// SVG の `font-family` が設定済みフォントのどれにも一致しませんでした。
  #[error("no font found for text in SVG `{path}` (font-family: {families})")]
  #[diagnostic(
    code(typeset::image::svg_font_not_found),
    help(
      "set `font-family` to a font family name configured in config.toml ({available}) or to `serif` / `sans-serif` / `monospace`"
    )
  )]
  SvgFontNotFound {
    /// 画像ファイルのパス。
    path: String,
    /// 一致しなかった `font-family` のリスト（CSS の綴り）。
    families: String,
    /// 照合できるファミリ名（設定の宣言順、`、` 区切り）。
    available: String,
  },

  /// SVG の文字を、選んだフォントの系統のどの候補でも組めませんでした。
  #[error("no font can set the text in SVG `{path}` ({chars})")]
  #[diagnostic(
    code(typeset::image::svg_missing_glyph),
    help(
      "add a font that has these characters to the candidates of the font type selected by `font-family` (`serif` / `sans-serif` / `monospace`)"
    )
  )]
  SvgMissingGlyph {
    /// 画像ファイルのパス。
    path: String,
    /// 組めなかった字（出現順・重複除去。`「字」(U+XXXX)` を `、` で連結）。
    chars: String,
  },

  /// PDF として読み込めませんでした（破損・別形式のファイル）。
  #[error("failed to read `{path}` as PDF")]
  #[diagnostic(
    code(typeset::image::parse_pdf),
    help("check that the file is not corrupted and is not a file of another format with a .pdf extension")
  )]
  ParsePdf {
    /// 画像ファイルのパス。
    path: String,
  },

  /// パスワードが必要、または未対応の方式で暗号化された PDF です。
  #[error("failed to open encrypted PDF `{path}` ({reason})")]
  #[diagnostic(code(typeset::image::encrypted_pdf), help("remove the encryption and save the file again"))]
  EncryptedPdf {
    /// 画像ファイルのパス。
    path: String,
    /// 開けない理由（日本語。パスワード必須か未対応の方式か）。
    reason: &'static str,
  },

  /// 暗号化辞書が壊れていて復号の準備ができない PDF です。
  #[error("the encryption data of PDF `{path}` is corrupted")]
  #[diagnostic(
    code(typeset::image::corrupt_pdf_encryption),
    help("repair the file, or export the PDF again from the application that created it")
  )]
  CorruptPdfEncryption {
    /// 画像ファイルのパス。
    path: String,
  },

  /// 出力（PDF 1.7）より新しい版の PDF です。
  #[error("PDF 2.0 figures cannot be included: `{path}`")]
  #[diagnostic(
    code(typeset::image::unsupported_pdf_version),
    help("the output is PDF 1.7; export the figure as PDF 1.7 or earlier")
  )]
  UnsupportedPdfVersion {
    /// 画像ファイルのパス。
    path: String,
  },

  /// ページが 1 枚も無い PDF です。
  #[error("PDF `{path}` has no pages")]
  #[diagnostic(code(typeset::image::empty_pdf), help("use a PDF that contains the page to show as the figure"))]
  EmptyPdf {
    /// 画像ファイルのパス。
    path: String,
  },

  /// 2 ページ以上の PDF で `page` が省略されました。
  #[error("`{path}` has {page_count} pages, so the page to use must be specified")]
  #[diagnostic(
    code(typeset::image::pdf_page_required),
    help("specify a page number between 1 and {page_count} with `\\image[page=N]`")
  )]
  PdfPageRequired {
    /// 画像ファイルのパス。
    path: String,
    /// PDF のページ数（2 以上）。
    page_count: usize,
    /// `\image` が帰属するソース
    source_id: SourceId,
    /// `\image` コマンドの開始位置
    #[label("this image")]
    span: SourceSpan,
  },

  /// `page` が PDF のページ数を超えています。
  #[error("`{path}` has no page {page} (the PDF has {})", page_count_phrase(*.page_count))]
  #[diagnostic(code(typeset::image::pdf_page_out_of_range), help("set `page` to at most {page_count}"))]
  PdfPageOutOfRange {
    /// 画像ファイルのパス。
    path: String,
    /// ソースに書かれたページ番号（1 始まり）。
    page: u32,
    /// PDF のページ数。
    page_count: usize,
    /// `\image` が帰属するソース
    source_id: SourceId,
    /// `\image` コマンドの開始位置
    #[label("this image")]
    span: SourceSpan,
  },

  /// 選んだページの表示範囲（`CropBox` と `MediaBox` の共通部分）の辺が 1/4096pt 以下（hayro が面積 0 とみなす）です。
  #[error("page {page} of `{path}` has a visible area of zero")]
  #[diagnostic(
    code(typeset::image::empty_pdf_page),
    help("choose a page whose visible area (the intersection of CropBox and MediaBox) is not empty")
  )]
  EmptyPdfPage {
    /// 画像ファイルのパス。
    path: String,
    /// ページ番号（1 始まり。`page` を省略した 1 ページの PDF では 1）。
    page: u32,
    /// `\image` が帰属するソース
    source_id: SourceId,
    /// `\image` コマンドの開始位置
    #[label("this image")]
    span: SourceSpan,
  },

  /// 画像の自然寸法が不正です（縦横比を算出できません）。
  #[error("invalid natural size of image `{path}` (width={width}, height={height})")]
  #[diagnostic(code(typeset::image::invalid_natural_size), help("check that the image file is not corrupted"))]
  InvalidImageNaturalSize {
    /// 画像ファイルのパス。
    path: String,
    /// 自然幅（ラスタはピクセル、SVG は pt）。
    width: f32,
    /// 自然高さ（ラスタはピクセル、SVG は pt）。
    height: f32,
  },
}

impl TypesetError {
  /// 帰属するソースを返す。`\image` ごとのページの選択の誤りだけが `Some`
  #[must_use]
  pub(crate) fn source_id(&self) -> Option<SourceId> {
    return match self {
      TypesetError::PdfPageRequired { source_id, .. }
      | TypesetError::PdfPageOutOfRange { source_id, .. }
      | TypesetError::EmptyPdfPage { source_id, .. } => Some(*source_id),
      TypesetError::Font(_)
      | TypesetError::PerPageFootnoteNotConverged { .. }
      | TypesetError::ReadImage { .. }
      | TypesetError::DecodeImage { .. }
      | TypesetError::ParseSvg { .. }
      | TypesetError::SvgExternalReference { .. }
      | TypesetError::SvgUnsupportedImageType { .. }
      | TypesetError::SvgUnreadableImage { .. }
      | TypesetError::SvgFontNotFound { .. }
      | TypesetError::SvgMissingGlyph { .. }
      | TypesetError::ParsePdf { .. }
      | TypesetError::EncryptedPdf { .. }
      | TypesetError::CorruptPdfEncryption { .. }
      | TypesetError::UnsupportedPdfVersion { .. }
      | TypesetError::EmptyPdf { .. }
      | TypesetError::InvalidImageNaturalSize { .. } => None,
    };
  }
}

/// ページ数を単複を合わせて `1 page` / `2 pages` の形にする
fn page_count_phrase(page_count: usize) -> String {
  let noun = if page_count == 1 { "page" } else { "pages" };
  return format!("{page_count} {noun}");
}

#[cfg(test)]
mod tests {
  use miette::Diagnostic;

  use super::{DimensionOverflow, TypesetError};
  use crate::source::SourceId;

  #[test]
  fn dimension_overflow_without_origin_has_no_label() {
    let error = DimensionOverflow::new(None);

    assert_eq!(error.source_id(), None);
    assert!(error.labels().is_none_or(|mut labels| return labels.next().is_none()));
    assert_eq!(error.code().map(|code| return code.to_string()), Some("typeset::length::out_of_range".to_string()));
  }

  /// `page_count` ページの PDF に `page` を指定した範囲外の誤り
  fn out_of_range(page: u32, page_count: usize) -> TypesetError {
    return TypesetError::PdfPageOutOfRange {
      path: "x.pdf".to_string(),
      page,
      page_count,
      source_id: SourceId::new(0),
      span: (0, 1).into(),
    };
  }

  #[test]
  fn page_out_of_range_reads_in_the_singular_for_a_one_page_pdf() {
    let error = out_of_range(2, 1);

    assert_eq!(error.to_string(), "`x.pdf` has no page 2 (the PDF has 1 page)");
    assert_eq!(error.help().map(|help| return help.to_string()), Some("set `page` to at most 1".to_string()));
  }

  #[test]
  fn page_out_of_range_reads_in_the_plural_for_a_longer_pdf() {
    let error = out_of_range(5, 2);

    assert_eq!(error.to_string(), "`x.pdf` has no page 5 (the PDF has 2 pages)");
  }
}
