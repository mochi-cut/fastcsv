//! Custom GPUI element rendering only visible cells directly (avoiding per-cell div layout).

use std::{ops::Range, rc::Rc};

use fastcsv_core::{CellPos, CellRange, Snapshot};
use gpui_kit::*;

use crate::{
    editor::{ContextTarget, CsvEditor, Drag, EditTarget, parse_number},
    file_state::TextWrap,
    palette::Palette,
    row_heights::RowHeights,
};

/// Width of the line marking where a dragged row, column or tab will drop.
pub const DROP_LINE_WIDTH: Pixels = px(2.);

/// Unscaled (100% zoom) grid metrics in logical pixels.
pub struct Metrics;

impl Metrics {
    pub const ROW_HEIGHT: f32 = 24.;
    pub const HEADER_HEIGHT: f32 = 26.;
    pub const SCROLLBAR: f32 = 12.;
    pub const CELL_PAD: f32 = 6.;
    pub const MIN_COL: f32 = 48.;
    pub const MAX_COL: f32 = 360.;
    pub const RESIZE_MIN: f32 = 24.;
    pub const FONT_SIZE: f32 = 13.;
    pub const MAX_CELL_CHARS: usize = 300;
    /// Characters of a wrapped cell that are laid out; more than `MAX_WRAP_LINES` lines can show anyway.
    const MAX_WRAP_CHARS: usize = 4000;
    /// Lines a wrapped row grows to at most.
    pub const MAX_WRAP_LINES: usize = 20;
    const MIN_THUMB: f32 = 24.;
    /// Gap between a scrollbar thumb and every edge of its track.
    const THUMB_INSET: f32 = 2.;
    /// Half-width (px) of the column-resize grab zone on each side of a divider.
    const RESIZE_GRIP: f32 = 4.;
    /// Pointer travel (px) before a selected header press becomes a reorder drag.
    const MOVE_THRESHOLD: f32 = 4.;
}

/// Zoom-scaled metrics rounded to integer pixels for crisp grid lines; scrollbars and resize grips stay unscaled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub zoom: f32,
    pub row_h: f32,
    /// Height each further line of a wrapped cell adds below the first, which keeps the `row_h` band.
    pub line_h: f32,
    pub header_h: f32,
    pub font_size: f32,
    pub pad: f32,
}

impl Scale {
    pub fn new(zoom: f32) -> Self {
        Self {
            zoom,
            row_h: (Metrics::ROW_HEIGHT * zoom).round(),
            line_h: (Metrics::FONT_SIZE * 1.4 * zoom).round(),
            header_h: (Metrics::HEADER_HEIGHT * zoom).round(),
            font_size: Metrics::FONT_SIZE * zoom,
            pad: (Metrics::CELL_PAD * zoom).round(),
        }
    }

    pub fn width(&self, base: f32) -> f32 {
        (base * self.zoom).round().max(1.)
    }

    pub fn gutter_width(&self, snap: &Snapshot) -> f32 {
        let last_line = snap.row_count() + snap.has_header() as usize;
        let digits = last_line.max(1).ilog10() + 1;
        ((digits as f32 * 8. + 18.).max(44.) * self.zoom).round()
    }
}

pub struct GridElement {
    editor: Entity<CsvEditor>,
}

impl GridElement {
    pub fn new(editor: Entity<CsvEditor>) -> Self {
        Self { editor }
    }
}

#[derive(Clone)]
struct Geometry {
    body: Bounds<Pixels>,
    header: Bounds<Pixels>,
    gutter: Bounds<Pixels>,
    corner: Bounds<Pixels>,
    v_track: Bounds<Pixels>,
    h_track: Bounds<Pixels>,
    col_x: Rc<[f32]>,
    scroll_x: f32,
    scroll_y: f64,
    /// Height of a row that was not measured taller.
    row_h: f32,
    /// Rows measured taller than `row_h` (wrapped columns).
    heights: Rc<RowHeights>,
    rows: usize,
    cols: usize,
    max_scroll_x: f32,
    max_scroll_y: f64,
}

#[derive(Clone, Copy, Debug)]
enum Hit {
    Cell(CellPos),
    ColHeader(usize),
    ColResize(usize),
    RowHeader(usize),
    Corner,
    Empty,
    VScrollbar,
    HScrollbar,
}

impl Geometry {
    fn with_scroll(&self, x: f32, y: f64) -> Self {
        Self { scroll_x: x, scroll_y: y, ..self.clone() }
    }

    /// Content offset (scrolled) of window y.
    fn local_y(&self, y: Pixels) -> f64 {
        f64::from(y - self.body.top()) + self.scroll_y
    }

    /// Top of `row` in the scrolled content.
    fn row_y(&self, row: usize) -> f64 {
        self.heights.y_of(row, self.row_h as f64)
    }

    fn row_at(&self, y: Pixels) -> usize {
        self.heights.row_at(self.local_y(y), self.row_h as f64, self.rows)
    }

    fn col_at(&self, x: Pixels) -> usize {
        let local = f32::from(x - self.body.left()) + self.scroll_x;
        let i = self.col_x.partition_point(|&cx| cx <= local);
        i.saturating_sub(1).min(self.cols.saturating_sub(1))
    }

    fn cell_at(&self, p: Point<Pixels>) -> CellPos {
        CellPos::new(self.row_at(p.y), self.col_at(p.x))
    }

    fn row_hit(&self, y: Pixels) -> Option<usize> {
        let local = self.local_y(y);
        (local >= 0. && local < self.row_y(self.rows)).then(|| self.heights.row_at(local, self.row_h as f64, self.rows))
    }

    fn col_hit(&self, x: Pixels) -> Option<usize> {
        let local = f32::from(x - self.body.left()) + self.scroll_x;
        if local < 0. || local >= *self.col_x.last().unwrap_or(&0.) {
            return None;
        }
        let i = self.col_x.partition_point(|&cx| cx <= local);
        (1..=self.cols).contains(&i).then(|| i - 1)
    }

    /// The row edge nearest window y, as the index of the row below it (`rows` for the bottom edge).
    fn row_boundary_at(&self, y: Pixels) -> usize {
        let local = self.local_y(y);
        if local <= 0. {
            return 0;
        }
        if local >= self.row_y(self.rows) {
            return self.rows;
        }
        let row = self.heights.row_at(local, self.row_h as f64, self.rows);
        let (top, bottom) = (self.row_y(row), self.row_y(row + 1));
        if local - top < bottom - local { row } else { row + 1 }
    }

    fn col_boundary_at(&self, x: Pixels) -> usize {
        let local = f32::from(x - self.body.left()) + self.scroll_x;
        let i = self.col_x.partition_point(|&cx| cx <= local).min(self.cols);
        if i == 0 {
            return 0;
        }
        if local - self.col_x[i - 1] <= self.col_x[i] - local { i - 1 } else { i }
    }

    fn resize_handle_at(&self, p: Point<Pixels>) -> Option<usize> {
        if p.y < self.header.top() || p.y > self.header.bottom() || p.x < self.body.left() {
            return None;
        }
        self.visible_cols()
            .map(|c| (c, (f32::from(p.x) - f32::from(self.col_left(c + 1))).abs()))
            .filter(|(_, d)| *d <= Metrics::RESIZE_GRIP)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(c, _)| c)
    }

    fn hit(&self, p: Point<Pixels>) -> Option<Hit> {
        if self.v_track.contains(&p) {
            Some(Hit::VScrollbar)
        } else if self.h_track.contains(&p) {
            Some(Hit::HScrollbar)
        } else if self.corner.contains(&p) {
            Some(Hit::Corner)
        } else if let Some(c) = self.resize_handle_at(p) {
            Some(Hit::ColResize(c))
        } else if self.header.contains(&p) {
            Some(self.col_hit(p.x).map_or(Hit::Empty, Hit::ColHeader))
        } else if self.gutter.contains(&p) {
            Some(self.row_hit(p.y).map_or(Hit::Empty, Hit::RowHeader))
        } else if self.body.contains(&p) {
            Some(match (self.row_hit(p.y), self.col_hit(p.x)) {
                (Some(row), Some(col)) => Hit::Cell(CellPos::new(row, col)),
                _ => Hit::Empty,
            })
        } else {
            None
        }
    }

    fn row_top(&self, row: usize) -> Pixels {
        self.body.top() + px((self.row_y(row) - self.scroll_y) as f32)
    }

    fn col_left(&self, col: usize) -> Pixels {
        self.body.left() + px(self.col_x[col] - self.scroll_x)
    }

    fn cell_bounds(&self, pos: CellPos) -> Bounds<Pixels> {
        Bounds::from_corners(
            point(self.col_left(pos.col), self.row_top(pos.row)),
            point(self.col_left(pos.col + 1), self.row_top(pos.row + 1)),
        )
    }

    fn range_bounds(&self, range: CellRange) -> Bounds<Pixels> {
        Bounds::from_corners(
            point(self.col_left(range.start.col), self.row_top(range.start.row)),
            point(self.col_left(range.end.col + 1), self.row_top(range.end.row + 1)),
        )
    }

    fn visible_rows(&self) -> std::ops::Range<usize> {
        let base = self.row_h as f64;
        let first = self.heights.row_at(self.scroll_y, base, self.rows);
        let bottom = self.scroll_y + f64::from(self.body.size.height);
        let last = self.heights.row_at(bottom, base, self.rows);
        // `last` is drawn when any of it is above the bottom edge.
        let end = if self.row_y(last) < bottom { last + 1 } else { last };
        first.min(self.rows)..end.min(self.rows)
    }

    fn visible_cols(&self) -> std::ops::Range<usize> {
        if self.cols == 0 {
            return 0..0;
        }
        let left = self.scroll_x;
        let right = left + f32::from(self.body.size.width);
        let first = self.col_x.partition_point(|&x| x <= left).saturating_sub(1);
        let last = self.col_x.partition_point(|&x| x < right);
        first.min(self.cols)..last.min(self.cols)
    }

    /// The part of each track a thumb travels in, inset so the pill never touches the grid or window edges.
    fn v_rail(&self) -> Bounds<Pixels> {
        self.v_track.dilate(-px(Metrics::THUMB_INSET))
    }

    fn h_rail(&self) -> Bounds<Pixels> {
        self.h_track.dilate(-px(Metrics::THUMB_INSET))
    }

    fn v_thumb(&self) -> Option<Bounds<Pixels>> {
        if self.max_scroll_y <= 0. {
            return None;
        }
        let rail = self.v_rail();
        let track = f64::from(rail.size.height);
        let content = self.row_y(self.rows);
        let view = f64::from(self.body.size.height);
        let len = (track * view / content.max(1.)).max(Metrics::MIN_THUMB as f64).min(track);
        let top = (track - len) * (self.scroll_y / self.max_scroll_y);
        Some(Bounds::new(point(rail.left(), rail.top() + px(top as f32)), size(rail.size.width, px(len as f32))))
    }

    fn h_thumb(&self) -> Option<Bounds<Pixels>> {
        if self.max_scroll_x <= 0. {
            return None;
        }
        let rail = self.h_rail();
        let track = f32::from(rail.size.width);
        let content = *self.col_x.last().unwrap_or(&1.);
        let view = f32::from(self.body.size.width);
        let len = (track * view / content.max(1.)).max(Metrics::MIN_THUMB).min(track);
        let left = (track - len) * (self.scroll_x / self.max_scroll_x);
        Some(Bounds::new(point(rail.left() + px(left), rail.top()), size(px(len), rail.size.height)))
    }

    fn scroll_y_for_thumb(&self, thumb_top: Pixels) -> f64 {
        let Some(thumb) = self.v_thumb() else { return 0. };
        let rail = self.v_rail();
        let free = f64::from(rail.size.height - thumb.size.height);
        if free <= 0. {
            return 0.;
        }
        (f64::from(thumb_top - rail.top()) / free).clamp(0., 1.) * self.max_scroll_y
    }

    fn scroll_x_for_thumb(&self, thumb_left: Pixels) -> f32 {
        let Some(thumb) = self.h_thumb() else { return 0. };
        let rail = self.h_rail();
        let free = f32::from(rail.size.width - thumb.size.width);
        if free <= 0. {
            return 0.;
        }
        (f32::from(thumb_left - rail.left()) / free).clamp(0., 1.) * self.max_scroll_x
    }
}

struct TextPaint {
    line: ShapedLine,
    origin: Point<Pixels>,
    clip: Bounds<Pixels>,
}

/// A wrapped cell: one entry per line of its text, each laid out to the column width.
struct WrapPaint {
    lines: Vec<WrappedLine>,
    origin: Point<Pixels>,
    clip: Bounds<Pixels>,
}

/// A cell's text laid out on one line, or on several (line breaks, or a wrapped column).
#[expect(clippy::large_enum_variant, reason = "a short-lived local; boxing would allocate for every cell each frame")]
enum CellText {
    Line(ShapedLine),
    Lines(Vec<WrappedLine>),
}

pub struct GridPrepaint {
    geo: Geometry,
    scale: Scale,
    hitbox: Hitbox,
    grab_zones: Vec<Hitbox>,
    resize_hitboxes: Vec<Hitbox>,
    /// Vertical then horizontal scrollbar thumb, when that axis scrolls.
    thumb_hitboxes: [Option<Hitbox>; 2],
    cells: Vec<TextPaint>,
    wrapped: Vec<WrapPaint>,
    matches: Vec<(Bounds<Pixels>, bool)>,
    v_lines: Vec<Bounds<Pixels>>,
    headers: Vec<TextPaint>,
    row_labels: Vec<TextPaint>,
    corner_label: Option<TextPaint>,
    selection_ranges: Vec<CellRange>,
}

fn is_web_url(value: &str) -> bool {
    let value = value.trim();
    let Some((scheme, _)) = value.split_once("://") else { return false };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    !value.chars().any(char::is_whitespace) && url::Url::parse(value).is_ok_and(|url| url.has_host())
}

pub(crate) fn display_text(value: &str) -> SharedString {
    let needs_fix = value.len() > Metrics::MAX_CELL_CHARS || value.bytes().any(|b| b < 0x20);
    if !needs_fix {
        return SharedString::from(value.to_string());
    }
    let mut out = String::with_capacity(value.len().min(Metrics::MAX_CELL_CHARS * 3));
    for (i, ch) in value.chars().enumerate() {
        if i >= Metrics::MAX_CELL_CHARS {
            out.push('…');
            break;
        }
        match ch {
            '\r' => {}
            '\n' => out.push('↵'),
            '\t' => out.push('→'),
            c if c.is_control() => out.push('·'),
            c => out.push(c),
        }
    }
    out.into()
}

/// Text of a wrapped cell: line breaks stay (a `\r\n` or lone `\r` becomes one), tabs and other
/// control characters show like in [`display_text`], and very long values are cut.
fn wrap_text(value: &str) -> SharedString {
    let needs_fix = value.len() > Metrics::MAX_WRAP_CHARS || value.bytes().any(|b| b < 0x20 && b != b'\n');
    if !needs_fix {
        return SharedString::from(value.to_string());
    }
    let mut out = String::with_capacity(value.len().min(Metrics::MAX_WRAP_CHARS * 3));
    let mut chars = value.chars().peekable();
    let mut count = 0;
    while let Some(ch) = chars.next() {
        if count >= Metrics::MAX_WRAP_CHARS {
            out.push('…');
            break;
        }
        count += 1;
        match ch {
            '\r' if chars.peek() == Some(&'\n') => count -= 1,
            '\r' | '\n' => out.push('\n'),
            '\t' => out.push('→'),
            c if c.is_control() => out.push('·'),
            c => out.push(c),
        }
    }
    out.into()
}

/// Whether `value` holds a line break, so it shows on several lines.
fn has_line_break(value: &str) -> bool {
    value.contains(['\n', '\r'])
}

/// Lines `value` shows on when only its own line breaks split it (no wrapping at the column width).
fn explicit_line_count(value: &str) -> usize {
    wrap_text(value).split('\n').count()
}

/// Lines `value` takes when laid out like a cell: its own line breaks and, with a `wrap_width`, wrapping
/// at that width too; capped at `MAX_WRAP_LINES` like a row.
pub(crate) fn cell_line_count(
    value: &str,
    wrap_width: Option<Pixels>,
    font_size: Pixels,
    font: &Font,
    window: &mut Window,
) -> usize {
    let lines = match wrap_width {
        None => explicit_line_count(value),
        Some(width) => {
            wrapped_line_count(&shape_lines(wrap_text(value), black(), Some(width), font_size, font, window))
        }
    };
    lines.clamp(1, Metrics::MAX_WRAP_LINES)
}

/// Lays out `text` in lines, keeping its line breaks and, with a `width`, wrapping at it.
fn shape_lines(
    text: SharedString,
    color: Hsla,
    width: Option<Pixels>,
    font_size: Pixels,
    font: &Font,
    window: &mut Window,
) -> Vec<WrappedLine> {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_text(text, font_size, &[run], width.map(|w| w.max(px(1.))), Some(Metrics::MAX_WRAP_LINES))
        .map(|lines| lines.into_iter().collect())
        .unwrap_or_default()
}

/// Lines `lines` take on screen.
fn wrapped_line_count(lines: &[WrappedLine]) -> usize {
    lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum()
}

/// How much taller than `row_h` a row of `lines` lines is, capped at `MAX_WRAP_LINES` lines.
fn wrapped_row_extra(lines: usize, line_h: f32) -> f64 {
    (lines.clamp(1, Metrics::MAX_WRAP_LINES) - 1) as f64 * line_h as f64
}

/// Measures the rows from the first one in view until the view is full, so the frame's geometry uses
/// their real heights. Line breaks in a cell, and wrapping in a wrapped column, make a row taller;
/// unmeasured rows count as one line.
fn measure_rows(ed: &mut CsvEditor, font: &Font, window: &mut Window) {
    let cols = ed.document().col_count();
    let wraps: Vec<TextWrap> = if ed.has_wrap_columns() {
        (0..cols).map(|c| ed.text_wrap(c)).collect()
    } else {
        vec![TextWrap::default(); cols]
    };
    let scale = ed.scale;
    let font_size = px(scale.font_size);
    let rows = ed.document().row_count();
    let bottom = ed.scroll_y + ed.body_size.height as f64;
    let mut row = ed.row_at_y(ed.scroll_y);
    let mut y = ed.row_y(row);
    while row < rows && y < bottom {
        let mut lines = 1;
        // Wrapped columns are laid out at the column width; elsewhere only line breaks count, and a row
        // without any skips its cells.
        let (wrapped, breaking): (Vec<(usize, String)>, Vec<String>) = {
            let r = ed.document().row(row);
            let has_breaks = r.may_have_line_break();
            let mut wrapped = Vec::new();
            let mut breaking = Vec::new();
            for (col, &wrap) in wraps.iter().enumerate() {
                if wrap != TextWrap::Wrap && !has_breaks {
                    continue;
                }
                let value = r.cell(col);
                if value.is_empty() || parse_number(&value).is_some() {
                    continue;
                }
                if wrap == TextWrap::Wrap {
                    wrapped.push((col, value.into_owned()));
                } else if has_line_break(&value) {
                    breaking.push(value.into_owned());
                }
            }
            (wrapped, breaking)
        };
        for value in &breaking {
            lines = lines.max(explicit_line_count(value));
        }
        for (col, value) in &wrapped {
            let width = px(ed.col_width(*col) - 2. * scale.pad);
            let shaped = shape_lines(wrap_text(value), black(), Some(width), font_size, font, window);
            lines = lines.max(wrapped_line_count(&shaped));
        }
        let extra = wrapped_row_extra(lines, scale.line_h);
        if ed.row_heights.extra(row) != extra {
            Rc::make_mut(&mut ed.row_heights).set_extra(row, extra);
        }
        y += scale.row_h as f64 + extra;
        row += 1;
    }
    ed.set_scroll(ed.scroll_x, ed.scroll_y);
}

pub(crate) fn column_letter(mut col: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (col % 26) as u8);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

impl Element for GridElement {
    type RequestLayoutState = ();
    type PrepaintState = GridPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // Update body size before clamping scroll offsets for this frame.
        let scale = self.editor.read(cx).scale;
        let gutter_w = px(scale.gutter_width(self.editor.read(cx).document()));
        let sb = px(Metrics::SCROLLBAR);
        let header_h = px(scale.header_h);
        let body = Bounds::from_corners(
            point(bounds.left() + gutter_w, bounds.top() + header_h),
            point(bounds.right() - sb, bounds.bottom() - sb),
        );
        let font = window.text_style().font();
        let restored = self.editor.update(cx, |ed, _| {
            let restored =
                ed.layout_body(size(f32::from(body.size.width).max(1.), f32::from(body.size.height).max(1.)));
            measure_rows(ed, &font, window);
            restored
        });
        if restored {
            // This frame already paints the restored view; what rendered before it (e.g. the cell
            // preview) catches up on the next one.
            let editor = self.editor.entity_id();
            window.on_next_frame(move |_, cx| cx.notify(editor));
        }

        let ed = self.editor.read(cx);
        let doc = ed.document();
        let (max_scroll_x, max_scroll_y) = ed.max_scroll();
        let geo = Geometry {
            body,
            header: Bounds::from_corners(point(body.left(), bounds.top()), point(body.right(), body.top())),
            gutter: Bounds::from_corners(point(bounds.left(), body.top()), point(body.left(), body.bottom())),
            corner: Bounds::from_corners(bounds.origin, point(body.left(), body.top())),
            v_track: Bounds::from_corners(point(body.right(), body.top()), point(bounds.right(), body.bottom())),
            h_track: Bounds::from_corners(point(body.left(), body.bottom()), point(body.right(), bounds.bottom())),
            col_x: ed.col_x.clone(),
            scroll_x: ed.scroll_x,
            scroll_y: ed.scroll_y,
            row_h: scale.row_h,
            heights: ed.row_heights.clone(),
            rows: doc.row_count(),
            cols: doc.col_count(),
            max_scroll_x,
            max_scroll_y,
        };

        let palette = Palette::of(cx);
        let font_size = px(scale.font_size);
        let shape = |text: SharedString, color: Hsla, bold: bool, window: &mut Window| {
            let mut font = font.clone();
            if bold {
                font.weight = FontWeight::SEMIBOLD;
            }
            let run =
                TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(text, font_size, &[run], None)
        };
        let pad = px(scale.pad);
        let row_h = px(scale.row_h);
        let line_h = px(scale.line_h);

        let row_range = geo.visible_rows();
        let col_range = geo.visible_cols();
        let ncols = col_range.len();
        let wraps: Vec<TextWrap> = col_range.clone().map(|c| ed.text_wrap(c)).collect();
        let (editing_cell, editing_header) = match ed.editing_target() {
            Some(EditTarget::Cell(p)) => (Some(p), None),
            Some(EditTarget::Header(c)) => (None, Some(c)),
            None => (None, None),
        };
        let mut cells = Vec::with_capacity(row_range.len() * ncols);
        let mut wrapped = Vec::new();
        let mut v_lines = Vec::with_capacity(row_range.len() * ncols);
        for r in row_range.clone() {
            let row = doc.row(r);
            let values: Vec<_> = col_range.clone().map(|c| row.cell(c)).collect();
            // Skip vertical borders covered by overflowing text.
            let mut covered = vec![false; ncols];
            for (i, c) in col_range.clone().enumerate() {
                let pos = CellPos::new(r, c);
                let cell = geo.cell_bounds(pos);
                if editing_cell == Some(pos) || values[i].is_empty() {
                    continue;
                }
                let numeric = parse_number(&values[i]).is_some();
                let color = if is_web_url(&values[i]) { palette.link_foreground } else { palette.foreground };
                // Line breaks show as lines in every mode; only Wrap also breaks lines at the column width.
                let text = if !numeric && (wraps[i] == TextWrap::Wrap || has_line_break(&values[i])) {
                    let width = (wraps[i] == TextWrap::Wrap).then(|| cell.size.width - pad * 2.);
                    CellText::Lines(shape_lines(wrap_text(&values[i]), color, width, font_size, &font, window))
                } else {
                    CellText::Line(shape(display_text(&values[i]), color, false, window))
                };
                let text_width = match &text {
                    CellText::Line(line) => line.width,
                    CellText::Lines(lines) => lines.iter().fold(px(0.), |widest, line| widest.max(line.width())),
                };
                let mut clip_right = cell.right() - px(1.);
                if wraps[i] == TextWrap::Overflow && !numeric && text_width > cell.size.width - pad * 2. {
                    let mut j = i + 1;
                    while j < ncols
                        && values[j].is_empty()
                        && editing_cell != Some(CellPos::new(r, col_range.start + j))
                    {
                        j += 1;
                    }
                    let text_end = cell.left() + pad + text_width;
                    let limit = if j < ncols { geo.col_left(col_range.start + j) - px(1.) } else { geo.body.right() };
                    clip_right = limit.min(text_end + pad).max(clip_right);
                    let mut m = i;
                    while m + 1 < j && geo.col_left(col_range.start + m + 1) < text_end {
                        covered[m] = true;
                        m += 1;
                    }
                }
                let clip =
                    Bounds::from_corners(point(cell.left() + px(1.), cell.top()), point(clip_right, cell.bottom()));
                match text {
                    CellText::Line(line) => {
                        let x = if numeric { cell.right() - pad - line.width } else { cell.left() + pad };
                        cells.push(TextPaint { origin: point(x.max(cell.left() + pad), cell.top()), clip, line });
                    }
                    CellText::Lines(lines) => wrapped.push(WrapPaint {
                        lines,
                        // The first line sits where a one-line cell's text does, centered in the `row_h` band.
                        origin: point(cell.left() + pad, cell.top() + (row_h - line_h) / 2.),
                        clip,
                    }),
                }
            }
            let (top, bottom) = (geo.row_top(r), geo.row_top(r + 1));
            for (i, c) in col_range.clone().enumerate() {
                if !covered[i] {
                    v_lines.push(Bounds::new(point(geo.col_left(c + 1) - px(1.), top), size(px(1.), bottom - top)));
                }
            }
        }

        let selection = ed.selection;
        let highlights = ed.search_highlights();
        let mut matches = Vec::new();
        if !highlights.is_empty() && !row_range.is_empty() {
            let first = highlights.partition_point(|p| p.row < row_range.start);
            for p in &highlights[first..] {
                if p.row >= row_range.end {
                    break;
                }
                if col_range.contains(&p.col) {
                    matches.push((geo.cell_bounds(*p), *p == selection.active()));
                }
            }
        }

        let range = selection.range();
        let selection_ranges: Vec<_> = ed.selection_ranges().collect();
        let has_header = doc.has_header();
        let mut headers = Vec::with_capacity(ncols);
        for c in col_range.clone() {
            if editing_header == Some(c) {
                continue;
            }
            let left = geo.col_left(c);
            let right = geo.col_left(c + 1);
            let strong = selection_ranges.iter().any(|r| r.row_count() == geo.rows && r.cols().contains(&c));
            let name = doc.header_name(c);
            let line = if name.is_empty() {
                let color = if strong { palette.header_selected_foreground } else { palette.muted_foreground };
                shape(column_letter(c).into(), color, false, window)
            } else {
                let color = if strong { palette.header_selected_foreground } else { palette.header_foreground };
                shape(display_text(&name), color, true, window)
            };
            headers.push(TextPaint {
                origin: point(left + pad, geo.header.top()),
                clip: Bounds::from_corners(point(left, geo.header.top()), point(right - px(1.), geo.header.bottom())),
                line,
            });
        }
        let mut row_labels = Vec::with_capacity(row_range.len());
        for r in row_range {
            let top = geo.row_top(r);
            let strong =
                selection_ranges.iter().any(|range| range.col_count() == geo.cols && range.rows().contains(&r));
            let color = if strong { palette.header_selected_foreground } else { palette.muted_foreground };
            let line = shape(doc.line_of(r).to_string().into(), color, false, window);
            row_labels.push(TextPaint {
                origin: point(geo.gutter.right() - pad - line.width, top),
                clip: Bounds::from_corners(point(geo.gutter.left(), top), point(geo.gutter.right(), top + row_h)),
                line,
            });
        }
        // Header occupies file line 1.
        let corner_label = has_header.then(|| {
            let line = shape("1".into(), palette.muted_foreground, false, window);
            TextPaint { origin: point(geo.corner.right() - pad - line.width, geo.corner.top()), clip: geo.corner, line }
        });

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut grab_zones = Vec::new();
        if ed.whole_columns_selected() && !ed.has_multiple_ranges() {
            let x0 = geo.col_left(range.start.col).max(geo.header.left());
            let x1 = geo.col_left(range.end.col + 1).min(geo.header.right());
            if x1 > x0 {
                let zone = Bounds::from_corners(point(x0, geo.header.top()), point(x1, geo.header.bottom()));
                grab_zones.push(window.insert_hitbox(zone, HitboxBehavior::Normal));
            }
        }
        if ed.whole_rows_selected() && !ed.has_multiple_ranges() {
            let y0 = geo.row_top(range.start.row).max(geo.gutter.top());
            let y1 = geo.row_top(range.end.row + 1).min(geo.gutter.bottom());
            if y1 > y0 {
                let zone = Bounds::from_corners(point(geo.gutter.left(), y0), point(geo.gutter.right(), y1));
                grab_zones.push(window.insert_hitbox(zone, HitboxBehavior::Normal));
            }
        }
        let resize_hitboxes = geo
            .visible_cols()
            .map(|c| {
                let x = geo.col_left(c + 1);
                let grip = px(Metrics::RESIZE_GRIP);
                window.insert_hitbox(
                    Bounds::from_corners(point(x - grip, geo.header.top()), point(x + grip, geo.header.bottom())),
                    HitboxBehavior::Normal,
                )
            })
            .collect();
        let thumb_hitboxes =
            [geo.v_thumb(), geo.h_thumb()].map(|t| t.map(|b| window.insert_hitbox(b, HitboxBehavior::Normal)));
        GridPrepaint {
            geo,
            scale,
            hitbox,
            grab_zones,
            resize_hitboxes,
            thumb_hitboxes,
            cells,
            wrapped,
            matches,
            v_lines,
            headers,
            row_labels,
            corner_label,
            selection_ranges,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let palette = Palette::of(cx);
        let geo = state.geo.clone();
        let (selection, editing, focus, drag) = {
            let ed = self.editor.read(cx);
            (ed.selection, ed.is_editing(), ed.focus_handle(cx), ed.drag)
        };
        let has_cells = geo.rows > 0 && geo.cols > 0;
        let row_h = px(state.scale.row_h);
        let header_h = px(state.scale.header_h);
        let line_color = palette.grid_line;
        let range = selection.range();

        window.with_content_mask(Some(ContentMask { bounds: geo.body }), |window| {
            for (b, current) in &state.matches {
                window.paint_quad(fill(*b, if *current { palette.search_current } else { palette.search_match }));
            }
            if has_cells {
                for &range in &state.selection_ranges {
                    paint_clipped_fill(geo.range_bounds(range), geo.body, palette.selection, window);
                }
            }

            let rows = geo.visible_rows();
            let cols = geo.visible_cols();
            let right = geo.col_left(cols.end.min(geo.cols)).min(geo.body.right());
            for r in rows {
                let y = geo.row_top(r + 1) - px(1.);
                window.paint_quad(fill(
                    Bounds::new(point(geo.body.left(), y), size(right - geo.body.left(), px(1.))),
                    line_color,
                ));
            }
            for b in &state.v_lines {
                window.paint_quad(fill(*b, line_color));
            }

            for t in &state.cells {
                window.with_content_mask(Some(ContentMask { bounds: t.clip }), |window| {
                    let _ = t.line.paint(t.origin, row_h, TextAlign::Left, None, window, cx);
                });
            }
            let line_h = px(state.scale.line_h);
            for w in &state.wrapped {
                window.with_content_mask(Some(ContentMask { bounds: w.clip }), |window| {
                    let mut origin = w.origin;
                    for line in &w.lines {
                        let _ = line.paint(origin, line_h, TextAlign::Left, None, window, cx);
                        origin.y += line_h * (line.wrap_boundaries().len() + 1) as f32;
                    }
                });
            }

            if has_cells {
                for &range in &state.selection_ranges {
                    if !range.is_single() || state.selection_ranges.len() > 1 {
                        paint_grid_outline(geo.range_bounds(range), geo.body, px(1.), palette.selection_border, window);
                    }
                }
                paint_grid_outline(geo.cell_bounds(selection.active()), geo.body, px(2.), palette.active_cell, window);
            }
        });

        window.paint_quad(fill(geo.header, palette.header_background));
        window.with_content_mask(Some(ContentMask { bounds: geo.header }), |window| {
            for c in geo.visible_cols() {
                if has_cells {
                    let column_ranges = state.selection_ranges.iter().filter(|range| range.cols().contains(&c));
                    if let Some(color) =
                        header_highlight(column_ranges, |range| range.row_count() == geo.rows, &palette)
                    {
                        let left = geo.col_left(c);
                        let width = geo.col_left(c + 1) - left;
                        window.paint_quad(fill(
                            Bounds::new(point(left, geo.header.top()), size(width, geo.header.size.height)),
                            color,
                        ));
                    }
                }
                let x = geo.col_left(c + 1) - px(1.);
                window.paint_quad(fill(
                    Bounds::new(point(x, geo.header.top()), size(px(1.), geo.header.size.height)),
                    palette.border,
                ));
            }
            for t in &state.headers {
                window.with_content_mask(Some(ContentMask { bounds: t.clip }), |window| {
                    let _ = t.line.paint(t.origin, header_h, TextAlign::Left, None, window, cx);
                });
            }
        });
        window.paint_quad(fill(
            Bounds::new(point(bounds.left(), geo.header.bottom() - px(1.)), size(bounds.size.width, px(1.))),
            palette.border,
        ));

        window.paint_quad(fill(geo.gutter, palette.header_background));
        window.with_content_mask(Some(ContentMask { bounds: geo.gutter }), |window| {
            // Row dividers mirror the column dividers drawn in the header.
            for r in geo.visible_rows() {
                let (top, bottom) = (geo.row_top(r), geo.row_top(r + 1));
                if has_cells {
                    let row_ranges = state.selection_ranges.iter().filter(|range| range.rows().contains(&r));
                    if let Some(color) = header_highlight(row_ranges, |range| range.col_count() == geo.cols, &palette) {
                        window.paint_quad(fill(
                            Bounds::new(point(geo.gutter.left(), top), size(geo.gutter.size.width, bottom - top)),
                            color,
                        ));
                    }
                }
                let y = bottom - px(1.);
                window.paint_quad(fill(
                    Bounds::new(point(geo.gutter.left(), y), size(geo.gutter.size.width, px(1.))),
                    palette.border,
                ));
            }
            for t in &state.row_labels {
                let _ = t.line.paint(t.origin, row_h, TextAlign::Left, None, window, cx);
            }
        });
        window.paint_quad(fill(
            Bounds::new(
                point(geo.gutter.right() - px(1.), bounds.top()),
                size(px(1.), geo.gutter.bottom() - bounds.top()),
            ),
            palette.border,
        ));
        window.paint_quad(fill(
            Bounds::from_corners(geo.corner.origin, point(geo.corner.right() - px(1.), geo.corner.bottom() - px(1.))),
            palette.header_background,
        ));
        if let Some(t) = &state.corner_label {
            let _ = t.line.paint(t.origin, header_h, TextAlign::Left, None, window, cx);
        }

        paint_move_feedback(&geo, drag, range, &palette, window);

        // Tracks stay unpainted so they blend into the background; only the pill-shaped thumbs show.
        let thumbs = [
            (geo.v_thumb(), matches!(drag, Some(Drag::VThumb { .. }))),
            (geo.h_thumb(), matches!(drag, Some(Drag::HThumb { .. }))),
        ];
        let mut thumbs_hovered = [false; 2];
        for (i, ((thumb, dragging), hitbox)) in thumbs.into_iter().zip(&state.thumb_hitboxes).enumerate() {
            let Some(thumb) = thumb else { continue };
            thumbs_hovered[i] = hitbox.as_ref().is_some_and(|h| h.is_hovered(window));
            let color =
                if thumbs_hovered[i] || dragging { palette.scrollbar_thumb_hover } else { palette.scrollbar_thumb };
            let radius = thumb.size.width.min(thumb.size.height) / 2.;
            window.paint_quad(fill(thumb, color).corner_radii(radius));
        }
        // Repaint when the pointer enters or leaves a thumb so the hover color follows it.
        window.on_mouse_event({
            let hitboxes = state.thumb_hitboxes.clone();
            let view = window.current_view();
            move |_: &MouseMoveEvent, phase, window, cx| {
                let changed = hitboxes
                    .iter()
                    .zip(thumbs_hovered)
                    .any(|(h, was)| h.as_ref().is_some_and(|h| h.is_hovered(window)) != was);
                if phase == DispatchPhase::Capture && changed {
                    cx.notify(view);
                }
            }
        });

        // Later cursor hitboxes win, so resize handles override header grab zones.
        for hitbox in &state.grab_zones {
            window.set_cursor_style(CursorStyle::OpenHand, hitbox);
        }
        for hitbox in &state.resize_hitboxes {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, hitbox);
        }
        match drag {
            Some(Drag::ResizeCol { .. }) => window.set_window_cursor_style(CursorStyle::ResizeLeftRight),
            Some(Drag::MoveRows { target: Some(_), .. } | Drag::MoveCols { target: Some(_), .. }) => {
                window.set_window_cursor_style(CursorStyle::ClosedHand)
            }
            _ => {}
        }

        // Handle direct typing and IME while navigating the grid.
        if !editing {
            window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        }

        self.register_mouse_handlers(state, window);
    }
}

fn header_highlight<'a>(
    mut ranges: impl Iterator<Item = &'a CellRange>,
    full: impl Fn(&CellRange) -> bool,
    palette: &Palette,
) -> Option<Hsla> {
    let first = ranges.next()?;
    Some(if full(first) || ranges.any(full) { palette.header_selected } else { palette.header_highlight })
}

fn paint_clipped_fill(bounds: Bounds<Pixels>, clip: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let visible = bounds.intersect(&clip);
    if visible.size.width > px(0.) && visible.size.height > px(0.) {
        window.paint_quad(fill(visible, color));
    }
}

// Clip the original edges separately so a partially visible cell or drag ghost
// keeps its real perimeter, including when the selection extends far offscreen.
fn paint_grid_outline(bounds: Bounds<Pixels>, clip: Bounds<Pixels>, width: Pixels, color: Hsla, window: &mut Window) {
    let horizontal = size(bounds.size.width, width.min(bounds.size.height / 2.));
    let vertical = size(width.min(bounds.size.width / 2.), bounds.size.height - horizontal.height * 2.);
    let edges = [
        Bounds::new(bounds.origin, horizontal),
        Bounds::new(point(bounds.left(), bounds.bottom() - horizontal.height), horizontal),
        Bounds::new(point(bounds.left(), bounds.top() + horizontal.height), vertical),
        Bounds::new(point(bounds.right() - vertical.width, bounds.top() + horizontal.height), vertical),
    ];
    for edge in edges {
        paint_clipped_fill(edge, clip, color, window);
    }
}

/// Start of a drop line `width` wide centered on `edge`, or none when the edge is out of view. Like the
/// cell editor's outset border, a line on the first or last gap overlaps the header or row numbers
/// beside it rather than being nudged inside.
fn drag_marker_start(edge: Pixels, low: Pixels, high: Pixels, width: Pixels) -> Option<Pixels> {
    (low <= edge && edge <= high).then(|| edge - width / 2.)
}

/// Whether dropping `source` at gap `insertion` would move it; gaps inside or at its edges leave it in place.
fn moves(source: Range<usize>, insertion: usize) -> bool {
    !(source.start..=source.end).contains(&insertion)
}

fn paint_drop_line(bounds: Bounds<Pixels>, palette: &Palette, window: &mut Window) {
    window.paint_quad(fill(bounds, palette.active_cell));
}

/// Marks where a row or column drag would drop with a line at the insertion gap.
fn paint_move_feedback(geo: &Geometry, drag: Option<Drag>, range: CellRange, palette: &Palette, window: &mut Window) {
    let line = DROP_LINE_WIDTH;
    match drag {
        Some(Drag::MoveCols { target: Some(target), .. }) => {
            if !moves(range.start.col..range.end.col + 1, target) {
                return;
            }
            let area = Bounds::from_corners(point(geo.body.left(), geo.header.top()), geo.body.bottom_right());
            if let Some(x) = drag_marker_start(geo.col_left(target), area.left(), area.right(), line) {
                paint_drop_line(Bounds::new(point(x, area.top()), size(line, area.size.height)), palette, window);
            }
        }
        Some(Drag::MoveRows { target: Some(target), .. }) => {
            if !moves(range.start.row..range.end.row + 1, target) {
                return;
            }
            let area = Bounds::from_corners(point(geo.gutter.left(), geo.body.top()), geo.body.bottom_right());
            if let Some(y) = drag_marker_start(geo.row_top(target), area.top(), area.bottom(), line) {
                paint_drop_line(Bounds::new(point(area.left(), y), size(area.size.width, line)), palette, window);
            }
        }
        _ => {}
    }
}

impl GridElement {
    fn register_mouse_handlers(&self, state: &GridPrepaint, window: &mut Window) {
        let geo = state.geo.clone();
        let hitbox = state.hitbox.clone();

        window.on_mouse_event({
            let editor = self.editor.clone();
            let geo = geo.clone();
            let hitbox = hitbox.clone();
            move |ev: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !hitbox.is_hovered(window) {
                    return;
                }
                let Some(hit) = geo.hit(ev.position) else { return };
                let extend = ev.modifiers.shift;
                let toggle = ev.modifiers.control && !extend;
                let double = ev.click_count >= 2 && !toggle && !extend;
                editor.update(cx, |ed, cx| {
                    match hit {
                        Hit::Cell(pos) => {
                            if toggle {
                                ed.finish_editing(window, cx);
                                ed.toggle_selection(pos, ContextTarget::Cells, cx);
                                ed.drag = None;
                            } else {
                                ed.select_cell(pos, extend, window, cx);
                                ed.drag = Some(Drag::Cells);
                                if double {
                                    ed.drag = None;
                                    ed.edit_active(window, cx);
                                }
                            }
                        }
                        Hit::Empty => {
                            // Empty-area clicks commit edits without selecting a nearby cell.
                            ed.finish_editing(window, cx);
                            ed.drag = None;
                        }
                        Hit::ColResize(c) => {
                            ed.finish_editing(window, cx);
                            if double {
                                ed.drag = None;
                                ed.autofit_cols(c..c + 1, window, cx);
                            } else {
                                ed.drag = Some(Drag::ResizeCol {
                                    col: c,
                                    start_x: f32::from(ev.position.x),
                                    start_width: ed.col_width(c),
                                });
                            }
                        }
                        Hit::ColHeader(c) => {
                            if toggle && geo.rows > 0 {
                                ed.finish_editing(window, cx);
                                ed.toggle_selection(
                                    CellPos::new(ed.selection.active().row, c),
                                    ContextTarget::Cols,
                                    cx,
                                );
                                ed.drag = None;
                            } else if double && ed.document().has_header() {
                                ed.drag = None;
                                ed.start_header_edit(c, window, cx);
                            } else {
                                ed.finish_editing(window, cx);
                                let range = ed.selection.range();
                                if !extend
                                    && !ed.has_multiple_ranges()
                                    && ed.full_cols_selected()
                                    && range.cols().contains(&c)
                                {
                                    let x = f32::from(ev.position.x);
                                    ed.drag = Some(Drag::MoveCols { grab: c, start: x, target: None });
                                } else {
                                    ed.select_cols_to(c, extend, cx);
                                    ed.drag = Some(Drag::Cols);
                                }
                            }
                        }
                        Hit::RowHeader(r) => {
                            ed.finish_editing(window, cx);
                            let range = ed.selection.range();
                            if toggle && geo.cols > 0 {
                                ed.toggle_selection(
                                    CellPos::new(r, ed.selection.active().col),
                                    ContextTarget::Rows,
                                    cx,
                                );
                                ed.drag = None;
                            } else if !extend
                                && !ed.has_multiple_ranges()
                                && ed.full_rows_selected()
                                && range.rows().contains(&r)
                            {
                                let y = f32::from(ev.position.y);
                                ed.drag = Some(Drag::MoveRows { grab: r, start: y, target: None });
                            } else {
                                ed.select_rows_to(r, extend, cx);
                                ed.drag = Some(Drag::Rows);
                            }
                        }
                        Hit::Corner => {
                            ed.finish_editing(window, cx);
                            ed.select_all_cells();
                            cx.notify();
                        }
                        Hit::VScrollbar => {
                            if let Some(thumb) = geo.v_thumb() {
                                if thumb.contains(&ev.position) {
                                    ed.drag = Some(Drag::VThumb { grab: f32::from(ev.position.y - thumb.top()) });
                                } else {
                                    let grab = thumb.size.height / 2.;
                                    ed.set_scroll(ed.scroll_x, geo.scroll_y_for_thumb(ev.position.y - grab));
                                    ed.drag = Some(Drag::VThumb { grab: f32::from(grab) });
                                }
                                cx.notify();
                            }
                        }
                        Hit::HScrollbar => {
                            if let Some(thumb) = geo.h_thumb() {
                                if thumb.contains(&ev.position) {
                                    ed.drag = Some(Drag::HThumb { grab: f32::from(ev.position.x - thumb.left()) });
                                } else {
                                    let grab = thumb.size.width / 2.;
                                    ed.set_scroll(geo.scroll_x_for_thumb(ev.position.x - grab), ed.scroll_y);
                                    ed.drag = Some(Drag::HThumb { grab: f32::from(grab) });
                                }
                                cx.notify();
                            }
                        }
                    }
                    ed.focus(window, cx);
                });
                cx.stop_propagation();
            }
        });

        window.on_mouse_event({
            let editor = self.editor.clone();
            let geo = geo.clone();
            let hitbox = hitbox.clone();
            move |ev: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Right || !hitbox.is_hovered(window) {
                    return;
                }
                let Some(hit) = geo.hit(ev.position) else { return };
                let target = editor.update(cx, |ed, cx| {
                    ed.finish_editing(window, cx);
                    let target = match hit {
                        Hit::Cell(pos) => {
                            if !ed.selection_ranges().any(|range| range.contains(pos)) {
                                ed.select_cell(pos, false, window, cx);
                            }
                            Some(ContextTarget::Cells)
                        }
                        Hit::ColHeader(c) | Hit::ColResize(c) => {
                            if !ed
                                .selection_ranges()
                                .any(|range| range.row_count() == geo.rows && range.cols().contains(&c))
                            {
                                ed.select_cols_to(c, false, cx);
                            }
                            Some(ContextTarget::Cols)
                        }
                        Hit::RowHeader(r) => {
                            if !ed
                                .selection_ranges()
                                .any(|range| range.col_count() == geo.cols && range.rows().contains(&r))
                            {
                                ed.select_rows_to(r, false, cx);
                            }
                            Some(ContextTarget::Rows)
                        }
                        Hit::Corner => {
                            ed.select_all_cells();
                            cx.notify();
                            Some(ContextTarget::Cells)
                        }
                        Hit::Empty | Hit::VScrollbar | Hit::HScrollbar => None,
                    };
                    if let Some(target) = target {
                        ed.context_target = target;
                    }
                    ed.focus(window, cx);
                    target
                });
                if target.is_none() {
                    // Suppress context menu on empty space and scrollbars.
                    cx.stop_propagation();
                }
            }
        });

        window.on_mouse_event({
            let editor = self.editor.clone();
            let geo = geo.clone();
            move |ev: &MouseMoveEvent, phase, _window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let Some(drag) = editor.read(cx).drag else { return };
                if !ev.dragging() {
                    // Release happened outside the window.
                    editor.update(cx, |ed, cx| {
                        ed.drag = None;
                        cx.notify();
                    });
                    return;
                }
                editor.update(cx, |ed, cx| {
                    let (vertical, horizontal) = match drag {
                        Drag::Cells => (true, true),
                        Drag::Rows | Drag::MoveRows { .. } => (true, false),
                        Drag::Cols | Drag::MoveCols { .. } => (false, true),
                        _ => (false, false),
                    };
                    let p = ev.position;
                    let mut dy = 0.;
                    let mut dx = 0.;
                    if vertical {
                        if p.y > geo.body.bottom() {
                            dy = f32::from(p.y - geo.body.bottom());
                        } else if p.y < geo.body.top() {
                            dy = f32::from(p.y - geo.body.top());
                        }
                    }
                    if horizontal {
                        if p.x > geo.body.right() {
                            dx = f32::from(p.x - geo.body.right());
                        } else if p.x < geo.body.left() {
                            dx = f32::from(p.x - geo.body.left());
                        }
                    }
                    if dx != 0. || dy != 0. {
                        ed.set_scroll(ed.scroll_x + dx, ed.scroll_y + dy as f64);
                    }
                    let geo = geo.with_scroll(ed.scroll_x, ed.scroll_y);
                    match drag {
                        Drag::Cells => {
                            let bounds = ed.document().bounds();
                            ed.selection.move_to(geo.cell_at(p), true, bounds);
                        }
                        Drag::Rows => ed.select_rows_to(geo.row_at(p.y), true, cx),
                        Drag::Cols => ed.select_cols_to(geo.col_at(p.x), true, cx),
                        Drag::MoveRows { grab, start, target } => {
                            let y = f32::from(p.y);
                            let moving = target.is_some() || (y - start).abs() > Metrics::MOVE_THRESHOLD;
                            let target = moving.then(|| geo.row_boundary_at(p.y));
                            ed.drag = Some(Drag::MoveRows { grab, start, target });
                        }
                        Drag::MoveCols { grab, start, target } => {
                            let x = f32::from(p.x);
                            let moving = target.is_some() || (x - start).abs() > Metrics::MOVE_THRESHOLD;
                            let target = moving.then(|| geo.col_boundary_at(p.x));
                            ed.drag = Some(Drag::MoveCols { grab, start, target });
                        }
                        Drag::VThumb { grab } => {
                            let y = geo.scroll_y_for_thumb(p.y - px(grab));
                            ed.set_scroll(ed.scroll_x, y);
                        }
                        Drag::HThumb { grab } => {
                            let x = geo.scroll_x_for_thumb(p.x - px(grab));
                            ed.set_scroll(x, ed.scroll_y);
                        }
                        Drag::ResizeCol { col, start_x, start_width } => {
                            ed.set_col_width(col, start_width + f32::from(p.x) - start_x);
                        }
                    }
                    cx.notify();
                });
            }
        });

        window.on_mouse_event({
            let editor = self.editor.clone();
            move |ev: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                    return;
                }
                let Some(drag) = editor.read(cx).drag else { return };
                editor.update(cx, |ed, cx| {
                    ed.drag = None;
                    match drag {
                        Drag::MoveRows { grab, target, .. } => ed.drop_rows(grab, target, cx),
                        Drag::MoveCols { grab, target, .. } => ed.drop_cols(grab, target, cx),
                        _ => {}
                    }
                    cx.notify();
                });
            }
        });

        window.on_mouse_event({
            let editor = self.editor.clone();
            move |ev: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !hitbox.should_handle_scroll(window) {
                    return;
                }
                if ev.modifiers.secondary(cx) {
                    let lines = match ev.delta {
                        ScrollDelta::Lines(d) => d.y,
                        ScrollDelta::Pixels(d) => f32::from(d.y) / Metrics::ROW_HEIGHT,
                    };
                    let anchor = point(
                        f32::from(ev.position.x - geo.body.left()).clamp(0., f32::from(geo.body.size.width)),
                        f32::from(ev.position.y - geo.body.top()).clamp(0., f32::from(geo.body.size.height)),
                    );
                    editor.update(cx, |ed, cx| ed.zoom_by_wheel(lines, anchor, cx));
                    cx.stop_propagation();
                    return;
                }
                let delta = ev.delta.pixel_delta(px(geo.row_h));
                let (dx, dy) =
                    if ev.modifiers.shift && delta.x == px(0.) { (delta.y, px(0.)) } else { (delta.x, delta.y) };
                editor.update(cx, |ed, cx| {
                    ed.set_scroll(ed.scroll_x - f32::from(dx), ed.scroll_y - f64::from(dy));
                    cx.notify();
                });
                cx.stop_propagation();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    // Import explicitly: `gpui_kit::*` re-exports GPUI's `test` macro and shadows `#[test]`.
    use std::rc::Rc;

    use fastcsv_core::CellPos;
    use gpui_kit::{Bounds, point, px, size};

    use super::{
        Geometry, Hit, Metrics, Scale, column_letter, display_text, drag_marker_start, explicit_line_count,
        has_line_break, is_web_url, moves, wrap_text, wrapped_row_extra,
    };
    use crate::row_heights::RowHeights;

    #[test]
    fn wrapped_text_keeps_line_breaks() {
        assert_eq!(wrap_text("a\r\nb\rc\nd\te").as_ref(), "a\nb\nc\nd→e");
        assert_eq!(wrap_text("plain").as_ref(), "plain");
        let long = "x".repeat(Metrics::MAX_WRAP_CHARS + 10);
        assert_eq!(wrap_text(&long).chars().count(), Metrics::MAX_WRAP_CHARS + 1);
    }

    #[test]
    fn line_breaks_count_as_lines_in_any_mode() {
        assert!(!has_line_break("one line"));
        assert!(has_line_break("a\rb"));
        assert_eq!(explicit_line_count("one line"), 1);
        assert_eq!(explicit_line_count("a\r\nb\nc"), 3);
        assert_eq!(explicit_line_count("trailing\n"), 2);
    }

    #[test]
    fn wrapped_rows_grow_by_line_up_to_the_cap() {
        assert_eq!(wrapped_row_extra(0, 18.), 0.);
        assert_eq!(wrapped_row_extra(1, 18.), 0.);
        assert_eq!(wrapped_row_extra(3, 18.), 36.);
        assert_eq!(wrapped_row_extra(500, 18.), (Metrics::MAX_WRAP_LINES - 1) as f64 * 18.);
    }

    #[test]
    fn taller_rows_shift_hits_bounds_and_visible_rows() {
        let mut heights = RowHeights::default();
        heights.set_extra(1, 36.);
        let geo = Geometry { heights: Rc::new(heights), ..geometry() };
        // Rows span 0..24, 24..84 and 84..108 below the body top at 26.
        assert_eq!(geo.row_top(2), px(26. + 84.));
        assert_eq!(geo.cell_bounds(CellPos::new(1, 0)).size.height, px(60.));
        assert!(matches!(geo.hit(point(px(45.), px(26. + 80.))), Some(Hit::Cell(CellPos { row: 1, col: 0 }))));
        assert!(matches!(geo.hit(point(px(45.), px(26. + 90.))), Some(Hit::Cell(CellPos { row: 2, col: 0 }))));
        assert!(matches!(geo.hit(point(px(45.), px(26. + 110.))), Some(Hit::Empty)));
        assert_eq!(geo.row_boundary_at(px(26. + 50.)), 1);
        assert_eq!(geo.row_boundary_at(px(26. + 60.)), 2);
        assert_eq!(geo.row_boundary_at(px(26. + 200.)), 3);
        let scrolled = geo.with_scroll(0., 70.);
        assert_eq!(scrolled.visible_rows(), 1..3);
        assert_eq!(scrolled.row_at(px(26.)), 1);
    }

    #[test]
    fn letters() {
        assert_eq!(column_letter(0), "A");
        assert_eq!(column_letter(25), "Z");
        assert_eq!(column_letter(26), "AA");
        assert_eq!(column_letter(701), "ZZ");
        assert_eq!(column_letter(702), "AAA");
    }

    #[test]
    fn display() {
        assert_eq!(display_text("a\r\nb\tc").as_ref(), "a↵b→c");
    }

    #[test]
    fn highlights_only_complete_web_urls() {
        for value in ["https://example.com/path?q=1", " HTTP://localhost:8000 ", "https://例.jp/"] {
            assert!(is_web_url(value), "{value}");
        }
        for value in ["See https://example.com", "https://", "https://example.com more", "file:///tmp/data.csv"] {
            assert!(!is_web_url(value), "{value}");
        }
    }

    #[test]
    fn drag_marker_centers_on_its_gap_even_at_viewport_edges() {
        let start = |edge| drag_marker_start(px(edge), px(20.), px(80.), px(2.));
        assert_eq!(start(20.), Some(px(19.)));
        assert_eq!(start(40.), Some(px(39.)));
        assert_eq!(start(80.), Some(px(79.)));
        assert_eq!(start(19.), None);
        assert_eq!(start(81.), None);
    }

    #[test]
    fn drop_gaps_at_or_inside_the_source_do_not_move() {
        assert!(moves(2..5, 0));
        assert!(moves(2..5, 7));
        for insertion in 2..=5 {
            assert!(!moves(2..5, insertion));
        }
    }

    fn geometry() -> Geometry {
        let body = Bounds::new(point(px(40.), px(26.)), size(px(400.), px(300.)));
        Geometry {
            body,
            header: Bounds::from_corners(point(px(40.), px(0.)), point(px(440.), px(26.))),
            gutter: Bounds::from_corners(point(px(0.), px(26.)), point(px(40.), px(326.))),
            corner: Bounds::from_corners(point(px(0.), px(0.)), point(px(40.), px(26.))),
            v_track: Bounds::from_corners(point(px(440.), px(26.)), point(px(452.), px(326.))),
            h_track: Bounds::from_corners(point(px(40.), px(326.)), point(px(440.), px(338.))),
            col_x: Rc::from([0., 100., 150.]),
            scroll_x: 0.,
            scroll_y: 0.,
            row_h: 24.,
            heights: Rc::default(),
            rows: 3,
            cols: 2,
            max_scroll_x: 0.,
            max_scroll_y: 0.,
        }
    }

    #[test]
    fn clicks_outside_the_data_hit_nothing() {
        let geo = geometry();
        let at = |x: f32, y: f32| geo.hit(point(px(x), px(y)));
        assert!(matches!(at(45., 30.), Some(Hit::Cell(CellPos { row: 0, col: 0 }))));
        assert!(matches!(at(189., 26. + 24. * 2. + 1.), Some(Hit::Cell(CellPos { row: 2, col: 1 }))));
        assert!(matches!(at(45., 26. + 24. * 3. + 1.), Some(Hit::Empty)));
        assert!(matches!(at(40. + 150. + 10., 30.), Some(Hit::Empty)));
        assert!(matches!(at(60., 10.), Some(Hit::ColHeader(0))));
        assert!(matches!(at(300., 10.), Some(Hit::Empty)));
        assert!(matches!(at(10., 30.), Some(Hit::RowHeader(0))));
        assert!(matches!(at(10., 200.), Some(Hit::Empty)));
        assert_eq!(geo.cell_at(point(px(300.), px(300.))), CellPos::new(2, 1));
    }

    #[test]
    fn drop_positions_snap_to_the_nearest_boundary() {
        let geo = geometry();
        assert_eq!(geo.col_boundary_at(px(40. + 40.)), 0);
        assert_eq!(geo.col_boundary_at(px(40. + 60.)), 1);
        assert_eq!(geo.col_boundary_at(px(40. + 140.)), 2);
        assert_eq!(geo.col_boundary_at(px(400.)), 2);
        assert_eq!(geo.col_boundary_at(px(0.)), 0);
        assert_eq!(geo.row_boundary_at(px(26. + 13.)), 1);
        assert_eq!(geo.row_boundary_at(px(26. + 11.)), 0);
        assert_eq!(geo.row_boundary_at(px(300.)), 3);
    }

    #[test]
    fn thumbs_stay_inside_the_inset_rail_and_map_back_to_scroll() {
        let mut geo = geometry();
        geo.rows = 1000;
        geo.max_scroll_y = 1000. * 24. - 300.;
        let rail = geo.v_rail();
        assert_eq!(rail.left(), geo.v_track.left() + px(Metrics::THUMB_INSET));
        assert_eq!(rail.size.width, geo.v_track.size.width - px(Metrics::THUMB_INSET * 2.));

        for scroll in [0., geo.max_scroll_y / 2., geo.max_scroll_y] {
            let geo = geo.with_scroll(0., scroll);
            let thumb = geo.v_thumb().unwrap();
            assert!(thumb.top() >= rail.top() && thumb.bottom() <= rail.bottom() + px(0.01), "{thumb:?}");
            assert!((geo.scroll_y_for_thumb(thumb.top()) - scroll).abs() < 1., "scroll {scroll}");
        }
    }

    #[test]
    fn scale_rounds_to_whole_pixels() {
        let s = Scale::new(1.1);
        assert_eq!(s.row_h, 26.);
        assert_eq!(s.width(100.), 110.);
        assert_eq!(Scale::new(1.0).row_h, Metrics::ROW_HEIGHT);
    }
}
