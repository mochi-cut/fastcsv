#![allow(dead_code)]

use std::sync::Arc;

use fastcsv_core::{
    Dialect, Document, Indexer, Snapshot, Source,
    index::RowIndex,
    writer::{WriteStats, write_snapshot, write_snapshot_with_delimiter},
};

/// Capture values and dimensions independently of row/column IDs and overlays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub has_header: bool,
    pub headers: Option<Vec<String>>,
    pub rows: Vec<Vec<String>>,
    pub cols: usize,
}

pub fn state(snap: &Snapshot) -> State {
    State {
        has_header: snap.has_header(),
        headers: snap.header().map(|row| (0..snap.col_count()).map(|c| row.cell(c).into_owned()).collect()),
        rows: (0..snap.row_count())
            .map(|r| (0..snap.col_count()).map(|c| snap.cell(r, c).into_owned()).collect())
            .collect(),
        cols: snap.col_count(),
    }
}

pub fn document(text: &str, has_header: bool) -> Document {
    Document::from_bytes(
        text.as_bytes().to_vec(),
        Some(Dialect { has_header, line_ending: fastcsv_core::LineEnding::Lf, ..Default::default() }),
    )
}

pub fn write(snap: &Snapshot) -> (Vec<u8>, WriteStats) {
    let mut bytes = Vec::new();
    let stats = write_snapshot(snap, &mut bytes).unwrap();
    (bytes, stats)
}

pub fn index(bytes: &[u8], dialect: &Dialect, budget: usize) -> RowIndex {
    let source = Arc::new(Source::from_bytes(bytes.to_vec()));
    let mut indexer = Indexer::with_encoding(
        source,
        dialect.encoding.data_start(),
        dialect.delimiter,
        dialect.quote,
        dialect.encoding,
    );
    assert_eq!(indexer.total_len(), bytes.len() as u64);
    let mut index = RowIndex::new(bytes.len());
    loop {
        let chunk = indexer.next_chunk(budget);
        let done = chunk.done;
        index.append(chunk);
        if done {
            break;
        }
    }
    index
}

pub fn starts(index: &RowIndex) -> Vec<u64> {
    (0..index.len()).map(|r| index.row_range(r).start as u64).collect()
}

pub fn assert_stats(bytes: &[u8], stats: &WriteStats, dialect: &Dialect) {
    let reindexed = index(bytes, dialect, 3);
    assert_eq!(stats.row_starts, starts(&reindexed));
    assert_eq!(stats.max_fields, reindexed.max_fields());
}

/// Writes `snap` with `delimiter`, checking its stats and that it reads back under `delimiter` exactly as
/// the same-delimiter output reads back under the original dialect.
pub fn convert(snap: &Snapshot, delimiter: u8) -> Vec<u8> {
    let (written, _) = write(snap);
    let expected = state(&Document::from_bytes(written, Some(snap.dialect().clone())));
    let mut converted = Vec::new();
    let stats = write_snapshot_with_delimiter(snap, &mut converted, delimiter).unwrap();
    let dialect = Dialect { delimiter, ..snap.dialect().clone() };
    assert_stats(&converted, &stats, &dialect);
    let reloaded = Document::from_bytes(converted.clone(), Some(dialect));
    assert_eq!(state(&reloaded), expected, "converted to {:?}", delimiter as char);
    converted
}

pub fn assert_conversions(snap: &Snapshot) {
    for delimiter in *b",\t;|" {
        if delimiter != snap.dialect().delimiter {
            convert(snap, delimiter);
        }
    }
}
