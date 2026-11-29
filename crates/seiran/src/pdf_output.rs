//! PDF バイト列の保存（atomic write と、ログ出力先・入力ファイルとの衝突検査）
//!
//! 保存先の指定で `--log-file` のログや `compile` が読んだ入力が壊れないことをここで担保する。

mod error;

use std::{
  fs,
  io::{self, Write},
  path::{Path, PathBuf},
};

use error::WriteError;

/// PDF バイト列を `pdf_path` へ atomic に書き出す。
///
/// 保存先と同じディレクトリに一時ファイルを作ってから rename する（cross-filesystem の
/// rename は atomic にならないため、保存先ディレクトリ内に一時ファイルを作ることが必須）。
/// 一時ファイル自体がログファイルを壊すことはない — `NamedTempFile` は `O_EXCL` で乱数名を取るので、
/// 既に存在するログファイルの名前を掴めない。
///
/// # Errors
///
/// 出力ディレクトリを作れない、保存先がログの出力先かいずれかの入力と同じ、比較用のパスを解決できない、
/// 書き込みまたは rename に失敗したとき [`WriteError`] を返す。
pub(super) fn write_pdf_atomically<'input>(
  pdf_path: &Path,
  bytes: &[u8],
  log_path: Option<&Path>,
  input_paths: impl IntoIterator<Item = &'input Path>,
) -> miette::Result<()> {
  let output_dir = pdf_path.parent().unwrap_or_else(|| return Path::new("."));
  fs::create_dir_all(output_dir).map_err(|source| {
    return WriteError::CreateOutputDir {
      path: output_dir.display().to_string(),
      source,
    };
  })?;
  // 書き出す前に確かめる — 保存してしまってからでは、衝突していたログや入力の内容は既に失われている。
  ensure_no_collision(pdf_path, log_path, input_paths)?;

  let mut tmp_file = tempfile::NamedTempFile::new_in(output_dir).map_err(|source| {
    return WriteError::WritePdf {
      path: pdf_path.display().to_string(),
      source,
    };
  })?;
  tmp_file.write_all(bytes).map_err(|source| {
    return WriteError::WritePdf {
      path: pdf_path.display().to_string(),
      source,
    };
  })?;
  tmp_file.persist(pdf_path).map_err(|error| {
    return WriteError::WritePdf {
      path: pdf_path.display().to_string(),
      source: error.error,
    };
  })?;
  tracing::debug!(output_path = %pdf_path.display(), byte_count = bytes.len(), "wrote the PDF");
  return Ok(());
}

/// PDF の保存先がログの出力先とも入力のどれとも同じ実体を指していないか確かめる。
///
/// 文字列比較では足りない — 相対表記の綴り違いや symlink 越しの同一パスを見抜けないため、すべて
/// canonicalize してから比べる。保存先は 1 つなので、最初に見つかった衝突だけを返す。
fn ensure_no_collision<'input>(
  pdf_path: &Path,
  log_path: Option<&Path>,
  input_paths: impl IntoIterator<Item = &'input Path>,
) -> Result<(), WriteError> {
  let resolved_pdf = resolve_for_compare(pdf_path)?;
  if let Some(log_path) = log_path
    && resolve_for_compare(log_path)? == resolved_pdf
  {
    return Err(WriteError::LogPathCollision {
      path: pdf_path.display().to_string(),
    });
  }
  for input_path in input_paths {
    if resolve_for_compare(input_path)? == resolved_pdf {
      return Err(WriteError::InputPathCollision {
        path: pdf_path.display().to_string(),
        input: input_path.display().to_string(),
      });
    }
  }
  return Ok(());
}

/// 比較用にパスを解決する。
///
/// 存在するパスは symlink まで辿って解決し、まだ無いパス（初回のビルドの PDF）は親ディレクトリだけを
/// 解決してファイル名を繋ぐ。canonicalize は hard link を見抜けないが、その取りこぼしは無害 — `persist` は
/// `rename` でディレクトリエントリを差し替えるだけの操作なので、`pdf_path` がログや入力への hard link でも
/// 差し替わるのはそのエントリだけで、守る側の inode は他のリンクや開いたままの fd を通じて生き残る。
/// `pdf_path` がログや入力への symlink の場合も内容は失われないが、symlink は辿って解決されるので拒否する側に
/// 倒れる。実際に内容を失うのは `pdf_path` が守る側の実体のエントリを指す場合だけで、それはここでの
/// canonicalize 比較が確実に捕まえる。
fn resolve_for_compare(path: &Path) -> Result<PathBuf, WriteError> {
  let exists = path.try_exists().map_err(|source| {
    return WriteError::ResolvePath {
      path: path.display().to_string(),
      source,
    };
  })?;
  if exists {
    return path.canonicalize().map_err(|source| {
      return WriteError::ResolvePath {
        path: path.display().to_string(),
        source,
      };
    });
  }

  let parent = path.parent().filter(|parent| return !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
  let file_name = path.file_name().ok_or_else(|| {
    return WriteError::ResolvePath {
      path: path.display().to_string(),
      source: io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"),
    };
  })?;
  let resolved_parent = parent.canonicalize().map_err(|source| {
    return WriteError::ResolvePath {
      path: parent.display().to_string(),
      source,
    };
  })?;
  return Ok(resolved_parent.join(file_name));
}

#[cfg(test)]
mod tests {
  #[cfg(unix)]
  use std::os::unix::fs::symlink;
  use std::{fs, iter, path::Path};

  use super::{WriteError, ensure_no_collision, write_pdf_atomically};

  /// 保存先を守る入力が無いことを表す空の列。
  fn no_inputs() -> iter::Empty<&'static Path> { return iter::empty(); }

  #[test]
  fn different_spellings_of_the_same_path_are_rejected() {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let log_path = dir.path().join("main.pdf");
    fs::write(&log_path, b"log").expect("ログファイルを作れるはず");
    fs::create_dir(dir.path().join("sub")).expect("下位ディレクトリを作れるはず");
    let pdf_path = dir.path().join("sub").join("..").join("main.pdf");

    let error = ensure_no_collision(&pdf_path, Some(&log_path), no_inputs()).expect_err("同じ実体なので拒否するはず");

    assert!(matches!(error, WriteError::LogPathCollision { .. }));
  }

  #[test]
  fn the_save_is_refused_before_any_file_is_created() {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let path = dir.path().join("main.pdf");
    fs::write(&path, b"log").expect("ログファイルを作れるはず");

    let error = write_pdf_atomically(&path, b"%PDF", Some(&path), no_inputs()).expect_err("衝突する保存は拒否するはず");

    assert!(format!("{error:?}").contains("cli::log_path_collision"), "衝突の診断で止まる: {error:?}");
    assert_eq!(fs::read(&path).expect("読めるはず"), b"log", "拒否した実行は保存先へ触らない");
    assert_eq!(fs::read_dir(dir.path()).expect("読めるはず").count(), 1, "一時ファイルも作らない");
  }

  #[cfg(unix)]
  #[test]
  fn a_symlink_to_the_log_file_is_rejected() {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let log_path = dir.path().join("run.log");
    fs::write(&log_path, b"log").expect("ログファイルを作れるはず");
    let pdf_path = dir.path().join("main.pdf");
    symlink(&log_path, &pdf_path).expect("symlink を張れるはず");

    let error = ensure_no_collision(&pdf_path, Some(&log_path), no_inputs()).expect_err("同じ実体なので拒否するはず");

    assert!(matches!(error, WriteError::LogPathCollision { .. }));
  }

  #[test]
  fn saving_over_an_input_is_refused_before_any_file_is_created() {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let path = dir.path().join("plot.pdf");
    fs::write(&path, b"%PDF-input").expect("入力を作れるはず");

    let error =
      write_pdf_atomically(&path, b"%PDF-new", None, [path.as_path()]).expect_err("入力を潰す保存は拒否するはず");

    assert!(format!("{error:?}").contains("cli::input_path_collision"), "入力衝突の診断で止まる: {error:?}");
    assert_eq!(fs::read(&path).expect("読めるはず"), b"%PDF-input", "入力は書き換えない");
    assert_eq!(fs::read_dir(dir.path()).expect("読めるはず").count(), 1, "一時ファイルも作らない");
  }

  #[test]
  fn a_different_spelling_of_an_input_is_rejected() {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let input = dir.path().join("plot.pdf");
    fs::write(&input, b"%PDF-input").expect("入力を作れるはず");
    fs::create_dir(dir.path().join("sub")).expect("下位ディレクトリを作れるはず");
    let pdf_path = dir.path().join("sub").join("..").join("plot.pdf");

    let error = ensure_no_collision(&pdf_path, None, [input.as_path()]).expect_err("同じ実体なので拒否するはず");

    assert!(matches!(error, WriteError::InputPathCollision { .. }));
  }

  #[cfg(unix)]
  #[test]
  fn an_input_reached_through_a_symlink_is_rejected() {
    // 入力の字面が保存先への symlink なら、rename は入力の実体そのものを差し替えてしまう
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    fs::create_dir(dir.path().join("out")).expect("出力ディレクトリを作れるはず");
    let pdf_path = dir.path().join("out").join("doc.pdf");
    fs::write(&pdf_path, b"%PDF-input").expect("入力の実体を作れるはず");
    let input = dir.path().join("link.pdf");
    symlink(&pdf_path, &input).expect("symlink を張れるはず");

    let error = ensure_no_collision(&pdf_path, None, [input.as_path()]).expect_err("同じ実体なので拒否するはず");

    // 保存先の字面だけでは、どの入力を潰すのか利用者に分からない
    assert!(error.to_string().contains(&input.display().to_string()), "衝突した入力の字面が出るはず: {error}");
  }

  #[cfg(unix)]
  #[test]
  fn a_hard_link_to_an_input_is_replaced_without_touching_the_input() {
    // rename が差し替えるのは保存先のエントリだけで、入力側のエントリが指す inode は残る
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let input = dir.path().join("plot.pdf");
    fs::write(&input, b"%PDF-input").expect("入力を作れるはず");
    let pdf_path = dir.path().join("doc.pdf");
    fs::hard_link(&input, &pdf_path).expect("hard link を張れるはず");

    write_pdf_atomically(&pdf_path, b"%PDF-new", None, [input.as_path()]).expect("入力は失われないので保存できるはず");

    assert_eq!(fs::read(&pdf_path).expect("読めるはず"), b"%PDF-new");
    assert_eq!(fs::read(&input).expect("読めるはず"), b"%PDF-input", "入力は書き換えない");
  }

  #[test]
  fn an_existing_pdf_that_is_not_an_input_is_replaced() {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れるはず");
    let pdf_path = dir.path().join("doc.pdf");
    fs::write(&pdf_path, b"old").expect("前回の PDF を作れるはず");
    let input = dir.path().join("plot.pdf");
    fs::write(&input, b"%PDF-input").expect("入力を作れるはず");

    write_pdf_atomically(&pdf_path, b"%PDF-new", None, [input.as_path()])
      .expect("入力と別の保存先なので保存できるはず");

    assert_eq!(fs::read(&pdf_path).expect("読めるはず"), b"%PDF-new");
    assert_eq!(fs::read(&input).expect("読めるはず"), b"%PDF-input", "入力は書き換えない");
  }
}
