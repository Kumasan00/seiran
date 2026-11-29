//! 決定的テスト用の `ProjectSource` 実装（実ファイルシステムに触れない）。

use std::{
  collections::HashMap,
  fmt,
  path::Path,
  sync::{Arc, Mutex},
};

use crate::project::{ProjectPath, ProjectSource, ProjectSourceError};

/// メモリ上に事前登録したファイルだけを読む `ProjectSource`。
///
/// 読み込みをキャッシュせず、要求はすべて `read_count` に載る。
pub struct MemoryProjectSource {
  /// 事前登録したファイルデータ。
  files: HashMap<ProjectPath, Arc<[u8]>>,
  /// 各パスが `read_bytes` / `read_text` で要求された回数。
  read_counts: Mutex<HashMap<ProjectPath, usize>>,
}

impl fmt::Debug for MemoryProjectSource {
  /// 登録済みファイルの中身（生バイト列）ではなく、件数を出す。
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    return f.debug_struct("MemoryProjectSource").field("files", &self.files.len()).finish_non_exhaustive();
  }
}

impl MemoryProjectSource {
  /// 空のプロジェクトを作る。
  #[must_use]
  pub fn new() -> Self {
    return MemoryProjectSource {
      files: HashMap::new(),
      read_counts: Mutex::new(HashMap::new()),
    };
  }

  /// UTF-8 テキストを登録する（builder スタイル）。
  #[must_use]
  pub fn with_text(mut self, path: impl AsRef<Path>, content: impl AsRef<str>) -> Self {
    self.files.insert(ProjectPath::new(path), Arc::from(content.as_ref().as_bytes()));
    return self;
  }

  /// バイト列を登録する（builder スタイル）。
  #[must_use]
  pub fn with_bytes(mut self, path: impl AsRef<Path>, content: impl Into<Vec<u8>>) -> Self {
    self.files.insert(ProjectPath::new(path), Arc::from(content.into()));
    return self;
  }

  /// `path` が `read_bytes` / `read_text` で要求された回数を返す（重複読み込みの検査用）。
  ///
  /// # Panics
  ///
  /// `read_counts` の mutex が poison した場合（他スレッドのパニック）。
  #[must_use]
  pub fn read_count(&self, path: impl AsRef<Path>) -> usize {
    let key = ProjectPath::new(path);
    return self
      .read_counts
      .lock()
      .expect("the read_counts mutex is never poisoned")
      .get(&key)
      .copied()
      .unwrap_or(0);
  }

  /// `path` の読み込み回数をカウントする。
  fn record_read(&self, path: &ProjectPath) {
    *self
      .read_counts
      .lock()
      .expect("the read_counts mutex is never poisoned")
      .entry(path.clone())
      .or_insert(0) += 1;
  }
}

impl Default for MemoryProjectSource {
  fn default() -> Self { return Self::new(); }
}

impl ProjectSource for MemoryProjectSource {
  fn read_bytes(&self, path: &ProjectPath) -> Result<Arc<[u8]>, ProjectSourceError> {
    self.record_read(path);
    return self.files.get(path).cloned().ok_or(ProjectSourceError::NotFound);
  }

  fn read_text(&self, path: &ProjectPath) -> Result<Arc<str>, ProjectSourceError> {
    let bytes = self.read_bytes(path)?;
    let text = std::str::from_utf8(&bytes).map_err(ProjectSourceError::InvalidUtf8)?;
    return Ok(Arc::from(text));
  }

  fn exists(&self, path: &ProjectPath) -> bool { return self.files.contains_key(path); }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn read_bytes_reports_not_found_for_unregistered_path() {
    let source = MemoryProjectSource::new();
    let result = source.read_bytes(&ProjectPath::new("missing.ttf"));
    assert!(matches!(result, Err(ProjectSourceError::NotFound)));
  }

  #[test]
  fn read_count_tracks_every_call_including_misses() {
    let source = MemoryProjectSource::new().with_bytes("a.ttf", b"AAAA".to_vec());

    let _ = source.read_bytes(&ProjectPath::new("a.ttf"));
    let _ = source.read_bytes(&ProjectPath::new("a.ttf"));
    let _ = source.read_bytes(&ProjectPath::new("missing.ttf"));

    assert_eq!(source.read_count("a.ttf"), 2);
    assert_eq!(source.read_count("missing.ttf"), 1);
    assert_eq!(source.read_count("never-asked.ttf"), 0);
  }
}
