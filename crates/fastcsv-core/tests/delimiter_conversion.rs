mod common;

use std::path::Path;

use common::{convert, document, state};
use fastcsv_core::{CellPos, Dialect, Document, Encoding, LineEnding, SaveError};

fn with_delimiter(text: &str, delimiter: u8) -> Document {
    let dialect = Dialect { delimiter, line_ending: LineEnding::Lf, ..Default::default() };
    Document::from_bytes(text.as_bytes().to_vec(), Some(dialect))
}

fn sjis(text: &str) -> Vec<u8> {
    Encoding::ShiftJis.encode(text).unwrap().into_owned()
}

fn files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

#[test]
fn comma_to_tab_requotes_only_where_the_value_needs_it() {
    let doc = document("a,\"b,c\",\"d\"\"e\",\"multi\nline\",,\"plain\",x\ty,5\" disk\n\"\",z\n", false);
    assert_eq!(convert(&doc, b'\t'), b"a\tb,c\t\"d\"\"e\"\t\"multi\nline\"\t\tplain\t\"x\ty\"\t\"5\"\" disk\"\n\tz\n");
}

#[test]
fn tab_to_comma_keeps_crlf_terminators() {
    let doc = with_delimiter("a\t\"b\tc\"\t\"x,y\"\t\"q\"\"r\"\t\t\"plain\"\r\n1\t2\r\n", b'\t');
    assert_eq!(convert(&doc, b','), b"a,b\tc,\"x,y\",\"q\"\"r\",,plain\r\n1,2\r\n");
}

#[test]
fn conversion_keeps_a_missing_final_newline_and_a_bare_empty_final_record() {
    let doc = document("a,\"b\"\r\n\"c,d\",e", false);
    assert_eq!(convert(&doc, b'\t'), b"a\tb\r\nc,d\te");
    // `""` unescapes to nothing, which on its own would vanish as a final record.
    let doc = document("a,b\n\"\"", false);
    assert_eq!(doc.row_count(), 2);
    assert_eq!(convert(&doc, b'\t'), b"a\tb\n\"\"");
}

#[test]
fn conversion_keeps_a_utf8_bom() {
    let text = "\u{feff}a,\"b\"\r\n1,\"2,3\"\r\n";
    let doc = Document::from_bytes(text.as_bytes().to_vec(), None);
    assert_eq!(doc.dialect().encoding, Encoding::Utf8Bom);
    assert_eq!(convert(&doc, b'\t'), "\u{feff}a\tb\r\n1\t2,3\r\n".as_bytes());
}

#[test]
fn conversion_follows_edits_and_row_and_column_structure() {
    let mut doc = document("h1,h2,h3\n1,2,\"a,b\"\n4,5,6\n7,\"x\ty\",9\n", true);
    let origin = CellPos::default();
    doc.edit(origin, |e| {
        e.set_header_cells([(0, "h\t1".into())]);
        e.set_cells([(CellPos::new(0, 0), "e,1".into())]);
    });
    doc.edit(origin, |e| {
        e.insert_cols(1, 2);
        e.set_header_cells([(1, "new".into())]);
        e.set_cells([(CellPos::new(0, 1), "n".into())]);
    });
    doc.edit(origin, |e| e.delete_rows(1, 1));
    doc.edit(origin, |e| {
        e.insert_rows(2, 1);
        e.set_cells([(CellPos::new(2, 4), "\"q\"".into())]);
    });
    doc.edit(origin, |e| e.move_cols(4, 1, -4));
    doc.edit(origin, |e| e.delete_cols(3, 1));
    assert_eq!(state(&doc).headers.unwrap(), ["h3", "h\t1", "new", "h2"]);
    assert_eq!(convert(&doc, b'\t'), b"h3\t\"h\t1\"\tnew\th2\na,b\te,1\tn\t2\n9\t7\t\t\"x\ty\"\n\"\"\"q\"\"\"\t\t\t\n");
    let mut doc = with_delimiter("h1\th2\n1\t\"x,y\"\n2\tz\n", b'\t');
    doc.edit(origin, |e| {
        e.insert_rows(0, 1);
        e.set_cells([(CellPos::new(0, 1), "p,q".into())]);
        e.delete_rows(3, 1);
    });
    assert_eq!(convert(&doc, b','), b",\"p,q\"\nh1,h2\n1,\"x,y\"\n");
}

#[test]
fn shift_jis_pipe_and_comma_files_convert_to_tabs_in_shift_jis() {
    let dialect = Dialect { delimiter: b'|', encoding: Encoding::ShiftJis, ..Default::default() };
    let doc = Document::from_bytes(sjis("ポ構|\"a|b\"|x\tポ\r\n聴|\"\"|ポ\r\n"), Some(dialect));
    assert_eq!(doc.cell(0, 0), "ポ構");
    assert_eq!(doc.cell(1, 2), "ポ");
    assert_eq!(convert(&doc, b'\t'), sjis("ポ構\ta|b\t\"x\tポ\"\r\n聴\t\tポ\r\n"));

    let doc = Document::from_bytes(sjis("名前,\"ポ,構\"\n太郎,ポ\n"), None);
    assert_eq!(doc.dialect().encoding, Encoding::ShiftJis);
    assert_eq!(convert(&doc, b'\t'), sjis("名前\tポ,構\n太郎\tポ\n"));
    // ポ's 0x7C trail byte is not a pipe, so it needs no quotes.
    assert_eq!(convert(&doc, b'|'), sjis("名前|ポ,構\n太郎|ポ\n"));
}

#[test]
fn save_as_tsv_converts_reopens_with_tabs_and_keeps_saving_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("a.csv");
    let tsv = dir.path().join("b.tsv");
    let original = "name,note\nbob,\"x\ty\"\n\"a,b\",plain\n";
    std::fs::write(&csv, original).unwrap();
    let mut doc = Document::open(&csv).unwrap();
    doc.index_all();
    assert_eq!(doc.dialect().delimiter, b',');
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(2, 1), "has\ttab".into())]));
    let edited = state(&doc);

    doc.save_as(&tsv).unwrap();
    assert_eq!(std::fs::read(&tsv).unwrap(), b"name\tnote\nbob\t\"x\ty\"\na,b\t\"has\ttab\"\n");
    assert_eq!(std::fs::read(&csv).unwrap(), original.as_bytes());
    assert_eq!(doc.path(), Some(tsv.as_path()));
    assert_eq!(doc.dialect().delimiter, b'\t');
    assert_eq!(state(&doc), edited);
    assert!(!doc.is_dirty());
    assert!(!doc.can_undo());
    assert!(!doc.is_unsaved_cell(&doc.row(2), 1));
    let mut reopened = Document::open(&tsv).unwrap();
    reopened.index_all();
    assert_eq!(reopened.dialect().delimiter, b'\t');
    assert_eq!(state(&reopened), edited);

    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 0), "c,d".into())]));
    doc.save(None).unwrap();
    assert_eq!(std::fs::read(&tsv).unwrap(), b"name\tnote\nc,d\t\"x\ty\"\na,b\t\"has\ttab\"\n");
    assert!(doc.can_undo());
    assert_eq!(files_in(dir.path()), 2);
}

#[test]
fn save_as_with_an_unchanged_delimiter_is_a_minimal_diff_save_that_keeps_undo() {
    for (from, to, text, delimiter) in [
        ("a.csv", "b.csv", "x,\"y\"\n1,2\n", b','),
        ("a.csv", "b.txt", "x,\"y\"\n1,2\n", b','),
        ("semi.csv", "semi.copy.csv", "x;\"y\"\n1;2\n", b';'),
        ("a.tsv", "b.tab", "x\t\"y\"\n1\t2\n", b'\t'),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join(from), dir.path().join(to));
        std::fs::write(&from, text).unwrap();
        let mut doc = Document::open(&from).unwrap();
        doc.index_all();
        assert_eq!(doc.dialect().delimiter, delimiter);
        doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 0), "9".into())]));
        doc.save_as(&to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), text.replacen('1', "9", 1), "{to:?}");
        assert_eq!(doc.dialect().delimiter, delimiter);
        assert_eq!(doc.path(), Some(to.as_path()));
        assert!(!doc.is_dirty());
        assert!(doc.can_undo());
        assert_eq!(doc.undo(), Some(CellPos::default()));
        assert_eq!(doc.cell(1, 0), "1");
        assert!(doc.is_dirty());
    }
}

fn tab_separated_csv_saved_onto_itself_converts_to_commas(mmap_threshold: u64) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.csv");
    std::fs::write(&path, "a\t\"b,c\"\r\n1\t2\r\n").unwrap();
    let mut doc = Document::open_with_threshold(&path, mmap_threshold).unwrap();
    doc.index_all();
    assert_eq!(doc.dialect().delimiter, b'\t');
    assert_eq!(doc.is_mapped(), mmap_threshold == 0);
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 1), "x\ty".into())]));
    let edited = state(&doc);
    doc.save_as(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"a,\"b,c\"\r\n1,x\ty\r\n");
    assert_eq!(doc.dialect().delimiter, b',');
    assert_eq!(state(&doc), edited);
    assert!(!doc.is_dirty());
    assert!(!doc.can_undo());
    let mut reopened = Document::open(&path).unwrap();
    reopened.index_all();
    assert_eq!(reopened.dialect().delimiter, b',');
    assert_eq!(state(&reopened), edited);
    assert_eq!(files_in(dir.path()), 1);
}

#[test]
fn tab_separated_csv_saved_onto_itself_converts_to_commas_in_memory() {
    tab_separated_csv_saved_onto_itself_converts_to_commas(u64::MAX);
}

#[test]
fn tab_separated_csv_saved_onto_itself_converts_to_commas_mapped() {
    tab_separated_csv_saved_onto_itself_converts_to_commas(0);
}

/// Like a background find holding `doc.snapshot()`. Whether renaming over the live mapping succeeds is up to
/// the OS and filesystem; either outcome must be clean.
#[test]
fn converting_a_mapped_file_onto_itself_while_a_snapshot_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.csv");
    let original = b"a\tb\n1\t2\n";
    std::fs::write(&path, original).unwrap();
    let mut doc = Document::open_with_threshold(&path, 0).unwrap();
    doc.index_all();
    assert!(doc.is_mapped());
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 0), "x".into())]));
    let before = state(&doc);
    let snapshot = doc.snapshot();
    match doc.save_as(&path) {
        Ok(()) => {
            assert_eq!(std::fs::read(&path).unwrap(), b"a,b\nx,2\n");
            assert_eq!(doc.dialect().delimiter, b',');
            assert!(!doc.can_undo());
        }
        Err(SaveError::Busy) => {
            assert_eq!(std::fs::read(&path).unwrap(), original);
            assert_eq!(doc.dialect().delimiter, b'\t');
            assert!(doc.is_dirty());
            assert!(doc.can_undo());
            assert!(doc.is_mapped());
        }
        Err(other) => panic!("expected success or Busy, got {other:?}"),
    }
    assert_eq!(state(&doc), before);
    assert_eq!(doc.path(), Some(path.as_path()));
    // The snapshot keeps reading its own source, still parsed with tabs.
    assert_eq!(state(&snapshot), before);
    assert_eq!(snapshot.dialect().delimiter, b'\t');
    assert_eq!(files_in(dir.path()), 1);
}

#[cfg(windows)]
#[test]
fn converting_a_mapped_file_onto_itself_goes_through_the_rename_fallback() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("busy.csv");
    let original = b"a\tb\n1\t2\n";
    std::fs::write(&path, original).unwrap();
    // Permit reads/writes, but deny FILE_SHARE_DELETE, forcing rename to fail.
    let guard = std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(&path).unwrap();
    let mut doc = Document::open_with_threshold(&path, 0).unwrap();
    doc.index_all();
    assert!(doc.is_mapped());
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 0), "x".into())]));
    let before = state(&doc);
    let unchanged = |doc: &mut Document| {
        assert_eq!(state(doc), before);
        assert_eq!(doc.dialect().delimiter, b'\t');
        assert_eq!(doc.path(), Some(path.as_path()));
        assert!(doc.is_dirty());
        assert_eq!(doc.undo(), Some(CellPos::default()));
        assert_eq!(doc.cell(1, 0), "1");
        assert_eq!(doc.redo(), Some(CellPos::default()));
        assert_eq!(state(doc), before);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(files_in(dir.path()), 1);
    };

    let snapshot = doc.snapshot();
    assert!(matches!(doc.save_as(&path).unwrap_err(), SaveError::Busy));
    unchanged(&mut doc);
    assert!(doc.is_mapped());
    assert_eq!(state(&snapshot), before);
    drop(snapshot);
    // The fallback drops the mapping, but the guard still blocks the rename, so the source is reopened.
    assert!(matches!(doc.save_as(&path).unwrap_err(), SaveError::Io(_)));
    unchanged(&mut doc);
    drop(guard);
    doc.save_as(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"a,b\nx,2\n");
    assert_eq!(doc.dialect().delimiter, b',');
    assert_eq!(state(&doc), before);
    assert!(!doc.can_undo());
    assert_eq!(files_in(dir.path()), 1);
}

#[test]
fn shift_jis_pipe_file_with_header_saves_as_tsv() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sjis.csv");
    let tsv = dir.path().join("sjis.tsv");
    std::fs::write(&path, sjis("ポ構|\"a|b\"\r\n聴|ポ\r\n")).unwrap();
    let mut doc = Document::open_with_header(&path, true).unwrap();
    doc.index_all();
    assert_eq!((doc.dialect().encoding, doc.dialect().delimiter), (Encoding::ShiftJis, b'|'));
    let before = state(&doc);
    assert_eq!(before.headers.as_deref(), Some(&["ポ構".to_string(), "a|b".to_string()][..]));
    doc.save_as(&tsv).unwrap();
    assert_eq!(std::fs::read(&tsv).unwrap(), sjis("ポ構\ta|b\r\n聴\tポ\r\n"));
    assert!(doc.has_header());
    assert_eq!(state(&doc), before);
    let mut reopened = Document::open_with_header(&tsv, true).unwrap();
    reopened.index_all();
    assert_eq!((reopened.dialect().encoding, reopened.dialect().delimiter), (Encoding::ShiftJis, b'\t'));
    assert_eq!(state(&reopened), before);
}

#[test]
fn failed_conversions_leave_the_document_and_files_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.csv");
    let tsv = dir.path().join("a.tsv");
    let original = sjis("名前,値\n太郎,1\n");
    std::fs::write(&path, &original).unwrap();

    let mut loading = Document::open(&path).unwrap();
    assert!(matches!(loading.save_as(&tsv).unwrap_err(), SaveError::Loading));
    assert_eq!(files_in(dir.path()), 1);

    let mut doc = Document::open(&path).unwrap();
    doc.index_all();
    doc.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 1), "🍣".into())]));
    let edited = state(&doc);
    for (target, unencodable) in [(tsv.clone(), true), (dir.path().join("missing").join("a.tsv"), false)] {
        let error = doc.save_as(&target).unwrap_err();
        assert_eq!(matches!(error, SaveError::Unencodable { .. }), unencodable, "{error:?}");
        assert_eq!(matches!(error, SaveError::Io(_)), !unencodable, "{error:?}");
        assert_eq!(state(&doc), edited);
        assert_eq!(doc.dialect().delimiter, b',');
        assert_eq!(doc.path(), Some(path.as_path()));
        assert!(doc.is_dirty());
        assert!(doc.can_undo());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(files_in(dir.path()), 1);
    }
}
