//! パーサー — トークン列からアリーナベースの CST（具象構文木）を構築する
//!
//! 空白・改行・コメントを含む全トークンを保持し、エラー回復による暗黙の補完は行わない。

mod error;

use bumpalo::Bump;
pub(in crate::frontend) use error::SyntaxError;
use tracing::debug;

use crate::{
  frontend::syntax::{
    cst::{CstElement, CstNode, kind::SyntaxKind},
    lexer::Lexer,
    token::{Token, TokenKind},
  },
  source::Span,
};

/// どの位置でもエスケープできる字
///
/// 字句解析が位置によらず構文として読む字と、コメント `//` を字として並べるための `/`。`\` 自身は `\\` が改行なので
/// 入らない。`,` `=` は区切りを持つ区間の直下だけで構文になるので、区間ごとに [`OPT_ARG_SEPARATORS`] /
/// [`COMMA_LIST_SEPARATORS`] として渡す。これら以外の字のエスケープは同じ字の第 2 の書き方なので拒否する。
const ESCAPABLE_CHARS: [char; 9] = ['{', '}', '[', ']', '$', '_', '^', '&', '/'];

/// 任意引数 `[...]` の直下で構文になる区切り（エントリの `,` と key / value の `=`）
const OPT_ARG_SEPARATORS: [char; 2] = [',', '='];

/// [`ArgMode::CommaList`] の引数の直下で構文になる区切り（項目の `,`）
const COMMA_LIST_SEPARATORS: [char; 1] = [','];

/// 要素の入れ子の上限段数
///
/// トップレベルの要素が 1 段目で、構造（コマンドの引数・任意引数・環境の本体と名前・`$...$`・数式グループ・
/// 上付き下付き）の中の要素は囲む要素の段 + 1。verbatim の中身は要素を読まないので数えない。評価器以降の段の
/// 再帰は CST の深さに従うので、この上限が全段の再帰の深さを抑える。上限ちょうどの入れ子が debug ビルドの既定の
/// テストスレッドで compile 全段を通ることは `compiler::nesting_depth` のテストが固定する。
pub(crate) const MAX_NESTING_DEPTH: usize = 32;

/// 入れ子要素をトークン化して読むときの語彙的解釈を示すモード
///
/// 生読み（verbatim）はトークン化そのものを行わないのでここには入らない。環境本体の
/// 読み取り方は [`BodyMode`]、コマンド必須引数の読み取り方は [`ArgMode`] が表す。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseMode {
  /// 通常のテキストモード（`$` でインライン数式に入る）
  Text,
  /// 数式モード（`^` `_` を上付き・下付きとして構造化、`{...}` を `MathGroup` として解釈）
  Math,
}

/// 環境本体の読み取り方
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::frontend) enum BodyMode {
  /// トークン化してテキストモードで読む
  Text,
  /// トークン化して数式モードで読む
  Math,
  /// `\end{<環境名>}` の正確なバイト列一致まで生読みする
  Verbatim,
}

/// コマンドの必須引数の読み取り方
///
/// 宣言は外側文脈からの継承に優先する。数式内で何個目まで引数として読むかは別に
/// [`ModeResolver::math_command_arg_count`] が決める。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::frontend) enum ArgMode {
  /// 外側文脈の [`ParseMode`] を継承してトークン化する（既定）
  Inherit,
  /// 外側文脈の [`ParseMode`] を継承してトークン化し、直下の構造トークン `,` を項目の区切りとして読む
  /// （直下に限り `\,` で `,` を項目の字にできる）
  CommaList,
  /// 外側文脈の [`ParseMode`] によらずテキストモードでトークン化する（数式の中でも `_` `^` は字、裸の `{...}` は構文エラー）
  Text,
  /// 外側文脈の [`ParseMode`] によらず数式モードでトークン化する（本文の中でも `^` `_` は上付き・下付き、`{...}` は数式
  /// グループ）。数式組版にするかは評価器が決める
  Math,
  /// ブレースバランスで生読みする
  Verbatim,
}

/// レジストリが答える「この位置をどう読むか」の解決器
///
/// どの環境・コマンドが verbatim か、数式内のコマンドが必須引数を何個取るかという語彙は `syntax` 層が
/// 持たず、evaluator のレジストリが単一の真実源になる（ユーザは変更できない ＝ P1 ガード）。
#[derive(Clone, Copy)]
pub(in crate::frontend) struct ModeResolver {
  /// 環境名 → 本体の読み取り方
  pub env_body: fn(&str) -> BodyMode,
  /// コマンド名と必須引数の位置（0 始まり）→ その位置の読み取り方
  pub command_arg: fn(&str, usize) -> ArgMode,
  /// 数式内のコマンド名 → 必須引数の個数（数式の語彙に無いコマンドは `None`）
  ///
  /// 数式内では `{...}` が数式グループにもなるので、個数を超えた位置の `{...}` を引数として読まない
  /// ために引く。テキスト内は裸の `{` を書けない（P4）ので引かない。
  pub math_command_arg_count: fn(&str) -> Option<usize>,
}

/// アリーナベース CST 構築パーサー
struct Parser<'a> {
  /// 元のソーステキスト
  source: &'a str,
  /// レキサー
  lexer: Lexer<'a>,
  /// bumpalo アリーナ
  arena: &'a Bump,
  /// 1トークン先読み用バッファ
  peeked_token: Option<Token>,
  /// 最後に消費したトークンの Span
  last_span: Span,
  /// 環境名・コマンド名からモードを解決するレジストリ
  modes: ModeResolver,
  /// 読んでいる要素の段（[`Self::parse_element`] の入れ子の数）
  ///
  /// `Err` は解析全体を中断し回復しないので、戻すのは成功の経路だけ。
  depth: usize,
}

impl<'a> Parser<'a> {
  /// 新しいパーサーを生成する
  fn new(source: &'a str, lexer: Lexer<'a>, arena: &'a Bump, modes: ModeResolver) -> Self {
    return Self {
      source,
      lexer,
      arena,
      peeked_token: None,
      last_span: Span::DUMMY,
      modes,
      depth: 0,
    };
  }

  /// トークンを1つ消費して返す
  fn next_token(&mut self) -> Option<Token> {
    let token = if let Some(token) = self.peeked_token.take() {
      token
    } else {
      self.lexer.next()?
    };
    self.last_span = token.span;
    return Some(token);
  }

  /// トークンを消費せずに確認する
  fn peek_token(&mut self) -> Option<&Token> {
    if self.peeked_token.is_none() {
      self.peeked_token = self.lexer.next();
    }
    return self.peeked_token.as_ref();
  }

  /// 次のトークンの種類を消費せずに確認する
  fn peek_kind(&mut self) -> Option<TokenKind> { return self.peek_token().map(|t| return t.kind); }

  /// 先読みで存在を確認済みのトークンを消費する
  ///
  /// # Panics
  ///
  /// 直前の [`Self::peek_token`] / [`Self::peek_kind`] が `Some` を返していない位置で呼ぶと落ちる。
  fn take_peeked(&mut self) -> Token {
    return self
      .next_token()
      .expect("called only where lookahead returned `Some`, so a consumable token remains");
  }

  /// 先読みで存在を確認済みのトークンを消費せずに読む
  ///
  /// # Panics
  ///
  /// 直前の [`Self::peek_token`] / [`Self::peek_kind`] が `Some` を返していない位置で呼ぶと落ちる。
  fn peeked(&mut self) -> Token {
    return *self.peek_token().expect("called only where lookahead returned `Some`, so a readable token remains");
  }

  /// raw 走査の直前に呼び、先読み済みトークンをレキサーへ返却する
  ///
  /// [`Self::peek_token`] は `last_span` を触らないので、戻しても位置状態は壊れない。
  fn rewind_peeked(&mut self) {
    if let Some(token) = self.peeked_token.take() {
      self.lexer.rewind_to(token.span.start);
    }
  }

  /// トリビア（空白・改行・コメント）をスキップして次の意味のあるトークンまで進む
  ///
  /// スキップしたトークンは CST に保持するため `children` に蓄積します。
  fn skip_trivia(&mut self, children: &mut bumpalo::collections::Vec<'a, CstElement<'a>>) {
    while matches!(self.peek_kind(), Some(TokenKind::Comment | TokenKind::Whitespace | TokenKind::Newline)) {
      let token = self.take_peeked();
      children.push(CstElement::Token(token));
    }
  }

  /// ドキュメント全体をパースして CST ルートノードを返す
  fn parse_root(&mut self) -> Result<&'a CstNode<'a>, SyntaxError> {
    let mut children = bumpalo::collections::Vec::new_in(self.arena);
    let start = 0;

    while self.peek_token().is_some() {
      self.skip_trivia(&mut children);
      if self.peek_token().is_none() {
        break;
      }

      self.parse_element(&mut children, ParseMode::Text, &[])?;
    }

    let end = self.last_span.end;
    return Ok(self.alloc_node(SyntaxKind::Root, Span::new(start, end), children));
  }

  /// 1つの構文要素をパースして `children` に追加する
  ///
  /// テキスト・数式どちらの文脈でも、1 要素を読む規則はこの関数 1 つだけにある。数式内の `\begin` も
  /// 環境として読み、数式内でどの環境を使えるかは評価器が決める。
  ///
  /// 前提条件: 先読みは非トリビアのトークン。トリビアを積むのも EOF を判定するのも各ループで、この関数は
  /// 自衛しない。その代わり必ず 1 トークン以上消費するので、呼び出し元のループは毎周進む。
  ///
  /// 終端は知らない — 各ループは終端を判定してからこの関数を呼ぶので、ここに届いた `}` / `]` はどの区間の
  /// 終端でもなく、常に [`SyntaxError::UnexpectedToken`] になる。
  ///
  /// `separators` はこの要素が属する区間の直下でだけ構文になる区切りの字で、そのエスケープを受け付ける（区切りを持たない
  /// 区間は空）。入れ子の引数・グループへは渡さない — 区切りで割るのは区間の直下の要素だけなので、入れ子の中の `,` `=`
  /// は元から字であり、そこでのエスケープは第 2 の書き方になる。
  ///
  /// 再帰はすべてこの関数を通るので、段を数えて [`MAX_NESTING_DEPTH`] を超えた要素を
  /// [`SyntaxError::NestingTooDeep`] にするのもこの関数。
  fn parse_element(
    &mut self,
    children: &mut bumpalo::collections::Vec<'a, CstElement<'a>>,
    mode: ParseMode,
    separators: &[char],
  ) -> Result<(), SyntaxError> {
    let Some(kind) = self.peek_kind() else {
      unreachable!(
        "every loop (parse_root / parse_tokenized_body / parse_delimited / parse_inline_math / \
         parse_math_group) exits with break or an Unclosed* diagnostic when lookahead is None before \
         calling this, so a token is always present here"
      )
    };
    if self.depth == MAX_NESTING_DEPTH {
      return Err(SyntaxError::NestingTooDeep {
        limit: MAX_NESTING_DEPTH,
        span: self.peeked().span.into(),
      });
    }
    self.depth += 1;

    match kind {
      TokenKind::Command => {
        let token = self.take_peeked();
        let name = token.command_name(self.source);

        if name == "begin" {
          let env_node = self.parse_environment(token)?;
          children.push(CstElement::Node(env_node));
        } else if name == "end" {
          return Err(SyntaxError::StrayEnd {
            span: token.span.into(),
          });
        } else {
          self.parse_command_call(token, mode, children)?;
        }
      },
      TokenKind::Dollar if mode == ParseMode::Text => {
        let first_dollar = self.take_peeked();

        if self.peek_kind() == Some(TokenKind::Dollar) {
          let second_dollar = self.take_peeked();
          return Err(SyntaxError::DollarDollarNotSupported {
            span: first_dollar.span.merge(second_dollar.span).into(),
          });
        }

        let math_node = self.parse_inline_math(first_dollar)?;
        children.push(CstElement::Node(math_node));
      },
      TokenKind::Dollar => {
        let token = self.take_peeked();
        return Err(SyntaxError::DollarInMathMode {
          span: token.span.into(),
        });
      },
      TokenKind::LBrace if mode == ParseMode::Math => {
        let group_node = self.parse_math_group()?;
        children.push(CstElement::Node(group_node));
      },
      TokenKind::Underscore if mode == ParseMode::Math => {
        let sub_node = self.parse_math_script(SyntaxKind::MathSubscript)?;
        children.push(CstElement::Node(sub_node));
      },
      TokenKind::Caret if mode == ParseMode::Math => {
        let sup_node = self.parse_math_script(SyntaxKind::MathSuperscript)?;
        children.push(CstElement::Node(sup_node));
      },
      TokenKind::LBrace => {
        let token = self.take_peeked();
        return Err(SyntaxError::BareGroup {
          span: token.span.into(),
        });
      },
      TokenKind::LBracket => {
        let token = self.take_peeked();
        return Err(SyntaxError::BareBracket {
          span: token.span.into(),
        });
      },
      TokenKind::RBrace | TokenKind::RBracket => {
        let token = self.take_peeked();
        return Err(SyntaxError::UnexpectedToken {
          kind: token.kind,
          span: token.span.into(),
        });
      },
      TokenKind::Unknown => {
        let token = self.take_peeked();
        return Err(SyntaxError::InvalidBackslash {
          span: token.span.into(),
        });
      },
      TokenKind::CombiningMarkOnSyntaxChar => {
        let token = self.take_peeked();
        return Err(SyntaxError::CombiningMarkOnSyntaxChar {
          span: token.span.into(),
        });
      },
      TokenKind::Escaped => {
        let token = self.take_peeked();
        // `Escaped` は 1 バイトの `\` で始まり、その後に字が 1 つ以上続く（`Lexer::read_backslash`）
        let escaped = &token.text(self.source)[1..];
        if !escaped.starts_with(|ch: char| return ESCAPABLE_CHARS.contains(&ch) || separators.contains(&ch)) {
          return Err(SyntaxError::NeedlessEscape {
            escaped: escaped.to_string(),
            span: token.span.into(),
          });
        }
        children.push(CstElement::Token(token));
      },
      // 構造を作らず、そのまま CST のリーフとして保持するトークン。`Underscore` / `Caret` は
      // 数式モードのときだけ上の arm がスクリプトへ組み立てるので、テキストモード用にここへも要る。
      TokenKind::Underscore
      | TokenKind::Caret
      | TokenKind::Ampersand
      | TokenKind::Comma
      | TokenKind::Equals
      | TokenKind::Text
      | TokenKind::LineBreak
      | TokenKind::ParagraphBreak => {
        let token = self.take_peeked();
        children.push(CstElement::Token(token));
      },
      TokenKind::Whitespace | TokenKind::Newline | TokenKind::Comment => {
        unreachable!("every loop calls this after skip_trivia has pushed all trivia, so lookahead is never trivia")
      },
      TokenKind::VerbatimText => {
        unreachable!(
          "VerbatimText is produced only by raw scanning (parse_verbatim_body / parse_verbatim_arg) and \
           Lexer::next never returns it"
        )
      },
    }

    self.depth -= 1;
    return Ok(());
  }

  /// 環境をパース: `\begin{name}[opt]{arg}...body...\end{name}`
  ///
  /// `\begin` トークンは既に消費済み。
  ///
  /// 本体の読み取り方（[`BodyMode`]）は環境名が確定した時点でレジストリから引き、`\begin` 側の引数の
  /// 読み方もそれで決まる。必須引数を取る環境は無いので、個数はパーサーが持たない（テキスト本体の
  /// 余分な引数は評価器が診断する）。
  fn parse_environment(&mut self, begin_token: Token) -> Result<&'a CstNode<'a>, SyntaxError> {
    let start_span = begin_token.span;
    let mut env_children = bumpalo::collections::Vec::new_in(self.arena);

    let mut begin_children = bumpalo::collections::Vec::new_in(self.arena);
    begin_children.push(CstElement::Token(begin_token));

    let name_arg = self.parse_mandatory_arg(ParseMode::Text)?;
    let env_name = self.environment_name(name_arg)?;
    begin_children.push(CstElement::Node(name_arg));

    // verbatim では `\begin{...}` の直後から本体のバイトが始まるので、ここより後ろでトリビアや引数を
    // トークン化すると内容が壊れる。
    let body_mode = (self.modes.env_body)(env_name);

    match body_mode {
      BodyMode::Verbatim => {
        // トリビアを跨がず、`\begin{env}` に隣接する `[...]` 1 組だけを任意引数として読む
        // （P3 の「環境名の直後に 1 組」）。それ以外はすべて本体のバイトになる。
        if self.peek_kind() == Some(TokenKind::LBracket) {
          let opt = self.parse_opt_arg()?;
          begin_children.push(CstElement::Node(opt));
        }
      },
      BodyMode::Math => {
        // 数式本体では `{...}` は数式グループなので、必須引数として読まず本体の先頭に残す。
        // `[` は数式本体にも書けないので、任意引数の読みはテキスト本体と同じ。
        self.skip_trivia(&mut begin_children);
        self.parse_single_opt_arg(&mut begin_children)?;
      },
      BodyMode::Text => {
        self.skip_trivia(&mut begin_children);
        self.parse_single_opt_arg(&mut begin_children)?;

        // テキスト本体では裸の `{` を書けない（P4）ので、後ろに続く `{...}` は引数以外に読めない。
        // 個数は評価器（環境の署名の検査）が環境名つきの診断で検査する。
        while let Some(TokenKind::LBrace) = self.peek_kind() {
          let arg = self.parse_mandatory_arg(ParseMode::Text)?;
          begin_children.push(CstElement::Node(arg));
          self.skip_trivia(&mut begin_children);
        }
      },
    }

    let begin_span = start_span.merge(self.last_span);
    let begin_node = self.alloc_node(SyntaxKind::EnvironmentBegin, begin_span, begin_children);
    env_children.push(CstElement::Node(begin_node));

    let body_node = match body_mode {
      BodyMode::Verbatim => self.parse_verbatim_body(env_name, start_span)?,
      BodyMode::Text => self.parse_tokenized_body(ParseMode::Text)?,
      BodyMode::Math => self.parse_tokenized_body(ParseMode::Math)?,
    };
    env_children.push(CstElement::Node(body_node));

    if self.peek_kind() != Some(TokenKind::Command) {
      return Err(SyntaxError::UnclosedEnvironment {
        name: env_name.to_string(),
        span: start_span.into(),
      });
    }

    let end_token = self.take_peeked();
    if end_token.command_name(self.source) != "end" {
      unreachable!(
        "the body loop breaks only at \\end (other commands are pushed into the body by parse_element, \
         and running out of tokens already returned the preceding UnclosedEnvironment); a verbatim body \
         stops scanning only at an exact byte match of \\end{{<environment name>}}, so only \\end can \
         arrive here as well"
      )
    }

    let mut end_node_children = bumpalo::collections::Vec::new_in(self.arena);
    end_node_children.push(CstElement::Token(end_token));

    let end_name_arg = self.parse_mandatory_arg(ParseMode::Text)?;
    let end_env_name = self.environment_name(end_name_arg)?;

    if env_name != end_env_name {
      return Err(SyntaxError::MismatchedEnvironment {
        expected: env_name.to_string(),
        found: end_env_name.to_string(),
        span: end_token.span.merge(self.last_span).into(),
      });
    }

    end_node_children.push(CstElement::Node(end_name_arg));

    let end_span = end_token.span.merge(self.last_span);
    let end_node = self.alloc_node(SyntaxKind::EnvironmentEnd, end_span, end_node_children);
    env_children.push(CstElement::Node(end_node));

    let env_span = start_span.merge(self.last_span);
    return Ok(self.alloc_node(SyntaxKind::Environment, env_span, env_children));
  }

  /// 環境本体をトークン化して読む: `\end` の直前まで
  ///
  /// `\end` 自体は消費しない。
  fn parse_tokenized_body(&mut self, mode: ParseMode) -> Result<&'a CstNode<'a>, SyntaxError> {
    let last_span_end = self.last_span.end;
    let body_start = self.peek_token().map_or(last_span_end, |t| return t.span.start);
    let mut body_children = bumpalo::collections::Vec::new_in(self.arena);

    loop {
      self.skip_trivia(&mut body_children);

      if self.peek_token().is_none() {
        break;
      }

      // \end の検出 — `parse_element` は `\end` をエラーとして弾くため、ここで先に break する必要がある
      if let Some(TokenKind::Command) = self.peek_kind() {
        let token = self.peeked();
        if token.command_name(self.source) == "end" {
          break;
        }
      }

      self.parse_element(&mut body_children, mode, &[])?;
    }

    let last_span_end = self.last_span.end;
    let body_end = self.peek_token().map_or(last_span_end, |t| return t.span.start);
    return Ok(self.alloc_node(SyntaxKind::EnvironmentBody, Span::new(body_start, body_end), body_children));
  }

  /// 環境本体を生読みする: `\end{<環境名>}` の正確なバイト列一致まで
  ///
  /// 本体は 1 個の [`TokenKind::VerbatimText`] になる。本体内の `\begin{<環境名>}` は計数しない
  /// （最初の `\end{<環境名>}` で終端）。本体が空でもトークンを 1 個積み、「本体の子はちょうど 1 個」を
  /// 利用側の不変条件にする。
  fn parse_verbatim_body(&mut self, env_name: &str, begin_span: Span) -> Result<&'a CstNode<'a>, SyntaxError> {
    self.rewind_peeked();

    let marker = format!("\\end{{{env_name}}}");
    let Some(body_span) = self.lexer.scan_verbatim_until(&marker) else {
      return Err(SyntaxError::UnclosedEnvironment {
        name: env_name.to_string(),
        span: begin_span.into(),
      });
    };
    self.last_span = body_span;

    let mut body_children = bumpalo::collections::Vec::new_in(self.arena);
    body_children.push(CstElement::Token(Token::new(TokenKind::VerbatimText, body_span)));
    return Ok(self.alloc_node(SyntaxKind::EnvironmentBody, body_span, body_children));
  }

  /// コマンド呼び出しをパースして `out` へ積む: `\cmd[opt]{arg}`
  ///
  /// 必須引数の読み取り方（[`ArgMode`]）は引数の位置ごとに引くので、同じコマンドでも位置によって
  /// モードが違いうる（`\href` は第 1 引数だけ verbatim）。任意引数はテキストモードでパースする。
  ///
  /// 数式内では、数式の語彙が宣言する個数（[`ModeResolver::math_command_arg_count`]）を読んだところで
  /// 打ち切る。後ろの `{...}` は数式グループとして外側のループが読む（`$\alpha{b}$` の `{b}`、
  /// `$\frac{a}{b}{c}$` の `{c}`）。数式の語彙に無いコマンドとテキスト内のコマンドは個数で
  /// 打ち切らず、後ろに続く `{...}` をすべて引数として読む（余分は評価器が診断する）。
  ///
  /// 必須引数を 1 つ以上読んだ後に**次の引数を探して跨いだトリビア**は、引数が見つかったときだけ
  /// コマンド呼び出しの子になる。見つからなければ `out` へそのまま積み直してコマンドの外側へ返す
  /// （`\bold{x} y` の `}` の直後の空白は語間のアキであってコマンドの一部ではない）。
  /// ノードの span も最後の引数で閉じる。
  ///
  /// 必須引数を 1 つも読まなかった場合、コマンド名の直後のトリビアはコマンド呼び出しに残す
  /// （`\noindent 本文` / `\pagebreak` / 数式記号 `\alpha b` のように、トリビアがコマンド名の
  /// 終端を示しているだけの位置。返すと段落先頭に空白が入る）。コマンド名と引数の間・
  /// 引数どうしの間のトリビアも引数探索が成功した側なのでコマンド呼び出しに残る。
  fn parse_command_call(
    &mut self,
    cmd_token: Token,
    mode: ParseMode,
    out: &mut bumpalo::collections::Vec<'a, CstElement<'a>>,
  ) -> Result<(), SyntaxError> {
    let start_span = cmd_token.span;
    let command_name = cmd_token.command_name(self.source);
    let mut children = bumpalo::collections::Vec::new_in(self.arena);
    children.push(CstElement::Token(cmd_token));

    self.skip_trivia(&mut children);
    self.parse_single_opt_arg(&mut children)?;

    // 引数を 1 つも読まないまま確定する場合は、ここまでのトリビアを含めた位置で閉じる。
    let mut end = self.last_span;
    // 次の引数を探して跨いだトリビア。引数が見つかれば `children` へ、見つからなければ `out` へ移す。
    let mut pending = bumpalo::collections::Vec::new_in(self.arena);

    // `None` は「個数で打ち切らない」。
    let max_args = match mode {
      ParseMode::Math => (self.modes.math_command_arg_count)(command_name),
      ParseMode::Text => None,
    };
    let mut arg_index = 0usize;
    while max_args.is_none_or(|max| return arg_index < max) && self.peek_kind() == Some(TokenKind::LBrace) {
      children.append(&mut pending);
      let arg_node = match (self.modes.command_arg)(command_name, arg_index) {
        ArgMode::Verbatim => self.parse_verbatim_arg()?,
        ArgMode::Inherit => self.parse_mandatory_arg(mode)?,
        ArgMode::Text => self.parse_mandatory_arg(ParseMode::Text)?,
        ArgMode::Math => self.parse_mandatory_arg(ParseMode::Math)?,
        ArgMode::CommaList => self.parse_delimited(
          TokenKind::LBrace,
          TokenKind::RBrace,
          SyntaxKind::MandatoryArg,
          mode,
          &COMMA_LIST_SEPARATORS,
        )?,
      };
      arg_index += 1;
      end = arg_node.span;
      children.push(CstElement::Node(arg_node));
      self.skip_trivia(&mut pending);
    }

    out.push(CstElement::Node(self.alloc_node(SyntaxKind::CommandCall, start_span.merge(end), children)));
    out.append(&mut pending);
    return Ok(());
  }

  /// `(open, close)` で囲まれた区間をパースする共通ヘルパ
  ///
  /// 終端 `close_kind` の判定はこのループだけが持つ（[`Self::parse_element`] は終端を受け取らない）。
  /// 閉じないまま入力が尽きたら [`SyntaxError::UnclosedDelimiter`] を返す。`separators` は区間の直下でエスケープを
  /// 受け付ける区切りの字（[`Self::parse_element`] へそのまま渡す）。
  fn parse_delimited(
    &mut self,
    open_kind: TokenKind,
    close_kind: TokenKind,
    node_kind: SyntaxKind,
    mode: ParseMode,
    separators: &[char],
  ) -> Result<&'a CstNode<'a>, SyntaxError> {
    let open = self.expect(open_kind)?;
    let start_span = open.span;
    let mut children = bumpalo::collections::Vec::new_in(self.arena);
    children.push(CstElement::Token(open));

    loop {
      self.skip_trivia(&mut children);
      match self.peek_kind() {
        Some(k) if k == close_kind => break,
        None => {
          return Err(SyntaxError::UnclosedDelimiter {
            open_kind,
            span: start_span.into(),
          });
        },
        _ => {},
      }
      self.parse_element(&mut children, mode, separators)?;
    }

    let close = self.take_peeked();
    children.push(CstElement::Token(close));

    return Ok(self.alloc_node(node_kind, start_span.merge(self.last_span), children));
  }

  /// 任意引数をパース: `[...]`
  ///
  /// key=value / インデックス指定のため常にテキストモードでパースする。
  fn parse_opt_arg(&mut self) -> Result<&'a CstNode<'a>, SyntaxError> {
    return self.parse_delimited(
      TokenKind::LBracket,
      TokenKind::RBracket,
      SyntaxKind::OptArg,
      ParseMode::Text,
      &OPT_ARG_SEPARATORS,
    );
  }

  /// 任意引数を高々 1 組読んで `children` へ積む（P3: コマンド名／環境名の直後に 1 組だけ）
  ///
  /// 読んだ後のトリビアも `children` へ積み、続きが `[` なら 2 組目を読み切ってから
  /// [`SyntaxError::MultipleOptArgs`] にする（ラベルが 2 組目の `[...]` 全体を指すようにするため。
  /// 2 組目が閉じていなければ読み切りの途中で [`SyntaxError::UnclosedDelimiter`] が先に出る）。
  /// 通常のコマンド・環境はトリビアを跨いで引数を探すので、空白・改行を挟んだ `[` も 2 組目として
  /// 扱う（`[` は本文に書けず、裸なら [`SyntaxError::BareBracket`] になる文字なので、意味の衝突はない）。
  fn parse_single_opt_arg(
    &mut self,
    children: &mut bumpalo::collections::Vec<'a, CstElement<'a>>,
  ) -> Result<(), SyntaxError> {
    if self.peek_kind() != Some(TokenKind::LBracket) {
      return Ok(());
    }
    let opt_node = self.parse_opt_arg()?;
    children.push(CstElement::Node(opt_node));
    self.skip_trivia(children);

    if self.peek_kind() == Some(TokenKind::LBracket) {
      let second = self.parse_opt_arg()?;
      return Err(SyntaxError::MultipleOptArgs {
        span: second.span.into(),
      });
    }
    return Ok(());
  }

  /// 必須引数をパース: `{...}`
  fn parse_mandatory_arg(&mut self, mode: ParseMode) -> Result<&'a CstNode<'a>, SyntaxError> {
    return self.parse_delimited(TokenKind::LBrace, TokenKind::RBrace, SyntaxKind::MandatoryArg, mode, &[]);
  }

  /// 必須引数を生読みする: `{...}` をブレースバランスで
  ///
  /// ノード種別が [`SyntaxKind::MandatoryArg`] のままなのは、ブレースバランス走査が `{}` の意味 1
  /// 「引数境界」の解釈であって第 3 の意味を作らないため（P4）。
  fn parse_verbatim_arg(&mut self) -> Result<&'a CstNode<'a>, SyntaxError> {
    let open = self.expect(TokenKind::LBrace)?;
    debug_assert!(
      self.peeked_token.is_none(),
      "the preceding `self.expect(TokenKind::LBrace)` consumes the peeked token, so the buffer is empty \
       here, which means the lexer cursor is right after the opening `{{`"
    );
    let mut children = bumpalo::collections::Vec::new_in(self.arena);
    children.push(CstElement::Token(open));

    let Some(body_span) = self.lexer.scan_verbatim_balanced() else {
      return Err(SyntaxError::UnclosedDelimiter {
        open_kind: TokenKind::LBrace,
        span: open.span.into(),
      });
    };
    self.last_span = body_span;
    // 本体が空でもトークンを 1 個積み、「引数の子は `{` / 本体 / `}` の 3 個」を利用側の不変条件にする。
    children.push(CstElement::Token(Token::new(TokenKind::VerbatimText, body_span)));

    let close = self.expect(TokenKind::RBrace)?;
    children.push(CstElement::Token(close));

    return Ok(self.alloc_node(SyntaxKind::MandatoryArg, open.span.merge(self.last_span), children));
  }

  /// インライン数式をパース: `$...$`
  ///
  /// `$` の前で入力が尽きた場合は [`SyntaxError::UnclosedInlineMath`] を返す。
  fn parse_inline_math(&mut self, dollar_open: Token) -> Result<&'a CstNode<'a>, SyntaxError> {
    let start_span = dollar_open.span;
    let mut children = bumpalo::collections::Vec::new_in(self.arena);
    children.push(CstElement::Token(dollar_open));

    loop {
      // 終端の判定より先にトリビアを積む。先読みがトリビアのままでは閉じ `$` を見落とし、
      // `parse_element` の前提条件（先読みは非トリビア）も破る。
      self.skip_trivia(&mut children);
      match self.peek_kind() {
        Some(TokenKind::Dollar) => {
          let dollar_close = self.take_peeked();
          children.push(CstElement::Token(dollar_close));
          break;
        },
        None => {
          return Err(SyntaxError::UnclosedInlineMath {
            span: start_span.into(),
          });
        },
        _ => self.parse_element(&mut children, ParseMode::Math, &[])?,
      }
    }

    let math_span = start_span.merge(self.last_span);
    return Ok(self.alloc_node(SyntaxKind::InlineMath, math_span, children));
  }

  /// 数式モード内のグループをパース: `{...}`
  ///
  /// `$` または EOF で閉じられないまま終わった場合は [`SyntaxError::UnclosedMathGroup`] を返す。
  fn parse_math_group(&mut self) -> Result<&'a CstNode<'a>, SyntaxError> {
    let lbrace = self.expect(TokenKind::LBrace)?;
    let start_span = lbrace.span;
    let mut children = bumpalo::collections::Vec::new_in(self.arena);
    children.push(CstElement::Token(lbrace));

    loop {
      // 終端の判定より先にトリビアを積む。先読みがトリビアのままでは `}` や閉じていないグループの `$` を
      // 見落とし、`parse_element` の前提条件（先読みは非トリビア）も破る。
      self.skip_trivia(&mut children);
      match self.peek_kind() {
        Some(TokenKind::RBrace) => {
          let rbrace = self.take_peeked();
          children.push(CstElement::Token(rbrace));
          break;
        },
        Some(TokenKind::Dollar) | None => {
          return Err(SyntaxError::UnclosedMathGroup {
            span: start_span.into(),
          });
        },
        _ => self.parse_element(&mut children, ParseMode::Math, &[])?,
      }
    }

    let group_span = start_span.merge(self.last_span);
    return Ok(self.alloc_node(SyntaxKind::MathGroup, group_span, children));
  }

  /// 数式内の上付き・下付きスクリプトをパースする: `_{...}`, `^{...}`
  ///
  /// 内容は `{...}` グループのみを受け付ける。`$x^2$` のような裸の 1 トークンも
  /// `$x^\alpha$` のような裸のコマンドも [`SyntaxError::ScriptRequiresGroup`] にする。
  fn parse_math_script(&mut self, kind: SyntaxKind) -> Result<&'a CstNode<'a>, SyntaxError> {
    let script_token = self.take_peeked();
    let start_span = script_token.span;
    let mut children = bumpalo::collections::Vec::new_in(self.arena);
    children.push(CstElement::Token(script_token));

    self.skip_trivia(&mut children);

    match self.peek_kind() {
      Some(TokenKind::LBrace) => {
        let group = self.parse_math_group()?;
        children.push(CstElement::Node(group));
      },
      // 字句として不正な `\`（`\<空白>` や入力末尾の `\`）は「囲みが足りない」ではないので、
      // 数式内の他の位置と同じ診断にする（`$x^{\ }$` と書いても直らないため）。
      Some(TokenKind::Unknown) => {
        let token = self.take_peeked();
        return Err(SyntaxError::InvalidBackslash {
          span: token.span.into(),
        });
      },
      Some(TokenKind::CombiningMarkOnSyntaxChar) => {
        let token = self.take_peeked();
        return Err(SyntaxError::CombiningMarkOnSyntaxChar {
          span: token.span.into(),
        });
      },
      Some(_) => {
        return Err(SyntaxError::ScriptRequiresGroup {
          span: start_span.into(),
        });
      },
      None => {
        return Err(SyntaxError::UnexpectedEof {
          span: self.last_span.into(),
        });
      },
    }

    let end = self.last_span;
    return Ok(self.alloc_node(kind, start_span.merge(end), children));
  }

  /// 期待されるトークンを消費する
  fn expect(&mut self, expected: TokenKind) -> Result<Token, SyntaxError> {
    match self.peek_kind() {
      Some(kind) if kind == expected => {
        let token = self.take_peeked();
        return Ok(token);
      },
      Some(TokenKind::CombiningMarkOnSyntaxChar) => {
        let token = self.take_peeked();
        return Err(SyntaxError::CombiningMarkOnSyntaxChar {
          span: token.span.into(),
        });
      },
      Some(kind) => {
        let span = self.peeked().span;
        return Err(SyntaxError::UnexpectedToken {
          kind,
          span: span.into(),
        });
      },
      None => {
        return Err(SyntaxError::UnexpectedEof {
          span: self.last_span.into(),
        });
      },
    }
  }

  /// `\begin` / `\end` の環境名の引数から名前を読む
  ///
  /// 名前は `{` `}` の間のちょうど 1 個の `Text` トークン（空の `\begin{}` は空文字列で、未知の環境として評価器が
  /// 診断する）。`view::EnvironmentView` も同じ 1 個のトークンを名前として読むので、ここで本体の読み取り方を決めた
  /// 名前と評価器がディスパッチする名前は一致する。
  ///
  /// # Errors
  ///
  /// 空白・エスケープ・コマンド・数式など、`Text` 1 個以外の要素を含む場合に
  /// [`SyntaxError::InvalidEnvironmentName`] を返します。
  fn environment_name(&self, arg_node: &CstNode<'a>) -> Result<&'a str, SyntaxError> {
    let [_open, inner @ .., _close] = arg_node.children else {
      unreachable!("parse_mandatory_arg always pushes `{{` and `}}` as the first and last children")
    };
    return match inner {
      [] => Ok(""),
      [CstElement::Token(token)] if token.kind == TokenKind::Text => Ok(token.text(self.source)),
      _ => Err(SyntaxError::InvalidEnvironmentName {
        span: arg_node.span.into(),
      }),
    };
  }

  /// `CstNode` をアリーナに確保するヘルパー
  fn alloc_node(
    &self,
    kind: SyntaxKind,
    span: Span,
    children: bumpalo::collections::Vec<'a, CstElement<'a>>,
  ) -> &'a CstNode<'a> {
    let children_slice = children.into_bump_slice();
    return self.arena.alloc(CstNode {
      kind,
      span,
      children: children_slice,
    });
  }
}

/// ソーステキストをパースしてアリーナベースの CST を返す
///
/// # Errors
///
/// 構文エラーが発生した場合
pub(in crate::frontend) fn parse_cst<'a>(
  source: &'a str,
  arena: &'a Bump,
  modes: ModeResolver,
) -> Result<&'a CstNode<'a>, SyntaxError> {
  let lexer = Lexer::new(source);
  let mut parser = Parser::new(source, lexer, arena, modes);
  let root = parser.parse_root()?;
  debug!(source_byte_count = source.len(), "built the CST");
  return Ok(root);
}

#[cfg(test)]
mod tests {
  use miette::SourceSpan;
  use proptest::prelude::*;

  use super::*;
  use crate::frontend::syntax::{lexer, preservation};

  /// テスト用の環境名 → [`BodyMode`] 解決関数
  fn test_env_body(name: &str) -> BodyMode {
    return match name {
      "equation" => BodyMode::Math,
      "code" => BodyMode::Verbatim,
      _ => BodyMode::Text,
    };
  }

  /// テスト用の（コマンド名, 引数位置）→ [`ArgMode`] 解決関数
  ///
  /// `vurl` は全必須引数が verbatim なコマンド、`vhref` は第 1 引数だけが verbatim なコマンド、`vcite` は必須引数が
  /// `,` 区切りの項目列のコマンド、`vtext` は必須引数をテキストとして読む数式コマンドのスタンドイン、`vnum` は必須引数を外側によらず数式として読む
  /// コマンドのスタンドイン。
  fn test_command_arg(name: &str, index: usize) -> ArgMode {
    return match (name, index) {
      ("vurl", _) | ("vhref", 0) => ArgMode::Verbatim,
      ("vcite", _) => ArgMode::CommaList,
      ("vtext", _) => ArgMode::Text,
      ("vnum", _) => ArgMode::Math,
      _ => ArgMode::Inherit,
    };
  }

  /// テスト用の数式内コマンド名 → 必須引数の個数の解決関数
  ///
  /// `vfrac` は 2 個、`valpha` は 0 個、`vtext` は 1 個の必須引数を取る数式コマンドのスタンドイン。それ以外は数式の語彙に
  /// 無い扱い（`None`）で、個数で打ち切らない。
  fn test_math_arg_count(name: &str) -> Option<usize> {
    return match name {
      "vfrac" => Some(2),
      "vtext" => Some(1),
      "valpha" => Some(0),
      _ => None,
    };
  }

  /// テスト用の [`ModeResolver`]
  fn test_modes() -> ModeResolver {
    return ModeResolver {
      env_body: test_env_body,
      command_arg: test_command_arg,
      math_command_arg_count: test_math_arg_count,
    };
  }

  /// テスト用の `parse_cst` ラッパ
  fn parse_cst<'a>(source: &'a str, arena: &'a Bump) -> Result<&'a CstNode<'a>, SyntaxError> {
    return super::parse_cst(source, arena, test_modes());
  }

  fn parse_cst_ok<'a>(source: &'a str, arena: &'a Bump) -> &'a CstNode<'a> { return parse_cst(source, arena).unwrap(); }

  #[test]
  fn empty_input_returns_root() {
    let arena = Bump::new();
    let cst = parse_cst_ok("", &arena);
    assert_eq!(cst.kind, SyntaxKind::Root);
    assert_eq!(cst.children, []);
  }

  #[test]
  fn plain_text() {
    let arena = Bump::new();
    let cst = parse_cst_ok("hello world", &arena);
    assert_eq!(cst.kind, SyntaxKind::Root);
    assert_eq!(cst.children.len(), 3);
    assert!(matches!(&cst.children[0], CstElement::Token(t) if t.kind == TokenKind::Text));
    assert!(matches!(&cst.children[1], CstElement::Token(t) if t.kind == TokenKind::Whitespace));
    assert!(matches!(&cst.children[2], CstElement::Token(t) if t.kind == TokenKind::Text));
  }

  #[test]
  fn paragraph_break() {
    let arena = Bump::new();
    let cst = parse_cst_ok("first\n\nsecond", &arena);
    assert_eq!(cst.children.len(), 3);
    assert!(matches!(&cst.children[1], CstElement::Token(t) if t.kind == TokenKind::ParagraphBreak));
  }

  #[test]
  fn line_break_token() {
    let arena = Bump::new();
    let cst = parse_cst_ok("hello\\\\world", &arena);
    assert_eq!(cst.children.len(), 3);
    assert!(matches!(&cst.children[1], CstElement::Token(t) if t.kind == TokenKind::LineBreak));
  }

  #[test]
  fn escaped_char_is_token() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\{", &arena);
    assert_eq!(cst.children.len(), 1);
    assert!(matches!(&cst.children[0], CstElement::Token(t) if t.kind == TokenKind::Escaped));
  }

  #[test]
  fn comments_are_preserved_in_cst() {
    let arena = Bump::new();
    let cst = parse_cst_ok("// comment\nhello", &arena);
    let has_comment = cst.children.iter().any(|e| matches!(e, CstElement::Token(t) if t.kind == TokenKind::Comment));
    let has_text = cst.children.iter().any(|e| matches!(e, CstElement::Token(t) if t.kind == TokenKind::Text));
    assert!(has_comment);
    assert!(has_text);
  }

  #[test]
  fn command_without_args() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\foo", &arena);
    assert_eq!(cst.children.len(), 1);
    if let CstElement::Node(n) = &cst.children[0] {
      assert_eq!(n.kind, SyntaxKind::CommandCall);
      assert_eq!(n.children.len(), 1);
    } else {
      panic!("CommandCall ノードが期待されます");
    }
  }

  #[test]
  fn command_with_one_required_arg() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\bold{hello}", &arena);
    assert_eq!(cst.children.len(), 1);
    if let CstElement::Node(cmd) = &cst.children[0] {
      assert_eq!(cmd.kind, SyntaxKind::CommandCall);
      let args: Vec<_> = cmd.children_of_kind(SyntaxKind::MandatoryArg).collect();
      assert_eq!(args.len(), 1);
    } else {
      panic!("CommandCall ノードが期待されます");
    }
  }

  #[test]
  fn command_with_optional_and_required_args() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\cmd[opt]{arg}", &arena);
    if let CstElement::Node(cmd) = &cst.children[0] {
      let opt_args: Vec<_> = cmd.children_of_kind(SyntaxKind::OptArg).collect();
      let req_args: Vec<_> = cmd.children_of_kind(SyntaxKind::MandatoryArg).collect();
      assert_eq!(opt_args.len(), 1);
      assert_eq!(req_args.len(), 1);
    } else {
      panic!("CommandCall ノードが期待されます");
    }
  }

  #[test]
  fn simple_environment() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\begin{center}hello\\end{center}", &arena);
    assert_eq!(cst.children.len(), 1);
    if let CstElement::Node(env) = &cst.children[0] {
      assert_eq!(env.kind, SyntaxKind::Environment);
      assert!(env.first_child_of_kind(SyntaxKind::EnvironmentBegin).is_some());
      assert!(env.first_child_of_kind(SyntaxKind::EnvironmentBody).is_some());
      assert!(env.first_child_of_kind(SyntaxKind::EnvironmentEnd).is_some());
    } else {
      panic!("Environment ノードが期待されます");
    }
  }

  #[test]
  fn nested_environments() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\begin{outer}\\begin{inner}text\\end{inner}\\end{outer}", &arena);
    if let CstElement::Node(env) = &cst.children[0] {
      let body = env.first_child_of_kind(SyntaxKind::EnvironmentBody).unwrap();
      let inner_env: Vec<_> = body.children_of_kind(SyntaxKind::Environment).collect();
      assert_eq!(inner_env.len(), 1);
    } else {
      panic!("Environment ノードが期待されます");
    }
  }

  #[test]
  fn environment_mismatched_end_is_error() {
    let arena = Bump::new();
    let result = parse_cst("\\begin{foo}content\\end{bar}", &arena);
    assert!(matches!(result, Err(SyntaxError::MismatchedEnvironment { .. })));
  }

  #[test]
  fn environment_name_must_be_a_single_word() {
    // 環境名は文字列として読む。空白・エスケープ・コマンドで割れた名前を連結して通さない（verbatim の判定と評価器の
    // 名前が食い違わないことの前提）
    for source in [
      r"\begin{code x}abc\end{code x}",
      r"\begin{code\_x}abc\end{code\_x}",
      r"\begin{center\foo}a\end{center}",
      r"\begin{center}a\end{cen$x$ter}",
    ] {
      let arena = Bump::new();

      let result = parse_cst(source, &arena);

      assert!(matches!(result, Err(SyntaxError::InvalidEnvironmentName { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn empty_environment_name_is_left_to_the_evaluator() {
    let arena = Bump::new();

    let result = parse_cst(r"\begin{}a\end{}", &arena);

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn simple_inline_math() {
    let arena = Bump::new();
    let cst = parse_cst_ok("$x$", &arena);
    assert_eq!(cst.children.len(), 1);
    if let CstElement::Node(math) = &cst.children[0] {
      assert_eq!(math.kind, SyntaxKind::InlineMath);
    } else {
      panic!("InlineMath ノードが期待されます");
    }
  }

  #[test]
  fn inline_math_with_group() {
    let arena = Bump::new();
    let cst = parse_cst_ok("${x}$", &arena);
    if let CstElement::Node(math) = &cst.children[0] {
      let groups: Vec<_> = math.children_of_kind(SyntaxKind::MathGroup).collect();
      assert_eq!(groups.len(), 1);
    } else {
      panic!("InlineMath ノードが期待されます");
    }
  }

  #[test]
  fn bare_group_at_top_level_is_error() {
    let arena = Bump::new();
    let result = parse_cst("{hello}", &arena);
    assert!(matches!(result, Err(SyntaxError::BareGroup { .. })));
  }

  #[test]
  fn bare_group_in_paragraph_is_error() {
    let arena = Bump::new();
    let result = parse_cst("hello {world}", &arena);
    assert!(matches!(result, Err(SyntaxError::BareGroup { .. })));
  }

  #[test]
  fn bare_group_in_environment_body_is_error() {
    // 注意: `\begin{env}{x}\end{env}` の `{x}` は \begin の追加 mandatory arg として
    // 解釈されるため、本体内 bare group のテストには `text{bare}` のように先頭にテキストを置く。
    let arena = Bump::new();
    let result = parse_cst(r"\begin{env}text{bare}\end{env}", &arena);
    assert!(matches!(result, Err(SyntaxError::BareGroup { .. })));
  }

  #[test]
  fn unexpected_rbrace_at_top_level() {
    let arena = Bump::new();
    let result = parse_cst("}", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnexpectedToken {
        kind: TokenKind::RBrace,
        ..
      })
    ));
  }

  #[test]
  fn unexpected_rbracket_at_top_level() {
    let arena = Bump::new();
    let result = parse_cst("]", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnexpectedToken {
        kind: TokenKind::RBracket,
        ..
      })
    ));
  }

  #[test]
  fn stray_rbrace_in_environment_body_is_error_not_hang() {
    let arena = Bump::new();
    let result = parse_cst(r"\begin{env}}\end{env}", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnexpectedToken {
        kind: TokenKind::RBrace,
        ..
      })
    ));
  }

  #[test]
  fn trivia_only_source_is_root_of_trivia_tokens() {
    // トリビアだけのソースは parse_root のループが積み切って EOF で抜け、parse_element を呼ばない
    let arena = Bump::new();
    let cst = parse_cst_ok("  // c", &arena);
    let kinds: Vec<TokenKind> = cst
      .children
      .iter()
      .map(|element| {
        return match element {
          CstElement::Token(token) => token.kind,
          CstElement::Node(node) => panic!("トリビアだけのソースにノード {:?} は出ない", node.kind),
        };
      })
      .collect();
    assert_eq!(kinds, vec![TokenKind::Whitespace, TokenKind::Comment]);
  }

  #[test]
  fn environment_body_ending_in_trivia_without_end_is_error() {
    let arena = Bump::new();
    let result = parse_cst("\\begin{env}body \n", &arena);
    assert!(matches!(result, Err(SyntaxError::UnclosedEnvironment { .. })));
  }

  #[test]
  #[should_panic(expected = "has pushed all trivia")]
  fn parse_element_does_not_skip_leading_trivia() {
    let arena = Bump::new();
    let source = " x";
    let mut parser = Parser::new(source, Lexer::new(source), &arena, test_modes());
    let mut children = bumpalo::collections::Vec::new_in(&arena);
    let _ = parser.parse_element(&mut children, ParseMode::Text, &[]);
  }

  #[test]
  #[should_panic(expected = "when lookahead is None")]
  fn parse_element_does_not_accept_eof() {
    let arena = Bump::new();
    let source = "";
    let mut parser = Parser::new(source, Lexer::new(source), &arena, test_modes());
    let mut children = bumpalo::collections::Vec::new_in(&arena);
    let _ = parser.parse_element(&mut children, ParseMode::Text, &[]);
  }

  #[test]
  fn stray_rbracket_in_mandatory_arg_is_error_not_hang() {
    let arena = Bump::new();
    let result = parse_cst(r"\cmd{abc]def}", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnexpectedToken {
        kind: TokenKind::RBracket,
        ..
      })
    ));
  }

  #[test]
  fn stray_rbrace_in_opt_arg_is_error_not_hang() {
    let arena = Bump::new();
    let result = parse_cst(r"\cmd[abc}def]{x}", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnexpectedToken {
        kind: TokenKind::RBrace,
        ..
      })
    ));
  }

  #[test]
  fn unclosed_brace_in_command_arg_returns_unclosed_delimiter() {
    let arena = Bump::new();
    let result = parse_cst(r"\cmd{unclosed", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnclosedDelimiter {
        open_kind: TokenKind::LBrace,
        ..
      })
    ));
  }

  #[test]
  fn unclosed_bracket_in_opt_arg_returns_unclosed_delimiter() {
    let arena = Bump::new();
    let result = parse_cst(r"\cmd[opt", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnclosedDelimiter {
        open_kind: TokenKind::LBracket,
        ..
      })
    ));
  }

  // --- 終端の所有 -------------------------------------------------------

  #[test]
  fn nested_closers_in_math_arg_are_consumed_by_their_own_loops() {
    // `{{a}}` の内側の `}` は数式グループのループが、外側の `}` は引数のループが消費する。
    let arena = Bump::new();
    let cst = parse_cst_ok(r"$\vfrac{{a}}{b}$", &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let cmd = math.first_child_of_kind(SyntaxKind::CommandCall).expect("CommandCall ノードが期待されます");
    let args: Vec<_> = cmd.children_of_kind(SyntaxKind::MandatoryArg).collect();
    assert_eq!(args.len(), 2, "第 1 引数と第 2 引数の 2 つのはず");
    assert!(args[0].first_child_of_kind(SyntaxKind::MathGroup).is_some(), "第 1 引数の中身は MathGroup のはず");
    assert!(
      math.first_child_of_kind(SyntaxKind::MathGroup).is_none(),
      "数式本体の直下に MathGroup が漏れないはず"
    );
  }

  #[test]
  fn trivia_before_closer_stays_inside_the_arg() {
    // 終端の直前のトリビアはループが終端判定より先に積むので、引数の子として `}` の手前に残る。
    let arena = Bump::new();
    let cst = parse_cst_ok(r"\cmd{x }", &arena);
    let cmd = cst.first_child_of_kind(SyntaxKind::CommandCall).expect("CommandCall ノードが期待されます");
    let arg = cmd.first_child_of_kind(SyntaxKind::MandatoryArg).expect("MandatoryArg ノードが期待されます");
    let kinds: Vec<TokenKind> = arg
      .children
      .iter()
      .filter_map(|element| {
        return match element {
          CstElement::Token(token) => Some(token.kind),
          CstElement::Node(_) => None,
        };
      })
      .collect();
    assert_eq!(
      kinds,
      vec![
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::Whitespace,
        TokenKind::RBrace
      ]
    );
  }

  #[test]
  fn top_level_end_is_stray_end_error() {
    let arena = Bump::new();
    let result = parse_cst(r"\end{foo}", &arena);
    assert!(matches!(result, Err(SyntaxError::StrayEnd { .. })));
  }

  #[test]
  fn unexpected_token_error_message_uses_display() {
    let arena = Bump::new();
    let err = parse_cst("}", &arena).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains('}'), "メッセージに '}}' が含まれるべき: {msg}");
    assert!(!msg.contains("RBrace"), "Debug 由来の識別子が漏れている: {msg}");
  }

  #[test]
  fn lone_backslash_at_eof_is_error() {
    let arena = Bump::new();
    let result = parse_cst(r"\", &arena);
    assert!(matches!(result, Err(SyntaxError::InvalidBackslash { .. })));
  }

  #[test]
  fn invalid_backslash_in_math_is_error() {
    let arena = Bump::new();
    let result = parse_cst(r"$x \ y$", &arena);
    assert!(matches!(result, Err(SyntaxError::InvalidBackslash { .. })));
  }

  #[test]
  fn combining_mark_on_closing_brace_is_error() {
    let arena = Bump::new();
    let result = parse_cst("${x}\u{0302}_{2}$", &arena);
    let Err(SyntaxError::CombiningMarkOnSyntaxChar { span }) = result else {
      panic!("結合文字の付いた }} は構文エラーのはず: {result:?}");
    };
    assert_eq!((span.offset(), span.len()), (3, 3), "`}}` と U+0302 を指す");
  }

  #[test]
  fn combining_mark_on_script_group_is_reported_as_such() {
    let arena = Bump::new();
    let result = parse_cst("$x^ {\u{0302}2}$", &arena);
    assert!(matches!(result, Err(SyntaxError::CombiningMarkOnSyntaxChar { .. })), "{result:?}");
  }

  #[test]
  fn combining_mark_on_syntax_char_in_text_is_error() {
    let arena = Bump::new();
    let result = parse_cst("\\bold{x}\u{0302}", &arena);
    assert!(matches!(result, Err(SyntaxError::CombiningMarkOnSyntaxChar { .. })), "{result:?}");
  }

  #[test]
  fn combining_mark_on_expected_brace_is_reported_as_such() {
    // 決まったトークンを待つ位置（verbatim 引数の閉じ括弧・環境名の開き括弧）でも、汎用の「予期しないトークン」にしない
    for source in [
      "\\code{a}\u{0302}",
      "\\begin{\u{0302}itemize}\n\\end{itemize}",
    ] {
      let arena = Bump::new();
      let result = parse_cst(source, &arena);
      assert!(matches!(result, Err(SyntaxError::CombiningMarkOnSyntaxChar { .. })), "{source:?}: {result:?}");
    }
  }

  #[test]
  fn environment_without_end_is_error() {
    let arena = Bump::new();
    let result = parse_cst(r"\begin{env}body without end", &arena);
    assert!(matches!(result, Err(SyntaxError::UnclosedEnvironment { .. })));
  }

  #[test]
  fn environment_without_end_after_args_is_error() {
    let arena = Bump::new();
    let result = parse_cst(r"\begin{env}[opt]body", &arena);
    assert!(matches!(result, Err(SyntaxError::UnclosedEnvironment { .. })));
  }

  #[test]
  fn math_group_unclosed_by_dollar_is_error() {
    let arena = Bump::new();
    let result = parse_cst("${x$", &arena);
    assert!(matches!(result, Err(SyntaxError::UnclosedMathGroup { .. })));
  }

  #[test]
  fn math_group_unclosed_by_eof_is_error() {
    let arena = Bump::new();
    let result = parse_cst("${x", &arena);
    assert!(matches!(result, Err(SyntaxError::UnclosedMathGroup { .. })));
  }

  #[test]
  fn environment_directly_in_inline_math_is_environment_node() {
    let arena = Bump::new();
    let cst = parse_cst_ok(r"$\begin{foo}a\end{foo}$", &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    assert_eq!(math.kind, SyntaxKind::InlineMath);
    assert!(math.first_child_of_kind(SyntaxKind::Environment).is_some());
    assert!(math.first_child_of_kind(SyntaxKind::CommandCall).is_none());
  }

  #[test]
  fn environment_directly_in_math_group_is_environment_node() {
    let arena = Bump::new();
    let cst = parse_cst_ok(r"${\begin{foo}a\end{foo}}$", &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let group = math.first_child_of_kind(SyntaxKind::MathGroup).expect("MathGroup ノードが期待されます");
    assert!(group.first_child_of_kind(SyntaxKind::Environment).is_some());
    assert!(group.first_child_of_kind(SyntaxKind::CommandCall).is_none());
  }

  #[test]
  fn end_directly_in_inline_math_is_stray_end_error() {
    let arena = Bump::new();
    let result = parse_cst(r"$a\end{foo}$", &arena);
    assert!(matches!(result, Err(SyntaxError::StrayEnd { .. })));
  }

  #[test]
  fn end_directly_in_math_group_is_stray_end_error() {
    let arena = Bump::new();
    let result = parse_cst(r"${a\end{foo}}$", &arena);
    assert!(matches!(result, Err(SyntaxError::StrayEnd { .. })));
  }

  #[test]
  fn trivia_before_closing_dollar_and_brace_stays_in_math() {
    // 終端の直前のトリビアは数式の子として残り、閉じ `$` / `}` を数式モード内の記号として弾かない
    let arena = Bump::new();
    let cst = parse_cst_ok("$ { x } $", &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let kinds = |node: &CstNode<'_>| -> Vec<String> {
      return node
        .children
        .iter()
        .map(|child| {
          return match child {
            CstElement::Token(token) => format!("{:?}", token.kind),
            CstElement::Node(node) => format!("{:?}", node.kind),
          };
        })
        .collect();
    };
    assert_eq!(kinds(math), ["Dollar", "Whitespace", "MathGroup", "Whitespace", "Dollar"]);
    let group = math.first_child_of_kind(SyntaxKind::MathGroup).expect("MathGroup ノードが期待されます");
    assert_eq!(kinds(group), ["LBrace", "Whitespace", "Text", "Whitespace", "RBrace"]);
  }

  #[test]
  fn span_tracks_command_with_arg() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\bold{text}", &arena);
    if let CstElement::Node(cmd) = &cst.children[0] {
      assert_eq!(cmd.span, Span::new(0, 11));
    }
  }

  #[test]
  fn span_tracks_environment() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\begin{env}body\\end{env}", &arena);
    if let CstElement::Node(env) = &cst.children[0] {
      assert_eq!(env.span, Span::new(0, 24));
    }
  }

  #[test]
  fn span_tracks_inline_math() {
    let arena = Bump::new();
    let cst = parse_cst_ok("$x$", &arena);
    if let CstElement::Node(math) = &cst.children[0] {
      assert_eq!(math.span, Span::new(0, 3));
    }
  }

  #[test]
  fn unclosed_inline_math_is_error() {
    let arena = Bump::new();
    let result = parse_cst("$x", &arena);
    assert!(matches!(result, Err(SyntaxError::UnclosedInlineMath { .. })));
  }

  #[test]
  fn currency_dollar_without_escape_is_error() {
    let arena = Bump::new();
    let result = parse_cst("price is 100$", &arena);
    assert!(matches!(result, Err(SyntaxError::UnclosedInlineMath { .. })));
  }

  #[test]
  fn bare_lbracket_in_text_is_error() {
    let arena = Bump::new();
    let result = parse_cst("hello [world", &arena);
    assert!(matches!(result, Err(SyntaxError::BareBracket { .. })));
  }

  #[test]
  fn escaped_bracket_in_text_is_ok() {
    let arena = Bump::new();
    let cst = parse_cst_ok(r"hello \[0\]", &arena);
    let has_escaped = cst.children.iter().any(|e| matches!(e, CstElement::Token(t) if t.kind == TokenKind::Escaped));
    assert!(has_escaped);
  }

  #[test]
  fn bare_lbracket_in_inline_math_is_error() {
    let arena = Bump::new();
    let result = parse_cst("$[0,1]$", &arena);
    assert!(matches!(result, Err(SyntaxError::BareBracket { .. })));
  }

  #[test]
  fn command_call_ends_at_its_last_argument() {
    // 引数の後で見つからなかったトリビアはコマンド呼び出しに含めず、親の子として返す
    let arena = Bump::new();
    let cst = parse_cst_ok(r"\bold{x} y", &arena);

    assert_eq!(cst.children.len(), 3);
    let CstElement::Node(command) = &cst.children[0] else {
      panic!("先頭はコマンド呼び出しノードである: {:?}", cst.children[0])
    };
    assert_eq!(command.kind, SyntaxKind::CommandCall);
    assert_eq!(&r"\bold{x} y"[command.span.start as usize..command.span.end as usize], r"\bold{x}");
    assert!(matches!(&cst.children[1], CstElement::Token(t) if t.kind == TokenKind::Whitespace));
    assert!(matches!(&cst.children[2], CstElement::Token(t) if t.kind == TokenKind::Text));
  }

  #[test]
  fn command_call_ends_at_its_last_argument_before_a_newline() {
    // 改行・コメントも同じ扱い（トリビアの種類で分岐しない）
    let arena = Bump::new();
    let cst = parse_cst_ok("\\bold{x}\n// 註\ny", &arena);

    let CstElement::Node(command) = &cst.children[0] else {
      panic!("先頭はコマンド呼び出しノードである: {:?}", cst.children[0])
    };
    assert_eq!(command.span.end as usize, r"\bold{x}".len());
    assert!(matches!(&cst.children[1], CstElement::Token(t) if t.kind == TokenKind::Newline));
    assert!(matches!(&cst.children[2], CstElement::Token(t) if t.kind == TokenKind::Comment));
  }

  #[test]
  fn command_call_keeps_the_trivia_it_crossed_to_find_an_argument() {
    let arena = Bump::new();
    let source = r"\vhref{u} {t}";
    let cst = parse_cst_ok(source, &arena);

    assert_eq!(cst.children.len(), 1);
    let CstElement::Node(command) = &cst.children[0] else {
      panic!("先頭はコマンド呼び出しノードである: {:?}", cst.children[0])
    };
    assert_eq!(&source[command.span.start as usize..command.span.end as usize], source);
  }

  #[test]
  fn command_call_without_arguments_keeps_the_following_trivia() {
    let arena = Bump::new();
    let source = r"\cmd x";
    let cst = parse_cst_ok(source, &arena);

    assert_eq!(cst.children.len(), 2);
    let CstElement::Node(command) = &cst.children[0] else {
      panic!("先頭はコマンド呼び出しノードである: {:?}", cst.children[0])
    };
    assert_eq!(&source[command.span.start as usize..command.span.end as usize], r"\cmd ");
    assert!(matches!(&cst.children[1], CstElement::Token(t) if t.kind == TokenKind::Text));
  }

  #[test]
  fn command_call_in_math_returns_the_following_trivia() {
    let arena = Bump::new();
    let cst = parse_cst_ok(r"$\alpha{x} y$", &arena);

    let CstElement::Node(math) = &cst.children[0] else {
      panic!("先頭はインライン数式ノードである: {:?}", cst.children[0])
    };
    assert_eq!(math.kind, SyntaxKind::InlineMath);
    let trivia_after_command = math.children.iter().skip_while(|child| return !matches!(child, CstElement::Node(_)));
    assert!(
      trivia_after_command
        .skip(1)
        .any(|child| matches!(child, CstElement::Token(t) if t.kind == TokenKind::Whitespace)),
      "コマンド呼び出しの後の空白が数式ノードの子として残る: {:?}",
      math.children
    );
  }

  #[test]
  fn command_rejects_second_opt_arg() {
    // P3: 任意引数はコマンド名の直後に 1 組だけ
    let arena = Bump::new();
    let result = parse_cst(r"\cmd[a=1][b=2]{x}", &arena);
    assert!(matches!(result, Err(SyntaxError::MultipleOptArgs { .. })));
  }

  #[test]
  fn command_rejects_second_opt_arg_across_trivia() {
    let arena = Bump::new();
    let result = parse_cst(r"\cmd[a=1] [b=2]{x}", &arena);
    assert!(matches!(result, Err(SyntaxError::MultipleOptArgs { .. })));
  }

  #[test]
  fn text_environment_rejects_second_opt_arg() {
    let arena = Bump::new();
    let result = parse_cst("\\begin{theorem}[title=A][label=b]\nx\n\\end{theorem}", &arena);
    assert!(matches!(result, Err(SyntaxError::MultipleOptArgs { .. })));
  }

  #[test]
  fn math_environment_rejects_second_opt_arg() {
    let arena = Bump::new();
    let result = parse_cst("\\begin{equation}[numbered=false][label=e]\nx\n\\end{equation}", &arena);
    assert!(matches!(result, Err(SyntaxError::MultipleOptArgs { .. })));
  }

  #[test]
  fn second_opt_arg_span_covers_whole_group() {
    let arena = Bump::new();
    let source = r"\cmd[a=1][b=2]{x}";
    let Err(SyntaxError::MultipleOptArgs { span }) = parse_cst(source, &arena) else {
      panic!("MultipleOptArgs が期待されます");
    };
    assert_eq!(span.offset(), source.find("[b=2]").unwrap());
    assert_eq!(span.len(), "[b=2]".len());
  }

  #[test]
  fn stray_rbrace_in_inline_math_is_error() {
    let arena = Bump::new();
    let result = parse_cst("$x}$", &arena);
    assert!(matches!(
      result,
      Err(SyntaxError::UnexpectedToken {
        kind: TokenKind::RBrace,
        ..
      })
    ));
  }

  #[test]
  fn dollar_in_math_environment_is_error() {
    let arena = Bump::new();
    let result = parse_cst(r"\begin{equation}$x$\end{equation}", &arena);
    assert!(matches!(result, Err(SyntaxError::DollarInMathMode { .. })));
  }

  #[test]
  fn math_script_without_content_before_dollar_is_error() {
    let arena = Bump::new();
    let result = parse_cst("$x^$", &arena);
    assert!(matches!(result, Err(SyntaxError::ScriptRequiresGroup { .. })));
  }

  #[test]
  fn math_script_with_bare_token_content_is_error() {
    let arena = Bump::new();
    let result = parse_cst("$x^2$", &arena);
    assert!(matches!(result, Err(SyntaxError::ScriptRequiresGroup { .. })), "裸の 1 トークンは内容にできない");
  }

  #[test]
  fn math_script_with_bare_command_content_is_error() {
    let arena = Bump::new();
    let result = parse_cst(r"$x^\alpha$", &arena);
    assert!(matches!(result, Err(SyntaxError::ScriptRequiresGroup { .. })), "裸のコマンドも内容にできない");
  }

  #[test]
  fn math_script_skips_whitespace_before_content() {
    let arena = Bump::new();
    let cst = parse_cst_ok("$x^ {2}$", &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let sups: Vec<_> = math.children_of_kind(SyntaxKind::MathSuperscript).collect();
    assert_eq!(sups.len(), 1);
    let has_group =
      sups[0].children.iter().any(|c| matches!(c, CstElement::Node(n) if n.kind == SyntaxKind::MathGroup));
    assert!(has_group, "スクリプト内容は MathGroup ノードであるべき");
  }

  #[test]
  fn math_script_invalid_backslash_content_is_error() {
    let arena = Bump::new();
    let result = parse_cst("$x^\\ $", &arena);
    assert!(matches!(result, Err(SyntaxError::InvalidBackslash { .. })));
  }

  #[test]
  fn dollar_dollar_returns_error() {
    let arena = Bump::new();
    let result = parse_cst("$$", &arena);
    assert!(matches!(result, Err(SyntaxError::DollarDollarNotSupported { .. })));
  }

  #[test]
  fn dollar_dollar_in_paragraph_returns_error() {
    let arena = Bump::new();
    let result = parse_cst("hello $$ world", &arena);
    assert!(matches!(result, Err(SyntaxError::DollarDollarNotSupported { .. })));
  }

  #[test]
  fn underscore_outside_math_is_raw_token() {
    let arena = Bump::new();
    let cst = parse_cst_ok("hello_world", &arena);
    let kinds: Vec<_> = cst
      .children
      .iter()
      .filter_map(|e| {
        if let CstElement::Token(t) = e {
          return Some(t.kind);
        }
        return None;
      })
      .collect();
    assert_eq!(kinds, vec![TokenKind::Text, TokenKind::Underscore, TokenKind::Text]);
  }

  #[test]
  fn caret_outside_math_is_raw_token() {
    let arena = Bump::new();
    let cst = parse_cst_ok("a^b", &arena);
    let kinds: Vec<_> = cst
      .children
      .iter()
      .filter_map(|e| {
        if let CstElement::Token(t) = e {
          return Some(t.kind);
        }
        return None;
      })
      .collect();
    assert_eq!(kinds, vec![TokenKind::Text, TokenKind::Caret, TokenKind::Text]);
  }

  #[test]
  fn superscript_in_math_creates_node() {
    let arena = Bump::new();
    let cst = parse_cst_ok("$x^{2}$", &arena);
    if let CstElement::Node(math) = &cst.children[0] {
      let sup: Vec<_> = math.children_of_kind(SyntaxKind::MathSuperscript).collect();
      assert_eq!(sup.len(), 1);
    } else {
      panic!("InlineMath ノードが期待されます");
    }
  }

  #[test]
  fn subscript_with_multiple_characters_in_math() {
    let arena = Bump::new();
    let cst = parse_cst_ok("$x_{ij}$", &arena);
    if let CstElement::Node(math) = &cst.children[0] {
      let subs: Vec<_> = math.children_of_kind(SyntaxKind::MathSubscript).collect();
      assert_eq!(subs.len(), 1);
      let groups: Vec<_> = subs[0].children_of_kind(SyntaxKind::MathGroup).collect();
      assert_eq!(groups.len(), 1);
    } else {
      panic!("InlineMath ノードが期待されます");
    }
  }

  #[test]
  fn subscript_and_superscript_combined() {
    let arena = Bump::new();
    let cst = parse_cst_ok("$a_{i}^{2}$", &arena);
    if let CstElement::Node(math) = &cst.children[0] {
      let subs: Vec<_> = math.children_of_kind(SyntaxKind::MathSubscript).collect();
      let sups: Vec<_> = math.children_of_kind(SyntaxKind::MathSuperscript).collect();
      assert_eq!(subs.len(), 1);
      assert_eq!(sups.len(), 1);
    } else {
      panic!("InlineMath ノードが期待されます");
    }
  }

  #[test]
  fn equation_env_body_is_parsed_in_math_mode() {
    let arena = Bump::new();
    let cst = parse_cst_ok(r"\begin{equation}x^{ij}\end{equation}", &arena);
    let CstElement::Node(env) = &cst.children[0] else {
      panic!("Environment ノードが期待されます");
    };
    assert_eq!(env.kind, SyntaxKind::Environment);
    let body = env.first_child_of_kind(SyntaxKind::EnvironmentBody).unwrap();
    let sups: Vec<_> = body.children_of_kind(SyntaxKind::MathSuperscript).collect();
    assert_eq!(sups.len(), 1, "MathSuperscript が body 直下に出現するはず");
    let groups: Vec<_> = sups[0].children_of_kind(SyntaxKind::MathGroup).collect();
    assert_eq!(groups.len(), 1, "MathSuperscript の引数は MathGroup として構造化されるはず");
  }

  #[test]
  fn non_math_env_body_keeps_caret_as_raw_token() {
    let arena = Bump::new();
    let cst = parse_cst_ok(r"\begin{itemize}a^b\end{itemize}", &arena);
    let CstElement::Node(env) = &cst.children[0] else {
      panic!("Environment ノードが期待されます");
    };
    let body = env.first_child_of_kind(SyntaxKind::EnvironmentBody).unwrap();
    let sups: Vec<_> = body.children_of_kind(SyntaxKind::MathSuperscript).collect();
    assert_eq!(sups.len(), 0, "Text モードでは MathSuperscript 化されない");
    let has_caret = body.children.iter().any(|c| matches!(c, CstElement::Token(t) if t.kind == TokenKind::Caret));
    assert!(has_caret, "raw Caret トークンとして残っているはず");
  }

  #[test]
  fn math_env_body_may_start_with_math_group() {
    for source in [
      r"\begin{equation}{a}+b\end{equation}",
      "\\begin{equation}\n{a}+b\\end{equation}",
      r"\begin{equation}[label=x]{a}+b\end{equation}",
    ] {
      let arena = Bump::new();
      let cst = parse_cst_ok(source, &arena);
      let CstElement::Node(env) = &cst.children[0] else {
        panic!("Environment ノードが期待されます: {source}");
      };
      let begin = env.first_child_of_kind(SyntaxKind::EnvironmentBegin).unwrap();
      assert_eq!(begin.children_of_kind(SyntaxKind::MandatoryArg).count(), 1, "環境名の引数だけのはず: {source}");
      let body = env.first_child_of_kind(SyntaxKind::EnvironmentBody).unwrap();
      let first = body.child_nodes().next().unwrap();
      assert_eq!(first.kind, SyntaxKind::MathGroup, "本体の先頭は MathGroup のはず: {source}");
    }
  }

  #[test]
  fn text_env_reads_following_braces_as_arguments() {
    let arena = Bump::new();
    let cst = parse_cst_ok("\\begin{itemize}{x}\n{y}\\end{itemize}", &arena);
    let CstElement::Node(env) = &cst.children[0] else {
      panic!("Environment ノードが期待されます");
    };
    let begin = env.first_child_of_kind(SyntaxKind::EnvironmentBegin).unwrap();
    assert_eq!(begin.children_of_kind(SyntaxKind::MandatoryArg).count(), 3);
  }

  // --- 入れ子の深さ -----------------------------------------------------

  /// 最内の `leaf` が `levels` 段目になるよう、`open` / `close` で `levels - 1` 重に囲む
  fn nested(open: &str, close: &str, leaf: &str, levels: usize) -> String {
    return format!("{}{leaf}{}", open.repeat(levels - 1), close.repeat(levels - 1));
  }

  /// 入れ子の構文ごとに、最内の字が `levels` 段目になるソースと、`levels` 段目で最初に読む要素の span
  /// （バイトの開始と長さ）を返す
  fn nesting_cases(levels: usize) -> Vec<(String, (usize, usize))> {
    let last = |source: String, needle: &str, skip: usize, len: usize| {
      let start = source.rfind(needle).unwrap() + skip;
      return (source, (start, len));
    };
    return vec![
      last(nested("\\b{", "}", "x", levels), "x", 0, 1),
      last(nested("\\b{", "}", "あ", levels), "あ", 0, "あ".len()),
      // 任意引数の中身も要素なので、最内の任意引数の `k` が最内の字と同じ段で先に来る
      last(nested("\\b[k=", "]", "x", levels), "k", 0, 1),
      // 環境名の引数も要素なので、最内の環境の名前 `e` が最内の字と同じ段で先に来る
      last(nested("\\begin{e}", "\\end{e}", "x", levels), "\\begin{e}", "\\begin{".len(), 1),
      last(format!("${}$", nested("{", "}", "x", levels - 1)), "x", 0, 1),
      last(format!("${}$", nested("x^{", "}", "x", levels - 1)), "x", 0, 1),
    ];
  }

  #[test]
  fn nesting_up_to_max_depth_is_accepted() {
    for (source, _) in nesting_cases(MAX_NESTING_DEPTH) {
      let arena = Bump::new();
      assert!(parse_cst(&source, &arena).is_ok(), "{source}");
    }
  }

  #[test]
  fn nesting_past_max_depth_is_rejected_at_the_first_element_past_the_limit() {
    for (source, expected) in nesting_cases(MAX_NESTING_DEPTH + 1) {
      let arena = Bump::new();
      let Err(SyntaxError::NestingTooDeep { limit, span }) = parse_cst(&source, &arena) else {
        panic!("NestingTooDeep が期待されます: {source}");
      };
      assert_eq!(limit, MAX_NESTING_DEPTH);
      assert_eq!(span, SourceSpan::from(expected), "{source}");
    }
  }

  #[test]
  fn thousands_of_levels_end_in_nesting_too_deep() {
    let math = format!("${}x{}$", "{".repeat(2000), "}".repeat(2000));
    let text = format!("{}x{}", "\\bold{".repeat(2000), "}".repeat(2000));
    for source in [math, text] {
      let arena = Bump::new();
      assert!(matches!(parse_cst(&source, &arena), Err(SyntaxError::NestingTooDeep { .. })));
    }
  }

  #[test]
  fn sibling_elements_do_not_accumulate_depth() {
    let source = "\\b{x}$x^{y}$".repeat(10 * MAX_NESTING_DEPTH);
    let arena = Bump::new();

    assert!(parse_cst(&source, &arena).is_ok());
  }

  #[test]
  fn verbatim_content_is_not_counted() {
    let braces = format!("{}{}", "{".repeat(2000), "}".repeat(2000));
    for source in [
      format!("\\vurl{{{braces}}}"),
      format!("\\begin{{code}}{braces}\\end{{code}}"),
    ] {
      let arena = Bump::new();
      assert!(parse_cst(&source, &arena).is_ok(), "{source}");
    }
  }

  // --- verbatim 字句モード -------------------------------------------

  /// verbatim 環境の本体テキストを取り出す（本体はちょうど 1 個の `VerbatimText`）
  fn verbatim_body<'a>(source: &'a str, arena: &'a Bump) -> &'a str {
    let cst = parse_cst_ok(source, arena);
    let CstElement::Node(env) = &cst.children[0] else {
      panic!("Environment ノードが期待されます");
    };
    let body = env.first_child_of_kind(SyntaxKind::EnvironmentBody).unwrap();
    assert_eq!(body.children.len(), 1, "verbatim 本体の子はちょうど 1 個");
    let CstElement::Token(token) = &body.children[0] else {
      panic!("VerbatimText トークンが期待されます");
    };
    assert_eq!(token.kind, TokenKind::VerbatimText);
    return token.text(source);
  }

  /// verbatim コマンド引数の本体テキストを取り出す（`{` / 本体 / `}` の 3 子）
  fn verbatim_arg<'a>(source: &'a str, arena: &'a Bump) -> &'a str {
    let cst = parse_cst_ok(source, arena);
    let CstElement::Node(cmd) = &cst.children[0] else {
      panic!("CommandCall ノードが期待されます");
    };
    let arg = cmd.first_child_of_kind(SyntaxKind::MandatoryArg).unwrap();
    assert_eq!(arg.children.len(), 3, "verbatim 引数の子は `{{` / 本体 / `}}` の 3 個");
    let CstElement::Token(token) = &arg.children[1] else {
      panic!("VerbatimText トークンが期待されます");
    };
    assert_eq!(token.kind, TokenKind::VerbatimText);
    return token.text(source);
  }

  #[test]
  fn verbatim_body_keeps_comment_math_escape_and_braces_inert() {
    let arena = Bump::new();
    let source = "\\begin{code}\n// not a comment\nlet x = $y\\{z&_^\n\\end{code}";

    let body = verbatim_body(source, &arena);

    assert_eq!(body, "\n// not a comment\nlet x = $y\\{z&_^\n");
  }

  #[test]
  fn verbatim_body_does_not_count_nested_begin() {
    let arena = Bump::new();
    let source = "\\begin{code}\\begin{code}inner\\end{code}";

    let body = verbatim_body(source, &arena);

    assert_eq!(body, "\\begin{code}inner");
  }

  #[test]
  fn verbatim_body_requires_exact_end_marker_bytes() {
    let arena = Bump::new();
    let source = "\\begin{code}a\\end {code}b\\end{codex}c\\end{code}";

    let body = verbatim_body(source, &arena);

    assert_eq!(body, "a\\end {code}b\\end{codex}c");
  }

  #[test]
  fn verbatim_body_can_be_empty() {
    let arena = Bump::new();

    let body = verbatim_body("\\begin{code}\\end{code}", &arena);

    assert_eq!(body, "");
  }

  #[test]
  fn verbatim_environment_reads_one_adjacent_opt_arg() {
    let arena = Bump::new();
    let source = "\\begin{code}[lang=rust]\nfoo\n\\end{code}";

    let cst = parse_cst_ok(source, &arena);
    let CstElement::Node(env) = &cst.children[0] else {
      panic!("Environment ノードが期待されます");
    };
    let begin = env.first_child_of_kind(SyntaxKind::EnvironmentBegin).unwrap();

    // 任意引数は読まれ、本体は `]` の直後（先頭の改行込み）から始まる
    assert_eq!(begin.children_of_kind(SyntaxKind::OptArg).count(), 1);
    assert_eq!(verbatim_body(source, &arena), "\nfoo\n");
  }

  #[test]
  fn verbatim_environment_opt_arg_must_be_adjacent() {
    // 通常環境と違い、トリビアを跨いだ `[...]` は任意引数にならず本体のバイトになる
    let arena = Bump::new();
    let source = "\\begin{code} [x]\\end{code}";

    let cst = parse_cst_ok(source, &arena);
    let CstElement::Node(env) = &cst.children[0] else {
      panic!("Environment ノードが期待されます");
    };
    let begin = env.first_child_of_kind(SyntaxKind::EnvironmentBegin).unwrap();

    assert_eq!(begin.children_of_kind(SyntaxKind::OptArg).count(), 0);
    assert_eq!(verbatim_body(source, &arena), " [x]");
  }

  #[test]
  fn unterminated_verbatim_environment_is_error_at_begin() {
    let arena = Bump::new();
    let source = "\\begin{code}\nfoo\n";

    let result = parse_cst(source, &arena);

    let Err(SyntaxError::UnclosedEnvironment { name, span }) = result else {
      panic!("UnclosedEnvironment が期待されます");
    };
    assert_eq!(name, "code");
    assert_eq!(span.offset(), 0);
    assert_eq!(span.len(), "\\begin".len());
  }

  #[test]
  fn verbatim_environment_nested_in_a_tokenized_environment() {
    let arena = Bump::new();
    let source = "\\begin{quote}\\begin{code}a$b//c\\end{code}\\end{quote}";

    let cst = parse_cst_ok(source, &arena);
    let CstElement::Node(outer) = &cst.children[0] else {
      panic!("Environment ノードが期待されます");
    };
    let outer_body = outer.first_child_of_kind(SyntaxKind::EnvironmentBody).unwrap();
    let inner = outer_body.first_child_of_kind(SyntaxKind::Environment).unwrap();
    let inner_body = inner.first_child_of_kind(SyntaxKind::EnvironmentBody).unwrap();

    assert_eq!(inner_body.children.len(), 1);
    let CstElement::Token(token) = &inner_body.children[0] else {
      panic!("VerbatimText トークンが期待されます");
    };
    assert_eq!(token.kind, TokenKind::VerbatimText);
    assert_eq!(token.text(source), "a$b//c");
  }

  #[test]
  fn verbatim_arg_keeps_slashes_and_escapes_inert() {
    let arena = Bump::new();
    let source = "\\vurl{https://example.com/a_b^c$d}";

    let body = verbatim_arg(source, &arena);

    assert_eq!(body, "https://example.com/a_b^c$d");
  }

  #[test]
  fn verbatim_arg_includes_balanced_braces_and_ends_at_unmatched_rbrace() {
    let arena = Bump::new();
    let source = "\\vurl{a{b{c}d}e}f";

    let body = verbatim_arg(source, &arena);

    assert_eq!(body, "a{b{c}d}e");
  }

  #[test]
  fn verbatim_arg_treats_backslash_as_dead_bytes() {
    let arena = Bump::new();
    let unterminated_arena = Bump::new();

    let unterminated = parse_cst(r"\vurl{a\{b}", &unterminated_arena);
    let terminated = verbatim_arg(r"\vurl{a\}b", &arena);

    assert!(matches!(
      unterminated,
      Err(SyntaxError::UnclosedDelimiter {
        open_kind: TokenKind::LBrace,
        ..
      })
    ));
    // `\` の直後の `}` が引数を閉じるので、本体は `a\` で終わり `b` は引数の外の本文になる
    assert_eq!(terminated, "a\\");
  }

  #[test]
  fn unterminated_verbatim_arg_is_error_at_open_brace() {
    let arena = Bump::new();
    let source = r"\vurl{https://example.com";

    let result = parse_cst(source, &arena);

    let Err(SyntaxError::UnclosedDelimiter { open_kind, span }) = result else {
      panic!("UnclosedDelimiter が期待されます");
    };
    assert_eq!(open_kind, TokenKind::LBrace);
    assert_eq!(span.offset(), r"\vurl".len());
    assert_eq!(span.len(), 1);
  }

  #[test]
  fn verbatim_arg_mode_applies_inside_inline_math() {
    let arena = Bump::new();
    let source = "$\\vurl{a//b}$";

    let cst = parse_cst_ok(source, &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let cmd = math.first_child_of_kind(SyntaxKind::CommandCall).unwrap();
    let arg = cmd.first_child_of_kind(SyntaxKind::MandatoryArg).unwrap();

    assert_eq!(arg.children.len(), 3);
    let CstElement::Token(token) = &arg.children[1] else {
      panic!("VerbatimText トークンが期待されます");
    };
    assert_eq!(token.kind, TokenKind::VerbatimText);
    assert_eq!(token.text(source), "a//b");
  }

  #[test]
  fn non_verbatim_command_arg_still_inherits_outer_mode() {
    let arena = Bump::new();

    let cst = parse_cst_ok("$\\frac{x^{2}}{y}$", &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let cmd = math.first_child_of_kind(SyntaxKind::CommandCall).unwrap();
    let arg = cmd.first_child_of_kind(SyntaxKind::MandatoryArg).unwrap();

    // `^` は Math モードで構造化される（生読みではない）
    assert!(arg.first_child_of_kind(SyntaxKind::MathSuperscript).is_some());
  }

  #[test]
  fn arg_mode_is_resolved_per_argument_position() {
    let arena = Bump::new();
    let source = "\\vhref{https://example.com}{\\bold{強調}}";

    let cst = parse_cst_ok(source, &arena);
    let CstElement::Node(cmd) = &cst.children[0] else {
      panic!("CommandCall ノードが期待されます");
    };
    let args: Vec<_> = cmd.children_of_kind(SyntaxKind::MandatoryArg).collect();

    // 第 1 引数は生読みした 1 個の塊、第 2 引数は通常のトークン化を通る
    assert_eq!(args.len(), 2);
    let CstElement::Token(url_token) = &args[0].children[1] else {
      panic!("VerbatimText トークンが期待されます");
    };
    assert_eq!(url_token.kind, TokenKind::VerbatimText);
    assert_eq!(url_token.text(source), "https://example.com");
    assert!(args[1].first_child_of_kind(SyntaxKind::CommandCall).is_some(), "{:?}", args[1]);
  }

  /// インライン数式 `$...$` 1 個だけのソースを読み、その直下の子ノードの種類とコマンド呼び出しの必須引数の個数を返す
  fn inline_math_shape(source: &str) -> Vec<(SyntaxKind, usize)> {
    let arena = Bump::new();
    let cst = parse_cst_ok(source, &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます: {source}");
    };
    return math
      .child_nodes()
      .map(|node| return (node.kind, node.children_of_kind(SyntaxKind::MandatoryArg).count()))
      .collect();
  }

  #[test]
  fn math_command_stops_reading_args_at_its_arg_count() {
    // 数式内では、コマンドが取る個数を超えた位置の `{...}` は後ろに続く数式グループ
    let cases = [
      (r"$\valpha{b}$", vec![(SyntaxKind::CommandCall, 0), (SyntaxKind::MathGroup, 0)]),
      (r"$\valpha {b}$", vec![(SyntaxKind::CommandCall, 0), (SyntaxKind::MathGroup, 0)]),
      (r"$\vfrac{a}{b}{c}$", vec![(SyntaxKind::CommandCall, 2), (SyntaxKind::MathGroup, 0)]),
      (r"$\vfrac{a}{b} {c}$", vec![(SyntaxKind::CommandCall, 2), (SyntaxKind::MathGroup, 0)]),
    ];
    for (source, expected) in cases {
      assert_eq!(inline_math_shape(source), expected, "{source}");
    }
  }

  #[test]
  fn math_command_reads_args_across_trivia_up_to_its_arg_count() {
    // 個数に達するまではトリビアを跨いで引数を探す。不足は評価器が診断する
    assert_eq!(inline_math_shape(r"$\vfrac{a} {b}$"), vec![(SyntaxKind::CommandCall, 2)]);
    assert_eq!(inline_math_shape(r"$\vfrac{a}$"), vec![(SyntaxKind::CommandCall, 1)]);
  }

  #[test]
  fn trivia_after_last_math_arg_is_returned_outside_the_command() {
    let arena = Bump::new();
    let source = r"$\vfrac{a}{b} {c}$";
    let cst = parse_cst_ok(source, &arena);
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let cmd = math.first_child_of_kind(SyntaxKind::CommandCall).unwrap();
    assert_eq!(cmd.span.end as usize, r"$\vfrac{a}{b}".len(), "コマンドは最後の引数で閉じる");
    let has_outer_space = math
      .children
      .iter()
      .any(|c| return matches!(c, CstElement::Token(t) if t.kind == TokenKind::Whitespace));
    assert!(has_outer_space, "`}}` と `{{c}}` の間の空白は数式本体の子のはず");
  }

  #[test]
  fn command_outside_math_vocabulary_reads_args_greedily_in_math() {
    // 数式の語彙に無いコマンドは個数が定まらないので打ち切らない（評価器が未知のコマンドとして拒否する）
    assert_eq!(inline_math_shape(r"$\unknowncmd{a}{b}$"), vec![(SyntaxKind::CommandCall, 2)]);
  }

  #[test]
  fn math_arg_count_does_not_apply_in_text() {
    // テキスト内では裸の `{` を書けない（P4）ので、後ろの `{...}` はすべて引数として読み、余分は評価器が診断する
    let arena = Bump::new();
    let cst = parse_cst_ok(r"\vfrac{a}{b}{c}", &arena);
    let cmd = cst.first_child_of_kind(SyntaxKind::CommandCall).unwrap();
    assert_eq!(cmd.children_of_kind(SyntaxKind::MandatoryArg).count(), 3);
  }

  /// 不要なエスケープの診断から、エスケープした字（`\` を除く）とソース位置を取り出す
  fn needless_escape(source: &str) -> (String, usize, usize) {
    let arena = Bump::new();
    match parse_cst(source, &arena) {
      Err(SyntaxError::NeedlessEscape { escaped, span }) => return (escaped, span.offset(), span.len()),
      other => panic!("不要なエスケープの診断が期待されます: {other:?}"),
    }
  }

  #[test]
  fn needless_escape_in_text_is_error() {
    let result = needless_escape(r"50\% です");

    assert_eq!(result, ("%".to_string(), 2, 2));
  }

  #[test]
  fn latex_space_symbols_in_math_are_errors() {
    for (source, ch) in [
      (r"$f\,x$", ","),
      (r"$f\:x$", ":"),
      (r"$f\;x$", ";"),
      (r"$f\!x$", "!"),
    ] {
      let result = needless_escape(source);

      assert_eq!(result, (ch.to_string(), 2, 2), "{source}");
    }
  }

  #[test]
  fn syntax_chars_are_escapable_in_text_and_math() {
    let arena = Bump::new();

    for source in [
      r"a \{ \} \[ \] \$ \_ \^ \& \/ b",
      r"$a \{ \} \[ \] \$ \_ \^ \& \/ b$",
    ] {
      assert!(parse_cst(source, &arena).is_ok(), "{source}");
    }
  }

  #[test]
  fn non_ascii_escape_is_error() {
    let result = needless_escape("\\★");

    assert_eq!(result, ("★".to_string(), 0, 4));
  }

  #[test]
  fn escape_with_combining_mark_is_judged_by_its_base() {
    let arena = Bump::new();

    let accepted = parse_cst("\\&\u{0302}", &arena);
    let rejected = needless_escape("\\%\u{0302}");

    assert!(accepted.is_ok(), "{accepted:?}");
    assert_eq!(rejected, ("%\u{0302}".to_string(), 0, 4));
  }

  #[test]
  fn escaped_comma_and_equals_directly_in_opt_arg_are_ok() {
    let arena = Bump::new();

    let result = parse_cst(r"\cmd[a\=b=c\,d, e=f]{y}", &arena);

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn escaped_comma_nested_in_opt_arg_is_error() {
    let result = needless_escape(r"\cmd[title=\bold{a\,b}]{y}");

    assert_eq!(result, (",".to_string(), 18, 2));
  }

  #[test]
  fn escaped_comma_in_opt_arg_of_math_command_is_ok() {
    let arena = Bump::new();

    let result = parse_cst(r"$\vfrac[a\,b]{x}{y}$", &arena);

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn escaped_comma_in_plain_mandatory_arg_is_error() {
    let result = needless_escape(r"\cmd{a\,b}");

    assert_eq!(result, (",".to_string(), 6, 2));
  }

  #[test]
  fn escaped_comma_directly_in_comma_list_arg_is_ok() {
    let arena = Bump::new();

    let result = parse_cst(r"\vcite{a\,b, c}", &arena);

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn escaped_equals_in_comma_list_arg_is_error() {
    // `,` 区切りの引数で区切りになるのは `,` だけなので、`=` のエスケープは第 2 の書き方
    let result = needless_escape(r"\vcite{a\=b}");

    assert_eq!(result, ("=".to_string(), 8, 2));
  }

  #[test]
  fn escapes_inside_verbatim_are_not_judged() {
    let arena = Bump::new();

    for source in [r"\vurl{a\%b}", "\\begin{code}\\%\\,\\end{code}"] {
      assert!(parse_cst(source, &arena).is_ok(), "{source}");
    }
  }

  /// 最初のインライン数式の最初のコマンド呼び出しの必須引数を返す
  fn first_math_command_args<'a>(cst: &'a CstNode<'a>) -> Vec<&'a CstNode<'a>> {
    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    let cmd = math.first_child_of_kind(SyntaxKind::CommandCall).expect("CommandCall ノードが期待されます");
    return cmd.children_of_kind(SyntaxKind::MandatoryArg).collect();
  }

  #[test]
  fn text_arg_inside_math_is_read_in_text_mode() {
    let arena = Bump::new();

    let cst = parse_cst("$\\vtext{a_b^c}$", &arena).unwrap();

    let args = first_math_command_args(cst);
    assert_eq!(args.len(), 1);
    assert!(args[0].first_child_of_kind(SyntaxKind::MathSubscript).is_none(), "`_` は下付きにならない");
    assert!(args[0].first_child_of_kind(SyntaxKind::MathSuperscript).is_none(), "`^` は上付きにならない");
    assert!(
      args[0]
        .children
        .iter()
        .any(|child| return matches!(child, CstElement::Token(t) if t.kind == TokenKind::Underscore)),
      "`_` はテキストモードのリーフとして残る"
    );
  }

  #[test]
  fn bare_group_in_text_arg_inside_math_is_error() {
    let arena = Bump::new();

    let result = parse_cst("$\\vtext{a{b}}$", &arena);

    assert!(matches!(result, Err(SyntaxError::BareGroup { .. })), "{result:?}");
  }

  #[test]
  fn dollar_in_text_arg_opens_nested_inline_math() {
    let arena = Bump::new();

    let cst = parse_cst("$\\vtext{a $b$ c}$", &arena).unwrap();

    let args = first_math_command_args(cst);
    assert!(
      args[0].first_child_of_kind(SyntaxKind::InlineMath).is_some(),
      "入れ子の数式として読む（拒否は評価器）"
    );
  }

  #[test]
  fn group_after_text_arg_inside_math_is_math_group() {
    let arena = Bump::new();

    let cst = parse_cst("$\\vtext{a}{b}$", &arena).unwrap();

    let CstElement::Node(math) = &cst.children[0] else {
      panic!("InlineMath ノードが期待されます");
    };
    assert_eq!(first_math_command_args(cst).len(), 1, "宣言した 1 個で読みを打ち切る");
    assert!(math.first_child_of_kind(SyntaxKind::MathGroup).is_some(), "`{{b}}` は数式グループ");
  }

  #[test]
  fn math_arg_inside_text_is_read_in_math_mode() {
    let arena = Bump::new();

    let cst = parse_cst("\\vnum{a^{2}{b}}", &arena).unwrap();

    let CstElement::Node(cmd) = &cst.children[0] else {
      panic!("CommandCall ノードが期待されます");
    };
    let args: Vec<&CstNode<'_>> = cmd.children_of_kind(SyntaxKind::MandatoryArg).collect();
    assert_eq!(args.len(), 1);
    assert!(args[0].first_child_of_kind(SyntaxKind::MathSuperscript).is_some(), "`^` は上付き");
    assert!(args[0].first_child_of_kind(SyntaxKind::MathGroup).is_some(), "裸の `{{b}}` は数式グループ");
  }

  /// 字句解析のトークン列と、構文解析が成功したときの CST の葉がどちらも入力を敷き詰めることを検査し、構文解析の成否を返す
  fn parse_and_check_preservation(source: &str) -> Result<(), SyntaxError> {
    preservation::assert_lexer_preserves(source);

    let arena = Bump::new();
    let root = parse_cst(source, &arena)?;
    preservation::assert_cst_preserves(root, source);
    return Ok(());
  }

  #[test]
  fn edge_inputs_are_preserved_by_lexer_and_parser() {
    let inputs = [
      "",
      "abc",
      "あ𝑥",
      "e\u{301}",
      "\u{301}",
      "}\u{301}",
      "\\",
      "\\\u{301}",
      " \n",
      "// c",
      "\r\n\r\n",
      "\\begin{code}a\\end{code}",
      "\\bold{a} b",
      "\\vurl{}",
    ];

    for source in inputs {
      let _ = parse_and_check_preservation(source);
    }

    assert!(parse_and_check_preservation("").is_ok());
  }

  /// 構文文字・エスケープ・コメント・改行・結合文字・数式と verbatim の境界を重点的に出すための断片
  const SOUP_FRAGMENTS: &[&str] = &[
    "\\",
    "{",
    "}",
    "[",
    "]",
    "$",
    "_",
    "^",
    "&",
    ",",
    "=",
    "/",
    "//",
    "\n",
    "\n\n",
    "\r\n",
    " ",
    "\t",
    "\\\\",
    "\u{301}",
    "\u{200d}",
    "\u{93f}",
    "e\u{301}",
    "あ",
    "𝑥",
    "\\{",
    "\\}",
    "\\$",
    "\\,",
    "\\=",
    "\\あ",
    "\\begin{code}",
    "\\end{code}",
    "\\begin{equation}",
    "\\end{equation}",
    "\\begin{x}",
    "\\end{x}",
    "\\vurl{",
    "\\vhref{",
    "\\vcite{",
    "\\vtext{",
    "\\vnum{",
    "\\vfrac",
    "\\valpha",
  ];

  /// 任意の入力: 任意の字の列（64 字まで）か、字と [`SOUP_FRAGMENTS`] の断片を混ぜた列（32 個まで）
  fn any_source() -> impl Strategy<Value = String> {
    let fragment = prop_oneof![
      any::<char>().prop_map(String::from),
      prop::sample::select(SOUP_FRAGMENTS).prop_map(String::from),
    ];
    return prop_oneof![
      1 => prop::collection::vec(any::<char>(), 0..64).prop_map(|chars| return chars.into_iter().collect::<String>()),
      3 => prop::collection::vec(fragment, 0..32).prop_map(|parts| return parts.concat()),
    ];
  }

  /// 語: 基底字で始まり、`/`・構文文字・空白を含まない（構文文字の直後に置いても結合文字が構文文字に付かない）
  const WORD: &str = "[a-zA-Z0-9.;:!?()'あ-んé𝑥][a-zA-Z0-9あ-ん\u{301}\u{200d}]{0,5}";

  /// どの位置でもエスケープできる字のエスケープ（字に付く結合文字は可）
  fn escape() -> BoxedStrategy<String> {
    return (prop::sample::select(ESCAPABLE_CHARS.to_vec()), any::<bool>())
      .prop_map(|(ch, mark)| return format!("\\{ch}{}", if mark { "\u{301}" } else { "" }))
      .boxed();
  }

  /// テキスト・数式の両モードで単独で妥当な葉（コメントは必ず改行で閉じ、引数なしコマンドは空白 1 つで閉じる）
  fn common_leaf() -> BoxedStrategy<String> {
    return prop_oneof![
      3 => WORD,
      1 => escape(),
      1 => prop::sample::select(vec![" ", "\t", "\n", "\r\n", "\n\n", "  \n \n"]).prop_map(String::from),
      1 => r"//[^\n]{0,8}\n",
      1 => prop::sample::select(vec!["\\\\", "&", ",", "=", "=\u{301}", "\\valpha ", "\\foo "]).prop_map(String::from),
    ]
    .boxed();
  }

  /// テキストモードで妥当な要素列（0〜5 個）
  fn text_content(depth: u32) -> BoxedStrategy<String> {
    return prop::collection::vec(text_element(depth), 0..6).prop_map(|parts| return parts.concat()).boxed();
  }

  /// テキストモードで妥当な要素 1 個（`depth == 0` は葉だけ）
  fn text_element(depth: u32) -> BoxedStrategy<String> {
    let leaf = prop_oneof![
      4 => common_leaf(),
      1 => prop::sample::select(vec!["_", "^"]).prop_map(String::from),
    ]
    .boxed();
    let Some(inner) = depth.checked_sub(1) else {
      return leaf;
    };
    let cite_item = prop_oneof![
      WORD,
      prop::sample::select(vec![",", "\\,", " "]).prop_map(String::from),
    ];
    let nested = prop_oneof![
      (
        prop::sample::select(vec!["bold", "foo"]),
        prop::option::of(opt_arg()),
        prop::collection::vec(text_content(inner), 1..=2),
      )
        .prop_map(|(name, opt, args)| {
          let args: String = args.iter().map(|arg| return format!("{{{arg}}}")).collect();
          return format!("\\{name}{}{args}", opt.unwrap_or_default());
        }),
      verbatim_arg_content().prop_map(|content| return format!("\\vurl{{{content}}}")),
      (verbatim_arg_content(), text_content(inner))
        .prop_map(|(target, text)| return format!("\\vhref{{{target}}}{{{text}}}")),
      prop::collection::vec(cite_item, 0..5).prop_map(|items| return format!("\\vcite{{{}}}", items.concat())),
      math_content(inner).prop_map(|math| return format!("\\vnum{{{math}}}")),
      text_content(inner).prop_map(|text| return format!("\\vtext{{{text}}}")),
      math_content(inner).prop_map(|math| return format!("${math}$")),
      (prop::sample::select(vec!["x", "list"]), prop::option::of(opt_arg()), text_content(inner)).prop_map(
        |(name, opt, body)| return format!("\\begin{{{name}}}{}{body}\\end{{{name}}}", opt.unwrap_or_default())
      ),
      math_content(inner).prop_map(|math| return format!("\\begin{{equation}}{math}\\end{{equation}}")),
      (prop::option::of(opt_arg()), verbatim_env_body())
        .prop_map(|(opt, body)| return format!("\\begin{{code}}{}{body}\\end{{code}}", opt.unwrap_or_default())),
    ];
    return prop_oneof![2 => leaf, 1 => nested].boxed();
  }

  /// 数式モードで妥当な要素列（1〜4 個。空の `$$` にしない）
  fn math_content(depth: u32) -> BoxedStrategy<String> {
    return prop::collection::vec(math_element(depth), 1..5).prop_map(|parts| return parts.concat()).boxed();
  }

  /// 数式モードで妥当な要素 1 個（`depth == 0` は葉だけ。裸の `$` `[` `]` `_` `^` と verbatim のコマンドは出さない）
  fn math_element(depth: u32) -> BoxedStrategy<String> {
    let leaf = prop_oneof![
      4 => common_leaf(),
      1 => prop::sample::select(vec!["+", "-", "<", ">", "|", "(", ")"]).prop_map(String::from),
    ]
    .boxed();
    let Some(inner) = depth.checked_sub(1) else {
      return leaf;
    };
    let nested = prop_oneof![
      prop_oneof![Just(String::new()), math_content(inner)].prop_map(|math| return format!("{{{math}}}")),
      (prop::sample::select(vec!["_", "^"]), math_content(inner))
        .prop_map(|(script, math)| return format!("{script}{{{math}}}")),
      (math_content(inner), math_content(inner))
        .prop_map(|(numer, denom)| return format!("\\vfrac{{{numer}}}{{{denom}}}")),
      text_content(inner).prop_map(|text| return format!("\\vtext{{{text}}}")),
      math_content(inner).prop_map(|math| return format!("\\bold{{{math}}}")),
    ];
    return prop_oneof![2 => leaf, 1 => nested].boxed();
  }

  /// 任意引数 `[...]` 1 組（エントリ 0〜2 個。直下の `\,` `\=` は区切りのエスケープとして妥当）
  fn opt_arg() -> BoxedStrategy<String> {
    let piece = prop_oneof![
      WORD,
      escape(),
      prop::sample::select(vec!["\\,", "\\=", " "]).prop_map(String::from),
    ];
    let value = prop::collection::vec(piece, 1..=3).prop_map(|pieces| return pieces.concat());
    let entry = prop_oneof![
      ("[a-z]{1,4}", value.clone()).prop_map(|(key, value)| return format!("{key}={value}")),
      value,
    ];
    return prop::collection::vec(entry, 0..=2)
      .prop_map(|entries| return format!("[{}]", entries.join(",")))
      .boxed();
  }

  /// verbatim 引数の内容（`{}` が対になった生のバイト列。開き `{` に付く結合文字で始まらない）
  fn verbatim_arg_content() -> BoxedStrategy<String> {
    let piece = prop_oneof![
      "[^{}]{0,4}",
      prop::sample::select(vec!["{}", "{a\\b}", "\\end{x}"]).prop_map(String::from),
    ];
    return prop::collection::vec(piece, 0..5)
      .prop_map(|pieces| return pieces.concat())
      .prop_filter("結合文字で始まらない", |content| return !content.starts_with(lexer::is_combining))
      .boxed();
  }

  /// verbatim 環境の本体（終端マーカー `\end{code}` を含まず、隣接する任意引数と読まれる `[` と、直前の `}` / `]` に
  /// 付く結合文字で始まらない）
  fn verbatim_env_body() -> BoxedStrategy<String> {
    let piece = prop_oneof![
      prop::sample::select(SOUP_FRAGMENTS).prop_map(String::from),
      WORD
    ];
    return prop::collection::vec(piece, 0..6)
      .prop_map(|pieces| return pieces.concat())
      .prop_filter("終端マーカーを含まず [ と結合文字で始まらない", |body| {
        return !body.contains("\\end{code}") && !body.starts_with('[') && !body.starts_with(lexer::is_combining);
      })
      .boxed();
  }

  /// 生成時に構文上妥当と決まる文書
  fn valid_document() -> BoxedStrategy<String> { return text_content(3); }

  /// トップレベルのテキストモードで単独で構文上不正な断片（未閉鎖のものは入力の終わりまで続く）
  fn defect() -> BoxedStrategy<String> {
    let fixed = prop::sample::select(vec![
      "}",
      "]",
      "\\end{x}",
      "{a}",
      "[a]",
      "$$",
      "$a^b$",
      "$a_b$",
      "\\",
      "\\ a",
      "{\u{301}",
      "$\u{301}a$",
      "\\あ",
      "\\,",
      "$a]$",
      "$[$",
      "\\bold[a][b]",
      "\\begin{a b}\\end{a b}",
      "\\begin{equation}$\\end{equation}",
      "\\bold{a // b}",
    ])
    .prop_map(String::from);
    return prop_oneof![
      fixed,
      text_content(2).prop_map(|text| return format!("\\bold{{{text}")),
      "[a-z]{0,4}".prop_map(|text| return format!("\\bold[{text}")),
      math_content(2).prop_map(|math| return format!("${math}")),
      math_content(2).prop_map(|math| return format!("${{{math}$")),
      text_content(2).prop_map(|body| return format!("\\begin{{x}}{body}")),
      verbatim_env_body().prop_map(|body| return format!("\\begin{{code}}{body}")),
      verbatim_arg_content().prop_map(|content| return format!("\\vurl{{{content}")),
      text_content(2).prop_map(|body| return format!("\\begin{{x}}{body}\\end{{y}}")),
    ]
    .boxed();
  }

  /// 妥当な文書の後ろに欠陥を 1 つ置いた文書（`" x "` で直前のコマンド呼び出しを閉じ、欠陥が引数として読まれないようにする）
  fn invalid_document() -> BoxedStrategy<String> {
    return (valid_document(), defect())
      .prop_map(|(prefix, defect)| return format!("{prefix} x {defect}"))
      .boxed();
  }

  proptest! {
    #[test]
    fn any_input_is_preserved_and_never_panics(source in any_source()) {
      let _ = parse_and_check_preservation(&source);
    }

    #[test]
    fn valid_documents_parse_and_are_preserved(source in valid_document()) {
      let result = parse_and_check_preservation(&source);

      prop_assert!(result.is_ok(), "妥当な生成文書が拒否された: {source:?} → {result:?}");
    }

    #[test]
    fn invalid_documents_are_rejected(source in invalid_document()) {
      let result = parse_and_check_preservation(&source);

      prop_assert!(result.is_err(), "構文上不正な生成文書が受理された: {source:?}");
    }
  }
}
