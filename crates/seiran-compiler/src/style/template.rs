//! 書式テンプレート（`{name}` プレースホルダを含む style.toml 文字列）の解析・検証・展開。
//!
//! テンプレートは style.toml の読込時に 1 回だけ解析され、以降は解析済みの値型として持ち回る。
//! 波括弧はプレースホルダ専用で、リテラルやエスケープ（`{{`）は扱わない。
//!
//! 用途ごとに「どのプレースホルダを書けるか」が違うため、private な共通実装 [`Analyzed`] の上に
//! 用途別の具体型（[`NumberTitleTemplate`] 等）を載せる。caller はこの具体型の
//! `expand` だけを使い、テンプレートの文法や許可リストを知らない。
//!
//! 解析は失敗しない。不正な波括弧・未知のプレースホルダは値の中に「問題」として溜め、
//! `garde` の検証違反として `style::validate_values` が他フィールドの違反と一括で報告する。
//!
//! 展開は検証を通った値にだけ許可する。問題を持つテンプレートが `expand` へ届いたら、それは
//! `style::parse` / `validate_values` の上流保証が破れているので `unreachable!` で落とす。

use std::ops::Range;

use garde::{Path, Report, Validate};
use serde::{Deserialize, Deserializer};

use crate::style::counter::CounterName;

/// 用途別プレースホルダ集合が満たす性質
///
/// 「どの名前を書けるか」「空テンプレートを許すか」「どの名前が必須か」の 3 点だけが用途ごとの差分。
trait Placeholder: Sized + PartialEq {
  /// 空文字列のテンプレートを許可するか（走り文スロットだけが `true`）
  const ALLOW_EMPTY: bool;

  /// 少なくとも 1 回は書かれていなければならないプレースホルダ名（無ければ解析が問題を積む）
  const REQUIRED: &'static [&'static str];

  /// プレースホルダ名を値へ写す。この用途で使えない名前は `None`
  fn from_name(name: &str) -> Option<Self>;
}

/// 解析済みテンプレート 1 本（元文字列・区間列・解析時に見つけた問題）
#[derive(Debug, Clone, PartialEq, Eq)]
struct Analyzed<P> {
  /// TOML に書かれた元の文字列。`as_str` が返す唯一の真実
  source: String,
  /// 解析結果の区間列。`Literal` は [`Analyzed::source`] 上の byte range
  parts: Vec<Part<P>>,
  /// 解析時に見つけた問題（空なら健全）
  problems: Vec<String>,
}

/// 解析済みテンプレートを構成する 1 区間
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part<P> {
  /// そのまま出力する、元文字列上の範囲
  Literal(Range<usize>),
  /// 用途別プレースホルダ
  Placeholder(P),
}

impl<P: Placeholder> Analyzed<P> {
  /// テンプレート文字列を 1 走査で区間列へ分解する（失敗せず、問題は値に溜める）
  ///
  /// 不正な波括弧（未閉じ `{`・対応しない `}`・空 `{}`・ネスト）と未知の名前を、
  /// 現れた順に [`Analyzed::problems`] へ積む。問題のある箇所の原文はリテラルとして
  /// 区間列に残すが、そのテンプレートは検証で弾かれるため展開へは届かない。
  fn parse(source: &str) -> Self {
    let mut parts: Vec<Part<P>> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    let mut literal_start: usize = 0;
    let mut chars = source.char_indices().peekable();

    while let Some((index, ch)) = chars.next() {
      if ch == '}' {
        problems.push("has an unmatched `}`".to_string());
        continue;
      }
      if ch != '{' {
        continue;
      }

      push_literal(&mut parts, literal_start..index);
      let name_start = index + '{'.len_utf8();
      let mut name_end = name_start;
      let mut closed = false;
      let mut nested = false;
      while let Some(&(next_index, next_ch)) = chars.peek() {
        if next_ch == '}' {
          chars.next();
          name_end = next_index;
          closed = true;
          break;
        }
        if next_ch == '{' {
          name_end = next_index;
          nested = true;
          break;
        }
        chars.next();
        name_end = next_index + next_ch.len_utf8();
      }

      // 問題があった箇所は原文（'{' を含む）をリテラル扱いへ戻す
      literal_start = index;
      if nested {
        // 内側の '{' は外側ループが改めて処理する（そこでも未閉じ等として検出される）。
        problems.push("has a nested placeholder (`{` inside `{`)".to_string());
        continue;
      }
      if !closed {
        problems.push("has an unclosed `{`".to_string());
        // 以降は構文として解釈できないため走査を打ち切る。
        break;
      }

      let name = &source[name_start..name_end];
      if name.is_empty() {
        problems.push("has an empty placeholder `{}`".to_string());
        continue;
      }
      let Some(placeholder) = P::from_name(name) else {
        problems.push(format!("has an unknown placeholder `{{{name}}}`"));
        continue;
      };
      parts.push(Part::Placeholder(placeholder));
      literal_start = name_end + '}'.len_utf8();
    }

    push_literal(&mut parts, literal_start..source.len());
    for &required in P::REQUIRED {
      let required_placeholder = P::from_name(required).expect(
        "names listed in REQUIRED are understood by from_name of the same Placeholder (the mapping on the \
                 implementation side keeps them aligned)",
      );
      let present = parts
        .iter()
        .any(|part| return matches!(part, Part::Placeholder(found) if *found == required_placeholder));
      if !present {
        problems.push(format!("is missing the required placeholder `{{{required}}}`"));
      }
    }
    return Analyzed {
      source: source.to_string(),
      parts,
      problems,
    };
  }

  /// 溜めた問題（と空テンプレート違反）を `garde` のフィールド違反として報告する
  ///
  /// 1 テンプレート ＝ 違反 1 件にまとめる（複数の問題は `"; "` 区切りで 1 メッセージに繋ぐ）。
  fn validate_into(&self, parent: &mut dyn FnMut() -> Path, report: &mut Report) {
    if !P::ALLOW_EMPTY && self.source.is_empty() {
      report.append(parent(), garde::Error::new("must not be empty"));
      return;
    }
    if self.problems.is_empty() {
      return;
    }
    report.append(parent(), garde::Error::new(self.problems.join("; ")));
  }
}

impl<P> Analyzed<P> {
  /// TOML に書かれた元の文字列
  fn as_str(&self) -> &str { return &self.source; }

  /// 解析時の問題が残っていないこと（＝検証を通った値であること）を確かめる
  fn ensure_validated(&self) {
    if !self.problems.is_empty() {
      unreachable!(
        "only validated templates reach expansion (style::parse / validate_values guarantee this): {}",
        self.source
      );
    }
  }

  /// すべてのプレースホルダを文字列へ解決し、1 本の文字列にする（単一パス）
  ///
  /// 解決結果は再解析しないので、値に `{page}` 等が含まれていても展開されない。
  fn expand_to_string(&self, mut resolve: impl FnMut(&P) -> String) -> String {
    self.ensure_validated();
    let mut out = String::new();
    for part in &self.parts {
      match part {
        Part::Literal(range) => out.push_str(&self.source[range.clone()]),
        Part::Placeholder(placeholder) => out.push_str(&resolve(placeholder)),
      }
    }
    return out;
  }
}

/// 空でない範囲だけをリテラル区間として積む
fn push_literal<P>(parts: &mut Vec<Part<P>>, range: Range<usize>) {
  if range.is_empty() {
    return;
  }
  parts.push(Part::Literal(range));
}

/// 溜めたリテラル文字列を出力型へ変換して書き出し、バッファを空にする
fn flush_literal<T>(nodes: &mut Vec<T>, buffer: &mut String, literal: &mut impl FnMut(&str) -> T) {
  if buffer.is_empty() {
    return;
  }
  nodes.push(literal(buffer));
  buffer.clear();
}

/// 用途別テンプレート型の共通実装（newtype・解析・`serde`・`garde`）を生成する
macro_rules! define_template {
  ($(#[$meta:meta])* $name:ident($placeholder:ty)) => {
    $(#[$meta])*
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct $name(Analyzed<$placeholder>);

    impl $name {
      /// テンプレート文字列を解析する（解析は失敗せず、問題は検証で報告される）
      #[must_use]
      pub(crate) fn parse(source: &str) -> Self { return Self(Analyzed::parse(source)); }

      /// TOML に書かれた元の文字列（テスト専用）
      #[cfg(test)]
      #[must_use]
      pub(super) fn as_str(&self) -> &str { return self.0.as_str(); }
    }

    impl<'de> Deserialize<'de> for $name {
      fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        return Ok(Self::parse(&String::deserialize(deserializer)?));
      }
    }

    impl Validate for $name {
      type Context = ();

      fn validate_into(&self, _: &Self::Context, parent: &mut dyn FnMut() -> Path, report: &mut Report) {
        self.0.validate_into(parent, report);
      }
    }
  };
}

/// 見出し・図表キャプション書式で使えるプレースホルダ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumberTitlePlaceholder {
  /// `{number}` — 採番された表示番号
  Number,
  /// `{title}` — 見出し・キャプション本文
  Title,
}

impl Placeholder for NumberTitlePlaceholder {
  const ALLOW_EMPTY: bool = false;
  const REQUIRED: &'static [&'static str] = &[];

  fn from_name(name: &str) -> Option<Self> {
    return match name {
      "number" => Some(Self::Number),
      "title" => Some(Self::Title),
      _ => None,
    };
  }
}

/// 番号だけを埋める書式（数式タグ・脚注マーカー・順序付きリストのマーカー）のプレースホルダ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumberPlaceholder {
  /// `{number}` — 採番された表示番号
  Number,
}

impl Placeholder for NumberPlaceholder {
  const ALLOW_EMPTY: bool = false;
  const REQUIRED: &'static [&'static str] = &[];

  fn from_name(name: &str) -> Option<Self> {
    return match name {
      "number" => Some(Self::Number),
      _ => None,
    };
  }
}

/// カウンタ番号書式（`number_format`）で使えるプレースホルダ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CounterPlaceholder {
  /// `{n}` — このテンプレートを持つカウンタ自身の値
  Own,
  /// `{<counter_name>}` — 採番時点のそのカウンタの値（リセット関係に依らずどのカウンタも指せる）
  Counter(CounterName),
}

impl Placeholder for CounterPlaceholder {
  const ALLOW_EMPTY: bool = false;
  const REQUIRED: &'static [&'static str] = &[];

  fn from_name(name: &str) -> Option<Self> {
    if name == "n" {
      return Some(Self::Own);
    }
    return name.parse::<CounterName>().ok().map(Self::Counter);
  }
}

/// 参照書式（`ref_format`）で使えるプレースホルダ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefPlaceholder {
  /// `{number}` — 参照先の表示番号
  Number,
  /// `{display_name}` — 参照先カウンタの表示名（「図」「Theorem」等）
  DisplayName,
}

impl Placeholder for RefPlaceholder {
  const ALLOW_EMPTY: bool = false;
  const REQUIRED: &'static [&'static str] = &["number"];

  fn from_name(name: &str) -> Option<Self> {
    return match name {
      "number" => Some(Self::Number),
      "display_name" => Some(Self::DisplayName),
      _ => None,
    };
  }
}

/// 参照 1 件の番号書式（`ref_number_format`）で使えるプレースホルダ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefNumberPlaceholder {
  /// `{number}` — 参照先の表示番号
  Number,
}

impl Placeholder for RefNumberPlaceholder {
  const ALLOW_EMPTY: bool = false;
  const REQUIRED: &'static [&'static str] = &["number"];

  fn from_name(name: &str) -> Option<Self> {
    return match name {
      "number" => Some(Self::Number),
      _ => None,
    };
  }
}

/// 定理見出し書式で使えるプレースホルダ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TheoremHeadingPlaceholder {
  /// `{display_name}` — 定理クラスの表示名
  DisplayName,
  /// `{number}` — 採番された表示番号
  Number,
  /// `{title}` — 定理に付けられたタイトル
  Title,
  /// `{of}` — proof の証明対象への参照表示
  Of,
}

impl Placeholder for TheoremHeadingPlaceholder {
  const ALLOW_EMPTY: bool = false;
  const REQUIRED: &'static [&'static str] = &[];

  fn from_name(name: &str) -> Option<Self> {
    return match name {
      "display_name" => Some(Self::DisplayName),
      "number" => Some(Self::Number),
      "title" => Some(Self::Title),
      "of" => Some(Self::Of),
      _ => None,
    };
  }
}

/// 走り文（ヘッダー・フッター）スロットで使えるプレースホルダ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunningPlaceholder {
  /// `{page}` — 印字ページ番号
  Page,
  /// `{pages}` — 総ページ数
  Pages,
  /// `{title}` — 文書タイトル
  Title,
  /// `{author}` — 著者
  Author,
  /// `{date}` — 日付
  Date,
  /// `{chapter}` — そのページの章の題目
  Chapter,
  /// `{section}` — そのページの節の題目
  Section,
}

impl Placeholder for RunningPlaceholder {
  const ALLOW_EMPTY: bool = true;
  const REQUIRED: &'static [&'static str] = &[];

  fn from_name(name: &str) -> Option<Self> {
    return match name {
      "page" => Some(Self::Page),
      "pages" => Some(Self::Pages),
      "title" => Some(Self::Title),
      "author" => Some(Self::Author),
      "date" => Some(Self::Date),
      "chapter" => Some(Self::Chapter),
      "section" => Some(Self::Section),
      _ => None,
    };
  }
}

define_template! {
  /// `{number}` / `{title}` を持つ書式（見出し・図表キャプション）
  NumberTitleTemplate(NumberTitlePlaceholder)
}

define_template! {
  /// `{number}` だけを持つ書式（数式タグ・脚注マーカー・順序付きリストのマーカー）
  NumberTemplate(NumberPlaceholder)
}

define_template! {
  /// `{n}` / `{<counter_name>}` を持つ書式（カウンタ・定理の `number_format`）
  CounterTemplate(CounterPlaceholder)
}

define_template! {
  /// `{number}` / `{display_name}` を持つ書式（カウンタの `ref_format`。`{number}` は必須）
  RefTemplate(RefPlaceholder)
}

define_template! {
  /// `{number}` だけを持つ書式（カウンタの `ref_number_format`。`{number}` は必須）
  RefNumberTemplate(RefNumberPlaceholder)
}

define_template! {
  /// `{display_name}` / `{number}` / `{title}` / `{of}` を持つ書式（定理見出しの 4 形式）
  TheoremHeadingTemplate(TheoremHeadingPlaceholder)
}

define_template! {
  /// `{page}` / `{pages}` / `{title}` / `{author}` / `{date}` / `{chapter}` / `{section}` を持つ書式（走り文スロット）
  RunningTemplate(RunningPlaceholder)
}

impl NumberTitleTemplate {
  /// 番号とタイトルを埋めて出力型 `T` の列に展開する
  ///
  /// `literal` はリテラル区間を出力型へ変換するクロージャ、`title` は `{title}` の位置で
  /// タイトルを生成するクロージャ。`title` はテンプレート中の `{title}` の出現回数ぶんだけ、
  /// 出現したときにだけ呼ぶ（タイトルの生成には `\footnote` の通し index を払い出す副作用が
  /// あるため、出現しないテンプレートで呼ぶと以降の脚注番号がずれる）。
  ///
  /// # Errors
  ///
  /// `title` が失敗したら、その失敗を返して展開を止める。
  pub(crate) fn expand<T, E>(
    &self,
    number: &str,
    mut title: impl FnMut() -> Result<Vec<T>, E>,
    mut literal: impl FnMut(&str) -> T,
  ) -> Result<Vec<T>, E> {
    self.0.ensure_validated();
    let mut nodes: Vec<T> = Vec::new();
    let mut buffer = String::new();
    for part in &self.0.parts {
      match part {
        Part::Literal(range) => buffer.push_str(&self.0.source[range.clone()]),
        Part::Placeholder(NumberTitlePlaceholder::Number) => buffer.push_str(number),
        Part::Placeholder(NumberTitlePlaceholder::Title) => {
          flush_literal(&mut nodes, &mut buffer, &mut literal);
          nodes.extend(title()?);
        },
      }
    }
    flush_literal(&mut nodes, &mut buffer, &mut literal);
    return Ok(nodes);
  }
}

impl NumberTemplate {
  /// `{number}` に表示番号を埋めた文字列を返す
  #[must_use]
  pub(crate) fn expand(&self, number: &str) -> String {
    return self.0.expand_to_string(|placeholder| {
      return match placeholder {
        NumberPlaceholder::Number => number.to_string(),
      };
    });
  }
}

impl CounterTemplate {
  /// 各プレースホルダを `resolve` で表示文字列にし、空になったものを区切りごと除いた結果を返す
  ///
  /// 区切りは 2 つのプレースホルダに挟まれたリテラルで、直前のプレースホルダの単位として扱う
  /// （`{chapter}.` の `.`、`第{chapter}章` の `章`）。空でないプレースホルダを順に並べ、最後のもの以外の
  /// 後ろにそれぞれの直後の区切りを置く。先頭のプレースホルダより前と最後のプレースホルダより後のリテラルは
  /// 装飾として常に残す。例: `"{chapter}.{n}"` で `{chapter}` が空なら `"1"`。
  ///
  /// カウンタ値の復元（構造値からの名前引き・`number_style` の適用）は caller の責務で、
  /// このテンプレートは「どの位置にどのカウンタを置くか」だけを知っている。
  #[must_use]
  pub(crate) fn expand(&self, mut resolve: impl FnMut(CounterPlaceholder) -> String) -> String {
    let template = &self.0;
    template.ensure_validated();
    // 検証済みのテンプレートは隣り合うリテラルを持たない（解析が `{` の手前までを 1 区間にまとめる）ので、
    // プレースホルダの直後のリテラルは高々 1 つ
    let mut prefix = "";
    let mut units: Vec<(String, &str)> = Vec::new();
    for part in &template.parts {
      match part {
        Part::Literal(range) => {
          let text = &template.source[range.clone()];
          match units.last_mut() {
            Some((_, following)) => *following = text,
            None => prefix = text,
          }
        },
        Part::Placeholder(placeholder) => units.push((resolve(*placeholder), "")),
      }
    }
    let suffix = units.last().map_or("", |(_, following)| return *following);

    let mut out = prefix.to_string();
    let mut shown = units.iter().filter(|(value, _)| return !value.is_empty()).peekable();
    while let Some((value, following)) = shown.next() {
      out.push_str(value);
      if shown.peek().is_some() {
        out.push_str(following);
      }
    }
    out.push_str(suffix);
    return out;
  }
}

impl RefTemplate {
  /// `{number}` / `{display_name}` を埋めた文字列を返す
  #[must_use]
  pub(crate) fn expand(&self, number: &str, display_name: &str) -> String {
    return self.0.expand_to_string(|placeholder| {
      return match placeholder {
        RefPlaceholder::Number => number.to_string(),
        RefPlaceholder::DisplayName => display_name.to_string(),
      };
    });
  }

  /// `{display_name}` を埋め、`{number}` の位置へ `number` の出力を差し込んだ出力型 `T` の列に展開する
  ///
  /// `{display_name}` と地の文字は隣り合う分を 1 つの `literal` にまとめる。`number` は `{number}` が現れるたびに呼ぶ。
  pub(crate) fn expand_pieces<T>(
    &self,
    display_name: &str,
    mut number: impl FnMut() -> Vec<T>,
    mut literal: impl FnMut(&str) -> T,
  ) -> Vec<T> {
    self.0.ensure_validated();
    let mut nodes: Vec<T> = Vec::new();
    let mut buffer = String::new();
    for part in &self.0.parts {
      match part {
        Part::Literal(range) => buffer.push_str(&self.0.source[range.clone()]),
        Part::Placeholder(RefPlaceholder::DisplayName) => buffer.push_str(display_name),
        Part::Placeholder(RefPlaceholder::Number) => {
          flush_literal(&mut nodes, &mut buffer, &mut literal);
          nodes.extend(number());
        },
      }
    }
    flush_literal(&mut nodes, &mut buffer, &mut literal);
    return nodes;
  }
}

impl RefNumberTemplate {
  /// `{number}` に表示番号を埋めた文字列を返す
  #[must_use]
  pub(crate) fn expand(&self, number: &str) -> String {
    return self.0.expand_to_string(|placeholder| {
      return match placeholder {
        RefNumberPlaceholder::Number => number.to_string(),
      };
    });
  }
}

/// 定理見出しテンプレートへ渡す文字列値
#[derive(Debug, Clone, Copy)]
pub(crate) struct TheoremHeadingValues<'a> {
  /// `{display_name}` — 定理クラスの表示名
  pub display_name: &'a str,
  /// `{number}` — 表示番号
  pub number: &'a str,
  /// `{of}` — proof の証明対象への参照表示。`None` のときは空文字列に展開する
  pub of: Option<&'a str>,
}

impl TheoremHeadingTemplate {
  /// 定理見出しを出力型 `T` の列に展開する
  ///
  /// `{title}` の扱いは [`NumberTitleTemplate::expand`] と同じ（出現回数ぶんだけ遅延生成する）。
  /// `{of}` は `\ref` と違いリンクにしないので、前後のリテラルと 1 続きの値として繋ぐ。
  ///
  /// # Errors
  ///
  /// `title` が失敗したら、その失敗を返して展開を止める。
  pub(crate) fn expand<T, E>(
    &self,
    values: TheoremHeadingValues<'_>,
    mut title: impl FnMut() -> Result<Vec<T>, E>,
    mut literal: impl FnMut(&str) -> T,
  ) -> Result<Vec<T>, E> {
    self.0.ensure_validated();
    let mut nodes: Vec<T> = Vec::new();
    let mut buffer = String::new();
    for part in &self.0.parts {
      match part {
        Part::Literal(range) => buffer.push_str(&self.0.source[range.clone()]),
        Part::Placeholder(TheoremHeadingPlaceholder::DisplayName) => buffer.push_str(values.display_name),
        Part::Placeholder(TheoremHeadingPlaceholder::Number) => buffer.push_str(values.number),
        Part::Placeholder(TheoremHeadingPlaceholder::Of) => buffer.push_str(values.of.unwrap_or_default()),
        Part::Placeholder(TheoremHeadingPlaceholder::Title) => {
          flush_literal(&mut nodes, &mut buffer, &mut literal);
          nodes.extend(title()?);
        },
      }
    }
    flush_literal(&mut nodes, &mut buffer, &mut literal);
    return Ok(nodes);
  }
}

/// 走り文テンプレートへ渡す文字列値
#[derive(Debug, Clone, Copy)]
pub(crate) struct RunningValues<'a> {
  /// `{page}` — 印字ページ番号
  pub page: &'a str,
  /// `{pages}` — 総ページ数
  pub pages: &'a str,
  /// `{title}` — 文書タイトル
  pub title: &'a str,
  /// `{author}` — 著者
  pub author: &'a str,
  /// `{date}` — 日付
  pub date: &'a str,
}

impl RunningTemplate {
  /// メタデータとページ番号を地の文字へ埋め、`{chapter}` / `{section}` の位置へ `chapter` / `section` の出力を
  /// 差し込んだ出力型 `T` の列に展開する
  ///
  /// 地の文字と値のトークンは隣り合う分を 1 つの `literal` にまとめる（題目のトークンを含まないテンプレートは
  /// 高々 1 回）。埋めた値は再解析しないので、値に `{page}` 等が含まれていても展開されない。
  pub(crate) fn expand<T>(
    &self,
    values: RunningValues<'_>,
    mut chapter: impl FnMut() -> T,
    mut section: impl FnMut() -> T,
    mut literal: impl FnMut(&str) -> T,
  ) -> Vec<T> {
    self.0.ensure_validated();
    let mut nodes: Vec<T> = Vec::new();
    let mut buffer = String::new();
    for part in &self.0.parts {
      match part {
        Part::Literal(range) => buffer.push_str(&self.0.source[range.clone()]),
        Part::Placeholder(RunningPlaceholder::Page) => buffer.push_str(values.page),
        Part::Placeholder(RunningPlaceholder::Pages) => buffer.push_str(values.pages),
        Part::Placeholder(RunningPlaceholder::Title) => buffer.push_str(values.title),
        Part::Placeholder(RunningPlaceholder::Author) => buffer.push_str(values.author),
        Part::Placeholder(RunningPlaceholder::Date) => buffer.push_str(values.date),
        Part::Placeholder(RunningPlaceholder::Chapter) => {
          flush_literal(&mut nodes, &mut buffer, &mut literal);
          nodes.push(chapter());
        },
        Part::Placeholder(RunningPlaceholder::Section) => {
          flush_literal(&mut nodes, &mut buffer, &mut literal);
          nodes.push(section());
        },
      }
    }
    flush_literal(&mut nodes, &mut buffer, &mut literal);
    return nodes;
  }

  /// `{chapter}` / `{section}` を含むか
  #[must_use]
  pub(crate) fn uses_titles(&self) -> bool {
    return self.0.parts.iter().any(|part| {
      return matches!(part, Part::Placeholder(RunningPlaceholder::Chapter | RunningPlaceholder::Section));
    });
  }

  /// テンプレート文字列が空白のみかどうか
  #[must_use]
  pub(super) fn is_blank(&self) -> bool { return self.0.as_str().trim().is_empty(); }
}

#[cfg(test)]
mod tests {
  use std::convert::Infallible;

  use garde::Validate;
  use itertools::Itertools;
  use strum::VariantArray;

  use super::{
    CounterPlaceholder, CounterTemplate, NumberTemplate, NumberTitleTemplate, RefNumberTemplate, RefTemplate,
    RunningTemplate, RunningValues, TheoremHeadingTemplate, TheoremHeadingValues,
  };
  use crate::style::CounterName;

  /// 検証違反のメッセージを取り出す（違反が無ければ `None`）
  fn violation<T: Validate<Context = ()>>(template: &T) -> Option<String> {
    return template.validate().err().map(|report| {
      return report.iter().map(|(_, error)| return error).join(" / ");
    });
  }

  /// `{title}` をプレーンな文字列ノードとして扱う出力型（構造展開のテスト用）
  #[derive(Debug, PartialEq, Eq)]
  enum Node {
    /// リテラル区間
    Literal(String),
    /// `{title}` の位置で生成されたタイトル
    Title(String),
  }

  #[test]
  fn expands_literals_and_placeholders() {
    let template = NumberTemplate::parse("({number})");

    assert_eq!(template.expand("1.1"), "(1.1)");
    assert_eq!(template.as_str(), "({number})");
  }

  #[test]
  fn expands_japanese_literals_without_breaking_utf8() {
    let template = CounterTemplate::parse("第{n}章・{chapter}節");

    let text = template.expand(|placeholder| {
      return match placeholder {
        CounterPlaceholder::Own => "3".to_string(),
        CounterPlaceholder::Counter(CounterName::Chapter) => "２".to_string(),
        CounterPlaceholder::Counter(_) => String::new(),
      };
    });

    assert_eq!(text, "第3章・２節");
  }

  #[test]
  fn ref_expand_pieces_merges_display_name_into_literals_and_calls_number_per_placeholder() {
    let template = RefTemplate::parse("{display_name} {number}・{number}.");
    let mut calls = 0;

    let pieces = template.expand_pieces(
      "Figures",
      || {
        calls += 1;
        return vec![format!("<{calls}>")];
      },
      str::to_string,
    );

    assert_eq!(pieces, ["Figures ", "<1>", "・", "<2>", "."]);
  }

  /// `{n}` を `"1"`、`{chapter}` / `{section}` を引数の文字列（空文字列は値 0 の表示）に解決して展開する
  fn expand_counter(source: &str, chapter: &str, section: &str) -> String {
    return CounterTemplate::parse(source).expand(|placeholder| {
      return match placeholder {
        CounterPlaceholder::Own => "1".to_string(),
        CounterPlaceholder::Counter(CounterName::Chapter) => chapter.to_string(),
        CounterPlaceholder::Counter(CounterName::Section) => section.to_string(),
        CounterPlaceholder::Counter(_) => String::new(),
      };
    });
  }

  #[test]
  fn empty_counter_is_dropped_with_its_separator() {
    // (テンプレート, chapter, section, 期待値)
    let cases = [
      ("{chapter}.{n}", "", "", "1"),
      ("{chapter}.{n}", "2", "", "2.1"),
      ("{chapter}.{section}.{n}", "1", "", "1.1"),
      ("{chapter}.{section}.{n}", "", "2", "2.1"),
      ("{chapter}.{section}.{n}", "", "", "1"),
      ("{chapter}-{n}", "", "", "1"),
      ("{chapter}{n}", "", "", "1"),
      ("第{chapter}章第{n}節", "", "", "第1節"),
      ("第{chapter}章{section}節{n}項", "1", "", "第1章1項"),
      ("{n}.{chapter}", "", "", "1"),
      ("{n}.{chapter}.{section}", "", "", "1"),
      ("({chapter}.{n})", "", "", "(1)"),
      ("[{chapter}]", "", "", "[]"),
    ];

    for (source, chapter, section, expected) in cases {
      assert_eq!(
        expand_counter(source, chapter, section),
        expected,
        "{source} / chapter={chapter:?} section={section:?}"
      );
    }
  }

  #[test]
  fn expansion_is_single_pass_and_does_not_reinterpret_values() {
    let template = RunningTemplate::parse("{title} — {page}");

    let text = template.expand(
      RunningValues {
        page: "7",
        pages: "9",
        title: "{page} 章",
        author: "",
        date: "",
      },
      || unreachable!("題目のトークンは無い"),
      || unreachable!("題目のトークンは無い"),
      str::to_string,
    );

    assert_eq!(text, vec!["{page} 章 — 7"], "埋めた値の中の {{page}} は再解釈されない");
  }

  #[test]
  fn rejects_unclosed_brace() {
    assert_eq!(violation(&NumberTemplate::parse("{number")).unwrap(), "has an unclosed `{`");
  }

  #[test]
  fn rejects_stray_closing_brace() {
    assert_eq!(violation(&NumberTemplate::parse("x}y")).unwrap(), "has an unmatched `}`");
  }

  #[test]
  fn rejects_empty_placeholder() {
    assert_eq!(violation(&NumberTemplate::parse("{}")).unwrap(), "has an empty placeholder `{}`");
  }

  #[test]
  fn rejects_nested_braces() {
    let message = violation(&NumberTemplate::parse("{a{b}}")).unwrap();

    assert!(message.starts_with("has a nested placeholder"), "{message}");
  }

  #[test]
  fn rejects_unknown_placeholder_by_name() {
    assert_eq!(violation(&NumberTemplate::parse("{nubmer}")).unwrap(), "has an unknown placeholder `{nubmer}`");
  }

  #[test]
  fn reports_multiple_problems_in_one_violation_in_source_order() {
    let message = violation(&NumberTemplate::parse("{a} } {b}")).unwrap();

    assert_eq!(message, "has an unknown placeholder `{a}`; has an unmatched `}`; has an unknown placeholder `{b}`");
  }

  #[test]
  fn each_template_type_allows_only_its_own_placeholders() {
    assert!(violation(&NumberTitleTemplate::parse("{number} {title}")).is_none());
    assert!(violation(&NumberTitleTemplate::parse("{display_name}")).is_some());
    assert!(violation(&NumberTemplate::parse("{title}")).is_some());
    assert!(violation(&RefTemplate::parse("{display_name} {number}")).is_none());
    assert!(violation(&RefTemplate::parse("{title}")).is_some());
    assert!(violation(&TheoremHeadingTemplate::parse("{display_name} of {of} ({title}) {number}")).is_none());
    assert!(violation(&TheoremHeadingTemplate::parse("{page}")).is_some());
    assert!(violation(&RunningTemplate::parse("{page} / {pages} — {title}{author}{date}")).is_none());
    assert!(violation(&RunningTemplate::parse("{chapter}{section}")).is_none());
    assert!(violation(&RunningTemplate::parse("{pagee}")).is_some());
    assert!(violation(&NumberTitleTemplate::parse("{chapter}")).is_some());
  }

  /// `{page}` だけを埋め、`{pages}` は `"12"`、文書メタデータは空にした走り文の値
  fn running_values(page: &str) -> RunningValues<'_> {
    return RunningValues {
      page,
      pages: "12",
      title: "",
      author: "",
      date: "",
    };
  }

  #[test]
  fn running_template_reports_whether_it_uses_titles() {
    assert!(RunningTemplate::parse("{page} {chapter}").uses_titles());
    assert!(RunningTemplate::parse("{section}").uses_titles());
    assert!(!RunningTemplate::parse("{page} / {pages} {title}").uses_titles());
  }

  #[test]
  fn running_expand_merges_values_into_literals_and_inserts_titles_in_place() {
    let pieces = RunningTemplate::parse("{page} {chapter} / {section}").expand(
      running_values("3"),
      || return "<C>".to_string(),
      || return "<S>".to_string(),
      |text| return format!("L({text})"),
    );

    assert_eq!(pieces, vec!["L(3 )", "<C>", "L( / )", "<S>"]);
  }

  #[test]
  fn running_expand_without_titles_is_a_single_literal() {
    let expand = |source: &str| {
      return RunningTemplate::parse(source).expand(
        running_values("3"),
        || unreachable!("題目のトークンは無い"),
        || unreachable!("題目のトークンは無い"),
        str::to_string,
      );
    };

    assert_eq!(expand("{page} / {pages}"), vec!["3 / 12"]);
    assert_eq!(expand(""), Vec::<String>::new());
  }

  #[test]
  fn ref_template_requires_number_placeholder() {
    let message = violation(&RefTemplate::parse("{display_name}")).unwrap();

    assert!(message.contains("is missing the required placeholder `{number}`"), "{message}");
  }

  #[test]
  fn ref_number_template_requires_number_placeholder() {
    let message = violation(&RefNumberTemplate::parse("()")).unwrap();

    assert!(message.contains("is missing the required placeholder `{number}`"), "{message}");
    assert!(violation(&RefNumberTemplate::parse("({number})")).is_none());
  }

  #[test]
  fn counter_template_accepts_self_and_all_nine_counters() {
    let source: String = std::iter::once("{n}".to_string())
      .chain(CounterName::VARIANTS.iter().map(|&counter| return format!("{{{}}}", <&str>::from(counter))))
      .collect();

    assert!(violation(&CounterTemplate::parse(&source)).is_none());
    assert!(violation(&CounterTemplate::parse("{foo}")).is_some());
  }

  #[test]
  fn only_the_running_template_accepts_an_empty_source() {
    assert!(violation(&RunningTemplate::parse("")).is_none());
    assert_eq!(violation(&NumberTemplate::parse("")).unwrap(), "must not be empty");
    assert!(violation(&NumberTitleTemplate::parse("")).is_some());
    assert!(violation(&CounterTemplate::parse("")).is_some());
    assert!(violation(&RefTemplate::parse("")).is_some());
    assert!(violation(&TheoremHeadingTemplate::parse("")).is_some());
  }

  #[test]
  fn structural_expansion_keeps_literal_and_title_order() {
    let template = NumberTitleTemplate::parse("第{number}章 {title} 終");

    let nodes = template
      .expand(
        "3",
        || return Ok::<_, Infallible>(vec![Node::Title("序論".to_string())]),
        |literal| return Node::Literal(literal.to_string()),
      )
      .unwrap();

    assert_eq!(
      nodes,
      vec![
        Node::Literal("第3章 ".to_string()),
        Node::Title("序論".to_string()),
        Node::Literal(" 終".to_string()),
      ]
    );
  }

  #[test]
  fn title_closure_is_not_called_without_a_title_placeholder() {
    let template = NumberTitleTemplate::parse("No.{number}");
    let mut calls = 0u32;

    let nodes = template
      .expand(
        "7",
        || {
          calls += 1;
          return Ok::<_, Infallible>(vec![Node::Title("捨てられる".to_string())]);
        },
        |literal| return Node::Literal(literal.to_string()),
      )
      .unwrap();

    assert_eq!(calls, 0);
    assert_eq!(nodes, vec![Node::Literal("No.7".to_string())]);
  }

  #[test]
  fn title_closure_is_called_once_per_occurrence() {
    let template = NumberTitleTemplate::parse("{title} / {title}");
    let mut calls = 0u32;

    let nodes = template
      .expand(
        "7",
        || {
          calls += 1;
          return Ok::<_, Infallible>(vec![Node::Title(format!("T{calls}"))]);
        },
        |literal| return Node::Literal(literal.to_string()),
      )
      .unwrap();

    // 2 回とも別々に生成される（clone で同じノードを 2 つ置くのではない）
    assert_eq!(calls, 2);
    assert_eq!(
      nodes,
      vec![
        Node::Title("T1".to_string()),
        Node::Literal(" / ".to_string()),
        Node::Title("T2".to_string()),
      ]
    );
  }

  #[test]
  fn theorem_heading_omits_of_when_absent() {
    let template = TheoremHeadingTemplate::parse("{display_name} {number}{of}");

    let nodes = template
      .expand(
        TheoremHeadingValues {
          display_name: "Theorem",
          number: "1",
          of: None,
        },
        || return Ok::<_, Infallible>(Vec::new()),
        |literal| return Node::Literal(literal.to_string()),
      )
      .unwrap();

    assert_eq!(nodes, vec![Node::Literal("Theorem 1".to_string())]);
  }

  #[test]
  #[should_panic(expected = "only validated templates reach expansion")]
  fn expanding_an_unvalidated_template_panics() {
    let template = NumberTemplate::parse("{nope}");

    let _ = template.expand("1");
  }
}
