//! How each file was last viewed (header mode, cursor, scroll, per-column width and wrapping), persisted in
//! `file_state.json` beside `recent.json` and restored when the file is opened again.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

use crate::{
    recent::file_key,
    store::{load_json, local_data_file, save_json},
};

pub const MAX_FILE_STATES: usize = 200;

/// How a column shows text wider than the column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextWrap {
    /// Spill into empty cells to the right (the default).
    #[default]
    Overflow,
    /// Break into lines within the column; the row grows to fit.
    Wrap,
    /// Cut at the column's edge.
    Clip,
}

/// How a file was last viewed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileView {
    /// Whether the first row was used as the header.
    pub has_header: bool,
    /// Active cell: display row (counted below the header when there is one) and column.
    pub cursor_row: usize,
    pub cursor_col: usize,
    /// First visible row plus the fraction of it scrolled past (`12.5` = halfway into row 12).
    pub top_row: f64,
    /// First visible column plus the fraction of its width scrolled past.
    pub left_col: f64,
    /// Per-column settings that differ from the defaults.
    pub columns: Vec<ColumnView>,
}

/// Which column a remembered setting belongs to: its header name when the file has a header row, since
/// positions change as columns are added, removed or moved, and its position only when there is no
/// header. Both kinds are kept, so toggling the header keeps the other kind's settings.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnKey {
    Name(String),
    Index(usize),
}

/// What is remembered about one column.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnView {
    pub key: ColumnKey,
    /// Width the user set by dragging or auto-fit, at 100% zoom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub wrap: TextWrap,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl ColumnView {
    /// Whether this records nothing beyond the defaults.
    pub fn is_empty(&self) -> bool {
        self.width.is_none() && self.wrap == TextWrap::default()
    }
}

impl FileView {
    /// Non-finite floats would be written as `null`, which makes the whole file unreadable on load.
    fn sanitized(mut self) -> Self {
        for value in [&mut self.top_row, &mut self.left_col] {
            if !value.is_finite() {
                *value = 0.0;
            }
        }
        for column in &mut self.columns {
            column.width = column.width.filter(|w| w.is_finite());
        }
        self.columns.retain(|column| !column.is_empty());
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    /// [`file_key`] of the path, stored so a lookup resolves only the queried path.
    key: String,
    /// Absolute path as opened, for readability.
    path: String,
    view: FileView,
}

/// Remembered views, most recently used first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileStates {
    files: Vec<Entry>,
}

impl Global for FileStates {}

fn key_of(path: &Path) -> String {
    file_key(path).to_string_lossy().into_owned()
}

impl FileStates {
    fn file() -> Option<PathBuf> {
        local_data_file("file_state.json")
    }

    /// Missing or unreadable files yield no entries.
    fn load_from(file: &Path) -> Self {
        let mut states: Self = load_json(file);
        states.files.truncate(MAX_FILE_STATES);
        states
    }

    pub fn load() -> Self {
        Self::file().map(|file| Self::load_from(&file)).unwrap_or_default()
    }

    fn save_to(&self, file: &Path) -> std::io::Result<()> {
        save_json(file, self)
    }

    fn save(&self) {
        let Some(file) = Self::file() else { return };
        if let Err(e) = self.save_to(&file) {
            log::warn!("failed to save file states to {}: {e}", file.display());
        }
    }

    /// The remembered view of `path`, matched like Open Recent (resolved path, case-folded on Windows).
    pub fn view(&self, path: &Path) -> Option<&FileView> {
        let key = key_of(path);
        self.files.iter().find(|entry| entry.key == key).map(|entry| &entry.view)
    }

    /// Remembers `view` for `path` as the most recently used entry. Returns whether anything changed.
    pub fn record(&mut self, path: &Path, view: FileView) -> bool {
        let key = key_of(path);
        let view = view.sanitized();
        if self.files.first().is_some_and(|entry| entry.key == key && entry.view == view) {
            return false;
        }
        self.files.retain(|entry| entry.key != key);
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.files.insert(0, Entry { key, path: path.to_string_lossy().into_owned(), view });
        self.files.truncate(MAX_FILE_STATES);
        true
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Applies `f` and persists the result when `f` reports a change. Returns that report.
    pub fn update(cx: &mut App, f: impl FnOnce(&mut Self) -> bool) -> bool {
        let mut states = cx.global::<Self>().clone();
        if !f(&mut states) {
            return false;
        }
        states.save();
        cx.set_global(states);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{ColumnKey, ColumnView, FileStates, FileView, MAX_FILE_STATES, TextWrap};

    fn at_row(row: usize) -> FileView {
        FileView { cursor_row: row, ..FileView::default() }
    }

    fn names(states: &FileStates) -> Vec<String> {
        states.files.iter().map(|e| Path::new(&e.path).file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn record_moves_to_front_dedupes_and_caps() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let mut states = FileStates::default();
        assert!(states.record(&file("a.csv"), at_row(1)));
        assert!(states.record(&file("b.csv"), at_row(2)));
        assert_eq!(names(&states), ["b.csv", "a.csv"]);

        assert!(states.record(&file("a.csv"), at_row(3)));
        assert_eq!(names(&states), ["a.csv", "b.csv"]);
        assert_eq!(states.view(&file("a.csv")), Some(&at_row(3)), "the new view replaces the old one");
        assert!(!states.record(&file("a.csv"), at_row(3)), "re-recording the newest view is not a change");
        assert!(states.record(&file("a.csv"), at_row(4)), "a changed view of the newest entry is a change");
        assert!(states.record(&file("b.csv"), at_row(2)), "moving an unchanged view to the front is a change");

        for i in 0..MAX_FILE_STATES + 3 {
            states.record(&file(&format!("{i}.csv")), at_row(i));
        }
        assert_eq!(states.files.len(), MAX_FILE_STATES);
        assert_eq!(names(&states)[0], format!("{}.csv", MAX_FILE_STATES + 2));
        assert_eq!(states.view(&file("a.csv")), None, "the oldest entries fall off");
    }

    #[test]
    fn view_matches_equivalent_spellings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let file = dir.path().join("a.csv");
        std::fs::write(&file, "a\n").unwrap();
        let other_spelling = dir.path().join("sub").join("..").join("a.csv");

        let mut states = FileStates::default();
        states.record(&file, at_row(5));
        assert_eq!(states.view(&other_spelling), Some(&at_row(5)));
        assert!(!states.record(&other_spelling, at_row(5)));
        assert!(states.record(&other_spelling, at_row(6)));
        assert_eq!(states.files.len(), 1);
        assert_eq!(states.view(&dir.path().join("b.csv")), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_compare_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Data.csv"), "a\n").unwrap();
        let mut states = FileStates::default();
        states.record(&dir.path().join("Data.csv"), at_row(1));
        assert_eq!(states.view(&dir.path().join("DATA.CSV")), Some(&at_row(1)));
        states.record(&dir.path().join("data.csv"), at_row(2));
        assert_eq!(states.files.len(), 1);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested").join("file_state.json");
        assert_eq!(FileStates::load_from(&file), FileStates::default(), "missing file loads empty");

        let mut states = FileStates::default();
        let view = FileView {
            has_header: true,
            cursor_row: 7,
            cursor_col: 2,
            top_row: 12.5,
            left_col: 1.25,
            columns: vec![
                ColumnView { key: ColumnKey::Name("id".into()), width: Some(80.0), wrap: TextWrap::Overflow },
                ColumnView { key: ColumnKey::Name("note".into()), width: None, wrap: TextWrap::Wrap },
                ColumnView { key: ColumnKey::Index(2), width: Some(140.5), wrap: TextWrap::Clip },
            ],
        };
        states.record(&dir.path().join("a.csv"), view.clone());
        states.record(&dir.path().join("b.csv"), at_row(1));
        states.save_to(&file).unwrap();
        let loaded = FileStates::load_from(&file);
        assert_eq!(loaded, states);
        assert_eq!(loaded.view(&dir.path().join("a.csv")), Some(&view));

        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(FileStates::load_from(&file), FileStates::default(), "corrupt file loads empty");
    }

    #[test]
    fn load_truncates_to_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file_state.json");
        let mut states = FileStates::default();
        for i in 0..MAX_FILE_STATES {
            states.record(&dir.path().join(format!("{i}.csv")), at_row(i));
        }
        states.files.extend(states.files[..5].to_vec());
        states.save_to(&file).unwrap();
        assert_eq!(FileStates::load_from(&file).files.len(), MAX_FILE_STATES);
    }

    #[test]
    fn non_finite_values_are_dropped_so_the_file_stays_loadable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file_state.json");
        let column = |i: usize, width: f32| ColumnView {
            key: ColumnKey::Index(i),
            width: Some(width),
            wrap: TextWrap::Overflow,
        };
        let view = FileView {
            top_row: f64::NAN,
            left_col: f64::INFINITY,
            columns: vec![column(0, f32::NAN), column(1, 90.0)],
            ..FileView::default()
        };
        let mut states = FileStates::default();
        states.record(&dir.path().join("a.csv"), view);
        assert!(
            !states.record(&dir.path().join("a.csv"), FileView { top_row: f64::NAN, ..states.files[0].view.clone() })
        );
        states.save_to(&file).unwrap();
        let loaded = FileStates::load_from(&file);
        assert_eq!(
            loaded.view(&dir.path().join("a.csv")),
            Some(&FileView { columns: vec![column(1, 90.0)], ..FileView::default() })
        );
    }
}
