//! `config.toml`（物理・実体・メタデータ）のデータモデルと読込・検証
//!
//! [`load`] は TOML 解析（未知キーの拒否を含む）・必須フィールドと値域の検証・フォント 19 種の完全性検証（本文用の
//! 種別は候補 1 つ以上）・
//! 各種パスの正規化までを終えた [`ProjectConfig`] を返す。`style.toml` や references の**内容は
//! 解析しない** — 検証済みのパスを返すだけで、それぞれの読込は [`crate::style`] と
//! `crate::semantics` が担う。

mod error;
mod raw;
mod resolved;
mod tag;
#[doc(hidden)]
pub mod test_support;

use std::path::{Path, PathBuf};

use error::ConfigValidationError;
pub(crate) use error::{ConfigWarning, ReadConfigError};
use garde::Validate;
use raw::{RawConfig, RawFontConfig};
pub(crate) use resolved::{DocumentConfig, ImageConfig, OutputConfig, PdfConfig, ProjectConfig};
use tracing::debug;

use crate::{
  failures::Failures,
  project::{
    self, FaceMap, FontConfig, FontFace, FontFeature, FontMap, InFile, PathResolver, ProjectPath, ProjectSource,
    TextDirection, TomlErrorParts, VariationAxis,
  },
};

/// 読み取り I/O フェーズで集約する解決済みパス群。
struct ResolvedPaths {
  /// 解決済みフォントパス。1 実体でも解決できない（違反は同時に返すエラー列に入る）か、本文用の種別の候補が空
  /// （違反は値検証の garde が積む）なら `None`
  font_paths: Option<FaceMap<ProjectPath>>,
  /// 解決済みソースファイルパス
  sources: Vec<ProjectPath>,
  /// 解決済みスタイルファイルパス（未指定なら `None`）
  style_path: Option<ProjectPath>,
  /// 解決済み参照定義ファイルパス（未指定なら `None`）
  references_path: Option<ProjectPath>,
}

/// フォント 1 実体ぶんの、パス解決を除いた検証済み・変換済みの値群。
struct FontValues {
  /// TTC ファイル内のフォントインデックス
  font_index: u32,
  /// バリアブルフォント軸の設定値（タグ変換済み）
  variation_axes: Option<Vec<VariationAxis>>,
  /// OpenType / ISO 15924 script タグ（4 バイト、case 保持）
  script: Option<[u8; 4]>,
  /// harfrust に渡す最終 BCP 47 言語文字列
  language: Option<String>,
  /// OpenType 言語システムタグ（4 バイトに正規化済み）
  ot_language_tag: Option<[u8; 4]>,
  /// 書字方向
  direction: Option<TextDirection>,
  /// OpenType フィーチャー設定（タグ変換済み）
  features: Option<Vec<FontFeature>>,
}

/// 指定パスから設定ファイルを読み込みます。
///
/// `config_path` は呼び出し元が `resolver` で解決済みの値で、ここでは再解決しません。
/// `resolver` は config 内の相対パス（`sources` / `style_path` / フォントパス等）の解決に使います。
///
/// 戻り値は検証の成否と、読み込みを止めない警告 [`ConfigWarning`] の列（`sources` の宣言順）の組です。
/// 警告は検証が失敗しても返します — `sources` の拡張子の検査は他の違反と独立に確定するためです。
/// ファイルを読めない・TOML として解析できないときは `sources` も分からないので、警告は空です。
///
/// # Errors
///
/// ファイル読み込み・TOML 解析・バリデーション・出力パス構築の失敗時に、組の第 1 要素がエラーになります。
pub(crate) fn load(
  source: &dyn ProjectSource,
  config_path: &ProjectPath,
  resolver: &PathResolver,
) -> (Result<ProjectConfig, Failures<ReadConfigError>>, Vec<ConfigWarning>) {
  let raw_config = match read_raw_config(source, config_path) {
    Ok(raw_config) => raw_config,
    Err(failures) => return (Err(failures), Vec::new()),
  };
  let (config, warnings) = validate_and_build(raw_config, source, resolver);
  let config = config.map_err(|failures| {
    return failures.map(|error| return ReadConfigError::from(InFile::new(config_path.to_string(), error)));
  });

  if let Ok(config) = &config {
    debug!(
      config_path = %config_path,
      output_name = config.output.name,
      output_path = %config.output.pdf_path().display(),
      warning_count = warnings.len(),
      "loaded the config file"
    );
  }
  return (config, warnings);
}

/// 設定ファイルを読み、TOML を [`RawConfig`] へパースします。
fn read_raw_config(
  source: &dyn ProjectSource,
  config_path: &ProjectPath,
) -> Result<RawConfig, Failures<ReadConfigError>> {
  let config_content = source.read_text(config_path).map_err(|source| {
    return ReadConfigError::ReadFile {
      path: config_path.to_string(),
      source,
    };
  })?;
  return parse_config(&config_content, config_path.as_ref());
}

/// TOML 文字列を [`RawConfig`] にパースします（I/O なし）。
///
/// `source_path` はエラー報告に使う表示用パスで、ファイルシステムへのアクセスには使われません。
fn parse_config(content: &str, source_path: &Path) -> Result<RawConfig, Failures<ReadConfigError>> {
  return project::parse_toml(source_path.display().to_string(), content).map_err(
    |TomlErrorParts { src, span, source }| {
      return Failures::single(ReadConfigError::ParseToml { src, span, source });
    },
  );
}

/// [`RawConfig`] の値を検証し、パスを解決して存在を確かめ、[`ProjectConfig`] を組み立てます。
///
/// 値検証とパス解決（存在確認を含む）の違反を集約します。出力ディレクトリの作成は行わず、パスを
/// 組み立てるだけです。警告はパス解決の時点で確定するので、構築の成否と独立に返します。
/// 違反にはファイルのパスを添えません。
fn validate_and_build(
  raw: RawConfig,
  source: &dyn ProjectSource,
  resolver: &PathResolver,
) -> (Result<ProjectConfig, Failures<ConfigValidationError>>, Vec<ConfigWarning>) {
  let validation = validate_and_convert(&raw);
  let (resolved, path_errors, warnings) = resolve_paths(&raw, source, resolver);
  return (build_config(raw, resolver, validation, resolved, path_errors), warnings);
}

/// 値検証とパス解決の結果から [`ProjectConfig`] を組み立てます。
///
/// # Errors
///
/// 値検証かパス解決に違反が 1 件でもあれば、その全件を返します。
fn build_config(
  raw: RawConfig,
  resolver: &PathResolver,
  validation: Result<FaceMap<FontValues>, Vec<ConfigValidationError>>,
  resolved: ResolvedPaths,
  path_errors: Vec<ConfigValidationError>,
) -> Result<ProjectConfig, Failures<ConfigValidationError>> {
  let (font_values, font_paths) = match (validation, resolved.font_paths) {
    (Ok(font_values), Some(font_paths)) if path_errors.is_empty() => (font_values, font_paths),
    (result, _) => {
      let mut errors = match result {
        Ok(_) => Vec::new(),
        Err(value_errors) => value_errors,
      };
      errors.extend(path_errors);
      let Some(failures) = Failures::from_vec(errors) else {
        unreachable!(
          "this branch is entered only when there is at least one validation or path error (if font_paths \
           is None, resolve_paths has pushed a path violation, or the candidates of a body kind are empty \
           and garde's value validation has pushed a violation)"
        )
      };
      return Err(failures);
    },
  };

  let output_dir = resolve_output_dir_path(resolver.base_dir(), raw.output.output_dir.as_deref());

  let RawConfig {
    document: raw_document,
    output: raw_output,
    pdf: raw_pdf_config,
    image: raw_image_config,
    ..
  } = raw;

  let font_configs = font_values.zip_with(font_paths, |values, font_path| {
    return FontConfig {
      font_path,
      font_index: values.font_index,
      variation_axes: values.variation_axes,
      script: values.script,
      language: values.language,
      ot_language_tag: values.ot_language_tag,
      direction: values.direction,
      features: values.features,
    };
  });

  return Ok(ProjectConfig {
    document: DocumentConfig {
      title: raw_document.title,
      author: raw_document.author,
      date: raw_document.date,
      subject: raw_document.subject,
      language: raw_document.language,
      keywords: raw_document.keywords,
    },
    output: OutputConfig {
      name: raw_output.name,
      output_dir,
    },
    pdf: PdfConfig {
      height: raw_pdf_config.height,
      width: raw_pdf_config.width,
      show_bookmarks: raw_pdf_config.show_bookmarks,
    },
    image: ImageConfig {
      max_dpi: raw_image_config.max_dpi,
      downsample: raw_image_config.downsample,
    },
    font_configs,
    sources: resolved.sources,
    style_path: resolved.style_path,
    references_path: resolved.references_path,
  });
}

/// [`RawConfig`] の純粋な値検証とタグ・書字方向の変換を一括で実行します（I/O なし）。
fn validate_and_convert(raw: &RawConfig) -> Result<FaceMap<FontValues>, Vec<ConfigValidationError>> {
  let mut errors: Vec<ConfigValidationError> = Vec::new();
  if let Err(report) = raw.validate() {
    errors.extend(report.iter().map(|(path, error)| {
      return ConfigValidationError::Field {
        path: path.to_string(),
        message: error.to_string(),
      };
    }));
  }
  raw::validate_font_language_constraints(&raw.font_configs, &mut errors);

  // 候補の値は互いに独立に検証できるので、空の候補配列（garde の違反）があっても残りの候補を全件検証する
  let font_values = FontMap::from_fn(|font_type| {
    let mut values = Vec::new();
    for (candidate, raw_font_config) in raw.font_configs.candidates(font_type).iter().enumerate() {
      match parse_font_values(FontFace::new(font_type, candidate), raw_font_config) {
        Ok(font_values) => values.push(font_values),
        Err(value_errors) => errors.extend(value_errors),
      }
    }
    return values;
  });
  if !errors.is_empty() {
    return Err(errors);
  }
  return Ok(FaceMap::from_slots(font_values).expect(
    "garde's non_empty_candidates guarantees at least one candidate for each body kind, and the \
               single math table guarantees one",
  ));
}

/// 読み取り I/O フェーズ: フォント・ソース・スタイル・参照のパスを `resolver` で解決し、
/// `source.exists` で確認します。
///
/// 解決規則（絶対 / 相対 / 正規化）は `PathResolver` に閉じ、ここは存在確認と集約だけを持つ。
fn resolve_paths(
  raw: &RawConfig,
  source: &dyn ProjectSource,
  resolver: &PathResolver,
) -> (ResolvedPaths, Vec<ConfigValidationError>, Vec<ConfigWarning>) {
  let mut errors: Vec<ConfigValidationError> = Vec::new();
  let mut warnings: Vec<ConfigWarning> = Vec::new();

  let style_path = resolve_optional_path(raw.style_path.as_deref(), resolver, source, &mut errors, |path| {
    return ConfigValidationError::StyleFileNotFound { path };
  });
  let references_path = resolve_optional_path(raw.references_path.as_deref(), resolver, source, &mut errors, |path| {
    return ConfigValidationError::ReferencesFileNotFound { path };
  });

  let font_error_count = errors.len();
  let font_paths = FontMap::from_fn(|font_type| {
    let mut paths = Vec::new();
    for (candidate, raw_font_config) in raw.font_configs.candidates(font_type).iter().enumerate() {
      let resolved = resolver.resolve(&raw_font_config.font_path);
      if source.exists(&resolved) {
        paths.push(resolved);
      } else {
        errors.push(ConfigValidationError::FontFileNotFound {
          face: FontFace::new(font_type, candidate),
          path: resolved.to_string(),
        });
      }
    }
    return paths;
  });
  // 候補が空の種別は表にできない（その違反は値検証の garde が報告する）
  let font_paths = if errors.len() == font_error_count {
    FaceMap::from_slots(font_paths)
  } else {
    None
  };

  let sources = resolve_sources(&raw.sources, resolver, source, &mut errors, &mut warnings);

  return (
    ResolvedPaths {
      font_paths,
      sources,
      style_path,
      references_path,
    },
    errors,
    warnings,
  );
}

/// オプションのパスを `resolver` で解決し、`source.exists` で存在確認します。
fn resolve_optional_path(
  path: Option<&Path>,
  resolver: &PathResolver,
  source: &dyn ProjectSource,
  errors: &mut Vec<ConfigValidationError>,
  make_err: impl FnOnce(String) -> ConfigValidationError,
) -> Option<ProjectPath> {
  let resolved = resolver.resolve(path?);
  if source.exists(&resolved) {
    return Some(resolved);
  }
  errors.push(make_err(resolved.to_string()));
  return None;
}

/// 各 source パスを `resolver` で解決し、`source.exists` で存在確認します。
///
/// 拡張子が `.sei` でないものは読み込みを止めないので、`errors` ではなく `warnings` へ
/// 宣言順に積みます。警告に載せるのは **config.toml に書かれたままのパス**（解決前）。
fn resolve_sources(
  sources: &[PathBuf],
  resolver: &PathResolver,
  project_source: &dyn ProjectSource,
  errors: &mut Vec<ConfigValidationError>,
  warnings: &mut Vec<ConfigWarning>,
) -> Vec<ProjectPath> {
  let mut resolved_sources = Vec::with_capacity(sources.len());
  for source_path in sources {
    if source_path.extension().and_then(|ext| return ext.to_str()) != Some("sei") {
      warnings.push(ConfigWarning::SourceExtension {
        path: source_path.display().to_string(),
      });
    }
    let resolved = resolver.resolve(source_path);
    if project_source.exists(&resolved) {
      resolved_sources.push(resolved);
    } else {
      errors.push(ConfigValidationError::SourceFileNotFound {
        path: resolved.to_string(),
      });
    }
  }
  return resolved_sources;
}

/// 実体 `face` の `RawFontConfig` のタグ・書字方向を検証・変換し、[`FontValues`] を生成します（I/O なし）。
fn parse_font_values(
  face: FontFace,
  raw_font_config: &RawFontConfig,
) -> Result<FontValues, Vec<ConfigValidationError>> {
  let mut errors: Vec<ConfigValidationError> = Vec::new();

  let script = match raw_font_config.script.as_deref() {
    None => None,
    Some(value) => match tag::parse_script(value) {
      Ok(bytes) => Some(bytes),
      Err(error) => {
        errors.push(field_error(face, "script", error));
        None
      },
    },
  };

  let ot_language_tag = match raw_font_config.ot_language.as_deref() {
    None => None,
    Some(value) => match tag::parse_ot_language(value) {
      Ok(bytes) => Some(bytes),
      Err(error) => {
        errors.push(field_error(face, "ot_language", error));
        None
      },
    },
  };

  let direction = match raw_font_config.direction.as_deref() {
    None => None,
    Some(value) => match value.parse::<TextDirection>() {
      Ok(direction) => Some(direction),
      Err(error) => {
        errors.push(field_error(face, "direction", error));
        None
      },
    },
  };

  let variation_axes = raw_font_config.variation_axes.as_deref().map(|axes| {
    return axes
      .iter()
      .filter_map(|axis| match tag::parse_feature_or_axis(&axis.name) {
        Ok(name) => {
          return Some(VariationAxis {
            name,
            value: axis.value,
          });
        },
        Err(error) => {
          errors.push(field_error(face, "variation_axes", error));
          return None;
        },
      })
      .collect::<Vec<_>>();
  });

  let features = raw_font_config.features.as_deref().and_then(|feats| {
    let converted: Vec<FontFeature> = feats
      .iter()
      .filter_map(|feature| match tag::parse_feature_or_axis(&feature.tag) {
        Ok(tag) => {
          return Some(FontFeature {
            tag,
            value: feature.value,
          });
        },
        Err(error) => {
          errors.push(field_error(face, "features", error));
          return None;
        },
      })
      .collect();
    return (!converted.is_empty()).then_some(converted);
  });

  let language = build_language_string(raw_font_config.language.as_deref(), raw_font_config.ot_language.as_deref());

  if !errors.is_empty() {
    return Err(errors);
  }
  return Ok(FontValues {
    font_index: raw_font_config.font_index,
    variation_axes,
    script,
    language,
    ot_language_tag,
    direction,
    features,
  });
}

/// 実体とフィールド名から、タグ・書字方向の不正を表す [`ConfigValidationError::Field`] を作ります。
fn field_error(face: FontFace, field: &str, error: impl std::fmt::Display) -> ConfigValidationError {
  return ConfigValidationError::Field {
    path: format!("font_configs.{face}.{field}"),
    message: error.to_string(),
  };
}

/// BCP 47 言語タグと OT 言語タグから、harfrust の [`Language`](harfrust::Language) の
/// [`from_str`](std::str::FromStr::from_str) に渡す最終 BCP 47 文字列を構築します。
///
/// `ot_language` が指定されている場合は、ベースの BCP 47（未指定なら `"und"`）の末尾に
/// `-x-hbot<TAG>` 予約サブタグを連結します。
fn build_language_string(language: Option<&str>, ot_language: Option<&str>) -> Option<String> {
  match (language, ot_language) {
    (None, None) => return None,
    (Some(lang), None) => return Some(lang.to_string()),
    (None, Some(ot_lang)) => return Some(format!("und-x-hbot{ot_lang}")),
    (Some(lang), Some(ot_lang)) => return Some(format!("{lang}-x-hbot{ot_lang}")),
  }
}

/// 出力ディレクトリのパスを `base_dir` 基準で決定します（I/O なし）。
fn resolve_output_dir_path(base_dir: &Path, output_dir: Option<&Path>) -> PathBuf {
  match output_dir {
    Some(path) if path.is_absolute() => return path.to_path_buf(),
    Some(path) => return base_dir.join(path),
    None => return base_dir.to_path_buf(),
  }
}

#[cfg(test)]
mod tests {
  use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
  };

  use miette::Diagnostic;
  use strum::VariantArray;

  use super::{
    ConfigValidationError, ConfigWarning, ProjectConfig, ReadConfigError, TextDirection, build_language_string, load,
    parse_config, resolve_output_dir_path, resolve_paths, validate_and_convert,
  };
  use crate::project::{
    FilesystemProjectSource, FontFace, FontType, MemoryProjectSource, PathResolver, ProjectPath, ProjectSource,
    ProjectSourceError,
    config::test_support::{
      font_sections, font_sections_with_serif_candidate, font_sections_with_serif_extra, valid_output_section,
      valid_pdf_section,
    },
  };

  /// `parse_config` 用のダミーパス。
  fn dummy_source() -> &'static Path { return Path::new("test.toml"); }

  /// `load` を呼び、成功を前提に設定と警告を返す。
  fn load_ok(
    source: &dyn ProjectSource,
    config_path: &ProjectPath,
    resolver: &PathResolver,
  ) -> (ProjectConfig, Vec<ConfigWarning>) {
    let (config, warnings) = load(source, config_path, resolver);
    return (config.expect("読み込みは成功するはず"), warnings);
  }

  /// 一時ディレクトリにダミーのフォントファイル・ソースファイル・`config.toml` を作成します。
  fn setup_config(build_toml: impl FnOnce(&str, &str, &str) -> String) -> (tempfile::TempDir, PathBuf) {
    let tempdir = tempfile::tempdir().expect("一時ディレクトリを作成できるはず");
    let font_path = tempdir.path().join("dummy.ttf");
    std::fs::write(&font_path, b"").expect("ダミーフォントを書き込めるはず");
    let source_path = tempdir.path().join("source.sei");
    std::fs::write(&source_path, b"").expect("ダミーソースを書き込めるはず");
    let output_dir = tempdir.path().join("output");
    let config_path = tempdir.path().join("config.toml");
    let toml_text =
      build_toml(font_path.to_str().unwrap(), output_dir.to_str().unwrap(), source_path.to_str().unwrap());
    std::fs::write(&config_path, toml_text).expect("config.toml を書き込めるはず");
    return (tempdir, config_path);
  }

  /// 各階層の回帰テストで足す未知キーの名前。
  const UNKNOWN_KEY: &str = "unknown_documentation_probe";

  /// 必須設定だけを持つ妥当な config.toml（任意キーはすべて省略）。
  fn minimal_config_toml() -> String {
    return format!(
      "sources = [\"a.sei\"]\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("dummy.ttf"),
    );
  }

  /// [`minimal_config_toml`] の先頭の `[[font_configs.serif]]` に `extra_lines` を差し込んだ config.toml。
  fn minimal_config_toml_with_serif_extra(extra_lines: &str) -> String {
    return format!(
      "sources = [\"a.sei\"]\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections_with_serif_extra("dummy.ttf", extra_lines),
    );
  }

  /// `toml` が `key` を未知キーとして `ParseToml` で拒否し、ラベルがそのキーだけを指すことを確かめる。
  ///
  /// 位置は `toml` の中で最初に現れる `key` と照合する。
  fn assert_rejects_unknown_key(toml: &str, key: &str) {
    let failures = parse_config(toml, dummy_source()).expect_err("未知キーは拒否されるはず");

    let first = failures.into_iter().next().expect("非空集合なので 1 件目があるはず");
    let ReadConfigError::ParseToml { span, source, .. } = first else {
      panic!("未知キーは ParseToml になるはず: {first:?}");
    };
    assert!(source.to_string().contains(&format!("unknown field `{key}`")), "{source}");
    assert_eq!(span.offset(), toml.find(key).expect("入力は未知キーを含むはず"));
    assert_eq!(span.len(), key.len());
  }

  #[test]
  fn resolve_paths_reports_missing_paths_without_touching_disk() {
    let toml = format!(
      "sources = [\"a.sei\"]\nstyle_path = \"style.toml\"\nreferences_path = \"references.toml\"\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("fonts/dummy.ttf"),
    );
    let raw = parse_config(&toml, dummy_source()).unwrap();
    let source = MemoryProjectSource::new();

    let (_, errors, _) = resolve_paths(&raw, &source, &PathResolver::new(Path::new("/project")));

    let codes: BTreeSet<String> = errors
      .iter()
      .map(|error| return error.code().expect("leaf の code を持つはず").to_string())
      .collect();
    assert_eq!(
      codes,
      BTreeSet::from([
        "project::config::validation::font_file_not_found".to_owned(),
        "project::config::validation::references_file_not_found".to_owned(),
        "project::config::validation::source_file_not_found".to_owned(),
        "project::config::validation::style_file_not_found".to_owned(),
      ])
    );
  }

  #[test]
  fn resolve_paths_succeeds_when_memory_source_has_all_paths() {
    let toml = format!(
      "style_path = \"style.toml\"\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("fonts/dummy.ttf"),
    );
    let raw = parse_config(&toml, dummy_source()).unwrap();
    let source = MemoryProjectSource::new()
      .with_text("/project/style.toml", "")
      .with_bytes("/project/fonts/dummy.ttf", Vec::new());

    let (resolved, errors, _) = resolve_paths(&raw, &source, &PathResolver::new(Path::new("/project")));

    assert!(errors.is_empty(), "登録済みパスはエラーにならないはず: {errors:?}");
    assert_eq!(resolved.style_path, Some(ProjectPath::new("/project/style.toml")));
    assert!(resolved.references_path.is_none());
  }

  #[test]
  fn resolve_paths_normalizes_font_paths_so_that_spelling_variants_collapse() {
    // serif だけ `fonts/./dummy.ttf`、他は `fonts/dummy.ttf` を指す
    let toml = format!(
      "sources = []\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("fonts/dummy.ttf").replacen(
        "font_path = \"fonts/dummy.ttf\"",
        "font_path = \"fonts/./dummy.ttf\"",
        1
      ),
    );
    let raw = parse_config(&toml, dummy_source()).unwrap();
    let source = MemoryProjectSource::new().with_bytes("/project/fonts/dummy.ttf", Vec::new());

    let (resolved, errors, _) = resolve_paths(&raw, &source, &PathResolver::new(Path::new("/project")));

    assert!(errors.is_empty(), "登録済みパスはエラーにならないはず: {errors:?}");
    let font_paths = resolved.font_paths.expect("全フォントパスが解決できるはず");
    assert!(
      font_paths
        .faces()
        .all(|face| return font_paths[face] == ProjectPath::new("/project/fonts/dummy.ttf")),
      "表記が違っても正規化後は同じ ProjectPath のはず: {font_paths:?}"
    );
  }

  #[test]
  fn load_does_not_create_the_output_directory() {
    // output_dir は実ディスク上の tempdir 配下の絶対パスにする（絶対パスはそのまま
    // 使われるので MemoryProjectSource と矛盾しない）。ディレクトリを作る実装なら実際に作られるので、
    // 「存在しないパスを検証する」だけの空振りテストにならない。
    let tempdir = tempfile::tempdir().expect("一時ディレクトリを作成できるはず");
    let output_dir = tempdir.path().join("does-not-exist-yet");
    let toml = format!(
      "sources = [\"a.sei\"]\n\n{}{}{}",
      valid_output_section("test", output_dir.to_str().unwrap()),
      valid_pdf_section(),
      font_sections("fonts/dummy.ttf"),
    );
    let source = MemoryProjectSource::new()
      .with_text("/project/config.toml", &toml)
      .with_bytes("/project/a.sei", Vec::new())
      .with_bytes("/project/fonts/dummy.ttf", Vec::new());

    let (result, _) =
      load(&source, &ProjectPath::new("/project/config.toml"), &PathResolver::new(Path::new("/project")));

    result.expect("fixture は妥当な最小 config のはず");
    assert!(!output_dir.exists(), "config は出力ディレクトリを作成してはいけない");
  }

  #[test]
  fn resolve_output_dir_path_keeps_absolute_path_as_is() {
    let current_dir = Path::new("/home/user/project");
    let output_dir = PathBuf::from("/var/out");

    let resolved = resolve_output_dir_path(current_dir, Some(&output_dir));

    assert_eq!(resolved, PathBuf::from("/var/out"));
  }

  #[test]
  fn resolve_output_dir_path_joins_relative_path_to_current_dir() {
    let current_dir = Path::new("/home/user/project");
    let output_dir = PathBuf::from("build/out");

    let resolved = resolve_output_dir_path(current_dir, Some(&output_dir));

    assert_eq!(resolved, PathBuf::from("/home/user/project/build/out"));
  }

  #[test]
  fn parse_config_fails_on_legacy_pdf_margin_keys() {
    let toml = format!(
      "{}[pdf]\nheight = \"842pt\"\nwidth = \"595pt\"\nmargin_top = \"50pt\"\n\n{}",
      valid_output_section("test", "out"),
      font_sections("dummy.ttf"),
    );
    let failures = parse_config(&toml, dummy_source()).unwrap_err();
    let first = failures.into_iter().next().expect("非空集合なので 1 件目があるはず");
    assert!(
      matches!(first, ReadConfigError::ParseToml { .. }),
      "旧 margin キーは deny_unknown_fields で ParseToml になるはず: {first:?}"
    );
  }

  #[test]
  fn parse_config_fails_on_removed_font_name_key() {
    let toml = format!(
      "{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections_with_serif_extra("dummy.ttf", "font_name = \"font_serif\""),
    );
    let failures = parse_config(&toml, dummy_source()).unwrap_err();
    let first = failures.into_iter().next().expect("非空集合なので 1 件目があるはず");
    let ReadConfigError::ParseToml { source, .. } = first else {
      panic!("font_name は deny_unknown_fields で ParseToml になるはず: {first:?}");
    };
    assert!(source.to_string().contains("unknown field `font_name`"), "{source}");
  }

  #[test]
  fn parse_config_fails_on_legacy_top_level_name() {
    // `[output]` も `name` を持つので、トップレベルの行を先頭に置いて位置の照合を一意にする
    let toml = format!("name = \"test\"\n{}", minimal_config_toml());

    assert_rejects_unknown_key(&toml, "name");
  }

  #[test]
  fn parse_config_accepts_minimal_config() {
    let toml = minimal_config_toml();

    let result = parse_config(&toml, dummy_source());

    result.expect("必須設定だけの config は解析できるはず");
  }

  #[test]
  fn parse_config_accepts_every_known_key() {
    let toml = format!(
      "sources = [\"a.sei\"]\nstyle_path = \"style.toml\"\nreferences_path = \"references.toml\"\n\n[document]\ntitle = \
       \"t\"\nauthor = \"a\"\ndate = \"d\"\nsubject = \"s\"\nlanguage = \"ja\"\nkeywords = [\"k\"]\n\n[output]\nname = \
       \"test\"\noutput_dir = \"out\"\n\n[pdf]\nheight = \"842pt\"\nwidth = \"595pt\"\nshow_bookmarks = \
       false\n\n[image]\nmax_dpi = 300\ndownsample = true\n\n{}",
      font_sections_with_serif_extra(
        "dummy.ttf",
        "font_index = 0\nvariation_axes = [{ name = \"wght\", value = 400.0 }]\nlanguage = \"en\"\nscript = \
         \"latn\"\not_language = \"ENG\"\ndirection = \"left-to-right\"\nfeatures = [{ tag = \"kern\", value = 1 }]",
      ),
    );

    let result = parse_config(&toml, dummy_source());

    result.expect("既知キーだけの config は解析できるはず");
  }

  #[test]
  fn parse_config_rejects_unknown_top_level_key() {
    let toml = format!("{UNKNOWN_KEY} = true\n{}", minimal_config_toml());

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_top_level_table() {
    let toml = format!("{}[{UNKNOWN_KEY}]\nvalue = 1\n", minimal_config_toml());

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_document_key() {
    let toml = format!("{}[document]\ntitle = \"t\"\n{UNKNOWN_KEY} = \"x\"\n", minimal_config_toml());

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_output_key() {
    let toml = minimal_config_toml().replacen("[output]\n", &format!("[output]\n{UNKNOWN_KEY} = {{ a = 1 }}\n"), 1);

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_pdf_key() {
    let toml = minimal_config_toml().replacen("[pdf]\n", &format!("[pdf]\n{UNKNOWN_KEY} = 1\n"), 1);

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_image_key_even_when_known_keys_are_omitted() {
    // `[image]` は丸ごと省略可能（serde(default)）でも、書いたテーブルの未知キーは拒否する
    let toml = format!("{}[image]\n{UNKNOWN_KEY} = [1, 2]\n", minimal_config_toml());

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_extra_font_type_alongside_all_known_types() {
    // 既知の 19 種別はすべて揃っている
    let toml = format!("{}[font_configs.{UNKNOWN_KEY}]\nfont_path = \"dummy.ttf\"\n", minimal_config_toml());

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_font_config_key() {
    let toml = minimal_config_toml_with_serif_extra(&format!("{UNKNOWN_KEY} = 0"));

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_table_nested_in_font_config() {
    let toml = format!("{}[font_configs.serif.{UNKNOWN_KEY}]\nx = 1\n", minimal_config_toml());

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_key_in_second_variation_axis() {
    let toml = minimal_config_toml_with_serif_extra(&format!(
      "variation_axes = [{{ name = \"wght\", value = 400.0 }}, {{ name = \"wdth\", value = 100.0, {UNKNOWN_KEY} = true }}]"
    ));

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_unknown_key_in_second_feature() {
    let toml = minimal_config_toml_with_serif_extra(&format!(
      "features = [{{ tag = \"liga\", value = 1 }}, {{ tag = \"kern\", value = 1, {UNKNOWN_KEY} = true }}]"
    ));

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
  }

  #[test]
  fn parse_config_rejects_misspelled_known_key() {
    let toml = minimal_config_toml().replacen("[pdf]\n", "[pdf]\nshow_bookmark = false\n", 1);

    assert_rejects_unknown_key(&toml, "show_bookmark");
  }

  #[test]
  fn parse_config_rejects_known_key_in_different_case() {
    let toml = minimal_config_toml().replacen("[output]\n", "[output]\nName = \"x\"\n", 1);

    assert_rejects_unknown_key(&toml, "Name");
  }

  #[test]
  fn validate_and_convert_reports_sources_violation_only_when_empty() {
    let cases: [(&str, &[&str]); 3] = [
      ("", &["must list at least one file"]),
      ("sources = []\n\n", &["must list at least one file"]),
      ("sources = [\"a.sei\"]\n\n", &[]),
    ];
    for (sources_line, expected) in cases {
      let toml = format!(
        "{sources_line}{}{}{}",
        valid_output_section("test", "out"),
        valid_pdf_section(),
        font_sections("dummy.ttf")
      );
      let raw = parse_config(&toml, dummy_source()).unwrap();

      // 非空のケースでは他の違反が無く Ok になりうるので、エラー列は空として扱う
      let errors = validate_and_convert(&raw).err().unwrap_or_default();

      let messages: Vec<&str> = errors
        .iter()
        .filter_map(|error| {
          return match error {
            ConfigValidationError::Field { path, message } if path == "sources" => Some(message.as_str()),
            _ => None,
          };
        })
        .collect();
      assert_eq!(messages, expected, "sources_line = {sources_line:?}");
    }
  }

  #[test]
  fn validate_and_convert_fails_on_empty_output_dir() {
    let toml = format!("{}{}{}", valid_output_section("test", ""), valid_pdf_section(), font_sections("dummy.ttf"));
    let raw = parse_config(&toml, dummy_source()).unwrap();

    let errors = validate_and_convert(&raw).err().expect("値検証に失敗するはず");

    assert!(errors.iter().any(|error| matches!(
      error,
      ConfigValidationError::Field { path, .. } if path == "output.output_dir"
    )));
  }

  #[test]
  fn validate_and_convert_reports_invalid_output_name_as_output_file_name() {
    let cases = [
      ("", "must not be empty"),
      ("a/b", "must not contain a path separator (`/` or `\\`)"),
      ("..", "must not be `.` or `..`"),
    ];
    for (name, expected) in cases {
      let toml = format!("{}{}{}", valid_output_section(name, "out"), valid_pdf_section(), font_sections("dummy.ttf"));
      let raw = parse_config(&toml, dummy_source()).unwrap();

      let errors = validate_and_convert(&raw).err().expect("値検証に失敗するはず");

      // sources 省略の違反も同時に出るので、output.name の違反だけを取り出して比べる
      let messages: Vec<&str> = errors
        .iter()
        .filter_map(|error| {
          return match error {
            ConfigValidationError::Field { path, message } if path == "output.name" => Some(message.as_str()),
            _ => None,
          };
        })
        .collect();
      assert_eq!(messages, [expected], "name = {name:?}");
    }
  }

  #[test]
  fn validate_and_convert_fails_on_out_of_range_max_dpi() {
    let toml = format!(
      "sources = [\"dummy.sei\"]\n\n{}{}[image]\nmax_dpi = 9999\n\n{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("dummy.ttf"),
    );
    let raw = parse_config(&toml, dummy_source()).unwrap();

    let errors = validate_and_convert(&raw).err().expect("値検証に失敗するはず");

    assert!(errors.iter().any(|error| matches!(
      error,
      ConfigValidationError::Field { path, .. } if path == "image.max_dpi"
    )));
  }

  /// 先頭の `[[font_configs.serif]]` への指定の追加行で TOML を組み、`validate_and_convert` を通した結果を返します。
  #[expect(
    clippy::unwrap_in_result,
    reason = "呼び出し側が `extra_lines` に渡すのは `[[font_configs.serif]]` へ足せる妥当な行だけなので、\
              組み上がる TOML のパースは成功する。`Result` が広告しているのは後段の値検証の失敗だけ"
  )]
  fn run_validate_with_serif_extra(extra_lines: &str) -> Result<(), Vec<ConfigValidationError>> {
    let toml = format!(
      "sources = [\"dummy.sei\"]\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections_with_serif_extra("dummy.ttf", extra_lines),
    );
    let raw = parse_config(&toml, dummy_source()).unwrap();
    return validate_and_convert(&raw).map(|_| ());
  }

  #[test]
  fn validate_and_convert_accepts_valid_bcp47_languages() {
    for lang in ["ja", "en-US", "zh-Hant", "zh-Hans-CN", "und"] {
      let extra = format!("language = \"{lang}\"");
      assert!(run_validate_with_serif_extra(&extra).is_ok(), "expected '{lang}' to be accepted");
    }
  }

  #[test]
  fn validate_and_convert_rejects_invalid_bcp47_language() {
    let errors = run_validate_with_serif_extra("language = \"!!\"").unwrap_err();

    assert!(errors.iter().any(|error| matches!(
      error,
      ConfigValidationError::Field { path, message } if path.contains("language") && message.contains("BCP 47")
    )));
  }

  #[test]
  fn validate_and_convert_rejects_reserved_private_use_in_language() {
    for forbidden in ["en-x-hbsclatn", "ja-x-hbotJAN"] {
      let extra = format!("language = \"{forbidden}\"");
      let errors = run_validate_with_serif_extra(&extra).unwrap_err();
      assert!(
        errors.iter().any(|error| matches!(
          error,
          ConfigValidationError::Field { path, message }
            if path.contains("language") && (message.contains("-x-hbsc") || message.contains("-x-hbot"))
        )),
        "expected '{forbidden}' to be rejected"
      );
    }
  }

  #[test]
  fn validate_and_convert_rejects_structurally_invalid_ot_script_tag() {
    for script in ["kan", "kanaa", "kan1", "ka一"] {
      let extra = format!("script = \"{script}\"");
      let errors = run_validate_with_serif_extra(&extra).unwrap_err();
      assert!(
        errors.iter().any(|error| matches!(
          error,
          ConfigValidationError::Field { path, .. } if path.contains("script")
        )),
        "expected script='{script}' to be rejected"
      );
    }
  }

  #[test]
  fn validate_and_convert_rejects_invalid_ot_language_tag() {
    for ot_lang in ["JA", "JAPAN", "J!N"] {
      let extra = format!("script = \"latn\"\not_language = \"{ot_lang}\"");
      let errors = run_validate_with_serif_extra(&extra).unwrap_err();
      assert!(
        errors.iter().any(|error| matches!(
          error,
          ConfigValidationError::Field { path, .. } if path.contains("ot_language")
        )),
        "expected ot_language='{ot_lang}' to be rejected"
      );
    }
  }

  #[test]
  fn validate_and_convert_rejects_ot_language_without_script() {
    let errors = run_validate_with_serif_extra("ot_language = \"JAN\"").unwrap_err();

    assert!(errors.iter().any(|error| matches!(
      error,
      ConfigValidationError::Field { path, message }
        if path == "font_configs.serif[0]" && message.contains("ot_language") && message.contains("script")
    )));
  }

  #[test]
  fn validate_and_convert_rejects_invalid_feature_and_axis_tags() {
    let errors = run_validate_with_serif_extra(
      "features = [{ tag = \"lig\", value = 1 }]\nvariation_axes = [{ name = \"wg\", value = 400.0 }]",
    )
    .unwrap_err();

    for field in ["features", "variation_axes"] {
      assert!(
        errors.iter().any(|error| matches!(
          error,
          ConfigValidationError::Field { path, message }
            if *path == format!("font_configs.serif[0].{field}")
              && message == "must use OpenType tags of 4 ASCII characters"
        )),
        "{field}: {errors:?}"
      );
    }
  }

  /// `font_sections` 部分を `font_sections` で差し替えた妥当な config.toml。
  fn config_toml_with_font_sections(font_sections: &str) -> String {
    return format!(
      "sources = [\"dummy.sei\"]\n\n{}{}{font_sections}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
    );
  }

  /// `serif` に 2 つ目の候補（本体 `candidate_lines`）を足した TOML を `validate_and_convert` に通した違反を返す。
  fn validate_errors_with_serif_candidate(candidate_lines: &str) -> Vec<ConfigValidationError> {
    let toml = config_toml_with_font_sections(&font_sections_with_serif_candidate("dummy.ttf", candidate_lines));
    let raw = parse_config(&toml, dummy_source()).expect("TOML の解析は成功するはず");
    return validate_and_convert(&raw).err().expect("2 つ目の候補の違反で検証は失敗するはず");
  }

  /// `toml` が `ParseToml` で拒否されることを確かめ、そのラベルの位置を返す。
  fn parse_toml_error_offset(toml: &str) -> usize {
    let failures = parse_config(toml, dummy_source()).expect_err("TOML の解析で拒否されるはず");
    let first = failures.into_iter().next().expect("非空集合なので 1 件目があるはず");
    let ReadConfigError::ParseToml { span, .. } = first else {
      panic!("ParseToml になるはず: {first:?}");
    };
    return span.offset();
  }

  #[test]
  fn parse_config_rejects_single_table_for_body_slot() {
    let sections = font_sections("dummy.ttf").replacen("[[font_configs.serif]]", "[font_configs.serif]", 1);

    let _ = parse_toml_error_offset(&config_toml_with_font_sections(&sections));
  }

  #[test]
  fn parse_config_rejects_array_for_math() {
    let sections = font_sections("dummy.ttf").replacen("[font_configs.math]", "[[font_configs.math]]", 1);

    let _ = parse_toml_error_offset(&config_toml_with_font_sections(&sections));
  }

  #[test]
  fn parse_config_rejects_unknown_key_in_second_candidate() {
    let toml = config_toml_with_font_sections(&font_sections_with_serif_candidate(
      "dummy.ttf",
      &format!("font_path = \"other.ttf\"\n{UNKNOWN_KEY} = 0"),
    ));

    assert_rejects_unknown_key(&toml, UNKNOWN_KEY);
    let second = toml.match_indices("[[font_configs.serif]]").nth(1).expect("serif の 2 つ目の候補があるはず").0;
    assert!(toml.find(UNKNOWN_KEY).expect("未知キーを含むはず") > second, "位置は 2 つ目の候補の中のはず");
  }

  #[test]
  fn validate_rejects_empty_candidate_array() {
    let sections = font_sections("dummy.ttf").replacen("[[font_configs.serif]]\nfont_path = \"dummy.ttf\"\n\n", "", 1);
    let toml = format!("{}[font_configs]\nserif = []\n", config_toml_with_font_sections(&sections));
    let raw = parse_config(&toml, dummy_source()).expect("空配列は TOML としては解析できるはず");

    let errors = validate_and_convert(&raw).err().expect("空の候補配列は拒否されるはず");

    assert!(
      errors.iter().any(|error| matches!(
        error,
        ConfigValidationError::Field { path, message }
          if path == "font_configs.serif" && message.contains("[[font_configs.serif]]")
      )),
      "{errors:?}"
    );
  }

  #[test]
  fn resolve_paths_builds_no_table_for_an_empty_candidate_array() {
    let sections =
      font_sections("fonts/dummy.ttf").replacen("[[font_configs.serif]]\nfont_path = \"fonts/dummy.ttf\"\n\n", "", 1);
    let toml = format!("{}[font_configs]\nserif = []\n", config_toml_with_font_sections(&sections));
    let raw = parse_config(&toml, dummy_source()).expect("空配列は TOML としては解析できるはず");
    let source = MemoryProjectSource::new().with_bytes("/project/fonts/dummy.ttf", Vec::new());

    let (resolved, errors, _) = resolve_paths(&raw, &source, &PathResolver::new(Path::new("/project")));

    assert!(resolved.font_paths.is_none(), "候補が空の種別があれば表は作れないはず");
    assert!(
      !errors.iter().any(|error| matches!(error, ConfigValidationError::FontFileNotFound { .. })),
      "{errors:?}"
    );
  }

  #[test]
  fn validate_reports_second_candidate_field_paths() {
    let script = validate_errors_with_serif_candidate("font_path = \"dummy.ttf\"\nscript = \"kan\"");
    let language = validate_errors_with_serif_candidate("font_path = \"dummy.ttf\"\nlanguage = \"en-x-hbsclatn\"");
    let ot_language = validate_errors_with_serif_candidate("font_path = \"dummy.ttf\"\not_language = \"JAN\"");

    let paths = |errors: &[ConfigValidationError]| {
      return errors
        .iter()
        .map(|error| match error {
          ConfigValidationError::Field { path, .. } => return path.clone(),
          other => panic!("フィールドの違反のはず: {other:?}"),
        })
        .collect::<Vec<String>>();
    };
    assert_eq!(paths(&script), vec!["font_configs.serif[1].script".to_string()]);
    assert_eq!(paths(&language), vec!["font_configs.serif[1].language".to_string()]);
    assert_eq!(paths(&ot_language), vec!["font_configs.serif[1]".to_string()]);
  }

  #[test]
  fn resolve_paths_reports_missing_second_candidate_file() {
    let toml = config_toml_with_font_sections(&font_sections_with_serif_candidate(
      "fonts/dummy.ttf",
      "font_path = \"fonts/missing.ttf\"",
    ));
    let raw = parse_config(&toml, dummy_source()).expect("TOML の解析は成功するはず");
    let source = MemoryProjectSource::new()
      .with_bytes("/project/fonts/dummy.ttf", Vec::new())
      .with_text("/project/dummy.sei", "");

    let (resolved, errors, _) = resolve_paths(&raw, &source, &PathResolver::new(Path::new("/project")));

    assert!(resolved.font_paths.is_none());
    let [error] = errors.as_slice() else {
      panic!("2 つ目の候補のパスだけが違反のはず: {errors:?}");
    };
    assert!(
      matches!(error, ConfigValidationError::FontFileNotFound { face, .. } if *face == FontFace::new(FontType::Serif, 1)),
      "{error:?}"
    );
    assert!(error.to_string().contains("serif[1]"), "文言に実体の位置が出るはず: {error}");
  }

  #[test]
  fn load_keeps_every_candidate_in_declaration_order() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      return format!(
        "sources = [\"{source_path}\"]\n\n{}{}{}",
        valid_output_section("test", output_dir),
        valid_pdf_section(),
        font_sections_with_serif_candidate(font_path, &format!("font_path = \"{font_path}\"\nfont_index = 3")),
      );
    });
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();

    let (config, _) = load_ok(&FilesystemProjectSource, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    assert_eq!(config.font_configs[FontFace::primary(FontType::Serif)].font_index, 0);
    assert_eq!(config.font_configs[FontFace::new(FontType::Serif, 1)].font_index, 3);
    assert_eq!(config.font_configs.faces().count(), FontType::VARIANTS.len() + 1);
  }

  #[test]
  fn build_language_string_handles_all_combinations() {
    assert_eq!(build_language_string(None, None), None);
    assert_eq!(build_language_string(Some("ja"), None), Some("ja".to_string()));
    assert_eq!(build_language_string(None, Some("JAN")), Some("und-x-hbotJAN".to_string()));
    assert_eq!(build_language_string(Some("en-US"), Some("ENG")), Some("en-US-x-hbotENG".to_string()));
  }

  #[test]
  fn validate_and_convert_accepts_all_valid_directions() {
    for direction in [
      "left-to-right",
      "right-to-left",
      "top-to-bottom",
      "bottom-to-top",
    ] {
      let extra = format!("direction = \"{direction}\"");
      assert!(run_validate_with_serif_extra(&extra).is_ok(), "expected direction='{direction}' to be accepted");
    }
  }

  #[test]
  fn validate_and_convert_rejects_invalid_direction() {
    for direction in [
      "ltr",
      "LTR",
      "left to right",
      "",
      "leftToRight",
      "horizontal",
    ] {
      let extra = format!("direction = \"{direction}\"");
      let errors = run_validate_with_serif_extra(&extra).unwrap_err();
      assert!(
        errors.iter().any(|error| matches!(
          error,
          ConfigValidationError::Field { path, .. } if path.contains("direction")
        )),
        "expected direction='{direction}' to be rejected"
      );
    }
  }

  #[test]
  fn validate_and_convert_rejects_invalid_document_language() {
    let toml = format!(
      "sources = [\"dummy.sei\"]\n\n[document]\nlanguage = \"!!\"\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("dummy.ttf"),
    );
    let raw = parse_config(&toml, dummy_source()).unwrap();

    let errors = validate_and_convert(&raw).err().expect("値検証に失敗するはず");

    assert!(errors.iter().any(|error| matches!(
      error,
      ConfigValidationError::Field { path, message } if path.contains("language") && message.contains("BCP 47")
    )));
  }

  #[test]
  fn validate_and_convert_rejects_empty_keyword_entry() {
    let toml = format!(
      "sources = [\"dummy.sei\"]\n\n[document]\nkeywords = [\"foo\", \"\", \"bar\"]\n\n{}{}{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("dummy.ttf"),
    );
    let raw = parse_config(&toml, dummy_source()).unwrap();

    let errors = validate_and_convert(&raw).err().expect("値検証に失敗するはず");

    assert!(errors.iter().any(|error| matches!(
      error,
      ConfigValidationError::Field { path, message } if path.contains("keywords") && message.contains("empty keyword")
    )));
  }

  #[test]
  fn load_succeeds_with_valid_config() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      return format!(
        "sources = [\"{source_path}\"]\n\n[document]\ntitle = \"Test Doc\"\n\n{}{}{}",
        valid_output_section("test_doc", output_dir),
        valid_pdf_section(),
        font_sections(font_path),
      );
    });

    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (config, _): (ProjectConfig, _) =
      load_ok(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    assert_eq!(config.output.name, "test_doc");
    assert_eq!(config.document.title.as_deref(), Some("Test Doc"));
    assert_eq!(config.sources.len(), 1);
    assert!(config.pdf.show_bookmarks);
    assert_eq!(config.image.max_dpi, 300);
    assert!(config.image.downsample);
  }

  #[test]
  fn load_reads_image_overrides() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      return format!(
        "sources = [\"{source_path}\"]\n\n{}{}[image]\nmax_dpi = 150\ndownsample = false\n\n{}",
        valid_output_section("test", output_dir),
        valid_pdf_section(),
        font_sections(font_path),
      );
    });

    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (config, _): (ProjectConfig, _) =
      load_ok(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    assert_eq!(config.image.max_dpi, 150);
    assert!(!config.image.downsample);
  }

  #[test]
  fn load_respects_show_bookmarks_false() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      return format!(
        "sources = [\"{source_path}\"]\n\n{}[pdf]\nheight = \"842pt\"\nwidth = \"595pt\"\n\
         show_bookmarks = false\n\n{}",
        valid_output_section("test", output_dir),
        font_sections(font_path),
      );
    });

    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (config, _): (ProjectConfig, _) =
      load_ok(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    assert!(!config.pdf.show_bookmarks);
  }

  #[test]
  fn load_attributes_validation_errors_to_the_config_file_it_read() {
    // `config.toml` 以外の名前で置いた設定ファイルに、値の違反とパスの違反を 1 件ずつ入れる
    let toml = format!(
      "sources = [\"missing.sei\"]\n\n{}{}[image]\nmax_dpi = 9999\n\n{}",
      valid_output_section("test", "out"),
      valid_pdf_section(),
      font_sections("fonts/dummy.ttf"),
    );
    let source = MemoryProjectSource::new()
      .with_text("/project/settings/custom.toml", &toml)
      .with_bytes("/project/fonts/dummy.ttf", Vec::new());

    let (result, _) = load(
      &source,
      &ProjectPath::new("/project/settings/custom.toml"),
      &PathResolver::new(Path::new("/project")),
    );

    let Err(failures) = result else {
      panic!("値の違反とパスの違反を期待");
    };
    let reported: Vec<(String, String)> = failures
      .iter()
      .map(|error| return (error.code().expect("leaf の code を持つはず").to_string(), error.to_string()))
      .collect();
    assert_eq!(reported.len(), 2, "{reported:?}");
    assert_eq!(reported[0].0, "project::config::validation::field");
    assert_eq!(reported[1].0, "project::config::validation::source_file_not_found");
    assert!(
      reported.iter().all(|(_, message)| return message.starts_with("/project/settings/custom.toml: ")),
      "{reported:?}"
    );
  }

  #[test]
  fn load_uses_base_dir_when_output_dir_omitted() {
    let (_tempdir, config_path) = setup_config(|font_path, _output_dir, source_path| {
      return format!(
        "sources = [\"{source_path}\"]\n\n[output]\nname = \"out\"\n\n{}{}",
        valid_pdf_section(),
        font_sections(font_path),
      );
    });
    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();

    let (config, _) = load_ok(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    assert_eq!(config.output.output_dir, base_dir);
    assert_eq!(config.output.pdf_path(), base_dir.join("out.pdf"));
  }

  #[test]
  fn load_builds_language_string_with_ot_language_suffix() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      let extra = "language = \"ja\"\nscript = \"kana\"\not_language = \"JAN\"";
      return format!(
        "sources = [\"{source_path}\"]\n\n{}{}{}",
        valid_output_section("test_doc", output_dir),
        valid_pdf_section(),
        font_sections_with_serif_extra(font_path, extra),
      );
    });

    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (config, _): (ProjectConfig, _) =
      load_ok(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    let serif = &config.font_configs[FontFace::primary(FontType::Serif)];
    assert_eq!(serif.language.as_deref(), Some("ja-x-hbotJAN"));
    assert_eq!(serif.script, Some(*b"kana"));
    assert_eq!(serif.ot_language_tag, Some(*b"JAN "));
  }

  #[test]
  fn load_preserves_user_direction() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      let extra = "direction = \"right-to-left\"";
      return format!(
        "sources = [\"{source_path}\"]\n\n{}{}{}",
        valid_output_section("test_doc", output_dir),
        valid_pdf_section(),
        font_sections_with_serif_extra(font_path, extra),
      );
    });

    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (config, _): (ProjectConfig, _) =
      load_ok(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    let serif = &config.font_configs[FontFace::primary(FontType::Serif)];
    assert_eq!(serif.direction, Some(TextDirection::RightToLeft));
  }

  #[test]
  fn load_preserves_document_language_and_keywords() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      return format!(
        "sources = [\"{source_path}\"]\n\n[document]\nlanguage = \"ja\"\nkeywords = [\"組版\", \"PDF\"]\n\n{}{}{}",
        valid_output_section("test_doc", output_dir),
        valid_pdf_section(),
        font_sections(font_path),
      );
    });

    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (config, _): (ProjectConfig, _) =
      load_ok(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    assert_eq!(config.document.language.as_deref(), Some("ja"));
    assert_eq!(config.document.keywords.as_deref(), Some(&["組版".to_string(), "PDF".to_string()][..]));
  }

  #[test]
  fn load_keeps_the_io_error_kind_as_cause_when_the_file_is_missing() {
    let tempdir = tempfile::tempdir().expect("一時ディレクトリを作成できるはず");
    let config_path = tempdir.path().join("does-not-exist.toml");
    let source = FilesystemProjectSource;

    let failures = load(&source, &ProjectPath::new(&config_path), &PathResolver::new(tempdir.path()))
      .0
      .expect_err("読み込みは失敗するはず");

    let ReadConfigError::ReadFile { source, .. } = failures.first() else {
      panic!("ReadFile を期待");
    };
    let ProjectSourceError::Io(io_error) = source else {
      panic!("filesystem adapter は Io を返すはず: {source:?}");
    };
    assert_eq!(io_error.kind(), std::io::ErrorKind::NotFound, "not found を変換後も識別できるはず");
  }

  #[test]
  fn load_keeps_invalid_utf8_as_cause() {
    let source = MemoryProjectSource::new().with_bytes("/project/config.toml", vec![0xff, 0xfe]);
    let failures = load(&source, &ProjectPath::new("/project/config.toml"), &PathResolver::new(Path::new("/project")))
      .0
      .expect_err("読み込みは失敗するはず");
    let ReadConfigError::ReadFile { source, .. } = failures.first() else {
      panic!("ReadFile を期待");
    };
    assert!(matches!(source, ProjectSourceError::InvalidUtf8(_)), "UTF-8 エラーを識別できるはず: {source:?}");
  }

  #[test]
  fn load_warns_once_per_non_sei_source_in_declaration_order() {
    let (_tempdir, config_path) = setup_config(|font_path, output_dir, source_path| {
      let dir = Path::new(source_path).parent().expect("ソースは親ディレクトリを持つはず");
      let txt = dir.join("b.txt");
      let md = dir.join("a.md");
      std::fs::write(&txt, "").expect("ダミーソースを書き込めるはず");
      std::fs::write(&md, "").expect("ダミーソースを書き込めるはず");
      return format!(
        "sources = [\"{}\", \"{source_path}\", \"{}\"]\n\n{}{}{}",
        txt.display(),
        md.display(),
        valid_output_section("test_doc", output_dir),
        valid_pdf_section(),
        font_sections(font_path),
      );
    });

    let source = FilesystemProjectSource;
    let base_dir = config_path.parent().expect("fixture パスは親ディレクトリを持つはず").to_path_buf();
    let (_, warnings) = load(&source, &ProjectPath::new(&config_path), &PathResolver::new(&base_dir));

    let paths: Vec<&str> = warnings
      .iter()
      .map(|warning| {
        let ConfigWarning::SourceExtension { path } = warning;
        return path.as_str();
      })
      .collect();
    assert_eq!(paths.len(), 2, "`.sei` 以外の 2 件だけが警告になるはず: {paths:?}");
    assert!(paths[0].ends_with("b.txt"), "宣言順に並ぶはず: {paths:?}");
    assert!(paths[1].ends_with("a.md"), "宣言順に並ぶはず: {paths:?}");
  }

  #[test]
  fn load_keeps_source_extension_warnings_when_path_resolution_fails() {
    // `.txt` のソースを宣言するが登録しない（拡張子の警告とパス解決の違反が同時に出る）
    let toml = format!(
      "sources = [\"missing.txt\"]\n\n{}{}{}",
      valid_output_section("test", "/project/out"),
      valid_pdf_section(),
      font_sections("fonts/dummy.ttf"),
    );
    let source = MemoryProjectSource::new()
      .with_text("/project/config.toml", &toml)
      .with_bytes("/project/fonts/dummy.ttf", Vec::new());

    let (config, warnings) =
      load(&source, &ProjectPath::new("/project/config.toml"), &PathResolver::new(Path::new("/project")));

    assert!(config.is_err(), "存在しないソースは違反になるはず");
    let paths: Vec<&str> = warnings
      .iter()
      .map(|warning| {
        let ConfigWarning::SourceExtension { path } = warning;
        return path.as_str();
      })
      .collect();
    assert_eq!(paths, vec!["missing.txt"], "config.toml に書かれたままのパスで 1 件残るはず");
  }
}
