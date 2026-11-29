//! Invertible edit operations and undo/redo history.

use crate::{
    document::{ColId, RowId},
    selection::CellPos,
};

/// Single-cell edit; `None` clears the overlay (reverts to source).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellChange {
    pub row: RowId,
    pub col: ColId,
    pub old: Option<Box<str>>,
    pub new: Option<Box<str>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    SetCells(Vec<CellChange>),
    InsertRows {
        at: usize,
        ids: Vec<RowId>,
    },
    /// Removes rows from display order while keeping their IDs and overlays for undo.
    DeleteRows {
        at: usize,
        ids: Vec<RowId>,
    },
    InsertCols {
        at: usize,
        ids: Vec<ColId>,
    },
    /// Removes columns from display order while keeping their IDs and overlays for undo.
    DeleteCols {
        at: usize,
        ids: Vec<ColId>,
    },
    SetHeader {
        on: bool,
    },
    /// Explicit order: retain Orig(0)'s data position (or its deletion).
    /// Before indexing, `at` is where append_index will first append Orig(0).
    SetHeaderAt {
        on: bool,
        at: Option<usize>,
    },
}

impl Op {
    pub fn inverse(self) -> Op {
        match self {
            Op::SetCells(changes) => Op::SetCells(
                changes
                    .into_iter()
                    .rev()
                    .map(|c| CellChange { row: c.row, col: c.col, old: c.new, new: c.old })
                    .collect(),
            ),
            Op::InsertRows { at, ids } => Op::DeleteRows { at, ids },
            Op::DeleteRows { at, ids } => Op::InsertRows { at, ids },
            Op::InsertCols { at, ids } => Op::DeleteCols { at, ids },
            Op::DeleteCols { at, ids } => Op::InsertCols { at, ids },
            Op::SetHeader { on } => Op::SetHeader { on: !on },
            Op::SetHeaderAt { on, at } => Op::SetHeaderAt { on: !on, at },
        }
    }
}

/// Single undo unit; `before`/`after` are the cursor positions restored on undo/redo.
#[derive(Clone, Debug)]
pub struct Transaction {
    pub ops: Vec<Op>,
    pub before: CellPos,
    pub after: CellPos,
    /// Saving would write the same file before and after it (e.g. a header toggle that leaves row zero
    /// first), so undoing, redoing or adding it never makes the document unsaved.
    pub keeps_output: bool,
}

impl Transaction {
    pub fn inverse(self) -> Transaction {
        Transaction {
            ops: self.ops.into_iter().rev().map(Op::inverse).collect(),
            before: self.after,
            after: self.before,
            keeps_output: self.keeps_output,
        }
    }
}

#[derive(Debug)]
pub struct UndoStack {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    /// Undo depth at the last save, or `None` once a new edit diverges past it.
    saved_depth: Option<usize>,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), saved_depth: Some(0) }
    }
}

impl UndoStack {
    pub fn push(&mut self, tx: Transaction) {
        if let Some(depth) = self.saved_depth
            && depth > self.undo.len()
        {
            // The save point is on the redo branch being discarded. When every step back to it kept the
            // output, the current state writes the same file, so it becomes the save point instead.
            self.saved_depth = self.keeps_output_to(depth).then_some(self.undo.len());
        }
        self.redo.clear();
        self.undo.push(tx);
    }

    pub fn pop_undo(&mut self) -> Option<Transaction> {
        self.undo.pop()
    }

    pub fn push_redo(&mut self, tx: Transaction) {
        self.redo.push(tx);
    }

    pub fn pop_redo(&mut self) -> Option<Transaction> {
        self.redo.pop()
    }

    pub fn push_undo_keep_redo(&mut self, tx: Transaction) {
        self.undo.push(tx);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_depth.is_none_or(|depth| !self.keeps_output_to(depth))
    }

    /// Whether every transaction between the current state and undo depth `depth` keeps the output.
    fn keeps_output_to(&self, depth: usize) -> bool {
        let len = self.undo.len();
        if depth <= len {
            self.undo[depth..].iter().all(|tx| tx.keeps_output)
        } else {
            // Undone transactions sit on top of the redo stack, the most recently undone last.
            let steps = depth - len;
            steps <= self.redo.len() && self.redo[self.redo.len() - steps..].iter().all(|tx| tx.keeps_output)
        }
    }

    pub fn mark_saved(&mut self) {
        self.saved_depth = Some(self.undo.len());
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transaction(n: usize) -> Transaction {
        Transaction {
            ops: vec![Op::SetHeader { on: n.is_multiple_of(2) }],
            before: CellPos::new(n, 1),
            after: CellPos::new(n + 1, 2),
            keeps_output: false,
        }
    }

    fn output_keeping(n: usize) -> Transaction {
        Transaction { keeps_output: true, ..transaction(n) }
    }

    #[test]
    fn transactions_that_keep_the_output_never_make_it_dirty() {
        let mut stack = UndoStack::default();
        stack.push(output_keeping(0));
        assert!(!stack.is_dirty());
        stack.push(transaction(1));
        assert!(stack.is_dirty());
        stack.push(output_keeping(2));
        assert!(stack.is_dirty(), "an earlier real edit still differs from the save");

        stack.mark_saved();
        stack.push(output_keeping(3));
        assert!(!stack.is_dirty());
        // Undo back across the save point: one output-keeping step, then a real edit.
        for expected_dirty in [false, false, true] {
            let tx = stack.pop_undo().unwrap();
            stack.push_redo(tx);
            assert_eq!(stack.is_dirty(), expected_dirty);
        }
    }

    #[test]
    fn discarding_an_output_keeping_redo_branch_keeps_the_save_point() {
        let mut stack = UndoStack::default();
        stack.push(transaction(0));
        stack.push(output_keeping(1));
        stack.mark_saved();
        let tx = stack.pop_undo().unwrap();
        stack.push_redo(tx);
        assert!(!stack.is_dirty());
        stack.push(output_keeping(2));
        assert_eq!(stack.saved_depth, Some(1), "the state before the push writes the saved file");
        assert!(!stack.is_dirty());

        // A real edit on the discarded branch still invalidates the save point.
        stack.push(transaction(3));
        stack.mark_saved();
        let tx = stack.pop_undo().unwrap();
        stack.push_redo(tx);
        stack.push(output_keeping(4));
        assert_eq!(stack.saved_depth, None);
        assert!(stack.is_dirty());
    }

    #[test]
    fn save_point_is_invalidated_when_new_edit_discards_its_redo_branch() {
        let mut stack = UndoStack::default();
        assert_eq!(stack.saved_depth, Some(0));
        assert!(!stack.is_dirty());
        stack.push(transaction(0));
        stack.push(transaction(1));
        stack.mark_saved();
        assert_eq!(stack.saved_depth, Some(2));
        assert!(!stack.is_dirty());
        let tx = stack.pop_undo().unwrap();
        stack.push_redo(tx);
        assert!(stack.is_dirty());
        assert!(stack.can_redo());
        stack.push(transaction(2));
        assert_eq!(stack.saved_depth, None);
        assert!(stack.is_dirty());
        assert!(!stack.can_redo());
        let tx = stack.pop_undo().unwrap();
        stack.push_redo(tx);
        let tx = stack.pop_redo().unwrap();
        stack.push_undo_keep_redo(tx);
        assert_eq!(stack.undo.len(), 2);
        assert!(stack.is_dirty()); // the old numerical depth is no longer a save point
        stack.mark_saved();
        assert_eq!(stack.saved_depth, Some(2));
        assert!(!stack.is_dirty());
        stack.clear();
        assert_eq!(stack.saved_depth, Some(0));
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());
        assert!(!stack.is_dirty());
    }

    #[test]
    fn undo_redo_can_cross_save_point_without_invalidating_it() {
        let mut stack = UndoStack::default();
        stack.push(transaction(0));
        stack.mark_saved();
        stack.push(transaction(1));
        for expected_dirty in [false, true] {
            let tx = stack.pop_undo().unwrap();
            stack.push_redo(tx);
            assert_eq!(stack.is_dirty(), expected_dirty);
            assert_eq!(stack.saved_depth, Some(1));
        }
        for expected_dirty in [false, true] {
            let tx = stack.pop_redo().unwrap();
            stack.push_undo_keep_redo(tx);
            assert_eq!(stack.is_dirty(), expected_dirty);
            assert_eq!(stack.saved_depth, Some(1));
        }
        assert!(stack.pop_redo().is_none());
    }

    #[test]
    fn every_operation_inverse_and_transaction_order_are_exact() {
        let changes = vec![
            CellChange { row: RowId::Orig(2), col: ColId::New(1), old: None, new: Some("first".into()) },
            CellChange { row: RowId::Orig(2), col: ColId::New(1), old: Some("first".into()), new: Some("last".into()) },
        ];
        let ops = vec![
            Op::SetCells(changes.clone()),
            Op::InsertRows { at: 2, ids: vec![RowId::New(0), RowId::Orig(3)] },
            Op::DeleteRows { at: 1, ids: vec![RowId::Orig(4)] },
            Op::InsertCols { at: 3, ids: vec![ColId::New(0)] },
            Op::DeleteCols { at: 0, ids: vec![ColId::Orig(0)] },
            Op::SetHeader { on: true },
            Op::SetHeaderAt { on: true, at: Some(2) },
            Op::SetHeaderAt { on: false, at: None },
        ];
        for op in &ops {
            assert_eq!(op.clone().inverse().inverse(), *op);
        }
        assert_eq!(
            ops[0].clone().inverse(),
            Op::SetCells(vec![
                CellChange {
                    row: RowId::Orig(2),
                    col: ColId::New(1),
                    old: Some("last".into()),
                    new: Some("first".into())
                },
                CellChange { row: RowId::Orig(2), col: ColId::New(1), old: Some("first".into()), new: None },
            ])
        );
        let tx =
            Transaction { ops: ops.clone(), before: CellPos::new(2, 3), after: CellPos::new(4, 5), keeps_output: true };
        let inverse = tx.clone().inverse();
        assert_eq!(inverse.before, tx.after);
        assert_eq!(inverse.after, tx.before);
        assert!(inverse.keeps_output);
        assert_eq!(inverse.ops, ops.into_iter().rev().map(Op::inverse).collect::<Vec<_>>());
        assert_eq!(inverse.inverse().ops, tx.ops);
    }
}
