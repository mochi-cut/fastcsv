mod common;

use fastcsv_core::{
    Dialect, Document, Encoding, Source,
    index::Scanner,
    parse::{self, FieldSpan},
};

#[test]
fn shift_jis_pipe_scanning_splitting_and_rewriting_keep_character_boundaries() {
    let text = "ポ|構|聴\r\n\"ポ|\"\"構\r\n聴\"|ポ|\r\n";
    let bytes = Encoding::ShiftJis.encode(text).unwrap().into_owned();
    let dialect = Dialect { delimiter: b'|', encoding: Encoding::ShiftJis, has_header: true, ..Default::default() };
    for budget in 1..=bytes.len() {
        let idx = common::index(&bytes, &dialect, budget);
        assert_eq!(idx.len(), 2);
        assert_eq!(idx.max_fields(), 3);
        let mut scanner = Scanner::with_encoding(0, b'|', b'"', Encoding::ShiftJis);
        let mut scanned = Vec::new();
        while scanner.pos() < bytes.len() {
            scanner.scan(&bytes, scanner.pos().saturating_add(budget).min(bytes.len()), |r, fields| {
                scanned.push((r, fields))
            });
        }
        assert_eq!(scanned, [(idx.row_range(0), 3), (idx.row_range(1), 3)]);
        for (r, expected) in [(0, vec!["ポ", "構", "聴"]), (1, vec!["ポ|\"構\r\n聴", "ポ", ""])] {
            let (body, _) = parse::strip_terminator(&bytes[idx.row_range(r)]);
            let mut spans = Vec::new();
            parse::split_fields_with_encoding(body, b'|', b'"', Encoding::ShiftJis, &mut spans);
            let values: Vec<_> = spans
                .iter()
                .map(|s| Encoding::ShiftJis.decode(&parse::unescape(s.slice(body), b'"')).into_owned())
                .collect();
            assert_eq!(values, expected);
        }
    }
    let mut doc = Document::from_bytes(bytes.clone(), Some(dialect));
    assert_eq!(common::write(&doc).0, bytes);
    doc.edit(fastcsv_core::CellPos::default(), |e| e.set_cells([(fastcsv_core::CellPos::new(0, 1), "ポ構聴".into())]));
    let (written, stats) = common::write(&doc);
    assert_eq!(Encoding::ShiftJis.decode(&written), "ポ|構|聴\r\n\"ポ|\"\"構\r\n聴\"|ポ構聴|\r\n");
    common::assert_stats(&written, &stats, doc.dialect());
    let reloaded = Document::from_bytes(written, Some(doc.dialect().clone()));
    assert_eq!(common::state(&reloaded), common::state(&doc));
}

#[test]
fn utf8_continuation_bytes_before_pipes_are_never_shift_jis_leads() {
    let text = "ポ|構|聴|🍣|é|あ\n";
    let dialect = Dialect { delimiter: b'|', encoding: Encoding::Utf8, has_header: false, ..Default::default() };
    for budget in 1..=7 {
        let idx = common::index(text.as_bytes(), &dialect, budget);
        assert_eq!(idx.max_fields(), 6);
        assert_eq!(idx.len(), 1);
    }
    let doc = Document::from_bytes(text.as_bytes().to_vec(), Some(dialect));
    assert_eq!(common::state(&doc).rows, [["ポ", "構", "聴", "🍣", "é", "あ"]]);
}

#[test]
fn scanner_lookahead_at_eof_still_finalizes_the_last_row() {
    for (bytes, encoding, value) in [
        (Encoding::ShiftJis.encode("ポ").unwrap().into_owned(), Encoding::ShiftJis, "ポ"),
        (b"\"a\"\"".to_vec(), Encoding::Utf8, "a\""), // lenient unterminated quoted field
    ] {
        let dialect = Dialect { delimiter: b'|', encoding, has_header: false, ..Default::default() };
        for budget in 1..=bytes.len() {
            let idx = common::index(&bytes, &dialect, budget);
            assert_eq!(idx.len(), 1);
            assert_eq!(idx.max_fields(), 1);
            assert_eq!(idx.row_range(0), 0..bytes.len());
        }
        let doc = Document::from_bytes(bytes, Some(dialect));
        assert_eq!(doc.cell(0, 0), value);
    }
}

#[test]
fn malformed_shift_jis_before_newline_keeps_two_indexed_and_parsed_rows() {
    let bytes = b"a|\x81\nb|c\n";
    let dialect = Dialect { delimiter: b'|', encoding: Encoding::ShiftJis, has_header: false, ..Default::default() };
    for budget in 1..=bytes.len() {
        let idx = common::index(bytes, &dialect, budget);
        assert_eq!(idx.len(), 2, "budget={budget}");
        assert_eq!(idx.max_fields(), 2);
        assert_eq!(common::starts(&idx), [0, 4]);
        for (r, expected) in [(0, vec![&b"a"[..], &b"\x81"[..]]), (1, vec![&b"b"[..], &b"c"[..]])] {
            let (body, _) = parse::strip_terminator(&bytes[idx.row_range(r)]);
            let mut spans = Vec::new();
            parse::split_fields_with_encoding(body, b'|', b'"', Encoding::ShiftJis, &mut spans);
            assert_eq!(spans.iter().map(|s| s.slice(body)).collect::<Vec<_>>(), expected);
        }
    }
    let doc = Document::from_bytes(bytes.to_vec(), Some(dialect));
    assert_eq!(common::state(&doc).rows, [["a", "�"], ["b", "c"]]);
    assert_eq!(common::write(&doc).0, bytes);
}

#[test]
fn field_spans_append_exact_offsets_and_lenient_unescaping_is_lossless() {
    let row = b"\"a\"\"b\"tail,,x\"y,\"unterminated,z";
    let mut spans = vec![FieldSpan { start: 0, end: 0 }];
    parse::split_fields(row, b',', b'"', &mut spans);
    assert_eq!(
        spans,
        [
            FieldSpan { start: 0, end: 0 },
            FieldSpan { start: 0, end: 10 },
            FieldSpan { start: 11, end: 11 },
            FieldSpan { start: 12, end: 15 },
            FieldSpan { start: 16, end: 31 },
        ]
    );
    let values: Vec<_> = spans[1..].iter().map(|s| parse::unescape(s.slice(row), b'"').into_owned()).collect();
    assert_eq!(values, [b"a\"btail".to_vec(), b"".to_vec(), b"x\"y".to_vec(), b"unterminated,z".to_vec()]);
    assert!(matches!(parse::unescape(b"plain", b'"'), std::borrow::Cow::Borrowed(_)));
    assert_eq!(parse::strip_terminator(b"a\r"), (&b"a\r"[..], &b""[..]));
    for (text, expected) in [
        (" spaced ", " spaced "),
        ("", ""),
        ("a\rb", "\"a\rb\""),
        ("a\nb", "\"a\nb\""),
        ("a|b", "\"a|b\""),
        ("a\"b", "\"a\"\"b\""),
    ] {
        let mut quoted = String::from("prefix:");
        parse::quote_field(text, b'|', b'"', &mut quoted);
        assert_eq!(quoted, format!("prefix:{expected}"));
        assert_eq!(parse::needs_quotes(text, b'|', b'"'), expected.starts_with('"'));
    }
}

#[test]
fn source_owned_empty_and_mapped_paths_read_exact_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.csv");
    for bytes in [&b""[..], &b"a,b\r\n\"x\ny\",z\n"[..]] {
        std::fs::write(&path, bytes).unwrap();
        for threshold in [0, bytes.len() as u64, u64::MAX] {
            let source = Source::open_with_threshold(&path, threshold).unwrap();
            assert_eq!(source.bytes(), bytes);
            assert_eq!(source.len(), bytes.len());
            assert_eq!(source.is_empty(), bytes.is_empty());
            assert_eq!(source.is_mapped(), !bytes.is_empty() && bytes.len() as u64 >= threshold);
        }
    }
    let missing = dir.path().join("missing.csv");
    let error = match Source::open(&missing) {
        Err(error) => error,
        Ok(_) => panic!("missing file unexpectedly opened"),
    };
    assert_eq!(error.to_string(), format!("failed to open {}", missing.display()));
    assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::NotFound);
}
