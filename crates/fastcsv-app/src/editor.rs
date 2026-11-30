use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime},
};

use fastcsv_core::{CellPos, CellRange, ColId, Document, RowId, SaveError, Selection, tsv};
use gpui_kit::{
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState, Position, Textarea, TextareaState},
        menu::{ContextMenuExt as _, PopupMenu},
        tooltip::Tooltip,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    actions::*,
    disjoint_selection,
    file_state::{ColumnKey, ColumnView, FileView, TextWrap},
    grid::{self, GridElement, Metrics, Scale},
    i18n,
    menus::{delete_columns_label, delete_rows_label},
    palette::{self, Palette},
    row_heights::RowHeights,
    settings::{self, Settings},
};

/// Small initial chunk so the first viewport renders quickly.
const FIRST_CHUNK: usize = 512 * 1024;
const CHUNK: usize = 16 * 1024 * 1024;
const STATS_LIMIT: usize = 200_000;
const BULK_LIMIT: usize = 5_000_000;
const WATCH_INTERVAL: Duration = Duration::from_millis(1000);
const AUTOFIT_SAMPLE_ROWS: usize = 2000;
const AUTOFIT_MAX: f32 = 640.;
const RESIZE_MAX: f32 = 4000.;
const NEW_COLUMN_WIDTH: f32 = 100.;
/// Line height of the cell preview bar, and its height in lines when expanded (min) or scrolling (max).
const PREVIEW_LINE_HEIGHT: f32 = 20.;
/// Vertical inset inside the preview text box; with the line height it makes one line as tall as a grid row.
const PREVIEW_PAD_Y: f32 = 2.;
/// Horizontal padding the extra-small textarea adds inside itself.
const XSMALL_INPUT_PX: f32 = 4.;
const PREVIEW_MIN_LINES: usize = 3;
const PREVIEW_MAX_LINES: usize = 8;
/// Width of the top-left Name Box (Go To cell/line input) in the preview bar.
const NAME_BOX_WIDTH: f32 = 88.;
/// Fixed width of the borderless chevron toggle button (matches the Find bar's Replace toggle).
const PREVIEW_TOGGLE_WIDTH: f32 = 24.;

pub enum EditorEvent {
    Changed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskStamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl DiskStamp {
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self { len: meta.len(), modified: meta.modified().ok() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Conflict {
    Changed(DiskStamp),
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditTarget {
    Cell(CellPos),
    Header(usize),
}

struct CellEdit {
    target: EditTarget,
    input: EditInput,
    /// The preview bar was collapsed when a preview edit opened it, so collapse it again afterward.
    collapse_after: bool,
    _subscription: Subscription,
}

/// Where an edit happens: on the cell itself, or in the cell preview bar above the grid (like a
/// spreadsheet formula bar), which also takes multi-line values.
enum EditInput {
    Cell(Entity<TextareaState>),
    Preview(Entity<TextareaState>),
}

impl EditInput {
    fn value(&self, cx: &App) -> SharedString {
        match self {
            Self::Cell(input) => input.read(cx).value(),
            Self::Preview(input) => input.read(cx).value(),
        }
    }
}

struct GoToEdit {
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// The parts of a remembered `FileView` not yet applied; each is applied (or dropped) once.
#[derive(Default)]
struct PendingRestore {
    /// Saved column settings not yet matched to a column, applied as their columns appear while
    /// loading; whatever is still unmatched when loading ends is dropped.
    columns: Option<Vec<ColumnView>>,
    /// Saved cursor and scroll, applied once the grid is laid out and enough rows are indexed.
    place: Option<PendingPlace>,
}

struct PendingPlace {
    cursor: CellPos,
    top_row: f64,
    left_col: f64,
    /// Selection and scroll when the restore was requested; any change means the user moved first.
    baseline: (Selection, f32, f64),
}

/// Display format for the top-left coordinate box; updated to match whatever style the user enters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CoordFormat {
    #[default]
    A1,
    LineCol,
    LineCommaCol,
    R1C1,
}

impl CoordFormat {
    pub(crate) fn format(self, line: usize, col: usize) -> String {
        match self {
            Self::A1 => format!("{}{line}", grid::column_letter(col)),
            Self::LineCol => format!("{line}:{}", col + 1),
            Self::LineCommaCol => format!("{line},{}", col + 1),
            Self::R1C1 => format!("R{line}C{}", col + 1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GoToTarget {
    pub(crate) line: usize,
    pub(crate) col: Option<usize>,
    pub(crate) format: Option<CoordFormat>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    Cells,
    Rows,
    Cols,
    /// `target` stays `None` until drag travel exceeds `MOVE_THRESHOLD` (plain click vs reorder).
    MoveRows {
        grab: usize,
        start: f32,
        target: Option<usize>,
    },
    MoveCols {
        grab: usize,
        start: f32,
        target: Option<usize>,
    },
    VThumb {
        grab: f32,
    },
    HThumb {
        grab: f32,
    },
    ResizeCol {
        col: usize,
        start_x: f32,
        start_width: f32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContextTarget {
    #[default]
    Cells,
    Rows,
    Cols,
}

#[derive(Clone, Debug, Default)]
pub struct SelectionStats {
    pub cells: usize,
    pub numeric: usize,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
    pub truncated: bool,
}

pub struct CsvEditor {
    pub(crate) doc: Document,
    focus_handle: FocusHandle,
    pub(crate) selection: Selection,
    extra_ranges: Vec<CellRange>,
    pub(crate) scroll_x: f32,
    /// Stored as `f64` because `f32` loses precision at 10M rows * 24px.
    pub(crate) scroll_y: f64,
    pub(crate) scale: Scale,
    zoom_wheel: f32,
    /// Unscaled (100% zoom) widths keyed by `ColId` so widths survive structural edits and undo.
    col_widths: HashMap<ColId, f32>,
    /// Columns whose width the user set (drag or auto-fit); only these are remembered with the file.
    user_widths: HashSet<ColId>,
    /// Text wrapping of columns that do not use the default (`TextWrap::Overflow`), keyed like widths.
    col_wrap: HashMap<ColId, TextWrap>,
    /// Column settings restored with the file; saving updates them from the present columns and keeps
    /// the rest (columns that are gone, or keyed the other way than the current header mode).
    remembered_columns: Vec<ColumnView>,
    /// Scaled column left-edge prefix sums (`len == col_count + 1`).
    pub(crate) col_x: Rc<[f32]>,
    /// Measured heights of rows taller than `scale.row_h` (wrapped columns); empty when no row is.
    pub(crate) row_heights: Rc<RowHeights>,
    pub(crate) body_size: Size<f32>,
    /// Whether the grid has been laid out, so `body_size` is real.
    laid_out: bool,
    restore: PendingRestore,
    editing: Option<CellEdit>,
    goto: Option<GoToEdit>,
    coord_format: CoordFormat,
    pub(crate) drag: Option<Drag>,
    pub(crate) context_target: ContextTarget,
    search_highlights: Arc<[CellPos]>,
    preview_expanded: bool,
    preview_frame_width: Rc<Cell<f32>>,
    message: Option<SharedString>,
    pub(crate) version: u64,
    stats_cache: Option<(CellRange, u64, SelectionStats)>,
    disk_stamp: Option<DiskStamp>,
    conflict: Option<Conflict>,
    reloading: bool,
    _load_task: Option<Task<()>>,
    _watch_task: Task<()>,
}

impl EventEmitter<EditorEvent> for CsvEditor {}

impl Focusable for CsvEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CsvEditor {
    pub fn new(doc: Document, disk_stamp: Option<DiskStamp>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            doc,
            focus_handle: cx.focus_handle(),
            selection: Selection::default(),
            extra_ranges: Vec::new(),
            scroll_x: 0.,
            scroll_y: 0.,
            scale: Scale::new(Settings::get(cx).zoom),
            zoom_wheel: 0.,
            col_widths: HashMap::new(),
            user_widths: HashSet::new(),
            col_wrap: HashMap::new(),
            remembered_columns: Vec::new(),
            col_x: Rc::from([0.0f32]),
            row_heights: Rc::default(),
            body_size: size(800., 600.),
            laid_out: false,
            restore: PendingRestore::default(),
            editing: None,
            goto: None,
            coord_format: CoordFormat::default(),
            drag: None,
            context_target: ContextTarget::default(),
            search_highlights: Arc::default(),
            preview_expanded: false,
            preview_frame_width: Rc::new(Cell::new(0.)),
            message: None,
            version: 0,
            stats_cache: None,
            disk_stamp,
            conflict: None,
            reloading: false,
            _load_task: None,
            _watch_task: Self::start_watching(cx),
        };
        this.sync_columns();
        this.start_loading(cx);
        this
    }

    fn start_loading(&mut self, cx: &mut Context<Self>) {
        let Some(indexer) = self.doc.indexer() else { return };
        self._load_task = Some(cx.spawn(async move |this, cx| {
            let mut indexer = Some(indexer);
            let mut budget = FIRST_CHUNK;
            while let Some(mut idx) = indexer.take() {
                let (idx, chunk) = cx
                    .background_spawn(async move {
                        let chunk = idx.next_chunk(budget);
                        (idx, chunk)
                    })
                    .await;
                budget = CHUNK;
                let done = chunk.done;
                // Drop the indexer on completion to release the underlying source handle.
                indexer = if done { None } else { Some(idx) };
                let alive = this
                    .update(cx, |ed, cx| {
                        ed.doc.append_index(chunk);
                        ed.sync_columns();
                        ed.apply_restore();
                        ed.version += 1;
                        if done {
                            cx.emit(EditorEvent::Changed);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        }));
    }

    pub(crate) fn sync_columns(&mut self) {
        let n = self.doc.col_count();
        let sample_rows = self.doc.row_count().min(200);
        let mut x = Vec::with_capacity(n + 1);
        let mut acc = 0.;
        x.push(0.);
        for c in 0..n {
            let id = self.doc.col_id(c);
            let width = match self.col_widths.get(&id) {
                Some(&w) => w,
                None => {
                    let w = self.estimate_width(c, id, sample_rows);
                    self.col_widths.insert(id, w);
                    w
                }
            };
            acc += self.scale.width(width);
            x.push(acc);
        }
        // Wrapped rows depend on column widths; loading chunks resync without changing any.
        if *self.col_x != *x {
            self.invalidate_row_heights();
        }
        self.col_x = x.into();
    }

    fn estimate_width(&self, col: usize, id: ColId, sample_rows: usize) -> f32 {
        if matches!(id, ColId::New(_)) {
            return NEW_COLUMN_WIDTH;
        }
        let mut chars = display_width(&self.doc.header_name(col)).max(1);
        for r in 0..sample_rows {
            chars = chars.max(display_width(&self.doc.row(r).cell(col)));
        }
        (chars as f32 * 7.5 + 2. * Metrics::CELL_PAD).clamp(Metrics::MIN_COL, Metrics::MAX_COL)
    }

    fn start_watching(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_INTERVAL).await;
                let Ok(path) = this.read_with(cx, |ed, _| ed.doc.path().map(Path::to_path_buf)) else { break };
                let Some(path) = path else { continue };
                let stamp = cx.background_spawn(async move { DiskStamp::of(&path) }).await;
                if this.update(cx, |ed, cx| ed.on_disk_stamp(stamp, cx)).is_err() {
                    break;
                }
            }
        })
    }

    fn on_disk_stamp(&mut self, stamp: Option<DiskStamp>, cx: &mut Context<Self>) {
        if self.reloading || self.doc.is_loading() {
            return;
        }
        if stamp == self.disk_stamp {
            if self.conflict == Some(Conflict::Missing) {
                self.conflict = None;
                cx.notify();
            }
            return;
        }
        let conflict = match stamp {
            None => Conflict::Missing,
            Some(stamp) => {
                if !self.doc.is_dirty() && self.editing.is_none() {
                    self.reload(cx);
                    return;
                }
                Conflict::Changed(stamp)
            }
        };
        if self.conflict != Some(conflict) {
            self.conflict = Some(conflict);
            cx.notify();
        }
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.doc.path().map(Path::to_path_buf) else { return };
        if self.reloading {
            return;
        }
        self.reloading = true;
        let has_header = self.doc.has_header();
        let task = cx.background_spawn(async move {
            let mut doc = Document::open_with_header(&path, has_header)?;
            doc.index_all();
            let stamp = DiskStamp::of(&path);
            anyhow::Ok((doc, stamp))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ed, cx| {
                ed.reloading = false;
                match result {
                    Ok((doc, stamp)) => ed.replace_document(doc, stamp, cx),
                    Err(e) => ed.set_message(tr!("msg.reload_failed", error = format!("{e:#}")), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn replace_document(&mut self, doc: Document, stamp: Option<DiskStamp>, cx: &mut Context<Self>) {
        self.editing = None;
        self.goto = None;
        self.doc = doc;
        self.invalidate_row_heights();
        self.disk_stamp = stamp;
        self.conflict = None;
        self._load_task = None;
        self.clear_extra_ranges();
        self.sync_columns();
        self.selection.clamp(self.doc.bounds());
        self.set_scroll(self.scroll_x, self.scroll_y);
        self.version += 1;
        self.message = Some(tr!("msg.reloaded").into());
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn keep_my_changes(&mut self, cx: &mut Context<Self>) {
        if let Some(Conflict::Changed(stamp)) = self.conflict {
            self.disk_stamp = Some(stamp);
        }
        self.conflict = None;
        cx.notify();
    }

    pub fn title(&self) -> SharedString {
        self.doc
            .path()
            .and_then(|p| p.file_name())
            .map_or_else(|| tr!("tab.untitled").into(), |n| n.to_string_lossy().into_owned().into())
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.doc.path().map(|p| p.to_path_buf())
    }

    pub fn is_dirty(&self) -> bool {
        self.doc.is_dirty()
    }

    /// The view to remember for this file. While a restore is still pending (e.g. a restored tab
    /// that was never shown), this is that pending view, so its saved position is not lost.
    pub fn view_state(&self) -> FileView {
        let columns = self.column_views();
        let (cursor, top_row, left_col) = match self.pending_place() {
            Some(p) => (p.cursor, p.top_row, p.left_col),
            None => {
                (self.selection.active(), self.row_position(self.scroll_y), col_position(&self.col_x, self.scroll_x))
            }
        };
        FileView {
            has_header: self.doc.has_header(),
            cursor_row: cursor.row,
            cursor_col: cursor.col,
            top_row,
            left_col,
            columns,
        }
    }

    /// Restores `view` on a just-opened file whose header mode was already applied when it was opened
    /// (`Document::open_with_header`). Column widths apply once the columns are known; cursor and
    /// scroll once the rows are indexed and the grid has been laid out, and are dropped if the user
    /// moves the cursor or scrolls first.
    pub fn restore_view(&mut self, view: FileView, cx: &mut Context<Self>) {
        let finite = |v: f64| if v.is_finite() { v.max(0.) } else { 0. };
        self.remembered_columns = view.columns.clone();
        self.restore = PendingRestore {
            columns: Some(view.columns),
            place: Some(PendingPlace {
                cursor: CellPos::new(view.cursor_row, view.cursor_col),
                top_row: finite(view.top_row),
                left_col: finite(view.left_col),
                baseline: (self.selection, self.scroll_x, self.scroll_y),
            }),
        };
        if self.apply_restore() {
            cx.notify();
        }
    }

    /// The key each column is remembered by: its header name when the file has a header row (none when
    /// that name is empty), otherwise its position.
    fn column_keys(&self) -> Vec<Option<ColumnKey>> {
        let cols = 0..self.doc.col_count();
        match self.doc.header() {
            Some(header) => cols
                .map(|c| {
                    let name = header.cell(c);
                    (!name.is_empty()).then(|| ColumnKey::Name(name.into_owned()))
                })
                .collect(),
            None => cols.map(|c| Some(ColumnKey::Index(c))).collect(),
        }
    }

    /// The column settings to remember: what was restored, updated with the present columns' settings.
    /// Settings of columns that are gone, or keyed the other way (by name or by position) than the
    /// header mode now uses, are kept so they apply again if those columns come back.
    fn column_views(&self) -> Vec<ColumnView> {
        let present = self.column_keys().into_iter().enumerate().filter_map(|(col, key)| {
            let id = self.doc.col_id(col);
            Some(ColumnView {
                key: key?,
                width: self.user_widths.contains(&id).then(|| self.col_widths.get(&id).copied()).flatten(),
                wrap: self.col_wrap.get(&id).copied().unwrap_or_default(),
            })
        });
        merge_column_views(&self.remembered_columns, self.restore.columns.as_deref().unwrap_or_default(), present)
    }

    /// Applies remembered settings to the columns they match. Returns whether any applied, and the
    /// settings that matched no column.
    fn apply_column_views(&mut self, views: &[ColumnView]) -> (bool, Vec<ColumnView>) {
        let keys = self.column_keys();
        let mut applied = false;
        let mut unmatched = Vec::new();
        for view in views {
            let cols: Vec<usize> = (0..keys.len()).filter(|&c| keys[c].as_ref() == Some(&view.key)).collect();
            if cols.is_empty() {
                unmatched.push(view.clone());
                continue;
            }
            for col in cols {
                let id = self.doc.col_id(col);
                if let Some(width) = view.width.filter(|w| w.is_finite()) {
                    self.col_widths.insert(id, width.clamp(Metrics::RESIZE_MIN, RESIZE_MAX));
                    self.user_widths.insert(id);
                }
                if view.wrap == TextWrap::default() {
                    self.col_wrap.remove(&id);
                } else {
                    self.col_wrap.insert(id, view.wrap);
                }
            }
            applied = true;
        }
        (applied, unmatched)
    }

    /// The pending cursor and scroll, unless the user has moved since the restore was requested.
    fn pending_place(&self) -> Option<&PendingPlace> {
        let now = (self.selection, self.scroll_x, self.scroll_y);
        self.restore.place.as_ref().filter(|p| p.baseline == now)
    }

    /// Applies the parts of a pending restore that have become possible. Returns whether the view changed.
    fn apply_restore(&mut self) -> bool {
        let mut changed = false;
        if let Some(pending) = self.restore.columns.take() {
            // Columns only grow while indexing, so settings for columns not seen yet wait for them.
            let (applied, unmatched) = self.apply_column_views(&pending);
            if self.doc.is_loading() && !unmatched.is_empty() {
                self.restore.columns = Some(unmatched);
            }
            if applied {
                self.sync_columns();
                self.invalidate_row_heights();
                changed = true;
            }
        }
        if self.restore.place.is_some() && self.pending_place().is_none() {
            self.restore.place = None;
        }
        let Some(place) = &self.restore.place else { return changed };
        let visible = (self.body_size.height / self.scale.row_h).ceil() as usize;
        let ready = rows_ready(self.doc.row_count(), self.doc.is_loading(), place.cursor.row, place.top_row, visible);
        if !self.laid_out || !ready {
            return changed;
        }
        let Some(place) = self.restore.place.take() else { return changed };
        self.selection.move_to(place.cursor, false, self.doc.bounds());
        let y = self.row_offset(place.top_row);
        self.set_scroll(col_offset(&self.col_x, place.left_col), y);
        true
    }

    /// Called by the grid on every layout, before it reads the scroll to paint. Returns whether a
    /// pending restore was applied.
    pub(crate) fn layout_body(&mut self, body_size: Size<f32>) -> bool {
        self.body_size = body_size;
        self.laid_out = true;
        let restored = self.apply_restore();
        self.set_scroll(self.scroll_x, self.scroll_y);
        restored
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn message(&self) -> Option<&SharedString> {
        self.message.as_ref()
    }

    pub fn set_message(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.message = Some(message.into());
        cx.notify();
    }

    pub(crate) fn search_highlights(&self) -> &[CellPos] {
        &self.search_highlights
    }

    pub(crate) fn set_search_highlights(&mut self, highlights: Arc<[CellPos]>, cx: &mut Context<Self>) {
        self.search_highlights = highlights;
        cx.notify();
    }

    pub fn selection_stats(&mut self) -> SelectionStats {
        let range = self.selection.range();
        if let Some((r, v, stats)) = &self.stats_cache
            && *r == range
            && *v == self.version
        {
            return stats.clone();
        }
        let mut stats = SelectionStats {
            cells: self.selected_cell_count(),
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            ..Default::default()
        };
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            stats.cells = 0;
        } else if stats.cells > STATS_LIMIT {
            stats.truncated = true;
        } else {
            for range in self.selection_ranges() {
                for r in range.rows() {
                    let row = self.doc.row(r);
                    for c in range.cols() {
                        if let Some(v) = parse_number(&row.cell(c)) {
                            stats.numeric += 1;
                            stats.sum += v;
                            stats.min = stats.min.min(v);
                            stats.max = stats.max.max(v);
                        }
                    }
                }
            }
        }
        self.stats_cache = Some((range, self.version, stats.clone()));
        stats
    }

    pub(crate) fn column_label(&self, col: usize) -> String {
        let name = self.doc.header_name(col);
        if name.is_empty() { grid::column_letter(col) } else { name.into_owned() }
    }

    /// Formats a cell coordinate in the editor's active `CoordFormat` (default `B2`, or `12:3`, etc.).
    pub(crate) fn cell_ref(&self, pos: CellPos) -> String {
        self.coord_format.format(self.doc.line_of(pos.row), pos.col)
    }

    pub(crate) fn content_height(&self) -> f64 {
        self.row_y(self.doc.row_count())
    }

    /// Top offset of display row `row` in the scrolled content (rows can differ in height).
    pub(crate) fn row_y(&self, row: usize) -> f64 {
        self.row_heights.y_of(row, self.scale.row_h as f64)
    }

    pub(crate) fn row_height(&self, row: usize) -> f64 {
        self.row_heights.height(row, self.scale.row_h as f64)
    }

    /// The row at content offset `y`, clamped to the existing rows.
    pub(crate) fn row_at_y(&self, y: f64) -> usize {
        self.row_heights.row_at(y, self.scale.row_h as f64, self.doc.row_count())
    }

    /// Fractional row position of content offset `y` (`12.5` = halfway into row 12).
    fn row_position(&self, y: f64) -> f64 {
        self.row_heights.position_of(y, self.scale.row_h as f64, self.doc.row_count())
    }

    /// Content offset of a fractional row position; the inverse of [`Self::row_position`].
    fn row_offset(&self, pos: f64) -> f64 {
        self.row_heights.offset_of(pos, self.scale.row_h as f64)
    }

    pub(crate) fn content_width(&self) -> f32 {
        *self.col_x.last().unwrap_or(&0.)
    }

    pub(crate) fn max_scroll(&self) -> (f32, f64) {
        (
            (self.content_width() - self.body_size.width).max(0.),
            (self.content_height() - self.body_size.height as f64).max(0.),
        )
    }

    pub(crate) fn set_scroll(&mut self, x: f32, y: f64) {
        let (mx, my) = self.max_scroll();
        self.scroll_x = x.clamp(0., mx);
        self.scroll_y = y.clamp(0., my);
    }

    fn page_rows(&self) -> isize {
        if self.row_heights.is_empty() {
            return ((self.body_size.height / self.scale.row_h) as isize - 1).max(1);
        }
        // Rows that fit in the view from the first visible one, as with uniform rows.
        let (start, rows, body) = (self.first_visible_row(), self.doc.row_count(), self.body_size.height as f64);
        let mut used = 0.;
        let mut fit = 0;
        while start + fit < rows && used + self.row_height(start + fit) <= body {
            used += self.row_height(start + fit);
            fit += 1;
        }
        (fit as isize - 1).max(1)
    }

    pub(crate) fn reveal(&mut self, pos: CellPos) {
        self.reveal_row(pos.row);
        self.reveal_col(pos.col);
    }

    fn reveal_row(&mut self, row: usize) {
        let row_h = self.row_height(row);
        let top = self.row_y(row);
        let mut y = self.scroll_y;
        if top < y {
            y = top;
        } else if top + row_h > y + self.body_size.height as f64 {
            // A row taller than the view shows its top.
            y = (top + row_h - self.body_size.height as f64).min(top);
        }
        self.set_scroll(self.scroll_x, y);
    }

    fn reveal_col(&mut self, col: usize) {
        let mut x = self.scroll_x;
        if let (Some(&left), Some(&right)) = (self.col_x.get(col), self.col_x.get(col + 1)) {
            if left < x {
                x = left;
            } else if right > x + self.body_size.width {
                x = (right - self.body_size.width).min(left);
            }
        }
        self.set_scroll(x, self.scroll_y);
    }

    /// The first row at least half in view.
    fn first_visible_row(&self) -> usize {
        let rows = self.doc.row_count();
        let row = self.row_at_y(self.scroll_y);
        let hidden = self.scroll_y - self.row_y(row);
        let row = if hidden > self.row_height(row) / 2. { row + 1 } else { row };
        row.min(rows.saturating_sub(1))
    }

    fn first_visible_col(&self) -> usize {
        let cols = self.doc.col_count();
        if cols == 0 {
            return 0;
        }
        let x = self.scroll_x;
        let col = self.col_x.partition_point(|&left| left <= x).saturating_sub(1).min(cols - 1);
        if col + 1 < cols && self.col_x[col + 1] - x < self.col_width(col) / 2. { col + 1 } else { col }
    }

    /// How column `col` shows text wider than the column.
    pub(crate) fn text_wrap(&self, col: usize) -> TextWrap {
        if col >= self.doc.col_count() {
            return TextWrap::default();
        }
        self.col_wrap.get(&self.doc.col_id(col)).copied().unwrap_or_default()
    }

    /// Whether any column wraps, so rows can differ in height.
    pub(crate) fn has_wrap_columns(&self) -> bool {
        self.col_wrap.values().any(|&w| w == TextWrap::Wrap)
    }

    /// Sets the text wrapping of `cols` (display indices).
    pub(crate) fn set_text_wrap(
        &mut self,
        cols: impl IntoIterator<Item = usize>,
        wrap: TextWrap,
        cx: &mut Context<Self>,
    ) {
        for col in cols {
            if col >= self.doc.col_count() {
                continue;
            }
            let id = self.doc.col_id(col);
            if wrap == TextWrap::default() {
                self.col_wrap.remove(&id);
            } else {
                self.col_wrap.insert(id, wrap);
            }
        }
        self.invalidate_row_heights();
        cx.notify();
    }

    /// Forgets measured row heights after anything that changes how rows wrap (column widths, wrapping,
    /// zoom, edits). The grid measures the rows it draws again; structural edits shift display rows, so
    /// everything is dropped rather than tracked.
    pub(crate) fn invalidate_row_heights(&mut self) {
        if !self.row_heights.is_empty() {
            self.row_heights = Rc::default();
        }
    }

    pub(crate) fn col_width(&self, col: usize) -> f32 {
        match (self.col_x.get(col), self.col_x.get(col + 1)) {
            (Some(l), Some(r)) => r - l,
            _ => self.scale.width(Metrics::MIN_COL),
        }
    }

    pub(crate) fn set_col_width(&mut self, col: usize, width: f32) {
        if col >= self.doc.col_count() {
            return;
        }
        let base = (width / self.scale.zoom).clamp(Metrics::RESIZE_MIN, RESIZE_MAX);
        let id = self.doc.col_id(col);
        self.col_widths.insert(id, base);
        self.user_widths.insert(id);
        self.sync_columns();
        self.set_scroll(self.scroll_x, self.scroll_y);
    }

    /// Applies configured zoom while keeping content under `anchor` (or active cell / top-left) fixed.
    pub(crate) fn sync_zoom(&mut self, anchor: Option<Point<f32>>, cx: &App) {
        let zoom = Settings::get(cx).zoom;
        if zoom == self.scale.zoom {
            return;
        }
        let anchor = anchor.or_else(|| self.active_cell_anchor()).unwrap_or(point(0., 0.));
        let row = self.row_position(self.scroll_y + anchor.y as f64);
        let x = self.scroll_x + anchor.x;
        let old_x = self.col_x.clone();
        let old_zoom = self.scale.zoom;
        self.scale = Scale::new(zoom);
        // Measured heights are in pixels at the old zoom.
        self.invalidate_row_heights();
        self.sync_columns();
        let n = old_x.len() - 1;
        let new_x = if n == 0 {
            0.
        } else if x >= old_x[n] {
            self.col_x[n] + (x - old_x[n]) * zoom / old_zoom
        } else {
            let col = old_x.partition_point(|&left| left <= x).saturating_sub(1).min(n - 1);
            let frac = (x - old_x[col]) / (old_x[col + 1] - old_x[col]).max(1.);
            self.col_x[col] + frac * (self.col_x[col + 1] - self.col_x[col])
        };
        self.set_scroll(new_x - anchor.x, self.row_offset(row) - anchor.y as f64);
    }

    fn active_cell_anchor(&self) -> Option<Point<f32>> {
        let pos = self.selection.active();
        let x = self.col_x.get(pos.col)? - self.scroll_x;
        let y = (self.row_y(pos.row) - self.scroll_y) as f32;
        let visible = (0. ..self.body_size.width).contains(&x) && (0. ..self.body_size.height).contains(&y);
        visible.then(|| point(x, y))
    }

    pub(crate) fn zoom_by_wheel(&mut self, lines: f32, anchor: Point<f32>, cx: &mut Context<Self>) {
        if lines == 0. {
            return;
        }
        if self.zoom_wheel.signum() != lines.signum() {
            self.zoom_wheel = 0.;
        }
        self.zoom_wheel += lines;
        if self.zoom_wheel.abs() < 1. {
            return;
        }
        let current = Settings::get(cx).zoom;
        let zoom = if self.zoom_wheel > 0. { settings::zoom_in(current) } else { settings::zoom_out(current) };
        self.zoom_wheel = 0.;
        if zoom != current {
            Settings::update(cx, |s| s.zoom = zoom);
            self.sync_zoom(Some(anchor), cx);
            cx.notify();
        }
    }

    pub(crate) fn autofit_cols(&mut self, cols: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.doc.row_count();
        let first = self.row_at_y(self.scroll_y);
        let visible = first..(first + self.page_rows() as usize + 2).min(rows);
        let sample: Vec<usize> =
            (0..rows.min(AUTOFIT_SAMPLE_ROWS)).chain(visible.filter(|&r| r >= AUTOFIT_SAMPLE_ROWS)).collect();
        let font = palette::text_font(window, cx);
        let font_size = px(Metrics::FONT_SIZE);
        let measure = |text: &str, bold: bool, window: &mut Window| -> f32 {
            if text.is_empty() {
                return 0.;
            }
            let text = grid::display_text(text);
            let mut font = font.clone();
            if bold {
                font.weight = FontWeight::SEMIBOLD;
            }
            let run = TextRun {
                len: text.len(),
                font,
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(window.text_system().shape_line(text, font_size, &[run], None).width)
        };
        for col in cols.start.min(self.doc.col_count())..cols.end.min(self.doc.col_count()) {
            let mut widest = measure(&self.column_label(col), self.doc.has_header(), window);
            for &r in &sample {
                let value = self.doc.cell(r, col);
                // Each line of a multi-line value shows on its own line, so the widest line sets the width.
                for line in value.split(['\n', '\r']) {
                    widest = widest.max(measure(line, false, window));
                }
            }
            let width = (widest + 2. * Metrics::CELL_PAD + 4.).clamp(Metrics::MIN_COL, AUTOFIT_MAX);
            let id = self.doc.col_id(col);
            self.col_widths.insert(id, width);
            self.user_widths.insert(id);
        }
        self.sync_columns();
        self.set_scroll(self.scroll_x, self.scroll_y);
        cx.notify();
    }

    fn after_move(&mut self, dr: isize, dc: isize, extend: bool, cx: &mut Context<Self>) {
        if extend {
            // Scroll only along the moved axis when extending (avoids horizontal jump on full-row Shift+Down).
            let head = self.selection.head;
            if dr != 0 {
                self.reveal_row(head.row);
            }
            if dc != 0 {
                self.reveal_col(head.col);
            }
        } else {
            self.reveal(self.selection.active());
        }
        self.message = None;
        cx.notify();
    }

    fn move_by(&mut self, dr: isize, dc: isize, extend: bool, cx: &mut Context<Self>) {
        self.clear_extra_ranges();
        self.selection.move_by(dr, dc, extend, self.doc.bounds());
        self.after_move(dr, dc, extend, cx);
    }

    fn move_to_edge(&mut self, dr: isize, dc: isize, extend: bool, cx: &mut Context<Self>) {
        self.clear_extra_ranges();
        self.selection.move_to_edge(dr, dc, extend, self.doc.bounds());
        self.after_move(dr, dc, extend, cx);
    }

    pub(crate) fn select_cell(&mut self, pos: CellPos, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.goto = None;
        self.commit_edit(None, window, cx);
        self.clear_extra_ranges();
        self.selection.move_to(pos, extend, self.doc.bounds());
        self.reveal(self.selection.head);
        cx.notify();
    }

    pub(crate) fn select_rows_to(&mut self, row: usize, extend: bool, cx: &mut Context<Self>) {
        self.clear_extra_ranges();
        let b = self.doc.bounds();
        let row = row.min(b.rows.saturating_sub(1));
        if !extend {
            self.selection = Selection::at(CellPos::new(row, self.first_visible_col()));
        }
        self.selection.anchor.col = 0;
        self.selection.head = CellPos::new(row, b.cols.saturating_sub(1));
        cx.notify();
    }

    pub(crate) fn select_cols_to(&mut self, col: usize, extend: bool, cx: &mut Context<Self>) {
        self.clear_extra_ranges();
        let b = self.doc.bounds();
        let col = col.min(b.cols.saturating_sub(1));
        if !extend {
            self.selection = Selection::at(CellPos::new(self.first_visible_row(), col));
        }
        self.selection.anchor.row = 0;
        self.selection.head = CellPos::new(b.rows.saturating_sub(1), col);
        cx.notify();
    }

    pub(crate) fn selection_ranges(&self) -> impl Iterator<Item = CellRange> + '_ {
        std::iter::once(self.selection.range()).chain(self.extra_ranges.iter().copied())
    }

    pub(crate) fn clear_extra_ranges(&mut self) {
        if !self.extra_ranges.is_empty() {
            self.extra_ranges.clear();
            self.stats_cache = None;
        }
    }

    pub(crate) fn select_only(&mut self, pos: CellPos) {
        self.clear_extra_ranges();
        self.selection = Selection::at(pos);
    }

    pub(crate) fn select_all_cells(&mut self) {
        self.clear_extra_ranges();
        self.selection.select_all(self.doc.bounds());
    }

    pub(crate) fn toggle_selection(&mut self, pos: CellPos, target: ContextTarget, cx: &mut Context<Self>) {
        let mut clicked = Selection::at(pos);
        match target {
            ContextTarget::Rows => clicked.select_rows(self.doc.bounds()),
            ContextTarget::Cols => clicked.select_cols(self.doc.bounds()),
            ContextTarget::Cells => {}
        }
        disjoint_selection::toggle(&mut self.selection, &mut self.extra_ranges, clicked);
        self.stats_cache = None;
        cx.notify();
    }

    fn selected_cell_count(&self) -> usize {
        self.selection_ranges().map(|range| range.cell_count()).fold(0, usize::saturating_add)
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        if self.editing.is_none() && self.goto.is_none() {
            window.focus(&self.focus_handle, cx);
        }
    }

    /// Focuses `input` and re-checks on `window.defer` because closing a menu bar restores focus
    /// to the grid afterward; GPUI diffs focus on draw, so the transient blur does not close it.
    pub(crate) fn focus_input(
        &self,
        input: &Entity<InputState>,
        still_wanted: impl Fn(&CsvEditor) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = input.read(cx).focus_handle(cx);
        let input = input.clone();
        self.focus_with(
            handle,
            move |window, cx| input.update(cx, |s, cx| s.focus(window, cx)),
            still_wanted,
            window,
            cx,
        );
    }

    fn focus_textarea(
        &self,
        input: &Entity<TextareaState>,
        still_wanted: impl Fn(&CsvEditor) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = input.read(cx).focus_handle(cx);
        let input = input.clone();
        self.focus_with(
            handle,
            move |window, cx| input.update(cx, |s, cx| s.focus(window, cx)),
            still_wanted,
            window,
            cx,
        );
    }

    fn focus_with(
        &self,
        handle: FocusHandle,
        focus: impl Fn(&mut Window, &mut App) + 'static,
        still_wanted: impl Fn(&CsvEditor) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        focus(window, cx);
        let this = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let Some(this) = this.upgrade() else { return };
            if still_wanted(this.read(cx)) && !handle.is_focused(window) {
                focus(window, cx);
            }
        });
    }

    pub(crate) fn full_cols_selected(&self) -> bool {
        let r = self.selection.range();
        let b = self.doc.bounds();
        b.rows > 0 && b.cols > 0 && r.start.row == 0 && r.end.row + 1 >= b.rows
    }

    pub(crate) fn full_rows_selected(&self) -> bool {
        let r = self.selection.range();
        let b = self.doc.bounds();
        b.rows > 0 && b.cols > 0 && r.start.col == 0 && r.end.col + 1 >= b.cols
    }

    pub(crate) fn whole_columns_selected(&self) -> bool {
        self.selection_ranges().all(|range| range.row_count() == self.doc.row_count())
            && self.selection.range().col_count() < self.doc.col_count()
    }

    pub(crate) fn whole_rows_selected(&self) -> bool {
        self.full_rows_selected() && self.selection.range().row_count() < self.doc.row_count()
    }

    fn selected_rows(&self) -> Range<usize> {
        let r = self.selection.range();
        r.start.row..r.end.row + 1
    }

    fn selected_cols(&self) -> Range<usize> {
        let r = self.selection.range();
        r.start.col..r.end.col + 1
    }

    fn axis_ranges(&self, project: impl Fn(CellRange) -> Range<usize>) -> Vec<Range<usize>> {
        let mut ranges: Vec<_> = self.selection_ranges().map(project).collect();
        ranges.sort_unstable_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            if let Some(previous) = merged.last_mut()
                && range.start <= previous.end
            {
                previous.end = previous.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        merged
    }

    pub(crate) fn multiple_axes_selected(&self) -> (bool, bool) {
        let start = self.selection.range().start;
        let rows = self.selection_ranges().any(|range| range.start.row != start.row || range.end.row != start.row);
        let cols = self.selection_ranges().any(|range| range.start.col != start.col || range.end.col != start.col);
        (rows, cols)
    }

    pub(crate) fn has_multiple_ranges(&self) -> bool {
        !self.extra_ranges.is_empty()
    }

    /// The target being edited on the grid itself; a preview-bar edit leaves the cell's text showing.
    pub(crate) fn editing_target(&self) -> Option<EditTarget> {
        self.editing.as_ref().filter(|e| matches!(e.input, EditInput::Cell(_))).map(|e| e.target)
    }

    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    fn start_edit(
        &mut self,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TextareaState>> {
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return None;
        }
        let pos = self.selection.active();
        let select_all = initial.is_none();
        let value = initial.unwrap_or_else(|| self.doc.cell(pos.row, pos.col).into_owned());
        self.reveal(pos);
        self.begin_edit(EditTarget::Cell(pos), value, select_all, window, cx)
    }

    /// Returns `true` when `text` contains a line break or is wider than the single-line preview area.
    fn should_expand_preview(&self, text: &str, window: &mut Window, cx: &App) -> bool {
        if text.contains(['\n', '\r']) {
            return true;
        }
        if text.is_empty() {
            return false;
        }
        let frame_w = self.preview_frame_width.get();
        let available = if frame_w > 0. {
            (frame_w - 2. * Metrics::CELL_PAD - 2.).max(80.)
        } else {
            (self.body_size.width - NAME_BOX_WIDTH - PREVIEW_TOGGLE_WIDTH - 48.).max(80.)
        };
        let run = TextRun {
            len: text.len(),
            font: palette::text_font(window, cx),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped =
            window.text_system().shape_line(SharedString::from(text.to_string()), px(Metrics::FONT_SIZE), &[run], None);
        f32::from(shaped.width) > available
    }

    fn toggle_preview_expanded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_expanded = !self.preview_expanded;
        let expanded = self.preview_expanded;
        if let Some(CellEdit { input: EditInput::Preview(input), collapse_after, .. }) = self.editing.as_mut() {
            *collapse_after = false;
            input.update(cx, |state, cx| {
                state.set_soft_wrap(expanded, window, cx);
                if expanded {
                    state.set_auto_grow(PREVIEW_MIN_LINES, PREVIEW_MAX_LINES, cx);
                } else {
                    state.set_auto_grow(1, 1, cx);
                }
            });
        }
        cx.notify();
    }

    /// Edits the active cell in the preview bar, keeping single-line non-wrapping text collapsed
    /// and auto-expanding only for multi-line or wrapping values.
    pub(crate) fn edit_in_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return;
        }
        self.goto = None;
        let pos = self.selection.active();
        let value = self.doc.cell(pos.row, pos.col).into_owned();
        self.reveal(pos);
        self.begin_preview_edit(pos, value, window, cx);
    }

    /// Alt+Enter in the cell editor breaks the line at the caret (replacing any selection), as in a
    /// spreadsheet cell; header names stay on one line.
    fn break_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(CellEdit { target: EditTarget::Cell(_), input: EditInput::Cell(input), .. }) = &self.editing {
            input.update(cx, |state, cx| state.replace_text_in_range(None, "\n", window, cx));
        }
    }

    fn begin_preview_edit(&mut self, pos: CellPos, value: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        self.goto = None;
        let auto_expand = !self.preview_expanded && self.should_expand_preview(&value, window, cx);
        if auto_expand {
            self.preview_expanded = true;
        }
        let expanded = self.preview_expanded;
        let input = cx.new(|cx| {
            let mut state = if expanded {
                TextareaState::new(window, cx).soft_wrap(true).auto_grow(PREVIEW_MIN_LINES, PREVIEW_MAX_LINES)
            } else {
                TextareaState::new(window, cx).soft_wrap(false).auto_grow(1, 1)
            };
            // Start with the caret after the last character, as F2 does in a spreadsheet.
            let last_line = value.matches('\n').count() as u32;
            state.set_value(value, window, cx);
            state.set_cursor_position(Position::new(last_line, u32::MAX), window, cx);
            state
        });
        let editing_this = {
            let input = input.clone();
            move |ed: &CsvEditor| {
                ed.editing.as_ref().is_some_and(|e| matches!(&e.input, EditInput::Preview(i) if *i == input))
            }
        };
        self.focus_textarea(&input, editing_this, window, cx);
        let input_for_sub = input.clone();
        let subscription =
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Blur if window.is_window_active() => this.commit_edit(None, window, cx),
                InputEvent::Change => {
                    if !this.preview_expanded {
                        let current = input_for_sub.read(cx).value();
                        if this.should_expand_preview(current.as_ref(), window, cx) {
                            this.preview_expanded = true;
                            if let Some(edit) = this.editing.as_mut() {
                                edit.collapse_after = true;
                            }
                            input_for_sub.update(cx, |state, cx| {
                                state.set_soft_wrap(true, window, cx);
                                state.set_auto_grow(PREVIEW_MIN_LINES, PREVIEW_MAX_LINES, cx);
                            });
                        }
                    }
                    cx.notify();
                }
                _ => {}
            });
        self.editing = Some(CellEdit {
            target: EditTarget::Cell(pos),
            input: EditInput::Preview(input),
            collapse_after: auto_expand,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Opens inline Go To editing in the compact top-left coordinate box (Name Box).
    pub(crate) fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return;
        }
        self.commit_edit(None, window, cx);
        if let Some(goto) = &self.goto {
            let input = goto.input.clone();
            input.update(cx, |state, cx| state.select_all(window, cx));
            let editing_this = {
                let input = input.clone();
                move |ed: &CsvEditor| ed.goto.as_ref().is_some_and(|g| g.input == input)
            };
            self.focus_input(&input, editing_this, window, cx);
            cx.notify();
            return;
        }
        let initial = self.cell_ref(self.selection.active());
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state.select_all(window, cx);
            state
        });
        let editing_this = {
            let input = input.clone();
            move |ed: &CsvEditor| ed.goto.as_ref().is_some_and(|g| g.input == input)
        };
        self.focus_input(&input, editing_this, window, cx);
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Blur) && window.is_window_active() {
                this.cancel_goto(false, window, cx);
            }
        });
        self.goto = Some(GoToEdit { input, _subscription: subscription });
        cx.notify();
    }

    /// Parses `text`, jumps to the target cell/line, preserves the entered coordinate format,
    /// and sets a status message on invalid or out-of-range input. Returns `true` on success.
    pub(crate) fn jump_to_goto(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(target) = parse_goto(text) else {
            self.set_message(tr!("msg.goto_invalid"), cx);
            return false;
        };
        let row = match self.doc.row_of_line(target.line) {
            Some(row) => row,
            // Clamp header line (line 1) to the first data row.
            None if target.line >= 1
                && target.line <= 1 + self.doc.has_header() as usize
                && self.doc.row_count() > 0 =>
            {
                0
            }
            None => {
                let last = self.doc.line_of(self.doc.row_count().saturating_sub(1));
                self.set_message(tr!("msg.goto_out_of_range", line = target.line, last = last), cx);
                return false;
            }
        };
        let col_count = self.doc.col_count();
        let col = match target.col {
            Some(c) if c > col_count => {
                let column = grid::column_letter(c - 1);
                let last = grid::column_letter(col_count.saturating_sub(1));
                self.set_message(tr!("msg.goto_col_out_of_range", column = column, last = last), cx);
                return false;
            }
            Some(c) => c - 1,
            None => self.selection.active().col.min(col_count.saturating_sub(1)),
        };
        if let Some(fmt) = target.format {
            self.coord_format = fmt;
        }
        self.goto = None;
        self.message = None;
        self.select_only(CellPos::new(row, col));
        self.reveal(self.selection.active());
        cx.notify();
        true
    }

    fn confirm_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(goto) = &self.goto else { return };
        let text = goto.input.read(cx).value().to_string();
        if self.jump_to_goto(&text, cx) {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn cancel_goto(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.goto.take().is_some() {
            if refocus {
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn start_header_edit(&mut self, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.doc.has_header() || col >= self.doc.col_count() {
            self.set_message(tr!("msg.header_required"), cx);
            return;
        }
        self.commit_edit(None, window, cx);
        let value = self.doc.header_name(col).into_owned();
        self.reveal(CellPos::new(self.selection.active().row, col));
        self.begin_edit(EditTarget::Header(col), value, true, window, cx);
    }

    fn begin_edit(
        &mut self,
        target: EditTarget,
        value: String,
        select_all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TextareaState>> {
        if self.editing.is_some() {
            return None;
        }
        // Header names stay on one line; cells take as many as they have, wrapping in a wrapped column.
        // `render_cell_editor` sizes the box to the lines.
        let wrap = match target {
            EditTarget::Header(_) if value.contains(['\n', '\r']) => {
                self.set_message(tr!("msg.multiline_unsupported"), cx);
                return None;
            }
            EditTarget::Header(_) => false,
            EditTarget::Cell(pos) => self.text_wrap(pos.col) == TextWrap::Wrap,
        };
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).soft_wrap(wrap);
            let last_line = value.matches('\n').count() as u32;
            state.set_value(value, window, cx);
            if select_all {
                state.select_all(window, cx);
            } else {
                state.set_cursor_position(Position::new(last_line, u32::MAX), window, cx);
            }
            state
        });
        let editing_this = {
            let input = input.clone();
            move |ed: &CsvEditor| {
                ed.editing.as_ref().is_some_and(|e| matches!(&e.input, EditInput::Cell(i) if *i == input))
            }
        };
        self.focus_textarea(&input, editing_this, window, cx);
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            // Commit on in-window blur only; keep editing when switching apps.
            InputEvent::Blur if window.is_window_active() => this.commit_edit(None, window, cx),
            // Redraw so the input overlay resizes to fit the text.
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        self.editing = Some(CellEdit {
            target,
            input: EditInput::Cell(input.clone()),
            collapse_after: false,
            _subscription: subscription,
        });
        cx.notify();
        Some(input)
    }

    fn commit_edit(&mut self, then: Option<(isize, isize)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.take() else { return };
        if edit.collapse_after {
            self.preview_expanded = false;
        }
        let value = edit.input.value(cx).to_string();
        let before = self.selection.active();
        match edit.target {
            EditTarget::Cell(pos) => {
                if pos.row < self.doc.row_count()
                    && pos.col < self.doc.col_count()
                    && self.doc.cell(pos.row, pos.col) != value
                {
                    self.doc.edit(pos, |e| e.set_cells([(pos, value)]));
                    self.changed(cx);
                }
            }
            EditTarget::Header(col) => {
                if col < self.doc.col_count() && self.doc.header_name(col) != value {
                    self.doc.edit(before, |e| e.set_header_cells([(col, value)]));
                    self.changed(cx);
                }
            }
        }
        if let Some((dr, dc)) = then {
            self.clear_extra_ranges();
            self.selection.move_by(dr, dc, false, self.doc.bounds());
            self.reveal(self.selection.active());
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = self.editing.take() {
            if edit.collapse_after {
                self.preview_expanded = false;
            }
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(crate) fn edit_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_edit(None, window, cx);
    }

    pub fn finish_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goto = None;
        self.commit_edit(None, window, cx);
    }

    pub(crate) fn changed(&mut self, cx: &mut Context<Self>) {
        self.version += 1;
        // Edits change cell text and structural edits shift display rows.
        self.invalidate_row_heights();
        self.sync_columns();
        self.selection.clamp(self.doc.bounds());
        self.set_scroll(self.scroll_x, self.scroll_y);
        self.message = None;
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn clear_cells(&mut self, cx: &mut Context<Self>) {
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return;
        }
        if self.selected_cell_count() > BULK_LIMIT {
            self.set_message(tr!("msg.clear_too_large", limit = BULK_LIMIT), cx);
            return;
        }
        let before = self.selection.active();
        let ranges = self.selection_ranges().collect::<Vec<_>>();
        self.doc.edit(before, |e| {
            e.set_cells(ranges.iter().flat_map(|range| {
                range.rows().flat_map(|r| range.cols().map(move |c| (CellPos::new(r, c), String::new())))
            }));
        });
        self.changed(cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let range = self
            .selection_ranges()
            .reduce(|a, b| CellRange {
                start: CellPos::new(a.start.row.min(b.start.row), a.start.col.min(b.start.col)),
                end: CellPos::new(a.end.row.max(b.end.row), a.end.col.max(b.end.col)),
            })
            .expect("selection has a primary range");
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return false;
        }
        if range.cell_count() > BULK_LIMIT {
            self.set_message(tr!("msg.copy_too_large", limit = BULK_LIMIT), cx);
            return false;
        }
        let text = if self.has_multiple_ranges() {
            tsv::to_tsv_with_selection(&self.doc, range, |pos| self.selection_ranges().any(|r| r.contains(pos)))
        } else {
            tsv::to_tsv(&self.doc, range)
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_message(tr!("msg.copied", rows = range.row_count(), cols = range.col_count()), cx);
        true
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else { return };
        let data = tsv::parse_tsv(&text);
        if data.is_empty() || self.doc.col_count() == 0 {
            return;
        }
        let range = self.selection.range();
        let start = range.start;
        let single_value = data.len() == 1 && data[0].len() == 1;
        let before = self.selection.active();
        let col_count = self.doc.col_count();
        if single_value && (!range.is_single() || self.has_multiple_ranges()) {
            if self.selected_cell_count() > BULK_LIMIT {
                self.set_message(tr!("msg.paste_too_large", limit = BULK_LIMIT), cx);
                return;
            }
            let value = &data[0][0];
            let ranges = self.selection_ranges().collect::<Vec<_>>();
            self.doc.edit(before, |e| {
                e.set_cells(ranges.iter().flat_map(|range| {
                    range.rows().flat_map(|r| range.cols().map(move |c| (CellPos::new(r, c), value.clone())))
                }));
            });
            self.changed(cx);
            return;
        }
        if !self.require_contiguous_selection(cx) {
            return;
        }
        let width = data.iter().map(Vec::len).max().unwrap_or(0).min(col_count.saturating_sub(start.col));
        self.doc.edit(before, |e| {
            let need = start.row + data.len();
            let have = e.doc().row_count();
            if need > have {
                e.insert_rows(have, need - have);
            }
            e.set_cells(data.iter().enumerate().flat_map(|(dr, row)| {
                row.iter()
                    .take(width)
                    .enumerate()
                    .map(move |(dc, v)| (CellPos::new(start.row + dr, start.col + dc), v.clone()))
            }));
            e.set_cursor(start);
        });
        self.select_only(start);
        self.selection.head = CellPos::new(start.row + data.len() - 1, start.col + width.max(1) - 1);
        self.changed(cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(pos) = self.doc.undo() {
            self.select_only(pos);
            self.changed(cx);
            self.reveal(self.selection.active());
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(pos) = self.doc.redo() {
            self.select_only(pos);
            self.changed(cx);
            self.reveal(self.selection.active());
        }
    }

    fn can_restructure(&mut self, cx: &mut Context<Self>) -> bool {
        if self.doc.is_loading() {
            self.set_message(tr!("msg.restructure_while_loading"), cx);
            return false;
        }
        true
    }

    fn require_contiguous_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if self.has_multiple_ranges() {
            self.set_message(tr!("msg.contiguous_selection_required"), cx);
            return false;
        }
        true
    }

    fn insert_rows(&mut self, below: bool, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) || !self.require_contiguous_selection(cx) {
            return;
        }
        let rows = self.selected_rows();
        let count = rows.len();
        let at = if self.doc.row_count() == 0 {
            0
        } else if below {
            rows.end
        } else {
            rows.start
        };
        let col = self.selection.active().col;
        self.doc.edit(self.selection.active(), |e| {
            e.insert_rows(at, count);
            e.set_cursor(CellPos::new(at, col));
        });
        self.selection = Selection::at(CellPos::new(at, col));
        self.selection.head = CellPos::new(at + count - 1, col);
        self.changed(cx);
        self.reveal(self.selection.active());
    }

    fn delete_rows(&mut self, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) || self.doc.row_count() == 0 {
            return;
        }
        let rows = self.axis_ranges(|r| r.start.row..r.end.row + 1);
        let first = rows[0].start;
        let before = self.selection.active();
        self.doc.edit(before, |e| {
            for range in rows.into_iter().rev() {
                e.delete_rows(range.start, range.len());
            }
            e.set_cursor(CellPos::new(first, before.col));
        });
        self.select_only(CellPos::new(first, before.col));
        self.changed(cx);
    }

    fn insert_cols(&mut self, right: bool, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) || !self.require_contiguous_selection(cx) {
            return;
        }
        let cols = self.selected_cols();
        let count = cols.len();
        let at = if self.doc.col_count() == 0 {
            0
        } else if right {
            cols.end
        } else {
            cols.start
        };
        let row = self.selection.active().row;
        self.doc.edit(self.selection.active(), |e| {
            e.insert_cols(at, count);
            e.set_cursor(CellPos::new(row, at));
        });
        let b = self.doc.bounds();
        self.selection = Selection::at(CellPos::new(row.min(b.rows.saturating_sub(1)), at));
        self.selection.anchor = CellPos::new(0, at);
        self.selection.head = CellPos::new(b.rows.saturating_sub(1), at + count - 1);
        self.changed(cx);
        self.reveal(self.selection.active());
        if self.doc.has_header() {
            self.set_message(tr!("msg.name_new_column"), cx);
        }
    }

    fn delete_cols(&mut self, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) || self.doc.col_count() == 0 {
            return;
        }
        let cols = self.axis_ranges(|r| r.start.col..r.end.col + 1);
        let first = cols[0].start;
        let before = self.selection.active();
        self.doc.edit(before, |e| {
            for range in cols.into_iter().rev() {
                e.delete_cols(range.start, range.len());
            }
            e.set_cursor(CellPos::new(before.row, first));
        });
        self.select_only(CellPos::new(before.row, first));
        self.changed(cx);
    }

    fn move_rows(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) || self.doc.row_count() == 0 || !self.require_contiguous_selection(cx) {
            return;
        }
        let rows = self.selected_rows();
        let before = self.selection.active();
        let to = self.doc.edit(before, |e| {
            let to = e.move_rows(rows.start, rows.len(), delta);
            e.set_cursor(CellPos::new(before.row + to - rows.start, before.col));
            to
        });
        if to == rows.start {
            return;
        }
        let shift = |p: CellPos| CellPos::new(p.row + to - rows.start, p.col);
        self.selection.active = shift(self.selection.active);
        self.selection.anchor = shift(self.selection.anchor);
        self.selection.head = shift(self.selection.head);
        self.changed(cx);
        self.reveal_row(if delta < 0 { to } else { to + rows.len() - 1 });
    }

    fn move_cols(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) || self.doc.col_count() == 0 || !self.require_contiguous_selection(cx) {
            return;
        }
        let cols = self.selected_cols();
        let before = self.selection.active();
        let to = self.doc.edit(before, |e| {
            let to = e.move_cols(cols.start, cols.len(), delta);
            e.set_cursor(CellPos::new(before.row, before.col + to - cols.start));
            to
        });
        if to == cols.start {
            return;
        }
        let shift = |p: CellPos| CellPos::new(p.row, p.col + to - cols.start);
        self.selection.active = shift(self.selection.active);
        self.selection.anchor = shift(self.selection.anchor);
        self.selection.head = shift(self.selection.head);
        self.changed(cx);
        self.reveal_col(if delta < 0 { to } else { to + cols.len() - 1 });
    }

    pub(crate) fn drop_rows(&mut self, grab: usize, target: Option<usize>, cx: &mut Context<Self>) {
        let rows = self.selected_rows();
        match target {
            None => self.select_rows_to(grab, false, cx),
            Some(t) if t < rows.start => self.move_rows(t as isize - rows.start as isize, cx),
            Some(t) if t > rows.end => self.move_rows(t as isize - rows.end as isize, cx),
            Some(_) => {}
        }
    }

    pub(crate) fn drop_cols(&mut self, grab: usize, target: Option<usize>, cx: &mut Context<Self>) {
        let cols = self.selected_cols();
        match target {
            None => self.select_cols_to(grab, false, cx),
            Some(t) if t < cols.start => self.move_cols(t as isize - cols.start as isize, cx),
            Some(t) if t > cols.end => self.move_cols(t as isize - cols.end as isize, cx),
            Some(_) => {}
        }
    }

    fn toggle_header(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_editing(window, cx);
        self.clear_extra_ranges();
        let on = !self.doc.has_header();
        let before = self.selection;
        let before_rows = self.doc.row_count();
        let track = |p: CellPos| (p.row < before_rows).then(|| self.doc.row_id(p.row));
        let ids = (track(before.active), track(before.anchor), track(before.head));
        let after = self.doc.edit(before.active, |e| {
            e.set_header(on);
            let shifted = shift_selection_after_header_toggle(before, ids, on, e.doc());
            e.set_cursor(shifted.active);
            shifted
        });
        let delta_rows = after.active.row as isize - before.active.row as isize;
        self.selection = after;
        // Keep the same rows in view; row positions are taken before `changed` drops measured heights.
        let shifted_top = (self.scroll_y > 0. && delta_rows != 0)
            .then(|| (self.row_position(self.scroll_y) + delta_rows as f64).max(0.));
        self.changed(cx);
        if let Some(top) = shifted_top {
            self.set_scroll(self.scroll_x, self.row_offset(top));
        }
        self.reveal(self.selection.active());
        self.set_message(if on { tr!("msg.header_on") } else { tr!("msg.header_off") }, cx);
    }

    pub fn save(
        &mut self,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SaveError> {
        self.commit_edit(None, window, cx);
        let started = std::time::Instant::now();
        let had_undo = self.doc.can_undo();
        let had_history = had_undo || self.doc.can_redo();
        let delimiter = self.doc.dialect().delimiter;
        let col_ids: Vec<ColId> = (0..self.doc.col_count()).map(|c| self.doc.col_id(c)).collect();
        match &path {
            Some(path) => self.doc.save_as(path)?,
            None => self.doc.save(None)?,
        }
        let converted = self.doc.dialect().delimiter != delimiter;
        let reloaded = converted || (had_history && !self.doc.can_undo() && !self.doc.can_redo());
        if reloaded {
            self.clear_extra_ranges();
            let new_ids: Vec<ColId> = (0..self.doc.col_count()).map(|c| self.doc.col_id(c)).collect();
            self.col_widths = rekey_widths(&self.col_widths, &col_ids, new_ids.iter().copied());
            self.user_widths = rekey_ids(&self.user_widths, &col_ids, new_ids.into_iter());
            self.selection.clamp(self.doc.bounds());
        }
        self.disk_stamp = self.doc.path().and_then(DiskStamp::of);
        self.conflict = None;
        self.version += 1;
        self.sync_columns();
        let ms = format!("{:.0}", started.elapsed().as_secs_f64() * 1000.);
        let undo_lost = had_undo && !self.doc.can_undo();
        let message = if converted {
            let name = i18n::delimiter_name(self.doc.dialect().delimiter);
            if undo_lost {
                tr!("msg.saved_converted_undo_lost", delimiter = name, ms = ms)
            } else {
                tr!("msg.saved_converted", delimiter = name, ms = ms)
            }
        } else if undo_lost {
            tr!("msg.saved_undo_lost", ms = ms)
        } else {
            tr!("msg.saved", ms = ms)
        };
        self.set_message(message, cx);
        cx.emit(EditorEvent::Changed);
        Ok(())
    }

    pub fn relocalize(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        cx.notify();
    }

    fn register_actions(div: Div, cx: &mut Context<Self>) -> Div {
        macro_rules! mv {
            ($div:expr, $action:ty, $dr:expr, $dc:expr, $extend:expr) => {
                $div.on_action(cx.listener(|this, _: &$action, _, cx| this.move_by($dr, $dc, $extend, cx)))
            };
        }
        macro_rules! edge {
            ($div:expr, $action:ty, $dr:expr, $dc:expr, $extend:expr) => {
                $div.on_action(cx.listener(|this, _: &$action, _, cx| this.move_to_edge($dr, $dc, $extend, cx)))
            };
        }
        let div = mv!(div, MoveUp, -1, 0, false);
        let div = mv!(div, MoveDown, 1, 0, false);
        let div = mv!(div, MoveLeft, 0, -1, false);
        let div = mv!(div, MoveRight, 0, 1, false);
        let div = mv!(div, SelectUp, -1, 0, true);
        let div = mv!(div, SelectDown, 1, 0, true);
        let div = mv!(div, SelectLeft, 0, -1, true);
        let div = mv!(div, SelectRight, 0, 1, true);
        let div = edge!(div, MoveToEdgeUp, -1, 0, false);
        let div = edge!(div, MoveToEdgeDown, 1, 0, false);
        let div = edge!(div, MoveToEdgeLeft, 0, -1, false);
        let div = edge!(div, MoveToEdgeRight, 0, 1, false);
        let div = edge!(div, SelectToEdgeUp, -1, 0, true);
        let div = edge!(div, SelectToEdgeDown, 1, 0, true);
        let div = edge!(div, SelectToEdgeLeft, 0, -1, true);
        let div = edge!(div, SelectToEdgeRight, 0, 1, true);
        let div = edge!(div, MoveToRowStart, 0, -1, false);
        let div = edge!(div, MoveToStart, -1, -1, false);
        let div = edge!(div, MoveToEnd, 1, 1, false);
        div.on_action(cx.listener(|this, _: &PageUp, _, cx| this.move_by(-this.page_rows(), 0, false, cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.move_by(this.page_rows(), 0, false, cx)))
            .on_action(cx.listener(|this, _: &SelectPageUp, _, cx| this.move_by(-this.page_rows(), 0, true, cx)))
            .on_action(cx.listener(|this, _: &SelectPageDown, _, cx| this.move_by(this.page_rows(), 0, true, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.select_all_cells();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectRows, _, cx| {
                this.clear_extra_ranges();
                this.selection.select_rows(this.doc.bounds());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectColumns, _, cx| {
                this.clear_extra_ranges();
                this.selection.select_cols(this.doc.bounds());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &EditCell, window, cx| {
                this.start_edit(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &EditInPreview, window, cx| this.edit_in_preview(window, cx)))
            .on_action(cx.listener(|this, _: &ClearAndEdit, window, cx| {
                this.start_edit(Some(String::new()), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearCells, _, cx| this.clear_cells(cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                this.copy(cx);
            }))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                // TODO: Defer move until paste instead of immediate copy + clear.
                if this.copy(cx) {
                    this.clear_cells(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.redo(cx)))
            .on_action(cx.listener(|this, _: &InsertRowAbove, _, cx| this.insert_rows(false, cx)))
            .on_action(cx.listener(|this, _: &InsertRowBelow, _, cx| this.insert_rows(true, cx)))
            .on_action(cx.listener(|this, _: &DeleteRows, _, cx| this.delete_rows(cx)))
            .on_action(cx.listener(|this, _: &InsertColumnLeft, _, cx| this.insert_cols(false, cx)))
            .on_action(cx.listener(|this, _: &InsertColumnRight, _, cx| this.insert_cols(true, cx)))
            .on_action(cx.listener(|this, _: &DeleteColumns, _, cx| this.delete_cols(cx)))
            .on_action(cx.listener(|this, _: &MoveRowsUp, _, cx| this.move_rows(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveRowsDown, _, cx| this.move_rows(1, cx)))
            .on_action(cx.listener(|this, _: &MoveColumnsLeft, _, cx| this.move_cols(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveColumnsRight, _, cx| this.move_cols(1, cx)))
            .on_action(cx.listener(|this, action: &SetTextWrap, _, cx| {
                let cols: Vec<usize> = this.axis_ranges(|r| r.start.col..r.end.col + 1).into_iter().flatten().collect();
                this.set_text_wrap(cols, action.wrap, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleHeader, window, cx| this.toggle_header(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleCellPreview, window, cx| this.toggle_preview_expanded(window, cx)))
            .on_action(cx.listener(|this, _: &ConfirmNameBox, window, cx| this.confirm_goto(window, cx)))
            .on_action(cx.listener(|this, _: &CancelNameBox, window, cx| this.cancel_goto(true, window, cx)))
            .on_action(cx.listener(|this, _: &KeepMyChanges, _, cx| this.keep_my_changes(cx)))
            .on_action(cx.listener(|this, _: &CommitDown, window, cx| this.commit_edit(Some((1, 0)), window, cx)))
            .on_action(cx.listener(|this, _: &CommitUp, window, cx| this.commit_edit(Some((-1, 0)), window, cx)))
            .on_action(cx.listener(|this, _: &CommitRight, window, cx| this.commit_edit(Some((0, 1)), window, cx)))
            .on_action(cx.listener(|this, _: &CommitLeft, window, cx| this.commit_edit(Some((0, -1)), window, cx)))
            .on_action(cx.listener(|this, _: &CommitEdit, window, cx| this.commit_edit(None, window, cx)))
            .on_action(cx.listener(|this, _: &BreakLine, window, cx| this.break_line(window, cx)))
            .on_action(cx.listener(|this, _: &CancelEdit, window, cx| this.cancel_edit(window, cx)))
    }

    fn render_conflict(&self, palette: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let conflict = self.conflict?;
        let text = match conflict {
            Conflict::Changed(_) => tr!("banner.changed"),
            Conflict::Missing => tr!("banner.missing"),
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(palette.warning_bar)
                .border_b_1()
                .border_color(palette.border)
                .child(div().flex_1().child(text))
                .when(matches!(conflict, Conflict::Changed(_)), |d| {
                    d.child(
                        Button::new("conflict-reload")
                            .label(tr!("banner.reload"))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                })
                .child(
                    Button::new("conflict-keep")
                        .label(tr!("banner.keep"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.keep_my_changes(cx))),
                )
                .into_any_element(),
        )
    }

    fn render_preview(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let pos = self.selection.active();
        let has_cell = pos.row < self.doc.row_count() && pos.col < self.doc.col_count();
        let (cell_ref, text) = if has_cell {
            (self.cell_ref(pos), self.doc.cell(pos.row, pos.col).into_owned())
        } else {
            (String::new(), String::new())
        };
        let expanded = self.preview_expanded;
        let line_h = px(PREVIEW_LINE_HEIGHT);

        let goto_box = match self.goto.as_ref() {
            Some(goto) => div()
                .key_context(NAME_BOX)
                .flex_none()
                .w(px(NAME_BOX_WIDTH))
                .border_1()
                .border_color(palette.active_cell)
                .bg(palette.background)
                .rounded_sm()
                .py(px(PREVIEW_PAD_Y))
                .child(
                    Input::new(&goto.input)
                        .xsmall()
                        .appearance(false)
                        .bordered(false)
                        .w_full()
                        .h(line_h)
                        .px(px(6.))
                        .py_0()
                        .text_size(px(Metrics::FONT_SIZE))
                        .line_height(line_h),
                )
                .into_any_element(),
            None => {
                let tooltip_text: SharedString = tr!("preview.goto_tooltip").into();
                div()
                    .id("goto-box")
                    .flex_none()
                    .w(px(NAME_BOX_WIDTH))
                    // Reserve the 1px border transparently at rest so clicking into edit mode never jumps.
                    .border_1()
                    .border_color(transparent_black())
                    .rounded_sm()
                    .px(px(6.))
                    .py(px(PREVIEW_PAD_Y))
                    .line_height(line_h)
                    .truncate()
                    .text_color(palette.muted_foreground)
                    .when(has_cell, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.bg(palette.hover).text_color(palette.hover_foreground))
                            .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    window.prevent_default();
                                    this.open_goto(window, cx);
                                }),
                            )
                    })
                    .child(cell_ref)
                    .into_any_element()
            }
        };

        // Measure the preview text frame width so single-line click knows whether the text overflows.
        let measure_width = {
            let width_cell = self.preview_frame_width.clone();
            canvas(
                move |bounds, _, _| {
                    width_cell.set(f32::from(bounds.size.width));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };

        // Both the static text and the edit box sit in the same 1px-bordered frame so the text does
        // not jump when editing starts; the border only shows while editing. Text is inset like a
        // grid cell's: `CELL_PAD` at the sides, which for the textarea is its own 4px plus the frame's.
        let frame = div()
            .relative()
            .flex_1()
            .min_w_0()
            .border_1()
            .rounded_sm()
            .py(px(PREVIEW_PAD_Y))
            .line_height(line_h)
            .child(measure_width);
        let body = match self.editing.as_ref() {
            Some(CellEdit { input: EditInput::Preview(input), .. }) => frame
                .key_context(CELL_PREVIEW)
                .px(px(Metrics::CELL_PAD - XSMALL_INPUT_PX))
                .border_color(palette.active_cell)
                .bg(palette.background)
                .child(
                    Textarea::new(input)
                        .xsmall()
                        .appearance(false)
                        .bordered(false)
                        .text_size(px(Metrics::FONT_SIZE))
                        .line_height(line_h)
                        .when(!expanded, |t| t.h(line_h)),
                )
                .into_any_element(),
            _ => {
                let shown: SharedString = if expanded { text.into() } else { grid::display_text(&text) };
                frame
                    .id("cell-preview-text")
                    .px(px(Metrics::CELL_PAD))
                    .border_color(transparent_black())
                    .cursor_text()
                    .when(!expanded, |d| d.truncate())
                    // Keep a few lines of room even for a one-line value, so the expanded bar reads as an
                    // editing area rather than a stray blank strip.
                    .when(expanded, |d| {
                        let lines = |n: usize| line_h * n as f32;
                        d.min_h(lines(PREVIEW_MIN_LINES)).max_h(lines(PREVIEW_MAX_LINES)).overflow_y_scroll()
                    })
                    .when(has_cell, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                // Keep the workspace from taking focus on this click, which would blur the
                                // new edit box straight away.
                                window.prevent_default();
                                this.edit_in_preview(window, cx);
                            }),
                        )
                    })
                    .child(shown)
                    .into_any_element()
            }
        };

        let toggle_label = if expanded { tr!("preview.collapse") } else { tr!("preview.expand") };
        let toggle_btn = Button::new("cell-preview-toggle")
            .icon(if expanded { IconName::ChevronUp } else { IconName::ChevronDown })
            .small()
            .ghost()
            .tab_stop(false)
            .w(px(PREVIEW_TOGGLE_WIDTH))
            .accessibility_label(toggle_label.clone())
            .tooltip(toggle_label)
            .aria_expanded(expanded)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_preview_expanded(window, cx)));

        div()
            .id("cell-preview")
            .flex()
            .flex_none()
            .items_start()
            .gap_2()
            .px_3()
            .py(px(4.))
            .border_b_1()
            .border_color(palette.border)
            .bg(palette.background)
            .text_size(px(Metrics::FONT_SIZE))
            .child(goto_box)
            .child(body)
            .child(div().flex_none().mt(px(1.)).child(toggle_btn))
            .into_any_element()
    }

    fn render_cell_editor(&self, palette: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.editing.as_ref()?;
        let EditInput::Cell(input) = &edit.input else { return None };
        let s = self.scale;
        let gutter = s.gutter_width(&self.doc);
        // The first line sits in the cell's top band (`row_h`, or the header's height) where the grid draws
        // it; each further line adds `line_h`, growing the box over the rows below.
        let (col, top, band) = match edit.target {
            EditTarget::Cell(pos) => {
                (pos.col, (s.header_h as f64 + self.row_y(pos.row) - self.scroll_y) as f32, s.row_h)
            }
            EditTarget::Header(col) => (col, 0., s.header_h),
        };
        let left = gutter + self.col_x.get(col).copied().unwrap_or(0.) - self.scroll_x;
        let col_width = self.col_width(col);
        let wraps = matches!(edit.target, EditTarget::Cell(_)) && self.text_wrap(col) == TextWrap::Wrap;
        let value = input.read(cx).value();
        let font = palette::text_font(window, cx);
        let width = if wraps {
            // A wrapped column's editor keeps the column's width and wraps the way the cell does.
            col_width
        } else {
            let text_width = value
                .split('\n')
                .filter(|line| !line.is_empty())
                .map(|line| {
                    let run = TextRun {
                        len: line.len(),
                        font: font.clone(),
                        color: palette.foreground,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = SharedString::from(line.to_string());
                    f32::from(window.text_system().shape_line(line, px(s.font_size), &[run], None).width)
                })
                .fold(0., f32::max);
            let max_width = (gutter + self.body_size.width - left).max(col_width);
            (text_width + 2. * s.pad + 12. * s.zoom).max(col_width).min(max_width)
        };
        // Sized from the text on every render, so the box fits from the first frame and follows each line
        // break as it is typed; beyond the line cap the text scrolls inside it.
        let lines = match edit.target {
            EditTarget::Header(_) => 1,
            EditTarget::Cell(_) => {
                let wrap_width = wraps.then(|| px(col_width - 2. * s.pad));
                grid::cell_line_count(&value, wrap_width, px(s.font_size), &font, window)
            }
        };
        let height = band + (lines - 1) as f32 * s.line_h;
        let band_top = ((band - s.line_h) / 2.).max(0.);
        // Outset border so inner bounds match the cell and text stays aligned.
        let border = 2.;
        let editor = div()
            .key_context(CELL_EDITOR)
            // Prevent clicks inside the input from reaching the grid and committing the edit.
            .occlude()
            .absolute()
            // Positioned in the clip layer below, whose origin is `border` up and left of the grid pane.
            .left(px(left))
            .top(px(top))
            .w(px(width + 2. * border))
            .border(px(border))
            .border_color(palette.active_cell)
            .bg(palette.background)
            .shadow_md()
            .child(
                // One line is exactly the band tall. The xsmall size adds no vertical padding and
                // `XSMALL_INPUT_PX` at the sides, so the text lands where the grid draws it.
                Textarea::new(input)
                    .xsmall()
                    .appearance(false)
                    .bordered(false)
                    .w_full()
                    .h(px(height))
                    .pl(px((s.pad - XSMALL_INPUT_PX).max(0.)))
                    .pr(px((s.pad - XSMALL_INPUT_PX).max(0.)))
                    .pt(px(band_top))
                    .pb(px((band - s.line_h - band_top).max(0.)))
                    .text_size(px(s.font_size))
                    .line_height(px(s.line_h)),
            );
        // Clip to the grid pane grown by the border width, so the outset border stays whole and overlaps
        // the bar above when editing the header row, which sits on the pane's top edge.
        Some(
            div()
                .absolute()
                .top(px(-border))
                .left(px(-border))
                .right(px(-border))
                .bottom(px(-border))
                .overflow_hidden()
                .child(editor)
                .into_any_element(),
        )
    }

    fn render_grid(&self, palette: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.focus_handle.clone();
        let editor = cx.entity().downgrade();
        let grid = div()
            .id("grid")
            .key_context(GRID)
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .child(GridElement::new(cx.entity()))
            .context_menu(move |menu, window, cx| {
                // `context_target` is set by the grid's right-click handler right before the menu opens.
                let (target, has_header, (multiple_rows, multiple_cols), wrap) = editor
                    .upgrade()
                    .map(|ed| {
                        let ed = ed.read(cx);
                        let wrap = ed.text_wrap(ed.selection.active().col);
                        (ed.context_target, ed.doc.has_header(), ed.multiple_axes_selected(), wrap)
                    })
                    .unwrap_or_default();
                let menu = menu
                    .action_context(focus.clone())
                    .menu(tr!("menu.edit.cut"), Box::new(Cut))
                    .menu(tr!("menu.edit.copy"), Box::new(Copy))
                    .menu(tr!("menu.edit.paste"), Box::new(Paste))
                    .menu(tr!("menu.edit.clear"), Box::new(ClearCells))
                    .separator();
                match target {
                    ContextTarget::Cols => menu
                        .menu(tr!("menu.table.insert_column_left"), Box::new(InsertColumnLeft))
                        .menu(tr!("menu.table.insert_column_right"), Box::new(InsertColumnRight))
                        .menu(delete_columns_label(multiple_cols), Box::new(DeleteColumns))
                        .separator()
                        .menu(tr!("menu.table.move_columns_left"), Box::new(MoveColumnsLeft))
                        .menu(tr!("menu.table.move_columns_right"), Box::new(MoveColumnsRight))
                        .separator()
                        .submenu(tr!("context.text_wrap"), window, cx, {
                            let focus = focus.clone();
                            move |menu, _, _| {
                                // Checks the active column's mode, which the action sets on every selected column.
                                let item = |menu: PopupMenu, label: String, mode: TextWrap| {
                                    menu.menu_with_check(label, wrap == mode, Box::new(SetTextWrap { wrap: mode }))
                                };
                                let menu = menu.action_context(focus.clone());
                                let menu = item(menu, tr!("context.text_wrap.overflow"), TextWrap::Overflow);
                                let menu = item(menu, tr!("context.text_wrap.wrap"), TextWrap::Wrap);
                                item(menu, tr!("context.text_wrap.clip"), TextWrap::Clip)
                            }
                        }),
                    ContextTarget::Rows => menu
                        .menu(tr!("menu.table.insert_row_above"), Box::new(InsertRowAbove))
                        .menu(tr!("menu.table.insert_row_below"), Box::new(InsertRowBelow))
                        .menu(delete_rows_label(multiple_rows), Box::new(DeleteRows))
                        .separator()
                        .menu(tr!("menu.table.move_rows_up"), Box::new(MoveRowsUp))
                        .menu(tr!("menu.table.move_rows_down"), Box::new(MoveRowsDown)),
                    ContextTarget::Cells => menu
                        .menu(tr!("menu.table.insert_row_above"), Box::new(InsertRowAbove))
                        .menu(tr!("menu.table.insert_row_below"), Box::new(InsertRowBelow))
                        .menu(tr!("menu.table.insert_column_left"), Box::new(InsertColumnLeft))
                        .menu(tr!("menu.table.insert_column_right"), Box::new(InsertColumnRight))
                        .separator()
                        .menu(delete_rows_label(multiple_rows), Box::new(DeleteRows))
                        .menu(delete_columns_label(multiple_cols), Box::new(DeleteColumns))
                        .separator()
                        // Same label and check mark as View > Use First Row as Header.
                        .menu_with_check(tr!("menu.view.header_row"), has_header, Box::new(ToggleHeader)),
                }
            });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(grid)
            .children(self.render_cell_editor(palette, window, cx))
            .into_any_element()
    }
}

impl Render for CsvEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Sync shared zoom when an inactive tab becomes visible.
        self.sync_zoom(None, cx);
        let palette = Palette::of(cx);
        let root = div().key_context(EDITOR).size_full().flex().flex_col().bg(palette.background);
        let root = Self::register_actions(root, cx);
        root.children(self.render_conflict(&palette, cx))
            .child(self.render_preview(&palette, cx))
            .child(self.render_grid(&palette, window, cx))
    }
}

// Forward initial typing and IME composition during navigation into a newly opened cell editor.
impl EntityInputHandler for CsvEditor {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Forward keystrokes arriving before the newly opened input renders and takes focus.
        if let Some(goto) = self.goto.as_ref() {
            goto.input.update(cx, |state, cx| state.replace_text_in_range(None, text, window, cx));
            return;
        }
        if let Some(edit) = self.editing.as_ref() {
            match &edit.input {
                EditInput::Cell(input) => {
                    input.update(cx, |state, cx| state.replace_text_in_range(None, text, window, cx))
                }
                EditInput::Preview(input) => {
                    input.update(cx, |state, cx| state.replace_text_in_range(None, text, window, cx))
                }
            }
            return;
        }
        if text.chars().all(char::is_control) {
            return;
        }
        self.start_edit(Some(text.to_string()), window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(goto) = self.goto.as_ref() {
            goto.input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, new_text, new_selected_range, window, cx);
            });
            return;
        }
        let input = match self.editing.as_ref() {
            Some(CellEdit { input: EditInput::Cell(input), .. }) => Some(input.clone()),
            Some(CellEdit { input: EditInput::Preview(input), .. }) => {
                input.update(cx, |state, cx| {
                    state.replace_and_mark_text_in_range(None, new_text, new_selected_range, window, cx);
                });
                return;
            }
            None => self.start_edit(Some(String::new()), window, cx),
        };
        if let Some(input) = input {
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, new_text, new_selected_range, window, cx);
            });
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Anchor the IME candidate window to the active cell.
        let pos = self.selection.active();
        let s = self.scale;
        let x = s.gutter_width(&self.doc) + self.col_x.get(pos.col).copied().unwrap_or(0.) - self.scroll_x;
        let y = s.header_h as f64 + self.row_y(pos.row) - self.scroll_y;
        Some(Bounds::new(
            element_bounds.origin + point(px(x), px(y as f32)),
            size(px(self.col_width(pos.col)), px(s.row_h)),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// Rough width of `s` in narrow characters, counting a wide (CJK) one as two. Line breaks show as lines,
/// so a multi-line value is as wide as its widest line.
fn display_width(s: &str) -> usize {
    s.split(['\n', '\r'])
        .map(|line| line.chars().take(200).map(|c| if c.len_utf8() >= 3 { 2 } else { 1 }).sum())
        .max()
        .unwrap_or(0)
}

pub fn parse_number(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() || s.len() > 40 {
        return None;
    }
    let first = s.as_bytes()[0];
    if !(first.is_ascii_digit() || matches!(first, b'-' | b'+' | b'.')) {
        return None;
    }
    if s.contains(',') { s.replace(',', "").parse().ok() } else { s.parse().ok() }.filter(|v: &f64| v.is_finite())
}

/// Parses a Go To cell/line query into a `GoToTarget` containing the 1-based file line,
/// optional 1-based column, and detected display format (`None` for bare line numbers so
/// existing display format is preserved).
///
/// Accepts A1 cell references (`B2`, `b2`, `AA100`, `Ｂ２`), line numbers (`12`, `１２`),
/// `line:col` / `line,col` / `line col` pairs (`12:3`, `12,3`, `１２：３`), and `R12C3` / `r12c3`.
pub(crate) fn parse_goto(text: &str) -> Option<GoToTarget> {
    let normalized: String = text
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap_or(c),
            'Ａ'..='Ｚ' => char::from_u32(c as u32 - 'Ａ' as u32 + 'A' as u32).unwrap_or(c),
            'ａ'..='ｚ' => char::from_u32(c as u32 - 'ａ' as u32 + 'a' as u32).unwrap_or(c),
            '：' => ':',
            '，' | '、' => ',',
            '　' => ' ',
            c => c,
        })
        .collect();
    let s = normalized.trim();
    if s.is_empty() {
        return None;
    }

    // R1C1 syntax: `R12C3` / `r12c3` (note: `R12` without `C<n>` falls through to A1 column R, line 12).
    if let Some(rest) = s.strip_prefix(['R', 'r'])
        && let Some(c_pos) = rest.find(['C', 'c'])
    {
        let row_part = &rest[..c_pos];
        let col_part = &rest[c_pos + 1..];
        if !row_part.is_empty()
            && !col_part.is_empty()
            && row_part.bytes().all(|b| b.is_ascii_digit())
            && col_part.bytes().all(|b| b.is_ascii_digit())
        {
            let line: usize = row_part.parse().ok()?;
            let col: usize = col_part.parse().ok()?;
            return (line >= 1 && col >= 1).then_some(GoToTarget {
                line,
                col: Some(col),
                format: Some(CoordFormat::R1C1),
            });
        }
    }

    // A1 syntax: `<letters><digits>`, e.g. `B2`, `AA100`.
    let letter_end = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if letter_end > 0 {
        let letters = &s[..letter_end];
        let digits = &s[letter_end..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            let col = parse_col_letters(letters)?;
            let line: usize = digits.parse().ok()?;
            return (line >= 1).then_some(GoToTarget { line, col: Some(col), format: Some(CoordFormat::A1) });
        }
        return None;
    }

    // Numeric syntax: `12`, `12:3`, `12,3`, `12 3`.
    let mut parts = s.split([':', ',', ' ']).filter(|p| !p.is_empty());
    let line_str = parts.next()?;
    let col_str = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let line: usize = line_str.parse().ok()?;
    if line == 0 {
        return None;
    }
    let (col, format) = match col_str {
        Some(c) => {
            let c: usize = c.parse().ok()?;
            if c == 0 {
                return None;
            }
            let fmt =
                if s.contains(',') && !s.contains(':') { CoordFormat::LineCommaCol } else { CoordFormat::LineCol };
            (Some(c), Some(fmt))
        }
        None => (None, None),
    };
    Some(GoToTarget { line, col, format })
}

/// Width map for a document that reloaded from the file it wrote and so numbered its columns afresh in
/// display order: the old ids no longer name the same columns, so each width moves over by position and
/// widths of columns that are gone (deleted, or only reachable through the cleared undo) are dropped.
fn rekey_widths(
    widths: &HashMap<ColId, f32>,
    old_ids: &[ColId],
    new_ids: impl Iterator<Item = ColId>,
) -> HashMap<ColId, f32> {
    old_ids.iter().zip(new_ids).filter_map(|(old, new)| Some((new, *widths.get(old)?))).collect()
}

/// `rekey_widths` for a set of column ids.
fn rekey_ids(ids: &HashSet<ColId>, old_ids: &[ColId], new_ids: impl Iterator<Item = ColId>) -> HashSet<ColId> {
    old_ids.iter().zip(new_ids).filter(|(old, _)| ids.contains(old)).map(|(_, new)| new).collect()
}

/// The column settings to remember: `remembered` updated with the `present` columns' settings, given
/// left to right. Same-keyed present columns share one entry, taken from the leftmost; keys still
/// `pending` (restored but not applied yet) keep their saved entry; entries left at the defaults go.
fn merge_column_views(
    remembered: &[ColumnView],
    pending: &[ColumnView],
    present: impl IntoIterator<Item = ColumnView>,
) -> Vec<ColumnView> {
    let mut views = remembered.to_vec();
    let mut seen = HashSet::new();
    for view in present {
        if !seen.insert(view.key.clone()) || pending.iter().any(|p| p.key == view.key) {
            continue;
        }
        match views.iter_mut().find(|v| v.key == view.key) {
            Some(existing) => *existing = view,
            None => views.push(view),
        }
    }
    views.retain(|view| !view.is_empty());
    views
}

/// Column position at offset `x` in the column edges `col_x`: the column's index plus the fraction of
/// its width left of `x`.
fn col_position(col_x: &[f32], x: f32) -> f64 {
    let n = col_x.len().saturating_sub(1);
    if n == 0 {
        return 0.;
    }
    let col = col_x.partition_point(|&left| left <= x).saturating_sub(1).min(n - 1);
    let width = (col_x[col + 1] - col_x[col]) as f64;
    let frac = if width > 0. { ((x - col_x[col]) as f64 / width).clamp(0., 1.) } else { 0. };
    col as f64 + frac
}

/// Inverse of `col_position`, clamped to the columns in `col_x`.
fn col_offset(col_x: &[f32], pos: f64) -> f32 {
    let n = col_x.len().saturating_sub(1);
    if n == 0 {
        return 0.;
    }
    let pos = if pos.is_finite() { pos.max(0.) } else { 0. };
    let col = (pos as usize).min(n - 1);
    let frac = (pos - col as f64).min(1.) as f32;
    col_x[col] + frac * (col_x[col + 1] - col_x[col])
}

/// Whether enough of `rows` are indexed to place the cursor on `cursor_row` and scroll `visible` rows
/// down from `top_row` without the not-yet-indexed end of the file clamping it.
fn rows_ready(rows: usize, loading: bool, cursor_row: usize, top_row: f64, visible: usize) -> bool {
    !loading || rows > cursor_row.max((top_row.ceil() as usize).saturating_add(visible))
}

fn parse_col_letters(s: &str) -> Option<usize> {
    let mut acc: usize = 0;
    for b in s.bytes() {
        let digit = (b.to_ascii_uppercase().checked_sub(b'A')?) as usize + 1;
        acc = acc.checked_mul(26)?.checked_add(digit)?;
    }
    (acc >= 1).then_some(acc)
}

fn shift_pos_after_header_toggle(pos: CellPos, id: Option<RowId>, on: bool, doc: &Document) -> CellPos {
    let rows = doc.row_count();
    let Some(id) = id else {
        return CellPos::new(pos.row.min(rows.saturating_sub(1)), pos.col);
    };
    let row = if on {
        if id == RowId::Orig(0) {
            pos.row.min(rows.saturating_sub(1))
        } else if pos.row > 0 && pos.row - 1 < rows && doc.row_id(pos.row - 1) == id {
            pos.row - 1
        } else {
            pos.row.min(rows.saturating_sub(1))
        }
    } else if pos.row + 1 < rows && doc.row_id(pos.row + 1) == id {
        pos.row + 1
    } else {
        pos.row.min(rows.saturating_sub(1))
    };
    CellPos::new(row, pos.col)
}

fn shift_selection_after_header_toggle(
    selection: Selection,
    ids: (Option<RowId>, Option<RowId>, Option<RowId>),
    on: bool,
    doc: &Document,
) -> Selection {
    Selection {
        active: shift_pos_after_header_toggle(selection.active, ids.0, on, doc),
        anchor: shift_pos_after_header_toggle(selection.anchor, ids.1, on, doc),
        head: shift_pos_after_header_toggle(selection.head, ids.2, on, doc),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use fastcsv_core::{CellPos, ColId, Dialect, Document, Selection};

    use super::{
        CoordFormat, GoToTarget, col_offset, col_position, merge_column_views, parse_goto, rekey_ids, rekey_widths,
        rows_ready, shift_selection_after_header_toggle,
    };
    use crate::{
        file_state::{ColumnKey, ColumnView, TextWrap},
        grid::column_letter,
    };

    fn named(name: &str, width: Option<f32>, wrap: TextWrap) -> ColumnView {
        ColumnView { key: ColumnKey::Name(name.into()), width, wrap }
    }

    #[test]
    fn column_settings_merge_by_key() {
        let by_index = ColumnView { key: ColumnKey::Index(0), width: Some(90.), wrap: TextWrap::Clip };
        let remembered =
            [named("a", None, TextWrap::Wrap), named("gone", Some(70.), TextWrap::Overflow), by_index.clone()];
        let present = [
            // Reset to the defaults, so its saved entry goes.
            named("a", None, TextWrap::Overflow),
            named("b", Some(120.), TextWrap::Wrap),
            // A later column with the same name does not override the first.
            named("b", None, TextWrap::Clip),
            named("plain", None, TextWrap::Overflow),
        ];
        assert_eq!(
            merge_column_views(&remembered, &[], present),
            vec![named("gone", Some(70.), TextWrap::Overflow), by_index, named("b", Some(120.), TextWrap::Wrap)]
        );
    }

    #[test]
    fn pending_column_settings_are_kept_until_applied() {
        let saved = named("a", Some(80.), TextWrap::Wrap);
        let present = [named("a", None, TextWrap::Overflow)];
        assert_eq!(
            merge_column_views(std::slice::from_ref(&saved), std::slice::from_ref(&saved), present),
            vec![saved]
        );
    }

    fn target(line: usize, col: Option<usize>, format: Option<CoordFormat>) -> Option<GoToTarget> {
        Some(GoToTarget { line, col, format })
    }

    #[test]
    fn goto_cell_refs() {
        assert_eq!(parse_goto("A1"), target(1, Some(1), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("B2"), target(2, Some(2), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("b2"), target(2, Some(2), Some(CoordFormat::A1)));
        assert_eq!(parse_goto(" AA100 "), target(100, Some(27), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("ZZ702"), target(702, Some(702), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("AAA1"), target(1, Some(703), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("Ｂ２"), target(2, Some(2), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("ａａ１００"), target(100, Some(27), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("R12"), target(12, Some(18), Some(CoordFormat::A1)));
        assert_eq!(parse_goto("RC1"), target(1, Some(471), Some(CoordFormat::A1)));
    }

    #[test]
    fn goto_line_and_col_numbers() {
        assert_eq!(parse_goto("12"), target(12, None, None));
        assert_eq!(parse_goto("１２"), target(12, None, None));
        assert_eq!(parse_goto(" 12:3 "), target(12, Some(3), Some(CoordFormat::LineCol)));
        assert_eq!(parse_goto("12,3"), target(12, Some(3), Some(CoordFormat::LineCommaCol)));
        assert_eq!(parse_goto("12 3"), target(12, Some(3), Some(CoordFormat::LineCol)));
        assert_eq!(parse_goto("１２：３"), target(12, Some(3), Some(CoordFormat::LineCol)));
        assert_eq!(parse_goto("１２、３"), target(12, Some(3), Some(CoordFormat::LineCommaCol)));
        assert_eq!(parse_goto("１２，３"), target(12, Some(3), Some(CoordFormat::LineCommaCol)));
        assert_eq!(parse_goto("　１２　３　"), target(12, Some(3), Some(CoordFormat::LineCol)));
    }

    #[test]
    fn goto_r1c1() {
        assert_eq!(parse_goto("R12C3"), target(12, Some(3), Some(CoordFormat::R1C1)));
        assert_eq!(parse_goto("r12c3"), target(12, Some(3), Some(CoordFormat::R1C1)));
        assert_eq!(parse_goto("Ｒ１２Ｃ３"), target(12, Some(3), Some(CoordFormat::R1C1)));
        assert_eq!(parse_goto("ｒ１ｃ１"), target(1, Some(1), Some(CoordFormat::R1C1)));
    }

    #[test]
    fn goto_preserves_entered_format() {
        let mut fmt = CoordFormat::default();
        assert_eq!(fmt.format(2, 1), "B2");

        // Entering `12:3` keeps `12:3` (not `C12`) and carries over to subsequent cells.
        let t = parse_goto("12:3").unwrap();
        if let Some(f) = t.format {
            fmt = f;
        }
        assert_eq!(fmt.format(t.line, t.col.unwrap() - 1), "12:3");
        assert_eq!(fmt.format(13, 3), "13:4");

        // Bare line number `5` keeps the current format (`LineCol`).
        let bare = parse_goto("5").unwrap();
        assert_eq!(bare.format, None);
        assert_eq!(fmt.format(bare.line, 2), "5:3");

        // Entering `12,3` switches to `LineCommaCol`.
        let t = parse_goto("12,3").unwrap();
        fmt = t.format.unwrap();
        assert_eq!(fmt.format(t.line, t.col.unwrap() - 1), "12,3");

        // Entering `R12C3` switches to `R1C1`.
        let t = parse_goto("R12C3").unwrap();
        fmt = t.format.unwrap();
        assert_eq!(fmt.format(t.line, t.col.unwrap() - 1), "R12C3");

        // Entering `E12` switches back to `A1`.
        let t = parse_goto("E12").unwrap();
        fmt = t.format.unwrap();
        assert_eq!(fmt.format(t.line, t.col.unwrap() - 1), "E12");
    }

    #[test]
    fn goto_invalid() {
        assert_eq!(parse_goto(""), None);
        assert_eq!(parse_goto("   "), None);
        assert_eq!(parse_goto("abc"), None);
        assert_eq!(parse_goto("12:x"), None);
        assert_eq!(parse_goto("12:3:4"), None);
        assert_eq!(parse_goto("12B"), None);
        assert_eq!(parse_goto("0"), None);
        assert_eq!(parse_goto("0:1"), None);
        assert_eq!(parse_goto("12:0"), None);
        assert_eq!(parse_goto("A0"), None);
        assert_eq!(parse_goto("R0C1"), None);
        assert_eq!(parse_goto("R1C0"), None);
        assert_eq!(parse_goto("R1C"), None);
        assert_eq!(parse_goto("R1Cx"), None);
        assert_eq!(parse_goto("AAAAAAAAAAAAAAAAAAAA1"), None);
        assert_eq!(parse_goto("99999999999999999999999999"), None);
    }

    #[test]
    fn goto_roundtrips_column_letter() {
        for c in 0..1000 {
            let coord = format!("{}{}", column_letter(c), c + 1);
            assert_eq!(parse_goto(&coord), target(c + 1, Some(c + 1), Some(CoordFormat::A1)));
        }
    }

    #[test]
    fn widths_follow_their_columns_by_position_after_a_reload() {
        use ColId::{New, Orig};
        // Before the save the columns showed as C, an inserted one, A; New(1) was inserted then deleted.
        let widths = HashMap::from([(Orig(0), 10.), (Orig(1), 20.), (Orig(2), 30.), (New(0), 50.), (New(1), 70.)]);
        let rekeyed = rekey_widths(&widths, &[Orig(2), New(0), Orig(0)], (0..3).map(Orig));
        assert_eq!(rekeyed, HashMap::from([(Orig(0), 30.), (Orig(1), 50.), (Orig(2), 10.)]));
    }

    #[test]
    fn user_set_columns_follow_their_columns_after_a_reload() {
        use ColId::{New, Orig};
        let ids = HashSet::from([Orig(0), New(0), New(1)]);
        let rekeyed = rekey_ids(&ids, &[Orig(2), New(0), Orig(0)], (0..3).map(Orig));
        assert_eq!(rekeyed, HashSet::from([Orig(1), Orig(2)]));
    }

    #[test]
    fn column_position_of_scroll_offset() {
        let col_x = [0., 100., 250., 300.];
        assert_eq!(col_position(&col_x, 0.), 0.);
        assert_eq!(col_position(&col_x, 50.), 0.5);
        assert_eq!(col_position(&col_x, 100.), 1.);
        assert_eq!(col_position(&col_x, 175.), 1.5);
        assert_eq!(col_position(&col_x, 260.), 2.2);
        assert_eq!(col_position(&col_x, 300.), 3.);
        assert_eq!(col_position(&col_x, 900.), 3.);
        assert_eq!(col_position(&col_x, -5.), 0.);
        assert_eq!(col_position(&[0.], 40.), 0.);
        assert_eq!(col_position(&[], 40.), 0.);
    }

    #[test]
    fn scroll_offset_of_column_position() {
        let col_x = [0., 100., 250., 300.];
        assert_eq!(col_offset(&col_x, 0.), 0.);
        assert_eq!(col_offset(&col_x, 0.5), 50.);
        assert_eq!(col_offset(&col_x, 1.), 100.);
        assert_eq!(col_offset(&col_x, 1.5), 175.);
        assert_eq!(col_offset(&col_x, 2.5), 275.);
        assert_eq!(col_offset(&col_x, 3.), 300.);
        // Columns that are gone clamp to the right edge; nonsense clamps to the left.
        assert_eq!(col_offset(&col_x, 7.25), 300.);
        assert_eq!(col_offset(&col_x, -1.), 0.);
        assert_eq!(col_offset(&col_x, f64::NAN), 0.);
        assert_eq!(col_offset(&col_x, f64::INFINITY), 0.);
        assert_eq!(col_offset(&[0.], 2.5), 0.);
        assert_eq!(col_offset(&[], 2.5), 0.);
        for x in [0., 37., 100., 199., 250., 299., 300.] {
            assert!((col_offset(&col_x, col_position(&col_x, x)) - x).abs() < 1e-3, "x = {x}");
        }
    }

    #[test]
    fn restore_waits_for_enough_rows() {
        // Done indexing: always ready, even past the end (the cursor and scroll are clamped).
        assert!(rows_ready(0, false, 50, 1e9, 20));
        // The cursor row must exist.
        assert!(!rows_ready(100, true, 100, 0., 20));
        assert!(rows_ready(101, true, 100, 0., 20));
        // So must a full viewport below the (rounded up) top row.
        assert!(!rows_ready(70, true, 0, 50., 20));
        assert!(rows_ready(71, true, 0, 50., 20));
        assert!(!rows_ready(71, true, 0, 50.5, 20));
        assert!(rows_ready(72, true, 0, 50.5, 20));
        assert!(!rows_ready(usize::MAX - 1, true, 0, 1e30, 20));
        assert!(rows_ready(1, true, 0, 0., 0));
        assert!(!rows_ready(0, true, 0, 0., 0));
    }

    fn toggle_doc_selection(doc: &mut Document, selection: Selection) -> Selection {
        let on = !doc.has_header();
        let before_rows = doc.row_count();
        let track = |p: CellPos| (p.row < before_rows).then(|| doc.row_id(p.row));
        let ids = (track(selection.active), track(selection.anchor), track(selection.head));
        doc.edit(selection.active, |e| {
            e.set_header(on);
            let shifted = shift_selection_after_header_toggle(selection, ids, on, e.doc());
            e.set_cursor(shifted.active);
            shifted
        })
    }

    #[test]
    fn header_toggle_keeps_selection_on_the_same_data_rows() {
        let dialect = Some(Dialect { has_header: false, ..Default::default() });
        let mut doc = Document::from_bytes(b"name,age\nalice,10\nbob,20\ncarol,30\n".to_vec(), dialect.clone());

        // OFF -> ON: cursor on row 2 ("bob") moves to row 1 ("bob"), and range shifts up by 1.
        let before = Selection { active: CellPos::new(2, 0), anchor: CellPos::new(1, 0), head: CellPos::new(3, 1) };
        let after = toggle_doc_selection(&mut doc, before);
        assert_eq!(
            after,
            Selection { active: CellPos::new(1, 0), anchor: CellPos::new(0, 0), head: CellPos::new(2, 1) }
        );
        assert_eq!(doc.cell(after.active.row, after.active.col), "bob");

        // Undo / redo keeps the cursor on "bob".
        assert_eq!(doc.undo(), Some(before.active));
        assert_eq!(doc.cell(before.active.row, before.active.col), "bob");
        assert_eq!(doc.redo(), Some(after.active));
        assert_eq!(doc.cell(after.active.row, after.active.col), "bob");

        // ON -> OFF: row 1 ("bob") moves back to row 2, row 0 ("alice") to row 1, range shifts down by 1.
        let back = toggle_doc_selection(&mut doc, after);
        assert_eq!(back, before);
        let mut doc_on = Document::from_bytes(
            b"name,age\nalice,10\nbob,20\n".to_vec(),
            Some(Dialect { has_header: true, ..Default::default() }),
        );
        let at_first = toggle_doc_selection(&mut doc_on, Selection::at(CellPos::new(0, 0)));
        assert_eq!(at_first, Selection::at(CellPos::new(1, 0)));
        assert_eq!(doc_on.cell(at_first.active.row, 0), "alice");

        // Cursor on row 0 (promoted to header on OFF -> ON) clamps safely to row 0 ("alice").
        let mut doc2 = Document::from_bytes(b"name,age\nalice,10\nbob,20\n".to_vec(), dialect);
        let on_promoted = toggle_doc_selection(&mut doc2, Selection::at(CellPos::new(0, 1)));
        assert_eq!(on_promoted, Selection::at(CellPos::new(0, 1)));
        assert_eq!(doc2.cell(0, 1), "10");
    }

    #[test]
    fn header_toggle_tracks_moved_row_zero_and_single_row_documents() {
        let dialect = Some(Dialect { has_header: false, ..Default::default() });
        let mut doc = Document::from_bytes(b"h\na\nb\nc\n".to_vec(), dialect.clone());
        // Move Orig(0) ("h") from row 0 down to row 2: order is ["a", "b", "h", "c"].
        doc.edit(CellPos::default(), |e| {
            e.move_rows(0, 1, 2);
        });
        // Row 0 ("a") is before Orig(0) so it stays at row 0; row 3 ("c") is after Orig(0) so it shifts to row 2.
        let sel = Selection { active: CellPos::new(3, 0), anchor: CellPos::new(0, 0), head: CellPos::new(3, 0) };
        let after = toggle_doc_selection(&mut doc, sel);
        assert_eq!(
            after,
            Selection { active: CellPos::new(2, 0), anchor: CellPos::new(0, 0), head: CellPos::new(2, 0) }
        );
        assert_eq!(doc.cell(after.anchor.row, 0), "a");
        assert_eq!(doc.cell(after.active.row, 0), "c");

        // 1-row document: OFF -> ON (1 row -> 0 rows) and ON -> OFF (0 rows -> 1 row) clamp cleanly to row 0.
        let mut one_row = Document::from_bytes(b"name,age\n".to_vec(), dialect);
        let empty = toggle_doc_selection(&mut one_row, Selection::at(CellPos::new(0, 1)));
        assert_eq!(empty, Selection::at(CellPos::new(0, 1)));
        assert_eq!(one_row.row_count(), 0);
        let restored = toggle_doc_selection(&mut one_row, empty);
        assert_eq!(restored, Selection::at(CellPos::new(0, 1)));
        assert_eq!(one_row.row_count(), 1);
    }
}
