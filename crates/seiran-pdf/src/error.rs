//! PDF 描画時のエラーを定義する。
//!
//! 持つのは有効な [`Publication`](seiran_compiler::Publication) を渡されてもなお backend が
//! 失敗しうるものだけ。描画命令の値そのものの破損（ページサイズが 0、矩形の幅が負、資源に無い
//! 画像を指す等）は `Publication` のコンストラクタが構築時に弾くので、ここには無い。

use krilla::error::KrillaError;
use miette::Diagnostic;
use seiran_compiler::FontFace;
use thiserror::Error;

/// PDF 描画中に発生するエラー。
#[derive(Debug, Error, Diagnostic)]
pub enum PdfRenderError {
  /// krilla フォントの生成に失敗しました。
  #[error("failed to build a krilla font for `{face}`")]
  #[diagnostic(
    code(pdf::font_creation),
    help("the rendering backend could not embed this font in the PDF; check whether another font file can be output")
  )]
  FontCreation {
    /// 実体（フォント種別 × 候補）。
    face: FontFace,
  },
  /// SVG のパースに失敗しました。
  ///
  /// compiler が同じバイト列を同じ設定（`PublicationResources::svg_parser`）で検査して通したものだけが渡るので、通常は起きない。
  #[error("failed to parse SVG `{path}`")]
  #[diagnostic(code(pdf::parse_svg), help("check that the SVG file is valid XML / SVG"))]
  ParseSvg {
    /// 画像ファイルのパス。
    path: String,
    /// 元の usvg エラー。
    #[source]
    source: usvg::Error,
  },
  /// PDF 図版のパースに失敗しました。
  ///
  /// compiler が同じバイト列を検査して通したものだけが渡るので、通常は起きない。
  #[error("failed to parse PDF `{path}` ({reason})")]
  #[diagnostic(code(pdf::parse_pdf), help("check that the PDF file is not corrupted"))]
  ParsePdf {
    /// 画像ファイルのパス。
    path: String,
    /// hayro が報告した失敗（`Debug` 表現）。
    reason: String,
  },
  /// SVG のレンダリングに失敗しました。
  #[error("failed to render SVG `{path}`")]
  #[diagnostic(
    code(pdf::draw_svg),
    help("krilla-svg could not finish drawing the SVG; check the content of the SVG")
  )]
  DrawSvg {
    /// 画像ファイルのパス。
    path: String,
  },
  /// 画像のデコードに失敗しました。
  ///
  /// 組版段は寸法ヘッダしか読まないため、ヘッダは妥当でも本体が壊れた画像はここで初めて分かる。本体のデコードは
  /// krilla が文書の最終化まで遅らせるので、その失敗もここへ戻す。
  #[error("failed to decode image `{path}` ({reason})")]
  #[diagnostic(code(pdf::decode_image), help("check that the image file is not corrupted"))]
  DecodeImage {
    /// 画像ファイルのパス（SVG に埋め込んだ画像では参照元の SVG のパス）。
    path: String,
    /// krilla が返したメッセージ。
    reason: String,
  },
  /// ラスタ画像のダウンサンプリング時の処理（デコード / リサイズ / 再エンコード）に失敗しました。
  #[error("failed to resize image `{path}`")]
  #[diagnostic(
    code(pdf::resize_image),
    help("check that the source image is not corrupted, or disable resizing with `\\image[downsample=false]`")
  )]
  ResizeImage {
    /// 画像ファイルのパス。
    path: String,
    /// 元の image クレートのエラー。
    #[source]
    source: image::ImageError,
  },
  /// PDF の最終化に失敗しました。
  #[error("failed to finalize the PDF: {source}")]
  #[diagnostic(code(pdf::finalize_document), help("krilla could not write the PDF"))]
  FinalizeDocument {
    /// 元の生成エラー。
    #[source]
    source: KrillaError,
  },
}
