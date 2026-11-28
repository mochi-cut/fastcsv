//! Display-coordinate selection model.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellPos {
    pub row: usize,
    pub col: usize,
}

impl CellPos {
    pub const fn new(row: usize, col: usize) -> Self {
        Self { row, col }
    }
}

/// Normalized inclusive range (`start <= end`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRange {
    pub start: CellPos,
    pub end: CellPos,
}

impl CellRange {
    pub fn new(a: CellPos, b: CellPos) -> Self {
        Self {
            start: CellPos::new(a.row.min(b.row), a.col.min(b.col)),
            end: CellPos::new(a.row.max(b.row), a.col.max(b.col)),
        }
    }

    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.start.row..=self.end.row
    }

    pub fn cols(&self) -> std::ops::RangeInclusive<usize> {
        self.start.col..=self.end.col
    }

    pub fn row_count(&self) -> usize {
        self.end.row - self.start.row + 1
    }

    pub fn col_count(&self) -> usize {
        self.end.col - self.start.col + 1
    }

    pub fn cell_count(&self) -> usize {
        self.row_count().saturating_mul(self.col_count())
    }

    pub fn contains(&self, p: CellPos) -> bool {
        self.rows().contains(&p.row) && self.cols().contains(&p.col)
    }

    pub fn is_single(&self) -> bool {
        self.start == self.end
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub rows: usize,
    pub cols: usize,
}

impl Bounds {
    fn clamp(&self, p: CellPos) -> CellPos {
        CellPos::new(p.row.min(self.rows.saturating_sub(1)), p.col.min(self.cols.saturating_sub(1)))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Focused cell for editing; stays within the range.
    pub active: CellPos,
    /// Fixed corner of the range.
    pub anchor: CellPos,
    /// Moving corner extended by Shift navigation.
    pub head: CellPos,
}

impl Selection {
    pub fn at(p: CellPos) -> Self {
        Self { active: p, anchor: p, head: p }
    }

    pub fn range(&self) -> CellRange {
        CellRange::new(self.anchor, self.head)
    }

    pub fn active(&self) -> CellPos {
        self.active
    }

    pub fn move_to(&mut self, p: CellPos, extend: bool, bounds: Bounds) {
        let p = bounds.clamp(p);
        if extend {
            self.head = p;
        } else {
            *self = Self::at(p);
        }
    }

    pub fn move_by(&mut self, d_row: isize, d_col: isize, extend: bool, bounds: Bounds) {
        let from = if extend { self.head } else { self.active };
        let to = CellPos::new(from.row.saturating_add_signed(d_row), from.col.saturating_add_signed(d_col));
        self.move_to(to, extend, bounds);
    }

    /// Jumps to the grid edge along `(d_row, d_col)`. TODO: stop at non-empty data boundaries.
    pub fn move_to_edge(&mut self, d_row: isize, d_col: isize, extend: bool, bounds: Bounds) {
        let from = if extend { self.head } else { self.active };
        let last_row = bounds.rows.saturating_sub(1);
        let last_col = bounds.cols.saturating_sub(1);
        let row = match d_row.signum() {
            -1 => 0,
            1 => last_row,
            _ => from.row,
        };
        let col = match d_col.signum() {
            -1 => 0,
            1 => last_col,
            _ => from.col,
        };
        self.move_to(CellPos::new(row, col), extend, bounds);
    }

    pub fn select_all(&mut self, bounds: Bounds) {
        self.anchor = CellPos::new(0, 0);
        self.head = bounds.clamp(CellPos::new(usize::MAX, usize::MAX));
    }

    pub fn select_rows(&mut self, bounds: Bounds) {
        let r = self.range();
        self.anchor = CellPos::new(r.start.row, 0);
        self.head = CellPos::new(r.end.row, bounds.cols.saturating_sub(1));
    }

    pub fn select_cols(&mut self, bounds: Bounds) {
        let r = self.range();
        self.anchor = CellPos::new(0, r.start.col);
        self.head = CellPos::new(bounds.rows.saturating_sub(1), r.end.col);
    }

    pub fn clamp(&mut self, bounds: Bounds) {
        self.active = bounds.clamp(self.active);
        self.anchor = bounds.clamp(self.anchor);
        self.head = bounds.clamp(self.head);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Bounds = Bounds { rows: 10, cols: 5 };

    #[test]
    fn move_and_extend() {
        let mut s = Selection::default();
        s.move_by(1, 1, false, B);
        assert_eq!(s, Selection::at(CellPos::new(1, 1)));
        s.move_by(2, 1, true, B);
        assert_eq!(s.active(), CellPos::new(1, 1));
        assert_eq!(s.range(), CellRange::new(CellPos::new(1, 1), CellPos::new(3, 2)));
        s.move_by(-1, 0, false, B);
        assert_eq!(s, Selection::at(CellPos::new(0, 1)));
    }

    #[test]
    fn clamps() {
        let mut s = Selection::default();
        s.move_by(-5, -5, false, B);
        assert_eq!(s.active(), CellPos::new(0, 0));
        s.move_by(100, 100, false, B);
        assert_eq!(s.active(), CellPos::new(9, 4));
    }

    #[test]
    fn edges_and_all() {
        let mut s = Selection::at(CellPos::new(3, 2));
        s.move_to_edge(1, 0, true, B);
        assert_eq!(s.range(), CellRange::new(CellPos::new(3, 2), CellPos::new(9, 2)));
        s.select_all(B);
        assert_eq!(s.range().cell_count(), 50);
    }

    #[test]
    fn whole_rows_and_cols() {
        let mut s = Selection::at(CellPos::new(3, 2));
        s.select_rows(B);
        assert_eq!(s.range(), CellRange::new(CellPos::new(3, 0), CellPos::new(3, 4)));
        let mut s = Selection::at(CellPos::new(3, 2));
        s.select_cols(B);
        assert_eq!(s.range(), CellRange::new(CellPos::new(0, 2), CellPos::new(9, 2)));
    }
}
