//! CSV dialect detection.

use std::{borrow::Cow, path::Path};

use crate::index::Scanner;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    ShiftJis,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::ShiftJis => "Shift_JIS",
        }
    }

    /// Byte offset past any leading BOM.
    pub fn data_start(self) -> usize {
        if self == Encoding::Utf8Bom { 3 } else { 0 }
    }

    pub fn decode(self, bytes: &[u8]) -> Cow<'_, str> {
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => String::from_utf8_lossy(bytes),
            Encoding::ShiftJis => encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes).0,
        }
    }

    /// Returns `None` if `text` contains unrepresentable characters.
    pub fn encode(self, text: &str) -> Option<Cow<'_, [u8]>> {
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => Some(Cow::Borrowed(text.as_bytes())),
            Encoding::ShiftJis => {
                let (bytes, _, had_errors) = encoding_rs::SHIFT_JIS.encode(text);
                (!had_errors).then_some(bytes)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_bytes(self) -> &'static [u8] {
        match self {
            LineEnding::Lf => b"\n",
            LineEnding::CrLf => b"\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialect {
    pub delimiter: u8,
    pub quote: u8,
    pub line_ending: LineEnding,
    pub encoding: Encoding,
    pub has_header: bool,
}

impl Default for Dialect {
    fn default() -> Self {
        Self {
            delimiter: b',',
            quote: b'"',
            line_ending: if cfg!(windows) { LineEnding::CrLf } else { LineEnding::Lf },
            encoding: Encoding::Utf8,
            has_header: false,
        }
    }
}

const DELIMITER_CANDIDATES: [u8; 4] = *b",\t;|";
const SAMPLE_ROWS: usize = 50;

impl Dialect {
    /// Infers a dialect from a leading byte sample and optional file extension hint (e.g. `"tsv"`).
    ///
    /// Leaves `has_header` as `false` so files open in spreadsheet (A, B, C / 1, 2, 3) mode by default.
    pub fn sniff(sample: &[u8], extension: Option<&str>) -> Dialect {
        let encoding = sniff_encoding(sample);
        let data = &sample[encoding.data_start()..];
        let quote = b'"';

        let ext = extension.map(|e| e.to_ascii_lowercase());
        let delimiter = match ext.as_deref() {
            Some("tsv" | "tab") => b'\t',
            _ => sniff_delimiter(data, quote, encoding),
        };

        let line_ending = match memchr::memchr(b'\n', data) {
            Some(i) if i > 0 && data[i - 1] == b'\r' => LineEnding::CrLf,
            Some(_) => LineEnding::Lf,
            None => Dialect::default().line_ending,
        };

        Dialect { delimiter, quote, line_ending, encoding, has_header: false }
    }

    /// The delimiter a file saved to `path` is written with, so it reopens the way it was saved: `.tsv` and
    /// `.tab` are always tab-separated (as [`Dialect::sniff`] reads them), a tab-separated file saved as
    /// `.csv` becomes comma-separated, and anything else keeps the current delimiter (a semicolon CSV saved
    /// as `.csv`, or any file saved as `.txt`).
    pub fn delimiter_for_path(&self, path: &Path) -> u8 {
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("tsv" | "tab") => b'\t',
            Some("csv") if self.delimiter == b'\t' => b',',
            _ => self.delimiter,
        }
    }
}

pub(crate) fn sniff_encoding(sample: &[u8]) -> Encoding {
    if sample.starts_with(b"\xEF\xBB\xBF") {
        return Encoding::Utf8Bom;
    }
    match std::str::from_utf8(sample) {
        Ok(_) => Encoding::Utf8,
        // Treat a sequence truncated at the sample boundary as valid UTF-8.
        Err(e) if e.error_len().is_none() => Encoding::Utf8,
        Err(_) => {
            let (_, malformed) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(trim_partial_sjis(sample));
            if malformed { Encoding::Utf8 } else { Encoding::ShiftJis }
        }
    }
}

/// Drops a trailing unpaired Shift_JIS lead byte when the sample cuts a 2-byte character in half.
fn trim_partial_sjis(sample: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < sample.len() {
        let b = sample[i];
        let lead = is_sjis_lead(b);
        if lead && i + 1 >= sample.len() {
            return &sample[..i];
        }
        i += if lead { 2 } else { 1 };
    }
    sample
}

pub(crate) fn is_sjis_lead(b: u8) -> bool {
    (0x81..=0x9F).contains(&b) || (0xE0..=0xFC).contains(&b)
}

pub(crate) fn is_sjis_trail(b: u8) -> bool {
    matches!(b, 0x40..=0x7E | 0x80..=0xFC)
}

fn field_counts(data: &[u8], delim: u8, quote: u8, encoding: Encoding) -> Vec<u32> {
    let mut counts = Vec::new();
    let mut scanner = Scanner::with_encoding(0, delim, quote, encoding);
    scanner.scan(data, data.len(), |range, fields| {
        // Skip trailing unterminated line; it may be cut off at the sample boundary.
        if counts.len() < SAMPLE_ROWS && data[range.end - 1] == b'\n' {
            counts.push(fields);
        }
    });
    if counts.is_empty() {
        let mut s = Scanner::with_encoding(0, delim, quote, encoding);
        s.scan(data, data.len(), |_, fields| counts.push(fields));
    }
    counts
}

fn sniff_delimiter(data: &[u8], quote: u8, encoding: Encoding) -> u8 {
    let mut best = (b',', 0.0f64);
    for &delim in &DELIMITER_CANDIDATES {
        let counts = field_counts(data, delim, quote, encoding);
        if counts.is_empty() {
            continue;
        }
        let mut freq = std::collections::HashMap::<u32, usize>::new();
        for &c in &counts {
            *freq.entry(c).or_default() += 1;
        }
        let (&mode, &hits) = freq.iter().max_by_key(|&(c, n)| (*n, *c)).unwrap();
        if mode < 2 {
            continue;
        }
        let consistency = hits as f64 / counts.len() as f64;
        // Prefer modal field-count consistency, breaking ties toward more columns.
        let score = consistency * 100.0 + (mode as f64).min(50.0) * 0.1;
        if score > best.1 {
            best = (delim, score);
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiter() {
        assert_eq!(Dialect::sniff(b"a,b,c\n1,2,3\n", None).delimiter, b',');
        assert_eq!(Dialect::sniff(b"a\tb\tc\n1\t2\t3\n", None).delimiter, b'\t');
        assert_eq!(Dialect::sniff(b"a;b;c\n1,5;2;3\n", None).delimiter, b';');
        assert_eq!(Dialect::sniff(b"a,b\n", Some("tsv")).delimiter, b'\t');
    }

    #[test]
    fn delimiter_for_path_follows_the_extension() {
        let with = |delimiter| Dialect { delimiter, ..Dialect::default() };
        assert_eq!(with(b',').delimiter_for_path(Path::new("a.tsv")), b'\t');
        assert_eq!(with(b';').delimiter_for_path(Path::new("dir/a.TAB")), b'\t');
        assert_eq!(with(b'\t').delimiter_for_path(Path::new("a.csv")), b',');
        assert_eq!(with(b';').delimiter_for_path(Path::new("a.Csv")), b';');
        assert_eq!(with(b'\t').delimiter_for_path(Path::new("a.txt")), b'\t');
        assert_eq!(with(b'|').delimiter_for_path(Path::new("noext")), b'|');
    }

    #[test]
    fn line_ending() {
        assert_eq!(Dialect::sniff(b"a,b\r\n1,2\r\n", None).line_ending, LineEnding::CrLf);
        assert_eq!(Dialect::sniff(b"a,b\n1,2\n", None).line_ending, LineEnding::Lf);
    }

    #[test]
    fn encoding() {
        assert_eq!(Dialect::sniff(b"\xEF\xBB\xBFa,b\n", None).encoding, Encoding::Utf8Bom);
        assert_eq!(Dialect::sniff("名前,年齢\n".as_bytes(), None).encoding, Encoding::Utf8);
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("名前,年齢\n太郎,20\n");
        let d = Dialect::sniff(&sjis, None);
        assert_eq!(d.encoding, Encoding::ShiftJis);
        assert_eq!(d.delimiter, b',');
        assert!(!d.has_header);
    }

    #[test]
    fn header_defaults_to_false() {
        assert!(!Dialect::default().has_header);
        assert!(!Dialect::sniff(b"name,age\nbob,20\nalice,30\n", None).has_header);
        assert!(!Dialect::sniff(b"1,2\n3,4\n", None).has_header);
        assert!(!Dialect::sniff(b"bob,x\nbob,y\n", None).has_header);
    }

    #[test]
    fn utf8_sample_boundary_keeps_partial_two_three_and_four_byte_sequences() {
        const LIMIT: usize = 64 * 1024;
        for ch in ["é", "日", "🍣"] {
            for prefix in 1..ch.len() {
                let mut bytes = vec![b'a'; LIMIT - prefix];
                bytes.extend_from_slice(ch.as_bytes());
                bytes.extend_from_slice(b",tail\n");
                let sample = &bytes[..LIMIT];
                let error = std::str::from_utf8(sample).unwrap_err();
                assert_eq!(error.valid_up_to(), LIMIT - prefix);
                assert_eq!(error.error_len(), None);
                assert_eq!(sniff_encoding(sample), Encoding::Utf8);
                let doc = crate::Document::from_bytes(bytes, None);
                assert_eq!(doc.dialect().encoding, Encoding::Utf8);
                assert_eq!(doc.row(0).cell(0), format!("{}{ch}", "a".repeat(LIMIT - prefix)));
                assert_eq!(doc.cell(0, 1), "tail");
            }
        }
    }

    #[test]
    fn shift_jis_sample_boundary_trims_only_an_unpaired_lead() {
        const LIMIT: usize = 64 * 1024;
        for run in 1..=7 {
            // 0x81 is both a lead and a valid trail; parity must be counted
            // from the start, rather than dropping every trailing lead byte.
            let mut bytes = vec![b'a'; LIMIT - run];
            bytes.extend(std::iter::repeat_n(0x81, run));
            let expected = LIMIT - run % 2;
            assert_eq!(trim_partial_sjis(&bytes), &bytes[..expected]);
            assert_eq!(sniff_encoding(&bytes), Encoding::ShiftJis);
        }
        assert_eq!(trim_partial_sjis(&[]), b"");
        assert_eq!(trim_partial_sjis(&[0x82]), b"");
        assert_eq!(trim_partial_sjis(&[0x82, 0xA0]), [0x82, 0xA0]);
        let mut bytes = vec![b'a'; LIMIT - 3];
        bytes.extend_from_slice(&[0x82, 0xA0, 0x82, 0xA2, b'\n']);
        let doc = crate::Document::from_bytes(bytes, None);
        assert_eq!(doc.dialect().encoding, Encoding::ShiftJis);
        assert_eq!(doc.cell(0, 0), format!("{}あい", "a".repeat(LIMIT - 3)));
    }

    #[test]
    fn invalid_utf8_falls_back_only_to_valid_shift_jis() {
        let invalid_utf8 = vec![0x82, 0xA0];
        assert_eq!(std::str::from_utf8(&invalid_utf8).unwrap_err().error_len(), Some(1));
        assert_eq!(sniff_encoding(&[0x82, 0xA0]), Encoding::ShiftJis);
        assert_eq!(sniff_encoding(&[0xFF, 0xFF]), Encoding::Utf8);
        assert_eq!(Encoding::ShiftJis.decode(&[0x82, 0xA0]), "あ");
        assert_eq!(Encoding::ShiftJis.encode("あ").unwrap().as_ref(), [0x82, 0xA0]);
        assert!(Encoding::ShiftJis.encode("🍣").is_none());
    }

    #[test]
    fn empty_single_row_bom_only_and_blank_lines() {
        for (bytes, count) in [
            (&b""[..], 0),
            (&b"one,two"[..], 1),
            (&b"\xEF\xBB\xBF"[..], 0),
            (&b"\n\n\n"[..], 3),
            (&b"\nname,age\nbob,20\n"[..], 3),
            (&b"name,age\n\nbob,20\n"[..], 3),
            (&b"name,age\nbob,20\n\n"[..], 3),
        ] {
            let dialect = Dialect::sniff(bytes, None);
            assert!(!dialect.has_header, "{bytes:?}");
            let doc = crate::Document::from_bytes(bytes.to_vec(), Some(dialect));
            assert_eq!(doc.row_count(), count, "{bytes:?}");
            let mut out = Vec::new();
            crate::writer::write_snapshot(&doc, &mut out).unwrap();
            assert_eq!(out, bytes);
        }
        assert_eq!(Dialect::sniff(b"\xEF\xBB\xBF", None).encoding, Encoding::Utf8Bom);
    }

    #[test]
    fn shift_jis_pipe_trails_are_not_delimiters() {
        // Without Shift_JIS-aware scanning, '|' in ポ would win over ','.
        for text in ["ポ\nポ\n", "ポポ,a\nポポ,b\n"] {
            let bytes = Encoding::ShiftJis.encode(text).unwrap();
            let dialect = Dialect::sniff(&bytes, None);
            assert_eq!(dialect.encoding, Encoding::ShiftJis);
            assert_eq!(dialect.delimiter, b',', "{text:?}");
        }
        for delim in [',', '\t', ';', '|'] {
            let text = format!("ポ構聴{delim}label\n構聴ポ{delim}value\n");
            let bytes = Encoding::ShiftJis.encode(&text).unwrap();
            assert_eq!(Encoding::ShiftJis.encode("ポ").unwrap().as_ref(), [0x83, 0x7C]);
            assert_eq!(Encoding::ShiftJis.encode("構").unwrap().len(), 2);
            assert_eq!(Encoding::ShiftJis.encode("聴").unwrap().len(), 2);
            let dialect = Dialect::sniff(&bytes, None);
            assert_eq!(dialect.encoding, Encoding::ShiftJis);
            assert_eq!(dialect.delimiter, delim as u8, "{text:?}");
            let doc = crate::Document::from_bytes(bytes.into_owned(), Some(Dialect { has_header: true, ..dialect }));
            assert_eq!(doc.col_count(), 2);
            assert_eq!(doc.header_name(0), "ポ構聴");
            assert_eq!(doc.cell(0, 0), "構聴ポ");
            assert_eq!(doc.cell(0, 1), "value");
        }
    }
}
