//! 版面の幾何 — `config.toml`（用紙寸法）× `style.toml`（`[page]` の余白・`[columns]`・`[index].column_count`）の
//! 横断バリデーションと、そこから確定する版面 [`PreparedGeometry`] の構築、および
//! ページの物理ジオメトリを表す値型 [`PageGeometry`] の定義。

use miette::Diagnostic;
use thiserror::Error;

use crate::{
  color::Color,
  failures::Failures,
  length::{Length, LengthOverflow},
  project::config::ProjectConfig,
  style::Style,
};

/// config × style 横断バリデーションのエラー詳細。
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum GeometryValidationError {
  /// 上下余白の合計が用紙高以上で、本文の高さが残らない場合
  #[error(
    "the top and bottom margins total {total:.1}pt, which is not less than the paper height {page_height:.1}pt, leaving no height for the body text (top {margin_top:.1}pt, bottom {margin_bottom:.1}pt)"
  )]
  #[diagnostic(
    code(typeset::geometry::vertical_margins),
    help("reduce `[page].margin_top` / `margin_bottom` in style.toml, or increase `[pdf].height` in config.toml")
  )]
  VerticalMarginsExceedPageHeight {
    /// 上余白（pt）
    margin_top: f32,
    /// 下余白（pt）
    margin_bottom: f32,
    /// 上下余白の合計（pt）
    total: f32,
    /// 用紙高（pt）
    page_height: f32,
  },
  /// 左右余白の合計が用紙幅以上で、本文の幅が残らない場合
  #[error(
    "the left and right margins total {total:.1}pt, which is not less than the paper width {page_width:.1}pt, leaving no width for the body text (left {margin_left:.1}pt, right {margin_right:.1}pt)"
  )]
  #[diagnostic(
    code(typeset::geometry::horizontal_margins),
    help("reduce `[page].margin_left` / `margin_right` in style.toml, or increase `[pdf].width` in config.toml")
  )]
  HorizontalMarginsExceedPageWidth {
    /// 左余白（pt）
    margin_left: f32,
    /// 右余白（pt）
    margin_right: f32,
    /// 左右余白の合計（pt）
    total: f32,
    /// 用紙幅（pt）
    page_width: f32,
  },
  /// 段組み設定により 1 段あたりの幅が 0 以下になった場合
  #[error(
    "the width of each column is zero or less (text width {text_width:.1}pt, {num_columns} columns, gap {column_gap:.1}pt)"
  )]
  #[diagnostic(
    code(typeset::geometry::invalid_columns),
    help(
      "reduce `[columns].gap` or `count` in style.toml, or widen the text area by narrowing `[page].margin_left` / `margin_right` in style.toml or widening `[pdf].width` in config.toml"
    )
  )]
  InvalidColumnWidth {
    /// 本文幅（pt）
    text_width: f32,
    /// 段数
    num_columns: usize,
    /// 段間（pt）
    column_gap: f32,
  },
  /// 索引の段組み設定により 1 段あたりの幅が 0 以下になった場合
  #[error(
    "the width of each index column is zero or less (text width {text_width:.1}pt, {num_columns} columns, gap {column_gap:.1}pt)"
  )]
  #[diagnostic(
    code(typeset::geometry::invalid_index_columns),
    help(
      "reduce `[index].column_count` or `[columns].gap` (the index uses the same column gap as the body text) in style.toml, or widen the text area by narrowing `[page].margin_left` / `margin_right` in style.toml or widening `[pdf].width` in config.toml"
    )
  )]
  InvalidIndexColumnWidth {
    /// 本文幅（pt）
    text_width: f32,
    /// 索引の段数
    num_columns: usize,
    /// 段間（pt）
    column_gap: f32,
  },
}

/// 本文幅 `text_width` を `num_columns` 段に分けたときの 1 段あたりの幅を返す。
///
/// `(text_width - (num_columns - 1) * column_gap) / num_columns`。
///
/// # Errors
///
/// 段間の合計が長さの値域に収まらないとき [`LengthOverflow`]。
fn column_width(text_width: Length, num_columns: usize, column_gap: Length) -> Result<Length, LengthOverflow> {
  let count = num_columns.max(1);
  #[expect(
    clippy::cast_precision_loss,
    reason = "段数は style の garde で 1〜3 に限られ、桁あふれ・精度低下・切り捨てが起きる桁数にならない"
  )]
  let n = count as f32;
  #[expect(
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation,
    reason = "段数は style の garde で 1〜3 に限られ、桁あふれ・精度低下・切り捨てが起きる桁数にならない"
  )]
  let gaps = (count - 1) as i32;
  return text_width.try_sub(column_gap.try_mul(gaps)?)?.try_div(f64::from(n));
}

/// ページの物理ジオメトリと既定の行送りパラメータ
#[derive(Debug, Clone, Copy)]
pub(super) struct PageGeometry {
  /// 本文の水平原点 = 用紙左端から本文左端まで（`style.page.margin_left`）。
  ///
  /// ページ内の確定座標は本文左端からの相対値で、この値は組版の座標計算に入らない。
  pub content_origin_x: Length,
  /// 上マージン。ページ先頭のベースライン位置
  pub margin_top: Length,
  /// 本文下限 = ページ高さ − 下マージン。超えると改ページ（または改段）
  pub page_limit: Length,
  /// 段組み数（1 = 単段）。本文を左段 → 右段 → 次ページの順に流す段の本数
  pub num_columns: usize,
  /// 段間（gutter）。隣り合う段の間隔
  pub column_gap: Length,
  /// 1 段あたりの幅。[`PreparedGeometry::prepare`] が段数・段間から確定した値
  pub column_width: Length,
  /// 本文右端から用紙右端まで（`style.page.margin_right`）
  pub margin_right: Length,
  /// 下端揃え（flush bottom）を有効にするか（`style.toml` の `[page] flush_bottom`）。
  pub flush_bottom: bool,
  /// 脚注: 本文と区切り罫線の間隔（`style.footnote.top_margin`）
  pub footnote_top_margin: Length,
  /// 脚注: 区切り罫線の長さ（`style.footnote.rule_length`）
  pub footnote_rule_length: Length,
  /// 脚注: 区切り罫線の太さ（0 のとき描画しない、`style.footnote.rule_thickness`）
  pub footnote_rule_thickness: Length,
  /// 脚注: 区切り罫線の色（RGB）。`None` は黒
  pub footnote_rule_color: Option<[u8; 3]>,
  /// 脚注: 区切り罫線〜最初の脚注、および脚注どうしの間隔（`style.footnote.rule_gap`）
  pub footnote_rule_gap: Length,
  /// ページ背景色（RGB）。`None` は塗りつぶさない（`style.background_color`）
  pub background_color: Option<[u8; 3]>,
}

impl PageGeometry {
  /// 段の右端の外で、どの段に着地しても隣の段・用紙端に届かない幅。単段は右余白、複数段は段間と右余白の小さい方
  #[must_use]
  pub(super) fn right_clearance(&self) -> Length {
    return if self.num_columns > 1 {
      self.column_gap.min(self.margin_right)
    } else {
      self.margin_right
    };
  }
}

/// 横断検証を通った版面。
///
/// フィールドは module 非公開で、構築経路は [`PreparedGeometry::prepare`] だけ — 「検証を通って
/// いない版面が組版へ流れない」ことを型で保証する。
#[derive(Debug)]
pub(crate) struct PreparedGeometry {
  /// 版面幅（段組み前）= `pdf.width - page.margin_left - page.margin_right`
  text_width: Length,
  /// 本文のページジオメトリ（`style.columns.count` 段）
  body_geometry: PageGeometry,
  /// 前付けのページジオメトリ（常に 1 段・下端揃えなし）
  front_geometry: PageGeometry,
  /// 後付け（索引）のページジオメトリ（`style.index.column_count` 段・下端揃えなし）
  back_geometry: PageGeometry,
}

impl PreparedGeometry {
  /// [`ProjectConfig`]（用紙寸法）と [`Style`]（`[page]` の余白・`[columns]`・`[index].column_count`）の横断制約を検証し、
  /// 通ったときだけ確定した版面を返します。
  ///
  /// 次の 4 つを独立に検査し、違反を**入力の論理順（縦 → 横 → 本文の段幅 → 索引の段幅）** で集約します。
  ///
  /// 1. 上下余白の合計が用紙高未満であること
  /// 2. 左右余白の合計が用紙幅未満であること
  /// 3. 本文幅（`pdf.width - page.margin_left - page.margin_right`）を `style.columns` の段数・段間で
  ///    割った 1 段あたりの幅が正であること
  /// 4. 同じ本文幅を `style.index.column_count` 段・`style.columns.gap` で割った索引の 1 段あたりの幅が
  ///    正であること
  ///
  /// 1・2 の合計が長さの値域を超える場合も、用紙寸法以上と同じ違反にします。3・4 は 2 が通っているときだけ検査し、
  /// 段間の合計が値域を超える場合は、段の幅が 0 以下になるのと同じ違反にします。
  ///
  /// 本文幅・段幅は 2 が通ったときだけ求め、集約した違反が 1 件でもあれば早期 return するので、
  /// 検証を通らなかった値が [`PreparedGeometry`] として外へ出る経路はありません。
  ///
  /// # Errors
  ///
  /// 上記のいずれかに違反した場合、違反ぶんの [`GeometryValidationError`] を持つ非空集合を返します。
  pub(crate) fn prepare(config: &ProjectConfig, style: &Style) -> Result<Self, Failures<GeometryValidationError>> {
    let mut errors: Vec<GeometryValidationError> = Vec::new();

    // 余白は 1 つずつなら表せても、和が sp の値域を超えうる。溢れた和は用紙寸法を超える側として扱う
    let fits_height = match style.page.margin_top.try_add(style.page.margin_bottom) {
      Ok(total) => total < config.pdf.height,
      Err(LengthOverflow) => false,
    };
    if !fits_height {
      errors.push(GeometryValidationError::VerticalMarginsExceedPageHeight {
        margin_top: style.page.margin_top.to_pt(),
        margin_bottom: style.page.margin_bottom.to_pt(),
        total: style.page.margin_top.to_pt() + style.page.margin_bottom.to_pt(),
        page_height: config.pdf.height.to_pt(),
      });
    }

    let num_columns = style.columns.count as usize;
    let index_columns = usize::from(style.index.column_count);
    let column_gap = style.columns.gap;
    // 余白は非負（style の garde）なので、和が用紙幅未満なら本文幅は正で引き算も溢れない
    let widths = match style.page.margin_left.try_add(style.page.margin_right) {
      Ok(horizontal) if horizontal < config.pdf.width => {
        let Ok(text_width) = config.pdf.width.try_sub(horizontal) else {
          unreachable!(
            "margins are non-negative and sum to less than the paper width, so the difference from the paper width is in range (guaranteed by config / style validation)"
          );
        };
        Some((
          text_width,
          column_width(text_width, num_columns, column_gap),
          column_width(text_width, index_columns, column_gap),
        ))
      },
      Ok(_) | Err(LengthOverflow) => None,
    };
    let is_valid_width = |width: Result<Length, LengthOverflow>| return width.is_ok_and(|w| return w.is_positive());
    match widths {
      None => {
        errors.push(GeometryValidationError::HorizontalMarginsExceedPageWidth {
          margin_left: style.page.margin_left.to_pt(),
          margin_right: style.page.margin_right.to_pt(),
          total: style.page.margin_left.to_pt() + style.page.margin_right.to_pt(),
          page_width: config.pdf.width.to_pt(),
        });
      },
      Some((text_width, body, back)) => {
        if !is_valid_width(body) {
          errors.push(GeometryValidationError::InvalidColumnWidth {
            text_width: text_width.to_pt(),
            num_columns,
            column_gap: column_gap.to_pt(),
          });
        }
        if !is_valid_width(back) {
          errors.push(GeometryValidationError::InvalidIndexColumnWidth {
            text_width: text_width.to_pt(),
            num_columns: index_columns,
            column_gap: column_gap.to_pt(),
          });
        }
      },
    }

    if let Some(failures) = Failures::from_vec(errors) {
      return Err(failures);
    }
    let Some((text_width, Ok(body_column_width), Ok(back_column_width))) = widths else {
      unreachable!(
        "if the left and right margins do not fit in the paper width or the body or index column width is not positive, violations were pushed and returned above"
      );
    };

    let (body_geometry, front_geometry, back_geometry) = build_page_geometries(
      config,
      style,
      text_width,
      (num_columns, body_column_width),
      (index_columns, back_column_width),
      column_gap,
    );
    return Ok(Self {
      text_width,
      body_geometry,
      front_geometry,
      back_geometry,
    });
  }

  /// 版面幅（段組み前）を返す。
  #[must_use]
  pub(super) fn text_width(&self) -> Length { return self.text_width; }

  /// 本文領域の高さ（本文下限 − 上余白）を返す。本文・前付け・後付けのジオメトリで共通。
  #[must_use]
  pub(super) fn body_height(&self) -> Length {
    return self
      .body_geometry
      .page_limit
      .try_sub(self.body_geometry.margin_top)
      .expect("prepare verified that the sum of top and bottom margins is below the paper height, so body bottom minus top margin is positive and in range");
  }

  /// 本文のページジオメトリを返す。
  #[must_use]
  pub(super) fn body_geometry(&self) -> &PageGeometry { return &self.body_geometry; }

  /// 前付けのページジオメトリを返す。
  #[must_use]
  pub(super) fn front_geometry(&self) -> &PageGeometry { return &self.front_geometry; }

  /// 後付け（索引）のページジオメトリを返す。
  #[must_use]
  pub(super) fn back_geometry(&self) -> &PageGeometry { return &self.back_geometry; }
}

/// 本文・前付け・後付けのページジオメトリを組み立てる。
///
/// `body` / `back` は（段数, 検証済みの 1 段あたりの幅）。前付けは 1 段・段間 0 なので段幅は本文幅 `text_width`。
/// 段数・段間・段幅・下端揃え以外は本文の値を共有する。
fn build_page_geometries(
  config: &ProjectConfig,
  style: &Style,
  text_width: Length,
  body: (usize, Length),
  back: (usize, Length),
  column_gap: Length,
) -> (PageGeometry, PageGeometry, PageGeometry) {
  let Ok(page_limit) = config.pdf.height.try_sub(style.page.margin_bottom) else {
    unreachable!(
      "the bottom margin is non-negative and the margins sum to less than the paper height, so the difference from the paper height is in range (guaranteed by config / style validation)"
    );
  };
  let body_geometry = PageGeometry {
    content_origin_x: style.page.margin_left,
    margin_top: style.page.margin_top,
    page_limit,
    num_columns: body.0,
    column_gap,
    column_width: body.1,
    margin_right: style.page.margin_right,
    flush_bottom: style.page.flush_bottom,
    footnote_top_margin: style.footnote.top_margin,
    footnote_rule_length: style.footnote.rule_length,
    footnote_rule_thickness: style.footnote.rule_thickness,
    footnote_rule_color: style.footnote.rule_color.map(Color::rgb),
    footnote_rule_gap: style.footnote.rule_gap,
    background_color: style.background_color.map(Color::rgb),
  };
  let front_geometry = PageGeometry {
    num_columns: 1,
    column_gap: Length::ZERO,
    column_width: text_width,
    flush_bottom: false,
    ..body_geometry
  };
  let back_geometry = PageGeometry {
    num_columns: back.0,
    column_width: back.1,
    flush_bottom: false,
    ..body_geometry
  };
  return (body_geometry, front_geometry, back_geometry);
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::{GeometryValidationError, Length, LengthOverflow, PreparedGeometry, ProjectConfig, Style, column_width};
  use crate::project::{
    FilesystemProjectSource, PathResolver, ProjectPath,
    config::{
      self,
      test_support::{font_sections, valid_output_section, valid_pdf_section},
    },
  };

  /// 一時ディレクトリにダミーのフォントファイル・ソースファイル・`config.toml` を作成します
  fn setup_config(build_toml: impl FnOnce(&str, &str, &str) -> String) -> (tempfile::TempDir, PathBuf) {
    let tempdir = tempfile::tempdir().expect("一時ディレクトリを作成できるはず");
    let font_path = tempdir.path().join("dummy.ttf");
    std::fs::write(&font_path, b"").expect("ダミーフォントを書き込めるはず");
    let source_path = tempdir.path().join("source.sei");
    std::fs::write(&source_path, b"").expect("ダミーソースを書き込めるはず");
    let output_dir = tempdir.path().join("output");
    let config_path = tempdir.path().join("config.toml");
    let toml_text =
      build_toml(font_path.to_str().unwrap(), output_dir.to_str().unwrap(), source_path.to_str().unwrap());
    std::fs::write(&config_path, toml_text).expect("config.toml を書き込めるはず");
    return (tempdir, config_path);
  }

  fn read_test_config() -> (tempfile::TempDir, ProjectConfig) {
    let (tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      return format!(
        "sources = [\"{source_path}\"]\n\n{}{}{}",
        valid_output_section("test", output_dir),
        valid_pdf_section(),
        font_sections(font_path),
      );
    });
    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (config, _) = config::load(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));
    let config = config.unwrap();
    return (tempdir, config);
  }

  fn pt(value: f32) -> Length { return Length::pt(value); }

  fn close(a: Length, b: f32) -> bool { return (a.to_pt() - b).abs() < 0.01; }

  #[test]
  fn column_width_helper_divides_text_width() {
    assert!(close(column_width(pt(100.0), 2, pt(10.0)).unwrap(), 45.0));
    assert!(close(column_width(pt(100.0), 1, pt(18.0)).unwrap(), 100.0));
  }

  /// 用紙（`valid_pdf_section` の A4 = 595×842pt）に対する余白を明示した style を作る。
  fn test_style(margin_top: f32, margin_bottom: f32, margin_left: f32, margin_right: f32) -> Style {
    let mut style = Style::default();
    style.page.margin_top = pt(margin_top);
    style.page.margin_bottom = pt(margin_bottom);
    style.page.margin_left = pt(margin_left);
    style.page.margin_right = pt(margin_right);
    return style;
  }

  #[test]
  fn prepare_rejects_column_gap_wider_than_text_width() {
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 2;
    style.columns.gap = config.pdf.width;
    style.index.column_count = 1;

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(rest.is_empty());
    assert!(matches!(first, GeometryValidationError::InvalidColumnWidth { num_columns: 2, .. }));
  }

  #[test]
  fn prepare_rejects_column_gaps_whose_total_is_unrepresentable() {
    // 段間 × (段数 − 1) が値域を超えるときも、段の幅が 0 以下のときと同じ診断にする
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 3;
    style.columns.gap = Length::from_sp(i64::MAX / 2 + 1);
    style.index.column_count = 1;

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(rest.is_empty());
    assert!(matches!(first, GeometryValidationError::InvalidColumnWidth { num_columns: 3, .. }));
  }

  #[test]
  fn prepare_rejects_index_column_gap_wider_than_text_width() {
    // 本文は 1 段なので段間を使わず通るが、索引 3 段の段幅は負になる
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 1;
    style.columns.gap = pt(5000.0);
    style.index.column_count = 3;

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(rest.is_empty());
    let GeometryValidationError::InvalidIndexColumnWidth {
      text_width,
      num_columns,
      column_gap,
    } = first
    else {
      panic!("索引の段幅違反になるはず: {first:?}");
    };
    assert!((text_width - (config.pdf.width.to_pt() - 100.0)).abs() < 0.01);
    assert_eq!(num_columns, 3);
    assert!((column_gap - 5000.0).abs() < 0.01);
  }

  #[test]
  fn prepare_rejects_index_column_gaps_whose_total_is_unrepresentable() {
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 1;
    style.columns.gap = Length::from_sp(i64::MAX / 2 + 1);
    style.index.column_count = 3;

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(rest.is_empty());
    assert!(matches!(first, GeometryValidationError::InvalidIndexColumnWidth { num_columns: 3, .. }));
  }

  #[test]
  fn prepare_reports_body_and_index_column_violations_in_input_order() {
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 2;
    style.columns.gap = config.pdf.width;
    style.index.column_count = 3;

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(matches!(first, GeometryValidationError::InvalidColumnWidth { num_columns: 2, .. }));
    assert_eq!(rest.len(), 1);
    assert!(matches!(rest[0], GeometryValidationError::InvalidIndexColumnWidth { num_columns: 3, .. }));
  }

  #[test]
  fn prepare_accepts_any_gap_for_single_column_body_and_index() {
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 1;
    style.columns.gap = pt(5000.0);
    style.index.column_count = 1;

    let prepared = PreparedGeometry::prepare(&config, &style).unwrap();

    assert_eq!(prepared.body_geometry().column_width, prepared.text_width());
    assert_eq!(prepared.front_geometry().column_width, prepared.text_width());
    assert_eq!(prepared.back_geometry().column_width, prepared.text_width());
  }

  #[test]
  fn column_width_overflows_when_the_gap_total_is_unrepresentable() {
    assert_eq!(column_width(pt(100.0), 3, Length::from_sp(i64::MAX / 2 + 1)), Err(LengthOverflow));
  }

  #[test]
  fn prepare_rejects_vertical_margins_exceeding_page_height() {
    // 用紙高 842pt に対し上下合計 900pt
    let (_tempdir, config) = read_test_config();
    let style = test_style(450.0, 450.0, 50.0, 50.0);

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(rest.is_empty());
    assert!(matches!(first, GeometryValidationError::VerticalMarginsExceedPageHeight { .. }));
  }

  #[test]
  fn prepare_rejects_horizontal_margins_exceeding_page_width() {
    // 用紙幅 595pt に対し左右合計 600pt
    let (_tempdir, config) = read_test_config();
    let style = test_style(50.0, 50.0, 300.0, 300.0);

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(rest.is_empty(), "段幅エラーを重ねないはず: {rest:?}");
    assert!(matches!(first, GeometryValidationError::HorizontalMarginsExceedPageWidth { .. }));
  }

  #[test]
  fn prepare_rejects_margin_totals_beyond_length_range() {
    // 余白 1 つずつは表せるが、上下・左右の和が sp の値域を超える
    let (_tempdir, config) = read_test_config();
    let mut style = Style::default();
    let huge: Length = "1e14pt".parse().unwrap();
    style.page.margin_top = huge;
    style.page.margin_bottom = huge;
    style.page.margin_left = huge;
    style.page.margin_right = huge;

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(matches!(first, GeometryValidationError::VerticalMarginsExceedPageHeight { total, .. } if total > 1.9e14));
    assert_eq!(rest.len(), 1);
    assert!(
      matches!(rest[0], GeometryValidationError::HorizontalMarginsExceedPageWidth { total, .. } if total > 1.9e14)
    );
  }

  #[test]
  fn prepare_reports_vertical_and_horizontal_violations_in_input_order() {
    let (_tempdir, config) = read_test_config();
    let style = test_style(450.0, 450.0, 300.0, 300.0);

    let failures = PreparedGeometry::prepare(&config, &style).unwrap_err();

    let (first, rest) = failures.into_parts();
    assert!(matches!(first, GeometryValidationError::VerticalMarginsExceedPageHeight { .. }));
    assert_eq!(rest.len(), 1);
    assert!(matches!(rest[0], GeometryValidationError::HorizontalMarginsExceedPageWidth { .. }));
  }

  #[test]
  fn prepare_derives_text_width_and_column_widths() {
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 2;
    style.columns.gap = pt(15.0);
    style.index.column_count = 3;

    let prepared = PreparedGeometry::prepare(&config, &style).unwrap();

    let expected_text_width = config.pdf.width.to_pt() - 100.0;
    assert!(close(prepared.text_width(), expected_text_width), "本文幅: {:?}", prepared.text_width());
    assert!(
      close(prepared.body_geometry().column_width, (expected_text_width - 15.0) / 2.0),
      "段幅: {:?}",
      prepared.body_geometry().column_width
    );
    assert!(
      close(prepared.back_geometry().column_width, (expected_text_width - 30.0) / 3.0),
      "索引の段幅: {:?}",
      prepared.back_geometry().column_width
    );
    assert_eq!(prepared.front_geometry().column_width, prepared.text_width());
  }

  #[test]
  fn right_clearance_is_the_right_margin_for_a_single_column() {
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 20.0);
    style.columns.count = 1;
    style.columns.gap = pt(5.0);

    let prepared = PreparedGeometry::prepare(&config, &style).unwrap();

    assert_eq!(prepared.body_geometry().right_clearance(), pt(20.0));
  }

  #[test]
  fn right_clearance_is_the_narrower_of_gap_and_margin_for_columns() {
    let (_tempdir, config) = read_test_config();
    for (gap, expected) in [(10.0, 10.0), (30.0, 20.0)] {
      let mut style = test_style(50.0, 50.0, 50.0, 20.0);
      style.columns.count = 2;
      style.columns.gap = pt(gap);

      let prepared = PreparedGeometry::prepare(&config, &style).unwrap();

      assert_eq!(prepared.body_geometry().right_clearance(), pt(expected), "段間 {gap}pt");
    }
  }

  #[test]
  fn prepare_derives_front_and_back_geometry_from_body() {
    let (_tempdir, config) = read_test_config();
    let mut style = test_style(50.0, 50.0, 50.0, 50.0);
    style.columns.count = 2;
    style.page.flush_bottom = true;
    style.index.column_count = 3;

    let prepared = PreparedGeometry::prepare(&config, &style).unwrap();

    assert_eq!(prepared.body_geometry().num_columns, 2);
    assert!(prepared.body_geometry().flush_bottom, "本文は style の flush_bottom に従うはず");
    assert_eq!(prepared.front_geometry().num_columns, 1);
    assert_eq!(prepared.front_geometry().column_gap, Length::ZERO);
    assert!(!prepared.front_geometry().flush_bottom, "前付けは下端揃えしないはず");
    assert_eq!(prepared.back_geometry().num_columns, 3);
    assert!(!prepared.back_geometry().flush_bottom, "後付けは下端揃えしないはず");
    assert_eq!(
      prepared.back_geometry().column_gap,
      prepared.body_geometry().column_gap,
      "後付けの段間は本文と同じはず"
    );
    assert_eq!(
      prepared.front_geometry().margin_top,
      prepared.body_geometry().margin_top,
      "段数・段間・下端揃え以外は本文の値を共有するはず"
    );
  }
}
