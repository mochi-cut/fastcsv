//! Most-recently-opened files, persisted in `recent.json` next to (but separate from) the settings.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

pub const MAX_RECENT: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentFiles {
    paths: Vec<PathBuf>,
}

impl Global for RecentFiles {}

impl RecentFiles {
    /// Machine-local data (not roaming config): `FASTCSV_CONFIG_DIR` when set, else e.g. `%LOCALAPPDATA%\fastcsv`.
    fn file() -> Option<PathBuf> {
        let dir = match std::env::var_os("FASTCSV_CONFIG_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => dirs::data_local_dir()?.join("fastcsv"),
        };
        Some(dir.join("recent.json"))
    }

    /// Missing or unreadable files yield an empty list.
    fn load_from(file: &Path) -> Self {
        let Some(mut recent) =
            std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str::<Self>(&text).ok())
        else {
            return Self::default();
        };
        recent.paths.truncate(MAX_RECENT);
        recent
    }

    pub fn load() -> Self {
        Self::file().map(|file| Self::load_from(&file)).unwrap_or_default()
    }

    fn save_to(&self, file: &Path) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_string_pretty(self).unwrap_or_default())
    }

    fn save(&self) {
        let Some(file) = Self::file() else { return };
        if let Err(e) = self.save_to(&file) {
            log::warn!("failed to save recent files to {}: {e}", file.display());
        }
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Moves `path` to the front, replacing any entry for the same file. Returns whether the list changed.
    pub fn push(&mut self, path: &Path) -> bool {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let key = file_key(&path);
        let before = self.paths.clone();
        self.paths.retain(|p| file_key(p) != key);
        self.paths.insert(0, path);
        self.paths.truncate(MAX_RECENT);
        self.paths != before
    }

    /// Returns whether an entry was removed.
    pub fn remove(&mut self, path: &Path) -> bool {
        let key = file_key(path);
        let len = self.paths.len();
        self.paths.retain(|p| file_key(p) != key);
        self.paths.len() != len
    }

    /// Returns whether the list was non-empty.
    pub fn clear(&mut self) -> bool {
        let changed = !self.paths.is_empty();
        self.paths.clear();
        changed
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Applies `f` and persists the result when `f` reports a change. Returns that report.
    pub fn update(cx: &mut App, f: impl FnOnce(&mut Self) -> bool) -> bool {
        let mut recent = cx.global::<Self>().clone();
        if !f(&mut recent) {
            return false;
        }
        recent.save();
        cx.set_global(recent);
        true
    }
}

/// Identity used for de-duplication: the resolved path, case-folded on Windows.
pub(crate) fn file_key(path: &Path) -> PathBuf {
    let resolved =
        std::fs::canonicalize(path).or_else(|_| std::path::absolute(path)).unwrap_or_else(|_| path.to_path_buf());
    if cfg!(windows) { PathBuf::from(resolved.to_string_lossy().to_lowercase()) } else { resolved }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{MAX_RECENT, RecentFiles};

    fn names(recent: &RecentFiles) -> Vec<String> {
        recent.paths().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn push_moves_to_front_dedupes_and_caps() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let mut recent = RecentFiles::default();
        assert!(recent.push(&file("a.csv")));
        assert!(recent.push(&file("b.csv")));
        assert_eq!(names(&recent), ["b.csv", "a.csv"]);

        assert!(recent.push(&file("a.csv")));
        assert_eq!(names(&recent), ["a.csv", "b.csv"]);
        assert!(!recent.push(&file("a.csv")), "re-pushing the newest entry is not a change");

        for i in 0..MAX_RECENT + 3 {
            recent.push(&file(&format!("{i}.csv")));
        }
        assert_eq!(recent.paths().len(), MAX_RECENT);
        assert_eq!(names(&recent)[0], format!("{}.csv", MAX_RECENT + 2));
    }

    #[test]
    fn push_stores_absolute_paths_and_matches_equivalent_spellings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let file = dir.path().join("data.csv");
        std::fs::write(&file, "a\n").unwrap();
        let mut recent = RecentFiles::default();
        recent.push(&file);
        recent.push(&dir.path().join("sub").join("..").join("data.csv"));
        assert_eq!(recent.paths().len(), 1);
        assert!(recent.paths()[0].is_absolute());

        recent.push(PathBuf::from("relative.csv").as_path());
        assert!(recent.paths()[0].is_absolute());
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_compare_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Data.csv"), "a\n").unwrap();
        let mut recent = RecentFiles::default();
        recent.push(&dir.path().join("Data.csv"));
        recent.push(&dir.path().join("DATA.CSV"));
        assert_eq!(recent.paths().len(), 1);
        assert!(recent.remove(&dir.path().join("data.csv")));
        assert!(recent.paths().is_empty());
    }

    #[test]
    fn remove_and_clear_report_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut recent = RecentFiles::default();
        recent.push(&dir.path().join("a.csv"));
        recent.push(&dir.path().join("b.csv"));
        assert!(recent.remove(&dir.path().join("a.csv")));
        assert!(!recent.remove(&dir.path().join("a.csv")));
        assert_eq!(names(&recent), ["b.csv"]);
        assert!(recent.clear());
        assert!(!recent.clear());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested").join("recent.json");
        assert_eq!(RecentFiles::load_from(&file), RecentFiles::default(), "missing file loads empty");

        let mut recent = RecentFiles::default();
        recent.push(&dir.path().join("a.csv"));
        recent.push(&dir.path().join("b.csv"));
        recent.save_to(&file).unwrap();
        assert_eq!(RecentFiles::load_from(&file), recent);

        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(RecentFiles::load_from(&file), RecentFiles::default(), "corrupt file loads empty");
    }
}
