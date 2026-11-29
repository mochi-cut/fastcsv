//! Where the app keeps its data files, and reading and writing them as JSON. Writes go through a temp
//! file and a rename, so a crash mid-write leaves the previous contents intact.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};

/// `name` in the machine-local data directory (not roaming config): `FASTCSV_CONFIG_DIR` when set,
/// else e.g. `%LOCALAPPDATA%\fastcsv`.
pub(crate) fn local_data_file(name: &str) -> Option<PathBuf> {
    let dir = match std::env::var_os("FASTCSV_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => dirs::data_local_dir()?.join("fastcsv"),
    };
    Some(dir.join(name))
}

/// Replaces `path` with `bytes`, creating its parent directories. The bytes are written to a sibling
/// `<name>.tmp` that is then renamed over `path`, so readers see the old or the new contents, never a
/// partial file. It does not wait for the disk (these files are written on the UI thread, e.g. on
/// every tab switch), so a power cut can lose the latest write; a file left unreadable loads as empty.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp_name = path.file_name().ok_or_else(|| io::Error::other("path has no file name"))?.to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Missing or unparsable files yield the default.
pub(crate) fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Writes `value` as pretty JSON with [`write_atomic`].
pub(crate) fn save_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value).map_err(io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{load_json, save_json, write_atomic};

    #[test]
    fn write_atomic_creates_dirs_replaces_contents_and_leaves_no_temp_file() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("nested");
        let file = dir.join("data.json");
        write_atomic(&file, b"a longer first version").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"a longer first version");

        write_atomic(&file, b"second").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"second");
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["data.json"]);
    }

    #[test]
    fn json_roundtrip_and_fallbacks() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("map.json");
        assert_eq!(load_json::<BTreeMap<String, u32>>(&file), BTreeMap::new(), "missing file loads the default");

        let map = BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 2)]);
        save_json(&file, &map).unwrap();
        assert_eq!(load_json::<BTreeMap<String, u32>>(&file), map);

        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(load_json::<BTreeMap<String, u32>>(&file), BTreeMap::new(), "corrupt file loads the default");
    }
}
