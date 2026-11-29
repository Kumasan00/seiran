//! 組版が検出した、ユーザーが直せる非致命的問題

use itertools::Itertools;
use miette::{Diagnostic, LabeledSpan, SourceSpan};
use thiserror::Error;

use crate::{
  length::Length,
  project::ProjectPath,
  source::SourceId,
  typeset::{breaking::OverflowAxis, font::FontWarning, glyph_issues::VariationSequenceFallback},
};

/// 組版段の警告。
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum TypesetWarning {
  /// フォント資源の構築（解析・検証）で見つかった警告。
  ///
  /// `transparent` でメッセージ・code・help・severity をすべて内側へ委譲し、診断の出方を
  /// 変えない。
  #[error(transparent)]
  #[diagnostic(transparent)]
  Font(#[from] FontWarning),

  /// 異体字列をどの候補も持たないため、基底の字形で組んだ（本文の枠と数式フォント）
  #[error(transparent)]
  #[diagnostic(transparent)]
  VariationSequenceFallback(VariationSequenceFallback),

  /// 図にした PDF のページが注釈を持っていたので、描画内容だけを埋め込んだ
  #[error(
    "annotations (links, forms, comments, etc.) on page {page} of `{path}` were not imported; only the drawn content was embedded"
  )]
  #[diagnostic(
    code(typeset::image::pdf_annotations_dropped),
    severity(Warning),
    help("to include annotations in the figure, use a PDF with flattened annotations")
  )]
  PdfAnnotationsDropped {
    /// PDF ファイルへのパス
    path: ProjectPath,
    /// ページ番号（1 始まり）
    page: u32,
    /// `\image` が帰属するソース
    source_id: SourceId,
    /// `\image` コマンドの開始位置
    #[label("this image")]
    span: SourceSpan,
  },

  /// 行に付いた脚注群が、空のページでも版面に収まらなかった
  #[error("on page {page}, {} could not fit within the page height; placed as is", footnote_numbers(.numbers))]
  #[diagnostic(
    code(typeset::footnote::overflow),
    severity(Warning),
    help(
      "reduce `font_size` / `top_margin` / `rule_gap` of `[footnote]` or the margins of `[page]` in style.toml, or review the paper size in `[pdf]` of config.toml"
    )
  )]
  FootnoteOverflow {
    /// はみ出しが起きたページの印字ラベル
    page: String,
    /// はみ出した脚注の表示番号（出現順）
    numbers: Vec<u32>,
    /// 脚注が帰属するソース（1 行の脚注は同じ段落にある）
    source_id: SourceId,
    /// 各 `\footnote` コマンドの開始位置（`numbers` と同順、文言は「脚注 n」）
    #[label(collection)]
    footnotes: Vec<LabeledSpan>,
  },

  /// 繰り越した脚注の 1 行だけでページの高さを超えた
  #[error("on page {page}, a single line of footnote {number} exceeds the page height; placed as is")]
  #[diagnostic(
    code(typeset::footnote::line_overflow),
    severity(Warning),
    help(
      "reduce `font_size` of `[footnote]` or the margins of `[page]` in style.toml, or review the paper size in `[pdf]` of config.toml"
    )
  )]
  FootnoteLineOverflow {
    /// はみ出しが起きたページの印字ラベル
    page: String,
    /// はみ出した脚注の表示番号
    number: u32,
    /// 脚注が帰属するソース
    source_id: SourceId,
    /// `\footnote` コマンドの開始位置
    #[label("this footnote")]
    span: SourceSpan,
  },

  /// 行（分割できないコード・数式内の文章など）が段の幅か実効の本文下限を超えた
  #[error("line `{excerpt}` on page {page} overflows {axis} by {:.1}pt; placed as is", .excess.to_pt())]
  #[diagnostic(
    code(typeset::overflow::line),
    severity(Warning),
    help(
      "split long code or text in math (`\\text`) that cannot be broken, review the font size or the `[page]` margins in style.toml, or the paper size in `[pdf]` of config.toml"
    )
  )]
  LineOverflow {
    /// はみ出しが起きたページの印字ラベル
    page: String,
    /// 行の内容の要約
    excerpt: String,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
    /// 行を含む要素が帰属するソース。単一のソース要素に対応しない生成物の行は `None`
    source_id: Option<SourceId>,
    /// 行を含む要素の開始位置（`source_id` と同時に `None`）
    #[label("line of this element")]
    span: Option<SourceSpan>,
  },

  /// 画像が利用幅（段の幅から引用・リストの字下げを引いた幅）か実効の本文下限を超えた
  #[error("image `{path}` on page {page} overflows {axis} by {:.1}pt; placed as is", .excess.to_pt())]
  #[diagnostic(
    code(typeset::overflow::image),
    severity(Warning),
    help(
      "reduce `width` / `height` of `\\image`, review the `[page]` margins or the indentation of quotes and lists (`[quote].indent` / `[list].indent`) in style.toml, or the paper size in `[pdf]` of config.toml"
    )
  )]
  ImageOverflow {
    /// はみ出しが起きたページの印字ラベル
    page: String,
    /// 画像ファイルへのパス
    path: ProjectPath,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
    /// `\image` が帰属するソース
    source_id: SourceId,
    /// `\image` コマンドの開始位置
    #[label("this image")]
    span: SourceSpan,
  },

  /// ディスプレイ数式の本体が利用幅（段の幅から引用・リストの字下げを引いた幅）か実効の本文下限を超えた
  #[error("display math `{excerpt}` on page {page} overflows {axis} by {:.1}pt; placed as is", .excess.to_pt())]
  #[diagnostic(
    code(typeset::overflow::math),
    severity(Warning),
    help(
      "split the math with a multi-line environment such as `align`, review the font size, the `[page]` margins or the indentation of quotes and lists (`[quote].indent` / `[list].indent`) in style.toml, or the paper size in `[pdf]` of config.toml"
    )
  )]
  MathOverflow {
    /// はみ出しが起きたページの印字ラベル
    page: String,
    /// 数式本体の要約
    excerpt: String,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
    /// 数式環境が帰属するソース
    source_id: SourceId,
    /// 数式環境の開始位置
    #[label("this math")]
    span: SourceSpan,
  },
  /// 表の幅（確定した列幅の総和）が利用幅（段の幅から引用・リストの字下げを引いた幅）を超えた
  #[error("table on page {page} overflows horizontally by {:.1}pt; placed as is", .excess.to_pt())]
  #[diagnostic(
    code(typeset::overflow::table),
    severity(Warning),
    help(
      "reduce the total of fixed widths and ratios in `widths` or the content of `auto` columns, review the `[page]` margins or the indentation of quotes and lists (`[quote].indent` / `[list].indent`) in style.toml, or the paper size in `[pdf]` of config.toml"
    )
  )]
  TableOverflow {
    /// はみ出しが起きたページの印字ラベル（表の最初の行が着地したページ）
    page: String,
    /// 超過量
    excess: Length,
    /// 表環境が帰属するソース
    source_id: SourceId,
    /// 表環境の開始位置
    #[label("this table")]
    span: SourceSpan,
  },

  /// 表の行が段の幅か実効の本文下限を超えた（折り返すセルの行が内容幅を超えた、または行帯が空の領域に入らなかった）
  #[error("table row on page {page} overflows {axis} by {:.1}pt; placed as is", .excess.to_pt())]
  #[diagnostic(
    code(typeset::overflow::table_row),
    severity(Warning),
    help(
      "widen the columns in `widths`, split long words or code, review `[table].cell_padding`, the font size or the `[page]` margins in style.toml, or the paper size in `[pdf]` of config.toml"
    )
  )]
  TableRowOverflow {
    /// はみ出しが起きたページの印字ラベル
    page: String,
    /// はみ出した方向
    axis: OverflowAxis,
    /// 超過量
    excess: Length,
    /// `\row` が帰属するソース
    source_id: SourceId,
    /// `\row` の開始位置
    #[label("this row")]
    span: SourceSpan,
  },
}

impl TypesetWarning {
  /// 帰属するソースを返す。フォントの警告と生成物の行・生成内容の字は `None`
  #[must_use]
  pub(crate) fn source_id(&self) -> Option<SourceId> {
    return match self {
      TypesetWarning::Font(_) => None,
      TypesetWarning::VariationSequenceFallback(warning) => warning.source_id(),
      TypesetWarning::LineOverflow { source_id, .. } => *source_id,
      TypesetWarning::PdfAnnotationsDropped { source_id, .. }
      | TypesetWarning::FootnoteOverflow { source_id, .. }
      | TypesetWarning::FootnoteLineOverflow { source_id, .. }
      | TypesetWarning::ImageOverflow { source_id, .. }
      | TypesetWarning::MathOverflow { source_id, .. }
      | TypesetWarning::TableOverflow { source_id, .. }
      | TypesetWarning::TableRowOverflow { source_id, .. } => Some(*source_id),
    };
  }
}

/// 脚注番号の列を `footnote 1` / `footnotes 1, 2` の形へ整形する（名詞の単複を番号の個数に合わせる）
fn footnote_numbers(numbers: &[u32]) -> String {
  let noun = if numbers.len() == 1 {
    "footnote"
  } else {
    "footnotes"
  };
  return format!("{noun} {}", numbers.iter().join(", "));
}

#[cfg(test)]
mod tests {
  use miette::{Diagnostic, LabeledSpan, Severity, SourceSpan};

  use super::TypesetWarning;
  use crate::{
    length::Length,
    project::{FontFace, FontType, ProjectPath},
    source::SourceId,
    typeset::{breaking::OverflowAxis, font::FontWarning},
  };

  /// テストの警告が帰属するソース
  fn source() -> SourceId { return SourceId::new(0); }

  /// 長さ 0 のラベル位置
  fn at(offset: usize) -> SourceSpan { return SourceSpan::from((offset, 0)); }

  #[test]
  fn font_variant_forwards_severity_message_and_code() {
    let inner = FontWarning::MissingLayoutTable {
      face: FontFace::primary(FontType::Serif),
      path: ProjectPath::new("/project/font.ttf"),
      table: "GSUB",
    };
    let expected_message = inner.to_string();
    let expected_code = inner.code().expect("フォント警告は診断 code を持つはず").to_string();

    let warning = TypesetWarning::Font(inner);

    assert_eq!(warning.severity(), Some(Severity::Warning), "警告 severity を転送するはず");
    assert_eq!(warning.to_string(), expected_message, "メッセージを転送するはず");
    assert_eq!(
      warning.code().expect("code を転送するはず").to_string(),
      expected_code,
      "診断 code を転送するはず（typeset::font::script::missing_layout_table）"
    );
  }

  #[test]
  fn footnote_overflow_lists_all_numbers_on_the_line() {
    let warning = TypesetWarning::FootnoteOverflow {
      page: "iii".to_owned(),
      numbers: vec![3, 4],
      source_id: source(),
      footnotes: vec![
        LabeledSpan::at(at(0), "footnote 3"),
        LabeledSpan::at(at(5), "footnote 4"),
      ],
    };
    let message = warning.to_string();
    assert!(message.contains("on page iii"), "印字ラベルが本文に出るはず: {message}");
    assert!(message.contains("footnotes 3, 4"), "行の脚注番号が列挙されるはず: {message}");
  }

  #[test]
  fn warnings_declare_warning_severity_and_typeset_codes() {
    let warnings = [
      TypesetWarning::FootnoteOverflow {
        page: "1".to_owned(),
        numbers: vec![1],
        source_id: source(),
        footnotes: vec![LabeledSpan::at(at(0), "脚注 1")],
      },
      TypesetWarning::FootnoteLineOverflow {
        page: "1".to_owned(),
        number: 1,
        source_id: source(),
        span: at(0),
      },
      TypesetWarning::LineOverflow {
        page: "1".to_owned(),
        excerpt: "x".to_owned(),
        axis: OverflowAxis::Vertical,
        excess: Length::pt(1.0),
        source_id: None,
        span: None,
      },
      TypesetWarning::ImageOverflow {
        page: "1".to_owned(),
        path: ProjectPath::new("/project/fig.png"),
        axis: OverflowAxis::Vertical,
        excess: Length::pt(1.0),
        source_id: source(),
        span: at(0),
      },
      TypesetWarning::MathOverflow {
        page: "1".to_owned(),
        excerpt: "x".to_owned(),
        axis: OverflowAxis::Horizontal,
        excess: Length::pt(1.0),
        source_id: source(),
        span: at(0),
      },
      TypesetWarning::TableOverflow {
        page: "1".to_owned(),
        excess: Length::pt(1.0),
        source_id: source(),
        span: at(0),
      },
      TypesetWarning::TableRowOverflow {
        page: "1".to_owned(),
        axis: OverflowAxis::Horizontal,
        excess: Length::pt(1.0),
        source_id: source(),
        span: at(0),
      },
    ];

    for warning in &warnings {
      assert_eq!(warning.severity(), Some(Severity::Warning), "警告 severity を宣言しているはず");
      let code = warning.code().expect("診断 code を持つはず").to_string();
      assert!(
        code.starts_with("typeset::footnote::") || code.starts_with("typeset::overflow::"),
        "検出段の code を名乗るはず: {code}"
      );
    }
  }

  #[test]
  fn line_overflow_names_page_excerpt_axis_and_amount() {
    let warning = TypesetWarning::LineOverflow {
      page: "3".to_owned(),
      excerpt: "abcdefghij…".to_owned(),
      axis: OverflowAxis::Horizontal,
      excess: Length::pt(1015.0),
      source_id: Some(source()),
      span: Some(at(0)),
    };

    assert_eq!(warning.to_string(), "line `abcdefghij…` on page 3 overflows horizontally by 1015.0pt; placed as is");
  }

  #[test]
  fn image_overflow_names_page_path_axis_and_amount() {
    let warning = TypesetWarning::ImageOverflow {
      page: "1".to_owned(),
      path: ProjectPath::new("/project/fig.png"),
      axis: OverflowAxis::Vertical,
      excess: Length::pt(368.0),
      source_id: source(),
      span: at(0),
    };

    assert_eq!(
      warning.to_string(),
      "image `/project/fig.png` on page 1 overflows vertically by 368.0pt; placed as is"
    );
  }

  #[test]
  fn math_overflow_names_page_excerpt_axis_and_amount() {
    let warning = TypesetWarning::MathOverflow {
      page: "ii".to_owned(),
      excerpt: "x=1".to_owned(),
      axis: OverflowAxis::Horizontal,
      excess: Length::pt(12.34),
      source_id: source(),
      span: at(0),
    };

    assert_eq!(warning.to_string(), "display math `x=1` on page ii overflows horizontally by 12.3pt; placed as is");
  }

  #[test]
  fn table_overflow_names_page_and_amount() {
    let warning = TypesetWarning::TableOverflow {
      page: "2".to_owned(),
      excess: Length::pt(12.34),
      source_id: source(),
      span: at(0),
    };

    assert_eq!(warning.to_string(), "table on page 2 overflows horizontally by 12.3pt; placed as is");
  }

  #[test]
  fn table_row_overflow_names_page_axis_and_amount() {
    let warning = TypesetWarning::TableRowOverflow {
      page: "1".to_owned(),
      axis: OverflowAxis::Vertical,
      excess: Length::pt(3.0),
      source_id: source(),
      span: at(0),
    };

    assert_eq!(warning.to_string(), "table row on page 1 overflows vertically by 3.0pt; placed as is");
  }

  #[test]
  fn source_id_is_some_only_for_warnings_with_a_location() {
    let font = TypesetWarning::Font(FontWarning::MissingLayoutTable {
      face: FontFace::primary(FontType::Serif),
      path: ProjectPath::new("/project/font.ttf"),
      table: "GSUB",
    });
    let generated_line = TypesetWarning::LineOverflow {
      page: "i".to_owned(),
      excerpt: "索引".to_owned(),
      axis: OverflowAxis::Horizontal,
      excess: Length::pt(1.0),
      source_id: None,
      span: None,
    };
    let image = TypesetWarning::ImageOverflow {
      page: "1".to_owned(),
      path: ProjectPath::new("/project/fig.png"),
      axis: OverflowAxis::Vertical,
      excess: Length::pt(1.0),
      source_id: SourceId::new(2),
      span: at(0),
    };

    assert_eq!(font.source_id(), None, "フォントの警告は設定ファイル由来");
    assert_eq!(generated_line.source_id(), None, "生成物の行はソースに帰属しない");
    assert_eq!(image.source_id(), Some(SourceId::new(2)));
  }

  #[test]
  fn footnote_overflow_labels_each_footnote() {
    let warning = TypesetWarning::FootnoteOverflow {
      page: "1".to_owned(),
      numbers: vec![3, 4],
      source_id: source(),
      footnotes: vec![
        LabeledSpan::at(at(2), "脚注 3"),
        LabeledSpan::at(at(9), "脚注 4"),
      ],
    };

    let labels: Vec<(usize, Option<String>)> = warning
      .labels()
      .expect("ラベルを持つはず")
      .map(|label| return (label.offset(), label.label().map(str::to_owned)))
      .collect();

    assert_eq!(
      labels,
      vec![
        (2, Some("脚注 3".to_owned())),
        (9, Some("脚注 4".to_owned()))
      ]
    );
  }
}
