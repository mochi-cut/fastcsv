mod common;

use common::{assert_stats, document, state, write};
use fastcsv_core::{CellPos, ColId, Document, RowId, index::RowIndex};

#[test]
fn incomplete_index_only_exposes_finished_rows_and_exact_progress() {
    let source = std::sync::Arc::new(fastcsv_core::Source::from_bytes(b"a,b\nc,d\nlast".to_vec()));
    let mut indexer = fastcsv_core::Indexer::new(source, 0, b',', b'"');
    let mut idx = RowIndex::new(12);
    assert!(!idx.is_complete());
    assert!(idx.is_empty());
    assert_eq!(idx.progress(), 0.0);
    idx.append(indexer.next_chunk(2));
    assert_eq!(idx.len(), 0);
    assert_eq!(idx.progress(), 2.0 / 12.0);
    idx.append(indexer.next_chunk(2));
    assert_eq!(idx.len(), 1);
    assert_eq!(idx.row_range(0), 0..4);
    assert_eq!(idx.max_fields(), 2);
    assert_eq!(idx.progress(), 4.0 / 12.0);
    idx.append(indexer.next_chunk(5));
    assert_eq!(idx.len(), 2);
    assert_eq!(idx.row_range(1), 4..8);
    assert_eq!(idx.progress(), 9.0 / 12.0);
    idx.append(indexer.next_chunk(3));
    assert!(idx.is_complete());
    assert_eq!(idx.len(), 3);
    assert_eq!(idx.row_range(2), 8..12);
    assert_eq!(idx.progress(), 1.0);
    assert_eq!(RowIndex::new(0).progress(), 1.0);
}

#[test]
fn utf8_bom_and_first_row_boundaries_are_chunk_invariant() {
    let bytes = b"\xEF\xBB\xBF\"a\nb\",c\r\nx,y";
    let dialect = fastcsv_core::Dialect { encoding: fastcsv_core::Encoding::Utf8Bom, ..Default::default() };
    for budget in 1..=bytes.len() {
        let idx = common::index(bytes, &dialect, budget);
        assert_eq!(common::starts(&idx), [3, 12]);
        assert_eq!(idx.row_range(0), 3..12);
        assert_eq!(idx.row_range(1), 12..15);
        assert_eq!(idx.max_fields(), 2);
    }
}

#[test]
fn streaming_index_appends_to_edited_explicit_order_without_resurrecting_deletions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.csv");
    std::fs::write(&path, "h1,h2\na,1\nb,2\nc,3,extra\nd,4\n").unwrap();
    let mut doc = Document::open_with_header(&path, true).unwrap();
    let mut indexer = doc.indexer().unwrap();
    doc.append_index(indexer.next_chunk(14)); // header and two completed data rows
    assert!(doc.is_loading());
    assert_eq!(doc.row_count(), 2);
    assert_eq!(doc.load_progress(), 14.0 / doc.source_len() as f32);
    doc.edit(CellPos::default(), |e| {
        e.move_rows(1, 1, -1);
        e.delete_rows(1, 1); // Orig(1) stays deleted as later chunks arrive
        e.insert_rows(0, 1);
        e.set_cells([(CellPos::new(0, 0), "new".into())]);
        e.insert_cols(1, 1);
    });
    let frozen = doc.snapshot();
    let captured = state(&frozen);
    loop {
        let chunk = indexer.next_chunk(1);
        let done = chunk.done;
        doc.append_index(chunk);
        if done {
            break;
        }
    }
    assert!(!doc.is_loading());
    assert!(doc.indexer().is_none());
    assert_eq!(doc.row_count(), 4);
    assert_eq!(
        (0..4).map(|r| doc.row_id(r)).collect::<Vec<_>>(),
        [RowId::New(0), RowId::Orig(2), RowId::Orig(3), RowId::Orig(4)]
    );
    assert_eq!(
        (0..4).map(|c| doc.col_id(c)).collect::<Vec<_>>(),
        [ColId::Orig(0), ColId::New(0), ColId::Orig(1), ColId::Orig(2)]
    );
    assert_eq!(
        state(&doc).rows,
        [vec!["new", "", "", ""], vec!["b", "", "2", ""], vec!["c", "", "3", "extra"], vec!["d", "", "4", ""]]
    );
    assert_eq!(state(&frozen), captured);
    assert_eq!(doc.undo(), Some(CellPos::default()));
    assert_eq!(state(&doc).rows, [vec!["a", "1", ""], vec!["b", "2", ""], vec!["c", "3", "extra"], vec!["d", "4", ""]]);
    assert!(!doc.is_dirty());
}

#[test]
fn header_toggle_undo_redo_preserves_explicit_row_positions_and_deletions() {
    for scenario in 0..3 {
        let mut doc = document("h\na\nb\n", false);
        doc.edit(CellPos::default(), |e| match scenario {
            0 => {
                e.move_rows(0, 1, 2);
            }
            1 => e.delete_rows(0, 1),
            _ => e.insert_rows(0, 1),
        });
        let before = state(&doc);
        doc.edit(CellPos::default(), |e| e.set_header(true));
        assert!(doc.has_header());
        assert_eq!(doc.header_name(0), "h"); // the API always uses physical Orig(0)
        assert_eq!(
            state(&doc).rows,
            if scenario == 2 { vec![vec![""], vec!["a"], vec!["b"]] } else { vec![vec!["a"], vec!["b"]] }
        );
        let after = state(&doc);
        assert_eq!(doc.undo(), Some(CellPos::default()));
        assert_eq!(state(&doc), before, "scenario {scenario}");
        assert_eq!(doc.redo(), Some(CellPos::default()));
        assert_eq!(state(&doc), after);
        doc.edit(CellPos::default(), |e| e.set_header(false));
        assert_eq!(doc.row_id(0), RowId::Orig(0));
        let off = state(&doc);
        doc.undo();
        assert_eq!(state(&doc), after);
        doc.redo();
        assert_eq!(state(&doc), off);
    }
}

fn check_header_toggle_before_indexing(has_header: bool, explicit: bool, undo_before_indexing: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("header.csv");
    let bytes: &[u8] = if has_header { b"name,value\na,1\nb,2\n" } else { b"0,1\na,2\nb,3\n" };
    std::fs::write(&path, bytes).unwrap();
    let mut doc = if has_header { Document::open_with_header(&path, true) } else { Document::open(&path) }.unwrap();
    assert_eq!(doc.has_header(), has_header);
    assert_eq!(doc.row_count(), 0);
    if explicit {
        doc.edit(CellPos::default(), |e| e.insert_rows(0, 1));
    }
    doc.edit(CellPos::default(), |e| e.set_header(!has_header));
    if undo_before_indexing {
        assert!(doc.undo().is_some());
    }
    let mut indexer = doc.indexer().unwrap();
    loop {
        let chunk = indexer.next_chunk(1);
        let done = chunk.done;
        doc.append_index(chunk);
        if done {
            break;
        }
    }
    let toggled = (!undo_before_indexing).then(|| (state(&doc), write(&doc).0));
    if !undo_before_indexing {
        assert!(doc.undo().is_some());
    }
    let mut expected = Document::from_bytes(bytes.to_vec(), Some(doc.dialect().clone()));
    // Rows inserted before any chunks precede all subsequently loaded data.
    if explicit {
        expected.edit(CellPos::default(), |e| e.insert_rows(0, 1));
    }
    let assert_restored = |doc: &Document| {
        assert_eq!(state(doc), state(&expected));
        assert_eq!(doc.header_name(0), if has_header { "name" } else { "" });
        assert_eq!(doc.row_count(), 3 - usize::from(has_header) + usize::from(explicit));
        assert_eq!((0..doc.row_count()).filter(|&r| doc.row_id(r) == RowId::Orig(0)).count(), usize::from(!has_header));
        let (written, stats) = write(doc);
        assert_eq!(written, write(&expected).0);
        if !explicit {
            assert_eq!(written, bytes);
        }
        assert_stats(&written, &stats, doc.dialect());
    };
    assert_restored(&doc);
    for _ in 0..2 {
        assert!(doc.redo().is_some());
        assert_eq!(doc.has_header(), !has_header);
        if let Some((ref expected_state, ref expected_bytes)) = toggled {
            assert_eq!(state(&doc), *expected_state);
            assert_eq!(write(&doc).0, *expected_bytes);
        }
        assert!(doc.undo().is_some());
        assert_restored(&doc);
    }
}

#[test]
fn empty_identity_index_header_off_then_append_and_undo_has_no_duplicate_header() {
    check_header_toggle_before_indexing(true, false, false);
}

#[test]
fn empty_identity_index_header_on_then_append_and_undo_preserves_row_zero() {
    check_header_toggle_before_indexing(false, false, false);
}

#[test]
fn empty_explicit_index_header_toggles_restore_loaded_row_zero_in_both_directions() {
    for has_header in [false, true] {
        for undo_before_indexing in [false, true] {
            check_header_toggle_before_indexing(has_header, true, undo_before_indexing);
        }
    }
}

#[test]
fn identity_header_history_survives_later_explicit_order_and_index_chunks() {
    for has_header in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("header.csv");
        let bytes: &[u8] = if has_header { b"h\n1\n2\n" } else { b"0\n1\n2\n" };
        std::fs::write(&path, bytes).unwrap();
        let mut doc = if has_header { Document::open_with_header(&path, true) } else { Document::open(&path) }.unwrap();
        assert_eq!(doc.has_header(), has_header);
        doc.edit(CellPos::default(), |e| e.set_header(!has_header));
        doc.edit(CellPos::default(), |e| e.insert_rows(0, 1));
        doc.index_all();
        let after = state(&doc);
        assert!(doc.undo().is_some());
        assert!(doc.undo().is_some());
        assert_eq!(write(&doc).0, bytes);
        assert_eq!(doc.has_header(), has_header);
        assert!(doc.redo().is_some());
        assert!(doc.redo().is_some());
        assert_eq!(state(&doc), after);
    }
}

#[test]
fn repeated_cell_edits_merge_and_invert_to_pre_transaction_values() {
    let mut doc = document("header,other\noriginal,value\n", true);
    let initial = state(&doc);
    let before = CellPos::new(0, 0);
    let after = CellPos::new(0, 1);
    doc.edit(before, |e| {
        e.set_cells([(before, "first".into()), (before, "second".into())]);
        e.set_cells([(before, "third".into())]);
        e.set_header_cells([(0, "h1".into()), (0, "h2".into())]);
        e.set_header_cells([(0, "final header".into())]);
        e.set_cursor(after);
    });
    assert_eq!(doc.cell(0, 0), "third");
    assert_eq!(doc.header_name(0), "final header");
    let final_state = state(&doc);
    assert_eq!(doc.undo(), Some(before));
    assert_eq!(state(&doc), initial);
    assert!(!doc.is_dirty());
    assert_eq!(doc.undo(), None);
    assert_eq!(doc.redo(), Some(after));
    assert_eq!(state(&doc), final_state);
}

#[test]
fn repeated_cells_in_one_batch_can_finish_at_the_original_value() {
    let mut doc = document("header\noriginal\n", true);
    let p = CellPos::default();
    doc.edit(p, |e| {
        e.set_cells([(p, "temporary".into()), (p, "original".into())]);
        e.set_header_cells([(0, "temporary".into()), (0, "header".into())]);
    });
    assert_eq!(doc.cell(0, 0), "original");
    assert_eq!(doc.header_name(0), "header");
    assert!(!doc.row(0).is_edited(0));
    assert!(!doc.is_unsaved_cell(&doc.row(0), 0));
    doc.undo();
    assert_eq!(doc.cell(0, 0), "original");
    doc.redo();
    assert_eq!(doc.cell(0, 0), "original");
}

#[test]
fn zero_count_and_out_of_bounds_operations_do_not_create_history() {
    let mut doc = document("h1,h2\na,b\nc,d\n", true);
    let initial = state(&doc);
    doc.edit(CellPos::default(), |e| {
        for at in [0, 1, 99, usize::MAX] {
            e.insert_rows(at, 0);
            e.insert_cols(at, 0);
            e.delete_rows(at, 0);
            e.delete_cols(at, 0);
            assert_eq!(e.move_rows(at, 0, 3), at);
            assert_eq!(e.move_cols(at, 0, -3), at);
        }
        e.delete_rows(usize::MAX, 2);
        e.delete_cols(usize::MAX, 2);
        assert_eq!(e.move_rows(usize::MAX, 2, 1), usize::MAX);
        assert_eq!(e.move_cols(usize::MAX, 2, -1), usize::MAX);
        e.set_cells([(CellPos::new(99, 99), "ignored".into())]);
        e.set_header_cells([(99, "ignored".into())]);
        e.set_header(true);
    });
    assert_eq!(state(&doc), initial);
    assert!(!doc.is_dirty());
    assert!(!doc.can_undo());
    assert!(!doc.can_redo());
    assert_eq!(doc.undo(), None);
}

#[test]
fn out_of_bounds_insertions_clamp_and_counts_saturate() {
    let mut doc = document("h\na\nb\n", true);
    let initial = state(&doc);
    doc.edit(CellPos::default(), |e| {
        e.insert_rows(usize::MAX, 1);
        e.insert_cols(usize::MAX, 1);
    });
    assert_eq!(doc.row_id(2), RowId::New(0));
    assert_eq!(doc.col_id(1), ColId::New(0));
    doc.edit(CellPos::default(), |e| {
        e.delete_rows(1, usize::MAX);
        e.delete_cols(1, usize::MAX);
    });
    assert_eq!((doc.row_count(), doc.col_count()), (1, 1));
    doc.undo();
    doc.undo();
    assert_eq!(state(&doc), initial);
}

#[test]
fn empty_documents_and_deleting_all_dimensions_undo_exactly() {
    for header in [false, true] {
        let mut empty = document("", header);
        assert_eq!(empty.bounds(), fastcsv_core::Bounds { rows: 0, cols: 0 });
        assert!(empty.header().is_none());
        empty.edit(CellPos::default(), |e| {
            e.delete_rows(0, 100);
            e.delete_cols(0, 100);
            e.set_header_cells([(0, "ignored".into())]);
        });
        assert!(!empty.can_undo());
        empty.edit(CellPos::default(), |e| {
            e.insert_rows(0, 2);
            e.insert_cols(0, 2);
            e.set_cells([(CellPos::new(1, 1), "new".into())]);
        });
        assert_eq!(state(&empty).rows, [["", ""], ["", "new"]]);
        empty.undo();
        assert_eq!((empty.row_count(), empty.col_count()), (0, 0));
        assert!(!empty.is_dirty());
    }
    let mut doc = document("h1,h2\na,b\nc,d\n", true);
    let initial = state(&doc);
    doc.edit(CellPos::default(), |e| e.delete_rows(0, 99));
    assert_eq!((doc.row_count(), doc.col_count()), (0, 2));
    assert_eq!(write(&doc).0, b"h1,h2\n");
    doc.edit(CellPos::default(), |e| e.delete_cols(0, 99));
    assert_eq!((doc.row_count(), doc.col_count()), (0, 0));
    assert_eq!(write(&doc).0, b"\n");
    doc.undo();
    doc.undo();
    assert_eq!(state(&doc), initial);
}

#[test]
fn writer_stats_describe_zero_column_and_final_empty_rows() {
    let mut doc = document("a\nb", false);
    doc.edit(CellPos::default(), |e| e.delete_cols(0, 1));
    let (bytes, stats) = write(&doc);
    assert_eq!(bytes, b"\n\"\"");
    assert_eq!(stats.max_fields, 1); // CSV encodes a blank record as one empty field.
    assert_stats(&bytes, &stats, doc.dialect());
    let mut doc = document("\nx", false);
    doc.edit(CellPos::default(), |e| {
        e.move_rows(0, 1, 1);
    });
    let (bytes, stats) = write(&doc);
    assert_eq!(bytes, b"x\n\"\"");
    assert_stats(&bytes, &stats, doc.dialect());
    assert_eq!(state(&Document::from_bytes(bytes, Some(doc.dialect().clone()))).rows, [["x"], [""]]);
}
