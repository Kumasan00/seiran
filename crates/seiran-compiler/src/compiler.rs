//! 設定ファイルの `sources` から描画直前の `Publication` を構築するコンパイル facade。
//!
//! PDF バイト列の生成は `seiran-pdf`、ファイルへの保存は CLI の責務で、この module は
//! どちらも行わない。

mod compile_failure;
mod dependency_manifest;
#[cfg(test)]
mod diagnostics;
#[cfg(test)]
mod dump;
#[cfg(test)]
mod golden;
mod input;
#[cfg(test)]
mod nesting_depth;
#[cfg(test)]
mod project_source_equivalence;
mod source_diagnostic;
#[cfg(test)]
mod svg_text;
#[cfg(test)]
mod test_support;
mod warnings;

use std::path::{Path, PathBuf};

pub use compile_failure::CompileFailure;
pub use dependency_manifest::DependencyManifest;
use input::CompilationInputs;
use source_diagnostic::SourceDiagnostic;
use tracing::{debug, debug_span, info_span};
pub use warnings::Warnings;

use crate::{
  document::{HirDocument, HirSource},
  failures::{self, Failures},
  frontend::{self, ParseError},
  phase::Phase,
  project::{PathResolver, ProjectPath, ProjectSource, SourceSet, config::ConfigWarning},
  publication::Publication,
  semantics::{self, AnalyzeError, SemanticDocument, SemanticError},
  source::SourceId,
  typeset::{self, ComposeError, TypesetOutput},
};

/// 型消去済みの診断 1 件（error・warning 共通の保持形）。
type BoxedDiagnostic = Box<dyn miette::Diagnostic + Send + Sync + 'static>;

/// `compile` の結果。
///
/// `Publication` 以外に組版の中間型は含まない。
#[derive(Debug)]
pub struct Compilation {
  /// 描画直前の確定済み出版物
  pub publication: Publication,
  /// `compile` が読み取った外部資源のパス一覧
  pub dependencies: DependencyManifest,
  /// ユーザーが直せる非致命的な問題の診断（設定・フォント・組版の順）
  pub warnings: Warnings,
  /// 出力 PDF の保存先（組版の成果ではなく検証済み設定から決まる値）
  pub pdf_path: PathBuf,
}

/// `source`、`config_path`、`base_dir`（相対パスの解決基準）から
/// PDF 直前の `Publication` までを 1 回で作る。
///
/// `base_dir` は呼び出し元が実行環境に応じて明示し、本関数はカレントディレクトリを取得しない。
/// 相対 `config_path` は読み込みの前に `base_dir` を基準に解決するため、`Compilation.dependencies.config_path`
/// と診断が示す設定ファイルパスは解決後の値になる。
///
/// # Errors
///
/// 設定・ソース・文献・フォント・画像の読込、パース、意味解決、組版のいずれかに失敗した場合、
/// 1 件以上の error diagnostic を持つ [`CompileFailure`] を返す。失敗するまでに確定した警告は
/// [`CompileFailure::warnings`] に入力の論理順で入っている。
pub fn compile<S: ProjectSource>(
  source: &S,
  config_path: &ProjectPath,
  base_dir: &Path,
) -> Result<Compilation, CompileFailure> {
  let phase = Phase::enter(info_span!(target: Phase::TARGET, "compile"), "compiling the document");

  let mut warnings = Warnings::default();
  let (publication, dependencies, pdf_path) = match run_phases(source, config_path, base_dir, &mut warnings) {
    Ok(outputs) => outputs,
    Err(failure) => return Err(failure.with_warnings(warnings)),
  };

  debug!(
    page_count = publication.pages().len(),
    warning_count = warnings.iter().count(),
    "compiled the document"
  );
  phase.succeed();

  return Ok(Compilation {
    publication,
    dependencies,
    warnings,
    pdf_path,
  });
}

/// 入力読込から組版までの phase を順に実行し、各段が返した警告を段の実行順で `warnings` へ積む。
///
/// 警告は段が失敗しても捨てない — 段が返した警告は、その段や後段が失敗してもその時点で確定しているため。
/// `warnings` へ積むのは各段の戻り値だけで、段の内側から直接積む経路は作らない。
///
/// 戻り値は、描画直前の確定済み出版物・読み取った外部資源のパス一覧・出力 PDF の保存先の組。
///
/// # Errors
///
/// いずれかの phase が失敗した場合に、その phase の失敗を返す。
fn run_phases(
  source: &dyn ProjectSource,
  config_path: &ProjectPath,
  base_dir: &Path,
  warnings: &mut Warnings,
) -> Result<(Publication, DependencyManifest, PathBuf), CompileFailure> {
  let (resolver, config_path) = resolve_config_path(config_path, base_dir);
  let (inputs, config_warnings) = load_inputs(source, &config_path, &resolver);
  warnings.extend(config_warnings);
  let inputs = inputs?;
  let semantic_document = analyze_document(source, &inputs, &resolver)?;
  let (typeset_output, typeset_warnings) = typeset::compose(
    source,
    inputs.config(),
    inputs.style(),
    inputs.geometry(),
    inputs.font_data(),
    &semantic_document,
  );
  // はみ出し警告はソース位置を持つので、帰属するソースの本文を添える（順序は組版が決めたまま）
  for warning in typeset_warnings {
    match warning.source_id() {
      Some(source_id) => warnings.push(SourceDiagnostic::attach(inputs.sources(), source_id, warning)),
      None => warnings.push(warning),
    }
  }
  let TypesetOutput {
    publication,
    image_paths,
  } = typeset_output.map_err(|error| return attribute_compose_error(error, inputs.sources()))?;

  return Ok((
    publication,
    DependencyManifest::collect(&config_path, &inputs, &image_paths),
    inputs.config().output.pdf_path(),
  ));
}

/// `base_dir` から入力パスの resolver を 1 回だけ構築し、`config_path` を同じ規則で解決する。
fn resolve_config_path(config_path: &ProjectPath, base_dir: &Path) -> (PathResolver, ProjectPath) {
  let resolver = PathResolver::new(base_dir);
  let config_path = resolver.resolve(config_path);
  return (resolver, config_path);
}

/// 入力読込 phase を実行する。
///
/// 戻り値は読込の成否と config の警告の組（警告は失敗しても返る）。
///
/// # Errors
///
/// 設定・スタイル・文献・フォント・ソースの読込または検証に失敗した場合に、組の第 1 要素がエラーになる。
fn load_inputs(
  source: &dyn ProjectSource,
  config_path: &ProjectPath,
  resolver: &PathResolver,
) -> (Result<CompilationInputs, CompileFailure>, Vec<ConfigWarning>) {
  let phase = Phase::enter(info_span!(target: Phase::TARGET, "input"), "loading the config and input files");
  let (inputs, config_warnings) = input::load(source, config_path, resolver);
  if inputs.is_ok() {
    debug!(config_path = %config_path, "loaded the inputs");
    phase.succeed();
  }
  return (inputs.map_err(CompileFailure::from), config_warnings);
}

/// 検証済み入力から意味解析済み文書までの 2 phase（frontend / semantics）を実行する。
///
/// # Errors
///
/// パース・意味解析のいずれかに失敗した場合にエラーを返す。
fn analyze_document(
  source: &dyn ProjectSource,
  inputs: &CompilationInputs,
  resolver: &PathResolver,
) -> Result<SemanticDocument, CompileFailure> {
  let document = {
    let phase = Phase::enter(info_span!(target: Phase::TARGET, "frontend"), "parsing the sources");
    let document = parse_project(inputs, resolver)?;
    debug!(
      source_count = document.source_nodes().len(),
      node_count = document.source_nodes().iter().map(Vec::len).sum::<usize>(),
      "parsed the sources"
    );
    phase.succeed();
    document
  };

  let semantic_document = {
    let phase = Phase::enter(info_span!(target: Phase::TARGET, "semantics"), "resolving references and citations");
    let semantic_document = semantics::analyze(source, document, inputs.references(), inputs.style())
      .map_err(|error| return attribute_analyze_error(error, inputs.sources()))?;
    debug!(heading_count = semantic_document.heading_count(), "analyzed the document");
    phase.succeed();
    semantic_document
  };
  return Ok(semantic_document);
}

/// 全ソースをパースし、1 つの文書木（HIR）へまとめる。
///
/// # Errors
///
/// パース・評価エラーが集約して返る場合にエラーを返す。
fn parse_project(inputs: &CompilationInputs, resolver: &PathResolver) -> Result<HirDocument, CompileFailure> {
  let document = HirDocument::assemble(parse_all_sources(inputs.sources(), resolver)?);
  return Ok(document);
}

/// 全ソースをパースし、パース・評価エラーを集約する。
///
/// エラーは宣言順に並べ、先頭（最初に失敗したソースの leaf 診断）を主診断にする。
fn parse_all_sources(sources: &SourceSet, resolver: &PathResolver) -> Result<Vec<HirSource>, CompileFailure> {
  let results = sources
    .iter()
    .map(|(source_id, entry)| {
      let _source = debug_span!("source", source_path = %entry.name).entered();
      return frontend::parse(&entry.content, source_id, resolver)
        .map_err(|error| return attribute_parse_error(error, sources, source_id));
    })
    .collect();
  return failures::collect_in_input_order(results).map_err(|per_source| {
    let flattened = Failures::from_vec(per_source.into_iter().flatten().collect())
      .expect("every element of a non-empty set is itself non-empty, so flattening leaves at least one item");
    return CompileFailure::from_boxed(flattened);
  });
}

/// 1 ソースの `frontend::parse` の失敗へそのソースの本文を添え、出現順の診断の集合にする。
fn attribute_parse_error(error: ParseError, sources: &SourceSet, source_id: SourceId) -> Failures<BoxedDiagnostic> {
  return match error {
    ParseError::Syntax(error) => Failures::single(Box::new(SourceDiagnostic::attach(sources, source_id, error))),
    ParseError::Eval(errors) => errors.map(|error| -> BoxedDiagnostic {
      return Box::new(SourceDiagnostic::attach(sources, source_id, error));
    }),
  };
}

/// `typeset::compose` の失敗を表示可能な診断の集合にする。
///
/// ソース位置を持ちうるのは `\image` のページの選択の誤り・字の欠落・寸法の溢れなので、そのうち要素に帰属するものに
/// だけ、そのソースの本文を添える。
fn attribute_compose_error(error: ComposeError, sources: &SourceSet) -> CompileFailure {
  return match error {
    ComposeError::Typeset(failures) => CompileFailure::from_boxed(failures.map(|error| {
      let source_id = error.source_id();
      return attach_if_located(sources, source_id, error);
    })),
    ComposeError::Glyphs(failures) => CompileFailure::from_boxed(failures.map(|error| {
      let source_id = error.source_id();
      return attach_if_located(sources, source_id, error);
    })),
    ComposeError::Dimension(error) => match error.source_id() {
      Some(source_id) => CompileFailure::single(SourceDiagnostic::attach(sources, source_id, error)),
      None => CompileFailure::single(error),
    },
  };
}

/// `source_id` が `Some` の診断にだけ、そのソースの本文を添えて箱に入れる。
fn attach_if_located<E: miette::Diagnostic + Send + Sync + 'static>(
  sources: &SourceSet,
  source_id: Option<SourceId>,
  error: E,
) -> BoxedDiagnostic {
  return match source_id {
    Some(source_id) => Box::new(SourceDiagnostic::attach(sources, source_id, error)),
    None => Box::new(error),
  };
}

/// `semantics::analyze` のエラーへソース本文を添え、表示可能な診断の集合にする。
///
/// CSL 由来（`CitationStyle`）はそれ自身が leaf 診断なのでそのまま運ぶ。
fn attribute_analyze_error(error: AnalyzeError, sources: &SourceSet) -> CompileFailure {
  return match error {
    AnalyzeError::CitationStyle(error) => CompileFailure::single(error),
    AnalyzeError::Semantic(errors) => {
      CompileFailure::from(errors.map(|error| return attach_semantic_error(sources, error)))
    },
  };
}

/// 意味解析の診断 1 件へ、帰属するソースの本文と、別ソースにある関連位置（そのソースの本文付き）を添える。
///
/// 関連位置を持つかどうか・その文言は semantics が決め（`SemanticError::related_elsewhere`）、
/// ここは確定 ID で本文を引いて添えるだけ。
fn attach_semantic_error(sources: &SourceSet, error: SemanticError) -> SourceDiagnostic<SemanticError> {
  let elsewhere = error.related_elsewhere();
  let diagnostic = SourceDiagnostic::attach(sources, error.source_id(), error);
  return match elsewhere {
    Some(note) => diagnostic.with_related_in(sources, note.source_id(), note),
    None => diagnostic,
  };
}
