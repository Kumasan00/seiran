//! パーサーのエラー型定義

use miette::{Diagnostic, SourceSpan};
use thiserror::Error;

use crate::frontend::syntax::token::TokenKind;

/// パーサーのエラー型
#[derive(Debug, Error, Diagnostic)]
pub(crate) enum SyntaxError {
  /// 入力が途中で終了した場合（閉じ括弧の不足など）
  #[error("unexpected end of input")]
  #[diagnostic(code(frontend::syntax::unexpected_eof), help("check for a missing closing `}}` or `]`"))]
  UnexpectedEof {
    /// エラー発生位置（最後に処理したトークン）
    #[label("input ends here")]
    span: SourceSpan,
  },

  /// 構文的に不正なトークンが出現した場合
  #[error("unexpected token `{kind}`")]
  #[diagnostic(
    code(frontend::syntax::unexpected_token),
    help("check for a closing bracket without a matching opening bracket, or other syntax errors")
  )]
  UnexpectedToken {
    /// トークンの種類
    kind: TokenKind,
    /// エラー発生位置
    #[label("this token is not expected here")]
    span: SourceSpan,
  },

  /// 開き括弧 `{` または `[` に対する閉じ括弧が見つからないまま EOF に達した場合
  #[error("unclosed `{open_kind}`")]
  #[diagnostic(
    code(frontend::syntax::unclosed_delimiter),
    help("add the closing bracket that matches `{open_kind}`")
  )]
  UnclosedDelimiter {
    /// 閉じ忘れた開き括弧の種類（`LBrace` または `LBracket`）
    open_kind: TokenKind,
    /// 開き括弧のソース位置
    #[label("bracket opened here is never closed")]
    span: SourceSpan,
  },

  /// 対応する `\begin` のない `\end` がトップレベルや環境本体外に出現した場合
  #[error("`\\end` without a matching `\\begin`")]
  #[diagnostic(code(frontend::syntax::stray_end), help("`\\end` may only follow a matching `\\begin{{...}}`"))]
  StrayEnd {
    /// `\end` トークンのソース位置
    #[label("no matching `\\begin`")]
    span: SourceSpan,
  },

  /// `\begin{{name}}` と `\end{{name}}` の環境名が一致しない場合
  #[error("environment names do not match: `\\begin{{{expected}}}` is closed by `\\end{{{found}}}`")]
  #[diagnostic(
    code(frontend::syntax::mismatched_environment),
    help("use the same environment name in `\\begin` and `\\end`")
  )]
  MismatchedEnvironment {
    /// 期待される環境名（`\begin` で指定された名前）
    expected: String,
    /// 実際の環境名（`\end` で指定された名前）
    found: String,
    /// `\end` のソース位置
    #[label("`\\end{{{found}}}` closes `\\begin{{{expected}}}`")]
    span: SourceSpan,
  },

  /// `\begin{...}` / `\end{...}` の環境名が 1 語の字でない場合（空白・エスケープ・コマンド・数式を含む）
  #[error("environment name must not contain whitespace, escapes, commands or math")]
  #[diagnostic(
    code(frontend::syntax::invalid_environment_name),
    help("write the environment name as a single word, as in `\\begin{{itemize}}`")
  )]
  InvalidEnvironmentName {
    /// 環境名の引数 `{...}` のソース位置
    #[label("not a single word")]
    span: SourceSpan,
  },

  /// `\begin{{name}}` に対応する `\end{{name}}` が見つからずに入力が終了した場合
  #[error("environment `{name}` is never closed")]
  #[diagnostic(
    code(frontend::syntax::unclosed_environment),
    help("add `\\end{{{name}}}` to close `\\begin{{{name}}}`")
  )]
  UnclosedEnvironment {
    /// 環境名
    name: String,
    /// `\begin` のソース位置
    #[label("environment opened here is never closed")]
    span: SourceSpan,
  },

  /// インライン数式内のグループが閉じられないまま `$` または EOF で終わる場合
  #[error("unclosed group in math")]
  #[diagnostic(code(frontend::syntax::unclosed_math_group), help("add the `}}` that matches the `{{` in math"))]
  UnclosedMathGroup {
    /// `{` のソース位置
    #[label("group opened here is never closed")]
    span: SourceSpan,
  },

  /// バックスラッシュの後に有効な文字がない場合（`\<空白>` や入力末尾の `\` など）
  #[error("invalid backslash")]
  #[diagnostic(
    code(frontend::syntax::invalid_backslash),
    help("write a command as `\\name`, or an escape such as `\\{{`, `\\}}` or `\\$`")
  )]
  InvalidBackslash {
    /// バックスラッシュのソース位置
    #[label("invalid backslash here")]
    span: SourceSpan,
  },

  /// 構文文字でも、その位置の区切りでもない字をエスケープした場合（`\%`、任意引数の外の `\,` 等）
  #[error("`\\{escaped}` is not a valid escape")]
  #[diagnostic(
    code(frontend::syntax::needless_escape),
    help(
      "write `{escaped}` without the backslash; only the syntax characters `{{`, `}}`, `[`, `]`, `$`, `_`, `^`, `&`, `/`, plus `,` and `=` directly inside an optional argument `[...]` and `,` directly inside the argument of `\\cite`, can be escaped"
    )
  )]
  NeedlessEscape {
    /// `\` に続く字（付いた結合文字を含む）
    escaped: String,
    /// エスケープ（`\` から結合文字まで）のソース位置
    #[label("this character needs no escape")]
    span: SourceSpan,
  },

  /// 構文文字に結合文字が付いている場合（`{x}̂` の `}̂`・`\\̂` 等）
  #[error("combining character attached to a syntax character")]
  #[diagnostic(
    code(frontend::syntax::combining_mark_on_syntax_char),
    help(
      "a combining character attaches to the preceding character, so it cannot follow a syntax character; to put it on a math symbol or group, use an accent command such as `\\hat{{\\alpha}}` or `\\hat{{x}}`; to put it on a syntax character written as text, place it right after the escaped character (after `\\{{`)"
    )
  )]
  CombiningMarkOnSyntaxChar {
    /// 構文文字と結合文字のソース位置
    #[label("combining character on this syntax character")]
    span: SourceSpan,
  },

  /// 裸の `{...}` グループ（コマンド引数でも数式内グループでもないもの）が出現した場合
  #[error("bare `{{...}}` is a syntax error")]
  #[diagnostic(
    code(frontend::syntax::bare_group),
    help(
      "`{{...}}` is only allowed as a command argument or as a group in math; for formatting, use an argument command such as `\\bold{{...}}` or an environment `\\begin{{...}}...\\end{{...}}`"
    )
  )]
  BareGroup {
    /// 開き `{` のソース位置
    #[label("`{{` is not allowed here")]
    span: SourceSpan,
  },

  /// `$$` または連続する `$` が出現した場合
  #[error("`$$` is not supported; use `\\begin{{equation}}` for display math")]
  #[diagnostic(
    code(frontend::syntax::dollar_dollar_not_supported),
    help(
      "inline math is written only as `$...$`, and display math as `\\begin{{equation}}...\\end{{equation}}`; replace `$$` with `\\begin{{equation}}`"
    )
  )]
  DollarDollarNotSupported {
    /// 連続する `$$` の位置（最初の `$` から二つ目の `$` まで）
    #[label("`$$` is not supported")]
    span: SourceSpan,
  },

  /// インライン数式 `$...$` が閉じられないまま入力が終了した場合
  #[error("unclosed inline math")]
  #[diagnostic(
    code(frontend::syntax::unclosed_inline_math),
    help("add the closing `$` that matches the opening `$`")
  )]
  UnclosedInlineMath {
    /// 開き `$` のソース位置
    #[label("math opened here is never closed")]
    span: SourceSpan,
  },

  /// 任意引数の開始位置以外に裸の `[` が出現した場合
  #[error("bare `[` is a syntax error")]
  #[diagnostic(
    code(frontend::syntax::bare_bracket),
    help(
      "`[` is only allowed to open an optional argument of a command or environment; to write `[` as text, escape it as `\\[`"
    )
  )]
  BareBracket {
    /// `[` のソース位置
    #[label("`[` is not allowed here")]
    span: SourceSpan,
  },

  /// コマンド・環境の任意引数 `[...]` が 2 組以上書かれた場合（P3: コマンド名／環境名の直後に 1 組だけ）
  #[error("only one optional argument `[...]` is allowed")]
  #[diagnostic(
    code(frontend::syntax::multiple_opt_args),
    help(
      "put several keys in one optional argument, separated by `,`, as in `[label=a, numbered=false]`; to write `[` as text, escape it as `\\[`"
    )
  )]
  MultipleOptArgs {
    /// 2 組目の任意引数 `[...]` 全体のソース位置
    #[label("second optional argument is not allowed")]
    span: SourceSpan,
  },

  /// 上付き `^` / 下付き `_` の内容が `{...}` グループでない場合
  #[error("the content of a superscript or subscript must be enclosed in `{{...}}`")]
  #[diagnostic(
    code(frontend::syntax::script_requires_group),
    help(
      "write `$x^{{2}}$` instead of `$x^2$`; braces are required even for a single character or command (`$x_{{i}}$`, `$x^{{\\alpha}}$`)"
    )
  )]
  ScriptRequiresGroup {
    /// `^` / `_` のソース位置
    #[label("script content not enclosed in `{{...}}`")]
    span: SourceSpan,
  },

  /// 数式モードの内側（数式環境の本体や数式コマンドの引数）に `$` が出現した場合
  #[error("`$` is not allowed in math")]
  #[diagnostic(
    code(frontend::syntax::dollar_in_math_mode),
    help("`$...$` cannot be nested in math; to write `$` as text, escape it as `\\$`")
  )]
  DollarInMathMode {
    /// `$` のソース位置
    #[label("`$` inside math")]
    span: SourceSpan,
  },

  /// 要素の入れ子が [`MAX_NESTING_DEPTH`](crate::frontend::syntax::parser::MAX_NESTING_DEPTH) 段を超えた場合
  #[error("nesting is too deep (limit: {limit} levels)")]
  #[diagnostic(
    code(frontend::syntax::nesting_too_deep),
    help(
      "keep the nesting of command arguments, environments, math, math groups, superscripts and subscripts within {limit} levels"
    )
  )]
  NestingTooDeep {
    /// 上限の段数（[`MAX_NESTING_DEPTH`](crate::frontend::syntax::parser::MAX_NESTING_DEPTH)）
    limit: usize,
    /// 上限 + 1 段目の要素の先頭トークンのソース位置
    #[label("nesting exceeds {limit} levels here")]
    span: SourceSpan,
  },
}
