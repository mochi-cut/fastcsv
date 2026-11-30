//! Clipboard TSV serialization and parsing.

use crate::{
    document::Snapshot,
    index::Scanner,
    parse::{self, FieldSpan},
    selection::{CellPos, CellRange},
};

const LINE_ENDING: &str = if cfg!(windows) { "\r\n" } else { "\n" };

pub fn to_tsv(doc: &Snapshot, range: CellRange) -> String {
    to_tsv_with_selection(doc, range, |_| true)
}

/// Serializes a rectangular selection, leaving unselected cells in it blank.
pub fn to_tsv_with_selection(doc: &Snapshot, range: CellRange, selected: impl Fn(CellPos) -> bool) -> String {
    let mut out = String::new();
    for r in range.rows() {
        let row = doc.row(r);
        for (i, c) in range.cols().enumerate() {
            if i > 0 {
                out.push('\t');
            }
            if selected(CellPos::new(r, c)) {
                parse::quote_field(&row.cell(c), b'\t', b'"', &mut out);
            }
        }
        out.push_str(LINE_ENDING);
    }
    out
}

/// Parses a TSV string into rows; a trailing newline does not add an extra row.
pub fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    let bytes = text.as_bytes();
    let mut rows = Vec::new();
    let mut spans: Vec<FieldSpan> = Vec::new();
    let mut scanner = Scanner::new(0, b'\t', b'"');
    scanner.scan(bytes, bytes.len(), |range, _| {
        let (body, _) = parse::strip_terminator(&bytes[range]);
        spans.clear();
        parse::split_fields(body, b'\t', b'"', &mut spans);
        rows.push(
            spans.iter().map(|s| String::from_utf8_lossy(&parse::unescape(s.slice(body), b'"')).into_owned()).collect(),
        );
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellPos, Document};

    #[test]
    fn roundtrip() {
        let doc = Document::from_bytes(b"a,b\n\"x\ty\",\"line\nbreak\"\n1,2\n".to_vec(), None);
        let tsv = to_tsv(&doc, CellRange::new(CellPos::new(1, 0), CellPos::new(2, 1)));
        assert_eq!(parse_tsv(&tsv), [["x\ty", "line\nbreak"], ["1", "2"]]);
    }

    #[test]
    fn excel_clipboard() {
        assert_eq!(parse_tsv("a\tb\r\nc\td\r\n"), [["a", "b"], ["c", "d"]]);
        assert_eq!(parse_tsv("single"), [["single"]]);
    }
}
