mod common;

use std::{
    error::Error,
    io::{self, Write},
};

use common::{assert_stats, document, state, write};
use fastcsv_core::{CellPos, Dialect, Document, Encoding, SaveError, writer::write_snapshot};

#[test]
fn no_path_and_loading_errors_have_no_filesystem_or_document_side_effects() {
    let mut doc = document("h\na\n", true);
    let before = state(&doc);
    let error = doc.save(None).unwrap_err();
    assert!(matches!(error, SaveError::NoPath));
    assert_eq!(error.to_string(), "no destination path");
    assert!(error.source().is_none());
    assert_eq!(state(&doc), before);
    assert_eq!(doc.path(), None);
    assert!(!doc.is_dirty());

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loading.csv");
    let original = b"h\na\n";
    std::fs::write(&path, original).unwrap();
    let mut loading = Document::open(&path).unwrap();
    assert!(loading.is_loading());
    let error = loading.save(None).unwrap_err();
    assert!(matches!(error, SaveError::Loading));
    assert_eq!(error.to_string(), "cannot save while the file is loading");
    assert!(error.source().is_none());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(loading.is_loading());
    assert!(!loading.is_dirty());
}

#[test]
fn unencodable_save_preserves_original_dirty_state_and_removes_partial_temp() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shift.csv");
    let original = Encoding::ShiftJis.encode("名前,値\n太郎,1\n").unwrap().into_owned();
    std::fs::write(&path, &original).unwrap();
    let mut doc = Document::open(&path).unwrap();
    doc.index_all();
    let initial = state(&doc);
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(0, 0), "🍣".into())]));
    let edited = state(&doc);
    let error = doc.save(None).unwrap_err();
    match &error {
        SaveError::Unencodable { encoding, value } => {
            assert_eq!(*encoding, Encoding::ShiftJis);
            assert_eq!(value, "🍣");
        }
        other => panic!("expected Unencodable, got {other:?}"),
    }
    assert_eq!(error.to_string(), "\"🍣\" cannot be represented in Shift_JIS");
    assert!(error.source().is_none());
    assert_eq!(state(&doc), edited);
    assert!(doc.is_dirty());
    assert_eq!(doc.path(), Some(path.as_path()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!dir.path().join(".shift.csv.fastcsv-tmp").exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(doc.undo(), Some(CellPos::default()));
    assert_eq!(state(&doc), initial);
    assert!(!doc.is_dirty());
}

#[test]
fn io_error_after_writing_temp_cleans_up_and_keeps_original_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.csv");
    let target = dir.path().join("destination.csv");
    std::fs::write(&path, "h\noriginal\n").unwrap();
    // Renaming a file onto an existing nonempty directory fails on all platforms,
    // after the temp file has actually been created, written, flushed and synced.
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("keep"), "untouched").unwrap();
    let mut doc = Document::open(&path).unwrap();
    doc.index_all();
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::default(), "edited".into())]));
    let before = state(&doc);
    let error = doc.save(Some(&target)).unwrap_err();
    match &error {
        SaveError::Io(inner) => {
            assert!(inner.raw_os_error().is_some());
            assert_ne!(inner.kind(), io::ErrorKind::NotFound);
            assert_eq!(error.to_string(), inner.to_string());
            assert_eq!(error.source().unwrap().to_string(), inner.to_string());
        }
        other => panic!("expected Io, got {other:?}"),
    }
    assert_eq!(state(&doc), before);
    assert!(doc.is_dirty());
    assert_eq!(doc.path(), Some(path.as_path()));
    assert_eq!(std::fs::read(&path).unwrap(), b"h\noriginal\n");
    assert_eq!(std::fs::read(target.join("keep")).unwrap(), b"untouched");
    assert!(!dir.path().join(".destination.csv.fastcsv-tmp").exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn io_error_creating_temp_preserves_save_point_and_original() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.csv");
    std::fs::write(&path, "h\na\n").unwrap();
    let mut doc = Document::open(&path).unwrap();
    doc.index_all();
    let target = dir.path().join("missing").join("data.csv");
    let error = doc.save(Some(&target)).unwrap_err();
    match &error {
        SaveError::Io(inner) => {
            assert_eq!(inner.kind(), io::ErrorKind::NotFound);
            assert_eq!(error.to_string(), inner.to_string());
        }
        other => panic!("expected Io, got {other:?}"),
    }
    assert!(!doc.is_dirty());
    assert_eq!(doc.path(), Some(path.as_path()));
    assert_eq!(std::fs::read(&path).unwrap(), b"h\na\n");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn busy_mapped_save_with_shared_snapshot_cleans_temp_and_preserves_everything() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("busy.csv");
    let original = b"h\na\n";
    std::fs::write(&path, original).unwrap();
    // Permit reads/writes, but deny FILE_SHARE_DELETE, forcing rename to fail.
    let guard = std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(&path).unwrap();
    let mut doc = Document::open_with_threshold(&path, 0).unwrap();
    doc.index_all();
    assert!(doc.is_mapped());
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 0), "edited".into())]));
    let snapshot = doc.snapshot();
    let before = state(&doc);
    let error = doc.save(None).unwrap_err();
    assert!(matches!(error, SaveError::Busy));
    assert_eq!(error.to_string(), "the file is in use by a background task");
    assert!(error.source().is_none());
    assert_eq!(state(&doc), before);
    assert_eq!(state(&snapshot), before);
    assert!(doc.is_dirty());
    assert!(doc.can_undo());
    assert!(doc.is_mapped());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!dir.path().join(".busy.csv.fastcsv-tmp").exists());
    drop(guard);
    doc.save(None).unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(std::fs::read(&path).unwrap(), b"h\nedited\n");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn utf8_bom_save_as_preserves_bom_original_path_and_undo_history() {
    let dir = tempfile::tempdir().unwrap();
    let original_path = dir.path().join("original.csv");
    let other_path = dir.path().join("other.csv");
    let original = "\u{feff}名前,値\r\n太郎,1\r\n".as_bytes();
    std::fs::write(&original_path, original).unwrap();
    let mut doc = Document::open(&original_path).unwrap();
    doc.index_all();
    assert_eq!(doc.dialect().encoding, Encoding::Utf8Bom);
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 0), "花子".into())]));
    let edited = state(&doc);
    doc.save(Some(&other_path)).unwrap();
    assert_eq!(doc.path(), Some(other_path.as_path()));
    assert!(!doc.is_dirty());
    assert!(!doc.is_unsaved_cell(&doc.row(1), 0));
    assert!(doc.can_undo());
    assert_eq!(std::fs::read(&original_path).unwrap(), original);
    let bytes = std::fs::read(&other_path).unwrap();
    assert_eq!(bytes, "\u{feff}名前,値\r\n花子,1\r\n".as_bytes());
    assert_eq!(&bytes[..3], [0xEF, 0xBB, 0xBF]);
    let mut reloaded = Document::open(&other_path).unwrap();
    reloaded.index_all();
    assert_eq!(state(&reloaded), edited);
    doc.undo();
    assert!(doc.is_dirty());
    assert!(doc.is_unsaved_cell(&doc.row(1), 0));
    doc.redo();
    assert!(!doc.is_dirty());
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 1), "2".into())]));
    doc.save(None).unwrap();
    assert_eq!(std::fs::read(&original_path).unwrap(), original);
    assert_eq!(std::fs::read(&other_path).unwrap(), "\u{feff}名前,値\r\n花子,2\r\n".as_bytes());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn save_undo_branch_invalidates_old_save_depth_and_tracks_unsaved_cells() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("branch.csv");
    let mut doc = document("h\noriginal\n", true);
    let p = CellPos::default();
    doc.edit(p, |e| e.set_cells([(p, "one".into())]));
    doc.edit(p, |e| e.set_cells([(p, "saved".into())]));
    doc.save(Some(&path)).unwrap(); // saved depth 2
    assert!(!doc.is_dirty());
    assert!(!doc.is_unsaved_cell(&doc.row(0), 0));
    doc.undo(); // depth 1
    assert!(doc.is_dirty());
    assert!(doc.is_unsaved_cell(&doc.row(0), 0));
    doc.edit(p, |e| e.set_cells([(p, "branch".into())])); // depth 2, saved branch unreachable
    assert!(doc.is_dirty());
    assert!(!doc.can_redo());
    assert!(doc.is_unsaved_cell(&doc.row(0), 0));
    doc.undo();
    doc.undo();
    assert_eq!(doc.cell(0, 0), "original");
    assert!(doc.is_dirty());
    doc.redo();
    doc.redo();
    assert_eq!(doc.cell(0, 0), "branch");
    assert!(doc.is_dirty());
    doc.edit(p, |e| e.set_cells([(p, "saved".into())]));
    assert!(!doc.is_unsaved_cell(&doc.row(0), 0)); // values match disk, history still diverged
    assert!(doc.is_dirty());
    doc.save(None).unwrap();
    assert!(!doc.is_dirty());
    doc.undo();
    assert!(doc.is_dirty());
    assert!(doc.is_unsaved_cell(&doc.row(0), 0));
    doc.redo();
    assert!(!doc.is_dirty());
    assert!(!doc.is_unsaved_cell(&doc.row(0), 0));
}

#[test]
fn saving_ragged_rows_after_cell_and_column_edits_has_exact_bytes_and_values() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ragged.csv");
    let mut doc = document("h1,h2,h3\n1\n2,\"three\",4,5\n\n", true);
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(0, 2), "x,y".into())]));
    doc.save(Some(&path)).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"h1,h2,h3\n1,,\"x,y\"\n2,\"three\",4,5\n\n");
    doc.edit(CellPos::default(), |e| {
        e.insert_cols(1, 1);
        e.set_header_cells([(1, "new".into())]);
        e.set_cells([(CellPos::new(2, 1), "last".into())]);
    });
    doc.save(None).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"h1,new,h2,h3,\n1,,,\"x,y\",\n2,,\"three\",4,5\n,last,,,\n");
    doc.edit(CellPos::default(), |e| e.delete_cols(2, 2));
    doc.save(None).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes, b"h1,new,\n1,,\n2,,5\n,last,\n");
    let reloaded = Document::from_bytes(bytes, Some(doc.dialect().clone()));
    assert_eq!(state(&reloaded), state(&doc));
    let (written, stats) = write(&doc);
    assert_stats(&written, &stats, doc.dialect());
}

#[test]
fn saves_empty_and_all_rows_deleted_with_and_without_bom_or_header() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.csv");
    for encoding in [Encoding::Utf8, Encoding::Utf8Bom] {
        let original = if encoding == Encoding::Utf8Bom { vec![0xEF, 0xBB, 0xBF] } else { vec![] };
        let mut doc =
            Document::from_bytes(original.clone(), Some(Dialect { encoding, has_header: false, ..Default::default() }));
        doc.save(Some(&path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(!doc.is_dirty());
    }
    for header in [false, true] {
        let mut doc = document("h1,h2\na,b\nc,d\n", header);
        let initial = state(&doc);
        doc.edit(CellPos::default(), |e| e.delete_rows(0, usize::MAX));
        assert_eq!(doc.row_count(), 0);
        doc.save(Some(&path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), if header { &b"h1,h2\n"[..] } else { &b""[..] });
        assert!(!doc.is_dirty());
        doc.undo();
        assert_eq!(state(&doc), initial);
        assert!(doc.is_dirty());
        doc.redo();
        assert!(!doc.is_dirty());
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn writer_propagates_short_write_and_flush_errors_as_io_with_sources() {
    struct FailingWriter {
        remaining: usize,
        fail_flush: bool,
    }
    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.remaining == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "injected write failure"));
            }
            let n = self.remaining.min(buf.len());
            self.remaining -= n;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush { Err(io::Error::other("injected flush failure")) } else { Ok(()) }
        }
    }
    let doc = document("h\nvalue\n", true);
    for (remaining, fail_flush, kind, message) in [
        (3, false, io::ErrorKind::WriteZero, "injected write failure"),
        (usize::MAX, true, io::ErrorKind::Other, "injected flush failure"),
    ] {
        let error = match write_snapshot(&doc, &mut FailingWriter { remaining, fail_flush }) {
            Err(error) => error,
            Ok(_) => panic!("expected {message}"),
        };
        match &error {
            SaveError::Io(inner) => assert_eq!(inner.kind(), kind),
            other => panic!("expected Io, got {other:?}"),
        }
        assert_eq!(error.to_string(), message);
        assert_eq!(error.source().unwrap().to_string(), message);
    }
}
