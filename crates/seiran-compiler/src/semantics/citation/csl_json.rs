//! [`Reference`] から hayagriva の CSL-JSON 担体への変換アダプタ。
//!
//! serde だけでは `Item` 化できない 3 点を吸収する:
//! - `Option::None` 由来の `null` は `Item` の `Value` に変種が無いので除去する。
//! - 非整数の数値は `Value::Number`(i64) に嵌らないので文字列化する（CSL の number 変数は文字列可）。
//! - `Item` は cite id をマップ内の `"id"` キーから読むため、keyed-table のキーを注入する。

use hayagriva::citationberg::json::Item;
use serde_json::{Map, Value};

use crate::semantics::citation::Reference;

/// `Reference` を CSL-JSON 担体 `Item` に変換する。
///
/// `id` は参照定義のキー（`references` マップのキー）で、hayagriva の cite key となる。
///
/// 変換は失敗せず、読込が受理した値を落とさない。読込が受理した値はすべて `Item` の `Value`
/// に嵌る: 文字列は `String`、整数は `Number`（i64 を超え u64 に収まる整数は読込で桁を保った文字列として
/// 受ける。u64 を超える整数と i64 の下限未満の整数は `serde_json` が f64 として渡すので、非整数と同じく丸めた
/// 数の文字列になる）、
/// 非整数は文字列化（読込が有限値だけを受理するので、`serde_json` が `null` にして未指定と区別できなく
/// なることは無い）、著者名は `Names`、日付は読込時に担体と同じ `i16` の範囲へ確定させた `Date`。
///
/// # Panics
///
/// 読込の受理集合と `Item` の受理集合が食い違ったとき（読込検査の漏れ。上の対応が保証する）。
pub(super) fn to_item(id: &str, reference: &Reference) -> Item {
  let value = serde_json::to_value(reference).expect(
    "`Reference`'s Serialize emits only string-keyed maps and finite values (a non-integer numeric \
     variable goes through `FiniteFloat`), so JSON conversion cannot fail",
  );
  let Value::Object(map) = value else {
    unreachable!("`Reference` is a struct, so serde always converts it to a JSON object")
  };
  let mut object = sanitize_object(map);
  object.insert("id".to_string(), Value::String(id.to_string()));
  return serde_json::from_value(Value::Object(object)).expect(
    "a value accepted by loading fits the Value of an Item (guaranteed by the Deserialize of \
             references and sanitize_value)",
  );
}

/// CSL-JSON オブジェクトを `Item` 化できる形に整える（再帰）。
fn sanitize_object(map: Map<String, Value>) -> Map<String, Value> {
  let mut out = Map::new();
  for (key, value) in map {
    if value.is_null() {
      continue;
    }
    out.insert(key, sanitize_value(value));
  }
  return out;
}

/// CSL-JSON 値を `Item` の `Value`（String / Number(i64) / Names / Date）に嵌る形へ正規化する（再帰）。
fn sanitize_value(value: Value) -> Value {
  return match value {
    Value::Object(map) => Value::Object(sanitize_object(map)),
    Value::Array(items) => Value::Array(items.into_iter().map(sanitize_value).collect()),
    Value::Number(n) => {
      if n.is_f64() {
        Value::String(n.to_string())
      } else {
        Value::Number(n)
      }
    },
    // 文字列・真偽値はそのまま `Item` の `Value` に嵌る。`null` は `sanitize_object` が
    // 既に落としているが、配列要素としては残りうるのでそのまま通す。
    other @ (Value::String(_) | Value::Bool(_) | Value::Null) => other,
  };
}

#[cfg(test)]
mod tests {
  use std::io::Write;

  use hayagriva::citationberg::{
    json::{FixedDateRange, Value},
    taxonomy::Season,
  };

  use super::{sanitize_value, to_item};
  use crate::{
    project::{FilesystemProjectSource, ProjectPath},
    semantics::{References, load_references, test_support::sample_references},
  };

  #[test]
  fn sanitize_value_normalizes_every_json_variant() {
    let input = serde_json::json!({
      "integer": 2014,
      "float": 1.5,
      "text": "タイトル",
      "flag": true,
      "nested": { "float": 0.5, "absent": null },
      "list": [2.5, 3, "x", null],
    });
    let output = sanitize_value(input);
    // object のキーに付いた null だけが落ちる（array の null は要素位置を保つため残る）
    assert_eq!(
      output,
      serde_json::json!({
        "integer": 2014,
        "float": "1.5",
        "text": "タイトル",
        "flag": true,
        "nested": { "float": "0.5" },
        "list": ["2.5", 3, "x", null],
      })
    );
  }

  /// TOML 文字列を一時ファイル経由で `References` に読み込むヘルパ。
  fn references_from_toml(toml: &str) -> References {
    let source = FilesystemProjectSource;
    let mut file = tempfile::Builder::new().suffix(".toml").tempfile().expect("一時ファイルを作成できるはず");
    file.write_all(toml.as_bytes()).expect("一時ファイルへ書き込めるはず");
    return load_references(&source, Some(&ProjectPath::new(file.path()))).expect("references を読み込めるはず");
  }

  #[test]
  fn to_item_maps_id_type_title_author() {
    let references = sample_references();
    let reference = references.get("kwan2014").expect("book エントリがあるはず");

    let item = to_item("kwan2014", reference);

    assert_eq!(item.id().as_deref(), Some("kwan2014"), "id は keyed-table のキー");
    assert_eq!(item.type_().as_deref(), Some("book"));
    assert_eq!(item.0.get("title").and_then(Value::to_str).as_deref(), Some("Crazy Rich Asians"));
    assert!(matches!(item.0.get("author"), Some(Value::Names(_))), "著者は Names として保持");
  }

  #[test]
  fn to_item_carries_date_parts_season_and_circa() {
    let references = references_from_toml(
      "[r1]\n\
       type = \"book\"\n\
       [r1.issued]\n\
       date-parts = [[2014]]\n\
       season = 2\n\
       circa = true\n",
    );
    let reference = references.get("r1").expect("r1 があるはず");

    let item = to_item("r1", reference);

    let Some(Value::Date(date)) = item.0.get("issued") else {
      panic!("issued は Date として載るはず: {:?}", item.0.get("issued"));
    };
    assert!(date.is_approx(), "circa が整形器まで届くはず");
    let fixed = FixedDateRange::try_from(date.clone()).expect("単一日付なので FixedDateRange になるはず");
    assert_eq!(fixed.start.year, 2014);
    assert_eq!(fixed.start.month, None);
    assert_eq!(fixed.start.season, Some(Season::Summer), "season = 2 は夏として整形器まで届くはず");
  }

  #[test]
  fn to_item_maps_each_season_number_to_formatter_season() {
    for (number, expected) in [
      (1, Season::Spring),
      (2, Season::Summer),
      (3, Season::Autumn),
      (4, Season::Winter),
    ] {
      let references = references_from_toml(&format!(
        "[r1]\n\
         type = \"book\"\n\
         [r1.issued]\n\
         date-parts = [[2014]]\n\
         season = {number}\n"
      ));
      let reference = references.get("r1").expect("r1 があるはず");

      let item = to_item("r1", reference);

      let Some(Value::Date(date)) = item.0.get("issued") else {
        panic!("issued は Date として載るはず: {:?}", item.0.get("issued"));
      };
      let fixed = FixedDateRange::try_from(date.clone()).expect("単一日付なので FixedDateRange になるはず");
      assert_eq!(fixed.start.season, Some(expected), "season = {number}");
    }
  }

  #[test]
  fn to_item_accepts_years_at_i16_bounds() {
    // 読込が受理した年は必ず整形器の担体へ変換できる（読込と整形の受理集合を一致させる）
    for (date_parts, expected_year) in [("[[-32768]]", -32768i16), ("[[32767, 12, 31]]", 32767i16)] {
      let references = references_from_toml(&format!(
        "[r1]\n\
         type = \"book\"\n\
         [r1.issued]\n\
         date-parts = {date_parts}\n"
      ));
      let reference = references.get("r1").expect("r1 があるはず");

      let item = to_item("r1", reference);

      let Some(Value::Date(date)) = item.0.get("issued") else {
        panic!("issued は Date として載るはず: {:?}", item.0.get("issued"));
      };
      let fixed = FixedDateRange::try_from(date.clone()).expect("単一日付なので FixedDateRange になるはず");
      assert_eq!(fixed.start.year, expected_year, "{date_parts}");
    }
  }

  #[test]
  fn to_item_converts_every_field_kind() {
    // 読込が受理する値の種類（文字列・整数・非整数・範囲外の整数・個人名・組織名・日付）がすべて
    // `Item` の `Value` に嵌ることを固定する。`to_item` が失敗しない根拠
    let source = FilesystemProjectSource;
    let mut file = tempfile::Builder::new().suffix(".json").tempfile().expect("一時ファイルを作成できるはず");
    file
      .write_all(
        br#"{"r1": {
          "type": "book",
          "title": "T",
          "volume": 3,
          "edition": 2.5,
          "number": 18446744073709551615,
          "page": "10-20",
          "author": [
            {"family": "Doe", "given": "J", "dropping-particle": "de", "non-dropping-particle": "van", "suffix": "Jr."},
            {"literal": "ACME"}
          ],
          "editor": [],
          "issued": {"date-parts": [[-32768, 12, 31]], "circa": true},
          "accessed": {"date-parts": [[2024]], "season": 4}
        }}"#,
      )
      .expect("一時ファイルへ書き込めるはず");
    let references =
      load_references(&source, Some(&ProjectPath::new(file.path()))).expect("references を読み込めるはず");
    let reference = references.get("r1").expect("r1 があるはず");

    let item = to_item("r1", reference);

    assert_eq!(item.0.get("volume"), Some(&Value::Number(3)));
    assert_eq!(item.0.get("edition").and_then(Value::to_str).as_deref(), Some("2.5"));
    assert_eq!(
      item.0.get("number").and_then(Value::to_str).as_deref(),
      Some("18446744073709551615"),
      "i64 を超える整数は桁を落とさず文字列として渡る"
    );
    assert!(matches!(item.0.get("author"), Some(Value::Names(names)) if names.len() == 2));
    assert!(matches!(item.0.get("editor"), Some(Value::Names(names)) if names.is_empty()));
    assert!(matches!(item.0.get("issued"), Some(Value::Date(_))));
    assert!(matches!(item.0.get("accessed"), Some(Value::Date(_))));
  }
}
