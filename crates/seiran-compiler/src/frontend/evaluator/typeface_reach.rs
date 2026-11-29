//! 書体コマンドの引数に、その書体が届く要素があるかの判定
//!
//! 届くかは要素の種類だけで決め、style の値・フォント・数式用英数字の対応表は見ない。引数のどれか 1 つに届けば受理する。

use std::slice;

use crate::{
  document::{HirInline, HirInlineKind, HirMath, HirMathKind, MathDelimiter},
  frontend::evaluator::color_reach,
};

/// 届かない字が数値・単位・量だけのときのラベル
const QUANTITY: &str = "the typeface does not reach here, because the typeface of numbers, units and quantities is set by `[quantity].typeface`";
/// 届かない字が内側の書体コマンドだけのときのラベル
const NESTED: &str = "the typeface does not reach here, because an inner typeface command overrides it";
/// 引数に字が無いときのラベル
const EMPTY: &str = "the argument has no characters";
/// 上のどれでもないときのラベル
const OTHER: &str = "the argument has no character for this typeface to apply to";

/// 本文の 12 装飾の引数 `children` に書体が届く要素が無ければ、違反のラベルの文言を返す（`None` は受理）
pub(in crate::frontend) fn typeface_violation(children: &[HirInline]) -> Option<&'static str> {
  let mut leaves = Vec::new();
  push_leaves(children, &mut leaves);
  if leaves.iter().any(|leaf| return is_reached(leaf)) {
    return None;
  }
  return Some(label(
    &leaves,
    |leaf| {
      return matches!(leaf.kind, HirInlineKind::Number(_) | HirInlineKind::Unit(_) | HirInlineKind::Quantity { .. });
    },
    |leaf| return matches!(leaf.kind, HirInlineKind::Styled { .. }),
  ));
}

/// 書体の届き方を決める葉を集める
///
/// 外側の書体を中身へそのまま渡す容器（`\color`・リンクの表示・脚注の本文）は開き、字を持たない要素（空白だけの文字列・
/// `\index`・`\noindent`・`\\`）は集めない。脚注のマークは外側の書体を継がないので、脚注は本文だけを見る。本文から葉が
/// 出ない脚注は、見えるマークを持つので脚注そのものを届かない葉にする（引数が空とは言えない）。
fn push_leaves<'a>(children: &'a [HirInline], out: &mut Vec<&'a HirInline>) {
  for inline in children {
    match &inline.kind {
      HirInlineKind::Colored { children, .. } | HirInlineKind::Link { children, .. } => push_leaves(children, out),
      HirInlineKind::Footnote { body } => {
        let before = out.len();
        push_leaves(body, out);
        if out.len() == before {
          out.push(inline);
        }
      },
      HirInlineKind::Text(text) if text.trim().is_empty() => {},
      HirInlineKind::LineBreak | HirInlineKind::NoIndent | HirInlineKind::Index { .. } => {},
      HirInlineKind::Text(_)
      | HirInlineKind::Styled { .. }
      | HirInlineKind::Code(_)
      | HirInlineKind::Math(_)
      | HirInlineKind::Symbol(_)
      | HirInlineKind::Number(_)
      | HirInlineKind::Unit(_)
      | HirInlineKind::Quantity { .. }
      | HirInlineKind::Ref { .. }
      | HirInlineKind::RefList { .. }
      | HirInlineKind::RefRange { .. }
      | HirInlineKind::Cite { .. } => out.push(inline),
    }
  }
  return;
}

/// 葉に外側の書体が届くか
///
/// 数値・単位・量は `[quantity].typeface`、`\code` は等幅、インライン数式は数式フォント、内側の装飾は自分の書体で組み、
/// 葉になった脚注はマークだけで、マークは書体を継がないので届かない。参照・引用の表示は外側の書体で組む（引用の書体を CSL が
/// 決めても、style の値は見ないので届く側に数える）。
fn is_reached(leaf: &HirInline) -> bool {
  return match &leaf.kind {
    HirInlineKind::Text(_)
    | HirInlineKind::Symbol(_)
    | HirInlineKind::Ref { .. }
    | HirInlineKind::RefList { .. }
    | HirInlineKind::RefRange { .. }
    | HirInlineKind::Cite { .. } => true,
    HirInlineKind::Styled { .. }
    | HirInlineKind::Code(_)
    | HirInlineKind::Math(_)
    | HirInlineKind::Number(_)
    | HirInlineKind::Unit(_)
    | HirInlineKind::Quantity { .. }
    | HirInlineKind::Footnote { .. } => false,
    HirInlineKind::Colored { .. }
    | HirInlineKind::Link { .. }
    | HirInlineKind::LineBreak
    | HirInlineKind::NoIndent
    | HirInlineKind::Index { .. } => {
      unreachable!("push_leaves opens `\\color` and links and does not collect elements without glyphs as leaves")
    },
  };
}

/// 数式の字体コマンドの引数 `children` に字体が届く要素が無ければ、違反のラベルの文言を返す（`None` は受理）
pub(in crate::frontend) fn math_typeface_violation(children: &[HirMath]) -> Option<&'static str> {
  let mut leaves = Vec::new();
  push_math_leaves(children, &mut leaves);
  if leaves.iter().any(|leaf| return is_math_reached(leaf)) {
    return None;
  }
  return Some(label(
    &leaves,
    |leaf| return matches!(leaf.kind, HirMathKind::Number(_) | HirMathKind::Unit(_) | HirMathKind::Quantity { .. }),
    |leaf| return matches!(leaf.kind, HirMathKind::Styled { .. }),
  ));
}

/// 字体の届き方を決める数式の葉を集める
///
/// 字体を中身へ透過させる構造（グループ・上付き下付き・分数・二項係数・根号・アクセント・伸縮括弧・上下線・行列・場合分け）は
/// 開く。括弧・根号・アクセントの記号は字体コマンドの対象ではないので葉にならないが、中身から葉が出ないときは、中身によらず
/// 描く記号（[`color_reach::structure_draws_symbol`]）を持つ構造そのものを届かない葉にする（引数が空とは言えない）。字を
/// 持たない要素（明示アキ・空白だけの字・空白だけの文章）は集めない。
fn push_math_leaves<'a>(children: &'a [HirMath], out: &mut Vec<&'a HirMath>) {
  for node in children {
    match &node.kind {
      HirMathKind::Group(children) => push_structure_leaves(node, out, |out| push_math_leaves(children, out)),
      HirMathKind::Superscript(inner)
      | HirMathKind::Subscript(inner)
      | HirMathKind::Accent { base: inner, .. }
      | HirMathKind::Bar { body: inner, .. } => {
        push_structure_leaves(node, out, |out| push_math_leaves(slice::from_ref(inner), out));
      },
      HirMathKind::Frac {
        numer: first,
        denom: second,
      }
      | HirMathKind::Binom {
        top: first,
        bottom: second,
      } => push_structure_leaves(node, out, |out| {
        push_math_leaves(slice::from_ref(first), out);
        push_math_leaves(slice::from_ref(second), out);
      }),
      HirMathKind::Sqrt { index, radicand } => push_structure_leaves(node, out, |out| {
        if let Some(index) = index {
          push_math_leaves(slice::from_ref(index), out);
        }
        push_math_leaves(slice::from_ref(radicand), out);
      }),
      HirMathKind::Fenced { segments, .. } => push_structure_leaves(node, out, |out| {
        for segment in segments {
          push_math_leaves(segment, out);
        }
      }),
      HirMathKind::Matrix { rows, .. } | HirMathKind::Cases { rows } => push_structure_leaves(node, out, |out| {
        for cell in rows.iter().flatten() {
          push_math_leaves(cell, out);
        }
      }),
      HirMathKind::Text(text) | HirMathKind::Prose(text) if text.trim().is_empty() => {},
      HirMathKind::Space(_) => {},
      HirMathKind::Text(_)
      | HirMathKind::Prose(_)
      | HirMathKind::Symbol { .. }
      | HirMathKind::OperatorName { .. }
      | HirMathKind::Number(_)
      | HirMathKind::Unit(_)
      | HirMathKind::Quantity { .. }
      | HirMathKind::Styled { .. } => out.push(node),
    }
  }
  return;
}

/// 構造 `node` の中身を `push_children` で集め、中身から葉が出ず、構造が中身によらず記号を描くなら構造そのものを葉にする
fn push_structure_leaves<'a>(
  node: &'a HirMath,
  out: &mut Vec<&'a HirMath>,
  push_children: impl FnOnce(&mut Vec<&'a HirMath>),
) {
  let before = out.len();
  push_children(out);
  if out.len() == before && color_reach::structure_draws_symbol(&node.kind) {
    out.push(node);
  }
  return;
}

/// 数式の葉に外側の字体が届くか
///
/// 演算子名は関数名という語、`\text` は数式の字ではない文章、数値・単位・量は `[quantity].typeface`、内側の字体コマンドは
/// 自分の字体で組むので届かない。写す先の無い字（`+` 等）も種類としては字なので届く側に数える。
fn is_math_reached(leaf: &HirMath) -> bool {
  return match &leaf.kind {
    HirMathKind::Text(_) | HirMathKind::Symbol { .. } => true,
    HirMathKind::Space(_)
    | HirMathKind::Group(_)
    | HirMathKind::Superscript(_)
    | HirMathKind::Subscript(_)
    | HirMathKind::Frac { .. }
    | HirMathKind::Bar { .. }
    | HirMathKind::Matrix {
      delimiter: MathDelimiter::None,
      ..
    } => {
      unreachable!(
        "push_math_leaves opens structures, collects only those that draw a symbol regardless of their content, and does not collect elements without glyphs as leaves"
      )
    },
    HirMathKind::Prose(_)
    | HirMathKind::OperatorName { .. }
    | HirMathKind::Number(_)
    | HirMathKind::Unit(_)
    | HirMathKind::Quantity { .. }
    | HirMathKind::Styled { .. }
    | HirMathKind::Binom { .. }
    | HirMathKind::Sqrt { .. }
    | HirMathKind::Accent { .. }
    | HirMathKind::Fenced { .. }
    | HirMathKind::Matrix { .. }
    | HirMathKind::Cases { .. } => false,
  };
}

/// 書体が届かない葉 `leaves` からラベルの文言を選ぶ
fn label<T>(leaves: &[T], is_quantity: impl Fn(&T) -> bool, is_nested: impl Fn(&T) -> bool) -> &'static str {
  if leaves.is_empty() {
    return EMPTY;
  }
  if leaves.iter().all(is_quantity) {
    return QUANTITY;
  }
  if leaves.iter().all(is_nested) {
    return NESTED;
  }
  return OTHER;
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::frontend::evaluator::{EvalError, test_support};

  #[test]
  fn text_typeface_rejects_arguments_it_cannot_reach() {
    for (source, label) in [
      (r"\bold{\num{1}}", QUANTITY),
      (r"\bold{ \num{1} }", QUANTITY),
      (r"\bold{\num{1} \unit{m}}", QUANTITY),
      (r"\bold{\num{1} \num{2}}", QUANTITY),
      (r"\bold{\color[color=#ff0000]{\num{1}}}", QUANTITY),
      (r"\bold{\color[color=#ff0000]{\qty{1}{m}}}", QUANTITY),
      (r"\bold{\href{u}{\num{1}}}", QUANTITY),
      (r"\bold{\footnote{\num{1}}}", QUANTITY),
      (r"\bold{\italic{x}}", NESTED),
      (r"\bold{}", EMPTY),
      (r"\bold{ }", EMPTY),
      (r"\bold{\\}", EMPTY),
      (r"\bold{\index{x}}", EMPTY),
      (r"\bold{$x$}", OTHER),
      (r"\bold{\code{x}}", OTHER),
      (r"\bold{\num{1}$x$}", OTHER),
      (r"\bold{\footnote{}}", OTHER),
      ("\\section{\\bold{\\num{1}}}", QUANTITY),
    ] {
      let result = test_support::evaluate_document(source);

      assert!(
        matches!(&result, Err(EvalError::IneffectiveTypeface { name, label: found, .. }) if name == r"\bold" && found == label),
        "{source}: {result:?}"
      );
    }
  }

  #[test]
  fn nested_typefaces_without_a_reached_element_are_rejected() {
    // 内側も外側も届かない。どちらの診断が出るかは固定しない
    let source = r"\bold{\sans{\num{1}}}";

    let result = test_support::evaluate_document(source);

    assert!(matches!(result, Err(EvalError::IneffectiveTypeface { .. })), "{source}: {result:?}");
  }

  #[test]
  fn text_typeface_accepts_arguments_with_a_reached_element() {
    for source in [
      r"\bold{長さ \num{1}}",
      r"\bold{a \italic{x}}",
      r"\bold{\footnote{注}}",
      r"\bold{\href{u}{x}}",
      r"\bold{\color[color=#ff0000]{x}}",
      r"\bold{\ref{a}}",
      r"\bold{\cite{a}}",
      r"\bold{\alpha}",
      r"\serif{x}",
    ] {
      let result = test_support::evaluate_document(source);

      assert!(result.is_ok(), "{source}: {result:?}");
    }
  }

  #[test]
  fn math_typeface_rejects_arguments_it_cannot_reach() {
    for (source, label) in [
      (r"$\mathbold{\num{1}}$", QUANTITY),
      (r"$\mathbold{\frac{\num{1}}{\num{2}}}$", QUANTITY),
      (r"$\mathbold{\mathitalic{x}}$", NESTED),
      (r"$\mathbold{}$", EMPTY),
      (r"$\mathbold{{}}$", EMPTY),
      (r"$\mathbold{ }$", EMPTY),
      (r"$\mathbold{\thinspace}$", EMPTY),
      (r"$\mathbold{\text{ }}$", EMPTY),
      (r"$\mathbold{\sin}$", OTHER),
      (r"$\mathbold{\text{if}}$", OTHER),
      (r"$\mathbold{\sqrt{}}$", OTHER),
      (r"$\mathbold{\paren{}}$", OTHER),
      (r"$\mathbold{\frac{}{}}$", EMPTY),
      (r"$\mathbold{\overline{}}$", EMPTY),
      (r"$\mathbold{\begin{matrix}\end{matrix}}$", EMPTY),
      (r"$\mathbold{\frac{\quad}{\quad}}$", EMPTY),
      (r"$\mathbold{\overline{\num{1}}}$", QUANTITY),
      (r"$\mathbold{\begin{matrix}[delimiter=paren]\end{matrix}}$", OTHER),
      (r"$\mathbold{\frac{\sqrt{}}{}}$", OTHER),
      (r"$\mathbold{\hat{}}$", OTHER),
      (r"$\mathbold{\binom{}{}}$", OTHER),
      (r"$\mathbold{\begin{cases}\end{cases}}$", OTHER),
      // 字の無い構造は葉にならないので、隣の要素の label を弱めない
      (r"$\mathbold{\frac{}{}\num{1}}$", QUANTITY),
      (r"$\mathbold{\frac{}{}\mathitalic{x}}$", NESTED),
      ("\\begin{equation}\n\\mathbold{\\num{1}}\n\\end{equation}", QUANTITY),
    ] {
      let result = test_support::evaluate_document(source);

      assert!(
        matches!(&result, Err(EvalError::IneffectiveTypeface { name, label: found, .. }) if name == r"\mathbold" && found == label),
        "{source}: {result:?}"
      );
    }
  }

  #[test]
  fn math_typeface_accepts_arguments_with_a_reached_element() {
    for source in [
      r"$\mathbold{x^{\num{2}}}$",
      r"$\mathbold{\sin x}$",
      r"$\mathbold{x\text{ if }y}$",
      r"$\mathbold{+}$",
      r"$\mathitalic{x}$",
      r"$\mathbold{\sqrt{x}}$",
      r"$\mathbold{\paren{x}}$",
      r"$\mathbold{\hat{x}}$",
    ] {
      let result = test_support::evaluate_document(source);

      assert!(result.is_ok(), "{source}: {result:?}");
    }
  }
}
