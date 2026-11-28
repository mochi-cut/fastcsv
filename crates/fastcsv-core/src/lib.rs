//! UI-independent CSV document model.

pub mod dialect;
pub mod document;
pub mod edit;
pub mod error;
pub mod index;
pub mod parse;
pub mod search;
pub mod selection;
pub mod source;
pub mod tsv;
pub mod writer;

pub use dialect::{Dialect, Encoding, LineEnding};
pub use document::{ColId, Document, Editing, RowId, RowRef, Snapshot};
pub use edit::{Op, Transaction};
pub use error::SaveError;
pub use index::{IndexChunk, Indexer};
pub use search::{FindResult, Matcher, SearchQuery};
pub use selection::{Bounds, CellPos, CellRange, Selection};
pub use source::Source;
