//! Row offsets for grids whose rows can differ in height (wrapped columns).
//!
//! Every row is the base height unless it was measured taller; only those extras are stored. They live
//! in blocks of `BLOCK` rows with a Fenwick tree over the block totals, so a row's offset and the row at
//! an offset stay fast for millions of rows while only the rows that were drawn are ever measured.

use std::collections::BTreeMap;

const BLOCK: usize = 1024;

#[derive(Clone, Debug, Default)]
pub struct RowHeights {
    /// Extra height beyond the base row height, by block and then by row within the block.
    blocks: Vec<BTreeMap<u16, f64>>,
    /// Fenwick tree over the block totals (1-based, `tree[0]` unused).
    tree: Vec<f64>,
    /// Number of rows with an extra height.
    len: usize,
}

impl RowHeights {
    /// Whether every row has the base height, so offsets are a plain multiplication.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Extra height of `row` beyond the base height.
    pub fn extra(&self, row: usize) -> f64 {
        self.blocks.get(row / BLOCK).and_then(|b| b.get(&((row % BLOCK) as u16))).copied().unwrap_or(0.)
    }

    /// Sets the extra height of `row`. Returns whether it changed.
    pub fn set_extra(&mut self, row: usize, extra: f64) -> bool {
        let extra = extra.max(0.);
        let old = self.extra(row);
        if old == extra {
            return false;
        }
        let block = row / BLOCK;
        self.ensure_blocks(block + 1);
        let key = (row % BLOCK) as u16;
        if extra == 0. {
            self.blocks[block].remove(&key);
            self.len -= 1;
        } else if self.blocks[block].insert(key, extra).is_none() {
            self.len += 1;
        }
        self.add_to_block(block, extra - old);
        true
    }

    /// Sum of the extra heights of the rows before `row`.
    pub fn extra_before(&self, row: usize) -> f64 {
        if self.is_empty() {
            return 0.;
        }
        let block = row / BLOCK;
        let mut sum = self.blocks_before(block.min(self.blocks.len()));
        if let Some(b) = self.blocks.get(block) {
            sum += b.range(..(row % BLOCK) as u16).map(|(_, &e)| e).sum::<f64>();
        }
        sum
    }

    /// Top offset of `row` when unmeasured rows are `base` tall.
    pub fn y_of(&self, row: usize, base: f64) -> f64 {
        row as f64 * base + self.extra_before(row)
    }

    /// Height of `row` when unmeasured rows are `base` tall.
    pub fn height(&self, row: usize, base: f64) -> f64 {
        base + self.extra(row)
    }

    /// The row (of `rows`) containing offset `y`, clamped to the first and last row.
    pub fn row_at(&self, y: f64, base: f64, rows: usize) -> usize {
        if rows == 0 {
            return 0;
        }
        if self.is_empty() {
            return ((y.max(0.) / base) as usize).min(rows - 1);
        }
        // The last row whose top is at or above `y`; offsets grow with the row index.
        let (mut lo, mut hi) = (0, rows);
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if self.y_of(mid, base) <= y {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// Fractional row position of offset `y` (`12.5` = halfway into row 12).
    pub fn position_of(&self, y: f64, base: f64, rows: usize) -> f64 {
        if rows == 0 {
            return 0.;
        }
        let row = self.row_at(y, base, rows);
        let top = self.y_of(row, base);
        row as f64 + ((y - top) / self.height(row, base)).clamp(0., 1.)
    }

    /// Offset of the fractional row position `pos`; the inverse of [`Self::position_of`].
    pub fn offset_of(&self, pos: f64, base: f64) -> f64 {
        let pos = pos.max(0.);
        let row = pos.floor() as usize;
        self.y_of(row, base) + (pos - row as f64) * self.height(row, base)
    }

    fn ensure_blocks(&mut self, n: usize) {
        if self.blocks.len() >= n {
            return;
        }
        self.blocks.resize_with(n, BTreeMap::new);
        // Rebuild the tree for the new size; growing is rare (only when a later block is first measured).
        self.tree = vec![0.; n + 1];
        for block in 0..n {
            let total: f64 = self.blocks[block].values().sum();
            if total != 0. {
                self.add_to_block(block, total);
            }
        }
    }

    fn add_to_block(&mut self, block: usize, delta: f64) {
        let mut i = block + 1;
        while i < self.tree.len() {
            self.tree[i] += delta;
            i += i.isolate_lowest_one();
        }
    }

    /// Sum of the totals of blocks `0..block`.
    fn blocks_before(&self, block: usize) -> f64 {
        let mut sum = 0.;
        let mut i = block.min(self.tree.len().saturating_sub(1));
        while i > 0 {
            sum += self.tree[i];
            i -= i.isolate_lowest_one();
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::{BLOCK, RowHeights};

    #[test]
    fn empty_heights_are_a_plain_multiplication() {
        let h = RowHeights::default();
        assert!(h.is_empty());
        assert_eq!(h.y_of(10, 24.), 240.);
        assert_eq!(h.row_at(239.9, 24., 100), 9);
        assert_eq!(h.row_at(240., 24., 100), 10);
        assert_eq!(h.row_at(1e9, 24., 100), 99);
        assert_eq!(h.row_at(-5., 24., 100), 0);
    }

    #[test]
    fn offsets_and_lookup_round_trip_across_blocks() {
        let mut h = RowHeights::default();
        let rows = 10 * BLOCK + 7;
        for row in [0, 3, BLOCK - 1, BLOCK, 5 * BLOCK + 2, rows - 1] {
            assert!(h.set_extra(row, 18. * (row % 5 + 1) as f64));
        }
        let base = 24.;
        let mut y = 0.;
        for row in 0..rows {
            assert_eq!(h.y_of(row, base), y, "row {row}");
            assert_eq!(h.row_at(y, base, rows), row);
            assert_eq!(h.row_at(y + h.height(row, base) - 0.01, base, rows), row);
            y += h.height(row, base);
        }
        assert_eq!(h.y_of(rows, base), y);
    }

    #[test]
    fn setting_back_to_zero_and_overwriting_keep_totals_right() {
        let mut h = RowHeights::default();
        h.set_extra(2, 36.);
        h.set_extra(2000, 18.);
        assert!(!h.set_extra(2, 36.), "unchanged");
        h.set_extra(2, 18.);
        assert_eq!(h.extra_before(3000), 36.);
        h.set_extra(2, 0.);
        h.set_extra(2000, 0.);
        assert!(h.is_empty());
        assert_eq!(h.extra_before(3000), 0.);
    }

    #[test]
    fn fractional_positions_invert() {
        let mut h = RowHeights::default();
        h.set_extra(1, 48.);
        let base = 24.;
        // Row 1 spans 24..96, so 60 is halfway through it.
        assert_eq!(h.position_of(60., base, 10), 1.5);
        assert_eq!(h.offset_of(1.5, base), 60.);
        assert_eq!(h.offset_of(h.position_of(130., base, 10), base), 130.);
    }
}
