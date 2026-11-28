use std::{
    cell::Cell,
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime},
};

use fastcsv_core::{CellPos, CellRange, ColId, Document, SaveError, Selection, tsv};
use gpui_kit::{
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState, Position, Textarea, TextareaState},
        menu::ContextMenuExt as _,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    actions::*,
    grid::{self, GridElement, Metrics, Scale},
    i18n,
    palette::{self, Palette},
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
    Cell(Entity<InputState>),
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
        offset: f32,
        pos: f32,
        target: Option<usize>,
    },
    MoveCols {
        grab: usize,
        start: f32,
        offset: f32,
        pos: f32,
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
    pub(crate) scroll_x: f32,
    /// Stored as `f64` because `f32` loses precision at 10M rows * 24px.
    pub(crate) scroll_y: f64,
    pub(crate) scale: Scale,
    zoom_wheel: f32,
    /// Unscaled (100% zoom) widths keyed by `ColId` so widths survive structural edits and undo.
    col_widths: HashMap<ColId, f32>,
    /// Scaled column left-edge prefix sums (`len == col_count + 1`).
    pub(crate) col_x: Rc<[f32]>,
    pub(crate) body_size: Size<f32>,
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
            scroll_x: 0.,
            scroll_y: 0.,
            scale: Scale::new(Settings::get(cx).zoom),
            zoom_wheel: 0.,
            col_widths: HashMap::new(),
            col_x: Rc::from([0.0f32]),
            body_size: size(800., 600.),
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
        self.disk_stamp = stamp;
        self.conflict = None;
        self._load_task = None;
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
            cells: range.cell_count(),
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            ..Default::default()
        };
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            stats.cells = 0;
        } else if stats.cells > STATS_LIMIT {
            stats.truncated = true;
        } else {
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
        self.doc.row_count() as f64 * self.scale.row_h as f64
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
        ((self.body_size.height / self.scale.row_h) as isize - 1).max(1)
    }

    pub(crate) fn reveal(&mut self, pos: CellPos) {
        self.reveal_row(pos.row);
        self.reveal_col(pos.col);
    }

    fn reveal_row(&mut self, row: usize) {
        let row_h = self.scale.row_h as f64;
        let top = row as f64 * row_h;
        let mut y = self.scroll_y;
        if top < y {
            y = top;
        } else if top + row_h > y + self.body_size.height as f64 {
            y = top + row_h - self.body_size.height as f64;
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

    fn first_visible_row(&self) -> usize {
        let row = (self.scroll_y / self.scale.row_h as f64 - 0.5).ceil().max(0.) as usize;
        row.min(self.doc.row_count().saturating_sub(1))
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
        let base = (width / self.scale.zoom).clamp(Metrics::RESIZE_MIN, 4000.);
        self.col_widths.insert(self.doc.col_id(col), base);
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
        let row = (self.scroll_y + anchor.y as f64) / self.scale.row_h as f64;
        let x = self.scroll_x + anchor.x;
        let old_x = self.col_x.clone();
        let old_zoom = self.scale.zoom;
        self.scale = Scale::new(zoom);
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
        self.set_scroll(new_x - anchor.x, row * self.scale.row_h as f64 - anchor.y as f64);
    }

    fn active_cell_anchor(&self) -> Option<Point<f32>> {
        let pos = self.selection.active();
        let x = self.col_x.get(pos.col)? - self.scroll_x;
        let y = (pos.row as f64 * self.scale.row_h as f64 - self.scroll_y) as f32;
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
        let first = (self.scroll_y / self.scale.row_h as f64) as usize;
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
                widest = widest.max(measure(&value, false, window));
            }
            let width = (widest + 2. * Metrics::CELL_PAD + 4.).clamp(Metrics::MIN_COL, AUTOFIT_MAX);
            self.col_widths.insert(self.doc.col_id(col), width);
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
        self.selection.move_by(dr, dc, extend, self.doc.bounds());
        self.after_move(dr, dc, extend, cx);
    }

    fn move_to_edge(&mut self, dr: isize, dc: isize, extend: bool, cx: &mut Context<Self>) {
        self.selection.move_to_edge(dr, dc, extend, self.doc.bounds());
        self.after_move(dr, dc, extend, cx);
    }

    pub(crate) fn select_cell(&mut self, pos: CellPos, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.goto = None;
        self.commit_edit(None, window, cx);
        self.selection.move_to(pos, extend, self.doc.bounds());
        self.reveal(self.selection.head);
        cx.notify();
    }

    pub(crate) fn select_rows_to(&mut self, row: usize, extend: bool, cx: &mut Context<Self>) {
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
        let b = self.doc.bounds();
        let col = col.min(b.cols.saturating_sub(1));
        if !extend {
            self.selection = Selection::at(CellPos::new(self.first_visible_row(), col));
        }
        self.selection.anchor.row = 0;
        self.selection.head = CellPos::new(b.rows.saturating_sub(1), col);
        cx.notify();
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
        self.full_cols_selected() && self.selection.range().col_count() < self.doc.col_count()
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
    ) -> Option<Entity<InputState>> {
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return None;
        }
        let pos = self.selection.active();
        let select_all = initial.is_none();
        let value = initial.unwrap_or_else(|| self.doc.cell(pos.row, pos.col).into_owned());
        self.reveal(pos);
        if value.contains(['\n', '\r']) {
            // The one-line cell editor cannot hold line breaks; edit these in the preview bar instead.
            self.begin_preview_edit(pos, value, window, cx);
            return None;
        }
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
        self.selection = Selection::at(CellPos::new(row, col));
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
    ) -> Option<Entity<InputState>> {
        if self.editing.is_some() {
            return None;
        }
        if value.contains(['\n', '\r']) {
            // Multi-line cells are routed to the preview bar by `start_edit`; this guards header names.
            self.set_message(tr!("msg.multiline_unsupported"), cx);
            return None;
        }
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(value, window, cx);
            if select_all {
                state.select_all(window, cx);
            }
            state
        });
        let editing_this = {
            let input = input.clone();
            move |ed: &CsvEditor| {
                ed.editing.as_ref().is_some_and(|e| matches!(&e.input, EditInput::Cell(i) if *i == input))
            }
        };
        self.focus_input(&input, editing_this, window, cx);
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
        self.sync_columns();
        self.selection.clamp(self.doc.bounds());
        self.set_scroll(self.scroll_x, self.scroll_y);
        self.message = None;
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn clear_cells(&mut self, cx: &mut Context<Self>) {
        let range = self.selection.range();
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return;
        }
        if range.cell_count() > BULK_LIMIT {
            self.set_message(tr!("msg.clear_too_large", limit = BULK_LIMIT), cx);
            return;
        }
        let before = self.selection.active();
        self.doc.edit(before, |e| {
            let cells: Vec<_> =
                range.rows().flat_map(|r| range.cols().map(move |c| (CellPos::new(r, c), String::new()))).collect();
            e.set_cells(cells);
        });
        self.changed(cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let range = self.selection.range();
        if self.doc.row_count() == 0 || self.doc.col_count() == 0 {
            return false;
        }
        if range.cell_count() > BULK_LIMIT {
            self.set_message(tr!("msg.copy_too_large", limit = BULK_LIMIT), cx);
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(tsv::to_tsv(&self.doc, range)));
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
        if single_value && !range.is_single() {
            if range.cell_count() > BULK_LIMIT {
                self.set_message(tr!("msg.paste_too_large", limit = BULK_LIMIT), cx);
                return;
            }
            let value = &data[0][0];
            self.doc.edit(before, |e| {
                e.set_cells(range.rows().flat_map(|r| range.cols().map(move |c| (CellPos::new(r, c), value.clone()))));
            });
            self.changed(cx);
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
        self.selection = Selection::at(start);
        self.selection.head = CellPos::new(start.row + data.len() - 1, start.col + width.max(1) - 1);
        self.changed(cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(pos) = self.doc.undo() {
            self.selection = Selection::at(pos);
            self.changed(cx);
            self.reveal(self.selection.active());
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(pos) = self.doc.redo() {
            self.selection = Selection::at(pos);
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

    fn insert_rows(&mut self, below: bool, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) {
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
        let rows = self.selected_rows();
        let before = self.selection.active();
        self.doc.edit(before, |e| {
            e.delete_rows(rows.start, rows.len());
            e.set_cursor(CellPos::new(rows.start, before.col));
        });
        self.selection = Selection::at(CellPos::new(rows.start, before.col));
        self.changed(cx);
    }

    fn insert_cols(&mut self, right: bool, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) {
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
        let cols = self.selected_cols();
        let before = self.selection.active();
        self.doc.edit(before, |e| {
            e.delete_cols(cols.start, cols.len());
            e.set_cursor(CellPos::new(before.row, cols.start));
        });
        self.selection = Selection::at(CellPos::new(before.row, cols.start));
        self.changed(cx);
    }

    fn move_rows(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.can_restructure(cx) || self.doc.row_count() == 0 {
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
        if !self.can_restructure(cx) || self.doc.col_count() == 0 {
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

    fn toggle_header(&mut self, cx: &mut Context<Self>) {
        let on = !self.doc.has_header();
        let before = self.selection.active();
        self.doc.edit(before, |e| e.set_header(on));
        self.changed(cx);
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
            let new_ids = (0..self.doc.col_count()).map(|c| self.doc.col_id(c));
            self.col_widths = rekey_widths(&self.col_widths, &col_ids, new_ids);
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
                this.selection.select_all(this.doc.bounds());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectRows, _, cx| {
                this.selection.select_rows(this.doc.bounds());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectColumns, _, cx| {
                this.selection.select_cols(this.doc.bounds());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &EditCell, window, cx| {
                this.start_edit(None, window, cx);
            }))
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
            .on_action(cx.listener(|this, _: &InsertCells, _, cx| {
                if this.whole_columns_selected() { this.insert_cols(false, cx) } else { this.insert_rows(false, cx) }
            }))
            .on_action(cx.listener(|this, _: &DeleteCells, _, cx| {
                if this.whole_columns_selected() { this.delete_cols(cx) } else { this.delete_rows(cx) }
            }))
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
            .on_action(cx.listener(|this, _: &RenameColumn, window, cx| {
                let col = this.selection.active().col;
                this.start_header_edit(col, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AutoFitColumns, window, cx| {
                let cols = this.selected_cols();
                this.autofit_cols(cols, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleHeader, _, cx| this.toggle_header(cx)))
            .on_action(cx.listener(|this, _: &ToggleCellPreview, window, cx| this.toggle_preview_expanded(window, cx)))
            .on_action(cx.listener(|this, _: &ConfirmNameBox, window, cx| this.confirm_goto(window, cx)))
            .on_action(cx.listener(|this, _: &CancelNameBox, window, cx| this.cancel_goto(true, window, cx)))
            .on_action(cx.listener(|this, _: &KeepMyChanges, _, cx| this.keep_my_changes(cx)))
            .on_action(cx.listener(|this, _: &CommitDown, window, cx| this.commit_edit(Some((1, 0)), window, cx)))
            .on_action(cx.listener(|this, _: &CommitUp, window, cx| this.commit_edit(Some((-1, 0)), window, cx)))
            .on_action(cx.listener(|this, _: &CommitRight, window, cx| this.commit_edit(Some((0, 1)), window, cx)))
            .on_action(cx.listener(|this, _: &CommitLeft, window, cx| this.commit_edit(Some((0, -1)), window, cx)))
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
                            .hover(|d| d.bg(palette.hover).text_color(palette.foreground))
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
        let (col, top, height) = match edit.target {
            EditTarget::Cell(pos) => {
                (pos.col, (s.header_h as f64 + pos.row as f64 * s.row_h as f64 - self.scroll_y) as f32, s.row_h)
            }
            EditTarget::Header(col) => (col, 0., s.header_h),
        };
        let left = gutter + self.col_x.get(col).copied().unwrap_or(0.) - self.scroll_x;
        let value = input.read(cx).value();
        let text_width = if value.is_empty() {
            0.
        } else {
            let run = TextRun {
                len: value.len(),
                font: palette::text_font(window, cx),
                color: palette.foreground,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(window.text_system().shape_line(value.clone(), px(s.font_size), &[run], None).width)
        };
        let max_width = (gutter + self.body_size.width - left).max(self.col_width(col));
        let width = (text_width + 2. * s.pad + 12. * s.zoom).max(self.col_width(col)).min(max_width);
        // Outset border so inner bounds match the cell and text stays aligned.
        let border = 2.;
        Some(
            div()
                .key_context(CELL_EDITOR)
                // Prevent clicks inside the input from reaching the grid and committing the edit.
                .occlude()
                .absolute()
                .left(px(left - border))
                .top(px(top - border))
                .w(px(width + 2. * border))
                .h(px(height + 2. * border))
                .border(px(border))
                .border_color(palette.active_cell)
                .bg(palette.background)
                .shadow_md()
                .child(
                    Input::new(input)
                        .appearance(false)
                        .bordered(false)
                        .size_full()
                        .pl(px(s.pad))
                        .pr(px(s.pad))
                        .py_0()
                        .text_size(px(s.font_size))
                        .line_height(px(height)),
                )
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
            .child(GridElement::new(cx.entity()))
            .context_menu(move |menu, _, cx| {
                // `context_target` is set by the grid's right-click handler right before the menu opens.
                let (target, has_header) = editor
                    .upgrade()
                    .map(|ed| {
                        let ed = ed.read(cx);
                        (ed.context_target, ed.doc.has_header())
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
                        .menu(tr!("menu.table.delete_columns"), Box::new(DeleteColumns))
                        .separator()
                        .menu(tr!("menu.table.move_columns_left"), Box::new(MoveColumnsLeft))
                        .menu(tr!("menu.table.move_columns_right"), Box::new(MoveColumnsRight))
                        .separator()
                        .menu_with_disabled(tr!("menu.table.rename_column"), Box::new(RenameColumn), !has_header)
                        .menu(tr!("menu.table.autofit"), Box::new(AutoFitColumns)),
                    ContextTarget::Rows => menu
                        .menu(tr!("menu.table.insert_row_above"), Box::new(InsertRowAbove))
                        .menu(tr!("menu.table.insert_row_below"), Box::new(InsertRowBelow))
                        .menu(tr!("menu.table.delete_rows"), Box::new(DeleteRows))
                        .separator()
                        .menu(tr!("menu.table.move_rows_up"), Box::new(MoveRowsUp))
                        .menu(tr!("menu.table.move_rows_down"), Box::new(MoveRowsDown)),
                    ContextTarget::Cells => menu
                        .menu(tr!("menu.table.insert_row_above"), Box::new(InsertRowAbove))
                        .menu(tr!("menu.table.insert_row_below"), Box::new(InsertRowBelow))
                        .menu(tr!("menu.table.insert_column_left"), Box::new(InsertColumnLeft))
                        .menu(tr!("menu.table.insert_column_right"), Box::new(InsertColumnRight))
                        .separator()
                        .menu(tr!("menu.table.delete_rows"), Box::new(DeleteRows))
                        .menu(tr!("menu.table.delete_columns"), Box::new(DeleteColumns))
                        .separator()
                        .menu(
                            if has_header { tr!("context.header_off") } else { tr!("context.header_on") },
                            Box::new(ToggleHeader),
                        ),
                }
            });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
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
        let y = s.header_h as f64 + pos.row as f64 * s.row_h as f64 - self.scroll_y;
        Some(Bounds::new(
            element_bounds.origin + point(px(x), px(y as f32)),
            size(px(self.col_width(pos.col)), px(s.row_h)),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

fn display_width(s: &str) -> usize {
    s.chars().take(200).map(|c| if c.len_utf8() >= 3 { 2 } else { 1 }).sum()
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

fn parse_col_letters(s: &str) -> Option<usize> {
    let mut acc: usize = 0;
    for b in s.bytes() {
        let digit = (b.to_ascii_uppercase().checked_sub(b'A')?) as usize + 1;
        acc = acc.checked_mul(26)?.checked_add(digit)?;
    }
    (acc >= 1).then_some(acc)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use fastcsv_core::ColId;

    use super::{CoordFormat, GoToTarget, parse_goto, rekey_widths};
    use crate::grid::column_letter;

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
}
