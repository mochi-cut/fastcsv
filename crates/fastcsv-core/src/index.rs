//! Incremental, quote-aware row-offset indexing.

use std::{ops::Range, sync::Arc};

use crate::{
    dialect::{Encoding, is_sjis_lead, is_sjis_trail},
    source::Source,
};

/// Quote-aware incremental row scanner; rules must match [`crate::parse`].
#[derive(Clone, Debug)]
pub struct Scanner {
    delim: u8,
    quote: u8,
    pos: usize,
    row_start: usize,
    field_start: usize,
    in_quotes: bool,
    fields: u32,
    sjis_pipe: bool,
}

impl Scanner {
    pub fn new(start: usize, delim: u8, quote: u8) -> Self {
        Self::with_encoding(start, delim, quote, Encoding::Utf8)
    }

    /// Encoding-aware scanning avoids matching Shift_JIS trail bytes as `|`.
    pub fn with_encoding(start: usize, delim: u8, quote: u8, encoding: Encoding) -> Self {
        Self {
            delim,
            quote,
            pos: start,
            row_start: start,
            field_start: start,
            in_quotes: false,
            fields: 1,
            sjis_pipe: delim == b'|' && encoding == Encoding::ShiftJis,
        }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Scans `bytes[pos..end]`, calling `on_row(range_with_terminator, field_count)` per row.
    /// Emits a trailing unterminated row whenever lookahead reaches EOF, even if `end < bytes.len()`.
    pub fn scan(&mut self, bytes: &[u8], end: usize, mut on_row: impl FnMut(Range<usize>, u32)) {
        let (delim, quote) = (self.delim, self.quote);
        while self.pos < end {
            if self.in_quotes {
                match memchr::memchr(quote, &bytes[self.pos..end]) {
                    None => self.pos = end,
                    Some(k) => {
                        let q = self.pos + k;
                        if bytes.get(q + 1) == Some(&quote) {
                            self.pos = q + 2;
                        } else {
                            self.in_quotes = false;
                            self.pos = q + 1;
                        }
                    }
                }
                continue;
            }
            let next = if self.sjis_pipe {
                // Consume a full 2-byte character across chunk boundaries, matching escaped quotes.
                let b = bytes[self.pos];
                if is_sjis_lead(b) && bytes.get(self.pos + 1).is_some_and(|&next| is_sjis_trail(next)) {
                    self.pos += 2;
                    continue;
                }
                if b != delim && b != quote && b != b'\n' {
                    self.pos += 1;
                    continue;
                }
                Some(0)
            } else {
                memchr::memchr3(delim, quote, b'\n', &bytes[self.pos..end])
            };
            match next {
                None => self.pos = end,
                Some(k) => {
                    let p = self.pos + k;
                    let b = bytes[p];
                    self.pos = p + 1;
                    if b == b'\n' {
                        on_row(self.row_start..p + 1, self.fields);
                        self.row_start = p + 1;
                        self.field_start = p + 1;
                        self.fields = 1;
                    } else if b == delim {
                        self.fields += 1;
                        self.field_start = p + 1;
                    } else if p == self.field_start {
                        self.in_quotes = true;
                    }
                }
            }
        }
        // Finalize the last row if lookahead crossed `end` to EOF; otherwise `Indexer` reports done without it.
        if self.pos >= bytes.len() && self.row_start < bytes.len() {
            on_row(self.row_start..bytes.len(), self.fields);
            self.row_start = bytes.len();
        }
    }
}

pub struct Indexer {
    source: Arc<Source>,
    scanner: Scanner,
    started: bool,
}

#[derive(Debug, Default)]
pub struct IndexChunk {
    pub row_starts: Vec<u64>,
    pub max_fields: u32,
    pub scanned: u64,
    pub done: bool,
}

impl Indexer {
    pub fn new(source: Arc<Source>, data_start: usize, delim: u8, quote: u8) -> Self {
        let encoding = if delim == b'|' {
            crate::dialect::sniff_encoding(&source.bytes()[..source.len().min(64 * 1024)])
        } else {
            Encoding::Utf8
        };
        Self::with_encoding(source, data_start, delim, quote, encoding)
    }

    pub fn with_encoding(source: Arc<Source>, data_start: usize, delim: u8, quote: u8, encoding: Encoding) -> Self {
        Self { source, scanner: Scanner::with_encoding(data_start, delim, quote, encoding), started: false }
    }

    pub fn next_chunk(&mut self, budget: usize) -> IndexChunk {
        let bytes = self.source.bytes();
        let len = bytes.len();
        let mut chunk = IndexChunk::default();
        if !self.started {
            self.started = true;
            if self.scanner.pos < len {
                chunk.row_starts.push(self.scanner.pos as u64);
            }
        }
        let end = self.scanner.pos.saturating_add(budget).min(len);
        let mut max_fields = 0;
        self.scanner.scan(bytes, end, |range, fields| {
            max_fields = max_fields.max(fields);
            if range.end < len {
                chunk.row_starts.push(range.end as u64);
            }
        });
        chunk.max_fields = max_fields;
        chunk.scanned = self.scanner.pos as u64;
        chunk.done = self.scanner.pos >= len;
        chunk
    }

    pub fn total_len(&self) -> u64 {
        self.source.len() as u64
    }
}

#[derive(Clone, Debug, Default)]
pub struct RowIndex {
    starts: Vec<u64>,
    len: u64,
    scanned: u64,
    max_fields: u32,
    complete: bool,
}

impl RowIndex {
    pub fn new(source_len: usize) -> Self {
        Self { len: source_len as u64, ..Default::default() }
    }

    pub fn from_complete(starts: Vec<u64>, source_len: usize, max_fields: u32) -> Self {
        Self { starts, len: source_len as u64, scanned: source_len as u64, max_fields, complete: true }
    }

    pub fn append(&mut self, chunk: IndexChunk) {
        self.starts.extend_from_slice(&chunk.row_starts);
        self.max_fields = self.max_fields.max(chunk.max_fields);
        self.scanned = chunk.scanned;
        self.complete = chunk.done;
    }

    /// Finalized row count (excludes the trailing in-progress row while scanning).
    pub fn len(&self) -> usize {
        if self.complete { self.starts.len() } else { self.starts.len().saturating_sub(1) }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }

    pub fn max_fields(&self) -> u32 {
        self.max_fields
    }

    pub fn progress(&self) -> f32 {
        if self.complete || self.len == 0 { 1.0 } else { self.scanned as f32 / self.len as f32 }
    }

    /// Byte range of row `i`, including its line terminator.
    pub fn row_range(&self, i: usize) -> Range<usize> {
        let start = self.starts[i] as usize;
        let end = self.starts.get(i + 1).map_or(self.len as usize, |&e| e as usize);
        start..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(text: &str, budget: usize) -> (Vec<String>, u32) {
        let source = Arc::new(Source::from_bytes(text.as_bytes().to_vec()));
        let mut indexer = Indexer::new(source.clone(), 0, b',', b'"');
        let mut idx = RowIndex::new(source.len());
        loop {
            let chunk = indexer.next_chunk(budget);
            let done = chunk.done;
            idx.append(chunk);
            if done {
                break;
            }
        }
        let rows =
            (0..idx.len()).map(|i| String::from_utf8(source.bytes()[idx.row_range(i)].to_vec()).unwrap()).collect();
        (rows, idx.max_fields())
    }

    #[test]
    fn basic_rows() {
        let (rows, max) = index("a,b\nc,d,e\n", 1024);
        assert_eq!(rows, ["a,b\n", "c,d,e\n"]);
        assert_eq!(max, 3);
    }

    #[test]
    fn no_trailing_newline() {
        let (rows, _) = index("a\nb", 1024);
        assert_eq!(rows, ["a\n", "b"]);
    }

    #[test]
    fn quoted_newlines_and_tiny_chunks() {
        let text = "h1,h2\n\"x\ny\",\"q\"\"\n\"\r\n5\" disk,z\n";
        for budget in [1, 2, 3, 7, 1024] {
            let (rows, max) = index(text, budget);
            assert_eq!(rows, ["h1,h2\n", "\"x\ny\",\"q\"\"\n\"\r\n", "5\" disk,z\n"], "budget={budget}");
            assert_eq!(max, 2);
        }
    }

    #[test]
    fn empty() {
        let (rows, _) = index("", 1024);
        assert!(rows.is_empty());
    }

    #[test]
    fn orphaned_shift_jis_lead_before_newline_does_not_merge_rows() {
        let bytes = b"a|\x81\nb|c\n";
        for budget in 1..=bytes.len() {
            let mut scanner = Scanner::with_encoding(0, b'|', b'"', Encoding::ShiftJis);
            let mut rows = Vec::new();
            while scanner.pos() < bytes.len() {
                scanner.scan(bytes, (scanner.pos() + budget).min(bytes.len()), |range, fields| {
                    rows.push((range, fields));
                });
            }
            assert_eq!(rows, [(0..4, 2), (4..8, 2)], "budget={budget}");
        }
    }
}
