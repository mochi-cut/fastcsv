//! Regex-backed search and replace over [`Snapshot`].

use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, Ordering},
};

use regex::{NoExpand, Regex, RegexBuilder};

use crate::{document::Snapshot, selection::CellPos};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub case_sensitive: bool,
    pub whole_cell: bool,
    pub regex: bool,
}

#[derive(Clone, Debug)]
pub struct Matcher {
    re: Regex,
    /// Expand `$1` captures on replace (regex mode only).
    expand: bool,
}

impl Matcher {
    /// Returns `Ok(None)` for an empty query, or the regex syntax error.
    pub fn new(query: &SearchQuery) -> Result<Option<Self>, String> {
        if query.text.is_empty() {
            return Ok(None);
        }
        let pattern = if query.regex { query.text.clone() } else { regex::escape(&query.text) };
        let pattern = if query.whole_cell { format!("^(?:{pattern})$") } else { pattern };
        let re =
            RegexBuilder::new(&pattern).case_insensitive(!query.case_sensitive).size_limit(1 << 22).build().map_err(
                |e| match e {
                    regex::Error::Syntax(msg) => msg.lines().last().unwrap_or("invalid regex").to_string(),
                    other => other.to_string(),
                },
            )?;
        Ok(Some(Self { re, expand: query.regex }))
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.re.is_match(text)
    }

    pub fn replace<'a>(&self, text: &'a str, with: &str) -> Cow<'a, str> {
        if self.expand { self.re.replace_all(text, with) } else { self.re.replace_all(text, NoExpand(with)) }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FindResult {
    pub cells: Vec<CellPos>,
    pub truncated: bool,
    pub cancelled: bool,
}

impl Snapshot {
    /// Collects matching data cells in row-major order, stopping at `limit` or `cancel`.
    pub fn find_all(&self, matcher: &Matcher, limit: usize, cancel: &AtomicBool) -> FindResult {
        let mut result = FindResult::default();
        let cols = self.col_count();
        for r in 0..self.row_count() {
            if r % 1024 == 0 && cancel.load(Ordering::Relaxed) {
                result.cancelled = true;
                break;
            }
            let row = self.row(r);
            for c in 0..cols {
                if matcher.is_match(&row.cell(c)) {
                    if result.cells.len() >= limit {
                        result.truncated = true;
                        return result;
                    }
                    result.cells.push(CellPos::new(r, c));
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

    fn q(text: &str) -> SearchQuery {
        SearchQuery { text: text.into(), ..Default::default() }
    }

    #[test]
    fn plain_is_case_insensitive_and_literal() {
        let m = Matcher::new(&q("a.b")).unwrap().unwrap();
        assert!(m.is_match("xA.Bx"));
        assert!(!m.is_match("axb"));
        assert_eq!(m.replace("a.b a.b", "$1"), "$1 $1");
    }

    #[test]
    fn options() {
        let m = Matcher::new(&SearchQuery { case_sensitive: true, ..q("Ab") }).unwrap().unwrap();
        assert!(!m.is_match("ab"));
        let m = Matcher::new(&SearchQuery { whole_cell: true, ..q("ab") }).unwrap().unwrap();
        assert!(m.is_match("AB"));
        assert!(!m.is_match("abc"));
        let m = Matcher::new(&SearchQuery { regex: true, ..q(r"(\d+)円") }).unwrap().unwrap();
        assert_eq!(m.replace("100円と20円", "$1 yen"), "100 yenと20 yen");
        assert!(Matcher::new(&SearchQuery { regex: true, ..q("(") }).is_err());
        assert!(Matcher::new(&q("")).unwrap().is_none());
    }

    #[test]
    fn find_all_sees_edits_and_respects_limit() {
        let mut doc = Document::from_bytes(b"h1,h2\napple,pie\nbanana,apple\n".to_vec(), None);
        let p = CellPos::new(1, 1);
        doc.edit(p, |e| e.set_cells([(p, "apple pie".into())]));
        let m = Matcher::new(&q("apple")).unwrap().unwrap();
        let cancel = AtomicBool::new(false);
        let found = doc.find_all(&m, 100, &cancel);
        assert_eq!(found.cells, [CellPos::new(1, 0), CellPos::new(1, 1), CellPos::new(2, 1)]);
        let found = doc.find_all(&m, 2, &cancel);
        assert_eq!(found.cells.len(), 2);
        assert!(found.truncated);
    }
}
