//! The tabs open when the app last closed, persisted in `session.json` beside `recent.json` and reopened
//! on the next start.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store::{load_json, local_data_file, save_json};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Absolute paths in tab order.
    pub tabs: Vec<PathBuf>,
    /// Index into `tabs` of the tab that was active.
    pub active: usize,
}

impl Session {
    fn file() -> Option<PathBuf> {
        local_data_file("session.json")
    }

    /// Builds a session from each tab's path in order (`None` for a tab without a file, which is left
    /// out) and the index of the active tab among all of them.
    pub fn capture(paths: impl IntoIterator<Item = Option<PathBuf>>, active: usize) -> Self {
        let mut tabs = Vec::new();
        let mut active_index = 0;
        for (i, path) in paths.into_iter().enumerate() {
            let Some(path) = path else { continue };
            if i == active {
                active_index = tabs.len();
            }
            tabs.push(std::path::absolute(&path).unwrap_or(path));
        }
        Self { tabs, active: active_index }
    }

    /// Missing or unreadable files yield an empty session.
    fn load_from(file: &Path) -> Self {
        let mut session: Self = load_json(file);
        session.active = session.active.min(session.tabs.len().saturating_sub(1));
        session
    }

    pub fn load() -> Self {
        Self::file().map(|file| Self::load_from(&file)).unwrap_or_default()
    }

    fn save_to(&self, file: &Path) -> std::io::Result<()> {
        save_json(file, self)
    }

    pub fn save(&self) {
        let Some(file) = Self::file() else { return };
        if let Err(e) = self.save_to(&file) {
            log::warn!("failed to save the session to {}: {e}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::Session;

    #[test]
    fn capture_keeps_order_skips_pathless_tabs_and_remaps_active() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| Some(dir.path().join(name));

        let session = Session::capture([file("a.csv"), None, file("b.csv"), file("c.csv")], 2);
        assert_eq!(session.tabs, [dir.path().join("a.csv"), dir.path().join("b.csv"), dir.path().join("c.csv")]);
        assert_eq!(session.active, 1, "the third tab is the second one with a file");

        assert_eq!(Session::capture([file("a.csv"), None], 1).active, 0, "a pathless active tab falls back to 0");
        assert_eq!(Session::capture(Vec::<Option<PathBuf>>::new(), 0), Session::default());
    }

    #[test]
    fn capture_stores_absolute_paths() {
        let session = Session::capture([Some(PathBuf::from("relative.csv"))], 0);
        assert!(session.tabs[0].is_absolute());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested").join("session.json");
        assert_eq!(Session::load_from(&file), Session::default(), "missing file loads empty");

        let session = Session { tabs: vec![dir.path().join("a.csv"), dir.path().join("b.csv")], active: 1 };
        session.save_to(&file).unwrap();
        assert_eq!(Session::load_from(&file), session);

        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(Session::load_from(&file), Session::default(), "corrupt file loads empty");
    }

    #[test]
    fn load_clamps_an_out_of_range_active_tab() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.json");
        std::fs::write(&file, r#"{"tabs":["a.csv","b.csv"],"active":9}"#).unwrap();
        assert_eq!(Session::load_from(&file).active, 1);
        std::fs::write(&file, r#"{"active":3}"#).unwrap();
        assert_eq!(Session::load_from(&file), Session::default());
    }
}
