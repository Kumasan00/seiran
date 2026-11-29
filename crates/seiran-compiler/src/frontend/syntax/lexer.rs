//! 字句解析 — ソーステキストを [`Token`] 列に分割する

use icu_properties::{CodePointMapData, props::GraphemeClusterBreak};

use crate::{
  frontend::syntax::token::{Token, TokenKind},
  source::Span,
};

/// テキスト入力をトークン列に分割するレキサー
///
/// 空白・改行・コメントを含む全入力をトークンとして保持する。
pub(super) struct Lexer<'a> {
  /// 入力文字列
  input: &'a str,
  /// 入力のバイト列
  bytes: &'a [u8],
  /// 現在のバイト位置
  cursor: usize,
}

impl<'a> Lexer<'a> {
  /// 新しいレキサーを生成する
  pub(super) fn new(input: &'a str) -> Self {
    return Self {
      input,
      bytes: input.as_bytes(),
      cursor: 0,
    };
  }

  /// 現在のカーソル位置の文字を返す（カーソルは進めない）
  fn peek_char(&self) -> Option<char> { return self.input[self.cursor..].chars().next() }

  /// カーソル位置から指定オフセット先のバイトを返す（カーソルは進めない）
  fn peek_byte_at(&self, offset: usize) -> Option<u8> { return self.bytes.get(self.cursor + offset).copied() }

  /// カーソルを指定バイト数だけ前進させる
  fn advance_bytes(&mut self, n: usize) { self.cursor += n; }

  /// 現在のカーソル位置の文字を返し、その文字幅分だけカーソルを前進させる
  fn advance_char(&mut self) -> Option<char> {
    let c = self.peek_char()?;
    self.cursor += c.len_utf8();
    return Some(c);
  }

  /// カーソルが入力の末尾に到達しているかを判定する
  fn is_at_end(&self) -> bool { return self.cursor >= self.input.len() }

  /// カーソル位置以降の残りのバイト列を返す
  fn remaining_bytes(&self) -> &[u8] { return &self.bytes[self.cursor..] }

  /// カーソルから `offset` バイト先の字が結合文字か（`offset` は字の境界）
  fn is_combining_at(&self, offset: usize) -> bool {
    return self.input[self.cursor + offset..].chars().next().is_some_and(is_combining);
  }

  /// カーソル位置から続く結合文字をすべて読み進める
  fn consume_combining(&mut self) {
    while self.peek_char().is_some_and(is_combining) {
      self.advance_char();
    }
  }

  /// 結合文字が付いた 1 バイトの構文文字を、続く結合文字ごと読み取る
  fn read_combining_mark_on_syntax_char(&mut self) -> TokenKind {
    self.advance_bytes(1);
    self.consume_combining();
    return TokenKind::CombiningMarkOnSyntaxChar;
  }

  /// 次のトークンを生成して返す
  fn next_token(&mut self) -> Option<Token> {
    if self.is_at_end() {
      return None;
    }

    let start = self.cursor;
    let byte = self.bytes[self.cursor];

    let kind = match byte {
      b'\\' => self.read_backslash(),
      // 結合文字は直前の字に属するので、結合文字が付いた構文文字はもう構文文字ではない。`=` `,` は任意引数の外では
      // そのまま字なのでテキストとして読み、ほかは字にもならない（エスケープが要る）ので 1 個の不正なトークンにする。
      b'=' | b',' if self.is_combining_at(1) => self.read_text()?,
      b'{' | b'}' | b'[' | b']' | b'$' | b'_' | b'^' | b'&' if self.is_combining_at(1) => {
        self.read_combining_mark_on_syntax_char()
      },
      b'{' => {
        self.advance_bytes(1);
        TokenKind::LBrace
      },
      b'}' => {
        self.advance_bytes(1);
        TokenKind::RBrace
      },
      b'[' => {
        self.advance_bytes(1);
        TokenKind::LBracket
      },
      b']' => {
        self.advance_bytes(1);
        TokenKind::RBracket
      },
      b'/' if self.peek_byte_at(1) == Some(b'/') => self.read_comment(),
      b'&' => {
        self.advance_bytes(1);
        TokenKind::Ampersand
      },
      b',' => {
        self.advance_bytes(1);
        TokenKind::Comma
      },
      b'=' => {
        self.advance_bytes(1);
        TokenKind::Equals
      },
      b'$' => {
        self.advance_bytes(1);
        TokenKind::Dollar
      },
      b'_' => {
        self.advance_bytes(1);
        TokenKind::Underscore
      },
      b'^' => {
        self.advance_bytes(1);
        TokenKind::Caret
      },
      b'\n' => {
        self.advance_bytes(1);
        if self.is_empty_line_next() {
          self.consume_empty_lines();
          TokenKind::ParagraphBreak
        } else {
          TokenKind::Newline
        }
      },
      b if b.is_ascii_whitespace() => self.read_whitespace(),
      _ => self.read_text()?,
    };

    return Some(Token::new(kind, self.span_from(start)));
  }

  /// バックスラッシュで始まるトークンを読み取る
  fn read_backslash(&mut self) -> TokenKind {
    self.advance_bytes(1);
    let next_char = self.peek_char();

    match next_char {
      Some('\\') => {
        if self.is_combining_at(1) {
          return self.read_combining_mark_on_syntax_char();
        }
        self.advance_bytes(1);
        return TokenKind::LineBreak;
      },
      Some(ch) if is_combining(ch) => {
        self.consume_combining();
        return TokenKind::CombiningMarkOnSyntaxChar;
      },
      Some(ch) if ch.is_ascii_alphanumeric() => return self.read_command(),
      Some(ch) if ch.is_whitespace() => return TokenKind::Unknown,
      Some(_ch) => {
        self.advance_char();
        self.consume_combining();
        return TokenKind::Escaped;
      },
      None => return TokenKind::Unknown,
    }
  }

  /// コマンド名（英数字の連続。名前の字に付いた結合文字も名前に含める）を読み取る
  fn read_command(&mut self) -> TokenKind {
    while let Some(ch) = self.peek_char() {
      if ch.is_ascii_alphanumeric() || is_combining(ch) {
        self.advance_char();
      } else {
        break;
      }
    }
    return TokenKind::Command;
  }

  /// コメントを読み取る（`//` から行末まで）
  ///
  /// 改行自体は消費せず、次のトークンとして残す。
  fn read_comment(&mut self) -> TokenKind {
    self.advance_bytes(2);
    let len = memchr::memchr(b'\n', self.remaining_bytes()).unwrap_or(self.bytes.len() - self.cursor);
    self.advance_bytes(len);
    return TokenKind::Comment;
  }

  /// テキストトークンを読み取る
  fn read_text(&mut self) -> Option<TokenKind> {
    let start = self.cursor;

    while !self.is_at_end() {
      let b = self.bytes[self.cursor];

      if Self::is_structural_char(b) {
        // 結合文字が付いた `=` `,` は字なので、テキストを切らない（`next_token` の同じ判定）
        if matches!(b, b'=' | b',') && self.is_combining_at(1) {
          self.cursor += 1;
          continue;
        }
        break;
      }

      match b {
        b'/' if self.peek_byte_at(1) == Some(b'/') => break,
        b'\n' => break,
        b if b.is_ascii_whitespace() => break,
        _ => self.cursor += 1,
      }
    }

    if self.cursor == start {
      return None;
    }

    return Some(TokenKind::Text);
  }

  /// 指定バイトが構造文字（`\`, `{`, `}`, `[`, `]`, `$`, `_`, `^`, `&`, `,`, `=`）であるかを判定する
  fn is_structural_char(b: u8) -> bool {
    return matches!(b, b'\\' | b'{' | b'}' | b'[' | b']' | b'$' | b'_' | b'^' | b'&' | b',' | b'=');
  }

  /// 水平空白（スペース・タブ等）を読み取る
  fn read_whitespace(&mut self) -> TokenKind {
    while let Some(&b) = self.bytes.get(self.cursor) {
      if b.is_ascii_whitespace() && b != b'\n' {
        self.cursor += 1;
      } else {
        break;
      }
    }
    return TokenKind::Whitespace;
  }

  /// カーソル位置以降が空行（段落区切り）であるかを判定する
  ///
  /// 次の非空白文字より前に改行がある場合と、残りが空白だけの場合に `true` を返す。
  fn is_empty_line_next(&self) -> bool {
    return self.bytes[self.cursor..]
      .iter()
      .take_while(|&&b| return b.is_ascii_whitespace())
      .any(|&b| return b == b'\n')
      || self.bytes[self.cursor..].iter().all(|&b| return b.is_ascii_whitespace());
  }

  /// 連続する空行（空白文字と改行）をすべて消費する
  fn consume_empty_lines(&mut self) {
    while let Some(&b) = self.bytes.get(self.cursor) {
      if b == b'\n' || b.is_ascii_whitespace() {
        self.cursor += 1;
      } else {
        break;
      }
    }
  }

  /// カーソルを指定バイト位置へ戻す
  ///
  /// # Panics
  ///
  /// 既に消費した位置より後ろを指定した場合に落ちる。
  pub(super) fn rewind_to(&mut self, offset: u32) {
    let offset = offset as usize;
    assert!(
      offset <= self.cursor,
      "the only caller `Parser::rewind_peeked` passes only the start offset of an already peeked token, \
       which this lexer has already read past, so the offset is never after the cursor"
    );
    self.cursor = offset;
  }

  /// 終端マーカーの正確なバイト列一致まで生読みする（verbatim 環境の本体）
  ///
  /// 走査中はコメント・エスケープ・数式・括弧をいっさい解釈しない。生きる規則は終端探索だけ。
  /// マーカーは消費せず、カーソルはその直前で止まる。マーカーが現れないまま入力が尽きたら
  /// カーソルを動かさずに `None` を返す。
  pub(super) fn scan_verbatim_until(&mut self, marker: &str) -> Option<Span> {
    let start = self.cursor;
    // `str::find` はバイト列一致だが char 境界を跨いだ一致を返さないので、UTF-8 本文でも安全。
    let offset = self.input[start..].find(marker)?;
    self.cursor = start + offset;
    return Some(self.span_from(start));
  }

  /// ブレースバランスで生読みする（verbatim コマンドの必須引数）
  ///
  /// 開き `{` を消費済みの位置から呼ぶ。対応の取れた `{}` は内容に含め、対応しない `}` の直前で
  /// カーソルが止まる。`\` は特別扱いしないので `\{` の `{` も深さに数える。閉じないまま入力が
  /// 尽きたらカーソルを動かさずに `None` を返す。
  pub(super) fn scan_verbatim_balanced(&mut self) -> Option<Span> {
    let start = self.cursor;
    let mut depth = 0usize;
    let mut pos = start;
    // `{` / `}` は ASCII なので UTF-8 の継続バイトと衝突しない。バイト単位の走査で char 境界は壊れない。
    while let Some(&b) = self.bytes.get(pos) {
      match b {
        b'{' => depth += 1,
        b'}' if depth == 0 => {
          self.cursor = pos;
          return Some(self.span_from(start));
        },
        b'}' => depth -= 1,
        _ => {},
      }
      pos += 1;
    }
    return None;
  }

  /// `start` から現在のカーソル位置までの [`Span`] を作る
  fn span_from(&self, start: usize) -> Span {
    let start = u32::try_from(start).expect("the source is assumed not to exceed u32::MAX bytes");
    let end = u32::try_from(self.cursor).expect("the source is assumed not to exceed u32::MAX bytes");
    return Span::new(start, end);
  }
}

/// レキサーをトークンのイテレータとして扱う。
impl Iterator for Lexer<'_> {
  type Item = Token;

  /// 次のトークンを返す
  fn next(&mut self) -> Option<Self::Item> { return self.next_token(); }
}

/// 結合文字か（直前の字と書記素クラスタを切らない字。UAX #29 の `Extend` / `SpacingMark` / `ZWJ`）
///
/// 結合文字は直前の字と同じトークンに入る。数式の lowering がアイテムを切る書記素クラスタと同じ基準なので、
/// トークンの中の字はクラスタの境界でしか切れない。
pub(in crate::frontend) fn is_combining(ch: char) -> bool {
  let gcb = CodePointMapData::<GraphemeClusterBreak>::new().get(ch);
  return [
    GraphemeClusterBreak::Extend,
    GraphemeClusterBreak::SpacingMark,
    GraphemeClusterBreak::ZWJ,
  ]
  .contains(&gcb);
}

#[cfg(test)]
mod tests {
  use super::*;

  /// 入力文字列から全トークンの種類を収集するヘルパー
  fn tokenize(input: &str) -> Vec<TokenKind> { return Lexer::new(input).map(|t| return t.kind).collect(); }

  /// 入力文字列から (`TokenKind`, &str) のペア列を収集するヘルパー
  fn tokenize_texts(input: &str) -> Vec<(TokenKind, &str)> {
    return Lexer::new(input).map(|t| return (t.kind, t.text(input))).collect();
  }

  /// 入力文字列から Span 付きトークン列を収集するヘルパー
  fn tokenize_with_spans(input: &str) -> Vec<Token> { return Lexer::new(input).collect(); }

  #[test]
  fn new_initializes_cursor_at_zero() {
    let lexer = Lexer::new("hello");

    assert_eq!(lexer.cursor, 0);
    assert_eq!(lexer.input, "hello");
    assert_eq!(lexer.bytes, b"hello");
    return;
  }

  #[test]
  fn peek_char_returns_current_char() {
    let lexer = Lexer::new("abc");

    assert_eq!(lexer.peek_char(), Some('a'));
    return;
  }

  #[test]
  fn peek_char_returns_none_at_end() {
    let mut lexer = Lexer::new("");

    assert_eq!(lexer.peek_char(), None);

    lexer = Lexer::new("x");
    lexer.cursor = 1;
    assert_eq!(lexer.peek_char(), None);
    return;
  }

  #[test]
  fn peek_char_handles_multibyte_utf8() {
    let lexer = Lexer::new("あいう");

    assert_eq!(lexer.peek_char(), Some('あ'));
    return;
  }

  #[test]
  fn peek_byte_at_returns_byte_at_offset() {
    let lexer = Lexer::new("abc");

    assert_eq!(lexer.peek_byte_at(0), Some(b'a'));
    assert_eq!(lexer.peek_byte_at(1), Some(b'b'));
    assert_eq!(lexer.peek_byte_at(2), Some(b'c'));
    assert_eq!(lexer.peek_byte_at(3), None);
    return;
  }

  #[test]
  fn advance_bytes_moves_cursor() {
    let mut lexer = Lexer::new("abcdef");

    lexer.advance_bytes(3);

    assert_eq!(lexer.cursor, 3);
    assert_eq!(lexer.peek_char(), Some('d'));
    return;
  }

  #[test]
  fn advance_char_moves_cursor_by_char_width() {
    let mut lexer = Lexer::new("aあb");

    let c1 = lexer.advance_char();
    assert_eq!(c1, Some('a'));
    assert_eq!(lexer.cursor, 1);

    let c2 = lexer.advance_char();
    assert_eq!(c2, Some('あ'));
    assert_eq!(lexer.cursor, 4);

    let c3 = lexer.advance_char();
    assert_eq!(c3, Some('b'));
    assert_eq!(lexer.cursor, 5);

    let c4 = lexer.advance_char();
    assert_eq!(c4, None);
    return;
  }

  #[test]
  fn is_at_end_returns_true_for_empty_input() {
    let lexer = Lexer::new("");

    assert!(lexer.is_at_end());
    return;
  }

  #[test]
  fn is_at_end_returns_false_when_content_remains() {
    let lexer = Lexer::new("a");

    assert!(!lexer.is_at_end());
    return;
  }

  #[test]
  fn remaining_bytes_returns_slice_from_cursor() {
    let mut lexer = Lexer::new("hello");
    lexer.cursor = 2;

    assert_eq!(lexer.remaining_bytes(), b"llo");
    return;
  }

  #[test]
  fn is_structural_char_recognizes_structural_chars() {
    assert!(Lexer::is_structural_char(b'\\'));
    assert!(Lexer::is_structural_char(b'{'));
    assert!(Lexer::is_structural_char(b'}'));
    assert!(Lexer::is_structural_char(b'['));
    assert!(Lexer::is_structural_char(b']'));
    assert!(Lexer::is_structural_char(b','));
    assert!(Lexer::is_structural_char(b'='));
    return;
  }

  #[test]
  fn is_structural_char_rejects_non_structural_chars() {
    assert!(!Lexer::is_structural_char(b'a'));
    assert!(!Lexer::is_structural_char(b'/'));
    assert!(!Lexer::is_structural_char(b'\n'));
    assert!(!Lexer::is_structural_char(b' '));
    return;
  }

  #[test]
  fn is_empty_line_next_true_for_newline_after_whitespace() {
    let mut lexer = Lexer::new("x\n  \nY");
    lexer.cursor = 2; // "  \nY" を指す

    assert!(lexer.is_empty_line_next());
    return;
  }

  #[test]
  fn is_empty_line_next_false_for_content_on_next_line() {
    let mut lexer = Lexer::new("x\nhello");
    lexer.cursor = 2; // "hello" を指す

    assert!(!lexer.is_empty_line_next());
    return;
  }

  #[test]
  fn is_empty_line_next_true_for_trailing_whitespace_only() {
    let mut lexer = Lexer::new("x\n   ");
    lexer.cursor = 2; // "   " を指す

    assert!(lexer.is_empty_line_next());
    return;
  }

  #[test]
  fn empty_input_returns_no_tokens() {
    let tokens = tokenize("");

    assert_eq!(tokens, []);
    return;
  }

  #[test]
  fn rbrace_token() {
    let tokens = tokenize("}");
    assert_eq!(tokens, vec![TokenKind::RBrace]);
    return;
  }

  #[test]
  fn lbracket_token() {
    let tokens = tokenize("[");
    assert_eq!(tokens, vec![TokenKind::LBracket]);
    return;
  }

  #[test]
  fn rbracket_token() {
    let tokens = tokenize("]");
    assert_eq!(tokens, vec![TokenKind::RBracket]);
    return;
  }

  #[test]
  fn dollar_token() {
    let tokens = tokenize("$");
    assert_eq!(tokens, vec![TokenKind::Dollar]);
    return;
  }

  #[test]
  fn underscore_produces_underscore_token() {
    let tokens = tokenize("_");
    assert_eq!(tokens, vec![TokenKind::Underscore]);
    return;
  }

  #[test]
  fn caret_produces_caret_token() {
    let tokens = tokenize("^");
    assert_eq!(tokens, vec![TokenKind::Caret]);
    return;
  }

  #[test]
  fn comma_token() {
    let tokens = tokenize_with_spans(",");

    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, TokenKind::Comma);
    assert_eq!(tokens[0].span, Span::new(0, 1));
    return;
  }

  #[test]
  fn equals_token() {
    let tokens = tokenize_with_spans("=");

    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, TokenKind::Equals);
    assert_eq!(tokens[0].span, Span::new(0, 1));
    return;
  }

  #[test]
  fn text_stops_at_comma() {
    let tokens = tokenize("abc,def");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::Comma, TokenKind::Text]);
    return;
  }

  #[test]
  fn text_stops_at_equals() {
    let tokens = tokenize("a=b");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::Equals, TokenKind::Text]);
    return;
  }

  #[test]
  fn key_value_opt_arg_text_splits_into_tokens() {
    let tokens = tokenize("key=value, key2=value2");

    assert_eq!(
      tokens,
      vec![
        TokenKind::Text,
        TokenKind::Equals,
        TokenKind::Text,
        TokenKind::Comma,
        TokenKind::Whitespace,
        TokenKind::Text,
        TokenKind::Equals,
        TokenKind::Text,
      ]
    );
    return;
  }

  #[test]
  fn underscore_and_caret_in_text_produce_tokens() {
    let tokens = tokenize("a_b^c");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Text,
        TokenKind::Underscore,
        TokenKind::Text,
        TokenKind::Caret,
        TokenKind::Text,
      ]
    );
    return;
  }

  #[test]
  fn math_with_subscript_superscript_tokens() {
    let tokens = tokenize("$x^{2}_{i}$");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Dollar,
        TokenKind::Text,
        TokenKind::Caret,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
        TokenKind::Underscore,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
        TokenKind::Dollar,
      ]
    );
    return;
  }

  #[test]
  fn double_backslash_produces_line_break() {
    let tokens = tokenize("\\\\");
    assert_eq!(tokens, vec![TokenKind::LineBreak]);
    return;
  }

  #[test]
  fn backslash_followed_by_alpha_produces_command() {
    let tokens = tokenize("\\bold");
    assert_eq!(tokens, vec![TokenKind::Command]);
    return;
  }

  #[test]
  fn backslash_followed_by_alphanumeric_produces_command() {
    let tokens = tokenize("\\h2");
    assert_eq!(tokens, vec![TokenKind::Command]);
    return;
  }

  #[test]
  fn backslash_followed_by_special_char_produces_escaped() {
    let tokens = tokenize("\\$");
    assert_eq!(tokens, vec![TokenKind::Escaped]);
    return;
  }

  #[test]
  fn backslash_at_end_of_input_produces_unknown() {
    let tokens = tokenize("\\");
    assert_eq!(tokens, vec![TokenKind::Unknown]);
    return;
  }

  #[test]
  fn backslash_followed_by_whitespace_produces_unknown_and_whitespace() {
    let tokens = tokenize("\\ ");
    assert_eq!(tokens, vec![TokenKind::Unknown, TokenKind::Whitespace]);
    return;
  }

  #[test]
  fn command_stops_at_non_alphanumeric() {
    let texts = tokenize_texts("\\cmd{arg}");
    assert_eq!(
      texts,
      vec![
        (TokenKind::Command, "\\cmd"),
        (TokenKind::LBrace, "{"),
        (TokenKind::Text, "arg"),
        (TokenKind::RBrace, "}")
      ]
    );
    return;
  }

  #[test]
  fn comment_captures_content_after_double_slash() {
    let texts = tokenize_texts("// this is a comment");
    assert_eq!(texts, vec![(TokenKind::Comment, "// this is a comment")]);
    return;
  }

  #[test]
  fn comment_stops_at_newline() {
    let tokens = tokenize("// comment\ntext");
    assert_eq!(tokens, vec![TokenKind::Comment, TokenKind::Newline, TokenKind::Text]);
    return;
  }

  #[test]
  fn empty_comment() {
    let tokens = tokenize("//");
    assert_eq!(tokens, vec![TokenKind::Comment]);
    return;
  }

  #[test]
  fn double_dollar_produces_two_dollar_tokens() {
    let tokens = tokenize("$$abc");
    assert_eq!(tokens, vec![TokenKind::Dollar, TokenKind::Dollar, TokenKind::Text]);
    return;
  }

  #[test]
  fn single_newline_produces_newline_token() {
    let tokens = tokenize("hello\nworld");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::Newline, TokenKind::Text]);
    return;
  }

  #[test]
  fn double_newline_produces_paragraph_break() {
    let tokens = tokenize("hello\n\nworld");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::ParagraphBreak, TokenKind::Text,]);
    return;
  }

  #[test]
  fn multiple_empty_lines_produce_single_paragraph_break() {
    let tokens = tokenize("hello\n\n\n\nworld");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::ParagraphBreak, TokenKind::Text,]);
    return;
  }

  #[test]
  fn paragraph_break_with_whitespace_between_newlines() {
    let tokens = tokenize("hello\n  \nworld");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::ParagraphBreak, TokenKind::Text,]);
    return;
  }

  #[test]
  fn trailing_newline_only_no_paragraph() {
    let tokens = tokenize("hello\n");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::ParagraphBreak]);
    return;
  }

  #[test]
  fn plain_text() {
    let texts = tokenize_texts("hello world");
    assert_eq!(
      texts,
      vec![
        (TokenKind::Text, "hello"),
        (TokenKind::Whitespace, " "),
        (TokenKind::Text, "world")
      ]
    );
    return;
  }

  #[test]
  fn text_stops_at_backslash() {
    let tokens = tokenize("abc\\def");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::Command]);
    return;
  }

  #[test]
  fn text_stops_at_lbrace() {
    let tokens = tokenize("abc{def");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::LBrace, TokenKind::Text]);
    return;
  }

  #[test]
  fn text_stops_at_single_dollar() {
    let tokens = tokenize("abc$def");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::Dollar, TokenKind::Text]);
    return;
  }

  #[test]
  fn text_stops_at_comment() {
    let tokens = tokenize("abc//comment");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::Comment]);
    return;
  }

  #[test]
  fn text_with_embedded_double_dollars() {
    let tokens = tokenize("price$$100");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Text,
        TokenKind::Dollar,
        TokenKind::Dollar,
        TokenKind::Text
      ]
    );
    return;
  }

  #[test]
  fn text_with_multibyte_characters() {
    let texts = tokenize_texts("こんにちは世界");
    assert_eq!(texts, vec![(TokenKind::Text, "こんにちは世界")]);
    return;
  }

  #[test]
  fn leading_whitespace_produces_whitespace_token() {
    let tokens = tokenize("   hello");
    assert_eq!(tokens, vec![TokenKind::Whitespace, TokenKind::Text]);
    return;
  }

  #[test]
  fn tab_produces_whitespace_token() {
    let tokens = tokenize("\thello");
    assert_eq!(tokens, vec![TokenKind::Whitespace, TokenKind::Text]);
    return;
  }

  #[test]
  fn whitespace_only_produces_whitespace_token() {
    let tokens = tokenize("   ");
    assert_eq!(tokens, vec![TokenKind::Whitespace]);
    return;
  }

  #[test]
  fn command_with_optional_arg() {
    let tokens = tokenize("\\cmd[opt]{arg}");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Command,
        TokenKind::LBracket,
        TokenKind::Text,
        TokenKind::RBracket,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
      ]
    );
    return;
  }

  #[test]
  fn escaped_chars_in_text() {
    let tokens = tokenize("hello \\$ world");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Text,
        TokenKind::Whitespace,
        TokenKind::Escaped,
        TokenKind::Whitespace,
        TokenKind::Text,
      ]
    );
    return;
  }

  #[test]
  fn paragraph_with_commands() {
    let tokens = tokenize("first\n\n\\bold{second}");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Text,
        TokenKind::ParagraphBreak,
        TokenKind::Command,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
      ]
    );
    return;
  }

  #[test]
  fn line_break_in_text() {
    let tokens = tokenize("hello\\\\world");
    assert_eq!(tokens, vec![TokenKind::Text, TokenKind::LineBreak, TokenKind::Text,]);
    return;
  }

  #[test]
  fn math_mode_delimiters() {
    let tokens = tokenize("$x + y$");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Dollar,
        TokenKind::Text,
        TokenKind::Whitespace,
        TokenKind::Text,
        TokenKind::Whitespace,
        TokenKind::Text,
        TokenKind::Dollar,
      ]
    );
    return;
  }

  #[test]
  fn nested_braces() {
    let tokens = tokenize("{a{b}c}");
    assert_eq!(
      tokens,
      vec![
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
        TokenKind::Text,
        TokenKind::RBrace,
      ]
    );
    return;
  }

  #[test]
  fn comment_followed_by_paragraph() {
    let tokens = tokenize("// comment\n\ntext");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Comment,
        TokenKind::ParagraphBreak,
        TokenKind::Text
      ]
    );
    return;
  }

  #[test]
  fn multiple_commands_in_sequence() {
    let tokens = tokenize("\\a\\b\\c");
    assert_eq!(tokens, vec![TokenKind::Command, TokenKind::Command, TokenKind::Command]);
    return;
  }

  #[test]
  fn escaped_backslash_braces() {
    let tokens = tokenize("\\{\\}");
    assert_eq!(tokens, vec![TokenKind::Escaped, TokenKind::Escaped]);
    return;
  }

  #[test]
  fn complex_document() {
    let input = "\\h1{Title}\n\nHello \\bold{world}.\n\n// comment\n\\italic{end}";
    let tokens = tokenize(input);
    assert_eq!(
      tokens,
      vec![
        TokenKind::Command,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
        TokenKind::ParagraphBreak,
        TokenKind::Text,
        TokenKind::Whitespace,
        TokenKind::Command,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
        TokenKind::Text,
        TokenKind::ParagraphBreak,
        TokenKind::Comment,
        TokenKind::Newline,
        TokenKind::Command,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
      ]
    );
    return;
  }

  #[test]
  fn span_tracks_single_char_tokens() {
    let tokens = tokenize_with_spans("{");

    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, TokenKind::LBrace);
    assert_eq!(tokens[0].span, Span::new(0, 1));
    return;
  }

  #[test]
  fn span_tracks_command() {
    let tokens = tokenize_with_spans("\\bold");

    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, TokenKind::Command);
    assert_eq!(tokens[0].span, Span::new(0, 5));
    assert_eq!(tokens[0].text("\\bold"), "\\bold");
    assert_eq!(tokens[0].command_name("\\bold"), "bold");
    return;
  }

  #[test]
  fn span_tracks_text() {
    let source = "   hello";
    let tokens = tokenize_with_spans(source);

    assert_eq!(tokens.len(), 2);
    assert_eq!(tokens[0].kind, TokenKind::Whitespace);
    assert_eq!(tokens[0].span, Span::new(0, 3));
    assert_eq!(tokens[1].kind, TokenKind::Text);
    assert_eq!(tokens[1].span, Span::new(3, 8));
    assert_eq!(tokens[1].text(source), "hello");
    return;
  }

  #[test]
  fn span_tracks_multiple_tokens() {
    let tokens = tokenize_with_spans("\\cmd{arg}");

    assert_eq!(tokens.len(), 4);
    assert_eq!(tokens[0].span, Span::new(0, 4)); // \cmd
    assert_eq!(tokens[1].span, Span::new(4, 5)); // {
    assert_eq!(tokens[2].span, Span::new(5, 8)); // arg
    assert_eq!(tokens[3].span, Span::new(8, 9)); // }
    return;
  }

  #[test]
  fn consume_empty_lines_skips_whitespace_and_newlines() {
    let mut lexer = Lexer::new("\n \n \ntext");

    lexer.consume_empty_lines();

    assert_eq!(lexer.peek_char(), Some('t'));
    return;
  }

  #[test]
  fn consume_empty_lines_stops_at_non_whitespace() {
    let mut lexer = Lexer::new("abc");

    lexer.consume_empty_lines();

    assert_eq!(lexer.cursor, 0);
    return;
  }

  #[test]
  fn slash_not_followed_by_slash_is_text() {
    let tokens = tokenize("/abc");
    assert_eq!(tokens, vec![TokenKind::Text]);
    return;
  }

  #[test]
  fn backslash_followed_by_multibyte_escaped() {
    let tokens = tokenize("\\★");
    assert_eq!(tokens, vec![TokenKind::Escaped]);
    return;
  }

  #[test]
  fn text_across_single_newline_produces_separate_tokens() {
    let tokens = tokenize("line1\nline2\nline3");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Text,
        TokenKind::Newline,
        TokenKind::Text,
        TokenKind::Newline,
        TokenKind::Text,
      ]
    );
    return;
  }

  #[test]
  fn only_newlines_produce_paragraph_break() {
    let tokens = tokenize("\n\n");
    assert_eq!(tokens, vec![TokenKind::ParagraphBreak]);
    return;
  }

  #[test]
  fn whitespace_between_tokens_is_preserved() {
    let tokens = tokenize("  \\cmd  {arg}  ");
    assert_eq!(
      tokens,
      vec![
        TokenKind::Whitespace,
        TokenKind::Command,
        TokenKind::Whitespace,
        TokenKind::LBrace,
        TokenKind::Text,
        TokenKind::RBrace,
        TokenKind::Whitespace,
      ]
    );
    return;
  }

  // --- raw 走査（verbatim 字句モード）----------------------------------

  #[test]
  fn scan_verbatim_until_stops_before_the_marker() {
    let input = "a// b\n$x\\y\\end{code}rest";
    let mut lexer = Lexer::new(input);

    let span = lexer.scan_verbatim_until("\\end{code}").unwrap();

    assert_eq!(&input[span.start as usize..span.end as usize], "a// b\n$x\\y");
    assert_eq!(lexer.next().map(|t| return t.kind), Some(TokenKind::Command));
  }

  #[test]
  fn scan_verbatim_until_returns_none_and_keeps_cursor_on_eof() {
    let input = "a\\end {code}b";
    let mut lexer = Lexer::new(input);

    let span = lexer.scan_verbatim_until("\\end{code}");

    // 変形（空白入り）はマーカーに一致しない
    assert!(span.is_none());
    assert_eq!(lexer.cursor, 0);
  }

  #[test]
  fn scan_verbatim_until_keeps_multibyte_content_intact() {
    let input = "日本語のコード\\end{code}";
    let mut lexer = Lexer::new(input);

    let span = lexer.scan_verbatim_until("\\end{code}").unwrap();

    assert_eq!(&input[span.start as usize..span.end as usize], "日本語のコード");
  }

  #[test]
  fn scan_verbatim_balanced_includes_matched_braces() {
    let input = "a{b{c}d}e}tail";
    let mut lexer = Lexer::new(input);

    let span = lexer.scan_verbatim_balanced().unwrap();

    assert_eq!(&input[span.start as usize..span.end as usize], "a{b{c}d}e");
    assert_eq!(lexer.next().map(|t| return t.kind), Some(TokenKind::RBrace));
  }

  #[test]
  fn scan_verbatim_balanced_returns_none_and_keeps_cursor_on_eof() {
    let input = "a{b";
    let mut lexer = Lexer::new(input);

    let span = lexer.scan_verbatim_balanced();

    assert!(span.is_none());
    assert_eq!(lexer.cursor, 0);
  }

  #[test]
  fn scan_verbatim_balanced_keeps_multibyte_content_intact() {
    let input = "見出し{入れ子}です}";
    let mut lexer = Lexer::new(input);

    let span = lexer.scan_verbatim_balanced().unwrap();

    assert_eq!(&input[span.start as usize..span.end as usize], "見出し{入れ子}です");
  }

  #[test]
  fn rewind_to_replays_the_same_token() {
    let input = "\\cmd{arg}";
    let mut lexer = Lexer::new(input);
    let first = lexer.next().unwrap();

    lexer.rewind_to(first.span.start);

    assert_eq!(lexer.next(), Some(first));
  }

  #[test]
  fn combining_marks_are_grapheme_extenders() {
    assert!(is_combining('\u{0302}'), "U+0302 COMBINING CIRCUMFLEX ACCENT（Extend）");
    assert!(is_combining('\u{0338}'), "U+0338 COMBINING LONG SOLIDUS OVERLAY（Extend）");
    assert!(is_combining('\u{0903}'), "U+0903 DEVANAGARI SIGN VISARGA（SpacingMark）");
    assert!(is_combining('\u{200D}'), "U+200D ZERO WIDTH JOINER（ZWJ）");
    assert!(!is_combining('a'));
    assert!(!is_combining(' '));
    assert!(!is_combining('\u{2260}'), "合成済みの ≠ は結合文字ではない");
  }

  #[test]
  fn combining_mark_stays_in_the_text_of_its_base() {
    assert_eq!(tokenize_texts("x\u{0302}y"), vec![(TokenKind::Text, "x\u{0302}y")]);
  }

  #[test]
  fn command_name_takes_combining_marks_and_following_alphanumerics() {
    assert_eq!(
      tokenize_texts("\\alpha\u{0302}_"),
      vec![
        (TokenKind::Command, "\\alpha\u{0302}"),
        (TokenKind::Underscore, "_")
      ]
    );
    assert_eq!(tokenize_texts("\\alpha\u{0302}bc"), vec![(TokenKind::Command, "\\alpha\u{0302}bc")]);
  }

  #[test]
  fn escaped_char_takes_all_following_combining_marks() {
    assert_eq!(
      tokenize_texts("\\%\u{0302}\u{0303}x"),
      vec![
        (TokenKind::Escaped, "\\%\u{0302}\u{0303}"),
        (TokenKind::Text, "x")
      ]
    );
  }

  #[test]
  fn equals_and_comma_with_combining_mark_are_text() {
    assert_eq!(tokenize_texts("a=\u{0338}b"), vec![(TokenKind::Text, "a=\u{0338}b")]);
    assert_eq!(tokenize_texts("=\u{0338}b"), vec![(TokenKind::Text, "=\u{0338}b")]);
    assert_eq!(tokenize_texts("k,\u{0338}v"), vec![(TokenKind::Text, "k,\u{0338}v")]);
    assert_eq!(
      tokenize_texts("k=v"),
      vec![
        (TokenKind::Text, "k"),
        (TokenKind::Equals, "="),
        (TokenKind::Text, "v")
      ],
      "結合文字の無い = は従来どおり構造トークン"
    );
  }

  #[test]
  fn syntax_chars_with_combining_mark_are_rejected_tokens() {
    for syntax in ["{", "}", "[", "]", "$", "_", "^", "&"] {
      let input = format!("{syntax}\u{0302}\u{0303}x");
      assert_eq!(
        tokenize_texts(&input),
        vec![
          (TokenKind::CombiningMarkOnSyntaxChar, &input[..syntax.len() + 4]),
          (TokenKind::Text, "x")
        ],
        "{syntax:?} に付いた結合文字はすべて同じトークンに入る"
      );
    }
  }

  #[test]
  fn backslash_with_combining_mark_is_combining_mark_on_syntax_char() {
    assert_eq!(
      tokenize_texts("\\\u{0302}x"),
      vec![
        (TokenKind::CombiningMarkOnSyntaxChar, "\\\u{0302}"),
        (TokenKind::Text, "x")
      ]
    );
  }

  #[test]
  fn line_break_with_combining_mark_is_combining_mark_on_syntax_char() {
    assert_eq!(
      tokenize_texts("\\\\\u{0302}x"),
      vec![
        (TokenKind::CombiningMarkOnSyntaxChar, "\\\\\u{0302}"),
        (TokenKind::Text, "x")
      ]
    );
  }

  #[test]
  fn combining_mark_after_whitespace_starts_the_next_text() {
    assert_eq!(
      tokenize_texts("a \u{0302}b"),
      vec![
        (TokenKind::Text, "a"),
        (TokenKind::Whitespace, " "),
        (TokenKind::Text, "\u{0302}b")
      ]
    );
    assert_eq!(
      tokenize_texts("a\n\u{0302}b"),
      vec![
        (TokenKind::Text, "a"),
        (TokenKind::Newline, "\n"),
        (TokenKind::Text, "\u{0302}b")
      ]
    );
  }

  #[test]
  fn combining_mark_after_comment_slashes_stays_in_the_comment() {
    assert_eq!(tokenize_texts("//\u{0302} x"), vec![(TokenKind::Comment, "//\u{0302} x")]);
  }
}
