# Core test suite

Run `cargo test -p fastcsv-core` and `cargo check --workspace --all-targets`.
Filesystem fixtures use `tempfile`; property tests set `failure_persistence:
None`, so no regression or scratch files are created in the repository.
Property seeds are fixed at `0xFA57_C5A0`. The shared index helper passes the
dialect's encoding to `Indexer::with_encoding`, including malformed input that
cannot reliably be encoding-sniffed.

## Coverage

- `tests/proptest_core.rs`: 32 generated ragged datasets, each crossed with all
  four delimiters, three encodings, both header modes, and both final-newline
  modes (1,536 combinations). Every combination checks budgets 1–7, a generated
  medium budget, the full input, and `usize::MAX`. Independent fixture encoding
  provides expected cells, field counts, BOM offsets, and row starts. Untouched
  output must be byte-identical and reload to the same values.
- Two further property suites run 64 histories each, up to 39 operations per
  history, across the same encodings/delimiters and generated LF/CRLF line
  endings. Histories combine repeated and
  multi-cell writes, header edits/toggles, row/column insertion/deletion/moves,
  undo/redo branches, and optional real saves. Captured intermediate states
  check every undo/redo depth, including invalidated save points. Frozen
  snapshots are reread and rewritten after each later operation. Writer stats
  must match a fresh three-byte-budget index.
- All three property suites also write every untouched dataset and every
  history step with each other delimiter: the output must re-index to its
  stats and reload under the new delimiter to exactly what the same-delimiter
  output reloads to.
- `tests/delimiter_conversion.rs`: exact converted bytes for comma/tab both
  ways (new/old delimiters, quotes, newlines, needless quotes, empty fields,
  lenient quotes), edits with inserted/deleted/moved rows and columns,
  Shift_JIS pipe/comma sources, BOM, CRLF, missing final newline and a bare
  empty final record. `Document::save_as` conversion reopens with the new
  delimiter, keeps saving with it and clears undo, while unchanged delimiters
  keep undo. A tab-separated `.csv` saved onto itself converts both in memory
  and mapped. On Windows, a delete-denying handle drives the conversion
  through the rename fallback (`Busy`, then a failed second rename that
  reopens the source). Loading, unencodable and I/O failures leave the
  document, its delimiter and the files untouched.
- `tests/document_edges.rs`: partial indexing/progress, BOM boundaries,
  streaming append after structural edits, explicit-order header toggle
  inverses, and header toggles before the first chunk in both directions.
  These check header names, exact data rows, physical row-zero membership,
  serialized output, and repeated undo/redo, including an already explicit
  order with inserted rows and undo before chunks arrive. A further case
  materializes explicit order after an identity header toggle. Also covers
  repeated cell writes, zero counts, extreme positions/counts, empty dimensions,
  and final empty records.
- `tests/save_edges.rs`: every `SaveError` variant, fields/display/error sources,
  failed-save cleanup and original-file preservation, save-point divergence,
  BOM/Save As, ragged output, empty/deleted documents, and short-write/flush
  failures. `Busy` uses a Windows handle denying delete sharing, a mapped
  source, and a retained snapshot; it exercises the real rename-failure path
  without timing or permission assumptions. That test is Windows-specific.
- `tests/search_selection_tsv.rs`: cancellation before scanning 4,096 data
  rows, multiline literal/regex whole-cell matching, zero-width replacements,
  search after structural edits and header exclusion, inclusive ranges,
  reverse/zero-bound selections, and exact TSV escaping/terminators.
- `tests/parse_source_edges.rs`: encoding-aware spans/scanning/writing,
  multibyte lookahead at EOF, malformed Shift_JIS leads before newlines with
  pipe delimiters (two indexed and parsed rows at every byte budget), UTF-8
  continuation bytes before pipes, lenient parsing, and
  owned/mapped/empty/error source paths.
- Module tests cover the actual 64 KiB UTF-8/Shift_JIS sample boundary,
  even/odd Shift_JIS lead runs, numeric header heuristics, blank/BOM-only input,
  and the private undo stack's `saved_depth` transitions and operation inverses.
  Header toggles must retain `RowOrder::Identity` and record only `SetHeader`
  before/after indexing and through undo/redo. Cell batches must merge into a
  trailing `SetCells` across data/header calls, keep structural operation
  boundaries, and invert repeated writes exactly. Scanner/parser tests cover
  orphaned Shift_JIS leads before newlines, quotes, and EOF. Delimiter sniffing
  includes single-column `ポ\nポ\n` and comma-separated `ポポ,a\nポポ,b\n`:
  phantom pipe fields would win outright without the encoding-aware fix.

## Bugs reproduced and fixed

| Location / root cause | Impact and correction | Regression |
| --- | --- | --- |
| `dialect.rs::field_counts`, `index.rs::Scanner::scan`, `parse.rs::split_fields` matched `0x7C` without considering encoding. | CP932 `ポ` (`83 7C`) created phantom pipe fields, corrupted values, and biased delimiter sniffing even in comma files. Encoding-aware constructors/splitting skip valid Shift_JIS character pairs; existing UTF-8 APIs remain available. `Indexer::new` infers encoding for pipes; `Document` and the shared test index helper pass their known encoding explicitly. | All-dialect property; `shift_jis_pipe_trails_are_not_delimiters` includes cases where phantom pipes strictly outscore the true delimiter; direct scanner/parser/writer regression. |
| Scanner/parser skipped two bytes on any Shift_JIS lead, without validating its follower. | A malformed lead before LF swallowed the row boundary in pipe-delimited input. Both paths now skip a pair only when the follower is in `0x40..=0x7E` or `0x80..=0xFC`; orphaned leads advance one byte. | `orphaned_shift_jis_lead_before_newline_does_not_merge_rows`; `orphaned_shift_jis_leads_before_newlines_and_quotes_keep_field_boundaries`; `malformed_shift_jis_before_newline_keeps_two_indexed_and_parsed_rows`. |
| `index.rs::Scanner::scan` finalized an unterminated last record only when the requested budget end equaled EOF. | Pair lookahead could reach EOF before the budget end, causing `Indexer` to report completion without the final field count. Finalize using the actual scanner position and source length. This also fixes the existing escaped-quote-at-EOF case in lenient CSV. | `scanner_lookahead_at_eof_still_finalizes_the_last_row`; one-byte-budget property. |
| `document.rs::Editing::set_header` unconditionally materialized explicit order, while header inverses did not account for index chunks arriving later. | Toggling an identity document allocated O(N) row storage. After toggling with an empty index, undo could duplicate or lose `Orig(0)`. Identity toggles now record only `SetHeader` and update `skip`. Explicit toggles record `SetHeaderAt` with the exact position or deletion; before indexing they retain the append position after inserted rows. Application defers row membership to `append_index` until row zero exists, then undo/redo uses that saved position. | `header_toggles_keep_identity_order_before_and_after_indexing`; both empty-identity regressions; `empty_explicit_index_header_toggles_restore_loaded_row_zero_in_both_directions`; `identity_header_history_survives_later_explicit_order_and_index_chunks`; existing moved/deleted-row regression and history properties. |
| `document.rs::Editing::{set_cells,set_header_cells}` previously calculated changes against the pre-batch overlay; the sequential fix then allocated and cloned a singleton `Vec` per cell. | A final write restoring the original value must remove the overlay. A shared single-cell helper applies each change immediately, and the change is pushed directly into the trailing `SetCells` vector (created once per consecutive group). This preserves input-order reads and undo/redo without per-cell vector allocation/cloning. | `repeated_cells_in_one_batch_can_finish_at_the_original_value`; `cell_batches_merge_across_calls_but_keep_structural_operation_boundaries`; exact final-value assertions in LF/CRLF edit properties. |
| `document.rs::Editing::{insert_rows,insert_cols}` recorded empty operations. | Inserting zero items dirtied the document and could discard a redo/save branch. Return before recording zero-count insertions. | `zero_count_and_out_of_bounds_operations_do_not_create_history`. |
| `document.rs::Editing::{delete_rows,delete_cols,move_rows,move_cols}` computed unchecked `start + count`. | Extreme positions/counts panicked in debug builds and wrapped in release builds. Use saturating addition before clamping to dimensions. | Zero/out-of-bounds and saturating-count tests. |
| `writer.rs::write_snapshot` emitted a zero-byte final empty record and reported zero fields for zero-column records. | A final blank row without a terminator disappeared; returned statistics disagreed with re-indexing. Emit a quoted empty value when needed and report at least one field for each physical CSV record. | `writer_stats_describe_zero_column_and_final_empty_rows`; history stats property. |

## Preserved behavior and format limits

- Headers refer to physical `Orig(0)`, even if it was moved or previously
  deleted from the data view. The fix preserves that existing API behavior and
  makes its undo/redo exact. Inserted rows do not become headers automatically.
- CSV cannot encode a zero-column record distinctly from a one-empty-field
  record, nor preserve unused column dimensions after deleting every record.
  The model retains those dimensions until reload; writer statistics describe
  the physical output. Preserving dimensions across reload would require a
  format/design decision, so no metadata or speculative API change was added.
- `regex` does not support lookahead: `(?=a)` is asserted to return its exact
  diagnostic. Supported zero-width patterns (`^`, `$`, `a*`, word boundaries)
  have exact replacement assertions. Multiline `.` follows standard regex
  semantics; `(?s)` explicitly enables matching newlines. The existing
  whole-cell implementation passes multiline and boundary regressions.
- `append_index` still appends original rows according to the current header
  flag. Header history now accounts for that membership when undo/redo crosses
  the first chunk; `append_index` itself and failed-save temp cleanup are
  unchanged and retain their regression coverage.
- Of the requested Japanese examples, `ポ` has a pipe trail byte in CP932;
  `構` and `聴` are included as additional multibyte cases without asserting
  that their trail bytes are `0x7C`.
