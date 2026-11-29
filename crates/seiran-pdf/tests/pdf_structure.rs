//! PDF 構造の golden スナップショット回帰テスト
//!
//! 独立した reader（`lopdf`）で PDF を読み返し、決定的な構造情報だけを insta のスナップショット
//! `tests/golden_pdf_structure/<fixture>.snap` と比較する。
//!
//! 入力は `crates/seiran-compiler/tests/config/` の fixture で、
//! `seiran_compiler::compile` → [`seiran_pdf::render`] という本番の経路をそのまま通す。

use std::{
  collections::{BTreeMap, BTreeSet},
  ffi::OsStr,
  fs,
  io::Cursor,
  path::{Path, PathBuf},
};

use image::{DynamicImage, Rgb, RgbImage};
use insta::{Settings, assert_snapshot, glob};
use lopdf::{Document, Encoding, Object, content::Content};
use seiran_compiler::{FilesystemProjectSource, ProjectPath};
use seiran_pdf::PdfRenderError;
use tempfile::TempDir;

/// PDF 構造 golden と比較する `tests/text/` 直下の fixture。
const PDF_STRUCTURE_FIXTURES: &[&str] = &["text", "hyperref", "figure", "font_fallback", "svg_text"];

/// `font_fallback` の `serif` の 2 つ目の候補（fixture の `sans_serif` と同じ Noto Sans）。`serif_bold` の見出しの前に置く
const FALLBACK_SERIF_CANDIDATE: &str = r#"[[font_configs.serif]]
direction = "left-to-right"
font_path = "vendor/fonts/NotoSans[wdth,wght].ttf"
script = "latn"
variation_axes = [
  { name = "wdth", value = 100.0 },
  { name = "wght", value = 400.0 },
]

[[font_configs.serif_bold]]"#;

/// `font_fallback` の `japanese_serif` の先頭の候補（fixture の `japanese_monospace` と同じ Source Han Code JP）。既存の
/// Noto Serif JP の見出しの前に置き、Noto Serif JP を 2 つ目の候補にする
const FALLBACK_JAPANESE_SERIF_PRIMARY: &str = r#"[[font_configs.japanese_serif]]
direction = "left-to-right"
font_index = 0
font_path = "vendor/fonts/SourceHanCodeJP.ttc"

[[font_configs.japanese_serif]]"#;

/// ワークスペースルートを返す。
fn workspace_root() -> PathBuf {
  return Path::new(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(2)
    .expect("crates/seiran-pdf の 2 階層上がワークスペースルート")
    .to_path_buf();
}

/// 指定キーで始まる行を差し替える。
fn replace_line(text: &str, key: &str, replacement: &str) -> String {
  let mut out = String::with_capacity(text.len() + replacement.len());
  let mut replaced = false;
  for line in text.lines() {
    if line.starts_with(key) {
      out.push_str(replacement);
      replaced = true;
    } else {
      out.push_str(line);
    }
    out.push('\n');
  }
  assert!(replaced, "fixture に {key} で始まる行があるはず");
  return out;
}

/// fixture の config / style を一時ディレクトリへ写し、入力ソースと背景色だけ差し替える。
///
/// 差し替えは行単位で、他のキーの表記・並びは動かさない。
/// 戻り値は `compile` に渡す config.toml のパス（`TempDir` は呼び出し側が生存させる）。
fn write_fixture_project(dir: &TempDir, name: &str, background: Option<&str>) -> ProjectPath {
  let fixture_dir = workspace_root().join("crates/seiran-compiler/tests/config");
  let style_text = fs::read_to_string(fixture_dir.join("style.toml")).expect("fixture style.toml を読めるはず");
  let style_text = match background {
    Some(color) => format!("background_color = \"{color}\"\n{style_text}"),
    None => style_text,
  };
  let style_path = dir.path().join("style.toml");
  fs::write(&style_path, style_text).expect("style.toml の書き出し");

  let config_text = fs::read_to_string(fixture_dir.join("config.toml")).expect("fixture config.toml を読めるはず");
  let config_text = replace_line(&config_text, "sources = ", &format!("sources = [\"tests/text/{name}.sei\"]"));
  let config_text = replace_line(&config_text, "style_path = ", &format!("style_path = \"{}\"", style_path.display()));
  // 代替の候補の fixture は、レイアウトの golden（`compiler::test_support` の `font_fallback`）と同じ候補の構成にする
  let config_text = if name == "font_fallback" {
    let with_serif = replace_line(&config_text, "[[font_configs.serif_bold]]", FALLBACK_SERIF_CANDIDATE);
    replace_line(&with_serif, "[[font_configs.japanese_serif]]", FALLBACK_JAPANESE_SERIF_PRIMARY)
  } else {
    config_text
  };
  let config_path = dir.path().join("config.toml");
  fs::write(&config_path, config_text).expect("config.toml の書き出し");

  return ProjectPath::new(&config_path);
}

/// 指定入力を本番の経路（`compile` → `render`）でフルビルドし、PDF バイト列を返す。
fn build_pdf_bytes(name: &str) -> Vec<u8> { return build_pdf_bytes_with_background(name, None); }

/// 背景色の差分を style へ適用して PDF を生成する。
fn build_pdf_bytes_with_background(name: &str, background: Option<&str>) -> Vec<u8> {
  let dir = TempDir::new().expect("一時ディレクトリを作成できるはず");
  let config_path = write_fixture_project(&dir, name, background);
  return render_project(&config_path, name);
}

/// 本文 `body` 1 本を全フォント種別の書字方向 `direction` で組み、PDF を生成する。
fn build_pdf_bytes_from_body(body: &str, direction: &str) -> Vec<u8> {
  let dir = TempDir::new().expect("一時ディレクトリを作成できるはず");
  let config_path = write_body_project(&dir, body, direction);
  return render_project(&config_path, body);
}

/// 本番の経路（`compile` → `render`）でフルビルドし、PDF バイト列を返す。`label` は失敗時の表示用。
fn render_project(config_path: &ProjectPath, label: &str) -> Vec<u8> {
  assert!(
    workspace_root().join("vendor/fonts").is_dir(),
    "テスト資産 vendor/ が未取得です。tools/fetch-test-assets.sh を実行してください"
  );
  #[expect(
    clippy::panic,
    reason = "失敗時に読みたいのは miette の整形出力（`into_report`）で、`expect` の Debug では代替できない"
  )]
  let compilation = seiran_compiler::compile(&FilesystemProjectSource, config_path, &workspace_root())
    .unwrap_or_else(|failure| panic!("{label:?} の compile は成功するはず: {:?}", failure.into_report()));
  return seiran_pdf::render(&compilation.publication).expect("PDF の描画");
}

/// fixture の config / style を使い、本文を `body` 1 本に、全フォント種別の書字方向を `direction` に差し替える。
///
/// 戻り値は `compile` に渡す config.toml のパス（`TempDir` は呼び出し側が生存させる）。
fn write_body_project(dir: &TempDir, body: &str, direction: &str) -> ProjectPath {
  let fixture_dir = workspace_root().join("crates/seiran-compiler/tests/config");
  let source_path = dir.path().join("body.sei");
  fs::write(&source_path, body).expect("本文の書き出し");

  let config_text = fs::read_to_string(fixture_dir.join("config.toml")).expect("fixture config.toml を読めるはず");
  let config_text = replace_line(&config_text, "sources = ", &format!("sources = [\"{}\"]", source_path.display()));
  let config_text = replace_line(
    &config_text,
    "style_path = ",
    &format!("style_path = \"{}\"", fixture_dir.join("style.toml").display()),
  );
  let config_text = replace_line(&config_text, "direction = ", &format!("direction = \"{direction}\""));
  let config_path = dir.path().join("config.toml");
  fs::write(&config_path, config_text).expect("config.toml の書き出し");

  return ProjectPath::new(&config_path);
}

/// `ActualText` を尊重してページ `page_number`（1 始まり）の文字列を取り出す。
///
/// `ActualText` の marked content（`/Span <</ActualText ...>> BDC` … `EMC`）の内側はグリフの `ToUnicode` を使わず
/// `ActualText` を採る — `ActualText` に対応したビューアがコピーする文字列に相当する。krilla は複数グリフの
/// クラスタを `ActualText` で包み、`ToUnicode` にはクラスタ先頭のグリフだけを載せる。
fn extract_text_honoring_actual_text(document: &Document, page_number: u32) -> String {
  let pages = document.get_pages();
  let page_id = *pages.get(&page_number).expect("指定したページがあるはず");
  let encodings: BTreeMap<Vec<u8>, Encoding<'_>> = document
    .get_page_fonts(page_id)
    .expect("ページのフォント辞書を読めるはず")
    .into_iter()
    .map(|(name, font)| {
      return (name, font.get_font_encoding(document).expect("フォントのエンコーディングを読めるはず"));
    })
    .collect();
  let content = Content::decode(&document.get_page_content(page_id)).expect("content stream のデコード");

  let mut text = String::new();
  let mut encoding = None;
  // 開いている marked content ごとに、ActualText を持つかを積む
  let mut marked_content: Vec<bool> = Vec::new();
  for operation in &content.operations {
    let in_actual_text = marked_content.contains(&true);
    match operation.operator.as_str() {
      "BDC" => {
        let actual_text = operation
          .operands
          .get(1)
          .and_then(|properties| return properties.as_dict().ok())
          .and_then(|properties| return properties.get(b"ActualText").ok());
        if let Some(actual_text) = actual_text
          && !in_actual_text
        {
          text.push_str(&lopdf::decode_text_string(actual_text).expect("ActualText はテキスト文字列のはず"));
        }
        marked_content.push(actual_text.is_some());
      },
      "BMC" => marked_content.push(false),
      "EMC" => {
        marked_content.pop();
      },
      "Tf" => {
        let name = operation.operands[0].as_name().expect("Tf の第 1 オペランドはフォント名");
        encoding = encodings.get(name);
      },
      "Tj" | "TJ" if !in_actual_text => {
        let encoding = encoding.expect("Tj / TJ の前に Tf があるはず");
        let strings: Vec<&Object> = if operation.operator == "Tj" {
          operation.operands.iter().collect()
        } else {
          operation.operands[0].as_array().expect("TJ のオペランドは配列").iter().collect()
        };
        for string in strings {
          if let Object::String(bytes, _) = string {
            text.push_str(&Document::decode_text(encoding, bytes).expect("ToUnicode でデコードできるはず"));
          }
        }
      },
      _ => {},
    }
  }
  return text;
}

/// 空白を除いた文字を並べ替えて返す（文字の多重集合。表示順は書字方向で変わるので比べない）
fn sorted_non_whitespace_chars(text: &str) -> Vec<char> {
  let mut chars: Vec<char> = text.chars().filter(|character| return !character.is_whitespace()).collect();
  chars.sort_unstable();
  return chars;
}

/// 辞書オブジェクトの `/Type` または `/Subtype` を照合する。
///
/// Stream の辞書部分も対象にする。
fn dict_name_is(object: &Object, key: &[u8], expected: &[u8]) -> bool {
  let dict = object.as_dict().ok().or_else(|| return object.as_stream().ok().map(|stream| return &stream.dict));
  return dict
    .and_then(|dict| return dict.get(key).ok())
    .and_then(|value| return value.as_name().ok())
    .is_some_and(|name| return name == expected);
}

/// PDF バイト列から独立 reader（`lopdf`）で読み取れる構造的事実
struct PdfStructureFacts {
  /// ページ数
  page_count: usize,
  /// 埋め込みフォント数
  embedded_font_count: usize,
  /// リンク注釈数
  link_annotation_count: usize,
  /// しおり（アウトライン）の有無
  has_outline: bool,
  /// 画像 `XObject` 数（`/Subtype /Image`）。SVG はベクタパスとして展開され数に入らない場合がある。
  image_xobject_count: usize,
  /// Form `XObject` 数（`/Subtype /Form`）。埋め込んだ PDF のページは 1 ページ 1 個の Form になる
  form_xobject_count: usize,
}

/// PDF バイト列から構造的事実を読み取る
fn compute_pdf_structure_facts(bytes: &[u8]) -> PdfStructureFacts {
  let document = Document::load_mem(bytes).expect("lopdf での PDF 読込");
  let page_count = document.get_pages().len();
  let embedded_font_count =
    document.objects.values().filter(|object| return dict_name_is(object, b"Type", b"Font")).count();
  let link_annotation_count = document
    .objects
    .values()
    .filter(|object| return dict_name_is(object, b"Type", b"Annot") && dict_name_is(object, b"Subtype", b"Link"))
    .count();
  let has_outline = document.catalog().is_ok_and(|catalog| return catalog.get(b"Outlines").is_ok());
  let image_xobject_count =
    document.objects.values().filter(|object| return dict_name_is(object, b"Subtype", b"Image")).count();
  let form_xobject_count = form_xobject_count(&document);
  return PdfStructureFacts {
    page_count,
    embedded_font_count,
    link_annotation_count,
    has_outline,
    image_xobject_count,
    form_xobject_count,
  };
}

/// Form `XObject`（`/Subtype /Form`）の数。
fn form_xobject_count(document: &Document) -> usize {
  return document.objects.values().filter(|object| return dict_name_is(object, b"Subtype", b"Form")).count();
}

/// PDF バイト列から構造だけを決定的テキストへ書き出す。座標・resource bytes 自体は対象にしない。
fn dump_pdf_structure(bytes: &[u8]) -> String {
  let facts = compute_pdf_structure_facts(bytes);
  return format!(
    "page_count={}\nembedded_font_count={}\nlink_annotation_count={}\nhas_outline={}\nimage_xobject_count={}\nform_xobject_count={}\n",
    facts.page_count,
    facts.embedded_font_count,
    facts.link_annotation_count,
    facts.has_outline,
    facts.image_xobject_count,
    facts.form_xobject_count
  );
}

#[test]
fn pdf_structure_matches_golden() {
  let pattern = format!("{{{}}}.sei", PDF_STRUCTURE_FIXTURES.join(","));
  glob!("../../../tests/text", &pattern, |path| {
    let name = path.file_stem().and_then(OsStr::to_str).expect("fixture 名は UTF-8 のはず");
    let dump = dump_pdf_structure(&build_pdf_bytes(name));
    let mut settings = Settings::clone_current();
    settings.set_snapshot_path("golden_pdf_structure");
    settings.set_prepend_module_to_snapshot(false);
    settings.remove_snapshot_suffix();
    settings.bind(|| assert_snapshot!(name, dump));
  });
}

/// `dir` 直下で拡張子が `extension` のファイルの stem を集める。
fn file_stems(dir: &Path, extension: &str) -> BTreeSet<String> {
  return fs::read_dir(dir)
    .expect("fixture・スナップショットのディレクトリを読めるはず")
    .map(|entry| return entry.expect("ディレクトリの項目を読めるはず").path())
    .filter(|path| return path.extension().is_some_and(|found| return found == extension))
    .map(|path| return path.file_stem().and_then(OsStr::to_str).expect("ファイル名は UTF-8 のはず").to_owned())
    .collect();
}

#[test]
fn pdf_structure_snapshots_match_the_compared_fixtures() {
  // fixture を消す・改名する・一覧を打ち間違えると glob の対象から黙って外れるので、承認済みのスナップショットと突き合わせる
  let fixtures = file_stems(&workspace_root().join("tests/text"), "sei");
  let compared: BTreeSet<String> = PDF_STRUCTURE_FIXTURES.iter().map(|name| return (*name).to_owned()).collect();

  let snapshots = file_stems(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden_pdf_structure"), "snap");

  let missing: Vec<&String> = compared.difference(&fixtures).collect();
  assert!(missing.is_empty(), "PDF_STRUCTURE_FIXTURES に tests/text に無い fixture がある: {missing:?}");
  let orphaned: Vec<&String> = snapshots.difference(&compared).collect();
  assert!(orphaned.is_empty(), "比較する fixture の無いスナップショットがある: {orphaned:?}");
  let unapproved: Vec<&String> = compared.difference(&snapshots).collect();
  assert!(unapproved.is_empty(), "承認済みのスナップショットが無い fixture がある: {unapproved:?}");
}

#[test]
fn pdf_structure_tounicode_extracts_hyperref_text() {
  // CJK を含む hyperref を対象にする（ASCII だけだと ToUnicode CMap が壊れていても
  // 標準エンコーディングで拾えてしまい、CMap 経由の復元を検証したことにならない）
  let bytes = build_pdf_bytes("hyperref");
  let document = Document::load_mem(&bytes).expect("lopdf での PDF 読込");

  // lopdf は glyph 単位の描画を別々のテキスト行として抽出するので、空白を除いてから見る
  // （ページ番号は 1 始まり）
  let extracted = document.extract_text(&[1]).expect("ToUnicode CMap 経由のテキスト抽出");
  let stripped: String = extracted.chars().filter(|character| return !character.is_whitespace()).collect();

  assert!(!stripped.is_empty(), "ToUnicode 抽出が空: krilla が CMap を生成していない可能性: {extracted:?}");
  assert!(stripped.contains("はじめに"), "ToUnicode 経由で日本語テキストが復元されるはず: {stripped:?}");
}

#[test]
fn svg_text_is_embedded_as_extractable_text() {
  // SVG 内の文字が設定済みフォントで組まれ、選択可能なテキストとして埋め込まれる（パス化・欠落しない）
  let bytes = build_pdf_bytes("svg_text");
  let document = Document::load_mem(&bytes).expect("lopdf での PDF 読込");

  let extracted = document.extract_text(&[1]).expect("ToUnicode CMap 経由のテキスト抽出");
  let stripped: String = extracted.chars().filter(|character| return !character.is_whitespace()).collect();

  for expected in ["SVGTEXTSHOULDAPPEAR", "BoldSans", "和文"] {
    assert!(stripped.contains(expected), "SVG の文字 {expected:?} が PDF から抽出できるはず: {stripped:?}");
  }
}

/// PDF の content stream operator を大まかな描画カテゴリへ分類する（z-order 検証専用）。
fn classify_paint_operator(operator: &str) -> Option<&'static str> {
  return match operator {
    "f" | "F" | "f*" => Some("fill"),
    "Do" => Some("image"),
    "Tj" | "TJ" => Some("text"),
    _ => None,
  };
}

#[test]
fn pdf_structure_background_paints_before_body_content() {
  let bytes = build_pdf_bytes_with_background("text", Some("#dcdcdc"));
  let document = Document::load_mem(&bytes).expect("lopdf での PDF 読込");
  let (_, &page_id) = document.get_pages().iter().next().expect("少なくとも 1 ページあるはず");
  let content_bytes = document.get_page_content(page_id);
  let content = Content::decode(&content_bytes).expect("content stream のデコード");

  let categories: Vec<&str> = content
    .operations
    .iter()
    .filter_map(|operation| return classify_paint_operator(&operation.operator))
    .collect();
  let first_fill = categories.iter().position(|category| return *category == "fill");
  let first_body = categories.iter().position(|category| return *category == "text" || *category == "image");

  assert!(first_fill.is_some(), "背景の fill が content stream に現れるはず: {categories:?}");
  assert!(first_body.is_some(), "本文の描画（text/image）が現れるはず: {categories:?}");
  assert!(first_fill < first_body, "背景 fill は本文描画より前に来るはず: {categories:?}");
}

#[test]
fn actual_text_extraction_reproduces_hyperref_text() {
  // 抽出器自体の検証: ActualText を含まない既存 fixture で ToUnicode 経由の復元ができること
  let bytes = build_pdf_bytes("hyperref");
  let document = Document::load_mem(&bytes).expect("lopdf での PDF 読込");

  let extracted = extract_text_honoring_actual_text(&document, 1);

  let stripped: String = extracted.chars().filter(|character| return !character.is_whitespace()).collect();
  assert!(stripped.contains("はじめに"), "ToUnicode 経由で日本語テキストが復元されるはず: {stripped:?}");
}

#[test]
fn pdf_text_keeps_each_char_of_combining_mark_clusters_once() {
  let body = "x a\u{308}\u{301}b y";
  let document = Document::load_mem(&build_pdf_bytes_from_body(body, "left-to-right")).expect("lopdf での PDF 読込");

  let extracted = extract_text_honoring_actual_text(&document, 1);

  assert_eq!(
    sorted_non_whitespace_chars(&extracted),
    sorted_non_whitespace_chars(body),
    "結合文字のクラスタの文字は欠落も重複もしないはず: {extracted:?}"
  );
}

#[test]
fn pdf_text_keeps_each_char_of_right_to_left_runs_once() {
  let body = "abc def a\u{308}\u{301}b";
  let document = Document::load_mem(&build_pdf_bytes_from_body(body, "right-to-left")).expect("lopdf での PDF 読込");

  let extracted = extract_text_honoring_actual_text(&document, 1);

  assert_eq!(
    sorted_non_whitespace_chars(&extracted),
    sorted_non_whitespace_chars(body),
    "右から左の run の文字は欠落も重複もしないはず: {extracted:?}"
  );
}

#[test]
fn pdf_text_keeps_each_char_of_reversed_runs_once() {
  // 複数グリフのクラスタを含まない右から左の run は、krilla が /ReversedChars で包む経路を通る
  let body = "abc def";
  let document = Document::load_mem(&build_pdf_bytes_from_body(body, "right-to-left")).expect("lopdf での PDF 読込");

  let extracted = extract_text_honoring_actual_text(&document, 1);

  let (_, &page_id) = document.get_pages().iter().next().expect("少なくとも 1 ページあるはず");
  let content = Content::decode(&document.get_page_content(page_id)).expect("content stream のデコード");
  assert!(
    content.operations.iter().any(|operation| {
      return operation.operator == "BMC"
        && operation.operands.first().and_then(|operand| return operand.as_name().ok())
          == Some(b"ReversedChars".as_slice());
    }),
    "右から左の run は /ReversedChars で包まれるはず（テストが逆順の経路を通っていない）"
  );
  assert_eq!(
    sorted_non_whitespace_chars(&extracted),
    sorted_non_whitespace_chars(body),
    "右から左の run の文字は欠落も重複もしないはず: {extracted:?}"
  );
}

/// `tests/image/` の PDF 1 枚だけを図にした文書を描画し、lopdf で読み返す。
fn render_single_pdf_figure(name: &str) -> Document {
  let image = workspace_root().join("tests/image").join(name);
  let body = format!("\\begin{{figure}}\n\\image[width=40mm]{{{}}}\n\\end{{figure}}\n", image.display());
  return Document::load_mem(&build_pdf_bytes_from_body(&body, "left-to-right"))
    .expect("出力はパスワードなしで読めるはず");
}

#[test]
fn embedded_owner_only_pdf_is_not_encrypted_in_output() {
  // lopdf は空パスワードで復号できた文書の trailer から `/Encrypt` を取り除くので、暗号化の有無は `was_encrypted` で見る
  let input =
    Document::load(workspace_root().join("tests/image/encrypted_owner_only.pdf")).expect("入力 fixture を読めるはず");
  assert!(input.was_encrypted(), "前提: 入力は空パスワードで暗号化されている");
  let document = render_single_pdf_figure("encrypted_owner_only.pdf");

  assert!(!document.was_encrypted(), "出力に暗号化を引き継がないはず");
  let groups: Vec<&Object> = document
    .objects
    .values()
    .filter_map(|object| {
      let dict = object.as_stream().map(|stream| return &stream.dict).ok()?;
      if !dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|name| return name == b"Form") {
        return None;
      }
      return dict.get(b"Group").ok();
    })
    .collect();
  assert_eq!(groups.len(), 1, "埋め込んだページは透過グループ付きの Form XObject 1 個のはず");
  let group = document.dereference(groups[0]).expect("Group を引けるはず").1.as_dict().expect("Group は辞書");
  assert_eq!(group.get(b"S").and_then(Object::as_name).expect("/S"), b"Transparency");
  assert!(group.get(b"I").and_then(Object::as_bool).expect("/I"), "独立した透過グループのはず");
}

#[test]
fn embedded_pdf_drops_annotations() {
  let document = render_single_pdf_figure("annotated.pdf");

  let annotation_count =
    document.objects.values().filter(|object| return dict_name_is(object, b"Type", b"Annot")).count();
  assert_eq!(annotation_count, 0, "注釈は取り込まず描画内容だけを埋め込むはず");
  assert_eq!(form_xobject_count(&document), 1, "描画内容は Form XObject として入るはず");
}

#[test]
fn embedded_pdf_page_is_clipped_to_the_figure_rectangle() {
  // CropBox が MediaBox からはみ出したページは、hayro-write が BBox に CropBox をそのまま書くため、MediaBox の外の描画が
  // 図の矩形の外へはみ出しうる。表示範囲（CropBox ∩ MediaBox）＝図の矩形で切り抜いてから Form XObject を描くはず
  let document = render_single_pdf_figure("crop_overflow.pdf");

  let page_id = *document.get_pages().get(&1).expect("1 ページ目があるはず");
  let content = Content::decode(&document.get_page_content(page_id)).expect("内容をデコードできるはず");
  let operators: Vec<&str> = content.operations.iter().map(|operation| return operation.operator.as_str()).collect();
  let draw = operators.iter().rposition(|operator| return *operator == "Do").expect("Form XObject を描くはず");
  assert!(operators[..draw].contains(&"W"), "Form XObject を描く前に切り抜くはず: {operators:?}");
}

#[test]
fn embedded_pdf_page_shared_by_figures_is_one_form_xobject() {
  // 1 ページの PDF を page 省略と page=1 で参照すると同じページ。krilla はバイト列の同じ文書を同一視するので、
  // 描画ごとに開き直しても Form XObject は 1 個にまとまるはず
  let image = workspace_root().join("tests/image/vector1.pdf");
  let body = format!(
    "\\begin{{figure}}\n\\image[width=40mm]{{{0}}}\n\\end{{figure}}\n\n\\begin{{figure}}\n\\image[width=40mm, page=1]{{{0}}}\n\\end{{figure}}\n",
    image.display()
  );

  let document =
    Document::load_mem(&build_pdf_bytes_from_body(&body, "left-to-right")).expect("出力はパスワードなしで読めるはず");

  // 図が 1 つしか描かれていなければ Form 1 個は素通りするので、描画回数も見る。2 図は別ページへ流れうるので全ページを数える
  let draw_count: usize = document
    .get_pages()
    .values()
    .map(|&page_id| {
      let content = Content::decode(&document.get_page_content(page_id)).expect("内容をデコードできるはず");
      return content.operations.iter().filter(|operation| return operation.operator == "Do").count();
    })
    .sum();
  assert_eq!(draw_count, 2, "2 つの図はそれぞれ Form XObject を描くはず");
  assert_eq!(form_xobject_count(&document), 1, "同じ PDF の同じページは Form XObject 1 個にまとまるはず");
}

#[test]
fn svg_embedded_image_is_drawn_as_an_image() {
  // data URI で埋め込んだ PNG は外部参照ではないので、SVG の中の画像として描かれる
  let svg = workspace_root().join("tests/image/svg_embedded_image.svg");
  let body = format!(
    "\\begin{{figure}}\n\\image[width=50mm]{{{}}}\n\\end{{figure}}\n",
    svg.to_str().expect("fixture のパスは UTF-8 のはず")
  );

  let bytes = build_pdf_bytes_from_body(&body, "left-to-right");

  assert_eq!(compute_pdf_structure_facts(&bytes).image_xobject_count, 1, "埋め込んだ PNG が画像として載るはず");
}

/// 全バイトを `%XX` にした data URI（base64 の符号化器を持たないので percent-encoding で埋め込む）。
fn data_uri(mime: &str, bytes: &[u8]) -> String {
  let encoded: String = bytes.iter().map(|byte| return format!("%{byte:02X}")).collect();
  return format!("data:{mime},{encoded}");
}

/// 8x8 の RGB 画像（画素ごとに色の違う模様）を `format` で符号化したバイト列。
fn encoded_image(format: image::ImageFormat) -> Vec<u8> {
  let pattern = RgbImage::from_fn(8, 8, |x, y| {
    #[expect(clippy::cast_possible_truncation, reason = "8x8 の座標から作る値は 0..=255 に収まる")]
    return Rgb([(x * 32) as u8, (y * 32) as u8, ((x + y) * 16) as u8]);
  });
  let mut bytes = Cursor::new(Vec::new());
  DynamicImage::ImageRgb8(pattern).write_to(&mut bytes, format).expect("8x8 の画像は符号化できるはず");
  return bytes.into_inner();
}

/// `hrefs` の `<image>` を横に並べた SVG を `dir` に書き、それを図にする本文を返す。
fn body_with_svg_images(dir: &TempDir, hrefs: &[String]) -> String {
  let images: String = hrefs
    .iter()
    .enumerate()
    .map(|(index, href)| return format!(r#"<image href="{href}" x="{}" y="0" width="100" height="100"/>"#, index * 100))
    .collect();
  let svg = format!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="100">{images}</svg>"#,
    hrefs.len() * 100
  );
  let svg_path = dir.path().join("embedded.svg");
  fs::write(&svg_path, svg).expect("SVG を書けるはず");
  return format!(
    "\\begin{{figure}}\n\\image[width=50mm]{{{}}}\n\\end{{figure}}\n",
    svg_path.to_str().expect("一時ディレクトリのパスは UTF-8 のはず")
  );
}

#[test]
fn svg_embedded_raster_formats_are_drawn_as_images() {
  // JPEG・GIF・WebP の data URI も今までどおり画像として載る（PNG は svg_embedded_image_is_drawn_as_an_image）
  let dir = TempDir::new().expect("一時ディレクトリを作成できるはず");
  let hrefs = [
    (image::ImageFormat::Jpeg, "image/jpeg"),
    (image::ImageFormat::Gif, "image/gif"),
    (image::ImageFormat::WebP, "image/webp"),
  ]
  .map(|(format, mime)| return data_uri(mime, &encoded_image(format)));
  let body = body_with_svg_images(&dir, &hrefs);

  let bytes = build_pdf_bytes_from_body(&body, "left-to-right");

  assert_eq!(compute_pdf_structure_facts(&bytes).image_xobject_count, 3, "3 つの形式がどれも画像として載るはず");
}

/// 寸法ヘッダは正しく、ピクセル（`IDAT` の中身）だけを壊した 8x8 の PNG。
fn png_with_corrupt_pixels() -> Vec<u8> {
  let mut png = encoded_image(image::ImageFormat::Png);
  let idat = png.windows(4).position(|window| return window == b"IDAT").expect("PNG は IDAT を持つはず");
  png[idat + 8..idat + 16].fill(0xff);
  return png;
}

/// `body` を本文にしたプロジェクトを compile し（成功するはず）、描画の結果を返す。
#[expect(
  clippy::unwrap_in_result,
  reason = "compile の成功はこのヘルパの前提で、失敗はテストの失敗として panic させる必要がある"
)]
fn render_body(body: &str) -> Result<Vec<u8>, PdfRenderError> {
  let project_dir = TempDir::new().expect("一時ディレクトリを作成できるはず");
  let config_path = write_body_project(&project_dir, body, "left-to-right");
  let compilation = seiran_compiler::compile(&FilesystemProjectSource, &config_path, &workspace_root())
    .expect("寸法ヘッダは読めるので compile は通るはず");
  return seiran_pdf::render(&compilation.publication);
}

#[test]
fn svg_embedded_png_with_corrupt_pixels_fails_to_render() {
  // compile の検査は寸法ヘッダまで。ピクセルの壊れた PNG は描画（krilla の遅延デコード）が失敗を返し、参照元の SVG を出す
  let svg_dir = TempDir::new().expect("一時ディレクトリを作成できるはず");
  let body = body_with_svg_images(&svg_dir, &[data_uri("image/png", &png_with_corrupt_pixels())]);

  let result = render_body(&body);

  assert!(
    matches!(&result, Err(PdfRenderError::DecodeImage { path, .. }) if path.ends_with("embedded.svg")),
    "参照元の SVG のデコードの失敗になるはず: {result:?}"
  );
}

#[test]
fn png_with_corrupt_pixels_fails_to_render_with_its_path() {
  let dir = TempDir::new().expect("一時ディレクトリを作成できるはず");
  let png_path = dir.path().join("broken.png");
  fs::write(&png_path, png_with_corrupt_pixels()).expect("PNG を書けるはず");
  let body = format!(
    "\\begin{{figure}}\n\\image[width=50mm]{{{}}}\n\\end{{figure}}\n",
    png_path.to_str().expect("一時ディレクトリのパスは UTF-8 のはず")
  );

  let result = render_body(&body);

  assert!(
    matches!(&result, Err(PdfRenderError::DecodeImage { path, .. }) if path.ends_with("broken.png")),
    "画像ファイルのデコードの失敗になるはず: {result:?}"
  );
}
