//! Keybinding precedence: `CellEditor > Input` (and sibling `> Input` scopes) override `gpui-component`'s `"Input"` bindings.

use std::path::PathBuf;

use gpui_kit::{Action, App, KeyBinding, NoAction, actions, component::input};

use crate::file_state::TextWrap;

pub const WORKSPACE: &str = "Workspace";
pub const EDITOR: &str = "CsvEditor";
pub const GRID: &str = "Grid";
pub const CELL_EDITOR: &str = "CellEditor";
/// Wraps the multi-line edit box in the cell preview bar.
pub const CELL_PREVIEW: &str = "CellPreview";
pub const FIND_BAR: &str = "FindBar";
pub const FIND_QUERY: &str = "FindQuery";
pub const REPLACE_QUERY: &str = "ReplaceQuery";
pub const GOTO_LINE: &str = "GoToLine";
pub const NAME_BOX: &str = "NameBox";

actions!(
    workspace,
    [NewFile, NewWindow, Open, Save, SaveAs, CloseTab, CloseAllTabs, CopyFullPath, NextTab, PrevTab, ClearRecent, Exit]
);

/// Opens an entry from File > Open Recent; menu-only, so it is not loadable from keymap JSON.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct OpenRecent {
    pub path: PathBuf,
}

/// Sets how the selected columns show text wider than the column; from the column header menu only.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = csv_editor, no_json)]
pub struct SetTextWrap {
    pub wrap: TextWrap,
}

actions!(
    view,
    [ZoomIn, ZoomOut, ResetZoom, ThemeSystem, ThemeLight, ThemeDark, LanguageSystem, LanguageEnglish, LanguageJapanese]
);

actions!(
    csv_editor,
    [
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        SelectUp,
        SelectDown,
        SelectLeft,
        SelectRight,
        MoveToEdgeUp,
        MoveToEdgeDown,
        MoveToEdgeLeft,
        MoveToEdgeRight,
        SelectToEdgeUp,
        SelectToEdgeDown,
        SelectToEdgeLeft,
        SelectToEdgeRight,
        MoveToRowStart,
        MoveToStart,
        MoveToEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        SelectAll,
        SelectRows,
        SelectColumns,
        EditCell,
        /// Edits the active cell in the preview bar, where line breaks can be typed.
        EditInPreview,
        ClearAndEdit,
        ClearCells,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        InsertRowAbove,
        InsertRowBelow,
        DeleteRows,
        InsertColumnLeft,
        InsertColumnRight,
        DeleteColumns,
        MoveColumnsLeft,
        MoveColumnsRight,
        MoveRowsUp,
        MoveRowsDown,
        ToggleHeader,
        ToggleCellPreview,
        OpenFind,
        OpenReplace,
        FindNext,
        FindPrev,
        OpenGoToLine,
        ConfirmNameBox,
        CancelNameBox,
        CloseBar,
        KeepMyChanges,
    ]
);

actions!(find_bar, [ToggleCaseSensitive, ToggleWholeCell, ToggleRegex, ReplaceNext, ReplaceAll, ConfirmGoToLine]);

actions!(cell_editor, [CommitDown, CommitUp, CommitRight, CommitLeft, CommitEdit, CancelEdit, BreakLine]);

pub fn bind_keys(cx: &mut App) {
    let ws = Some(WORKSPACE);
    let grid = Some(GRID);
    let cell_input = Some("CellEditor > Input");
    let preview_input = Some("CellPreview > Input");
    let find_query = Some("FindQuery > Input");
    let replace_query = Some("ReplaceQuery > Input");
    let bar_input = Some("FindBar > Input");
    let goto_input = Some("GoToLine > Input");
    let name_box_input = Some("NameBox > Input");
    cx.bind_keys([
        KeyBinding::new("ctrl-n", NewFile, ws),
        KeyBinding::new("ctrl-shift-n", NewWindow, ws),
        KeyBinding::new("ctrl-o", Open, ws),
        KeyBinding::new("ctrl-s", Save, ws),
        KeyBinding::new("ctrl-shift-s", SaveAs, ws),
        KeyBinding::new("ctrl-w", CloseTab, ws),
        KeyBinding::new("ctrl-shift-w", CloseAllTabs, ws),
        KeyBinding::new("alt-shift-c", CopyFullPath, ws),
        KeyBinding::new("ctrl-q", Exit, ws),
        KeyBinding::new("ctrl-tab", NextTab, ws),
        KeyBinding::new("ctrl-shift-tab", PrevTab, ws),
        // On Windows, shifted symbols arrive as the shifted char (US Ctrl+Shift+= and JIS Ctrl+Shift+; -> "ctrl-+"; JIS Ctrl+Shift+- -> "ctrl-=").
        // Unshifted "ctrl-;" covers the JIS `;+` key. The last binding registered is shown in menus.
        KeyBinding::new("ctrl-+", ZoomIn, ws),
        KeyBinding::new("ctrl-;", ZoomIn, ws),
        KeyBinding::new("ctrl-=", ZoomIn, ws),
        KeyBinding::new("ctrl--", ZoomOut, ws),
        KeyBinding::new("ctrl-0", ResetZoom, ws),
        // The workspace handles these, and the find bar lives outside `CsvEditor`, so bind them where they
        // keep working while its inputs have focus.
        KeyBinding::new("ctrl-f", OpenFind, ws),
        KeyBinding::new("ctrl-h", OpenReplace, ws),
        KeyBinding::new("f3", FindNext, ws),
        KeyBinding::new("shift-f3", FindPrev, ws),
        KeyBinding::new("ctrl-g", OpenGoToLine, ws),
        KeyBinding::new("up", MoveUp, grid),
        KeyBinding::new("down", MoveDown, grid),
        KeyBinding::new("left", MoveLeft, grid),
        KeyBinding::new("right", MoveRight, grid),
        KeyBinding::new("enter", MoveDown, grid),
        KeyBinding::new("shift-enter", MoveUp, grid),
        KeyBinding::new("tab", MoveRight, grid),
        KeyBinding::new("shift-tab", MoveLeft, grid),
        KeyBinding::new("shift-up", SelectUp, grid),
        KeyBinding::new("shift-down", SelectDown, grid),
        KeyBinding::new("shift-left", SelectLeft, grid),
        KeyBinding::new("shift-right", SelectRight, grid),
        KeyBinding::new("ctrl-up", MoveToEdgeUp, grid),
        KeyBinding::new("ctrl-down", MoveToEdgeDown, grid),
        KeyBinding::new("ctrl-left", MoveToEdgeLeft, grid),
        KeyBinding::new("ctrl-right", MoveToEdgeRight, grid),
        KeyBinding::new("ctrl-shift-up", SelectToEdgeUp, grid),
        KeyBinding::new("ctrl-shift-down", SelectToEdgeDown, grid),
        KeyBinding::new("ctrl-shift-left", SelectToEdgeLeft, grid),
        KeyBinding::new("ctrl-shift-right", SelectToEdgeRight, grid),
        KeyBinding::new("home", MoveToRowStart, grid),
        KeyBinding::new("ctrl-home", MoveToStart, grid),
        KeyBinding::new("ctrl-end", MoveToEnd, grid),
        KeyBinding::new("pageup", PageUp, grid),
        KeyBinding::new("pagedown", PageDown, grid),
        KeyBinding::new("shift-pageup", SelectPageUp, grid),
        KeyBinding::new("shift-pagedown", SelectPageDown, grid),
        KeyBinding::new("ctrl-a", SelectAll, grid),
        KeyBinding::new("shift-space", SelectRows, grid),
        KeyBinding::new("ctrl-space", SelectColumns, grid),
        KeyBinding::new("escape", CloseBar, grid),
        KeyBinding::new("f2", EditCell, grid),
        KeyBinding::new("shift-f2", EditInPreview, grid),
        KeyBinding::new("delete", ClearCells, grid),
        KeyBinding::new("backspace", ClearAndEdit, grid),
        KeyBinding::new("ctrl-c", Copy, grid),
        KeyBinding::new("ctrl-x", Cut, grid),
        KeyBinding::new("ctrl-v", Paste, grid),
        KeyBinding::new("ctrl-z", Undo, grid),
        KeyBinding::new("ctrl-shift-z", Redo, grid),
        // Registered last so Ctrl+Y takes precedence and is shown in menus.
        KeyBinding::new("ctrl-y", Redo, grid),
        KeyBinding::new("ctrl-enter", InsertRowBelow, grid),
        KeyBinding::new("ctrl-shift-enter", InsertRowAbove, grid),
        KeyBinding::new("ctrl-shift-k", DeleteRows, grid),
        // Adding Alt to a row binding gives its column counterpart.
        KeyBinding::new("ctrl-alt-enter", InsertColumnRight, grid),
        KeyBinding::new("ctrl-alt-shift-enter", InsertColumnLeft, grid),
        KeyBinding::new("ctrl-alt-shift-k", DeleteColumns, grid),
        KeyBinding::new("alt-up", MoveRowsUp, grid),
        KeyBinding::new("alt-down", MoveRowsDown, grid),
        KeyBinding::new("alt-left", MoveColumnsLeft, grid),
        KeyBinding::new("alt-right", MoveColumnsRight, grid),
        KeyBinding::new("ctrl-shift-h", ToggleHeader, grid),
        KeyBinding::new("ctrl-shift-u", ToggleCellPreview, grid),
        KeyBinding::new("enter", CommitDown, cell_input),
        KeyBinding::new("shift-enter", CommitUp, cell_input),
        KeyBinding::new("tab", CommitRight, cell_input),
        KeyBinding::new("shift-tab", CommitLeft, cell_input),
        KeyBinding::new("escape", CancelEdit, cell_input),
        // Alt+Enter breaks the line in a cell, as in a spreadsheet (not in a header name).
        KeyBinding::new("alt-enter", BreakLine, cell_input),
        // The preview bar's edit box: Enter or Esc commits and returns to the grid, Shift+Enter or Alt+Enter
        // breaks the line, and the cell editor's Tab moves do nothing here.
        KeyBinding::new("enter", CommitEdit, preview_input),
        KeyBinding::new("escape", CommitEdit, preview_input),
        KeyBinding::new("tab", NoAction, preview_input),
        KeyBinding::new("shift-tab", NoAction, preview_input),
        KeyBinding::new("shift-enter", input::Enter { secondary: false, shift: false }, preview_input),
        KeyBinding::new("alt-enter", input::Enter { secondary: false, shift: false }, preview_input),
        KeyBinding::new("enter", FindNext, find_query),
        KeyBinding::new("shift-enter", FindPrev, find_query),
        KeyBinding::new("enter", ReplaceNext, replace_query),
        KeyBinding::new("ctrl-alt-enter", ReplaceAll, bar_input),
        KeyBinding::new("escape", CloseBar, bar_input),
        KeyBinding::new("escape", CloseBar, Some(FIND_BAR)),
        KeyBinding::new("alt-c", ToggleCaseSensitive, Some(FIND_BAR)),
        KeyBinding::new("alt-w", ToggleWholeCell, Some(FIND_BAR)),
        KeyBinding::new("alt-r", ToggleRegex, Some(FIND_BAR)),
        KeyBinding::new("enter", ConfirmGoToLine, goto_input),
        KeyBinding::new("escape", CloseBar, goto_input),
        KeyBinding::new("enter", ConfirmNameBox, name_box_input),
        KeyBinding::new("escape", CancelNameBox, name_box_input),
    ]);
}
