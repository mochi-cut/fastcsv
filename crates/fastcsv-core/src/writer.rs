//! Minimal-diff CSV writer: copies untouched rows and fields verbatim, rewriting only edited cells.
//! Writing with another delimiter re-quotes every field for it instead.

use std::io::Write;

use crate::{
    dialect::Encoding,
    document::{RowId, Snapshot},
    error::SaveError,
    parse,
};

pub struct WriteStats {
    /// Row offsets in the written output, reused on post-save reload.
    pub row_starts: Vec<u64>,
    pub max_fields: u32,
}

struct CountingWriter<'a, W: Write> {
    inner: &'a mut W,
    written: u64,
}

impl<W: Write> CountingWriter<'_, W> {
    fn put(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.written += bytes.len() as u64;
        self.inner.write_all(bytes)
    }
}

pub fn write_snapshot(snap: &Snapshot, w: &mut impl Write) -> Result<WriteStats, SaveError> {
    write_snapshot_with_delimiter(snap, w, snap.dialect().delimiter)
}

/// Like [`write_snapshot`], but separates fields with `delim`. When that differs from the source delimiter,
/// untouched fields are unescaped and re-quoted for it (keeping their source-encoded bytes), so the output
/// reads back with the same values under `delim`; row terminators, BOM and final-newline state are kept.
pub fn write_snapshot_with_delimiter(snap: &Snapshot, w: &mut impl Write, delim: u8) -> Result<WriteStats, SaveError> {
    let dialect = snap.dialect();
    let (source_delim, quote) = (dialect.delimiter, dialect.quote);
    let convert = delim != source_delim;
    let encoding = dialect.encoding;
    let line_ending = dialect.line_ending.as_bytes();

    let mut out = CountingWriter { inner: w, written: 0 };
    let data_start = encoding.data_start();
    out.put(&snap.source_bytes()[..data_start.min(snap.source_len())])?;

    let rows: Vec<RowId> = snap.header_id().into_iter().chain(snap.display_row_ids()).collect();
    let cols = snap.columns();
    let identity = snap.cols_are_identity();
    let mut stats = WriteStats { row_starts: Vec::with_capacity(rows.len()), max_fields: 0 };
    let mut field = String::new();
    let mut raw_field = Vec::new();
    let mut put_raw = |out: &mut CountingWriter<'_, _>, raw: &[u8]| {
        if !convert {
            return out.put(raw);
        }
        raw_field.clear();
        parse::requote_field(raw, delim, quote, encoding, &mut raw_field);
        out.put(&raw_field)
    };
    let mut spans = Vec::new();

    for (i, &id) in rows.iter().enumerate() {
        let is_last = i + 1 == rows.len();
        let row_start = out.written;
        stats.row_starts.push(out.written);
        let edits = snap.row_edits(id);

        let (body, terminator): (Option<&[u8]>, &[u8]) = match id {
            RowId::Orig(n) => {
                let (body, term) = parse::strip_terminator(snap.raw_row(n));
                (Some(body), term)
            }
            RowId::New(_) => (None, &[]),
        };
        spans.clear();
        if let Some(body) = body {
            parse::split_fields_with_encoding(body, source_delim, quote, encoding, &mut spans);
        }

        let fields = match (identity, body, edits) {
            (true, Some(body), None) if !convert => {
                out.put(body)?;
                spans.len()
            }
            (true, body, edits) => {
                let edits = edits.unwrap_or(&[]);
                let last_edited = edits.iter().filter_map(|(c, _)| c.field_index()).max().map_or(0, |i| i + 1);
                let n = if body.is_some() { spans.len().max(last_edited) } else { cols.len().max(last_edited) };
                for f in 0..n {
                    if f > 0 {
                        out.put(&[delim])?;
                    }
                    if let Some((_, value)) = edits.iter().find(|(c, _)| c.field_index() == Some(f)) {
                        put_value(&mut out, value, delim, quote, encoding, &mut field)?;
                    } else if let (Some(body), Some(span)) = (body, spans.get(f)) {
                        put_raw(&mut out, span.slice(body))?;
                    }
                }
                n
            }
            (false, body, edits) => {
                let edits = edits.unwrap_or(&[]);
                for (f, &col) in cols.iter().enumerate() {
                    if f > 0 {
                        out.put(&[delim])?;
                    }
                    if let Some((_, value)) = edits.iter().find(|(c, _)| *c == col) {
                        put_value(&mut out, value, delim, quote, encoding, &mut field)?;
                    } else if let (Some(body), Some(span)) = (body, col.field_index().and_then(|i| spans.get(i))) {
                        put_raw(&mut out, span.slice(body))?;
                    }
                }
                cols.len()
            }
        };
        // A bare empty final record with no terminator would disappear on reload.
        // Quote its empty value; even a zero-column view is one CSV empty field.
        if is_last && !snap.trailing_newline() && out.written == row_start {
            out.put(&[quote, quote])?;
        }
        stats.max_fields = stats.max_fields.max((fields as u32).max(1));

        // Keep each row's original terminator; omit the final one unless the source had it.
        let term = if terminator.is_empty() { line_ending } else { terminator };
        if !is_last || snap.trailing_newline() {
            out.put(term)?;
        }
    }
    out.inner.flush()?;
    Ok(stats)
}

fn put_value<W: Write>(
    out: &mut CountingWriter<'_, W>,
    value: &str,
    delim: u8,
    quote: u8,
    encoding: Encoding,
    buf: &mut String,
) -> Result<(), SaveError> {
    buf.clear();
    parse::quote_field(value, delim, quote, buf);
    let bytes = encoding.encode(buf).ok_or_else(|| SaveError::Unencodable { encoding, value: value.to_string() })?;
    out.put(&bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellPos, Document};

    fn roundtrip(doc: &Document) -> String {
        let mut buf = Vec::new();
        write_snapshot(doc, &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn untouched_is_byte_identical() {
        let text = "a,\"b\"\r\n\"x\ny\",2\r\n5\" disk,  spaced  \r\n";
        let doc = Document::from_bytes(text.as_bytes().to_vec(), None);
        assert_eq!(roundtrip(&doc), text);
        let no_trailing = "a,b\n1,2";
        assert_eq!(roundtrip(&Document::from_bytes(no_trailing.into(), None)), no_trailing);
    }

    #[test]
    fn edited_row_keeps_other_fields_raw() {
        let text = "name,note\n\"bob\",\"quoted\"\nalice,x\n";
        let mut doc = Document::from_bytes(text.as_bytes().to_vec(), None);
        let p = CellPos::new(1, 1);
        doc.edit(p, |e| e.set_cells([(p, "has,comma".into())]));
        assert_eq!(roundtrip(&doc), "name,note\n\"bob\",\"has,comma\"\nalice,x\n");
    }

    #[test]
    fn inserted_and_deleted_rows() {
        let text = "h1,h2\na,b\nc,d";
        let mut doc = Document::from_bytes(text.as_bytes().to_vec(), None);
        doc.edit(CellPos::default(), |e| {
            e.insert_rows(3, 1);
            e.set_cells([(CellPos::new(3, 0), "e".into())]);
            e.delete_rows(1, 1);
        });
        assert_eq!(roundtrip(&doc), "h1,h2\nc,d\ne,");
    }

    #[test]
    fn inserted_and_deleted_columns() {
        let text = "a,\"b\",c\n1,\"x,y\",3\n";
        let dialect = crate::Dialect { has_header: true, ..crate::Dialect::sniff(text.as_bytes(), None) };
        let mut doc = Document::from_bytes(text.as_bytes().to_vec(), Some(dialect));
        doc.edit(CellPos::default(), |e| {
            e.insert_cols(1, 1);
            e.set_header_cells([(1, "new".into())]);
            e.set_cells([(CellPos::new(0, 1), "v".into())]);
            e.delete_cols(3, 1);
        });
        assert_eq!(roundtrip(&doc), "a,new,\"b\"\n1,v,\"x,y\"\n");
    }

    #[test]
    fn moved_columns_keep_raw_fields() {
        let text = "a,\"b\",c\n1,\"x,y\",3\n";
        let mut doc = Document::from_bytes(text.as_bytes().to_vec(), None);
        doc.edit(CellPos::default(), |e| {
            e.move_cols(2, 1, -2);
        });
        assert_eq!(roundtrip(&doc), "c,a,\"b\"\n3,1,\"x,y\"\n");
    }

    #[test]
    fn shift_jis_roundtrip_and_unencodable() {
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("名前\r\n太郎\r\n");
        let mut doc = Document::from_bytes(bytes.to_vec(), None);
        assert_eq!(doc.dialect().encoding, crate::Encoding::ShiftJis);
        let p = CellPos::new(1, 0);
        doc.edit(p, |e| e.set_cells([(p, "花子".into())]));
        let mut buf = Vec::new();
        write_snapshot(&doc, &mut buf).unwrap();
        assert_eq!(encoding_rs::SHIFT_JIS.decode(&buf).0, "名前\r\n花子\r\n");

        doc.edit(p, |e| e.set_cells([(p, "🍣".into())]));
        assert!(write_snapshot(&doc, &mut Vec::new()).is_err());
    }

    fn save_keeps_undo(mmap_threshold: u64) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.csv");
        let original = "id,name\n1,bob\n2,alice\n";
        std::fs::write(&path, original).unwrap();
        let mut doc = Document::open_with_threshold(&path, mmap_threshold).unwrap();
        assert_eq!(doc.is_mapped(), mmap_threshold == 0);
        doc.index_all();

        let p = CellPos::new(2, 1);
        doc.edit(p, |e| e.set_cells([(p, "carol".into())]));
        doc.save(None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "id,name\n1,bob\n2,carol\n");
        assert!(!doc.is_dirty());
        assert_eq!(doc.cell(2, 1), "carol");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        assert_eq!(doc.undo(), Some(p));
        assert_eq!(doc.cell(2, 1), "alice");
        assert!(doc.is_dirty());
        doc.save(None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn save_keeps_undo_in_memory() {
        save_keeps_undo(u64::MAX);
    }

    #[test]
    fn save_keeps_undo_mapped() {
        save_keeps_undo(0);
    }

    #[test]
    fn other_apps_can_overwrite_small_files_while_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.csv");
        std::fs::write(&path, "a,b\n1,2\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        doc.index_all();
        // Truncating overwrite fails with error 1224 on Windows if the file is mapped.
        std::fs::write(&path, "x,y\n").unwrap();
        assert_eq!(doc.cell(1, 1), "2");
    }
}
