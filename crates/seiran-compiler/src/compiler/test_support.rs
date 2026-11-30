//! compiler 配下のテストが共有する fixture プロジェクトの組み立て
//!
//! ここで組んだ `MemoryProjectSource` を production と同じ入口（`compile` / [`TestProject::layout`]）へ
//! 渡すので、テストも `input::load` の読込順序と横断検証を必ず通る。
//!
//! # パスの扱い
//!
//! 実バイト列はワークスペースルート基準の絶対パスで読み、`MemoryProjectSource` へは
//! `base_dir` を前置したキーで登録する。既定の `base_dir` は空パスなので、登録キーも
//! `config.toml` が解決したパスも `crates/seiran-compiler/tests/...` のようなワークスペース相対の
//! ままになる（診断に出るソース名が実行環境に依存しない）。`set_current_dir` は使わない。
//!
//! adapter 同値テストのように `FilesystemProjectSource` と同じ入力を要求する場合だけ
//! [`TestProjectBuilder::absolute_base_dir`] で `base_dir` をワークスペースルートにし、
//! 両 adapter が同じ絶対パスを引くようにする。
//!
//! 画像（`\image{...}` の字面）もソース・フォントと同じ規則で `base_dir` を前置したキーで登録する
//! （frontend が同じ規則で解決するため）。既定の `sources`（fixture config.toml の `cite.sei` +
//! `figure.sei`）を使う場合は `figure.sei` が参照する画像を builder が [`FIGURE_IMAGE_ASSETS`] として
//! 自動登録するので、呼び出し側の明示登録は不要。`sources` を [`TestProjectBuilder::sources`] で
//! 差し替えた場合はこの自動登録が働かないので、画像は [`TestProjectBuilder::asset`] /
//! [`TestProjectBuilder::assets`] で明示登録する。
//!
//! # 設定の上書き
//!
//! config.toml / style.toml の差分はどちらも**生の TOML テーブルへ 1 回だけ**適用する。上書きした値も
//! `input::load` が本番と同じ deserialize・検証で読み直すので、キー名の打ち間違い（`deny_unknown_fields`）
//! や型違いはテストの失敗として現れる。上書きが 1 つも無いファイルは
//! 実ファイルのテキストをそのまま登録する（再直列化を挟まない）。
//!
//! # スナップショット比較の直列化
//!
//! insta の `glob!` が回っている間は、別スレッドのテストのスナップショット不一致もその glob の失敗として
//! 数えられ、不一致を出したテスト自身は成功扱いになる（失敗の集約先が process 全体で 1 つ）。glob で回す
//! テストと他のスナップショット比較は [`SNAPSHOT_LOCK`] を握って直列にする。

use std::{
  collections::HashSet,
  fs,
  path::{Path, PathBuf},
  sync::{Mutex, MutexGuard, PoisonError},
};

use crate::{
  compiler::{self, Compilation, CompileFailure},
  project::{MemoryProjectSource, ProjectPath},
  typeset::{self, LaidOutDocument},
};

/// fixture の設定ファイル（ワークスペースルート相対）。
const CONFIG_REL: &str = "crates/seiran-compiler/tests/config/config.toml";

/// insta のスナップショット比較を直列にする lock（module doc「スナップショット比較の直列化」）。
static SNAPSHOT_LOCK: Mutex<()> = Mutex::new(());

/// [`SNAPSHOT_LOCK`] を握る。比較の失敗（panic）で毒されても、守るのは実行の順序だけなので握り直す。
pub(super) fn lock_snapshots() -> MutexGuard<'static, ()> {
  return SNAPSHOT_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
}

/// [`TestProjectBuilder::source_text`] のソースを登録するワークスペース相対パス（実在しないファイル名）
const INLINE_SOURCE_REL: &str = "tests/text/inline.sei";

/// `figure.sei` が参照する画像 fixture（`\image{...}` の字面と同じ、ワークスペース相対）。
pub(super) const FIGURE_IMAGE_ASSETS: &[&str] = &[
  "./tests/image/testimage1.jpg",
  "./tests/image/testimage2.jpg",
  "./tests/image/testimage3.jpg",
  "./tests/image/testimage4.png",
  "./tests/image/testimage5.png",
  "./tests/image/testimage6.svg",
  "./tests/image/vector1.pdf",
  "./tests/image/vector2.pdf",
];

/// `subfigure.sei` が参照する画像 fixture（縮小の費用が無いベクタだけ。`\image{...}` の字面と同じ、ワークスペース相対）。
const SUBFIGURE_IMAGE_ASSETS: &[&str] = &[
  "./tests/image/testimage6.svg",
  "./tests/image/vector1.pdf",
  "./tests/image/vector2.pdf",
];

/// golden の fixture `name` が参照する画像 fixture
fn fixture_assets(name: &str) -> &'static [&'static str] {
  return match name {
    "subfigure" => SUBFIGURE_IMAGE_ASSETS,
    _ => &[],
  };
}

/// 設定ファイル（config.toml / style.toml）の生テーブルへの上書き。
type TomlOverride = Box<dyn Fn(&mut toml::value::Table)>;

/// ワークスペースルートを返す。
fn workspace_root() -> PathBuf {
  return Path::new(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(2)
    .expect("crates/seiran-compiler の 2 階層上がワークスペースルート")
    .to_path_buf();
}

/// `[section]` の `key` へ値を設定する（テーブルが無ければ作る）。
///
/// 長さ・色・テンプレート・列挙は style.toml / config.toml に書くのと同じ文字列で渡す（`"45mm"` /
/// `"per_page"` / `"{title}"`）。
pub(super) fn set(table: &mut toml::value::Table, section: &str, key: &str, value: impl Into<toml::Value>) {
  section_mut(table, section).insert(key.to_string(), value.into());
}

/// style.toml の `[heading.<level>]` に `key` を設定する（無ければ作る）。
pub(super) fn set_heading(table: &mut toml::value::Table, level: &str, key: &str, value: impl Into<toml::Value>) {
  section_mut(section_mut(table, "heading"), level).insert(key.to_string(), value.into());
}

/// style.toml の `[math.block]` に `key` を設定する（無ければ作る）。
pub(super) fn set_math_block(table: &mut toml::value::Table, key: &str, value: impl Into<toml::Value>) {
  section_mut(section_mut(table, "math"), "block").insert(key.to_string(), value.into());
}

/// `[section]` から `key` を取り除く（既定値へ戻す・任意項目を未設定にする）。
pub(super) fn remove(table: &mut toml::value::Table, section: &str, key: &str) {
  section_mut(table, section).remove(key);
}

/// `[section]` のテーブルを返す（無ければ空で作る）。
fn section_mut<'a>(table: &'a mut toml::value::Table, section: &str) -> &'a mut toml::value::Table {
  return table
    .entry(section)
    .or_insert_with(|| return toml::Value::Table(toml::value::Table::new()))
    .as_table_mut()
    .unwrap_or_else(|| panic!("[{section}] はテーブルのはず"));
}

/// テストが [`Self::compile`] / [`Self::layout`] へ渡す fixture プロジェクト。
pub(super) struct TestProject {
  /// 登録済みの資源だけを持つ入力 seam
  source: MemoryProjectSource,
  /// `compile` へ渡す設定ファイルパス
  config_path: ProjectPath,
  /// 相対パス解決の基準ディレクトリ
  base_dir: PathBuf,
}

impl TestProject {
  /// fixture の既定値から組み立てを始める。
  pub(super) fn builder() -> TestProjectBuilder { return TestProjectBuilder::new(); }

  /// production の公開入口をそのまま呼ぶ。
  ///
  /// # Errors
  ///
  /// コンパイルのいずれかの phase が失敗した場合にエラーを返す。
  pub(super) fn compile(&self) -> Result<Compilation, CompileFailure> {
    return compiler::compile(&self.source, &self.config_path, &self.base_dir);
  }

  /// 失敗することを期待して `compile` を呼び、その診断を返す。
  pub(super) fn compile_err(&self) -> CompileFailure {
    return match self.compile() {
      Ok(_) => panic!("このケースは失敗するはず"),
      Err(failure) => failure,
    };
  }

  /// 入力読込から組版までを production と同じ実装で通し、組版中間表現を取り出す。
  ///
  /// phase の処理を再実装しないので、`input::load` の横断検証も組版の段順序も迂回できない。
  ///
  /// # Errors
  ///
  /// 入力読込または組版までのいずれかの phase が失敗した場合にエラーを返す。
  pub(super) fn layout(&self) -> Result<LaidOutDocument, CompileFailure> {
    let (resolver, config_path) = compiler::resolve_config_path(&self.config_path, &self.base_dir);
    let (inputs, _config_warnings) = compiler::load_inputs(&self.source, &config_path, &resolver);
    let inputs = inputs?;
    let semantic_document = compiler::analyze_document(&self.source, &inputs, &resolver)?;
    return typeset::layout_for_test(
      &self.source,
      inputs.config(),
      inputs.style(),
      inputs.geometry(),
      inputs.font_data(),
      &semantic_document,
    )
    .map_err(|error| return compiler::attribute_compose_error(error, inputs.sources()));
  }

  /// 組版に成功することを期待して `layout` を呼ぶ。
  pub(super) fn laid_out(&self) -> LaidOutDocument {
    return self
      .layout()
      .unwrap_or_else(|failure| panic!("fixture の組版は成功するはず: {:?}", failure.into_report()));
  }

  /// `compile` へ渡している設定ファイルパス。
  pub(super) fn config_path(&self) -> &ProjectPath { return &self.config_path; }

  /// `compile` へ渡している相対パス解決の基準ディレクトリ。
  pub(super) fn base_dir(&self) -> &Path { return &self.base_dir; }
}

/// [`TestProject`] の組み立て（差分は宣言順に適用される）。
pub(super) struct TestProjectBuilder {
  /// 登録キーと相対パス解決の基準（既定は空パス＝ワークスペース相対のまま）
  base_dir: PathBuf,
  /// `sources` の差し替え（`None` なら fixture config.toml の値をそのまま使う）
  sources: Option<Vec<String>>,
  /// [`TestProjectBuilder::source_text`] で与えた本文（`None` ならソースはファイルから読む）
  inline_source: Option<String>,
  /// config.toml の生テーブルへの上書き
  config_overrides: Vec<TomlOverride>,
  /// style.toml の生テーブルへの上書き
  style_overrides: Vec<TomlOverride>,
  /// ワークスペース相対で書く資源（画像）。登録キーは他と同じく `base_dir` を前置する
  assets: Vec<PathBuf>,
  /// フォントの実バイト列の差し替え（ワークスペース相対パスと中身）。fixture のフォントを登録したあとで上書きする
  font_bytes: Vec<(PathBuf, Vec<u8>)>,
}

impl TestProjectBuilder {
  /// 既定値（fixture の config.toml / style.toml / references.toml、`base_dir` は空パス）で始める。
  fn new() -> Self {
    return TestProjectBuilder {
      base_dir: PathBuf::new(),
      sources: None,
      inline_source: None,
      config_overrides: Vec::new(),
      style_overrides: Vec::new(),
      assets: Vec::new(),
      font_bytes: Vec::new(),
    };
  }

  /// `base_dir` をワークスペースルート（絶対パス）にする。
  pub(super) fn absolute_base_dir(mut self) -> Self {
    self.base_dir = workspace_root();
    return self;
  }

  /// `sources` を差し替える（ワークスペースルート相対で書く）。
  pub(super) fn sources(mut self, sources: &[&str]) -> Self {
    self.sources = Some(sources.iter().map(|source| return (*source).to_string()).collect());
    return self;
  }

  /// ソースを本文 `text` 1 本に差し替える（ファイルを置かずに組む比較テスト用）。
  pub(super) fn source_text(mut self, text: &str) -> Self {
    self.sources = Some(vec![INLINE_SOURCE_REL.to_string()]);
    self.inline_source = Some(text.to_string());
    return self;
  }

  /// config.toml の生テーブルへ差分を適用する。
  pub(super) fn config_toml(mut self, apply: impl Fn(&mut toml::value::Table) + 'static) -> Self {
    self.config_overrides.push(Box::new(apply));
    return self;
  }

  /// style.toml の生テーブルへ差分を適用する。
  pub(super) fn style_toml(mut self, apply: impl Fn(&mut toml::value::Table) + 'static) -> Self {
    self.style_overrides.push(Box::new(apply));
    return self;
  }

  /// 画像等をワークスペース相対パスで登録する（`\image{...}` の字面と同じ文字列を渡す）。
  pub(super) fn asset(mut self, path: &str) -> Self {
    self.assets.push(PathBuf::from(path));
    return self;
  }

  /// 複数の資源をまとめて登録する。
  pub(super) fn assets(mut self, paths: &[&str]) -> Self {
    for path in paths {
      self = self.asset(path);
    }
    return self;
  }

  /// fixture の config.toml が指すフォント `path`（ワークスペース相対）を、実ファイルではなく `bytes` で登録する。
  pub(super) fn font_bytes(mut self, path: &str, bytes: Vec<u8>) -> Self {
    self.font_bytes.push((PathBuf::from(path), bytes));
    return self;
  }

  /// golden fixture 名に対応する既定の入力（`sources` と機能有効化の差分）を適用する。
  pub(super) fn golden_fixture(self, name: &str) -> Self {
    let name = name.to_string();
    let fixture = name.clone();
    return self
      .sources(&[&format!("tests/text/{name}.sei")])
      .assets(fixture_assets(&name))
      .config_toml(move |table| apply_fixture_config_overrides(&fixture, table))
      .style_toml(move |table| apply_fixture_style_overrides(&name, table));
  }

  /// 資源を登録した [`TestProject`] を組み立てる。
  pub(super) fn build(self) -> TestProject {
    let root = workspace_root();
    assert!(
      root.join("vendor/fonts").is_dir(),
      "golden テストの資産 vendor/ が未取得です。tools/fetch-test-assets.sh を実行してください"
    );

    let config_text = fs::read_to_string(root.join(CONFIG_REL)).expect("fixture config.toml を読めるはず");
    let mut table: toml::value::Table = config_text.parse().expect("fixture config.toml をパースできるはず");
    let mut config_changed = false;
    if let Some(sources) = &self.sources {
      table.insert(
        "sources".to_string(),
        toml::Value::Array(sources.iter().map(|source| return toml::Value::String(source.clone())).collect()),
      );
      config_changed = true;
    }
    for apply in &self.config_overrides {
      apply(&mut table);
      config_changed = true;
    }
    let config_text = if config_changed {
      toml::to_string(&table).expect("config.toml を再直列化できるはず")
    } else {
      config_text
    };

    let style_rel = string_field(&table, "style_path").expect("fixture config.toml は style_path を持つはず");
    let references_rel =
      string_field(&table, "references_path").expect("fixture config.toml は references_path を持つはず");
    let style_text = fs::read_to_string(root.join(&style_rel)).expect("fixture style.toml を読めるはず");
    let mut style_table: toml::value::Table = style_text.parse().expect("fixture style.toml をパースできるはず");
    for apply in &self.style_overrides {
      apply(&mut style_table);
    }
    let style_text = if self.style_overrides.is_empty() {
      style_text
    } else {
      toml::to_string(&style_table).expect("style.toml を再直列化できるはず")
    };

    let mut source = MemoryProjectSource::new()
      .with_text(self.key(CONFIG_REL), config_text)
      .with_text(self.key(&style_rel), style_text)
      .with_text(
        self.key(&references_rel),
        fs::read_to_string(root.join(&references_rel)).expect("fixture references.toml を読めるはず"),
      );

    // ソースは実在するものだけを登録する（欠落ソースの診断を検証するテストがあるため）
    for source_rel in string_array_field(&table, "sources") {
      if let Ok(text) = fs::read_to_string(root.join(&source_rel)) {
        source = source.with_text(self.key(&source_rel), text);
      }
    }
    if let Some(text) = &self.inline_source {
      source = source.with_text(self.key(INLINE_SOURCE_REL), text);
    }

    source = self.register_fonts(source, &root, &table);
    // `with_bytes` は同じキーを上書きするので、実ファイルを登録したあとで差し替える
    for (path, bytes) in &self.font_bytes {
      source = source.with_bytes(self.key(path), bytes.clone());
    }

    let reference = style_table.get("reference").and_then(toml::Value::as_table);
    for key in ["csl_path", "locale_path"] {
      let Some(path) = reference.and_then(|reference| return string_field(reference, key)) else {
        continue;
      };
      let bytes = fs::read(root.join(&path)).unwrap_or_else(|error| panic!("CSL 資産を読めるはず: {path}: {error}"));
      // `style.toml` が持つ CSL パスも他の資源と同じくワークスペース相対なので、同じ規則で前置する
      source = source.with_bytes(self.key(ProjectPath::new(&path)), bytes);
    }

    for asset in &self.assets_to_register() {
      let bytes =
        fs::read(root.join(asset)).unwrap_or_else(|error| panic!("資産を読めるはず: {}: {error}", asset.display()));
      source = source.with_bytes(self.key(asset), bytes);
    }

    return TestProject {
      source,
      config_path: ProjectPath::new(self.key(CONFIG_REL)),
      base_dir: self.base_dir,
    };
  }

  /// `config.toml` の `[font_configs.*]` が指すフォントを実バイト列で登録する（同じパスは 1 回だけ）。
  fn register_fonts(
    &self,
    mut source: MemoryProjectSource,
    root: &Path,
    table: &toml::value::Table,
  ) -> MemoryProjectSource {
    let font_configs = table
      .get("font_configs")
      .and_then(|value| return value.as_table())
      .expect("fixture config.toml は [font_configs.*] を持つはず");
    let mut registered: HashSet<PathBuf> = HashSet::new();
    // 本文用の種別は候補の配列（`[[font_configs.<種別>]]`）、`math` は単一テーブル
    let candidates = font_configs.values().flat_map(|entry| match entry {
      toml::Value::Array(candidates) => return candidates.iter().collect::<Vec<_>>(),
      single => return vec![single],
    });
    for entry in candidates {
      let Some(font_path) =
        entry.as_table().and_then(|font| return font.get("font_path")).and_then(|v| return v.as_str())
      else {
        continue;
      };
      let key = self.key(font_path);
      if registered.insert(key.clone()) {
        let bytes =
          fs::read(root.join(font_path)).unwrap_or_else(|error| panic!("フォントを読めるはず: {font_path}: {error}"));
        source = source.with_bytes(&key, bytes);
      }
    }
    return source;
  }

  /// 登録する資産の一覧（明示登録 `self.assets` に加え、`sources` が既定のままなら
  /// `FIGURE_IMAGE_ASSETS` も足す。重複除去済み）。
  fn assets_to_register(&self) -> Vec<PathBuf> {
    let mut assets = self.assets.clone();
    if self.sources.is_none() {
      assets.extend(FIGURE_IMAGE_ASSETS.iter().map(PathBuf::from));
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();
    assets.retain(|path| return seen.insert(path.clone()));
    return assets;
  }

  /// ワークスペース相対パスから `MemoryProjectSource` の登録キーを作る。
  fn key(&self, relative: impl AsRef<Path>) -> PathBuf { return self.base_dir.join(relative); }
}

/// テーブル直下の文字列フィールドを取り出す。
fn string_field(table: &toml::value::Table, key: &str) -> Option<String> {
  return table.get(key).and_then(|value| return value.as_str()).map(str::to_string);
}

/// テーブル直下の文字列配列フィールドを取り出す。
fn string_array_field(table: &toml::value::Table, key: &str) -> Vec<String> {
  return table.get(key).and_then(|value| return value.as_array()).map_or_default(|values| {
    return values.iter().filter_map(|value| return value.as_str()).map(str::to_string).collect();
  });
}

/// 検証対象の機能に必要な style 差分を fixture 名ごとに適用する。
fn apply_fixture_style_overrides(name: &str, table: &mut toml::value::Table) {
  match name {
    "title_page" => {
      set(table, "title_page", "enabled", true);
      set(table, "header", "left", "{title}");
      set(table, "header", "right", "{page} / {pages}");
      set(table, "footer", "center", "{page}");
    },
    // 既定はリーダー無しなので、リーダーの充填を golden で見るためにドットを明示する
    "toc" => {
      set(table, "toc", "enabled", true);
      set(table, "toc", "leader", ".");
    },
    // 見出しの中の \hyperref が目次の行でリンクにならず、本文の内部リンクにはリンク色が付くことを見る
    "hyperref_internal" => {
      set(table, "toc", "enabled", true);
      set(table, "hyperref", "link_color", "#0000ff");
    },
    // 番号ごとのリンクにだけリンク色が付き、目次の行にはリンクが無いことを見る。
    // 本文幅を狭めるのは、長い \refs を折り返して番号と指す先の対応が行をまたいでも保たれることを見るため
    "refs" => {
      set(table, "toc", "enabled", true);
      set(table, "hyperref", "link_color", "#0000ff");
      set(table, "page", "margin_left", "190mm");
      set(table, "page", "margin_right", "190mm");
    },
    // 題目に数式・装飾・リンクを含む目次。本文のリンク色との対比で、目次の行にリンク色が付かないことを見る
    "toc_inline" => {
      set(table, "toc", "enabled", true);
      set(table, "toc", "leader", ".");
      set(table, "hyperref", "link_color", "#0000ff");
      set(table, "hyperref", "url_color", "#008000");
      set(table, "hyperref", "cite_color", "#800080");
    },
    // 章・付録の後ろと部の後ろの書誌。しおりと目次で書誌が本文の最上位の区分（付録・部）と同じ深さに並ぶことを見る
    "bibliography_after_appendix" | "bibliography_after_part" => set(table, "toc", "enabled", true),
    // 章・節の題目を柱に組む。本文のリンク色との対比で、柱にリンク色が付かないことを見る
    "running_heads" => {
      set(table, "header", "left", "{chapter}");
      set(table, "header", "right", "{section}");
      set(table, "footer", "center", "{page}");
      set(table, "hyperref", "link_color", "#0000ff");
    },
    // ページ番号なしの目次でエントリを中央、題目を節見出しの揃え（右）に寄せた版面。深さ 3 まで載せて字下げを出す
    "toc_center" => {
      set(table, "toc", "enabled", true);
      set(table, "toc", "show_page_numbers", false);
      set(table, "toc", "alignment", "center");
      set(table, "toc", "max_depth", 4);
      set_heading(table, "section", "alignment", "right");
    },
    // 数値を本文用の枠の書体と、既定と違う小数点・桁区切り・4 桁区切りで組む版面（STIX Two Text は U+22C5 を持たないので積の記号は既定の times）
    // 長い数値・単位・量が行末をまたぐ行長（箱の中で折り返さないことを見る）
    "num" | "unit" | "qty" => set_page_margins(table, "250mm", "99pt"),
    // 量を本文用の枠の書体・数値と単位の間を太アキ・分母 slash で組む版面（STIX Two Text は U+22C5 を持たないので積は既定の
    // thin のまま）。行長は num と同じ
    "qty_text_typeface" => {
      set_page_margins(table, "250mm", "99pt");
      set(table, "quantity", "typeface", "serif");
      set(table, "quantity", "number_unit_separator", "thick");
      set(table, "quantity", "negative_exponent", "slash");
    },
    "num_text_typeface" => {
      set_page_margins(table, "250mm", "99pt");
      set(table, "quantity", "typeface", "serif");
      set(table, "quantity", "decimal_marker", "comma");
      set(table, "quantity", "digit_group_separator", "period");
      set(table, "quantity", "group_four_digits", true);
    },
    // 単位を積 dot と分母 slash・本文用の枠の書体と分母 slash で組む版面（STIX Two Text は U+22C5 を持たないので、本文用の
    // 枠の版では積を既定の thin のままにする）。行長は num と同じ
    "unit_slash_dot" => {
      set_page_margins(table, "250mm", "99pt");
      set(table, "quantity", "unit_product", "dot");
      set(table, "quantity", "negative_exponent", "slash");
    },
    "unit_text_typeface" => {
      set_page_margins(table, "250mm", "99pt");
      set(table, "quantity", "typeface", "serif");
      set(table, "quantity", "negative_exponent", "slash");
    },
    // 番号書式がリセット関係に無いカウンタを参照する版面（表・数式は節で、定理は節でリセットしつつ章も表示する）
    "counter_format" => {
      for counter in ["table", "equation"] {
        section_mut(section_mut(table, "counters"), counter)
          .insert("number_format".to_string(), "{section}.{n}".into());
      }
      let theorem = section_mut(section_mut(table, "theorems"), "theorem");
      theorem.insert("reset_by".to_string(), "section".into());
      theorem.insert("number_format".to_string(), "{chapter}.{section}.{n}".into());
    },
    "index_ranges" => set(table, "index", "collapse_page_ranges", true),
    "index_groups" => set(table, "index", "group_headings", true),
    // 区分見出しありの 2 段組み索引で、エントリと区分見出しを右、題目を中央に寄せた版面。本文高を約 62mm に縮めて
    // 索引を 2 段目まで流す（各段の右端が基準になることを 2 段とも確かめる）
    "index_right" => {
      set(table, "index", "group_headings", true);
      set(table, "index", "alignment", "right");
      set(table, "index", "title_alignment", "center");
      set_page_margins(table, "85mm", "390mm");
    },
    "hyphenation" | "table_wrap_hyphenation" => {
      set(table, "page", "margin_left", "275mm");
      set(table, "page", "margin_right", "275mm");
    },
    // 代替の字を含む段落を数行に折り返させる行長
    "font_fallback" => {
      set(table, "page", "margin_left", "250mm");
      set(table, "page", "margin_right", "250mm");
    },
    // 外部リンクの中の数式がリンク色を継ぐことを見るため、リンク色を指定した版面
    "math_color" => set(table, "hyperref", "url_color", "#0000ff"),
    // 本文 2 段組みで左段・右段の両方に脚注が着地する版面
    "footnote_columns" => {
      set(table, "columns", "count", 2);
      set_page_margins(table, "10mm", "10mm");
    },
    // ページ単位採番が複数ページにまたがる版面
    "footnote_per_page" => {
      set(table, "footnote", "numbering", "per_page");
      set_page_margins(table, "20mm", "15mm");
    },
    // 1 個の脚注が収まらず繰越が連鎖する版面（`footnote_split`）と、そこへ長い表を足して
    // ページ跨ぎも起こす版面（`index_split`、索引語の出現ページ帰属の検証用。`table_footnote` は表セルの脚注の配置用）
    "footnote_split" | "index_split" | "table_footnote" => set_page_margins(table, "15mm", "12mm"),
    // 本文は中央、1 レベルだけ見出しを左へ戻した版面
    "text_center" => {
      set(table, "text", "alignment", "center");
      set_heading(table, "subsection", "alignment", "left");
    },
    // 本文は右、節見出しだけ中央の版面
    "text_right" => {
      set(table, "text", "alignment", "right");
      set_heading(table, "section", "alignment", "center");
    },
    // 本文は既定の両端揃えのまま、寄せ環境の中で 1 レベルだけ見出しの揃えを指定した版面。行長を狭めて段落を
    // 複数行に折り返させる
    "flush" => {
      set_heading(table, "paragraph", "alignment", "left");
      set(table, "page", "margin_left", "250mm");
      set(table, "page", "margin_right", "250mm");
    },
    // 句読点のぶら下げを有効にし、本文幅を 12pt の仮名 9 字（108pt）に、引用の利用幅を 7 字に揃えて溢れる位置を決める版面
    "hanging_punctuation" => {
      set(table, "text", "hanging_punctuation", true);
      set(table, "page", "margin_left", "20pt");
      set(table, "page", "margin_right", "20pt");
      set(table, "quote", "indent", "12pt");
    },
    // 行頭の始め括弧に二分を残し（段落先頭・行頭とも）、字下げ 1 字・本文幅を 12pt の仮名 9 字（108pt）にした版面
    "open_bracket_half" => {
      set(table, "text", "open_bracket_paragraph_start", "half");
      set(table, "text", "open_bracket_line_start", "half");
      set(table, "text", "first_line_indent", "12pt");
      set(table, "page", "margin_left", "20pt");
      set(table, "page", "margin_right", "20pt");
    },
    // 本文幅を 105pt（12pt の仮名 8.75 字）に狭め、和文の両端揃えで行の伸縮を起こす版面。`_uniform` は約物アキ調整を切る
    "line_adjustment" | "line_adjustment_uniform" => {
      set(table, "page", "margin_left", "20pt");
      set(table, "page", "margin_right", "20pt");
      if name == "line_adjustment_uniform" {
        set(table, "text", "punctuation_spacing", false);
      }
    },
    // 左右余白 20pt。line_fitness は本文幅を 260pt に狭め、両端揃えの段落で隣接行の疎密差が出る版面。
    // short_last_line は本文 12pt で 1 行およそ 41 字の版面
    "line_fitness" | "short_last_line" => {
      set(table, "page", "margin_left", "20pt");
      set(table, "page", "margin_right", "20pt");
    },
    // 2 段組み・本文 10pt・字下げ 1 字。1 段およそ 12 字で、字を送ると字間が伸長限界を超える版面
    "short_last_line_columns" => {
      set(table, "columns", "count", 2);
      set(table, "page", "margin_left", "20pt");
      set(table, "page", "margin_right", "20pt");
      set(table, "text", "font_size", "10pt");
      set(table, "text", "first_line_indent", "10pt");
    },
    _ => {},
  }
}

/// style.toml の `[page]` の余白 4 辺を左右・上下の 2 値で設定する。
fn set_page_margins(table: &mut toml::value::Table, horizontal: &str, vertical: &str) {
  set(table, "page", "margin_left", horizontal);
  set(table, "page", "margin_right", horizontal);
  set(table, "page", "margin_top", vertical);
  set(table, "page", "margin_bottom", vertical);
}

/// 検証対象の機能に必要な config 差分を fixture 名ごとに適用する。
fn apply_fixture_config_overrides(name: &str, table: &mut toml::value::Table) {
  match name {
    "hyphenation" | "table_wrap_hyphenation" => set(table, "document", "language", "en"),
    "footnote_columns" => {
      set(table, "pdf", "width", "120mm");
      set(table, "pdf", "height", "60mm");
    },
    "footnote_per_page" => {
      set(table, "pdf", "width", "150mm");
      set(table, "pdf", "height", "130mm");
    },
    "footnote_split" | "index_split" | "table_footnote" => {
      set(table, "pdf", "width", "120mm");
      set(table, "pdf", "height", "85mm");
    },
    // 左右余白 20pt と合わせて本文幅を 108pt にする用紙幅
    "hanging_punctuation" | "open_bracket_half" => set(table, "pdf", "width", "148pt"),
    // 左右余白 20pt と合わせて本文幅を 105pt にする用紙幅
    "line_adjustment" | "line_adjustment_uniform" => set(table, "pdf", "width", "145pt"),
    // 左右余白 20pt と合わせて本文幅を 260pt にする用紙幅
    "line_fitness" | "short_last_line_columns" => set(table, "pdf", "width", "300pt"),
    // 左右余白 20pt と合わせて本文幅を 500pt にする用紙幅
    "short_last_line" => set(table, "pdf", "width", "540pt"),
    // serif は先頭の STIX Two Text の後ろに sans_serif と同じ Noto Sans を足し、japanese_serif は先頭を
    // japanese_monospace と同じ Source Han Code JP にして既存の Noto Serif JP を 2 つ目へ回す（先頭のままでは代替が起きない）
    "font_fallback" => {
      let sans_serif = font_candidate(table, "sans_serif", 0);
      font_candidates(table, "serif").push(sans_serif);
      let japanese_monospace = font_candidate(table, "japanese_monospace", 0);
      font_candidates(table, "japanese_serif").insert(0, japanese_monospace);
    },
    // sources をまたぐ \ref を見るため、2 本目のソースを足す
    "ref" => table
      .get_mut("sources")
      .and_then(toml::Value::as_array_mut)
      .expect("golden_fixture は config 差分の前に sources を入れるはず")
      .push("tests/text/ref/second.sei".into()),
    _ => {},
  }
}

/// config.toml の本文用 `[[font_configs.<font_type>]]` の候補の配列を返す。
pub(super) fn font_candidates<'a>(table: &'a mut toml::value::Table, font_type: &str) -> &'a mut Vec<toml::Value> {
  return section_mut(table, "font_configs")
    .get_mut(font_type)
    .and_then(toml::Value::as_array_mut)
    .unwrap_or_else(|| panic!("fixture config.toml は [[font_configs.{font_type}]] を持つはず"));
}

/// config.toml の本文用 `[[font_configs.<font_type>]]` の `index` 番目の候補の複製を返す。
fn font_candidate(table: &mut toml::value::Table, font_type: &str, index: usize) -> toml::Value {
  return font_candidates(table, font_type)
    .get(index)
    .cloned()
    .unwrap_or_else(|| panic!("fixture config.toml の [[font_configs.{font_type}]] は {index} 番目の候補を持つはず"));
}
