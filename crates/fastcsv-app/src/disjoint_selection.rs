use fastcsv_core::{CellPos, CellRange, Selection};

fn intersection(a: CellRange, b: CellRange) -> Option<CellRange> {
    let start = CellPos::new(a.start.row.max(b.start.row), a.start.col.max(b.start.col));
    let end = CellPos::new(a.end.row.min(b.end.row), a.end.col.min(b.end.col));
    (start.row <= end.row && start.col <= end.col).then_some(CellRange { start, end })
}

fn subtract(range: CellRange, target: CellRange, out: &mut Vec<CellRange>) {
    let Some(overlap) = intersection(range, target) else {
        out.push(range);
        return;
    };
    let mut push = |top, left, bottom, right| {
        out.push(CellRange { start: CellPos::new(top, left), end: CellPos::new(bottom, right) });
    };
    if range.start.row < overlap.start.row {
        push(range.start.row, range.start.col, overlap.start.row - 1, range.end.col);
    }
    if overlap.end.row < range.end.row {
        push(overlap.end.row + 1, range.start.col, range.end.row, range.end.col);
    }
    if range.start.col < overlap.start.col {
        push(overlap.start.row, range.start.col, overlap.end.row, overlap.start.col - 1);
    }
    if overlap.end.col < range.end.col {
        push(overlap.start.row, overlap.end.col + 1, overlap.end.row, range.end.col);
    }
}

/// Ctrl-click toggles the whole target. Keep the stored rectangles disjoint so bulk operations
/// visit each cell once, even when the target intersects earlier clicks.
pub fn toggle(primary: &mut Selection, extra: &mut Vec<CellRange>, target: Selection) {
    let clicked = target.range();
    let selected = std::iter::once(primary.range()).chain(extra.iter().copied());
    let covered = selected
        .clone()
        .filter_map(|range| intersection(range, clicked))
        .map(|range| range.cell_count())
        .fold(0usize, usize::saturating_add);
    let mut remainder = Vec::new();
    for range in selected {
        subtract(range, clicked, &mut remainder);
    }
    if covered == clicked.cell_count()
        && let Some(range) = remainder.pop()
    {
        let active = primary.active();
        if range.contains(active) {
            *primary = Selection { active, anchor: range.start, head: range.end };
        } else if let Some(index) = remainder.iter().position(|range| range.contains(active)) {
            let active_range = std::mem::replace(&mut remainder[index], range);
            *primary = Selection { active, anchor: active_range.start, head: active_range.end };
        } else {
            *primary = Selection { active: range.start, anchor: range.start, head: range.end };
        }
    } else {
        // Leave a focusable cell if the user toggles the final selection.
        *primary = target;
    }
    *extra = remainder;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_a_cell_inside_a_rectangle_keeps_every_other_cell() {
        let mut primary = Selection::at(CellPos::new(0, 0));
        primary.head = CellPos::new(2, 2);
        let mut extra = Vec::new();
        let center = CellPos::new(1, 1);
        toggle(&mut primary, &mut extra, Selection::at(center));
        let ranges: Vec<_> = std::iter::once(primary.range()).chain(extra.iter().copied()).collect();
        for row in 0..3 {
            for col in 0..3 {
                let pos = CellPos::new(row, col);
                assert_eq!(ranges.iter().filter(|range| range.contains(pos)).count(), usize::from(pos != center));
            }
        }
        toggle(&mut primary, &mut extra, Selection::at(center));
        assert_eq!(primary.active(), center);
        assert_eq!(extra.iter().map(CellRange::cell_count).sum::<usize>(), 8);
    }
}
