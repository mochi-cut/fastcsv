use gpui_kit::{Action, App, Menu, MenuItem, component::GlobalState};

use crate::{
    actions::*,
    i18n::Language,
    recent::RecentFiles,
    settings::{Settings, ThemeChoice},
};

pub fn delete_rows_label(multiple: bool) -> String {
    if multiple { tr!("menu.table.delete_rows") } else { tr!("menu.table.delete_row") }
}

pub fn delete_columns_label(multiple: bool) -> String {
    if multiple { tr!("menu.table.delete_columns") } else { tr!("menu.table.delete_column") }
}

fn recent_menu(cx: &App) -> Menu {
    let paths = RecentFiles::get(cx).paths();
    let items = if paths.is_empty() {
        vec![MenuItem::action(tr!("menu.file.no_recent"), ClearRecent).disabled(true)]
    } else {
        paths
            .iter()
            .map(|path| MenuItem::action(path.display().to_string(), OpenRecent { path: path.clone() }))
            .chain([MenuItem::separator(), MenuItem::action(tr!("menu.file.clear_recent"), ClearRecent)])
            .collect()
    };
    Menu::new(tr!("menu.file.open_recent")).items(items)
}

pub fn app_menus(cx: &App) -> Vec<Menu> {
    let settings = Settings::get(cx);
    let theme = settings.theme;
    let language = settings.language;
    vec![
        Menu::new(tr!("menu.file")).items([
            MenuItem::action(tr!("menu.file.new_file"), NewFile),
            MenuItem::action(tr!("menu.file.new_window"), NewWindow),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.file.open"), Open),
            MenuItem::submenu(recent_menu(cx)),
            MenuItem::action(tr!("menu.file.save"), Save),
            MenuItem::action(tr!("menu.file.save_as"), SaveAs),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.file.exit"), Exit),
        ]),
        Menu::new(tr!("menu.edit")).items([
            MenuItem::action(tr!("menu.edit.undo"), Undo),
            MenuItem::action(tr!("menu.edit.redo"), Redo),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.edit.cut"), Cut),
            MenuItem::action(tr!("menu.edit.copy"), Copy),
            MenuItem::action(tr!("menu.edit.paste"), Paste),
            MenuItem::action(tr!("menu.edit.clear"), ClearCells),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.edit.select_all"), SelectAll),
            MenuItem::action(tr!("menu.edit.select_rows"), SelectRows),
            MenuItem::action(tr!("menu.edit.select_columns"), SelectColumns),
        ]),
        Menu::new(tr!("menu.search")).items([
            MenuItem::action(tr!("menu.search.find"), OpenFind),
            MenuItem::action(tr!("menu.search.replace"), OpenReplace),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.search.go_to_line"), OpenGoToLine),
        ]),
        Menu::new(tr!("menu.table")).items([
            MenuItem::action(tr!("menu.table.insert_row_above"), InsertRowAbove),
            MenuItem::action(tr!("menu.table.insert_row_below"), InsertRowBelow),
            MenuItem::action(tr!("menu.table.delete_row"), DeleteRows),
            MenuItem::action(tr!("menu.table.move_rows_up"), MoveRowsUp),
            MenuItem::action(tr!("menu.table.move_rows_down"), MoveRowsDown),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.table.insert_column_left"), InsertColumnLeft),
            MenuItem::action(tr!("menu.table.insert_column_right"), InsertColumnRight),
            MenuItem::action(tr!("menu.table.delete_column"), DeleteColumns),
            MenuItem::action(tr!("menu.table.move_columns_left"), MoveColumnsLeft),
            MenuItem::action(tr!("menu.table.move_columns_right"), MoveColumnsRight),
        ]),
        Menu::new(tr!("menu.view")).items([
            MenuItem::action(tr!("menu.view.zoom_in"), ZoomIn),
            MenuItem::action(tr!("menu.view.zoom_out"), ZoomOut),
            MenuItem::action(tr!("menu.view.zoom_reset"), ResetZoom),
            MenuItem::action(tr!("menu.view.autofit"), AutoFitColumns),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new(tr!("menu.view.theme")).items([
                MenuItem::action(tr!("menu.view.theme.system"), ThemeSystem).checked(theme == ThemeChoice::System),
                MenuItem::action(tr!("menu.view.theme.light"), ThemeLight).checked(theme == ThemeChoice::Light),
                MenuItem::action(tr!("menu.view.theme.dark"), ThemeDark).checked(theme == ThemeChoice::Dark),
            ])),
            // Endonyms so users can switch back even from an unfamiliar language.
            MenuItem::submenu(Menu::new(tr!("menu.view.language")).items([
                MenuItem::action(tr!("menu.view.language.system"), LanguageSystem).checked(language == Language::Auto),
                MenuItem::action("English", LanguageEnglish).checked(language == Language::En),
                MenuItem::action("日本語", LanguageJapanese).checked(language == Language::Ja),
            ])),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.view.next_tab"), NextTab),
            MenuItem::action(tr!("menu.view.prev_tab"), PrevTab),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.view.header_row"), ToggleHeader),
        ]),
    ]
}

/// Shortcut text shown in the menu instead of the bound keystroke, for keys whose raw name reads poorly
/// (zoom is bound to Ctrl+= and Ctrl+-); worded the way Windows apps such as Notepad show them.
pub fn shortcut_label(action: &dyn Action) -> Option<&'static str> {
    let action = action.as_any();
    if action.is::<ZoomIn>() {
        Some("Ctrl+Plus")
    } else if action.is::<ZoomOut>() {
        Some("Ctrl+Minus")
    } else {
        None
    }
}

pub fn install(cx: &mut App) {
    let owned = app_menus(cx).into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
    let menus = app_menus(cx);
    cx.set_menus(menus);
}
