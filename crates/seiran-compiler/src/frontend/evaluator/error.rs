//! 評価器のエラー型

use miette::{Diagnostic, SourceSpan};
use thiserror::Error;

use crate::{document::ImageFormat, length::MAX_ABS_PT};

/// 評価器のエラー型
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum EvalError {
  /// コマンドの必須引数が不足している場合
  #[error("missing argument for `\\{name}`; expected {expected}")]
  #[diagnostic(code(frontend::eval::missing_command_argument), help("`\\{name}` takes {expected}"))]
  MissingCommandArgument {
    /// コマンド名
    name: String,
    /// 不足している引数の説明
    expected: String,
    /// コマンドのソース位置
    #[label("argument missing for this command")]
    span: SourceSpan,
  },

  /// コマンドに余分な引数が指定されている場合
  #[error("too many arguments for `\\{name}`")]
  #[diagnostic(
    code(frontend::eval::extra_command_argument),
    help("`\\{name}` received an argument it does not take; check the number of arguments")
  )]
  ExtraCommandArgument {
    /// コマンド名
    name: String,
    /// コマンドのソース位置
    #[label("extra argument")]
    span: SourceSpan,
  },

  /// コマンドの引数が不正な場合
  #[error("invalid argument for `\\{name}`: {reason}")]
  #[diagnostic(code(frontend::eval::invalid_command_argument), help("check the type and format of the argument"))]
  InvalidCommandArgument {
    /// コマンド名
    name: String,
    /// 不正の理由
    reason: String,
    /// コマンドのソース位置
    #[label("invalid argument")]
    span: SourceSpan,
  },

  /// 不明なコマンドが使用された場合
  #[error("unknown command `\\{name}`")]
  #[diagnostic(
    code(frontend::eval::unknown_command),
    help("check the spelling of the command name; see the documentation for the available commands")
  )]
  UnknownCommand {
    /// コマンド名
    name: String,
    /// コマンドのソース位置
    #[label("unknown command")]
    span: SourceSpan,
  },

  /// 数式専用のコマンドが数式の外で使用された場合
  #[error("`\\{name}` can only be used in math")]
  #[diagnostic(
    code(frontend::eval::math_only_command),
    help("write `\\{name}` inside inline math `$...$` or a math environment")
  )]
  MathOnlyCommand {
    /// コマンド名
    name: String,
    /// コマンドのソース位置
    #[label("not allowed outside math")]
    span: SourceSpan,
  },

  /// 環境の必須引数が不足している場合
  #[error("missing argument for environment `{name}`; expected {expected}")]
  #[diagnostic(code(frontend::eval::missing_environment_argument), help("environment `{name}` takes {expected}"))]
  MissingEnvironmentArgument {
    /// 環境名
    name: String,
    /// 不足している引数の説明
    expected: String,
    /// 環境のソース位置
    #[label("argument missing for this environment")]
    span: SourceSpan,
  },

  /// 環境に余分な引数が指定されている場合
  #[error("too many arguments for environment `{name}`")]
  #[diagnostic(
    code(frontend::eval::extra_environment_argument),
    help("environment `{name}` received an argument it does not take; check the number of arguments")
  )]
  ExtraEnvironmentArgument {
    /// 環境名
    name: String,
    /// 環境のソース位置
    #[label("extra argument")]
    span: SourceSpan,
  },

  /// 不明な環境が使用された場合
  #[error("unknown environment `{name}`")]
  #[diagnostic(
    code(frontend::eval::unknown_environment),
    help("check the spelling of the environment name; see the documentation for the available environments")
  )]
  UnknownEnvironment {
    /// 環境名
    name: String,
    /// 環境のソース位置
    #[label("unknown environment")]
    span: SourceSpan,
  },

  /// コマンド/環境の任意引数に未許可のキーが指定された場合
  #[error("unknown key `{key}` in the optional argument of `{name}`")]
  #[diagnostic(
    code(frontend::eval::unknown_opt_arg_key),
    help("{expected_keys}; to include `,` or `=` in a value, write `\\,` or `\\=`")
  )]
  UnknownOptArgKey {
    /// コマンド名または環境名（先頭の `\` は含めない）
    name: String,
    /// 不明なキー
    key: String,
    /// 許可されているキーの一覧（`allowed keys: …` の形の表示用文字列）
    expected_keys: String,
    /// 任意引数ノードのソース位置
    #[label("key not allowed")]
    span: SourceSpan,
  },

  /// 同じ任意引数 `[...]` の中で同じキーが 2 回以上指定された場合（P3: キー重複はエラー）
  #[error("duplicate key `{key}` in the optional argument of `{name}`")]
  #[diagnostic(code(frontend::eval::duplicate_opt_arg_key), help("specify `{key}` only once"))]
  DuplicateOptArgKey {
    /// コマンド名または環境名（先頭の `\` は含めない）
    name: String,
    /// 重複したキー
    key: String,
    /// 任意引数ノードのソース位置
    #[label("`{key}` is repeated in this optional argument")]
    span: SourceSpan,
  },

  /// 任意引数の値が期待型に変換できない場合
  #[error("invalid value for `{key}` in the optional argument of `{name}`; expected {expected}")]
  #[diagnostic(code(frontend::eval::invalid_opt_arg_value), help("`{key}` takes a value of type {expected}"))]
  InvalidOptArgValue {
    /// コマンド名または環境名（先頭の `\` は含めない）
    name: String,
    /// 値が不正なキー
    key: String,
    /// 期待された型の表示用文字列（"boolean (true/false)" / "string" / "length (pt/mm/cm)" /
    /// "positive length (pt/mm/cm)" / "positive integer" / "color (#rrggbb)"）
    expected: String,
    /// 任意引数ノードのソース位置
    #[label("cannot be converted to the expected type")]
    span: SourceSpan,
  },

  /// 長さの書式は合うが、内部表現に収まらない値が指定された場合
  #[error("length `{value}` is out of range; its absolute value in pt must be less than {max}pt", max = MAX_ABS_PT)]
  #[diagnostic(code(frontend::eval::length_out_of_range), help("use a smaller value"))]
  LengthOutOfRange {
    /// 受け取った長さの字面（前後の空白は除く）
    value: String,
    /// 長さを書いた引数（任意引数ならそのノード）のソース位置
    #[label("length out of range")]
    span: SourceSpan,
  },

  /// 無採番（`[numbered=false]`）の数式環境にラベル（`[label=...]`）を付与した場合
  #[error("unnumbered `{name}` cannot have a label")]
  #[diagnostic(
    code(frontend::eval::label_requires_numbering),
    help("a label requires a reference number; remove either `[numbered=false]` or `[label=...]`")
  )]
  LabelRequiresNumbering {
    /// 環境名（先頭の `\` は含めない）
    name: String,
    /// 環境のソース位置
    #[label("unnumbered math cannot have a label")]
    span: SourceSpan,
  },

  /// インライン文脈（見出しタイトル・キャプション・インライン装飾の引数）に
  /// ブロックレベルの要素が出現した場合
  #[error("{what} cannot be used in an inline context")]
  #[diagnostic(
    code(frontend::eval::block_in_inline),
    help("block elements such as headings and environments can only be written directly in the body text")
  )]
  BlockInInline {
    /// 出現した要素の説明（例: ``` `\section` ```、``environment `itemize` ``）
    what: String,
    /// 要素のソース位置
    #[label("not allowed in an inline context")]
    span: SourceSpan,
  },

  /// `\index{語}` が許可されない位置に出現した場合
  ///
  /// 出現ページは「マーカーを含む内容が実際に置かれたページ」なので、内容が複製される文脈
  /// （表の `\head` セル — 改ページのたび全ページへ再描画される）と、本文の流れに置かれない文脈
  /// （見出しタイトル・`\href` / `\hyperref` の表示内容・`\index` 自身の語）では帰属先が定まらず拒否する。
  #[error("`\\index` is not allowed here")]
  #[diagnostic(
    code(frontend::eval::index_not_allowed_here),
    help(
      "`\\index` can be placed in body text, lists, theorem environments, arguments of typeface commands, footnote bodies, captions and body cells of tables (`\\row` / `\\cell`); it is not allowed in heading titles, the displayed content of `\\href` / `\\hyperref`, or `\\head` cells of tables"
    )
  )]
  IndexNotAllowedHere {
    /// `\index{...}` のソース位置
    #[label("`\\index` is not allowed at this position")]
    span: SourceSpan,
  },

  /// リンクの表示内容（`\href` / `\hyperref` の第 2 引数）の中にリンクを作るコマンドが出現した場合
  ///
  /// 矩形が重なるとどちらへ飛ぶかが閲覧ソフト次第になり、字面から行き先が決まらない。
  #[error("a link cannot be placed inside the displayed content of a link")]
  #[diagnostic(
    code(frontend::eval::link_in_link_display),
    help(
      "`\\ref`, `\\url`, `\\href`, `\\hyperref`, `\\cite` and `\\footnote` each create a link; a nested link has no single target, so write it outside the displayed content"
    )
  )]
  LinkInLinkDisplay {
    /// リンクを作るコマンドの名前（例: `\ref`）
    what: String,
    /// コマンド呼び出しのソース位置
    #[label("this {what} creates a link, so it cannot be used inside the displayed content of a link")]
    span: SourceSpan,
  },

  /// リンクの表示内容が字・数式・記号・数値を 1 つも含まない場合
  #[error("displayed content of the link is empty")]
  #[diagnostic(
    code(frontend::eval::empty_link_display),
    help("write the text or math to display in the second argument")
  )]
  EmptyLinkDisplay {
    /// リンクを作ったコマンドの名前（例: `\href`）
    what: String,
    /// コマンド呼び出しのソース位置
    #[label("this {what} has nothing to click")]
    span: SourceSpan,
  },

  /// コマンドの引数内に空行（段落区切り）が出現した場合
  #[error("a command argument cannot contain a blank line (paragraph break)")]
  #[diagnostic(
    code(frontend::eval::paragraph_break_in_argument),
    help("keep the text of the argument in one paragraph")
  )]
  ParagraphBreakInArgument {
    /// 空行のソース位置
    #[label("blank line here")]
    span: SourceSpan,
  },

  /// 数式内でサポートされない要素が出現した場合
  #[error("{what} cannot be used in math")]
  #[diagnostic(
    code(frontend::eval::unsupported_in_math),
    help(
      "only math commands, groups, superscripts / subscripts and the `matrix` / `cases` environments can be used in math"
    )
  )]
  UnsupportedInMath {
    /// 出現した要素の説明（例: ``` `\\` (row separator) ```、``environment `itemize` ``）
    what: String,
    /// 要素のソース位置
    #[label("not allowed in math")]
    span: SourceSpan,
  },

  /// `\text` の引数に文章以外の要素が出現した場合
  #[error("{what} cannot be used in the argument of `\\text`")]
  #[diagnostic(
    code(frontend::eval::unsupported_in_math_text),
    help(
      "the argument of `\\text` is read as text, not math; it may contain only characters, spaces, escapes and symbol commands (such as `\\alpha`)"
    )
  )]
  UnsupportedInMathText {
    /// 出現した要素の説明（例: ``` `\bold` ```、``` `\\` (forced line break) ```、``environment `itemize` ``、``inline math `$...$` ``）
    what: String,
    /// 要素のソース位置
    #[label("not allowed inside `\\text`")]
    span: SourceSpan,
  },

  /// 文字列を取る引数・任意引数に字以外の要素が出現した場合
  #[error("{target} takes a string, so {what} cannot be used")]
  #[diagnostic(
    code(frontend::eval::unsupported_in_string),
    help("a string may contain only characters, spaces and escaped special characters (such as `\\_` or `\\$`)")
  )]
  UnsupportedInString {
    /// 文字列として読む位置（例: ``the argument of `\ref` ``、``the value of `label` in the optional argument of `equation` ``、``the key in the optional argument of `section` ``）
    target: String,
    /// 出現した要素の説明（例: ``` `\bold` ```、``inline math `$...$` ``、``` `\\` (forced line break) ```、``a subscript `_` ``）
    what: String,
    /// 要素のソース位置
    #[label("not allowed in a string")]
    span: SourceSpan,
  },

  /// `\num` の引数・`\qty` の第 1 引数が数値の文法に合わない場合（文法は左から読むので、最初に外れた位置の 1 件だけ）
  #[error("invalid number")]
  #[diagnostic(
    code(frontend::eval::invalid_number),
    help(
      "write a number as `[sign] integer [. fraction] [e exponent]` without spaces, digit separators or U+2212 (e.g. `-1.5e3`, `0.25`, `12345`); the decimal marker and digit separator are set by `[quantity]` in style.toml"
    )
  )]
  InvalidNumber {
    /// 最初に文法から外れた位置（空の引数なら引数全体）
    #[label("{label}")]
    span: SourceSpan,
    /// ラベルの文言（空の引数かどうかで変わる）
    label: String,
  },

  /// 単位の式（`\unit` の引数・`\qty` の第 2 引数）の因子が単位の語彙に無い場合
  #[error("unknown unit `{symbol}`")]
  #[diagnostic(
    code(frontend::eval::unknown_unit),
    help(
      "a unit expression may contain the unit symbols and prefixes of the SI Brochure (9th edition) and `%`, with units separated by `.` (e.g. `km.s^{{-1}}`, `N.m`); μ, Ω, °, ′ and ″ can also be written as `\\mu`, `\\Omega`, `\\degree`, `\\prime` and `\\doubleprime`"
    )
  )]
  UnknownUnit {
    /// 因子の記号（指数を除く）の位置
    #[label("unit not in the vocabulary")]
    span: SourceSpan,
    /// 因子の記号（書いたまま）
    symbol: String,
  },

  /// 単位の式の因子が、接頭辞を付けられない単位に接頭辞を付けている場合
  #[error("unit `{unit}` cannot take the prefix `{prefix}`")]
  #[diagnostic(
    code(frontend::eval::unit_prefix_not_allowed),
    help(
      "prefixes can only be attached to SI units (including °C) and L, l, t, eV, Da, Np and B; they cannot be attached to min, h, d, au, °, ′, ″, ha or %"
    )
  )]
  UnitPrefixNotAllowed {
    /// 因子の記号（指数を除く）の位置
    #[label("read as prefix `{prefix}` and unit `{unit}`")]
    span: SourceSpan,
    /// 接頭辞（NFC にした綴り）
    prefix: String,
    /// 単位（NFC にした綴り）
    unit: String,
  },

  /// 単位の式の因子の指数が整数の書き方に合わない場合
  #[error("invalid unit exponent")]
  #[diagnostic(
    code(frontend::eval::invalid_unit_exponent),
    help(
      "write an exponent as `^{{n}}`, where n is an integer without a leading zero (with a leading `-` if negative; e.g. `m^{{2}}`, `s^{{-1}}`); 1, 0, `+`, fractions and U+2212 are not allowed"
    )
  )]
  InvalidUnitExponent {
    /// 指数のグループ `{...}` の位置
    #[label("exponent not allowed")]
    span: SourceSpan,
  },

  /// 単位の式（`\unit` の引数・`\qty` の第 2 引数）が単位の式の文法に合わない場合（最初に外れた位置の 1 件だけ）
  #[error("invalid unit syntax")]
  #[diagnostic(
    code(frontend::eval::invalid_unit_syntax),
    help(
      "write a unit expression as unit symbols separated by `.`, with exponents attached as `^{{n}}` (no spaces); write a denominator with a negative exponent (e.g. `m.s^{{-1}}`); whether it is set with `/` is decided by `[quantity].negative_exponent` in style.toml"
    )
  )]
  InvalidUnitSyntax {
    /// 文法から外れた位置（空の引数なら引数全体）
    #[label("{label}")]
    span: SourceSpan,
    /// ラベルの文言（外れ方で変わる）
    label: String,
  },

  /// 数式で、結合文字の付く字が無い場合（空白・改行の直後の結合文字）
  #[error("combining character in math has no character to attach to")]
  #[diagnostic(
    code(frontend::eval::combining_mark_without_base),
    help(
      "math does not typeset spaces or line breaks, so a combining character right after one has no character to attach to; write the combining character directly after its base character, without a space (x̂)"
    )
  )]
  CombiningMarkWithoutBase {
    /// 先頭の結合文字の連続のソース位置
    #[label("no character for this combining character to attach to")]
    span: SourceSpan,
  },

  /// `cases` 環境の 1 行が 3 列以上に分割された場合
  #[error("a row of the `cases` environment has at most two columns (found {found})")]
  #[diagnostic(
    code(frontend::eval::cases_column_overflow),
    help(
      "each row of `cases` has at most two columns, `expression & condition`; use `matrix` or `align` for three or more columns"
    )
  )]
  CasesColumnOverflow {
    /// 実際に分割された列数
    found: usize,
    /// 環境のソース位置
    #[label("too many columns in this row")]
    span: SourceSpan,
  },

  /// `\notag`（行単位の無採番マーカー）が行末以外に置かれた場合
  #[error("`\\notag` can only be placed at the end of a row")]
  #[diagnostic(
    code(frontend::eval::notag_not_at_row_end),
    help("place a single `\\notag` without arguments at the end of each row (right before `\\\\` or `\\end`)")
  )]
  NotagNotAtRowEnd {
    /// `\notag` のソース位置
    #[label("this `\\notag` is not at the end of a row")]
    span: SourceSpan,
  },

  /// `\given`（伸縮括弧の中間の区切り）が伸縮括弧の引数の直下以外に置かれた場合
  #[error("`\\given` can only be placed directly inside the argument of a stretchy delimiter")]
  #[diagnostic(
    code(frontend::eval::given_not_in_fence),
    help(
      "place `\\given` directly inside the argument of a stretchy delimiter such as `\\paren` or `\\brace`; it cannot be placed in groups, arguments of fractions or scripts, `\\text`, or cells of matrices and cases"
    )
  )]
  GivenNotInFence {
    /// `\given` のソース位置
    #[label("this `\\given` is not directly inside the argument of a stretchy delimiter")]
    span: SourceSpan,
  },

  /// `\notag` が行ごと採番でない数式環境に現れた場合
  #[error("`\\notag` cannot be used in this math environment")]
  #[diagnostic(
    code(frontend::eval::notag_not_supported),
    help(
      "`\\notag` can only be used at the end of rows of `align` / `gather`; to make `equation` unnumbered, use `[numbered=false]`"
    )
  )]
  NotagNotSupported {
    /// `\notag` のソース位置
    #[label("`\\notag` cannot be used in this environment")]
    span: SourceSpan,
  },

  /// 環境全体が無採番（`[numbered=false]`）なのに `\notag` を併用した場合
  #[error("`\\notag` cannot be combined with an environment marked `[numbered=false]`")]
  #[diagnostic(
    code(frontend::eval::notag_with_unnumbered_env),
    help("`[numbered=false]` already makes every row unnumbered; remove either `\\notag` or `[numbered=false]`")
  )]
  NotagWithUnnumberedEnv {
    /// `\notag` のソース位置
    #[label("this `\\notag` is redundant because the whole environment is unnumbered")]
    span: SourceSpan,
  },

  /// `\noindent`（段落先頭行の字下げ抑止マーカー）が段落の先頭以外に置かれた場合
  #[error("`\\noindent` can only be placed at the start of a paragraph")]
  #[diagnostic(
    code(frontend::eval::noindent_not_at_paragraph_start),
    help("place a single `\\noindent` without arguments at the start of each paragraph")
  )]
  NoindentNotAtParagraphStart {
    /// `\noindent` のソース位置
    #[label("this `\\noindent` is not at the start of a paragraph")]
    span: SourceSpan,
  },

  /// 行ラベルマーカー `\label` が行ごと採番でない数式環境に現れた場合
  #[error("row label `\\label` cannot be used in this math environment")]
  #[diagnostic(
    code(frontend::eval::row_label_not_supported),
    help(
      "`\\label` can only be used at the end of rows of `align` / `gather`; use `[label=...]` for `equation` / `split` / `multiline`"
    )
  )]
  RowLabelNotSupported {
    /// `\label` のソース位置
    #[label("row label `\\label` cannot be used in this environment")]
    span: SourceSpan,
  },

  /// 行ラベルマーカー `\label` が行末以外に置かれた・引数が不正だった場合
  #[error("`\\label` can be placed at the end of a row, with one argument naming the label")]
  #[diagnostic(
    code(frontend::eval::row_label_not_at_row_end),
    help("place a single `\\label{{name}}` at the end of each row (right before `\\\\` or `\\end`)")
  )]
  RowLabelNotAtRowEnd {
    /// `\label` のソース位置
    #[label("this `\\label` is not at the end of a row, or its argument is invalid")]
    span: SourceSpan,
  },

  /// 環境の本体に許可されていないコマンドが出現した場合
  #[error("command `\\{name}` is not allowed in environment `{env}`")]
  #[diagnostic(
    code(frontend::eval::unexpected_command_in_environment),
    help("the body of environment `{env}` may contain only {expected}")
  )]
  UnexpectedCommandInEnvironment {
    /// 環境名
    env: String,
    /// 出現したコマンド名
    name: String,
    /// 許可されているコマンドの説明
    expected: String,
    /// コマンドのソース位置
    #[label("command not allowed here")]
    span: SourceSpan,
  },

  /// 環境の本体に直接テキスト等のコンテンツが書かれた場合
  #[error("content cannot be written directly in environment `{env}`")]
  #[diagnostic(
    code(frontend::eval::unexpected_content_in_environment),
    help("the body of environment `{env}` may contain only {expected}")
  )]
  UnexpectedContentInEnvironment {
    /// 環境名
    env: String,
    /// 許可されているコマンドの説明
    expected: String,
    /// コンテンツのソース位置
    #[label("content not allowed here")]
    span: SourceSpan,
  },

  /// 環境内で 1 回しか使えないコマンドが複数回出現した場合
  #[error("command `\\{name}` cannot be used more than once in environment `{env}`")]
  #[diagnostic(
    code(frontend::eval::duplicate_command_in_environment),
    help("environment `{env}` may contain `\\{name}` only once")
  )]
  DuplicateCommandInEnvironment {
    /// 環境名
    env: String,
    /// 重複したコマンド名
    name: String,
    /// 2 回目のコマンドのソース位置
    #[label("second use")]
    span: SourceSpan,
  },

  /// `subfigure` 環境が `figure` の本体の直下以外に書かれた場合
  #[error("environment `subfigure` can only be written in the body of `figure`")]
  #[diagnostic(
    code(frontend::eval::subfigure_outside_figure),
    help("place `subfigure` directly in the body of a `figure` environment")
  )]
  SubfigureOutsideFigure {
    /// `subfigure` 環境のソース位置
    #[label("outside `figure`")]
    span: SourceSpan,
  },

  /// `figure` の本体に `\image` と `subfigure` の両方が書かれた場合
  #[error("the body of `figure` cannot mix `\\image` and `subfigure`")]
  #[diagnostic(
    code(frontend::eval::figure_image_with_subfigures),
    help("use `\\image` for a single image, or wrap each image in `subfigure` to place several")
  )]
  FigureImageWithSubfigures {
    /// 後から現れた側の種類の最初の要素のソース位置
    #[label("mixed here")]
    span: SourceSpan,
  },

  /// 図全体の `\caption` が副図と副図の間に書かれた場合
  #[error("the `\\caption` of the whole figure is between subfigures")]
  #[diagnostic(
    code(frontend::eval::figure_caption_between_subfigures),
    help(
      "move `\\caption` before the first `subfigure` (above the figure) or after the last `subfigure` (below the figure)"
    )
  )]
  FigureCaptionBetweenSubfigures {
    /// `\caption` のソース位置
    #[label("between subfigures")]
    span: SourceSpan,
  },

  /// 1 つの `figure` の中で副キャプションの位置（画像の上 / 下）が揃わない場合
  #[error("subcaptions are placed on different sides (above / below the image) in different subfigures")]
  #[diagnostic(
    code(frontend::eval::subcaption_position_mixed),
    help("within one `figure`, write every subfigure `\\caption` either before its `\\image` or after it")
  )]
  SubcaptionPositionMixed {
    /// 最初の副キャプションと逆の位置にある最初の `\caption` のソース位置
    #[label("opposite side from the first subcaption")]
    span: SourceSpan,
  },

  /// 副図を持たない `figure` に `per_row` が指定された場合
  #[error("`per_row` can only be set on a `figure` that arranges subfigures (`subfigure`)")]
  #[diagnostic(
    code(frontend::eval::per_row_without_subfigures),
    help("remove `per_row`, or wrap the images in `subfigure`")
  )]
  PerRowWithoutSubfigures {
    /// `figure` 環境のソース位置
    #[label("this `figure` has no `subfigure`")]
    span: SourceSpan,
  },

  /// 枠罫の持ち場（表の最初の `\head` 行・最初の本体行の上の境界）に `\row[separator=...]` を書いた場合
  #[error("`separator` cannot be placed above the first row of a table or right after the header")]
  #[diagnostic(
    code(frontend::eval::table_separator_on_frame_boundary),
    help(
      "the rule at this boundary is set by `[table]` in style.toml (`outer_rule_thickness` / `rule_thickness`); remove `separator`"
    )
  )]
  TableSeparatorOnFrameBoundary {
    /// 行（`\row`）のソース位置
    #[label("the boundary above this row belongs to the frame rules of the table")]
    span: SourceSpan,
  },

  /// 枠罫の持ち場（表の最後の行・`\head` の最後の行の下の境界）に `\cell[rule_below]` を書いた場合
  #[error("`rule_below` cannot be set on cells of the last row of a table or the last row of `\\head`")]
  #[diagnostic(
    code(frontend::eval::table_rule_below_on_frame_boundary),
    help(
      "the rule at this boundary is set by `[table]` in style.toml (`outer_rule_thickness` / `rule_thickness`); remove `rule_below`"
    )
  )]
  TableRuleBelowOnFrameBoundary {
    /// セル（`\cell`）のソース位置
    #[label("the boundary below this cell belongs to the frame rules of the table")]
    span: SourceSpan,
  },

  /// `\cell[rule_below]` の下の境界に、次の行の `\row[separator=...]` を重ねた場合
  #[error("the boundary below a `rule_below` cell cannot also take the `separator` of the next row")]
  #[diagnostic(
    code(frontend::eval::table_rule_below_with_separator),
    help("use either a partial rule or a full-width separator")
  )]
  TableRuleBelowWithSeparator {
    /// セル（`\cell`）のソース位置
    #[label("partial rule below this cell")]
    span: SourceSpan,
    /// 次の行（`\row`）のソース位置
    #[label("the `separator` of this row is placed on the same boundary")]
    separator: SourceSpan,
  },

  /// 行結合に覆われる位置へ中身のある区画・`\cell` を書いた場合
  #[error("a slot covered by a row span must be empty")]
  #[diagnostic(
    code(frontend::eval::table_covered_slot_not_empty),
    help(
      "make a covered slot an empty `&`-separated slot (only spaces, newlines or comments); `\\cell{{}}` is not allowed either"
    )
  )]
  TableCoveredSlotNotEmpty {
    /// 区画（素の区画はそのセル、`\cell` はそのコマンド）のソース位置
    #[label("this slot is covered by a spanning cell in a row above")]
    span: SourceSpan,
    /// 覆っている結合セルのソース位置
    #[label("this spanning cell covers this column in the rows below")]
    cell: SourceSpan,
  },

  /// `rowspan` が同じ行群の残りの行数を超える場合
  #[error("rowspan={row_span} exceeds the number of remaining rows ({remaining})")]
  #[diagnostic(
    code(frontend::eval::table_row_span_overflow),
    help(
      "a span in `\\head` may reach the last row of `\\head`, and a span in the body the last row of the table; a span cannot cross between `\\head` and the body"
    )
  )]
  TableRowSpanOverflow {
    /// セル（`\cell`）のソース位置
    #[label("row span of this cell")]
    span: SourceSpan,
    /// 指定された結合数
    row_span: u32,
    /// セルの行から行群の最後までの行数（セルの行を含む）
    remaining: usize,
  },

  /// 行結合の内側の境界（結合の 2 行目以降の行の上）に `separator` を置いた場合
  #[error("`separator` cannot be placed on a boundary inside a row span")]
  #[diagnostic(
    code(frontend::eval::table_separator_inside_row_span),
    help("the separator would cross a spanning cell; remove `separator` or change the extent of the span")
  )]
  TableSeparatorInsideRowSpan {
    /// 区切りを持つ行（`\row`）のソース位置
    #[label("the boundary above this row is inside a spanning cell")]
    span: SourceSpan,
    /// 境界をまたぐ最初の結合セルのソース位置
    #[label("this spanning cell crosses the boundary")]
    cell: SourceSpan,
  },

  /// 表の行のセル数（`column_span` 合計）が列数と一致しない場合
  #[error("number of cells in a table row does not match the number of columns (expected {expected}, found {actual})")]
  #[diagnostic(
    code(frontend::eval::table_row_cell_count_mismatch),
    help(
      "make the number of `&`-separated cells (`\\cell[span=N]` counts as N columns) match the number of columns in `columns` / `widths`; a slot covered by a row span counts as one empty slot (one column)"
    )
  )]
  TableRowCellCountMismatch {
    /// 期待される列数
    expected: usize,
    /// 実際のセル数（`column_span` 合計）
    actual: usize,
    /// 行（`\row`）のソース位置
    #[label("cell count does not match in this row")]
    span: SourceSpan,
  },

  /// 表の columns と widths の指定数が一致しない場合
  #[error("`columns` has {} but `widths` has {}", entry_count(*.columns), entry_count(*.widths))]
  #[diagnostic(
    code(frontend::eval::table_columns_widths_mismatch),
    help("when both `columns` and `widths` are given, use the same number of space-separated tokens")
  )]
  TableColumnsWidthsMismatch {
    /// columns のトークン数
    columns: usize,
    /// widths のトークン数
    widths: usize,
    /// 環境のソース位置
    #[label("`columns` and `widths` differ in length")]
    span: SourceSpan,
  },

  /// `\cell` とその他の内容が 1 つのセル区画に混在した場合
  #[error("`\\cell` cannot be mixed with other content in the same cell slot")]
  #[diagnostic(
    code(frontend::eval::table_cell_mixed_content),
    help(
      "for a cell that needs special attributes, write the whole slot as `\\cell[...]{{...}}` (e.g. `\\cell[span=2]{{Total}} & 180`)"
    )
  )]
  TableCellMixedContent {
    /// 混在が検出されたセル区画のソース位置
    #[label("`\\cell` mixed with other content")]
    span: SourceSpan,
  },

  /// decimal 列の値のセル（本体行の span 1 のセル）の中身が数値要素の形でない場合
  #[error("a cell in a `decimal` column may contain only a number (`\\num` / `\\qty`)")]
  #[diagnostic(
    code(frontend::eval::table_decimal_cell),
    help(
      "a body cell in a `decimal` column must be empty, or contain one `\\num{{…}}` / `\\qty{{…}}{{…}}` (optionally wrapped once in `\\color[color=…]{{…}}`) followed only by `\\footnote` / `\\index` (e.g. `\\num{{-1.5}}`, `\\color[color=#cc0000]{{\\num{{0.25}}}}`, `\\qty{{9.81}}{{m.s^{{-2}}}}\\footnote{{approx.}}`); put headings in `\\head`, and content spanning columns in `\\cell[span=N]{{…}}`"
    )
  )]
  TableDecimalCell {
    /// 列の値のセルのソース位置
    #[label("{label}")]
    span: SourceSpan,
    /// ラベルの文言（裸の数字列・数式の中の数値要素・それ以外で変わる）
    label: String,
  },

  /// 書体コマンド（12 装飾・数式の字体コマンド）の引数に、その書体が届く要素が 1 つも無い場合
  ///
  /// どの style でも書体コマンドを外した書き方と同じ出力になる、同じ結果への第 2 の書き方。
  #[error("the argument of `{name}` has no character for the typeface to apply to")]
  #[diagnostic(
    code(frontend::eval::ineffective_typeface),
    help(
      "remove the typeface command; the typeface of numbers, units and quantities is set by `[quantity].typeface` in style.toml, and `\\code` is always monospace; to combine typefaces, use a single command such as `\\sansbold` or `\\mathsansbold`"
    )
  )]
  IneffectiveTypeface {
    /// 書体コマンドの名前（例: `\bold`）
    name: String,
    /// 書体コマンド呼び出しのソース位置
    #[label("{label}")]
    span: SourceSpan,
    /// ラベルの文言（引数の中身が数量だけ・内側の書体コマンドだけ・空・それ以外で変わる）
    label: String,
  },

  /// `\color` の引数に、その色が届く要素が 1 つも無い場合
  ///
  /// どの style でも `\color` を外した書き方と同じ出力になる、同じ結果への第 2 の書き方。
  #[error("the argument of `\\color` has no character for the color to apply to")]
  #[diagnostic(
    code(frontend::eval::ineffective_color),
    help("remove `\\color`; an inner `\\color` overrides the outer color")
  )]
  IneffectiveColor {
    /// `\color` 呼び出しのソース位置
    #[label("{label}")]
    span: SourceSpan,
    /// ラベルの文言（届かない要素が内側の `\color` を含むか・字が無いかで変わる）
    label: String,
  },

  /// `\image` のパスの拡張子が対応形式のどれでもない場合
  #[error("unsupported image file extension: `{path}`")]
  #[diagnostic(
    code(frontend::eval::unsupported_image_format),
    help("supported formats are PNG (.png), JPEG (.jpg / .jpeg), SVG (.svg) and PDF (.pdf)")
  )]
  UnsupportedImageFormat {
    /// 画像ファイルのパス（ソースの字面）
    path: String,
    /// `\image` コマンドのソース位置
    #[label("this image")]
    span: SourceSpan,
  },

  /// `\image` の任意引数が、拡張子が宣言する形式に効かない場合
  #[error("optional argument `{key}` cannot be used for {format} images")]
  #[diagnostic(
    code(frontend::eval::image_option_not_applicable),
    help("`{key}` only applies to {applies_to} images; remove it from this `\\image`")
  )]
  ImageOptionNotApplicable {
    /// 効かない任意引数のキー
    key: String,
    /// 拡張子が宣言する画像形式
    format: ImageFormat,
    /// そのキーが効く形式の表示用文字列
    applies_to: String,
    /// `\image` コマンドのソース位置
    #[label("this image")]
    span: SourceSpan,
  },

  /// 表のセル内に強制改行（`\\`）が出現した場合
  #[error("forced line break `\\\\` cannot be used in a table cell")]
  #[diagnostic(
    code(frontend::eval::line_break_in_table_cell),
    help("line breaks in cells are not supported yet; split the row or shorten the content")
  )]
  LineBreakInTableCell {
    /// 強制改行を含む行（`\row`）のソース位置
    #[label("this cell in the row contains `\\\\`")]
    span: SourceSpan,
  },
}

/// 表の指定のトークン数 `count` を、単複を合わせた `1 entry` / `N entries` の形にする
fn entry_count(count: usize) -> String {
  let noun = if count == 1 { "entry" } else { "entries" };
  return format!("{count} {noun}");
}
