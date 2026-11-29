//! 表環境 — `table`
//!
//! `\head`、`\row`、`\caption` を [`HirNodeKind::Table`] に変換する。

mod body;
mod cell;
mod decimal;
mod grid;
mod opt_args;

use body::{resolve_column_count, scan_table_body};
use decimal::check_column_values;
#[cfg(any(test, feature = "fuzzing"))]
pub(in crate::frontend) use decimal::{column_value_violation, value_cells};
pub(super) use opt_args::SIGNATURE;
use opt_args::{parse_columns_spec, parse_widths_spec, table_opt_args};

use crate::{
  document::{ColumnAlign, ColumnWidth, HirNode, HirNodeKind, HirTable},
  frontend::{
    evaluator::{EvalContext, EvalError, opt_args::OptArgs},
    syntax::view::EnvironmentView,
  },
};

/// `table` 環境を評価する
///
/// `columns` と `widths` を列数に正規化し、各行のセル数を検証する。
///
/// # Errors
///
/// 未知の任意引数キー、揃え / 幅トークンの不正、セル数の不一致、
/// `\row` の欠如などが発生した場合にエラーを返します。
pub(super) fn table(view: &EnvironmentView<'_>, ctx: &EvalContext<'_>, opts: &OptArgs) -> Result<HirNode, EvalError> {
  let opts = table_opt_args(opts);

  let columns_tokens = opts.columns_spec.as_deref().map(|s| return parse_columns_spec(s, view)).transpose()?;
  let widths_tokens = opts.widths_spec.as_deref().map(|s| return parse_widths_spec(s, view)).transpose()?;

  let id = ctx.alloc(view.span());
  let body = scan_table_body(view, ctx)?;

  if body.head.is_empty() && body.rows.is_empty() {
    return Err(EvalError::MissingEnvironmentArgument {
      name: "table".to_string(),
      expected: "`\\row` commands".to_string(),
      span: view.span().into(),
    });
  }

  let column_count =
    resolve_column_count(columns_tokens.as_deref(), widths_tokens.as_deref(), &body.head, &body.rows, view, ctx)?;

  let columns = columns_tokens.unwrap_or_else(|| vec![ColumnAlign::Left; column_count]);
  let widths = widths_tokens.unwrap_or_else(|| vec![ColumnWidth::Auto; column_count]);
  check_column_values(&columns, &body.rows, ctx)?;

  return Ok(HirNode::new(
    id,
    HirNodeKind::Table(HirTable {
      columns,
      widths,
      head: body.head,
      rows: body.rows,
      caption: body.caption,
      caption_position: body.caption_position,
      label: opts.label,
      breakable: opts.breakable,
    }),
  ));
}

#[cfg(test)]
mod tests {
  use bumpalo::Bump;

  use super::*;
  use crate::{
    document::{CaptionPosition, HirInline, HirInlineKind, HirTableRow, RowSeparator, Typeface},
    frontend::evaluator::{evaluate_children_to_hir, test_support},
    length::Length,
  };

  /// ソースを評価して最初の `HirNodeKind::Table` を取り出すヘルパ
  #[expect(
    clippy::unwrap_in_result,
    reason = "構文として妥当なソースしか渡さないのでパースは成功する。`Result` が広告しているのは評価段の失敗だけ"
  )]
  fn eval_table(source: &str) -> Result<Vec<HirNode>, EvalError> {
    let arena = Bump::new();
    let cst = test_support::parse_cst(source, &arena).unwrap();
    return evaluate_children_to_hir(source, cst);
  }

  /// HIR インラインをプレーンテキストへ変換するテスト専用ヘルパ
  ///
  /// スタイル情報を無視して文字列を連結する。`\ref` は本テストでは解決しないため空文字列扱い。
  fn hir_inlines_to_plain_text(inlines: &[HirInline]) -> String {
    let mut out = String::new();
    for inline in inlines {
      match &inline.kind {
        HirInlineKind::Text(s) => out.push_str(s),
        HirInlineKind::Styled { children, .. }
        | HirInlineKind::Colored { children, .. }
        | HirInlineKind::Link { children, .. } => out.push_str(&hir_inlines_to_plain_text(children)),
        HirInlineKind::Code(text) => out.push_str(text),
        HirInlineKind::Math(_) => out.push_str("[Math]"),
        HirInlineKind::Number(_) => out.push_str("[Number]"),
        HirInlineKind::Unit(_) => out.push_str("[Unit]"),
        HirInlineKind::Quantity { .. } => out.push_str("[Quantity]"),
        HirInlineKind::Symbol(ch) => out.push(*ch),
        HirInlineKind::LineBreak => out.push('\n'),
        HirInlineKind::NoIndent
        | HirInlineKind::Footnote { .. }
        | HirInlineKind::Index { .. }
        | HirInlineKind::Ref { .. }
        | HirInlineKind::RefList { .. }
        | HirInlineKind::RefRange { .. } => {},
        HirInlineKind::Cite { keys } => out.push_str(&keys.join(", ")),
      }
    }
    return out;
  }

  /// セル内容のプレーンテキストを行ごとに並べるヘルパ
  fn row_texts(rows: &[HirTableRow]) -> Vec<Vec<String>> {
    return rows
      .iter()
      .map(|row| return row.cells.iter().map(|cell| return hir_inlines_to_plain_text(&cell.content)).collect())
      .collect();
  }

  #[test]
  fn cell_rejects_an_undeclared_key() {
    // `\cell` は本体走査の許可リストを通らず、`build_cell` が名前で拾う
    let result = eval_table(r"\begin{table}\row{\cell[undeclared=1]{a}}\end{table}");

    assert!(
      matches!(result, Err(EvalError::UnknownOptArgKey { ref name, ref key, .. }) if name == "cell" && key == "undeclared"),
      "{result:?}"
    );
  }

  #[test]
  fn cell_rejects_an_extra_argument() {
    let result = eval_table(r"\begin{table}\row{\cell{a}{b}}\end{table}");

    assert!(
      matches!(result, Err(EvalError::ExtraCommandArgument { ref name, .. }) if name == "cell"),
      "{result:?}"
    );
  }

  #[test]
  fn cell_rowspan_is_read_and_covered_slots_stay_empty_cells() {
    let result =
      eval_table(r"\begin{table}\row{\cell[rowspan=2]{果物} & りんご & 120}\row{ & みかん & 80}\end{table}").unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます")
    };

    let spans: Vec<_> = table.rows[0].cells.iter().map(|cell| return cell.row_span).collect();

    assert_eq!(spans, vec![2, 1, 1]);
    assert_eq!(row_texts(&table.rows), vec![vec!["果物", "りんご", "120"], vec!["", "みかん", "80"]]);
  }

  #[test]
  fn span_and_rowspan_cover_a_rectangle() {
    let result =
      eval_table(r"\begin{table}\row{\cell[span=2, rowspan=2]{A} & B}\row{ & & C}\row{D & E & F}\end{table}");

    assert!(result.is_ok(), "{result:?}");
    let HirNodeKind::Table(table) = &result.unwrap()[0].kind else {
      panic!("Table が期待されます")
    };
    assert_eq!(table.rows[0].cells[0].column_span, 2);
    assert_eq!(table.rows[0].cells[0].row_span, 2);
  }

  #[test]
  fn explicit_rowspan_1_is_no_merge() {
    // 下の行の同じ列に中身があっても通る
    let result = eval_table(r"\begin{table}\row{\cell[rowspan=1]{A} & B}\row{C & D}\end{table}");

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn comment_only_segment_is_a_covered_slot() {
    let result = eval_table("\\begin{table}\\row{\\cell[rowspan=2]{A} & B}\\row{ // 覆われる\n & C}\\end{table}");

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn covered_slots_count_toward_the_column_count() {
    // columns 省略: 2 行目の末尾の空の区画も 1 列と数えるので列数は 3 のまま
    let result = eval_table(r"\begin{table}\row{A & B & \cell[rowspan=2]{C}}\row{D & E & }\end{table}").unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます")
    };

    assert_eq!(table.columns.len(), 3);
  }

  #[test]
  fn content_or_cell_in_a_covered_slot_is_rejected() {
    for source in [
      r"\begin{table}\row{\cell[rowspan=2]{A} & B}\row{X & C}\end{table}",
      r"\begin{table}\row{\cell[rowspan=2]{A} & B}\row{\cell{} & C}\end{table}",
      // span=2 の \cell が覆われる列に半分かかる
      r"\begin{table}\row{A & \cell[rowspan=2]{B} & C}\row{\cell[span=2]{X} & Y}\end{table}",
    ] {
      let result = eval_table(source);

      assert!(matches!(result, Err(EvalError::TableCoveredSlotNotEmpty { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn rule_below_across_a_continuing_row_span_is_a_covered_slot() {
    // 結合が下へ続く列（列 0）を範囲に含む部分罫は、覆われる位置に \cell を書くことになる
    let result =
      eval_table(r"\begin{table}\row{\cell[rowspan=3]{A} & B}\row{\cell[span=2, rule_below]{X}}\row{ & C}\end{table}");

    assert!(matches!(result, Err(EvalError::TableCoveredSlotNotEmpty { .. })), "{result:?}");
  }

  #[test]
  fn rowspan_beyond_the_row_group_is_rejected() {
    for source in [
      // 本体の最後の行
      r"\begin{table}\row{A & B}\row{\cell[rowspan=2]{C} & D}\end{table}",
      // \head と本体をまたぐ
      r"\begin{table}\head{\row{\cell[rowspan=2]{H} & X}}\row{ & 1}\end{table}",
    ] {
      let result = eval_table(source);

      assert!(matches!(result, Err(EvalError::TableRowSpanOverflow { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn table_extracts_head_rows_and_caption() {
    let source = r"\begin{table}[columns=left center right, widths=auto auto 5cm]
\head{
  \row{Name & Score & Rank}
}
\row{Alice & 92 & 1}
\row{Bob & 88 & 2}
\caption{得点表}
\end{table}";
    let result = eval_table(source).unwrap();
    assert_eq!(result.len(), 1);
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます: {:?}", result[0]);
    };
    assert_eq!(table.columns, &[ColumnAlign::Left, ColumnAlign::Center, ColumnAlign::Right]);
    assert_eq!(table.widths.len(), 3);
    assert!(matches!(table.widths[0], ColumnWidth::Auto));
    assert!(matches!(table.widths[1], ColumnWidth::Auto));
    assert!(matches!(table.widths[2], ColumnWidth::Fixed(l) if (l.to_mm() - 50.0).abs() < 1e-3));
    assert_eq!(row_texts(&table.head), vec![vec!["Name", "Score", "Rank"]]);
    assert_eq!(row_texts(&table.rows), vec![vec!["Alice", "92", "1"], vec!["Bob", "88", "2"]]);
    let caption = table.caption.as_ref().expect("caption あり");
    assert_eq!(hir_inlines_to_plain_text(caption), "得点表");
    assert_eq!(table.caption_position, CaptionPosition::Bottom);
    assert!(table.label.is_none());
    assert!(table.breakable);
  }

  #[test]
  fn table_caption_before_rows_yields_top_position() {
    let source = r"\begin{table}\caption{c}\row{A & B}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert_eq!(table.caption_position, CaptionPosition::Top);
  }

  #[test]
  fn table_infers_column_count_from_rows() {
    let source = r"\begin{table}\row{A & B & C}\row{D & E & F}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert_eq!(table.columns, &[ColumnAlign::Left; 3]);
    assert_eq!(table.widths, &[ColumnWidth::Auto; 3]);
  }

  #[test]
  fn row_separator_reads_rule_and_gap() {
    let source = r"\begin{table}\row{A}\row[separator=rule]{B}\row[separator=gap]{C}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };

    let separators: Vec<_> = table.rows.iter().map(|row| return row.separator).collect();

    assert_eq!(separators, vec![None, Some(RowSeparator::Rule), Some(RowSeparator::Gap)]);
  }

  #[test]
  fn row_separator_rejects_unknown_and_uppercase_values() {
    for value in ["none", "line", "Rule", "GAP"] {
      let source = format!(r"\begin{{table}}\row{{A}}\row[separator={value}]{{B}}\end{{table}}");

      let result = eval_table(&source);

      assert!(
        matches!(result, Err(EvalError::InvalidOptArgValue { ref key, .. }) if key == "separator"),
        "{value}: {result:?}"
      );
    }
  }

  #[test]
  fn row_rule_above_is_an_unknown_key() {
    let result = eval_table(r"\begin{table}\row{A}\row[rule_above]{B}\end{table}");

    assert!(matches!(result, Err(EvalError::UnknownOptArgKey { .. })), "{result:?}");
  }

  #[test]
  fn separator_on_the_frame_boundaries_is_rejected() {
    for source in [
      // ヘッダなしの表の先頭行
      r"\begin{table}\row[separator=rule]{A}\row{B}\end{table}",
      // ヘッダの先頭行
      r"\begin{table}\head{\row[separator=gap]{H}}\row{A}\end{table}",
      // ヘッダ直後
      r"\begin{table}\head{\row{H}}\row[separator=rule]{A}\end{table}",
      // \head がソース上で後にあっても本体の先頭行
      r"\begin{table}\row[separator=rule]{A}\head{\row{H}}\end{table}",
    ] {
      let result = eval_table(source);

      assert!(matches!(result, Err(EvalError::TableSeparatorOnFrameBoundary { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn separator_between_head_rows_is_accepted() {
    let result = eval_table(r"\begin{table}\head{\row{H1}\row[separator=rule]{H2}}\row{A}\end{table}").unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };

    assert_eq!(table.head[1].separator, Some(RowSeparator::Rule));
  }

  #[test]
  fn cell_rule_below_is_read_with_span() {
    let result = eval_table(
      r"\begin{table}\head{\row{\cell[span=2, rule_below]{H} & X}\row{a & b & c}}\row{1 & 2 & 3}\end{table}",
    )
    .unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };

    let flags: Vec<_> = table.head[0].cells.iter().map(|cell| return (cell.column_span, cell.rule_below)).collect();

    assert_eq!(flags, vec![(2, true), (1, false)]);
    assert!(table.head[1].cells.iter().all(|cell| return !cell.rule_below));
  }

  #[test]
  fn cell_rule_below_false_is_no_rule() {
    let result = eval_table(r"\begin{table}\row{\cell[rule_below=false]{A}}\row{B}\end{table}").unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };

    assert!(!table.rows[0].cells[0].rule_below);
  }

  #[test]
  fn rule_below_on_the_frame_boundaries_is_rejected() {
    for source in [
      // 本体の最後の行
      r"\begin{table}\row{A}\row{\cell[rule_below]{B}}\end{table}",
      // \head の最後の行
      r"\begin{table}\head{\row{H1}\row{\cell[rule_below]{H2}}}\row{A}\end{table}",
      // \head だけの表
      r"\begin{table}\head{\row{\cell[rule_below]{H}}}\end{table}",
    ] {
      let result = eval_table(source);

      assert!(matches!(result, Err(EvalError::TableRuleBelowOnFrameBoundary { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn rule_below_over_a_separator_is_rejected() {
    for source in [
      r"\begin{table}\row{A}\row{\cell[rule_below]{B}}\row[separator=rule]{C}\row{D}\end{table}",
      r"\begin{table}\head{\row{\cell[rule_below]{H1}}\row[separator=gap]{H2}}\row{A}\end{table}",
    ] {
      let result = eval_table(source);

      assert!(matches!(result, Err(EvalError::TableRuleBelowWithSeparator { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn rule_below_inside_a_row_group_is_accepted() {
    let result =
      eval_table(r"\begin{table}\row{\cell[rule_below]{A} & \cell[rule_below]{B}}\row{C & D}\end{table}").unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };

    assert!(table.rows[0].cells.iter().all(|cell| return cell.rule_below));
  }

  #[test]
  fn table_cell_span_counts_toward_column_count() {
    let source = r"\begin{table}\row{A & B & C}\row[separator=rule]{\cell[span=2]{合計} & 180}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0].separator, None);
    assert_eq!(table.rows[1].separator, Some(RowSeparator::Rule));
    assert_eq!(table.rows[1].cells.len(), 2);
    assert_eq!(table.rows[1].cells[0].column_span, 2);
    assert_eq!(hir_inlines_to_plain_text(&table.rows[1].cells[0].content), "合計");
    assert_eq!(table.rows[1].cells[1].column_span, 1);
    assert_eq!(hir_inlines_to_plain_text(&table.rows[1].cells[1].content), "180");
  }

  #[test]
  fn table_rejects_row_cell_count_mismatch() {
    let source = r"\begin{table}[columns=left right]\row{A & B & C}\end{table}";
    let row_command = r"\row{A & B & C}";
    let expected_offset = source.find(row_command).expect("ソースに \\row コマンドが含まれる");

    let result = eval_table(source);

    let Err(EvalError::TableRowCellCountMismatch {
      expected,
      actual,
      span,
    }) = result
    else {
      panic!("TableRowCellCountMismatch が期待されます: {result:?}");
    };
    assert_eq!(expected, 2);
    assert_eq!(actual, 3);
    assert_eq!(span.offset(), expected_offset, "span は \\row コマンド呼び出し全体の開始位置を指すべき");
    assert_eq!(span.len(), row_command.len(), "span は \\row コマンド呼び出し全体の長さを指すべき");
  }

  #[test]
  fn table_rejects_columns_widths_length_mismatch() {
    let source = r"\begin{table}[columns=left right, widths=auto]\row{A & B}\end{table}";
    let result = eval_table(source);
    assert!(matches!(
      result,
      Err(EvalError::TableColumnsWidthsMismatch {
        columns: 2,
        widths: 1,
        ..
      })
    ));
  }

  #[test]
  fn columns_widths_mismatch_counts_entries_in_singular_and_plural() {
    let source = r"\begin{table}[columns=left right, widths=auto]\row{A & B}\end{table}";

    let error = eval_table(source).expect_err("columns と widths の数が違えば失敗する");

    assert_eq!(error.to_string(), "`columns` has 2 entries but `widths` has 1 entry");
  }

  #[test]
  fn table_rejects_unknown_align_keyword() {
    let source = r"\begin{table}[columns=l r]\row{A & B}\end{table}";
    let result = eval_table(source);
    assert!(matches!(result, Err(EvalError::InvalidOptArgValue { ref key, .. }) if key == "columns"));
  }

  #[test]
  fn table_parses_width_ratio_and_flex() {
    let source = r"\begin{table}[widths=0.3 * auto]\row{A & B & C}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert!(matches!(table.widths[0], ColumnWidth::Ratio(r) if (r - 0.3).abs() < 1e-6));
    assert!(matches!(table.widths[1], ColumnWidth::Flex));
    assert!(matches!(table.widths[2], ColumnWidth::Auto));
  }

  #[test]
  fn table_rejects_invalid_width_token() {
    let source = r"\begin{table}[widths=1.5 auto]\row{A & B}\end{table}";
    let result = eval_table(source);
    assert!(matches!(result, Err(EvalError::InvalidOptArgValue { ref key, .. }) if key == "widths"));
  }

  #[test]
  fn table_parses_fixed_width_in_pt() {
    let source = r"\begin{table}[widths=12pt auto]\row{A & B}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert_eq!(table.widths[0], ColumnWidth::Fixed(Length::pt(12.0)));
  }

  #[test]
  fn table_rejects_width_tokens_outside_the_length_format() {
    // 大文字の単位・単位なしの 0（比率の値域外）・0 の長さはどれも拒否する
    for widths in ["5MM auto", "0 auto", "0pt auto"] {
      let source = format!(r"\begin{{table}}[widths={widths}]\row{{A & B}}\end{{table}}");

      let result = eval_table(&source);

      assert!(
        matches!(result, Err(EvalError::InvalidOptArgValue { ref key, .. }) if key == "widths"),
        "widths={widths} は拒否される: {result:?}"
      );
    }
  }

  #[test]
  fn table_rejects_missing_rows() {
    let source = r"\begin{table}\caption{c}\end{table}";
    let result = eval_table(source);
    assert!(matches!(result, Err(EvalError::MissingEnvironmentArgument { ref name, .. }) if name == "table"));
  }

  #[test]
  fn table_rejects_mixed_cell_and_text_in_segment() {
    let source = r"\begin{table}\row{\cell[span=2]{合計} extra & 180}\end{table}";
    let result = eval_table(source);
    assert!(matches!(result, Err(EvalError::TableCellMixedContent { .. })));
  }

  #[test]
  fn table_rejects_line_break_in_cell() {
    let source = r"\begin{table}\row{A \\ B & C}\end{table}";
    let result = eval_table(source);
    assert!(matches!(result, Err(EvalError::LineBreakInTableCell { .. })));
  }

  #[test]
  fn table_rejects_duplicate_head() {
    let source = r"\begin{table}\head{\row{A}}\head{\row{B}}\row{C}\end{table}";
    let result = eval_table(source);
    assert!(matches!(result, Err(EvalError::DuplicateCommandInEnvironment { ref name, .. }) if name == "head"));
  }

  #[test]
  fn table_rejects_stray_text_in_head() {
    let source = r"\begin{table}\head{stray \row{A}}\row{B}\end{table}";
    let result = eval_table(source);
    assert!(matches!(result, Err(EvalError::UnexpectedContentInEnvironment { ref env, .. }) if env == "table"));
  }

  #[test]
  fn head_rejects_a_command_other_than_row() {
    // `\head` の中は共通の本体走査を通るので、許可外コマンドは \row と同じ診断になる
    let arena = Bump::new();
    let source = "\\begin{table}\\head{\\bold{x}}\\row{a}\\end{table}";
    let cst = test_support::parse_cst(source, &arena).unwrap();

    let result = evaluate_children_to_hir(source, cst);

    assert!(
      matches!(result, Err(EvalError::UnexpectedCommandInEnvironment { ref name, ref expected, .. })
        if name == "bold" && expected == "`\\row` inside `\\head`"),
      "{result:?}"
    );
  }

  #[test]
  fn table_captures_label() {
    let source = r"\begin{table}[label=tab:a]\row{A}\end{table}\begin{table}\row{B}\end{table}";
    let result = eval_table(source).unwrap();
    assert_eq!(result.len(), 2);
    let HirNodeKind::Table(first) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert_eq!(first.label.as_deref(), Some("tab:a"));
    let HirNodeKind::Table(second) = &result[1].kind else {
      panic!("Table が期待されます");
    };
    assert!(second.label.is_none());
  }

  #[test]
  fn index_in_footnote_in_head_cell_is_rejected() {
    // ヘッダのセルの `\index` の拒否を脚注本体が引き継ぐ
    let result = eval_table("\\begin{table}\n\\head{\\row{A\\footnote{x\\index{y}}}}\n\\row{B}\n\\end{table}\n");

    assert!(matches!(result, Err(EvalError::IndexNotAllowedHere { .. })), "{result:?}");
  }

  #[test]
  fn index_in_footnote_in_body_cell_is_accepted() {
    let result = eval_table("\\begin{table}\n\\row{A\\footnote{x\\index{y}}}\n\\end{table}\n");

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn table_breakable_false_is_captured() {
    let source = r"\begin{table}[breakable=false]\row{A & B}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert!(!table.breakable);
  }

  #[test]
  fn table_cell_content_is_trimmed() {
    let source = r"\begin{table}\row{  Alice   &   92  }\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert_eq!(row_texts(&table.rows), vec![vec!["Alice", "92"]]);
  }

  #[test]
  fn table_cell_preserves_inline_styles() {
    let source = r"\begin{table}\row{\bold{強調} & $x^{2}$}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert!(matches!(
      &table.rows[0].cells[0].content[0].kind,
      HirInlineKind::Styled {
        font: Typeface::SerifBold,
        ..
      }
    ));
    assert!(matches!(&table.rows[0].cells[1].content[0].kind, HirInlineKind::Math(_)));
  }

  #[test]
  fn table_empty_cell_is_allowed() {
    let source = r"\begin{table}\row{A & & C}\end{table}";
    let result = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &result[0].kind else {
      panic!("Table が期待されます");
    };
    assert_eq!(table.rows[0].cells.len(), 3);
    assert_eq!(table.rows[0].cells[1].content, []);
  }

  #[test]
  fn separator_inside_a_row_span_is_rejected() {
    for source in [
      r"\begin{table}\row{\cell[rowspan=2]{A} & B}\row[separator=rule]{ & C}\end{table}",
      r"\begin{table}\head{\row{\cell[rowspan=2]{H} & X}\row[separator=gap]{ & Y}}\row{1 & 2}\end{table}",
    ] {
      let result = eval_table(source);

      assert!(matches!(result, Err(EvalError::TableSeparatorInsideRowSpan { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn chained_row_spans_reject_a_separator_at_either_inner_boundary() {
    // A は行 0–1、B は行 1–2
    for separated in [1, 2] {
      let rows: Vec<String> = [
        r"\cell[rowspan=2]{A} & X",
        r" & \cell[rowspan=2]{B}",
        "Y & ",
      ]
      .iter()
      .enumerate()
      .map(|(i, cells)| {
        let option = if i == separated {
          "[separator=rule]"
        } else {
          ""
        };
        return format!(r"\row{option}{{{cells}}}");
      })
      .collect();
      let source = format!(r"\begin{{table}}{}\end{{table}}", rows.concat());

      let result = eval_table(&source);

      assert!(matches!(result, Err(EvalError::TableSeparatorInsideRowSpan { .. })), "{source}: {result:?}");
    }
  }

  #[test]
  fn separator_right_after_a_row_span_is_accepted() {
    let result =
      eval_table(r"\begin{table}\row{\cell[rowspan=2]{A} & B}\row{ & C}\row[separator=rule]{D & E}\end{table}");

    assert!(result.is_ok(), "{result:?}");
  }

  #[test]
  fn rule_below_of_a_merged_cell_is_judged_at_its_last_row() {
    let on_frame = eval_table(r"\begin{table}\row{\cell[rowspan=2, rule_below]{A} & B}\row{ & C}\end{table}");
    let with_separator = eval_table(
      r"\begin{table}\row{\cell[rowspan=2, rule_below]{A} & B}\row{ & C}\row[separator=gap]{D & E}\end{table}",
    );
    let inside = eval_table(r"\begin{table}\row{\cell[rowspan=2, rule_below]{A} & B}\row{ & C}\row{D & E}\end{table}");
    // 結合の内側の境界で、結合と重ならない列の部分罫
    let beside =
      eval_table(r"\begin{table}\row{\cell[rowspan=2]{A} & \cell[rule_below]{B}}\row{ & C}\row{D & E}\end{table}");

    assert!(matches!(on_frame, Err(EvalError::TableRuleBelowOnFrameBoundary { .. })), "{on_frame:?}");
    assert!(matches!(with_separator, Err(EvalError::TableRuleBelowWithSeparator { .. })), "{with_separator:?}");
    assert!(inside.is_ok(), "{inside:?}");
    assert!(beside.is_ok(), "{beside:?}");
  }

  #[test]
  fn table_parses_decimal_column() {
    let source = r"\begin{table}[columns=left decimal]\row{a & \num{1.5}}\end{table}";
    let nodes = eval_table(source).unwrap();
    let HirNodeKind::Table(table) = &nodes[0].kind else {
      panic!("表のはず");
    };

    assert_eq!(table.columns, &[ColumnAlign::Left, ColumnAlign::Decimal]);
  }

  #[test]
  fn decimal_column_accepts_value_cells() {
    // 空・\num・\qty・\color 1 段・末尾の脚注と索引
    for value in [
      "",
      r"\num{-1.5e3}",
      r"\qty{9.81}{m.s^{-2}}",
      r"\color[color=#cc0000]{\num{0.25}}",
      r"\num{2.5}\footnote{概数}",
      r"\color[color=#cc0000]{\num{7}}\index{七}\footnote{注}",
    ] {
      let source = format!("\\begin{{table}}[columns=decimal]\\row{{{value}}}\\end{{table}}");

      assert!(eval_table(&source).is_ok(), "{source}");
    }
  }

  #[test]
  fn decimal_column_rejects_other_value_cells() {
    for value in [
      "1.5",
      "abc",
      r"$\num{1.5}$",
      r"\unit{m}",
      r"\color[color=#cc0000]{\num{1}\footnote{注}}",
      r"\num{1} \footnote{注}",
      r"\num{1}x\footnote{注}",
      r"\num{1}\num{2}",
      r"\footnote{注}\num{1}",
      r"\footnote{注}",
    ] {
      let source = format!("\\begin{{table}}[columns=decimal]\\row{{{value}}}\\end{{table}}");

      assert!(matches!(eval_table(&source), Err(EvalError::TableDecimalCell { .. })), "{source}");
    }
  }

  #[test]
  fn decimal_value_cell_rejects_a_bold_number() {
    let source = r"\begin{table}[columns=decimal]\row{\bold{\num{1}}}\end{table}";

    assert!(matches!(eval_table(source), Err(EvalError::IneffectiveTypeface { .. })), "{source}");
  }

  #[test]
  fn decimal_column_skips_head_and_span_cells() {
    let source = r"\begin{table}[columns=left decimal decimal]
\head{\row{名前 & 値 (mm) & 誤差}}
\row{a & \cell[span=2]{合計は下} }
\row{\cell[span=2]{左から始まる} & \num{1}}
\end{table}";

    assert!(eval_table(source).is_ok());
  }

  #[test]
  fn decimal_column_accepts_row_span_values_and_covered_slots() {
    let source = r"\begin{table}[columns=decimal left]
\row{\cell[rowspan=2]{\num{1.5}} & a}
\row{ & b}
\end{table}";

    assert!(eval_table(source).is_ok());
  }

  #[test]
  fn decimal_cell_label_guides_bare_numbers_and_math() {
    let label = |value: &str| {
      let source = format!("\\begin{{table}}[columns=decimal]\\row{{{value}}}\\end{{table}}");
      let Err(EvalError::TableDecimalCell { label, .. }) = eval_table(&source) else {
        panic!("{source}");
      };
      return label;
    };

    assert!(label("1.5").contains(r"\num{…}"));
    assert!(label(r"1.5\footnote{x}").contains(r"\num{…}"), "脚注マークの前の裸の数字も案内する");
    assert!(label(r"$\num{1.5}$").contains('$'));
    assert!(label("abc").contains("value of a `decimal` column"));
  }
}
