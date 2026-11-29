//! 文書が数式フォントで組む字のうち、数式フォントの cmap に基本の字形が無いものの検出
//!
//! 字は lowering・boxing が数式フォントで組むのと同じ規則で HIR から決める。テキスト・記号・演算子名は書記素クラスタの
//! 先頭の字（数式用英数字は写した後の字）で、和文として振り分ける字は除く — 後続の結合文字・異体字セレクタは `HarfBuzz` が
//! 基底の字と合成・分解するか無視するので要求しない。アクセント記号・伸縮括弧・根号記号・`cases` / `matrix` の区切り括弧は
//! 振り分けを経ず数式フォントで組むので、そのまま要求する。`ssty`・`flac`・MATH の size variant・glyph assembly は基本の
//! 字形から派生するので問わない。証明の末尾に数式フォントで組む style.toml の `qed_mark` も、テキストと同じ規則で証明の位置に
//! 要求する。display 段の大型演算子（boxing が振り分けを経ず組む）も記号として振り分ける側で問うが、
//! 大型演算子の字に和文へ振り分ける字は無いので結果は同じ。
//!
//! 数式フォントで組むクラスタの先頭の字の直後が異体字セレクタで、基本の字形はあるが数式フォントの cmap がその異体字列を
//! 写さなければ、警告（[`VariationSequenceFallback`]）を積む。字は `HarfBuzz` の既定の挙動どおり基底の字形で組まれる。

use crate::{
  document::{
    HirDocument, HirInline, HirInlineKind, HirMath, HirMathKind, HirNode, HirNodeKind, MathVariant, NodeId,
    SourceLocation, SourceMap, Typeface,
  },
  failures::Failures,
  project::{FontType, ProjectPath},
  style::Style,
  typeset::{
    boxing, font,
    glyph_issues::{MissingMathGlyph, VariationSequenceFallback},
    lowering,
    lowering::{DelimiterGlyphs, QuantityPiece},
  },
};

/// 文書が数式フォントで組む字を文書順に `has_glyph` へ問い、偽を返した字を使った箇所ごとに集める。あわせて、組むクラスタの
/// 異体字列（基本の字形はある字と、その直後の異体字セレクタ）を `has_variation` へ問い、偽なら警告を文書順に集める
///
/// 同じ位置で同じ字（同じクラスタ）を何度使っても 1 件にする。`style` は定理クラスの `qed_mark` を引くスタイル、
/// `font_path` は診断に載せる数式フォントのパス。組の第 2 要素は警告で、欠けた字があっても返す。
///
/// # Errors
///
/// 欠けた字が 1 つでもあれば、組の第 1 要素がその全件を文書順（ソースの宣言順・ソース内の出現順）で持つ。
pub(super) fn check(
  document: &HirDocument,
  style: &Style,
  has_glyph: &dyn Fn(char) -> bool,
  has_variation: &dyn Fn(char, char) -> bool,
  font_path: &ProjectPath,
) -> (Result<(), Failures<MissingMathGlyph>>, Vec<VariationSequenceFallback>) {
  let mut checker = Checker {
    style,
    has_glyph,
    has_variation,
    source_map: document.source_map(),
    font_path,
    missing: Vec::new(),
    variations: Vec::new(),
  };
  for nodes in document.source_nodes() {
    checker.nodes(nodes);
  }
  let warnings = checker
    .variations
    .into_iter()
    .map(|(cluster, location)| return VariationSequenceFallback::math(cluster, location, font_path))
    .collect();
  return (
    match Failures::from_vec(checker.missing) {
      Some(failures) => Err(failures),
      None => Ok(()),
    },
    warnings,
  );
}

/// HIR を文書順に走査し、欠けた字の診断を積む
struct Checker<'a> {
  /// 定理クラスの `qed_mark` を引くスタイル
  style: &'a Style,
  /// 数式フォントが基本の字形を持つか
  has_glyph: &'a dyn Fn(char) -> bool,
  /// 数式フォントが異体字列（基底, 異体字セレクタ）を写すか
  has_variation: &'a dyn Fn(char, char) -> bool,
  /// 診断位置を引く位置表
  source_map: &'a SourceMap,
  /// 診断に載せる数式フォントのパス
  font_path: &'a ProjectPath,
  /// 見つかった欠落（文書順）
  missing: Vec<MissingMathGlyph>,
  /// 写せない異体字列を含むクラスタ（数式フォントで組む字の列）と、その位置（文書順・重複なし）
  variations: Vec<(String, SourceLocation)>,
}

impl Checker<'_> {
  /// ブロックノード列を走査する
  fn nodes(&mut self, nodes: &[HirNode]) {
    for node in nodes {
      self.node(node);
    }
    return;
  }

  /// ブロックノード 1 つを走査する
  fn node(&mut self, node: &HirNode) {
    match &node.kind {
      HirNodeKind::Heading(heading) => self.inlines(&heading.title),
      HirNodeKind::Paragraph(inlines) => self.inlines(inlines),
      HirNodeKind::List(list) => {
        for item in &list.items {
          self.nodes(&item.body);
        }
      },
      HirNodeKind::MathBlock(math) => {
        let delimiters = lowering::delimiter_glyphs(math.kind);
        if let Some(left) = delimiters.left {
          self.direct(node.id, left);
        }
        for row in &math.rows {
          for cell in &row.cells {
            self.math_list(cell, None);
          }
        }
        if let Some(right) = delimiters.right {
          self.direct(node.id, right);
        }
      },
      HirNodeKind::Figure(figure) => {
        for caption in figure.captions() {
          self.inlines(caption);
        }
      },
      HirNodeKind::Table(table) => {
        for row in table.head.iter().chain(table.rows.iter()) {
          for cell in &row.cells {
            self.inlines(&cell.content);
          }
        }
        if let Some(caption) = &table.caption {
          self.inlines(caption);
        }
      },
      HirNodeKind::Theorem(theorem) => {
        self.nodes(&theorem.body);
        if let Some(qed_mark) = self.style.theorems[theorem.class].qed_mark.as_deref() {
          for (glyph, chars) in lowering::math_text_clusters(qed_mark) {
            if boxing::char_font_type(Typeface::Math, glyph) == FontType::Math {
              self.require(node.id, glyph, || {
                return "set as `qed_mark` from style.toml at the end of a proof".to_string();
              });
              self.variation(node.id, glyph, &chars);
            }
          }
        }
      },
      HirNodeKind::Quote(quote) => self.nodes(&quote.body),
      HirNodeKind::Flush(flush) => self.nodes(&flush.body),
      HirNodeKind::CodeBlock(_) | HirNodeKind::PageBreak | HirNodeKind::Space(_) => {},
    }
    return;
  }

  /// インラインノード列を走査する
  fn inlines(&mut self, inlines: &[HirInline]) {
    for inline in inlines {
      match &inline.kind {
        HirInlineKind::Math(math) => self.math_list(math, None),
        HirInlineKind::Number(numeral) => {
          self.quantity(inline.id, &lowering::number_pieces(numeral, &self.style.quantity));
        },
        HirInlineKind::Unit(factors) => self.quantity(inline.id, &lowering::unit_pieces(factors, &self.style.quantity)),
        HirInlineKind::Quantity { numeral, unit } => {
          self.quantity(inline.id, &lowering::quantity_pieces(numeral, unit, &self.style.quantity));
        },
        HirInlineKind::Styled { children, .. }
        | HirInlineKind::Colored { children, .. }
        | HirInlineKind::Link { children, .. }
        | HirInlineKind::Footnote { body: children, .. } => self.inlines(children),
        HirInlineKind::Text(_)
        | HirInlineKind::Code(_)
        | HirInlineKind::Symbol(_)
        | HirInlineKind::LineBreak
        | HirInlineKind::NoIndent
        | HirInlineKind::Ref { .. }
        | HirInlineKind::RefList { .. }
        | HirInlineKind::RefRange { .. }
        | HirInlineKind::Cite { .. }
        | HirInlineKind::Index { .. } => {},
      }
    }
    return;
  }

  /// 数式ノード列を、継承中の字形 variant `variant` で走査する
  fn math_list(&mut self, nodes: &[HirMath], variant: Option<MathVariant>) {
    for node in nodes {
      self.math(node, variant);
    }
    return;
  }

  /// 数式ノード 1 つを走査する（字形 variant はスクリプト・分数・根号・アクセント・括弧・線の中身へも継承する）
  fn math(&mut self, node: &HirMath, variant: Option<MathVariant>) {
    match &node.kind {
      HirMathKind::Text(text) | HirMathKind::Symbol { text, .. } => {
        for (written, chars) in lowering::math_text_clusters(text) {
          let glyph = lowering::translate_math_char(written, variant);
          if self.routed(node.id, written, glyph) {
            self.variation(node.id, glyph, &chars);
          }
        }
      },
      // 演算子名は字形 variant を読まず立体の ASCII のまま組み、語の区切りの半角空白は字ではなく細アキ
      HirMathKind::OperatorName { text, .. } => {
        for written in text.chars().filter(|&ch| return ch != ' ') {
          self.routed(node.id, written, written);
        }
      },
      // 明示アキは字を持たず、文章は本文の書体で組むので、どちらも数式フォントの字を要求しない
      HirMathKind::Space(_) | HirMathKind::Prose(_) => {},
      // 数値・単位は字形 variant を読まず、書体は `[quantity].typeface` だけで決まる
      HirMathKind::Number(numeral) => self.quantity(node.id, &lowering::number_pieces(numeral, &self.style.quantity)),
      HirMathKind::Unit(factors) => self.quantity(node.id, &lowering::unit_pieces(factors, &self.style.quantity)),
      HirMathKind::Quantity { numeral, unit } => {
        self.quantity(node.id, &lowering::quantity_pieces(numeral, unit, &self.style.quantity));
      },
      HirMathKind::Group(children) => self.math_list(children, variant),
      HirMathKind::Superscript(inner) | HirMathKind::Subscript(inner) => self.math(inner, variant),
      HirMathKind::Frac { numer, denom } => {
        self.math(numer, variant);
        self.math(denom, variant);
      },
      HirMathKind::Binom { top, bottom } => {
        self.written(node.id, '(', '(');
        self.math(top, variant);
        self.math(bottom, variant);
        self.written(node.id, ')', ')');
      },
      HirMathKind::Sqrt { index, radicand } => {
        self.direct(node.id, boxing::RADICAL_SIGN);
        if let Some(index) = index {
          self.math(index, variant);
        }
        self.math(radicand, variant);
      },
      HirMathKind::Accent { accent, base, .. } => {
        self.written(node.id, *accent, *accent);
        self.math(base, variant);
      },
      HirMathKind::Fenced {
        open,
        close,
        segments,
      } => {
        self.written(node.id, *open, *open);
        for (index, segment) in segments.iter().enumerate() {
          if index > 0 {
            self.direct(node.id, boxing::FENCE_DIVIDER);
          }
          self.math_list(segment, variant);
        }
        self.written(node.id, *close, *close);
      },
      HirMathKind::Bar { body, .. } => self.math(body, variant),
      HirMathKind::Matrix { delimiter, rows } => {
        self.array(node.id, lowering::matrix_delimiter_glyphs(*delimiter), rows, variant);
      },
      HirMathKind::Cases { rows } => self.array(node.id, lowering::CASES_DELIMITERS, rows, variant),
      HirMathKind::Styled {
        variant: inner,
        children,
      } => self.math_list(children, Some(*inner)),
    }
    return;
  }

  /// 数値・単位（箇所 `site`）を `[quantity].typeface` が数式フォントのときだけ、書式どおりに組む部品 `pieces` の字（上付きの
  /// 字を含む）で要求する
  fn quantity(&mut self, site: NodeId, pieces: &[QuantityPiece]) {
    if self.style.quantity.typeface != Typeface::Math {
      return;
    }
    for piece in pieces {
      match piece {
        QuantityPiece::Text(text) | QuantityPiece::Superscript(text) => {
          for ch in text.chars() {
            self.routed(site, ch, ch);
          }
        },
        QuantityPiece::Space(_) => {},
      }
    }
    return;
  }

  /// 埋め込んだ行列・場合分け（箇所 `site`）の左の括弧・セル・右の括弧を、組む順に走査する
  fn array(
    &mut self,
    site: NodeId,
    delimiters: DelimiterGlyphs,
    rows: &[Vec<Vec<HirMath>>],
    variant: Option<MathVariant>,
  ) {
    if let Some(left) = delimiters.left {
      self.direct(site, left);
    }
    for cell in rows.iter().flatten() {
      self.math_list(cell, variant);
    }
    if let Some(right) = delimiters.right {
      self.direct(site, right);
    }
    return;
  }

  /// 振り分けを経ず数式フォントで組む字の列 `text` を、箇所 `site` で要求する
  fn direct(&mut self, site: NodeId, text: &str) {
    for glyph in text.chars() {
      self.written(site, glyph, glyph);
    }
    return;
  }

  /// テキストとして組む字 `glyph`（ソースの字 `written` を写したもの）を、数式フォントへ振り分けるときだけ要求し、
  /// 振り分けたかを返す
  fn routed(&mut self, site: NodeId, written: char, glyph: char) -> bool {
    if boxing::char_font_type(Typeface::Math, glyph) == FontType::Math {
      self.written(site, written, glyph);
      return true;
    }
    return false;
  }

  /// 数式フォントで組むクラスタ（ソースの字の列 `chars`、先頭の字は `glyph` として組む）の 2 字目が異体字セレクタで、
  /// `glyph` の基本の字形はあるのにその異体字列を数式フォントが写さなければ、箇所 `site` の警告を積む（同じ位置・同じ
  /// クラスタは 1 件）
  fn variation(&mut self, site: NodeId, glyph: char, chars: &[char]) {
    let Some(&selector) = chars.get(1) else {
      return;
    };
    if !font::is_variation_selector(selector) || !(self.has_glyph)(glyph) || (self.has_variation)(glyph, selector) {
      return;
    }
    let cluster: String = [glyph, selector].into_iter().collect();
    let entry = (cluster, self.source_map.location(site));
    if !self.variations.contains(&entry) {
      self.variations.push(entry);
    }
    return;
  }

  /// ソースの字 `written` を写した字 `glyph`（写していなければ同じ字）を箇所 `site` で要求する
  fn written(&mut self, site: NodeId, written: char, glyph: char) {
    self.require(site, glyph, || {
      return if written == glyph {
        "used here".to_string()
      } else {
        format!("`{written}` is set as {glyph}")
      };
    });
    return;
  }

  /// 数式フォントで組む字 `glyph` の基本の字形を要求し、無ければ箇所 `site` の診断をラベル `label` で積む（同じ位置・
  /// 同じ字・同じラベルの診断は 1 件にする）
  fn require(&mut self, site: NodeId, glyph: char, label: impl FnOnce() -> String) {
    if (self.has_glyph)(glyph) {
      return;
    }
    let missing = MissingMathGlyph::new(self.source_map.location(site), glyph, label(), self.font_path);
    if !self.missing.contains(&missing) {
      self.missing.push(missing);
    }
    return;
  }
}

#[cfg(test)]
mod tests {
  use std::cell::RefCell;

  use super::check;
  use crate::{
    document::{HirDocument, Typeface},
    frontend::test_support,
    project::ProjectPath,
    source::SourceId,
    style::Style,
  };

  /// 診断のパスに載せる数式フォント（テストでは実在しなくてよい）
  fn font_path() -> ProjectPath { return ProjectPath::new("fonts/math.otf"); }

  /// ソース 1 本をパースして文書にする
  fn document(source: &str) -> HirDocument {
    let hir = test_support::parse_for_test(source, SourceId::new(0)).expect("パースに成功するはず");
    return HirDocument::assemble(vec![hir]);
  }

  /// `absent` の字だけを持たない数式フォントで検査し、診断を（字, 位置のソース文字列, ラベル）の文書順で返す
  fn missing(source: &str, absent: &[char]) -> Vec<(char, String, String)> {
    let (Err(failures), _) = check(
      &document(source),
      &Style::default(),
      &|ch| return !absent.contains(&ch),
      &|_, _| return true,
      &font_path(),
    ) else {
      return Vec::new();
    };
    return failures
      .into_iter()
      .map(|error| {
        let start = error.span.offset();
        return (error.glyph, source[start..start + error.span.len()].to_string(), error.label);
      })
      .collect();
  }

  /// 何でも持つ数式フォントで検査し、問い合わせた字を順に返す
  fn queried(source: &str) -> Vec<char> {
    let asked = RefCell::new(Vec::new());
    let (result, _) = check(
      &document(source),
      &Style::default(),
      &|ch| {
        asked.borrow_mut().push(ch);
        return true;
      },
      &|_, _| return true,
      &font_path(),
    );
    assert!(result.is_ok(), "全字を持つフォントなら欠落は無いはず");
    return asked.into_inner();
  }

  #[test]
  fn number_requests_its_characters_when_the_typeface_is_math() {
    let found = missing("\\num{-1.5e3} と $\\num{2e3}$", &['\u{2212}', '\u{00D7}']);

    let sites: Vec<(char, String)> = found.into_iter().map(|(glyph, site, _)| return (glyph, site)).collect();
    assert_eq!(
      sites,
      vec![
        ('\u{2212}', "\\num{-1.5e3}".to_string()),
        ('\u{00D7}', "\\num{-1.5e3}".to_string()),
        ('\u{00D7}', "\\num{2e3}".to_string()),
      ]
    );
  }

  #[test]
  fn unit_requests_its_characters_when_the_typeface_is_math() {
    let found = missing("\\unit{k\\Omega}", &['\u{03A9}']);

    let sites: Vec<(char, String)> = found.into_iter().map(|(glyph, site, _)| return (glyph, site)).collect();
    assert_eq!(sites, vec![('\u{03A9}', "\\unit{k\\Omega}".to_string())]);
  }

  #[test]
  fn number_is_not_checked_against_the_math_font_for_a_text_typeface() {
    let mut style = Style::default();
    style.quantity.typeface = Typeface::Serif;

    let (result, _) = check(
      &document("\\num{-1.5e3} と $\\num{2e3}$"),
      &style,
      &|_| return false,
      &|_, _| return true,
      &font_path(),
    );

    assert!(result.is_ok(), "本文用の枠の字は数式フォントに問わない");
  }

  #[test]
  fn mapped_alphanumeric_is_reported_with_the_written_char() {
    let found = missing("$x$", &['\u{1D465}']);

    assert_eq!(found, vec![('\u{1D465}', "x".to_string(), "`x` is set as \u{1D465}".to_string())]);
  }

  #[test]
  fn unmapped_char_is_reported_at_its_text() {
    let found = missing("$\u{0E01}$", &['\u{0E01}']);

    assert_eq!(found, vec![('\u{0E01}', "\u{0E01}".to_string(), "used here".to_string())]);
  }

  #[test]
  fn command_glyphs_are_reported_at_their_command() {
    let source = "$\\leq\\sqrt{2}\\hat{1}\\paren{2}$";

    let found = missing(source, &['≤', '√', '\u{0302}', '(', ')']);

    let sites: Vec<(char, String)> = found.into_iter().map(|(glyph, site, _)| return (glyph, site)).collect();
    assert_eq!(
      sites,
      vec![
        ('≤', "\\leq".to_string()),
        ('√', "\\sqrt{2}".to_string()),
        ('\u{0302}', "\\hat{1}".to_string()),
        ('(', "\\paren{2}".to_string()),
        (')', "\\paren{2}".to_string()),
      ]
    );
  }

  #[test]
  fn fence_glyphs_are_reported_at_their_command() {
    let source = "$\\anglebracket{2}$";

    let found = missing(source, &['\u{27E8}', '\u{27E9}']);

    let sites: Vec<(char, String)> = found.into_iter().map(|(glyph, site, _)| return (glyph, site)).collect();
    assert_eq!(
      sites,
      vec![
        ('\u{27E8}', "\\anglebracket{2}".to_string()),
        ('\u{27E9}', "\\anglebracket{2}".to_string()),
      ]
    );
  }

  #[test]
  fn fence_divider_glyph_is_reported_at_its_fence() {
    let found = missing("$\\paren{a \\given b}$", &['|']);

    let sites: Vec<(char, String)> = found.into_iter().map(|(glyph, site, _)| return (glyph, site)).collect();
    assert_eq!(sites, vec![('|', "\\paren{a \\given b}".to_string())]);
  }

  #[test]
  fn block_delimiters_are_reported_at_their_environment() {
    let source = "\\begin{cases}\n1 & 2\n\\end{cases}\n\n\\begin{matrix}[delimiter=paren]\n1\n\\end{matrix}\n";

    let found = missing(source, &['{', '(', ')']);

    let sites: Vec<(char, bool)> = found
      .iter()
      .map(|(glyph, site, _)| {
        return (*glyph, site.starts_with("\\begin{cases}") || site.starts_with("\\begin{matrix}"));
      })
      .collect();
    assert_eq!(sites, vec![('{', true), ('(', true), (')', true)]);
  }

  #[test]
  fn repeated_missing_char_in_one_text_is_reported_once() {
    let found = missing("$\u{0E01}\u{0E01}$ $\u{0E01}$", &['\u{0E01}']);

    assert_eq!(found.len(), 2, "同じ位置の同じ字は 1 件、別の数式の同じ字は別の 1 件: {found:?}");
  }

  #[test]
  fn missing_chars_are_reported_in_document_order() {
    let found = missing("$\u{0E02}$ と $\u{0E01}$ と $\u{0E02}$", &['\u{0E01}', '\u{0E02}']);

    let glyphs: Vec<char> = found.into_iter().map(|(glyph, _, _)| return glyph).collect();
    assert_eq!(glyphs, vec!['\u{0E02}', '\u{0E01}', '\u{0E02}']);
  }

  #[test]
  fn unused_missing_chars_do_not_fail() {
    let found = missing("$x + 1$", &['\u{0E01}', '√']);

    assert_eq!(found, Vec::new());
  }

  #[test]
  fn japanese_chars_are_routed_away_from_the_math_font() {
    let asked = queried("$v_{速度}$");

    assert_eq!(asked, vec!['\u{1D463}']);
  }

  #[test]
  fn only_the_first_char_of_each_cluster_is_queried() {
    let asked = queried("$=\u{0338}$ $\\mathcalligraphic{A}$ $x\u{0302}$");

    assert_eq!(asked, vec!['=', '\u{1D49C}', '\u{1D465}']);
  }

  #[test]
  fn operator_names_are_queried_upright_without_the_word_space() {
    let asked = queried("$\\mathbold{+\\limsup}$");

    assert_eq!(asked, vec!['+', 'l', 'i', 'm', 's', 'u', 'p']);
  }

  #[test]
  fn only_base_glyphs_are_queried() {
    let asked = queried("\\begin{equation}\n\\sum_{i} x^{2} \\hat{y}\n\\end{equation}\n");

    assert_eq!(asked, vec!['∑', '\u{1D456}', '\u{1D465}', '2', '\u{0302}', '\u{1D466}']);
  }

  #[test]
  fn math_in_nested_containers_is_checked() {
    let source = concat!(
      "\\section{見出し $\u{0E01}$}\n\n",
      "本文\\footnote{脚注 $\u{0E01}$}。\n\n",
      "\\begin{itemize}\n\\item{項目 $\u{0E01}$}\n\\end{itemize}\n\n",
      "\\begin{table}\n\\caption{表 $\u{0E01}$}\n\\row{$\u{0E01}$}\n\\end{table}\n",
    );

    let found = missing(source, &['\u{0E01}']);

    assert_eq!(found.len(), 5, "見出し・脚注・箇条書き・キャプション・表のセルの 5 箇所: {found:?}");
  }

  #[test]
  fn qed_mark_is_reported_at_the_proof() {
    let source = "\\begin{proof}\n本文\n\\end{proof}\n";

    let found = missing(source, &['□']);

    let sites: Vec<(char, bool, String)> = found
      .into_iter()
      .map(|(glyph, site, label)| return (glyph, site.starts_with("\\begin{proof}"), label))
      .collect();
    assert_eq!(sites, vec![('□', true, "set as `qed_mark` from style.toml at the end of a proof".to_string())]);
  }

  #[test]
  fn message_shows_the_glyph_and_its_code_point() {
    let (Err(failures), _) =
      check(&document("$x$"), &Style::default(), &|_| return false, &|_, _| return true, &font_path())
    else {
      panic!("字を持たないフォントなら失敗するはず");
    };

    assert_eq!(failures.first().to_string(), "the math font has no glyph for `\u{1D465}` (U+1D465)");
  }
  /// 異体字列を写さない（`supported` に無い）数式フォントで検査し、警告の文言を文書順で返す
  fn variation_warnings(source: &str, supported: &[(char, char)]) -> Vec<String> {
    let (result, warnings) = check(
      &document(source),
      &Style::default(),
      &|ch| return ch != '\u{0E01}',
      &|base, selector| return supported.contains(&(base, selector)),
      &font_path(),
    );
    assert!(result.is_ok() || source.contains('\u{0E01}'), "基本の字形はあるはず");
    return warnings.into_iter().map(|warning| return warning.to_string()).collect();
  }

  #[test]
  fn unsupported_variation_sequence_warns_with_the_mapped_char() {
    let warnings = variation_warnings("$x\u{FE00}$ $x\u{FE00}$", &[]);

    assert_eq!(warnings.len(), 2, "別の数式の同じ異体字列は別の 1 件: {warnings:?}");
    assert!(warnings[0].contains("U+1D465 U+FE00"), "数式用英数字へ写した字の異体字列を示すはず: {warnings:?}");
  }

  #[test]
  fn supported_variation_sequence_does_not_warn() {
    assert_eq!(variation_warnings("$x\u{FE00}$", &[('\u{1D465}', '\u{FE00}')]), Vec::<String>::new());
  }

  #[test]
  fn variation_sequence_of_a_missing_char_is_not_warned() {
    // 基本の字形が無い字は欠落のエラーだけを出す（異体字列の警告と重ねない）
    assert_eq!(variation_warnings("$\u{0E01}\u{FE00}$", &[]), Vec::<String>::new());
  }

  #[test]
  fn variation_sequence_of_a_japanese_char_is_left_to_the_text_slot() {
    assert_eq!(variation_warnings("$\u{6F22}\u{E0102}$", &[]), Vec::<String>::new(), "和文は明朝体の枠が組む");
  }
}
