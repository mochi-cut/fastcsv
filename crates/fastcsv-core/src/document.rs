//! CSV document model: immutable [`Source`], incremental row index, edit overlay, and undo history.

use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Deref,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use smallvec::SmallVec;

use crate::{
    dialect::Dialect,
    edit::{CellChange, Op, Transaction, UndoStack},
    error::SaveError,
    index::{IndexChunk, Indexer, RowIndex},
    parse::{self, FieldSpan},
    selection::{Bounds, CellPos},
    source::{MMAP_THRESHOLD, Source},
    writer::{self, WriteStats},
};

/// Stable row identity across moves/inserts. `Orig` is the 0-based physical index (including header).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowId {
    Orig(u32),
    New(u32),
}

/// Stable column identity across moves/inserts. `Orig` is the 0-based physical field index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ColId {
    Orig(u32),
    New(u32),
}

impl ColId {
    pub(crate) fn field_index(self) -> Option<usize> {
        match self {
            ColId::Orig(i) => Some(i as usize),
            ColId::New(_) => None,
        }
    }
}

/// Stays `Identity` (zero allocation) until a structural row edit occurs.
/// `Identity { skip }` maps display row `r` to physical `r + skip` (`skip = has_header as usize`).
#[derive(Clone, Debug)]
enum RowOrder {
    Identity { skip: usize },
    Explicit(Vec<RowId>),
}

type RowEdits = SmallVec<[(ColId, Box<str>); 4]>;

fn apply_cell_change(edits: &mut HashMap<RowId, RowEdits>, row: RowId, col: ColId, new: Option<Box<str>>) {
    let values = edits.entry(row).or_default();
    match (values.iter().position(|(c, _)| *c == col), new) {
        (Some(i), Some(v)) => values[i].1 = v,
        (Some(i), None) => {
            values.remove(i);
        }
        (None, Some(v)) => values.push((col, v)),
        (None, None) => {}
    }
    if values.is_empty() {
        edits.remove(&row);
    }
}

/// Immutable, `Send` view of a document (cheap `Arc` clone for background tasks).
#[derive(Clone)]
pub struct Snapshot {
    source: Arc<Source>,
    dialect: Dialect,
    index: Arc<RowIndex>,
    order: Arc<RowOrder>,
    cols: Arc<Vec<ColId>>,
    edits: Arc<HashMap<RowId, RowEdits>>,
    trailing_newline: bool,
}

impl Snapshot {
    fn new(source: Arc<Source>, dialect: Dialect) -> Self {
        let bytes = source.bytes();
        let trailing_newline = bytes.is_empty() || bytes.ends_with(b"\n");
        let skip = dialect.has_header as usize;
        Self {
            index: Arc::new(RowIndex::new(source.len())),
            source,
            dialect,
            order: Arc::new(RowOrder::Identity { skip }),
            cols: Arc::new(Vec::new()),
            edits: Arc::new(HashMap::new()),
            trailing_newline,
        }
    }

    pub fn dialect(&self) -> &Dialect {
        &self.dialect
    }

    pub fn source_len(&self) -> usize {
        self.source.len()
    }

    pub fn is_mapped(&self) -> bool {
        self.source.is_mapped()
    }

    pub fn has_header(&self) -> bool {
        self.dialect.has_header
    }

    pub fn is_loading(&self) -> bool {
        !self.index.is_complete()
    }

    pub fn load_progress(&self) -> f32 {
        self.index.progress()
    }

    /// Display row count (excluding the header row).
    pub fn row_count(&self) -> usize {
        match &*self.order {
            RowOrder::Identity { skip } => self.index.len().saturating_sub(*skip),
            RowOrder::Explicit(order) => order.len(),
        }
    }

    pub fn col_count(&self) -> usize {
        self.cols.len()
    }

    pub fn bounds(&self) -> Bounds {
        Bounds { rows: self.row_count(), cols: self.col_count() }
    }

    pub fn row_id(&self, row: usize) -> RowId {
        match &*self.order {
            RowOrder::Identity { skip } => RowId::Orig((row + skip) as u32),
            RowOrder::Explicit(order) => order[row],
        }
    }

    pub fn col_id(&self, col: usize) -> ColId {
        self.cols[col]
    }

    pub fn row(&self, row: usize) -> RowRef<'_> {
        self.row_by_id(self.row_id(row))
    }

    pub fn header(&self) -> Option<RowRef<'_>> {
        self.header_id().map(|id| self.row_by_id(id))
    }

    pub fn header_name(&self, col: usize) -> Cow<'_, str> {
        self.header().map_or(Cow::Borrowed(""), |h| h.cell(col))
    }

    pub fn cell(&self, row: usize, col: usize) -> Cow<'_, str> {
        self.row(row).cell(col)
    }

    /// 1-based record number (header is 1); ignores embedded newlines inside quoted cells.
    pub fn line_of(&self, row: usize) -> usize {
        row + 1 + self.dialect.has_header as usize
    }

    pub fn row_of_line(&self, line: usize) -> Option<usize> {
        line.checked_sub(1 + self.dialect.has_header as usize).filter(|&r| r < self.row_count())
    }

    fn row_by_id(&self, id: RowId) -> RowRef<'_> {
        let mut spans = SmallVec::new();
        let body: &[u8] = match id {
            RowId::Orig(i) => {
                let (body, _) = parse::strip_terminator(self.raw_row(i));
                parse::split_fields_with_encoding(
                    body,
                    self.dialect.delimiter,
                    self.dialect.quote,
                    self.dialect.encoding,
                    &mut spans,
                );
                body
            }
            RowId::New(_) => &[],
        };
        RowRef { snap: self, id, body, spans, edits: self.edits.get(&id).map(|e| e.as_slice()) }
    }

    fn original_value(&self, id: RowId, col: ColId) -> Cow<'_, str> {
        match id {
            RowId::Orig(_) => self.row_by_id(id).original(col),
            RowId::New(_) => Cow::Borrowed(""),
        }
    }

    fn edit_of(&self, row: RowId, col: ColId) -> Option<Box<str>> {
        self.edits.get(&row).and_then(|e| e.iter().find(|(c, _)| *c == col)).map(|(_, v)| v.clone())
    }

    pub(crate) fn source_bytes(&self) -> &[u8] {
        self.source.bytes()
    }

    pub(crate) fn raw_row(&self, i: u32) -> &[u8] {
        &self.source.bytes()[self.index.row_range(i as usize)]
    }

    pub(crate) fn row_edits(&self, id: RowId) -> Option<&[(ColId, Box<str>)]> {
        self.edits.get(&id).map(|e| e.as_slice())
    }

    pub(crate) fn header_id(&self) -> Option<RowId> {
        (self.dialect.has_header && !self.index.is_empty()).then_some(RowId::Orig(0))
    }

    pub(crate) fn trailing_newline(&self) -> bool {
        self.trailing_newline
    }

    pub(crate) fn columns(&self) -> &[ColId] {
        &self.cols
    }

    pub(crate) fn cols_are_identity(&self) -> bool {
        self.cols.len() == self.index.max_fields() as usize
            && self.cols.iter().enumerate().all(|(i, c)| *c == ColId::Orig(i as u32))
    }

    pub(crate) fn display_row_ids(&self) -> impl Iterator<Item = RowId> + '_ {
        (0..self.row_count()).map(|r| self.row_id(r))
    }
}

pub struct Document {
    snap: Snapshot,
    path: Option<PathBuf>,
    next_new_row: u32,
    next_new_col: u32,
    /// Count of original-file columns already appended to `cols`.
    orig_cols: u32,
    undo: UndoStack,
    /// Overlay snapshot as of the last save/open, for `is_unsaved_cell`.
    saved_edits: Arc<HashMap<RowId, RowEdits>>,
}

impl Deref for Document {
    type Target = Snapshot;

    fn deref(&self) -> &Snapshot {
        &self.snap
    }
}

const SNIFF_BYTES: usize = 64 * 1024;

impl Document {
    /// Opens a file with an empty index; populate via [`Document::indexer`] or [`Document::index_all`].
    /// Header row mode defaults to `false` (spreadsheet A, B, C / 1, 2, 3 view).
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_threshold(path, MMAP_THRESHOLD)
    }

    pub fn open_with_threshold(path: &Path, mmap_threshold: u64) -> Result<Self> {
        let source = Arc::new(Source::open_with_threshold(path, mmap_threshold)?);
        let sample = &source.bytes()[..source.len().min(SNIFF_BYTES)];
        let ext = path.extension().and_then(|e| e.to_str());
        let dialect = Dialect::sniff(sample, ext);
        let mut doc = Self::with_source(source, dialect);
        doc.path = Some(path.to_path_buf());
        Ok(doc)
    }

    /// Opens a file with an empty index, sniffing dialect settings while applying an explicit `has_header` mode.
    pub fn open_with_header(path: &Path, has_header: bool) -> Result<Self> {
        let source = Arc::new(Source::open_with_threshold(path, MMAP_THRESHOLD)?);
        let sample = &source.bytes()[..source.len().min(SNIFF_BYTES)];
        let ext = path.extension().and_then(|e| e.to_str());
        let mut dialect = Dialect::sniff(sample, ext);
        dialect.has_header = has_header;
        let mut doc = Self::with_source(source, dialect);
        doc.path = Some(path.to_path_buf());
        Ok(doc)
    }

    /// Creates a synchronously indexed document from in-memory bytes.
    pub fn from_bytes(bytes: Vec<u8>, dialect: Option<Dialect>) -> Self {
        let dialect = dialect.unwrap_or_else(|| Dialect::sniff(&bytes[..bytes.len().min(SNIFF_BYTES)], None));
        let mut doc = Self::with_source(Arc::new(Source::from_bytes(bytes)), dialect);
        doc.index_all();
        doc
    }

    fn with_source(source: Arc<Source>, dialect: Dialect) -> Self {
        let snap = Snapshot::new(source, dialect);
        Self {
            saved_edits: snap.edits.clone(),
            snap,
            path: None,
            next_new_row: 0,
            next_new_col: 0,
            orig_cols: 0,
            undo: UndoStack::default(),
        }
    }

    /// Returns `true` if the cell differs from the last saved/opened state.
    pub fn is_unsaved_cell(&self, row: &RowRef<'_>, col: usize) -> bool {
        let col = self.snap.cols[col];
        let saved = self.saved_edits.get(&row.id).and_then(|e| e.iter().find(|(c, _)| *c == col)).map(|(_, v)| &**v);
        row.edit_value(col) != saved
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snap.clone()
    }

    pub fn indexer(&self) -> Option<Indexer> {
        if self.snap.index.is_complete() {
            return None;
        }
        let d = &self.snap.dialect;
        Some(Indexer::with_encoding(
            self.snap.source.clone(),
            d.encoding.data_start(),
            d.delimiter,
            d.quote,
            d.encoding,
        ))
    }

    pub fn index_all(&mut self) {
        if let Some(mut indexer) = self.indexer() {
            loop {
                let chunk = indexer.next_chunk(usize::MAX);
                let done = chunk.done;
                self.append_index(chunk);
                if done {
                    break;
                }
            }
        }
    }

    pub fn append_index(&mut self, chunk: IndexChunk) {
        let old_len = self.snap.index.len();
        Arc::make_mut(&mut self.snap.index).append(chunk);
        let new_len = self.snap.index.len();
        if let RowOrder::Explicit(_) = &*self.snap.order {
            let header = self.snap.dialect.has_header.then_some(RowId::Orig(0));
            if let RowOrder::Explicit(order) = Arc::make_mut(&mut self.snap.order) {
                order.extend((old_len..new_len).map(|i| RowId::Orig(i as u32)).filter(|id| Some(*id) != header));
            }
        }
        let fields = self.snap.index.max_fields();
        if self.orig_cols < fields {
            let cols = Arc::make_mut(&mut self.snap.cols);
            cols.extend((self.orig_cols..fields).map(ColId::Orig));
            self.orig_cols = fields;
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.undo.is_dirty()
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    /// Runs mutations as one undo transaction, recording `before` as the post-undo cursor.
    pub fn edit<R>(&mut self, before: CellPos, f: impl FnOnce(&mut Editing<'_>) -> R) -> R {
        let mut editing = Editing { doc: self, ops: Vec::new(), after: before, keeps_output: true };
        let result = f(&mut editing);
        let Editing { ops, after, keeps_output, .. } = editing;
        if !ops.is_empty() {
            self.undo.push(Transaction { ops, before, after, keeps_output });
        }
        result
    }

    pub fn undo(&mut self) -> Option<CellPos> {
        let tx = self.undo.pop_undo()?;
        for op in tx.clone().inverse().ops {
            self.apply(op);
        }
        let cursor = tx.before;
        self.undo.push_redo(tx);
        Some(cursor)
    }

    pub fn redo(&mut self) -> Option<CellPos> {
        let tx = self.undo.pop_redo()?;
        for op in tx.ops.clone() {
            self.apply(op);
        }
        let cursor = tx.after;
        self.undo.push_undo_keep_redo(tx);
        Some(cursor)
    }

    fn order_mut(&mut self) -> &mut Vec<RowId> {
        if let RowOrder::Identity { skip } = *self.snap.order {
            let order = (skip..self.snap.index.len()).map(|i| RowId::Orig(i as u32)).collect();
            self.snap.order = Arc::new(RowOrder::Explicit(order));
        }
        match Arc::make_mut(&mut self.snap.order) {
            RowOrder::Explicit(order) => order,
            RowOrder::Identity { .. } => unreachable!(),
        }
    }

    fn apply(&mut self, op: Op) {
        match op {
            Op::SetCells(changes) => {
                let edits = Arc::make_mut(&mut self.snap.edits);
                for c in changes {
                    apply_cell_change(edits, c.row, c.col, c.new);
                }
            }
            Op::InsertRows { at, ids } => {
                self.order_mut().splice(at..at, ids);
            }
            Op::DeleteRows { at, ids } => {
                let removed: Vec<_> = self.order_mut().drain(at..at + ids.len()).collect();
                debug_assert_eq!(removed, ids);
            }
            Op::InsertCols { at, ids } => {
                Arc::make_mut(&mut self.snap.cols).splice(at..at, ids);
            }
            Op::DeleteCols { at, ids } => {
                let removed: Vec<_> = Arc::make_mut(&mut self.snap.cols).drain(at..at + ids.len()).collect();
                debug_assert_eq!(removed, ids);
            }
            // An identity order can become explicit during later structural
            // edits; their undo restores Orig(0)'s canonical position first.
            Op::SetHeader { on } => self.apply_header(on, Some(0)),
            Op::SetHeaderAt { on, at } => self.apply_header(on, at),
        }
    }

    fn apply_header(&mut self, on: bool, at: Option<usize>) {
        if on == self.snap.dialect.has_header {
            return;
        }
        self.snap.dialect.has_header = on;
        match Arc::make_mut(&mut self.snap.order) {
            RowOrder::Identity { skip } => *skip = on as usize,
            RowOrder::Explicit(order) => {
                // Until row zero arrives, append_index owns its inclusion.
                // Keep the position in history so undo/redo after loading can
                // reverse the membership chosen by the current header flag.
                if !self.snap.index.is_empty()
                    && let Some(at) = at
                {
                    if on {
                        let removed = order.remove(at);
                        debug_assert_eq!(removed, RowId::Orig(0));
                    } else {
                        order.insert(at, RowId::Orig(0));
                    }
                }
            }
        }
    }

    /// Saves to `path` (or the opened path if `None`) via temp-file rename so undo history survives.
    pub fn save(&mut self, path: Option<&Path>) -> Result<(), SaveError> {
        let Some(target) = path.map(Path::to_path_buf).or_else(|| self.path.clone()) else {
            return Err(SaveError::NoPath);
        };
        self.save_to(target, self.snap.dialect.delimiter)
    }

    /// Saves to `path` with the delimiter its extension calls for ([`Dialect::delimiter_for_path`]). When that
    /// matches the current delimiter this is `save(Some(path))`. Otherwise every field is rewritten with the
    /// new delimiter (re-quoted as it needs), and the document reloads from the written file so later edits
    /// and saves use it; that reload clears the undo history.
    pub fn save_as(&mut self, path: &Path) -> Result<(), SaveError> {
        let delimiter = self.snap.dialect.delimiter_for_path(path);
        self.save_to(path.to_path_buf(), delimiter)
    }

    fn save_to(&mut self, target: PathBuf, delimiter: u8) -> Result<(), SaveError> {
        if self.is_loading() {
            return Err(SaveError::Loading);
        }

        let file_name = target.file_name().and_then(|n| n.to_str()).unwrap_or("untitled");
        let tmp = target.with_file_name(format!(".{file_name}.fastcsv-tmp"));
        let stats = write_to_file(&self.snap, &tmp, &target, delimiter)?;

        // The snapshot still parses its source with the old delimiter, so a conversion always reloads.
        let reload = match std::fs::rename(&tmp, &target) {
            Ok(()) => delimiter != self.snap.dialect.delimiter,
            Err(error) => {
                // Fallback when renaming over an active mmap fails (e.g. network shares):
                // drop the mapping, rename, and reload (clears undo history).
                let original = self.path.clone().filter(|p| self.snap.source.is_mapped() && same_file(p, &target));
                let Some(original) = original else {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(error.into());
                };
                if Arc::strong_count(&self.snap.source) > 1 {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(SaveError::Busy);
                }
                self.snap.source = Arc::new(Source::from_bytes(Vec::new()));
                if let Err(error) = std::fs::rename(&tmp, &target) {
                    let _ = std::fs::remove_file(&tmp);
                    self.snap.source = Arc::new(Source::open(&original).map_err(SaveError::other)?);
                    return Err(error.into());
                }
                true
            }
        };
        if reload {
            self.reload_written(&target, stats, delimiter).map_err(SaveError::other)?;
        }

        self.undo.mark_saved();
        self.saved_edits = self.snap.edits.clone();
        self.path = Some(target);
        Ok(())
    }

    fn reload_written(&mut self, path: &Path, stats: WriteStats, delimiter: u8) -> Result<()> {
        let source = Arc::new(Source::open(path)?);
        let dialect = Dialect { delimiter, ..self.snap.dialect.clone() };
        let mut snap = Snapshot::new(source, dialect);
        snap.index = Arc::new(RowIndex::from_complete(stats.row_starts, snap.source.len(), stats.max_fields));
        snap.cols = Arc::new((0..stats.max_fields).map(ColId::Orig).collect());
        self.snap = snap;
        self.orig_cols = stats.max_fields;
        self.next_new_row = 0;
        self.next_new_col = 0;
        self.undo.clear();
        Ok(())
    }
}

fn write_to_file(snap: &Snapshot, tmp: &Path, target: &Path, delimiter: u8) -> Result<WriteStats, SaveError> {
    let result = (|| {
        let file = std::fs::File::create(tmp)?;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, file);
        let stats = writer::write_snapshot_with_delimiter(snap, &mut w, delimiter)?;
        let file = w.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        drop(file);
        preserve_permissions(target, tmp)?;
        Ok::<_, SaveError>(stats)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

#[cfg(unix)]
fn preserve_permissions(target: &Path, tmp: &Path) -> std::io::Result<()> {
    match std::fs::metadata(target) {
        Ok(meta) => std::fs::set_permissions(tmp, meta.permissions()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(not(unix))]
fn preserve_permissions(_target: &Path, _tmp: &Path) -> std::io::Result<()> {
    Ok(())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

pub struct Editing<'a> {
    doc: &'a mut Document,
    ops: Vec<Op>,
    after: CellPos,
    /// Cleared by any op that can change what saving writes.
    keeps_output: bool,
}

impl Editing<'_> {
    pub fn doc(&self) -> &Document {
        self.doc
    }

    /// Cursor position restored after redo.
    pub fn set_cursor(&mut self, after: CellPos) {
        self.after = after;
    }

    fn push(&mut self, op: Op) {
        self.keeps_output = false;
        self.push_keeping_output(op);
    }

    fn push_keeping_output(&mut self, op: Op) {
        self.doc.apply(op.clone());
        self.ops.push(op);
    }

    fn push_cell(&mut self, change: CellChange) {
        self.keeps_output = false;
        apply_cell_change(Arc::make_mut(&mut self.doc.snap.edits), change.row, change.col, change.new.clone());
        match self.ops.last_mut() {
            Some(Op::SetCells(prev)) => prev.push(change),
            _ => self.ops.push(Op::SetCells(vec![change])),
        }
    }

    fn change(&self, row: RowId, col: ColId, value: String) -> Option<CellChange> {
        let old = self.doc.edit_of(row, col);
        // Clear overlay on revert so saving reuses raw source bytes.
        let new = if self.doc.original_value(row, col) == value { None } else { Some(value.into_boxed_str()) };
        (old != new).then_some(CellChange { row, col, old, new })
    }

    pub fn set_cells(&mut self, cells: impl IntoIterator<Item = (CellPos, String)>) {
        let (rows, cols) = (self.doc.row_count(), self.doc.col_count());
        for (pos, value) in cells {
            if pos.row < rows
                && pos.col < cols
                && let Some(change) = self.change(self.doc.row_id(pos.row), self.doc.col_id(pos.col), value)
            {
                // Apply in input order: a later write to the same cell must see
                // the previous write, including a return to the original value.
                self.push_cell(change);
            }
        }
    }

    pub fn set_header_cells(&mut self, cells: impl IntoIterator<Item = (usize, String)>) {
        let Some(header) = self.doc.header_id() else { return };
        let cols = self.doc.col_count();
        for (col, value) in cells {
            if col < cols
                && let Some(change) = self.change(header, self.doc.col_id(col), value)
            {
                self.push_cell(change);
            }
        }
    }

    pub fn insert_rows(&mut self, at: usize, count: usize) {
        if count == 0 {
            return;
        }
        let at = at.min(self.doc.row_count());
        let start = self.doc.next_new_row;
        self.doc.next_new_row += count as u32;
        let ids = (start..start + count as u32).map(RowId::New).collect();
        self.push(Op::InsertRows { at, ids });
    }

    pub fn delete_rows(&mut self, at: usize, count: usize) {
        let end = at.saturating_add(count).min(self.doc.row_count());
        if at >= end {
            return;
        }
        let ids = (at..end).map(|r| self.doc.row_id(r)).collect();
        self.push(Op::DeleteRows { at, ids });
    }

    pub fn move_rows(&mut self, start: usize, count: usize, delta: isize) -> usize {
        let rows = self.doc.row_count();
        let end = start.saturating_add(count).min(rows);
        if start >= end || delta == 0 {
            return start;
        }
        let count = end - start;
        let to = start.saturating_add_signed(delta).min(rows - count);
        if to == start {
            return start;
        }
        let ids: Vec<_> = (start..end).map(|r| self.doc.row_id(r)).collect();
        self.push(Op::DeleteRows { at: start, ids: ids.clone() });
        self.push(Op::InsertRows { at: to, ids });
        to
    }

    pub fn insert_cols(&mut self, at: usize, count: usize) {
        if count == 0 {
            return;
        }
        let at = at.min(self.doc.col_count());
        let start = self.doc.next_new_col;
        self.doc.next_new_col += count as u32;
        let ids = (start..start + count as u32).map(ColId::New).collect();
        self.push(Op::InsertCols { at, ids });
    }

    pub fn delete_cols(&mut self, at: usize, count: usize) {
        let end = at.saturating_add(count).min(self.doc.col_count());
        if at >= end {
            return;
        }
        let ids = (at..end).map(|c| self.doc.col_id(c)).collect();
        self.push(Op::DeleteCols { at, ids });
    }

    pub fn move_cols(&mut self, start: usize, count: usize, delta: isize) -> usize {
        let cols = self.doc.col_count();
        let end = start.saturating_add(count).min(cols);
        if start >= end || delta == 0 {
            return start;
        }
        let count = end - start;
        let to = start.saturating_add_signed(delta).min(cols - count);
        if to == start {
            return start;
        }
        let ids: Vec<_> = (start..end).map(|c| self.doc.col_id(c)).collect();
        self.push(Op::DeleteCols { at: start, ids: ids.clone() });
        self.push(Op::InsertCols { at: to, ids });
        to
    }

    /// Toggles the header row. Saving writes the header row first and then the rows in order, so the
    /// toggle leaves the saved file unchanged (and the document clean) unless turning the header on
    /// pulls row zero up from another position, or back after it was deleted.
    pub fn set_header(&mut self, on: bool) {
        if on != self.doc.has_header() {
            let (op, keeps_output) = match &*self.doc.snap.order {
                RowOrder::Identity { .. } => (Op::SetHeader { on }, true),
                RowOrder::Explicit(order) => {
                    let indexed = !self.doc.snap.index.is_empty();
                    let at = if !indexed {
                        // Loaded original rows follow the existing inserted rows.
                        Some(order.len())
                    } else if on {
                        order.iter().position(|id| *id == RowId::Orig(0))
                    } else {
                        Some(0)
                    };
                    // With no rows indexed there is no row zero to move, unless it is still loading.
                    let keeps_output = if indexed {
                        !on || order.first() == Some(&RowId::Orig(0))
                    } else {
                        self.doc.snap.index.is_complete()
                    };
                    (Op::SetHeaderAt { on, at }, keeps_output)
                }
            };
            self.keeps_output &= keeps_output;
            self.push_keeping_output(op);
        }
    }
}

pub struct RowRef<'a> {
    snap: &'a Snapshot,
    id: RowId,
    body: &'a [u8],
    spans: SmallVec<[FieldSpan; 32]>,
    edits: Option<&'a [(ColId, Box<str>)]>,
}

impl<'a> RowRef<'a> {
    pub fn id(&self) -> RowId {
        self.id
    }

    /// Raw field count in the original file.
    pub fn field_count(&self) -> usize {
        self.spans.len()
    }

    /// Whether some cell may hold a line break: the source row has one inside a quoted field, or an
    /// edited value does. A quick check to skip rows before looking at their cells.
    pub fn may_have_line_break(&self) -> bool {
        memchr::memchr2(b'\n', b'\r', self.body).is_some()
            || self.edits.is_some_and(|edits| edits.iter().any(|(_, v)| v.contains(['\n', '\r'])))
    }

    /// Returns `true` if the cell has an active edit overlay relative to the opened source.
    pub fn is_edited(&self, col: usize) -> bool {
        self.edit_value(self.snap.cols[col]).is_some()
    }

    pub fn cell(&self, col: usize) -> Cow<'a, str> {
        let col = self.snap.cols[col];
        match self.edit_value(col) {
            Some(v) => Cow::Borrowed(v),
            None => self.original(col),
        }
    }

    fn edit_value(&self, col: ColId) -> Option<&'a str> {
        self.edits.and_then(|e| e.iter().find(|(c, _)| *c == col)).map(|(_, v)| &**v)
    }

    fn original(&self, col: ColId) -> Cow<'a, str> {
        let Some(span) = col.field_index().and_then(|i| self.spans.get(i)) else {
            return Cow::Borrowed("");
        };
        let raw = span.slice(self.body);
        let encoding = self.snap.dialect.encoding;
        match parse::unescape(raw, self.snap.dialect.quote) {
            Cow::Borrowed(b) => encoding.decode(b),
            Cow::Owned(v) => Cow::Owned(encoding.decode(&v).into_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        Document::from_bytes(text.as_bytes().to_vec(), None)
    }

    fn doc_with_header(text: &str) -> Document {
        let bytes = text.as_bytes();
        let mut dialect = Dialect::sniff(bytes, None);
        dialect.has_header = true;
        Document::from_bytes(bytes.to_vec(), Some(dialect))
    }

    fn cells(d: &Document) -> Vec<Vec<String>> {
        (0..d.row_count()).map(|r| (0..d.col_count()).map(|c| d.cell(r, c).into_owned()).collect()).collect()
    }

    fn headers(d: &Document) -> Vec<String> {
        (0..d.col_count()).map(|c| d.header_name(c).into_owned()).collect()
    }

    #[test]
    fn defaults_to_no_header() {
        let d = doc("name,age\nbob,20\n\"a,b\",30\n");
        assert!(!d.has_header());
        assert!(d.header().is_none());
        assert_eq!(d.row_count(), 3);
        assert_eq!(d.col_count(), 2);
        assert_eq!(headers(&d), ["", ""]);
        assert_eq!(d.line_of(0), 1);
        assert_eq!(d.row_of_line(1), Some(0));
        assert_eq!(cells(&d), [["name", "age"], ["bob", "20"], ["a,b", "30"]]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("default_no_header.csv");
        std::fs::write(&path, "name,age\nbob,20\n").unwrap();
        let mut opened = Document::open(&path).unwrap();
        opened.index_all();
        assert!(!opened.has_header());
        assert_eq!(opened.row_count(), 2);
        assert_eq!(opened.cell(0, 0), "name");
    }

    #[test]
    fn reads_with_header() {
        let d = doc_with_header("name,age\nbob,20\n\"a,b\",30\n");
        assert!(d.has_header());
        assert_eq!(d.row_count(), 2);
        assert_eq!(d.col_count(), 2);
        assert_eq!(headers(&d), ["name", "age"]);
        assert_eq!(cells(&d), [["bob", "20"], ["a,b", "30"]]);
    }

    #[test]
    fn line_numbers() {
        let d = doc_with_header("name,age\nbob,20\nalice,30\n");
        assert_eq!(d.line_of(0), 2);
        assert_eq!(d.row_of_line(3), Some(1));
        assert_eq!(d.row_of_line(1), None);
        assert_eq!(d.row_of_line(4), None);
    }

    #[test]
    fn ragged_rows_are_padded() {
        let d = doc_with_header("a,b,c\n1\n2,3,4,5\n");
        assert_eq!(d.col_count(), 4);
        assert_eq!(d.cell(0, 0), "1");
        assert_eq!(d.cell(0, 3), "");
    }

    #[test]
    fn header_toggles_are_unsaved_only_when_the_saved_file_would_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.csv");
        let output = |d: &Document| {
            let mut bytes = Vec::new();
            crate::writer::write_snapshot(&d.snapshot(), &mut bytes).unwrap();
            bytes
        };
        // `is_dirty` must agree with whether saving now would change the file on disk.
        let check = |d: &Document, step: &str| {
            let differs = output(d) != std::fs::read(&path).unwrap();
            assert_eq!(d.is_dirty(), differs, "{step}");
        };
        let toggle = |d: &mut Document| {
            let on = !d.has_header();
            d.edit(CellPos::default(), |e| e.set_header(on));
        };
        // Each setup leaves the header off and saved, with an explicit row order or none.
        type Setup = fn(&mut Editing<'_>);
        let setups: [(&str, Setup); 4] = [
            ("identity order", |_| {}),
            ("row inserted below row zero", |e| e.insert_rows(1, 1)),
            ("row inserted above row zero", |e| e.insert_rows(0, 1)),
            ("row zero deleted", |e| e.delete_rows(0, 1)),
        ];
        for (name, setup) in setups {
            std::fs::write(&path, "h1,h2\na,1\nb,2\n").unwrap();
            let mut d = Document::open(&path).unwrap();
            d.index_all();
            d.edit(CellPos::default(), setup);
            d.save(None).unwrap();
            check(&d, &format!("{name}: saved"));

            toggle(&mut d);
            check(&d, &format!("{name}: header on"));
            toggle(&mut d);
            check(&d, &format!("{name}: header off again"));
            d.undo();
            check(&d, &format!("{name}: undo"));
            d.undo();
            check(&d, &format!("{name}: undo to the save point"));
            d.redo();
            check(&d, &format!("{name}: redo"));
        }
    }

    #[test]
    fn unsaved_cells_follow_the_save_point() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.csv");
        std::fs::write(&path, "name,age\nbob,20\n").unwrap();
        let mut d = Document::open(&path).unwrap();
        d.index_all();
        let p = CellPos::new(1, 1);
        let unsaved = |d: &Document| d.is_unsaved_cell(&d.row(1), 1);
        assert!(!unsaved(&d));
        d.edit(p, |e| e.set_cells([(p, "21".into())]));
        assert!(unsaved(&d));
        d.save(None).unwrap();
        assert!(!unsaved(&d), "saving clears unsaved mark");
        assert!(d.row(1).is_edited(1), "still differs from opened source");
        d.undo();
        assert!(unsaved(&d), "undo after save differs from disk");
    }

    #[test]
    fn edit_undo_redo() {
        let mut d = doc("name,age\nbob,20\nalice,30\n");
        let p = CellPos::new(1, 1);
        d.edit(p, |e| e.set_cells([(p, "21".into())]));
        assert_eq!(d.cell(1, 1), "21");
        assert!(d.is_dirty());
        assert_eq!(d.undo(), Some(p));
        assert_eq!(d.cell(1, 1), "20");
        assert!(!d.is_dirty());
        d.redo();
        assert_eq!(d.cell(1, 1), "21");
        d.edit(p, |e| e.set_cells([(p, "20".into())]));
        assert!(d.row(1).edits.is_none());
    }

    #[test]
    fn cell_batches_merge_across_calls_but_keep_structural_operation_boundaries() {
        let mut d = doc_with_header("h1,h2\na,b\n");
        let before = cells(&d);
        d.edit(CellPos::default(), |e| {
            let p = CellPos::default();
            e.set_cells([(p, "temporary".into()), (p, "a".into())]);
            e.set_header_cells([(0, "temporary header".into()), (0, "h1".into())]);
            e.set_cells([(CellPos::new(0, 1), "changed".into())]);
            assert!(matches!(e.ops.as_slice(), [Op::SetCells(changes)] if changes.len() == 5));
            e.insert_cols(0, 1);
            e.set_cells([(p, "new column".into())]);
            assert!(matches!(
                e.ops.as_slice(),
                [Op::SetCells(first), Op::InsertCols { .. }, Op::SetCells(last)]
                    if first.len() == 5 && last.len() == 1
            ));
        });
        let after = cells(&d);
        assert_eq!(after, [["new column", "a", "changed"]]);
        assert!(d.undo().is_some());
        assert_eq!(cells(&d), before);
        assert_eq!(headers(&d), ["h1", "h2"]);
        assert!(d.snap.edits.is_empty());
        assert!(d.redo().is_some());
        assert_eq!(cells(&d), after);
    }

    #[test]
    fn snapshot_is_isolated_from_later_edits() {
        let mut d = doc_with_header("h\na\nb\n");
        let snap = d.snapshot();
        d.edit(CellPos::default(), |e| {
            e.set_cells([(CellPos::new(0, 0), "A".into())]);
            e.insert_rows(0, 1);
        });
        assert_eq!(cells(&d), [[""], ["A"], ["b"]]);
        assert_eq!((0..snap.row_count()).map(|r| snap.cell(r, 0).into_owned()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn insert_delete_rows_keep_edits_attached() {
        let mut d = doc_with_header("h\na\nb\nc\n");
        let origin = CellPos::default();
        d.edit(origin, |e| e.set_cells([(CellPos::new(2, 0), "C!".into())]));
        d.edit(origin, |e| e.insert_rows(0, 2));
        assert_eq!(cells(&d), [[""], [""], ["a"], ["b"], ["C!"]]);
        d.edit(origin, |e| {
            e.set_cells([(CellPos::new(0, 0), "new".into())]);
            e.delete_rows(2, 2);
        });
        assert_eq!(cells(&d), [["new"], [""], ["C!"]]);
        d.undo();
        assert_eq!(cells(&d), [[""], [""], ["a"], ["b"], ["C!"]]);
        d.undo();
        d.undo();
        assert_eq!(cells(&d), [["a"], ["b"], ["c"]]);
        assert!(!d.is_dirty());
    }

    #[test]
    fn move_rows() {
        let mut d = doc_with_header("h\na\nb\nc\nd\n");
        let at = d.edit(CellPos::default(), |e| e.move_rows(1, 2, -1));
        assert_eq!(at, 0);
        assert_eq!(cells(&d), [["b"], ["c"], ["a"], ["d"]]);
        let at = d.edit(CellPos::default(), |e| e.move_rows(0, 2, 5));
        assert_eq!(at, 2);
        assert_eq!(cells(&d), [["a"], ["d"], ["b"], ["c"]]);
        d.undo();
        d.undo();
        assert_eq!(cells(&d), [["a"], ["b"], ["c"], ["d"]]);
    }

    #[test]
    fn move_cols() {
        let mut d = doc_with_header("a,b,c,d\n1,2,3,4\n");
        let at = d.edit(CellPos::default(), |e| e.move_cols(0, 2, 2));
        assert_eq!(at, 2);
        assert_eq!(headers(&d), ["c", "d", "a", "b"]);
        assert_eq!(cells(&d), [["3", "4", "1", "2"]]);
        let at = d.edit(CellPos::default(), |e| e.move_cols(3, 1, -10));
        assert_eq!(at, 0);
        assert_eq!(headers(&d), ["b", "c", "d", "a"]);
        assert_eq!(d.edit(CellPos::default(), |e| e.move_cols(0, 4, 1)), 0);
        d.undo();
        d.undo();
        assert_eq!(headers(&d), ["a", "b", "c", "d"]);
        assert_eq!(cells(&d), [["1", "2", "3", "4"]]);
        assert!(!d.is_dirty());
    }

    #[test]
    fn insert_delete_cols_and_rename() {
        let mut d = doc_with_header("a,b\n1,2\n3,4\n");
        let origin = CellPos::default();
        d.edit(origin, |e| {
            e.insert_cols(1, 1);
            e.set_header_cells([(1, "new".into())]);
            e.set_cells([(CellPos::new(0, 1), "x".into())]);
        });
        assert_eq!(headers(&d), ["a", "new", "b"]);
        assert_eq!(cells(&d), [["1", "x", "2"], ["3", "", "4"]]);
        d.edit(origin, |e| e.delete_cols(0, 1));
        assert_eq!(headers(&d), ["new", "b"]);
        assert_eq!(cells(&d), [["x", "2"], ["", "4"]]);
        d.undo();
        d.undo();
        assert_eq!(headers(&d), ["a", "b"]);
        assert_eq!(cells(&d), [["1", "2"], ["3", "4"]]);
        assert!(!d.is_dirty());
    }

    #[test]
    fn toggle_header() {
        let mut d = doc("name,age\nbob,20\n");
        assert!(!d.has_header());
        assert_eq!(cells(&d), [["name", "age"], ["bob", "20"]]);
        d.edit(CellPos::default(), |e| e.set_header(true));
        assert!(d.has_header());
        assert_eq!(headers(&d), ["name", "age"]);
        assert_eq!(cells(&d), [["bob", "20"]]);
        d.undo();
        assert!(!d.has_header());
        assert_eq!(cells(&d), [["name", "age"], ["bob", "20"]]);
    }

    #[test]
    fn header_toggles_keep_identity_order_before_and_after_indexing() {
        for has_header in [false, true] {
            for indexed in [false, true] {
                let mut d = Document::with_source(
                    Arc::new(Source::from_bytes(b"h\na\nb\n".to_vec())),
                    Dialect { has_header, ..Default::default() },
                );
                if indexed {
                    d.index_all();
                }
                let assert_identity = |d: &Document, on: bool| {
                    assert!(matches!(*d.snap.order, RowOrder::Identity { skip } if skip == on as usize));
                };
                assert_identity(&d, has_header);
                d.edit(CellPos::default(), |e| {
                    e.set_header(!has_header);
                    assert_eq!(e.ops, [Op::SetHeader { on: !has_header }]);
                });
                assert_identity(&d, !has_header);
                d.index_all();
                assert!(d.undo().is_some());
                assert_identity(&d, has_header);
                assert!(d.redo().is_some());
                assert_identity(&d, !has_header);
            }
        }
    }

    #[test]
    fn shift_jis_cells() {
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("名前,年齢\n太郎,20\n");
        let d = Document::from_bytes(bytes.into_owned(), None);
        assert!(!d.has_header());
        assert_eq!(d.cell(0, 0), "名前");
        assert_eq!(d.cell(1, 0), "太郎");
    }

    #[cfg(unix)]
    #[test]
    fn save_preserves_existing_unix_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restricted.csv");
        std::fs::write(&path, "a,b\n1,2\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let mut d = Document::open(&path).unwrap();
        d.index_all();
        d.edit(CellPos::default(), |e| e.set_cells([(CellPos::new(1, 0), "9".into())]));
        d.save(None).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a,b\n9,2\n");

        let copy_path = dir.path().join("copy.csv");
        d.save(Some(&copy_path)).unwrap();
        assert_eq!(std::fs::read_to_string(&copy_path).unwrap(), "a,b\n9,2\n");
    }
}
