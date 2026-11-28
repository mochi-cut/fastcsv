//! Single-row CSV parsing. Lenient rules must match [`crate::index::Scanner`]:
//! - Quotes are special only at field start; mid-field quotes are literal.
//! - `""` inside quotes unescapes to `"`.
//! - Bytes after a closing quote up to the next delimiter are appended verbatim.
//! - Unterminated quotes run to end of row.

use std::borrow::Cow;

use crate::dialect::{Encoding, is_sjis_lead, is_sjis_trail};

/// Raw byte range of a field within a row, including quotes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldSpan {
    pub start: usize,
    pub end: usize,
}

impl FieldSpan {
    #[inline]
    pub fn slice<'a>(&self, row: &'a [u8]) -> &'a [u8] {
        &row[self.start..self.end]
    }
}

pub fn strip_terminator(row: &[u8]) -> (&[u8], &[u8]) {
    if let Some(body) = row.strip_suffix(b"\r\n") {
        (body, &row[body.len()..])
    } else if let Some(body) = row.strip_suffix(b"\n") {
        (body, &row[body.len()..])
    } else {
        (row, &[])
    }
}

/// Appends raw field spans to `out`; an empty row yields one empty field.
pub fn split_fields(row: &[u8], delim: u8, quote: u8, out: &mut impl Extend<FieldSpan>) {
    split_fields_with_encoding(row, delim, quote, Encoding::Utf8, out);
}

/// Like [`split_fields`], ignoring Shift_JIS trail bytes (e.g. `0x7C` in `ポ`) as delimiters.
pub fn split_fields_with_encoding(
    row: &[u8],
    delim: u8,
    quote: u8,
    encoding: Encoding,
    out: &mut impl Extend<FieldSpan>,
) {
    let len = row.len();
    let find_delim = |from: usize| {
        if delim != b'|' || encoding != Encoding::ShiftJis {
            return memchr::memchr(delim, &row[from..]).map_or(len, |k| from + k);
        }
        let mut i = from;
        while i < len {
            if is_sjis_lead(row[i]) && row.get(i + 1).is_some_and(|&next| is_sjis_trail(next)) {
                i += 2;
            } else if row[i] == delim {
                return i;
            } else {
                i += 1;
            }
        }
        len
    };
    let mut start = 0usize;
    loop {
        let end = if row.get(start) == Some(&quote) {
            let mut i = start + 1;
            let after_quote = loop {
                match memchr::memchr(quote, &row[i..]) {
                    None => break len,
                    Some(k) => {
                        let q = i + k;
                        if row.get(q + 1) == Some(&quote) {
                            i = q + 2;
                        } else {
                            break q + 1;
                        }
                    }
                }
            };
            find_delim(after_quote.min(len))
        } else {
            find_delim(start)
        };
        out.extend([FieldSpan { start, end }]);
        if end >= len {
            break;
        }
        start = end + 1;
    }
}

/// Strips surrounding quotes and unescapes `""`, borrowing when unquoted.
pub fn unescape(raw: &[u8], quote: u8) -> Cow<'_, [u8]> {
    if raw.first() != Some(&quote) {
        return Cow::Borrowed(raw);
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 1;
    while i < raw.len() {
        let b = raw[i];
        if b == quote {
            if raw.get(i + 1) == Some(&quote) {
                out.push(quote);
                i += 2;
                continue;
            }
            out.extend_from_slice(&raw[i + 1..]);
            return Cow::Owned(out);
        }
        out.push(b);
        i += 1;
    }
    Cow::Owned(out)
}

pub fn needs_quotes(value: &str, delim: u8, quote: u8) -> bool {
    value.bytes().any(|b| b == delim || b == quote || b == b'\n' || b == b'\r')
}

/// Appends `value` to `out`, quoting if needed (encoding is left to the caller).
pub fn quote_field(value: &str, delim: u8, quote: u8, out: &mut String) {
    if !needs_quotes(value, delim, quote) {
        out.push_str(value);
        return;
    }
    let q = quote as char;
    out.push(q);
    for ch in value.chars() {
        if ch == q {
            out.push(q);
        }
        out.push(ch);
    }
    out.push(q);
}

/// Appends a raw field (a span from [`split_fields_with_encoding`]) re-serialized for `delim`, keeping its
/// source-encoded bytes: the unescaped value, quoted where [`quote_field`] would quote it.
pub fn requote_field(raw: &[u8], delim: u8, quote: u8, encoding: Encoding, out: &mut Vec<u8>) {
    let value = unescape(raw, quote);
    if !needs_quotes_encoded(&value, delim, quote, encoding) {
        out.extend_from_slice(&value);
        return;
    }
    out.push(quote);
    for &b in value.iter() {
        if b == quote {
            out.push(quote);
        }
        out.push(b);
    }
    out.push(quote);
}

/// Byte-level [`needs_quotes`]. Quote, CR, LF, `,`, `;` and tab never occur as Shift_JIS trail bytes, but `|`
/// does, so a Shift_JIS pipe delimiter skips character pairs like the parser; a trailing unpaired lead
/// is quoted too, since the parser would pair it with the following `|`.
fn needs_quotes_encoded(value: &[u8], delim: u8, quote: u8, encoding: Encoding) -> bool {
    let special = |b: u8| b == delim || b == quote || b == b'\n' || b == b'\r';
    if delim != b'|' || encoding != Encoding::ShiftJis {
        return value.iter().any(|&b| special(b));
    }
    let mut i = 0;
    while i < value.len() {
        let b = value[i];
        if is_sjis_lead(b) {
            match value.get(i + 1) {
                Some(&next) if is_sjis_trail(next) => {
                    i += 2;
                    continue;
                }
                None => return true,
                Some(_) => {}
            }
        }
        if special(b) {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(row: &str) -> Vec<String> {
        let mut spans = Vec::new();
        split_fields(row.as_bytes(), b',', b'"', &mut spans);
        spans.iter().map(|s| String::from_utf8(unescape(s.slice(row.as_bytes()), b'"').into_owned()).unwrap()).collect()
    }

    #[test]
    fn plain() {
        assert_eq!(fields("a,b,c"), ["a", "b", "c"]);
        assert_eq!(fields(""), [""]);
        assert_eq!(fields("a,,"), ["a", "", ""]);
    }

    #[test]
    fn quoted() {
        assert_eq!(fields(r#""a,b","c""d",e"#), ["a,b", r#"c"d"#, "e"]);
        assert_eq!(fields("\"multi\nline\",x"), ["multi\nline", "x"]);
        assert_eq!(fields(r#""""#), [""]);
    }

    #[test]
    fn lenient() {
        assert_eq!(fields(r#"5" disk,x"#), [r#"5" disk"#, "x"]);
        assert_eq!(fields(r#""ab"cd,x"#), ["abcd", "x"]);
        assert_eq!(fields(r#""abc,x"#), ["abc,x"]);
    }

    #[test]
    fn orphaned_shift_jis_leads_before_newlines_and_quotes_keep_field_boundaries() {
        for row in [&b"\x81\n|next"[..], &b"\x81\"|next"[..], &b"\"\x81\n\"|next"[..], &b"\x81"[..]] {
            let mut spans = Vec::new();
            split_fields_with_encoding(row, b'|', b'"', Encoding::ShiftJis, &mut spans);
            if row == b"\x81" {
                assert_eq!(spans, [FieldSpan { start: 0, end: 1 }]);
            } else {
                let delimiter = row.iter().position(|&b| b == b'|').unwrap();
                assert_eq!(
                    spans,
                    [FieldSpan { start: 0, end: delimiter }, FieldSpan { start: delimiter + 1, end: row.len() }]
                );
                assert_eq!(spans[1].slice(row), b"next");
            }
        }
    }

    #[test]
    fn terminator() {
        assert_eq!(strip_terminator(b"a,b\r\n"), (&b"a,b"[..], &b"\r\n"[..]));
        assert_eq!(strip_terminator(b"a,b\n"), (&b"a,b"[..], &b"\n"[..]));
        assert_eq!(strip_terminator(b"a,b"), (&b"a,b"[..], &b""[..]));
    }

    #[test]
    fn quoting() {
        let mut s = String::new();
        quote_field(r#"a"b,c"#, b',', b'"', &mut s);
        assert_eq!(s, r#""a""b,c""#);
        s.clear();
        quote_field("plain", b',', b'"', &mut s);
        assert_eq!(s, "plain");
    }

    fn requoted(raw: &[u8], delim: u8, encoding: Encoding) -> Vec<u8> {
        let mut out = Vec::new();
        requote_field(raw, delim, b'"', encoding, &mut out);
        out
    }

    #[test]
    fn requoting_matches_quote_field_for_the_new_delimiter() {
        let cases: &[(&[u8], &[u8], &[u8])] = &[
            (br#""a,b""#, b"a,b", br#""a,b""#),
            (b"a\tb", b"\"a\tb\"", b"a\tb"),
            (br#""q""r""#, br#""q""r""#, br#""q""r""#),
            (br#"5" disk"#, br#""5"" disk""#, br#""5"" disk""#),
            (br#""ab"cd"#, b"abcd", b"abcd"),
            (b"\"x\ny\"", b"\"x\ny\"", b"\"x\ny\""),
            (b"a\rb", b"\"a\rb\"", b"\"a\rb\""),
            (br#""plain""#, b"plain", b"plain"),
            (br#""unterminated,x"#, b"unterminated,x", br#""unterminated,x""#),
            (b"", b"", b""),
            (br#""""#, b"", b""),
        ];
        for &(raw, tab, comma) in cases {
            assert_eq!(requoted(raw, b'\t', Encoding::Utf8), tab, "{:?}", String::from_utf8_lossy(raw));
            assert_eq!(requoted(raw, b',', Encoding::Utf8), comma, "{:?}", String::from_utf8_lossy(raw));
        }
    }

    #[test]
    fn requoting_for_a_shift_jis_pipe_ignores_trail_bytes_but_quotes_a_dangling_lead() {
        let po = Encoding::ShiftJis.encode("ポ").unwrap().into_owned();
        assert_eq!(po, [0x83, 0x7C]);
        assert_eq!(requoted(&po, b'|', Encoding::ShiftJis), po);
        assert_eq!(requoted(&po, b'|', Encoding::Utf8), [b'"', 0x83, 0x7C, b'"']);
        assert_eq!(requoted(b"a|b", b'|', Encoding::ShiftJis), b"\"a|b\"");
        assert_eq!(requoted(b"\x81\n", b'|', Encoding::ShiftJis), b"\"\x81\n\"");
        // `81 7C` would read as one character, swallowing the delimiter after the field.
        assert_eq!(requoted(b"a\x81", b'|', Encoding::ShiftJis), b"\"a\x81\"");
        assert_eq!(requoted(b"a\x81", b',', Encoding::ShiftJis), b"a\x81");
        for row in [&b"\"a\x81\"|next"[..], &b"\x83\x7C|next"[..]] {
            let mut spans = Vec::new();
            split_fields_with_encoding(row, b'|', b'"', Encoding::ShiftJis, &mut spans);
            assert_eq!(spans.len(), 2, "{row:?}");
            assert_eq!(spans[1].slice(row), b"next");
        }
    }
}
