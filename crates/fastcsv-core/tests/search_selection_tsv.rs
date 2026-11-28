mod common;

use std::sync::atomic::AtomicBool;

use common::document;
use fastcsv_core::{
    Bounds, CellPos, CellRange, Matcher, SearchQuery, Selection,
    tsv::{parse_tsv, to_tsv},
};

fn matcher(text: &str, regex: bool, whole_cell: bool) -> Matcher {
    Matcher::new(&SearchQuery { text: text.into(), regex, whole_cell, case_sensitive: true }).unwrap().unwrap()
}

#[test]
fn cancellation_stops_before_scanning_and_can_be_cleared() {
    let text = format!("header\n{}", "match\n".repeat(4096));
    let doc = document(&text, true);
    let cancel = AtomicBool::new(true);
    let found = doc.find_all(&matcher("match", false, true), usize::MAX, &cancel);
    assert!(found.cancelled);
    assert!(!found.truncated);
    assert!(found.cells.is_empty()); // cancellation is checked at row zero, not after 1024 rows
    cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    let found = doc.find_all(&matcher("match", false, true), usize::MAX, &cancel);
    assert!(!found.cancelled);
    assert!(!found.truncated);
    assert_eq!(found.cells, (0..4096).map(|r| CellPos::new(r, 0)).collect::<Vec<_>>());
}

#[test]
fn whole_cell_literal_multiline_and_crlf() {
    for text in ["first\nsecond", "first\r\nsecond", "line\n", "line\r\n"] {
        let m = matcher(text, false, true);
        assert!(m.is_match(text));
        assert!(!m.is_match(&format!("{text}extra")));
        assert!(!m.is_match(&format!("prefix{text}")));
        assert_eq!(m.replace(text, "$1"), "$1");
    }
}

#[test]
fn whole_cell_regex_multiline_respects_explicit_dotall_and_absolute_anchors() {
    for text in ["first\nsecond", "first\r\nsecond"] {
        assert!(matcher(r"(?s)first.*second", true, true).is_match(text));
        assert!(!matcher(r"first.*second", true, true).is_match(text));
        assert!(matcher(r"first\r?\nsecond", true, true).is_match(text));
        // A user-supplied multiline flag must not weaken whole-cell boundaries.
        assert!(!matcher(r"(?m)second", true, true).is_match(text));
        assert!(!matcher(r"(?m)first", true, true).is_match(text));
    }
    assert!(!matcher("line", true, true).is_match("line\n"));
    assert!(!matcher("line", false, true).is_match("line\r\n"));
}

#[test]
fn zero_width_replacements_terminate_with_exact_results() {
    for (pattern, input, expected) in [
        ("^", "abc", "_abc"),
        ("$", "abc", "abc_"),
        ("^|$", "abc", "_abc_"),
        ("a*", "bbb", "_b_b_b_"),
        ("a*", "aa", "_"),
        ("a*", "", "_"),
        (r"\b", "ab cd", "_ab_ _cd_"),
        ("(?m)^", "a\nb", "_a\n_b"),
    ] {
        assert_eq!(matcher(pattern, true, false).replace(input, "_"), expected, "{pattern:?}, {input:?}");
    }
    let error = Matcher::new(&SearchQuery { text: "(?=a)".into(), regex: true, ..Default::default() }).unwrap_err();
    assert_eq!(error, "error: look-around, including look-ahead and look-behind, is not supported");
}

#[test]
fn find_all_tracks_moved_deleted_cells_and_excludes_only_the_header() {
    let mut doc = document("hit,h2,h3\na,hit,b\nhit,c,hit\nlast,x,y\n", true);
    let m = matcher("hit", false, true);
    let cancel = AtomicBool::new(false);
    assert_eq!(doc.find_all(&m, 99, &cancel).cells, [CellPos::new(0, 1), CellPos::new(1, 0), CellPos::new(1, 2)]);
    doc.edit(CellPos::default(), |e| {
        e.move_rows(1, 1, -1);
        e.move_cols(2, 1, -2);
        e.delete_rows(2, 1);
        e.delete_cols(1, 1);
    });
    assert_eq!(doc.header_name(0), "h3");
    assert_eq!(doc.find_all(&m, 99, &cancel).cells, [CellPos::new(0, 0), CellPos::new(1, 1)]);
    doc.edit(CellPos::default(), |e| e.set_header_cells([(0, "hit".into())]));
    assert_eq!(doc.find_all(&m, 99, &cancel).cells, [CellPos::new(0, 0), CellPos::new(1, 1)]);
    doc.edit(CellPos::default(), |e| e.set_header(false));
    let found = doc.find_all(&m, 99, &cancel);
    assert_eq!(found.cells, [CellPos::new(0, 0), CellPos::new(1, 0), CellPos::new(2, 1)]);
    assert!(!found.cancelled);
    assert!(!found.truncated);
    let found = doc.find_all(&m, 0, &cancel);
    assert!(found.truncated);
    assert!(found.cells.is_empty());
}

#[test]
fn empty_search_and_invalid_regex_have_exact_outcomes() {
    assert!(matches!(Matcher::new(&SearchQuery::default()), Ok(None)));
    let error = Matcher::new(&SearchQuery { text: "(".into(), regex: true, ..Default::default() }).unwrap_err();
    assert_eq!(error, "error: unclosed group");
    assert_eq!(matcher(r"(a)(b)", true, false).replace("ab ab", "$2$1"), "ba ba");
    assert_eq!(matcher("ab", false, false).replace("ab ab", "$2$1"), "$2$1 $2$1");
}

#[test]
fn empty_bounds_clamp_moves_and_selections_to_zero() {
    let bounds = Bounds { rows: 0, cols: 0 };
    let mut s = Selection::at(CellPos::new(9, 8));
    s.clamp(bounds);
    assert_eq!(s, Selection::default());
    s.move_to(CellPos::new(usize::MAX, usize::MAX), false, bounds);
    s.move_by(isize::MIN, isize::MAX, true, bounds);
    s.move_to_edge(1, 1, true, bounds);
    s.select_all(bounds);
    s.select_rows(bounds);
    s.select_cols(bounds);
    assert_eq!(s, Selection::default());
    // CellRange is inclusive; zero bounds use the origin as a cursor sentinel.
    assert!(s.range().is_single());
    assert_eq!(s.range().cell_count(), 1);
}

#[test]
fn clamp_preserves_valid_selection_and_handles_each_zero_axis() {
    let original = Selection { active: CellPos::new(8, 7), anchor: CellPos::new(9, 6), head: CellPos::new(2, 1) };
    let mut s = original;
    s.clamp(Bounds { rows: 10, cols: 8 });
    assert_eq!(s, original);
    s.clamp(Bounds { rows: 4, cols: 3 });
    assert_eq!(s, Selection { active: CellPos::new(3, 2), anchor: CellPos::new(3, 2), head: CellPos::new(2, 1) });
    s.clamp(Bounds { rows: 0, cols: 2 });
    assert_eq!(s, Selection { active: CellPos::new(0, 1), anchor: CellPos::new(0, 1), head: CellPos::new(0, 1) });
    s.clamp(Bounds { rows: 2, cols: 0 });
    assert_eq!(s, Selection::default());
}

#[test]
fn reverse_selections_extend_and_select_whole_rows_or_columns() {
    let bounds = Bounds { rows: 10, cols: 8 };
    for (anchor, head) in [
        (CellPos::new(7, 2), CellPos::new(1, 5)),
        (CellPos::new(2, 6), CellPos::new(7, 1)),
        (CellPos::new(7, 6), CellPos::new(1, 2)),
    ] {
        let mut s = Selection::at(anchor);
        s.move_to(head, true, bounds);
        assert_eq!(s.active(), anchor);
        assert_eq!(s.anchor, anchor);
        assert_eq!(s.head, head);
        assert_eq!(s.range(), CellRange::new(anchor, head));
        s.move_by(-1, 1, true, bounds);
        let moved = CellPos::new(head.row - 1, head.col + 1);
        assert_eq!(s.head, moved);
        assert_eq!(s.active(), anchor);
        let mut rows = s;
        rows.select_rows(bounds);
        assert_eq!(
            rows.range(),
            CellRange::new(CellPos::new(anchor.row.min(moved.row), 0), CellPos::new(anchor.row.max(moved.row), 7))
        );
        assert_eq!(rows.active(), anchor);
        s.select_cols(bounds);
        assert_eq!(
            s.range(),
            CellRange::new(CellPos::new(0, anchor.col.min(moved.col)), CellPos::new(9, anchor.col.max(moved.col)))
        );
        assert_eq!(s.active(), anchor);
    }
}

#[test]
fn all_cell_range_helpers_use_normalized_inclusive_coordinates() {
    let r = CellRange::new(CellPos::new(4, 5), CellPos::new(2, 1));
    assert_eq!(r.start, CellPos::new(2, 1));
    assert_eq!(r.end, CellPos::new(4, 5));
    assert_eq!(r.rows().collect::<Vec<_>>(), [2, 3, 4]);
    assert_eq!(r.cols().collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    assert_eq!((r.row_count(), r.col_count(), r.cell_count()), (3, 5, 15));
    for p in [r.start, r.end, CellPos::new(3, 2)] {
        assert!(r.contains(p));
    }
    for p in [CellPos::new(1, 2), CellPos::new(5, 2), CellPos::new(3, 0), CellPos::new(3, 6)] {
        assert!(!r.contains(p));
    }
    assert!(!r.is_single());
    let single = CellRange::new(r.start, r.start);
    assert!(single.is_single());
    assert_eq!((single.row_count(), single.col_count(), single.cell_count()), (1, 1, 1));
    let large = CellRange::new(CellPos::default(), CellPos::new(usize::MAX / 2, 2));
    assert_eq!(large.cell_count(), usize::MAX);
}

#[test]
fn tsv_empty_trailing_fields_quotes_ragged_and_mixed_terminators() {
    assert_eq!(parse_tsv(""), Vec::<Vec<String>>::new());
    for (input, expected) in [
        ("\t\t", vec![vec!["", "", ""]]),
        ("a\t\t\r\n", vec![vec!["a", "", ""]]),
        ("\"\"\t\"\"\"\"\t\"a\tline\nnext\"\r\n", vec![vec!["", "\"", "a\tline\nnext"]]),
        ("a\tb\nc\r\n\n\t\r\nx\ty\tz", vec![vec!["a", "b"], vec!["c"], vec![""], vec!["", ""], vec!["x", "y", "z"]]),
        ("\"a\r\nb\"\t\"c\"\"d\"\n", vec![vec!["a\r\nb", "c\"d"]]),
    ] {
        assert_eq!(parse_tsv(input), expected, "{input:?}");
    }
}

#[test]
fn tsv_export_reads_visible_moved_cells_and_quotes_tabs_and_newlines() {
    let mut doc = document("h1,h2\na,b\nc,d\n", true);
    doc.edit(CellPos::default(), |e| {
        e.set_cells([(CellPos::new(0, 0), "tab\tquote\"".into()), (CellPos::new(1, 1), "line\r\nnext".into())]);
        e.move_rows(1, 1, -1);
        e.move_cols(1, 1, -1);
    });
    let out = to_tsv(&doc, CellRange::new(CellPos::new(1, 1), CellPos::default()));
    let term = if cfg!(windows) { "\r\n" } else { "\n" };
    assert_eq!(out, format!("\"line\r\nnext\"\tc{term}b\t\"tab\tquote\"\"\"{term}"));
    assert_eq!(parse_tsv(&out), [["line\r\nnext", "c"], ["b", "tab\tquote\""]]);
}
