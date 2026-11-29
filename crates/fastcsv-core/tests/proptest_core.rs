//! Fixed seeds make CI reproducible; persistence is disabled so failures never
//! create proptest-regressions files in the working tree.
mod common;

use common::{State, assert_conversions, assert_stats, index, starts, state, write};
use fastcsv_core::{CellPos, Dialect, Document, Encoding, LineEnding};
use proptest::{prelude::*, test_runner::RngSeed};

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(0xFA57_C5A0),
        ..ProptestConfig::default()
    }
}

fn value() -> impl Strategy<Value = String> {
    let special = prop::collection::vec(
        prop_oneof![
            Just(""),
            Just("a"),
            Just("Z9"),
            Just(" "),
            Just("  edge  "),
            Just(","),
            Just("\t"),
            Just(";"),
            Just("|"),
            Just("\""),
            Just("\n"),
            Just("\r\n"),
            Just("ポ"),
            Just("構"),
            Just("聴"),
            Just("日本語"),
        ],
        0..5,
    )
    .prop_map(|parts| parts.concat());
    prop_oneof![4 => special, 1 => "[ -~]{0,16}"]
}

type Dataset = Vec<Vec<(String, bool)>>;

fn dataset() -> impl Strategy<Value = Dataset> {
    prop::collection::vec(prop::collection::vec((value(), any::<bool>()), 0..6), 0..9)
}

// Independent CSV fixture encoder: deliberately doesn't call the core writer or parser.
fn encode(rows: &Dataset, dialect: &Dialect, trailing: bool) -> (Vec<u8>, Vec<Vec<String>>, Vec<u64>) {
    let mut bytes = if dialect.encoding == Encoding::Utf8Bom { vec![0xEF, 0xBB, 0xBF] } else { Vec::new() };
    let mut values = Vec::new();
    let mut offsets = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        offsets.push(bytes.len() as u64);
        let mut body = String::new();
        for (c, (value, quoted)) in row.iter().enumerate() {
            if c > 0 {
                body.push(dialect.delimiter as char);
            }
            if *quoted || value.contains([dialect.delimiter as char, '"', '\n', '\r']) {
                body.push('"');
                body.push_str(&value.replace('"', "\"\""));
                body.push('"');
            } else {
                body.push_str(value);
            }
        }
        // A final bare empty row without a newline has no byte representation.
        if body.is_empty() && !trailing && r + 1 == rows.len() {
            body.push_str("\"\"");
        }
        bytes.extend_from_slice(&dialect.encoding.encode(&body).unwrap());
        if trailing || r + 1 < rows.len() {
            bytes.extend_from_slice(dialect.line_ending.as_bytes());
        }
        values.push(if row.is_empty() { vec![String::new()] } else { row.iter().map(|(v, _)| v.clone()).collect() });
    }
    (bytes, values, offsets)
}

proptest! {
    #![proptest_config(config(32))]

    #[test]
    fn parse_index_writer_agree_for_all_dialects(rows in dataset(), crlf in any::<bool>(), medium in 8usize..257) {
        // Cross the dialect dimensions in EVERY case, including the CP932 pipe trail byte.
        for delimiter in *b",\t;|" {
            for encoding in [Encoding::Utf8, Encoding::Utf8Bom, Encoding::ShiftJis] {
                for has_header in [false, true] {
                    for trailing in [false, true] {
                        let dialect = Dialect {
                            delimiter, encoding, has_header,
                            line_ending: if crlf { LineEnding::CrLf } else { LineEnding::Lf },
                            ..Default::default()
                        };
                        let (bytes, mut expected, offsets) = encode(&rows, &dialect, trailing);
                        let cols = expected.iter().map(Vec::len).max().unwrap_or(0);
                        for row in &mut expected { row.resize(cols, String::new()); }
                        let headers = if has_header && !expected.is_empty() { Some(expected.remove(0)) } else { None };
                        let expected = State { has_header, headers, rows: expected, cols };
                        for budget in [1, 2, 3, 4, 5, 6, 7, medium, bytes.len().max(1), usize::MAX] {
                            let idx = index(&bytes, &dialect, budget);
                            prop_assert!(idx.is_complete());
                            prop_assert_eq!(idx.progress(), 1.0);
                            prop_assert_eq!(idx.len(), rows.len());
                            prop_assert_eq!(idx.max_fields() as usize, cols);
                            prop_assert_eq!(starts(&idx), offsets.clone(), "budget={}, dialect={:?}", budget, dialect);
                            if !rows.is_empty() {
                                prop_assert_eq!(idx.row_range(0).start, encoding.data_start());
                            }
                        }
                        let doc = Document::from_bytes(bytes.clone(), Some(dialect.clone()));
                        prop_assert_eq!(state(&doc), expected.clone());
                        let (written, stats) = write(&doc);
                        prop_assert_eq!(&written, &bytes, "verbatim passthrough: {:?}", dialect);
                        assert_stats(&written, &stats, &dialect);
                        assert_conversions(&doc);
                        let reloaded = Document::from_bytes(written, Some(dialect));
                        prop_assert_eq!(state(&reloaded), expected);
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Edit {
    Cells(usize, usize, String, String),
    HeaderCells(usize, String),
    InsertRows(usize, usize),
    DeleteRows(usize, usize),
    MoveRows(usize, usize, isize),
    InsertCols(usize, usize),
    DeleteCols(usize, usize),
    MoveCols(usize, usize, isize),
    Header(bool),
    Save,
    Undo,
    Redo,
}

fn operation(with_save: bool) -> impl Strategy<Value = Edit> {
    prop_oneof![
        5 => (0usize..12, 0usize..10, value(), value()).prop_map(|(r,c,a,b)| Edit::Cells(r,c,a,b)),
        2 => (0usize..10, value()).prop_map(|(c,v)| Edit::HeaderCells(c,v)),
        2 => (0usize..12, 0usize..3).prop_map(|(a,n)| Edit::InsertRows(a,n)),
        2 => (0usize..12, 0usize..4).prop_map(|(a,n)| Edit::DeleteRows(a,n)),
        2 => (0usize..12, 0usize..4, -8isize..9).prop_map(|(a,n,d)| Edit::MoveRows(a,n,d)),
        2 => (0usize..10, 0usize..3).prop_map(|(a,n)| Edit::InsertCols(a,n)),
        2 => (0usize..10, 0usize..4).prop_map(|(a,n)| Edit::DeleteCols(a,n)),
        2 => (0usize..10, 0usize..4, -8isize..9).prop_map(|(a,n,d)| Edit::MoveCols(a,n,d)),
        2 => any::<bool>().prop_map(Edit::Header),
        1 => Just(if with_save { Edit::Save } else { Edit::Undo }),
        1 => Just(Edit::Undo), 1 => Just(Edit::Redo),
    ]
}

fn apply(doc: &mut Document, op: &Edit) {
    doc.edit(CellPos::default(), |e| match op {
        Edit::Cells(r, c, a, b) => {
            let p = CellPos::new(*r, *c);
            e.set_cells([(p, a.clone()), (p, b.clone()), (CellPos::new(r.saturating_add(1), *c), a.clone())]);
            e.set_cells([(p, a.clone()), (p, b.clone())]);
        }
        Edit::HeaderCells(c, v) => e.set_header_cells([(*c, v.clone()), (*c, format!("{v}last"))]),
        Edit::InsertRows(a, n) => e.insert_rows(*a, *n),
        Edit::DeleteRows(a, n) => e.delete_rows(*a, *n),
        Edit::MoveRows(a, n, d) => {
            e.move_rows(*a, *n, *d);
        }
        Edit::InsertCols(a, n) => e.insert_cols(*a, *n),
        Edit::DeleteCols(a, n) => e.delete_cols(*a, *n),
        Edit::MoveCols(a, n, d) => {
            e.move_cols(*a, *n, *d);
        }
        Edit::Header(on) => e.set_header(*on),
        _ => unreachable!(),
    });
    match op {
        Edit::Cells(r, c, a, b) => {
            if *r < doc.row_count() && *c < doc.col_count() {
                assert_eq!(doc.cell(*r, *c), b.as_str());
            }
            if r.saturating_add(1) < doc.row_count() && *c < doc.col_count() {
                assert_eq!(doc.cell(r + 1, *c), a.as_str());
            }
        }
        Edit::HeaderCells(c, value) if doc.header().is_some() && *c < doc.col_count() => {
            assert_eq!(doc.header_name(*c), format!("{value}last"));
        }
        _ => {}
    }
}

/// Whether the transaction into history depth `d` kept the written output; only header toggles may.
fn keeps_output(outputs: &[Vec<u8>], header_only: &[bool], d: usize) -> bool {
    header_only[d] && outputs[d - 1] == outputs[d]
}

/// The document is clean exactly when every transaction between the save point and `depth` kept the output.
fn expect_clean(saved: Option<usize>, depth: usize, outputs: &[Vec<u8>], header_only: &[bool]) -> bool {
    saved.is_some_and(|s| (s.min(depth) + 1..=s.max(depth)).all(|d| keeps_output(outputs, header_only, d)))
}

fn check_sequence(rows: Dataset, ops: Vec<Edit>, dialect: Dialect, trailing: bool) {
    let (bytes, _, _) = encode(&rows, &dialect, trailing);
    let mut doc = Document::from_bytes(bytes, Some(dialect));
    let initial = state(&doc);
    let mut history = vec![initial.clone()];
    // Written bytes at each history depth, and whether the transaction into it only toggled the header.
    let mut outputs = vec![write(&doc).0];
    let mut header_only = vec![false];
    let mut saved_bytes = outputs[0].clone();
    let mut depth = 0usize;
    let mut saved = Some(0usize);
    let mut frozen = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sequence.csv");

    for (step, op) in ops.iter().enumerate() {
        if step % 5 == 0 {
            let snap = doc.snapshot();
            let (bytes, _) = write(&snap);
            frozen.push((snap, state(&doc), bytes));
        }
        match op {
            Edit::Save => {
                doc.save(Some(&path)).unwrap();
                saved = Some(depth);
                saved_bytes = std::fs::read(&path).unwrap();
                assert_eq!(saved_bytes, write(&doc).0);
                assert_eq!(doc.path(), Some(path.as_path()));
            }
            Edit::Undo => {
                assert_eq!(doc.undo().is_some(), depth > 0);
                depth = depth.saturating_sub(1);
            }
            Edit::Redo => {
                let can_redo = depth + 1 < history.len();
                assert_eq!(doc.redo().is_some(), can_redo);
                depth += usize::from(can_redo);
            }
            _ => {
                // Detect whether this edit actually recorded a transaction without relying
                // on cell equality (an edit can legitimately produce the same visible values).
                let before = state(&doc);
                apply(&mut doc, op);
                let after = state(&doc);
                // The exact depth is available through an undo walk on the actual stack.
                // Restore every transaction immediately, keeping the save point intact.
                let mut actual_depth = 0;
                while doc.undo().is_some() {
                    actual_depth += 1;
                }
                for _ in 0..actual_depth {
                    assert!(doc.redo().is_some());
                }
                if actual_depth == depth + 1 {
                    if saved.is_some_and(|s| s > depth) {
                        // The save point was on the discarded redo branch; it moves here when every
                        // discarded step back to it kept the output, and is lost otherwise.
                        saved = expect_clean(saved, depth, &outputs, &header_only).then_some(depth);
                    }
                    history.truncate(depth + 1);
                    outputs.truncate(depth + 1);
                    header_only.truncate(depth + 1);
                    history.push(after);
                    outputs.push(write(&doc).0);
                    header_only.push(matches!(op, Edit::Header(_)));
                    depth += 1;
                } else {
                    assert_eq!(actual_depth, depth);
                    assert_eq!(after, before);
                }
            }
        }
        assert_eq!(state(&doc), history[depth], "step={step}, op={op:?}");
        assert_eq!(
            doc.is_dirty(),
            !expect_clean(saved, depth, &outputs, &header_only),
            "step={step}, op={op:?}, saved={saved:?}, depth={depth}"
        );
        if !doc.is_dirty() {
            assert_eq!(write(&doc).0, saved_bytes, "a clean document must write the saved file, step={step}");
        }
        let (bytes, stats) = write(&doc);
        assert_stats(&bytes, &stats, doc.dialect());
        assert_conversions(&doc);
        for (snap, captured, written) in &frozen {
            assert_eq!(state(snap), *captured, "snapshot changed at step {step}");
            assert_eq!(write(snap).0, *written, "snapshot serialization changed at step {step}");
        }
    }
    // Check the whole current branch, including its redo tail, then return to
    // the exact depth and state at which the generated sequence finished.
    let final_state = state(&doc);
    let final_depth = depth;
    while doc.undo().is_some() {
        depth -= 1;
        assert_eq!(state(&doc), history[depth]);
        assert_eq!(doc.is_dirty(), !expect_clean(saved, depth, &outputs, &header_only));
    }
    assert_eq!(state(&doc), initial);
    assert_eq!(doc.is_dirty(), !expect_clean(saved, 0, &outputs, &header_only));
    for (d, expected_state) in history.iter().enumerate().skip(1) {
        assert!(doc.redo().is_some());
        assert_eq!(&state(&doc), expected_state);
        assert_eq!(doc.is_dirty(), !expect_clean(saved, d, &outputs, &header_only));
    }
    for _ in final_depth + 1..history.len() {
        assert!(doc.undo().is_some());
    }
    assert_eq!(state(&doc), final_state);
}

proptest! {
    #![proptest_config(config(64))]

    #[test]
    fn random_edits_undo_redo_stats_and_snapshots(
        rows in dataset(), ops in prop::collection::vec(operation(false), 1..40),
        header in any::<bool>(), encoding in 0usize..3, delimiter in 0usize..4, trailing in any::<bool>(),
        line_ending in prop_oneof![Just(LineEnding::Lf), Just(LineEnding::CrLf)]
    ) {
        check_sequence(rows, ops, Dialect {
            has_header: header, encoding: [Encoding::Utf8, Encoding::Utf8Bom, Encoding::ShiftJis][encoding],
            delimiter: b",\t;|"[delimiter], line_ending, ..Default::default()
        }, trailing);
    }

    #[test]
    fn random_edits_with_save_points_and_divergent_branches(
        rows in dataset(), ops in prop::collection::vec(operation(true), 1..40),
        header in any::<bool>(), encoding in 0usize..3, delimiter in 0usize..4, trailing in any::<bool>(),
        line_ending in prop_oneof![Just(LineEnding::Lf), Just(LineEnding::CrLf)]
    ) {
        check_sequence(rows, ops, Dialect {
            has_header: header, encoding: [Encoding::Utf8, Encoding::Utf8Bom, Encoding::ShiftJis][encoding],
            delimiter: b",\t;|"[delimiter], line_ending, ..Default::default()
        }, trailing);
    }
}
