//! SVG のパース設定 [`SvgParser`] — SVG 内の文字を設定済みフォントだけで組む規則の保証点。
//!
//! usvg の `fontdb` には全実体のフェースだけを載せ（OS のフォントは読まない）、`font-family` の照合と 1 字ごとの
//! 代替を独自の `FontResolver` で決める。compiler（自然寸法と文字の検査）と描画側（seiran-pdf）が同じ値から
//! パースするので、組版時と描画時の解釈が食い違わない。
//!
//! - 照合: `font-family` を左から見て、最初に一致したものを使う。名前はフェースのファミリ名と ASCII の大小を
//!   無視して比べ、`serif` / `sans-serif` / `monospace` は対応する枠の先頭候補のファミリ名に読み替える。
//!   `cursive` / `fantasy` は一致しない。どれにも一致しなければ未解決で、usvg の既定のように serif へ黙って落とさない。
//!   `font-family` の省略は `serif` と同じ
//! - 太さ・斜体: 同じファミリのフェースから fontdb の CSS マッチで選ぶ。可変フォントの `wght` は usvg が
//!   400 以外の `font-weight` から積む（400 では積まず、fvar の既定値で組む）。config の `variation_axes` は効かない
//! - 代替: 選んだフェースの系統（[`family_class`]）の枠を、宣言順 → 候補順に探す。usvg は代替が区切りの全字を
//!   組めると区切り全体をそのフェースに置き換えるので、1 字ごとの代替にはならない
//! - 外部参照: data URI でない画像の参照は読まずに記録して捨てる（usvg の既定はファイルを直接開く）
//! - 埋め込み画像: data URI の画像は usvg の既定に委ねず読む。既定は描けないもの（対応表に無い MIME・寸法ヘッダを
//!   読めないラスタ・パースできない SVG）を黙って捨てるので、記録して捨てる。base64 を復号できない data URI は
//!   usvg が resolver を呼ばずに捨てるので、変換の前に XML の全 `<image>` / `<feImage>` を走査して記録する（usvg と
//!   同じ版の data-url で復号する。木で使われない要素も対象）。埋め込んだ SVG は同じ設定で読む — usvg の既定は中の
//!   外部参照を黙って捨て、文字も既定のファミリで照合する設定で読むので、記録が漏れる・食い違う

use std::{
  fmt,
  io::Cursor,
  str,
  sync::{Arc, Mutex},
};

use data_url::DataUrl;
use image::{ImageReader, Limits};
use itertools::Itertools;
use read_fonts::{FontRef, TableProvider, types::GlyphId};
use usvg::{
  FontFamily, FontResolver, FontStretch, FontStyle, ImageHrefResolver, ImageKind, Options, Tree,
  fontdb::{self, Database, FaceInfo, Family, ID, Language, Query, Source},
  roxmltree::{Document, ParsingOptions},
};

use crate::{
  project::{FaceMap, FontFace, FontType},
  publication::PublicationFont,
};

/// serif の系統（欧文 4 枠 → 和文 2 枠）
const SERIF_CLASS: &[FontType] = &[
  FontType::Serif,
  FontType::SerifBold,
  FontType::SerifItalic,
  FontType::SerifBoldItalic,
  FontType::JapaneseSerif,
  FontType::JapaneseSerifBold,
];

/// sans-serif の系統（欧文 4 枠 → 和文 2 枠）
const SANS_SERIF_CLASS: &[FontType] = &[
  FontType::SansSerif,
  FontType::SansSerifBold,
  FontType::SansSerifItalic,
  FontType::SansSerifBoldItalic,
  FontType::JapaneseSansSerif,
  FontType::JapaneseSansSerifBold,
];

/// monospace の系統（欧文 4 枠 → 和文 2 枠）
const MONOSPACE_CLASS: &[FontType] = &[
  FontType::Monospace,
  FontType::MonospaceBold,
  FontType::MonospaceItalic,
  FontType::MonospaceBoldItalic,
  FontType::JapaneseMonospace,
  FontType::JapaneseMonospaceBold,
];

/// 数式の系統（数式フォントだけ）
const MATH_CLASS: &[FontType] = &[FontType::Math];

/// 設定済みフォントだけで SVG を読むパーサ。
///
/// 照合と代替の規則は module の doc。描画側はこの値を [`crate::PublicationResources::svg_parser`] から得る。
pub struct SvgParser {
  /// 全実体のフェースだけを載せた fontdb（同じファイル・同じ index の実体は 1 フェース）
  db: Arc<Database>,
  /// 実体と fontdb のフェースの対応（枠の宣言順 → 候補順。同じフェースを指す実体は同じ ID。fontdb が解析
  /// できなかった実体は載らない）
  faces: Vec<(FontFace, ID)>,
}

/// 実体とフェースの対応だけを出す（fontdb の中身はフォントのバイト列を指す）。
impl fmt::Debug for SvgParser {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    return formatter.debug_struct("SvgParser").field("faces", &self.faces).finish_non_exhaustive();
  }
}

impl SvgParser {
  /// 全実体のフォントを宣言順に fontdb へ載せる。
  ///
  /// 同じバイト列（`Arc` を共有する同じファイル）と同じ `font_index` の実体は 1 フェースにまとめ、TTC は
  /// `font_index` のフェースだけを残す。fontdb が読めなかった実体は載せない — その実体を指す `font-family` は
  /// 未解決として診断される。
  pub(crate) fn new(fonts: &FaceMap<PublicationFont>) -> Self {
    let mut db = Database::new();
    let mut loaded: Vec<(&PublicationFont, ID)> = Vec::new();
    let mut faces = Vec::new();
    for face in fonts.faces() {
      let font = &fonts[face];
      let shared = loaded.iter().find(|(other, _)| {
        return Arc::ptr_eq(&other.bytes, &font.bytes) && other.face.font_index == font.face.font_index;
      });
      let id = if let Some(&(_, id)) = shared {
        Some(id)
      } else {
        let mut kept = None;
        for id in db.load_font_source(Source::Binary(font.shared_bytes())) {
          let is_configured = db.face(id).is_some_and(|info| return info.index == font.face.font_index);
          if kept.is_none() && is_configured {
            kept = Some(id);
          } else {
            db.remove_face(id);
          }
        }
        if let Some(id) = kept {
          loaded.push((font, id));
        }
        kept
      };
      if let Some(id) = id {
        faces.push((face, id));
      }
    }
    return SvgParser {
      db: Arc::new(db),
      faces,
    };
  }

  /// SVG をパースする。文字は設定済みフォントだけで組み、解決できなかった `font-family` は捨てる。
  ///
  /// 外部参照（data URI でない画像の参照）は読まずに、描けない埋め込み画像は描かずに捨てる — compile がその記録から
  /// SVG を拒否するので、compile を通った SVG に外部参照と描けない埋め込み画像は無く、描画側の読み直しもファイル
  /// システムに触れない。
  ///
  /// # Errors
  ///
  /// SVG として読めない場合に usvg のエラーを返す。
  pub fn parse(&self, bytes: &[u8]) -> Result<Tree, usvg::Error> {
    return self.parse_reporting(bytes).map(|parsed| return parsed.tree);
  }

  /// SVG をパースし、解決できなかった `font-family` と、読まずに捨てた外部参照と、描けない埋め込み画像を添えて返す。
  ///
  /// どれも usvg が木に残さないので、木からは検出できない — 照合と参照の解決の時点で記録する。
  ///
  /// # Errors
  ///
  /// SVG として読めない場合に usvg のエラーを返す。
  #[expect(
    clippy::unwrap_in_result,
    reason = "Mutex が毒化するのは記録中の panic だけで、その panic は Tree::from_data を貫いてここへは戻らない"
  )]
  pub(crate) fn parse_reporting(&self, bytes: &[u8]) -> Result<SvgParse, usvg::Error> {
    let record = ParseRecord::default();
    let tree = self.parse_tree(bytes, &record)?;
    let ParseRecord {
      unresolved_families,
      external_references,
      unsupported_image_types,
      unreadable_images,
    } = record;
    return Ok(SvgParse {
      tree,
      unresolved_families: unresolved_families.into_inner().expect(RECORD_NOT_POISONED),
      external_references: external_references.into_inner().expect(RECORD_NOT_POISONED),
      unsupported_image_types: unsupported_image_types.into_inner().expect(RECORD_NOT_POISONED),
      unreadable_images: unreadable_images.into_inner().expect(RECORD_NOT_POISONED),
    });
  }

  /// `record` へ記録しながら SVG をパースする。最上位と、data URI で埋め込んだ SVG が共用する。
  ///
  /// usvg の `Tree::from_data` と同じ手順（gzip なら展開 → UTF-8 → DTD を許す XML パース → 変換）を踏み、変換の
  /// 前に XML を走査する — base64 を復号できない data URI は usvg が resolver を呼ばずに捨てるので、変換の中では
  /// 見つからない。
  fn parse_tree(&self, bytes: &[u8], record: &ParseRecord) -> Result<Tree, usvg::Error> {
    let decompressed;
    let bytes = if bytes.starts_with(&GZIP_MAGIC) {
      decompressed = usvg::decompress_svgz(bytes)?;
      decompressed.as_slice()
    } else {
      bytes
    };
    let Ok(text) = str::from_utf8(bytes) else {
      return Err(usvg::Error::NotAnUtf8Str);
    };
    let xml_options = ParsingOptions {
      allow_dtd: true,
      ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(text, xml_options).map_err(usvg::Error::ParsingFailed)?;
    record_undecodable_data_uris(&document, record);
    return Tree::from_xmltree(&document, &self.options(record));
  }

  /// data URI の画像を読む。描けないものは `record` へ記録して `None`。
  ///
  /// 受け入れる MIME 型は usvg の既定の対応表と同じ（`text/plain` は中身の magic で判定し、ラスタでなければ SVG）。
  /// ラスタは寸法ヘッダを読めることまで確かめる — 描画側（krilla）はヘッダを読めない画像を黙って捨て、ヘッダより
  /// 先の壊れは描画の失敗として報告する。
  #[expect(clippy::rc_buffer, reason = "usvg の resolver が data URI の中身を Arc<Vec<u8>> で渡す")]
  fn resolve_data(&self, mime: &str, data: Arc<Vec<u8>>, record: &ParseRecord) -> Option<ImageKind> {
    let format = match mime {
      "image/png" => Some(image::ImageFormat::Png),
      "image/jpeg" | "image/jpg" => Some(image::ImageFormat::Jpeg),
      "image/gif" => Some(image::ImageFormat::Gif),
      "image/webp" => Some(image::ImageFormat::WebP),
      "image/svg+xml" => None,
      "text/plain" => image::guess_format(&data).ok(),
      _ => {
        push_unique(&record.unsupported_image_types, mime.to_owned());
        return None;
      },
    };
    let raster = format.and_then(|format| return RASTERS.iter().find(|(raster, _)| return *raster == format));
    let resolved = match raster {
      Some(&(format, kind)) => raster_kind(format, kind, data).map_err(|error| return error.to_string()),
      None => self.parse_tree(&data, record).map(ImageKind::SVG).map_err(|error| return error.to_string()),
    };
    return match resolved {
      Ok(kind) => Some(kind),
      Err(reason) => {
        push_unique(&record.unreadable_images, (mime.to_owned(), reason));
        None
      },
    };
  }

  /// 照合と参照の解決を `record` へ記録する usvg の設定。最上位と、data URI で埋め込んだ SVG の読み直しが共用する。
  fn options<'parse>(&'parse self, record: &'parse ParseRecord) -> Options<'parse> {
    return Options {
      font_family: self.primary_family(FontType::Serif).unwrap_or_default(),
      font_resolver: FontResolver {
        select_font: Box::new(|font, db| {
          let id = self.select(font, db);
          if id.is_none() {
            push_unique(&record.unresolved_families, font.families().iter().join(", "));
          }
          return id;
        }),
        select_fallback: Box::new(|ch, used, db| return self.select_fallback(ch, used, db)),
      },
      image_href_resolver: ImageHrefResolver {
        // 入れ子の SVG もこの設定で 1 回だけ読む — usvg の既定の入れ子パースは既定のファミリ（Times New Roman）で
        // 照合して未解決を記録し、`resolve_data` をここへ転送して深さごとに 2 回読む（入れ子で指数的に増える）
        resolve_data: Box::new(|mime, data, _| return self.resolve_data(mime, data, record)),
        resolve_string: Box::new(|href, _| {
          push_unique(&record.external_references, href.to_owned());
          return None;
        }),
      },
      fontdb: Arc::clone(&self.db),
      ..Options::default()
    };
  }

  /// 照合できるファミリ名（実体の宣言順・重複除去）。
  pub(crate) fn family_names(&self) -> Vec<String> {
    return self
      .faces
      .iter()
      .filter_map(|(_, id)| return self.db.face(*id).and_then(family_name))
      .unique()
      .collect();
  }

  /// `font` の `font-family` を左から照合し、最初に一致したファミリから太さ・斜体の最も近いフェースを返す。
  fn select(&self, font: &usvg::Font, db: &Database) -> Option<ID> {
    let stretch = match font.stretch() {
      FontStretch::UltraCondensed => fontdb::Stretch::UltraCondensed,
      FontStretch::ExtraCondensed => fontdb::Stretch::ExtraCondensed,
      FontStretch::Condensed => fontdb::Stretch::Condensed,
      FontStretch::SemiCondensed => fontdb::Stretch::SemiCondensed,
      FontStretch::Normal => fontdb::Stretch::Normal,
      FontStretch::SemiExpanded => fontdb::Stretch::SemiExpanded,
      FontStretch::Expanded => fontdb::Stretch::Expanded,
      FontStretch::ExtraExpanded => fontdb::Stretch::ExtraExpanded,
      FontStretch::UltraExpanded => fontdb::Stretch::UltraExpanded,
    };
    let style = match font.style() {
      FontStyle::Normal => fontdb::Style::Normal,
      FontStyle::Italic => fontdb::Style::Italic,
      FontStyle::Oblique => fontdb::Style::Oblique,
    };
    for family in font.families() {
      let name = match family {
        FontFamily::Serif => self.primary_family(FontType::Serif),
        FontFamily::SansSerif => self.primary_family(FontType::SansSerif),
        FontFamily::Monospace => self.primary_family(FontType::Monospace),
        FontFamily::Cursive | FontFamily::Fantasy => None,
        FontFamily::Named(name) => self.canonical_family(name),
      };
      let Some(name) = name else {
        continue;
      };
      let query = Query {
        families: &[Family::Name(&name)],
        weight: fontdb::Weight(font.weight()),
        stretch,
        style,
      };
      if let Some(id) = db.query(&query) {
        return Some(id);
      }
    }
    return None;
  }

  /// `used[0]`（照合で選んだフェース）の系統の枠を宣言順 → 候補順に探し、`ch` を持つ未使用のフェースを返す。
  fn select_fallback(&self, ch: char, used: &[ID], db: &Database) -> Option<ID> {
    let base = used.first()?;
    let (base_face, _) = self.faces.iter().find(|(_, id)| return id == base)?;
    for &font_type in family_class(base_face.font_type()) {
      let found = self.faces.iter().find(|&&(face, id)| {
        return face.font_type() == font_type && !used.contains(&id) && has_char(db, id, ch);
      });
      if let Some(&(_, id)) = found {
        return Some(id);
      }
    }
    return None;
  }

  /// 枠 `font_type` の先頭候補のファミリ名。fontdb が読めなかった実体なら `None`。
  fn primary_family(&self, font_type: FontType) -> Option<String> {
    let (_, id) = self.faces.iter().find(|(face, _)| return *face == FontFace::primary(font_type))?;
    return self.db.face(*id).and_then(family_name);
  }

  /// `name` と ASCII の大小を無視して一致する、載せたフェースのファミリ名（fontdb の綴り）。
  fn canonical_family(&self, name: &str) -> Option<String> {
    return self.faces.iter().find_map(|(_, id)| {
      let info = self.db.face(*id)?;
      return info
        .families
        .iter()
        .find(|(family, _)| return family.eq_ignore_ascii_case(name))
        .map(|(family, _)| {
          return family.clone();
        });
    });
  }
}

/// [`SvgParser::parse_reporting`] の結果。
pub(crate) struct SvgParse {
  /// パースした木（未解決のファミリの文字・外部参照の画像・描けない埋め込み画像は含まない）
  pub(crate) tree: Tree,
  /// 解決できなかった `font-family` のリスト（各項目を CSS の綴りで `", "` 連結。出現順・重複除去）
  pub(crate) unresolved_families: Vec<String>,
  /// 読まずに捨てた外部参照（data URI でない画像の参照の字面。data URI で埋め込んだ SVG の中も含む。出現順・重複除去）
  pub(crate) external_references: Vec<String>,
  /// 対応表に無い data URI の MIME 型（`type/subtype` の綴り。埋め込んだ SVG の中も含む。出現順・重複除去）
  pub(crate) unsupported_image_types: Vec<String>,
  /// 読めなかった data URI の画像の `(MIME 型, 理由)`。理由は復号・デコーダのエラーの表示。埋め込んだ SVG の中も
  /// 含む。SVG 1 枚の中では復号できないもの（変換の前の走査で見つかる）が先で、続いて出現順・重複除去
  pub(crate) unreadable_images: Vec<(String, String)>,
}

/// 1 回のパースの間に照合と参照の解決が残す記録（usvg の resolver は `Send + Sync` を要求するので `Mutex`）。
#[derive(Default)]
struct ParseRecord {
  /// [`SvgParse::unresolved_families`] になる記録
  unresolved_families: Mutex<Vec<String>>,
  /// [`SvgParse::external_references`] になる記録
  external_references: Mutex<Vec<String>>,
  /// [`SvgParse::unsupported_image_types`] になる記録
  unsupported_image_types: Mutex<Vec<String>>,
  /// [`SvgParse::unreadable_images`] になる記録
  unreadable_images: Mutex<Vec<(String, String)>>,
}

/// ラスタのバイト列から usvg の画像を作る variant（`ImageKind::PNG` など）。
type RasterKind = fn(Arc<Vec<u8>>) -> ImageKind;

/// 記録の `Mutex` の `expect` の根拠。
const RECORD_NOT_POISONED: &str =
  "records are made only inside this parse's matching and reference resolution, and neither panics";

/// gzip の magic（svgz の判定。usvg の `Tree::from_data` と同じ）
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// data URI で受け入れるラスタの形式と、その形式の usvg の画像の作り方（usvg の既定の対応表のラスタ。ここに無い
/// 形式は SVG として読む）
const RASTERS: [(image::ImageFormat, RasterKind); 4] = [
  (image::ImageFormat::Png, ImageKind::PNG),
  (image::ImageFormat::Jpeg, ImageKind::JPEG),
  (image::ImageFormat::Gif, ImageKind::GIF),
  (image::ImageFormat::WebP, ImageKind::WEBP),
];

/// SVG の名前空間
const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// xlink の名前空間
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// 描画側（krilla）の JPEG の読込が受け入れる幅・高さの上限 px（zune-jpeg の `DecoderOptions` の既定。超えると
/// krilla-svg は画像を黙って捨てる）
const JPEG_MAX_SIDE: u32 = 1 << 14;

/// `list` に `item` が無ければ末尾へ足す。
fn push_unique<T: PartialEq>(list: &Mutex<Vec<T>>, item: T) {
  let mut list = list.lock().expect(RECORD_NOT_POISONED);
  if !list.contains(&item) {
    list.push(item);
  }
}

/// `document` の全 `<image>` / `<feImage>` の href のうち、data URI として読めるが中身を復号できないものを
/// `(MIME 型, 理由)` で記録する。
///
/// 見る範囲は usvg が画像の href として解決する範囲（名前空間が無いか SVG の `image` / `feImage` 要素の、名前空間が
/// 無いか SVG か xlink の `href` 属性のうち文書順で最初の 1 つ）。data URI として読めない字面は usvg が外部参照
/// （`feImage` では `#id` の参照）として扱うので触れない。
fn record_undecodable_data_uris(document: &Document<'_>, record: &ParseRecord) {
  let images = document.descendants().filter(|node| {
    return matches!(node.tag_name().name(), "image" | "feImage")
      && matches!(node.tag_name().namespace(), None | Some(SVG_NS));
  });
  for image in images {
    let href = image.attributes().find(|attribute| {
      return attribute.name() == "href" && matches!(attribute.namespace(), None | Some(SVG_NS | XLINK_NS));
    });
    let Some(Ok(url)) = href.map(|href| return DataUrl::process(href.value())) else {
      continue;
    };
    if let Err(error) = url.decode_to_vec() {
      let mime = format!("{}/{}", url.mime_type().type_, url.mime_type().subtype);
      push_unique(&record.unreadable_images, (mime, format!("invalid base64: {error}")));
    }
  }
}

/// 描画側（krilla）が受け入れる寸法ヘッダを読めることを確かめてから、ラスタの data URI を `kind` で usvg の画像にする。
///
/// # Errors
///
/// 寸法ヘッダを読めない場合と、JPEG の幅・高さが [`JPEG_MAX_SIDE`] を超える場合に image クレートのエラーを返す。
#[expect(clippy::rc_buffer, reason = "usvg の ImageKind がラスタを Arc<Vec<u8>> で持つ")]
fn raster_kind(
  format: image::ImageFormat,
  kind: RasterKind,
  data: Arc<Vec<u8>>,
) -> Result<ImageKind, image::ImageError> {
  let mut reader = ImageReader::with_format(Cursor::new(data.as_slice()), format);
  if format == image::ImageFormat::Jpeg {
    let mut limits = Limits::default();
    limits.max_image_width = Some(JPEG_MAX_SIDE);
    limits.max_image_height = Some(JPEG_MAX_SIDE);
    reader.limits(limits);
  }
  reader.into_dimensions()?;
  return Ok(kind(data));
}

/// フェースのファミリ名（英語（米国）の名前、無ければ先頭の名前）。
fn family_name(info: &FaceInfo) -> Option<String> {
  return info
    .families
    .iter()
    .find(|(_, language)| return *language == Language::English_UnitedStates)
    .or_else(|| return info.families.first())
    .map(|(family, _)| return family.clone());
}

/// フェース `id` の cmap が `ch` を .notdef 以外の字形へ写すか。
fn has_char(db: &Database, id: ID, ch: char) -> bool {
  return db
    .with_face_data(id, |data, index| {
      let font = FontRef::from_index(data, index).ok()?;
      return font.cmap().ok()?.map_codepoint(ch);
    })
    .flatten()
    .is_some_and(|glyph| return glyph != GlyphId::NOTDEF);
}

/// 1 字ごとの代替で探す枠の列（照合で選んだフェースの枠が属す系統）。
fn family_class(font_type: FontType) -> &'static [FontType] {
  return match font_type {
    FontType::Serif
    | FontType::SerifBold
    | FontType::SerifItalic
    | FontType::SerifBoldItalic
    | FontType::JapaneseSerif
    | FontType::JapaneseSerifBold => SERIF_CLASS,
    FontType::SansSerif
    | FontType::SansSerifBold
    | FontType::SansSerifItalic
    | FontType::SansSerifBoldItalic
    | FontType::JapaneseSansSerif
    | FontType::JapaneseSansSerifBold => SANS_SERIF_CLASS,
    FontType::Monospace
    | FontType::MonospaceBold
    | FontType::MonospaceItalic
    | FontType::MonospaceBoldItalic
    | FontType::JapaneseMonospace
    | FontType::JapaneseMonospaceBold => MONOSPACE_CLASS,
    FontType::Math => MATH_CLASS,
  };
}

#[cfg(test)]
mod tests {
  use std::{fs, io::Cursor, path::Path};

  use image::{DynamicImage, ImageFormat, RgbImage};
  use usvg::{Group, Node, Tree};

  use super::{SvgParse, SvgParser};
  use crate::publication::test_support;

  /// 1x1 の PNG（base64）。
  const PNG_BASE64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

  /// PNG の signature の後に `broken` が続くだけの壊れた PNG（base64）。
  const BROKEN_PNG_BASE64: &str = "iVBORw0KGgpicm9rZW4=";

  /// `<rect>` 1 つの 10x10 の SVG を gzip した svgz（base64）。
  const SVGZ_BASE64: &str = "H4sIAAAAAAACA7MpLktXqMjNySu2VcooKSmw0tcvLy/XKzfWyy9K1zcyMDDQB6pQUijPTCnJsFUyNFBSyEjNTM8oAbPtbIpSk0twSOrb2YD02gEAJzw/6WMAAAA=";

  /// `<image href="c.png" width="10" height="10"/>` 1 つの 10x10 の SVG（base64）。
  const SVG_WITH_EXTERNAL_BASE64: &str = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMCIgaGVpZ2h0PSIxMCI+PGltYWdlIGhyZWY9ImMucG5nIiB3aWR0aD0iMTAiIGhlaWdodD0iMTAiLz48L3N2Zz4=";

  /// `font-family="Arial"` の `<text>` 1 つの 10x10 の SVG（base64）。
  const SVG_WITH_ARIAL_TEXT_BASE64: &str = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMCIgaGVpZ2h0PSIxMCI+PHRleHQgeD0iMSIgeT0iOCIgZm9udC1mYW1pbHk9IkFyaWFsIj5BPC90ZXh0Pjwvc3ZnPg==";

  /// フォントを 1 つも持たないパーサ（文字を組まない SVG の検査には足りる）。
  fn parser() -> SvgParser { return test_support::resources(Vec::new()).svg_parser(); }

  /// 指定した参照の `<image>` を 1 つずつ並べた SVG。
  fn svg_with_images(hrefs: &[&str]) -> Vec<u8> {
    let images: String = hrefs
      .iter()
      .map(|href| return format!(r#"<image href="{href}" width="10" height="10"/>"#))
      .collect();
    return format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">{images}</svg>"#).into_bytes();
  }

  /// 全バイトを `%XX` にした data URI（base64 の符号化器を持たないので percent-encoding で埋め込む）。
  fn data_uri(mime: &str, bytes: &[u8]) -> String {
    let encoded: String = bytes.iter().map(|byte| return format!("%{byte:02X}")).collect();
    return format!("data:{mime},{encoded}");
  }

  /// 2x2 の RGB 画像を `format` で符号化したバイト列。
  fn encoded(format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::new(2, 2))
      .write_to(&mut bytes, format)
      .expect("2x2 の画像は符号化できるはず");
    return bytes.into_inner();
  }

  /// 記録された読めない画像の MIME 型（記録順）。
  fn unreadable_mimes(parsed: &SvgParse) -> Vec<&str> {
    return parsed.unreadable_images.iter().map(|(mime, _)| return mime.as_str()).collect();
  }

  /// 木の中の `<image>` の数（clipPath・mask・入れ子の画像の中も数える）。
  fn image_count(tree: &Tree) -> usize {
    fn walk(group: &Group, count: &mut usize) {
      for node in group.children() {
        node.subroots(|subroot| walk(subroot, count));
        match node {
          Node::Group(child) => walk(child, count),
          Node::Image(_) => *count += 1,
          Node::Path(_) | Node::Text(_) => {},
        }
      }
    }
    let mut count = 0;
    walk(tree.root(), &mut count);
    return count;
  }

  #[test]
  fn string_references_are_recorded_and_not_loaded() {
    let svg = svg_with_images(&["a.png", "a.png", "https://example.com/b.png"]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(parsed.external_references, ["a.png", "https://example.com/b.png"]);
    assert_eq!(image_count(&parsed.tree), 0);
  }

  #[test]
  fn parse_does_not_read_an_existing_external_file() {
    let existing = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/image/testimage4.png");
    assert!(existing.is_file(), "fixture の PNG は実在するはず: {}", existing.display());
    let svg = svg_with_images(&[existing.to_str().expect("fixture のパスは UTF-8 のはず")]);

    let tree = parser().parse(&svg).expect("SVG はパースできるはず");

    assert_eq!(image_count(&tree), 0, "実在するファイルでも読まないはず");
  }

  #[test]
  fn data_uri_png_is_kept() {
    let svg = svg_with_images(&[&format!("data:image/png;base64,{PNG_BASE64}")]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(image_count(&parsed.tree), 1);
    assert!(
      parsed.external_references.is_empty(),
      "data URI は外部参照ではない: {:?}",
      parsed.external_references
    );
  }

  #[test]
  fn data_uri_svg_records_its_external_reference() {
    let svg = svg_with_images(&[&format!(
      "data:image/svg+xml;base64,{SVG_WITH_EXTERNAL_BASE64}"
    )]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(parsed.external_references, ["c.png"], "埋め込んだ SVG の中の外部参照も記録するはず");
  }

  #[test]
  fn data_uri_svg_text_uses_configured_fonts() {
    let svg = svg_with_images(&[&format!(
      "data:image/svg+xml;base64,{SVG_WITH_ARIAL_TEXT_BASE64}"
    )]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(parsed.unresolved_families, [r#""Arial""#], "埋め込んだ SVG の文字も設定済みフォントで照合するはず");
  }

  #[test]
  fn unsupported_mime_is_recorded() {
    let svg = svg_with_images(&["data:image/bmp;base64,Qk0=", "data:image/bmp;base64,Qk0="]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(parsed.unsupported_image_types, ["image/bmp"]);
    assert_eq!(image_count(&parsed.tree), 0);
  }

  #[test]
  fn undecodable_base64_is_recorded() {
    let svg = svg_with_images(&["data:image/png;base64,!!!not-base64!!!"]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(unreadable_mimes(&parsed), ["image/png"]);
  }

  #[test]
  fn undecodable_data_uri_is_recorded_even_when_unused() {
    // 走査は XML の全 `<image>` が対象（usvg が描かない <defs> の中も）
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><image href="data:image/png;base64,!!!" width="10" height="10"/></defs></svg>"#;

    let parsed = parser().parse_reporting(svg).expect("SVG はパースできるはず");

    assert_eq!(parsed.unreadable_images.len(), 1);
  }

  #[test]
  fn broken_raster_is_recorded_for_each_raster_mime() {
    // 寸法ヘッダを読めないラスタは、MIME ごとに読めない画像として記録する
    let hrefs = ["image/png", "image/jpeg", "image/gif", "image/webp"].map(|mime| return data_uri(mime, b"broken"));
    let svg = svg_with_images(&hrefs.each_ref().map(String::as_str));

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(unreadable_mimes(&parsed), ["image/png", "image/jpeg", "image/gif", "image/webp"]);
    assert_eq!(image_count(&parsed.tree), 0);
  }

  #[test]
  fn broken_svg_is_recorded() {
    let svg = svg_with_images(&[&data_uri(
      "image/svg+xml",
      br#"<svg xmlns="http://www.w3.org/2000/svg""#,
    )]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(unreadable_mimes(&parsed), ["image/svg+xml"]);
  }

  #[test]
  fn nested_svg_undecodable_data_uri_is_recorded() {
    let inner = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="data:image/png;base64,!!!" width="10" height="10"/></svg>"#;
    let svg = svg_with_images(&[&data_uri("image/svg+xml", inner)]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(parsed.unreadable_images.len(), 1, "埋め込んだ SVG の中の復号できない画像も記録するはず");
  }

  #[test]
  fn nested_svg_unsupported_mime_is_recorded() {
    let inner = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="data:image/tiff;base64,AAAA" width="10" height="10"/></svg>"#;
    let svg = svg_with_images(&[&data_uri("image/svg+xml", inner)]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(parsed.unsupported_image_types, ["image/tiff"]);
  }

  #[test]
  fn repeated_use_of_a_broken_image_is_recorded_once() {
    let svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><defs><image id="a" href="data:image/png;base64,{BROKEN_PNG_BASE64}" width="10" height="10"/></defs><use href="#a"/><use href="#a" x="10"/></svg>"##
    );

    let parsed = parser().parse_reporting(svg.as_bytes()).expect("SVG はパースできるはず");

    assert_eq!(parsed.unreadable_images.len(), 1);
  }

  #[test]
  fn supported_rasters_are_kept() {
    let hrefs = [
      (ImageFormat::Png, "image/png"),
      (ImageFormat::Jpeg, "image/jpeg"),
      (ImageFormat::Gif, "image/gif"),
      (ImageFormat::WebP, "image/webp"),
    ]
    .map(|(format, mime)| return data_uri(mime, &encoded(format)));
    let svg = svg_with_images(&hrefs.each_ref().map(String::as_str));

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(image_count(&parsed.tree), 4);
    assert!(parsed.unsupported_image_types.is_empty(), "{:?}", parsed.unsupported_image_types);
    assert!(parsed.unreadable_images.is_empty(), "{:?}", parsed.unreadable_images);
  }

  #[test]
  fn text_plain_and_jpg_alias_are_kept() {
    let svg = svg_with_images(&[
      &format!("data:;base64,{PNG_BASE64}"),
      &data_uri("image/jpg", &encoded(ImageFormat::Jpeg)),
      &data_uri("", br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#),
    ]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(image_count(&parsed.tree), 3);
    assert!(parsed.unreadable_images.is_empty(), "{:?}", parsed.unreadable_images);
  }

  #[test]
  fn text_plain_garbage_is_unreadable() {
    let svg = svg_with_images(&[&data_uri("", b"neither raster nor svg")]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(unreadable_mimes(&parsed), ["text/plain"]);
  }

  #[test]
  fn data_uri_svgz_is_kept() {
    let svg = svg_with_images(&[&format!("data:image/svg+xml;base64,{SVGZ_BASE64}")]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(image_count(&parsed.tree), 1);
    assert!(parsed.unreadable_images.is_empty(), "{:?}", parsed.unreadable_images);
  }

  #[test]
  fn jpeg_wider_than_the_renderer_limit_is_unreadable() {
    // 描画側（krilla）の JPEG の読込は zune-jpeg の既定の上限（幅・高さ 16384px）を超えると黙って捨てる
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::new(16385, 1))
      .write_to(&mut bytes, ImageFormat::Jpeg)
      .expect("16385x1 の画像は符号化できるはず");
    let svg = svg_with_images(&[&data_uri("image/jpeg", &bytes.into_inner())]);

    let parsed = parser().parse_reporting(&svg).expect("SVG はパースできるはず");

    assert_eq!(unreadable_mimes(&parsed), ["image/jpeg"]);
  }

  #[test]
  fn undecodable_fe_image_data_uri_is_recorded() {
    // usvg は <feImage> の href も <image> と同じく解決する
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><filter id="f"><feImage href="data:image/png;base64,!!!"/></filter><rect width="10" height="10" filter="url(#f)"/></svg>"#;

    let parsed = parser().parse_reporting(svg).expect("SVG はパースできるはず");

    assert_eq!(unreadable_mimes(&parsed), ["image/png"]);
  }

  #[test]
  fn only_the_first_href_of_an_image_is_scanned() {
    // usvg は `href` と `xlink:href` のうち文書順で最初の 1 つだけを使うので、使われない側の壊れは問題ではない
    let used_first = format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image href="data:image/png;base64,{PNG_BASE64}" xlink:href="data:image/png;base64,!!!" width="10" height="10"/></svg>"#
    );
    let broken_first = format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image xlink:href="data:image/png;base64,!!!" href="data:image/png;base64,{PNG_BASE64}" width="10" height="10"/></svg>"#
    );

    let used_first = parser().parse_reporting(used_first.as_bytes()).expect("SVG はパースできるはず");
    let broken_first = parser().parse_reporting(broken_first.as_bytes()).expect("SVG はパースできるはず");

    assert!(used_first.unreadable_images.is_empty(), "{:?}", used_first.unreadable_images);
    assert_eq!(image_count(&used_first.tree), 1);
    assert_eq!(unreadable_mimes(&broken_first), ["image/png"]);
  }

  #[test]
  fn data_url_has_one_version_shared_with_usvg() {
    // 復号できるかの走査は usvg と同じ data-url で行う前提（版が分かれると、走査と usvg の判定が食い違いうる）
    let lock_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let lock = fs::read_to_string(&lock_path).expect("workspace の Cargo.lock を読めるはず");

    assert_eq!(lock.matches("name = \"data-url\"\n").count(), 1, "data-url は 1 版だけのはず");
  }

  #[test]
  fn zero_size_image_is_not_a_problem() {
    // width="0" は SVG の仕様どおり描かないだけで、画像の問題ではない
    let svg = format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="data:image/png;base64,{PNG_BASE64}" width="0" height="10"/></svg>"#
    );

    let parsed = parser().parse_reporting(svg.as_bytes()).expect("SVG はパースできるはず");

    assert!(parsed.unsupported_image_types.is_empty(), "{:?}", parsed.unsupported_image_types);
    assert!(parsed.unreadable_images.is_empty(), "{:?}", parsed.unreadable_images);
  }
}
