use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::Arc,
};

use fastcsv_core::{Dialect, Document};
use gpui_kit::{
    assets::IconName,
    component::{Icon, TITLE_BAR_HEIGHT, TitleBar, menu::ContextMenuExt as _},
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    actions::*,
    editor::{CsvEditor, DiskStamp, EditorEvent, SelectionStats},
    file_state::{FileStates, FileView},
    find::FindState,
    i18n::{self, Language},
    menu_bar::{DocumentMenuState, MenuBar, menu_item_with_shortcut},
    menus,
    palette::{self, Palette},
    recent::{self, RecentFiles},
    session::Session,
    settings::{self, Settings, ThemeChoice},
    single_instance::RequestReceiver,
};

/// Filled dot marking a tab with unsaved changes; the bundled Lucide set has no filled circle.
const UNSAVED_DOT_SVG: &[u8] = include_bytes!("../icons/unsaved-dot.svg");

fn unsaved_dot() -> Icon {
    Icon::default().data(UNSAVED_DOT_SVG).size(px(14.))
}

/// Pointer travel before a pressed tab starts being carried; less than this is a plain click.
const TAB_DRAG_THRESHOLD: f32 = 4.;

/// A tab held down with the mouse. Once `moving`, a copy of it follows the pointer along the tab bar
/// and a glowing line marks where it will be inserted on release.
#[derive(Clone, Copy, Debug)]
struct TabDrag {
    index: usize,
    /// Pointer x minus the tab's left edge when it was pressed, so the carried copy stays under the pointer.
    grab: Pixels,
    start: Pixels,
    x: Pixels,
    moving: bool,
}

/// The gap (0 = before the first tab, `tabs.len()` = after the last) the tab at `index` would be inserted
/// into when its carried copy has its left edge at `left`, or `None` when that gap is on either side of
/// the tab itself. The carried copy's middle decides, not the pointer, so the line follows the tab as
/// drawn whichever spot on it was grabbed: it moves past a neighbor once its middle passes the neighbor's.
fn drop_slot(tabs: &[Bounds<Pixels>], index: usize, left: Pixels) -> Option<usize> {
    let mid = left + tabs.get(index)?.size.width / 2.;
    let slot = tabs.iter().take_while(|b| b.center().x < mid).count();
    (slot != index && slot != index + 1).then_some(slot)
}

/// Opens `path` in the header mode it was last viewed with, if known, else in the default mode.
fn open_document(path: &Path, has_header: Option<bool>) -> anyhow::Result<Document> {
    Ok(match has_header {
        Some(has_header) => Document::open_with_header(path, has_header)?,
        None => Document::open(path)?,
    })
}

pub struct Workspace {
    tabs: Vec<Entity<CsvEditor>>,
    active: usize,
    tab_drag: Option<TabDrag>,
    /// Each tab's bounds as last painted, for deciding when a dragged tab has passed a neighbor.
    tab_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    focus_handle: FocusHandle,
    /// Focus target when no tab is open; shares editor key contexts so menu shortcuts still display.
    empty_focus: FocusHandle,
    message: Option<SharedString>,
    opening: Vec<PathBuf>,
    /// Guards against opening multiple native file dialogs concurrently.
    dialog_open: bool,
    menu_bar: Entity<MenuBar>,
    pub(crate) find: FindState,
    /// The tabs as last written to `session.json`, or `None` when this window does not own the session.
    session: Option<Session>,
    /// Set while the last session's tabs are reopening, so a partial tab list is never saved.
    restoring: bool,
    _open_requests_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    /// Opens `paths`, after the tabs of `session` when given; with `session`, this window also keeps
    /// `session.json` up to date as tabs open, close and move.
    pub fn new(
        paths: Vec<PathBuf>,
        session: Option<Session>,
        open_requests: Option<RequestReceiver>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            if Settings::get(cx).theme == ThemeChoice::System {
                palette::apply_theme(ThemeChoice::System, window, cx);
            }
        });
        let focus_handle = cx.focus_handle();
        // Clicking bare chrome (the cell preview bar, tab strip, status bar) focuses the workspace root,
        // which sits outside every editor key context; hand focus back so grid shortcuts keep working.
        let forward_focus = cx.on_focus(&focus_handle, window, Self::focus_content);
        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            tab_drag: None,
            tab_bounds: Rc::default(),
            focus_handle,
            empty_focus: cx.focus_handle(),
            message: None,
            opening: Vec::new(),
            dialog_open: false,
            menu_bar: MenuBar::new(cx),
            find: FindState::default(),
            session: session.clone(),
            restoring: false,
            _open_requests_task: None,
            _subscriptions: vec![appearance, forward_focus],
        };
        window.focus(&this.empty_focus, cx);
        match session.filter(|s| !s.tabs.is_empty()) {
            Some(last) => this.restore_session(last, paths, window, cx),
            None => {
                for path in paths {
                    this.open_path(path, window, cx);
                }
            }
        }
        if let Some(mut rx) = open_requests {
            this._open_requests_task = Some(cx.spawn_in(window, async move |this, cx| {
                while let Some(req) = rx.recv().await {
                    if this.update_in(cx, |this, window, cx| this.handle_open_request(req.paths, window, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        window.on_window_should_close(cx, {
            let ws = cx.entity().downgrade();
            move |window, cx| match ws.upgrade() {
                Some(ws) => {
                    let tabs = ws.update(cx, |this, cx| {
                        this.finish_active_edit(window, cx);
                        this.tabs.clone()
                    });
                    Self::confirm_quit(&tabs, window, cx)
                }
                None => true,
            }
        });
        this
    }

    fn handle_open_request(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for path in paths {
            self.open_path(path, window, cx);
        }
        window.activate_window();
        cx.activate(true);
    }

    fn finish_active_edit(&self, window: &mut Window, cx: &mut App) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |ed, cx| ed.finish_editing(window, cx));
        }
    }

    fn exit(&mut self, _: &Exit, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_active_edit(window, cx);
        if Self::confirm_quit(&self.tabs, window, cx) {
            cx.quit();
        }
    }

    /// Returns `true` if safe to quit immediately; otherwise prompts asynchronously and returns `false`.
    fn confirm_quit(tabs: &[Entity<CsvEditor>], window: &mut Window, cx: &mut App) -> bool {
        let dirty = tabs.iter().filter(|t| t.read(cx).is_dirty()).count();
        if dirty == 0 {
            Self::remember_views(tabs, cx);
            return true;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("prompt.quit", count = dirty),
            None,
            &[PromptButton::new(tr!("prompt.quit_confirm")), PromptButton::cancel(tr!("prompt.cancel"))],
            cx,
        );
        let tabs = tabs.to_vec();
        cx.spawn(async move |cx| {
            if answer.await == Ok(0) {
                cx.update(|cx| {
                    Self::remember_views(&tabs, cx);
                    cx.quit();
                });
            }
        })
        .detach();
        false
    }

    /// Remembers how each of `tabs` is viewed, so reopening its file later restores it.
    fn remember_views(tabs: &[Entity<CsvEditor>], cx: &mut App) {
        let views: Vec<_> = tabs
            .iter()
            .filter_map(|t| {
                let ed = t.read(cx);
                Some((ed.path()?, ed.view_state()))
            })
            .collect();
        if views.is_empty() {
            return;
        }
        FileStates::update(cx, |states| {
            let mut changed = false;
            for (path, view) in views {
                changed |= states.record(&path, view);
            }
            changed
        });
    }

    pub(crate) fn active_editor(&self) -> Option<&Entity<CsvEditor>> {
        self.tabs.get(self.active)
    }

    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let key = recent::file_key(&path);
        if let Some(i) = self.tab_index_of(&path, cx) {
            self.remember(&path, cx);
            self.activate(i, window, cx);
            return;
        }
        if self.opening.iter().any(|p| recent::file_key(p) == key) {
            return;
        }
        self.opening.push(path.clone());
        self.message = Some(tr!("msg.opening", path = path.display().to_string()).into());
        cx.notify();
        let view = FileStates::get(cx).view(&path).cloned();
        let task = cx.background_spawn({
            let path = path.clone();
            let has_header = view.as_ref().map(|v| v.has_header);
            async move {
                let doc = open_document(&path, has_header)?;
                let stamp = DiskStamp::of(&path);
                anyhow::Ok((doc, stamp))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.opening.retain(|p| *p != path);
                match result {
                    Ok((doc, stamp)) => {
                        let editor = this.new_editor(doc, stamp, view, cx);
                        this.tabs.push(editor);
                        this.message = None;
                        this.remember(&path, cx);
                        this.activate(this.tabs.len() - 1, window, cx);
                    }
                    Err(e) => {
                        this.message = Some(tr!("msg.open_failed", error = format!("{e:#}")).into());
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Creates the tab's editor, restoring `view` (opened with `open_document` using the same view).
    fn new_editor(
        &mut self,
        doc: Document,
        stamp: Option<DiskStamp>,
        view: Option<FileView>,
        cx: &mut Context<Self>,
    ) -> Entity<CsvEditor> {
        let editor = cx.new(|cx| {
            let mut ed = CsvEditor::new(doc, stamp, cx);
            if let Some(view) = view {
                ed.restore_view(view, cx);
            }
            ed
        });
        self._subscriptions.push(cx.subscribe(&editor, |this, editor, _: &EditorEvent, cx| {
            this.on_editor_changed(&editor, cx);
            cx.notify();
        }));
        self._subscriptions.push(cx.observe(&editor, |_, _, cx| cx.notify()));
        editor
    }

    fn tab_index_of(&self, path: &Path, cx: &App) -> Option<usize> {
        let key = recent::file_key(path);
        self.tabs.iter().position(|t| t.read(cx).path().as_deref().is_some_and(|p| recent::file_key(p) == key))
    }

    /// Reopens the last session's tabs in their saved order, then opens `then_open` (the files given on
    /// the command line) after them. Files that can no longer be opened are left out.
    fn restore_session(&mut self, last: Session, then_open: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.restoring = true;
        let Session { tabs, active } = last;
        let views: Vec<Option<FileView>> = tabs.iter().map(|p| FileStates::get(cx).view(p).cloned()).collect();
        let task = cx.background_spawn(async move {
            tabs.into_iter()
                .zip(views)
                .enumerate()
                .filter_map(|(i, (path, view))| match open_document(&path, view.as_ref().map(|v| v.has_header)) {
                    Ok(doc) => Some((i == active, doc, DiskStamp::of(&path), view)),
                    Err(e) => {
                        log::warn!("not restoring {}: {e:#}", path.display());
                        None
                    }
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = task.await;
            this.update_in(cx, |this, window, cx| {
                this.restoring = false;
                let open_before = this.tabs.len();
                let mut restored: Vec<Entity<CsvEditor>> = Vec::new();
                let mut restored_active = 0;
                for (was_active, doc, stamp, view) in opened {
                    // A file opened meanwhile (e.g. forwarded from another launch) keeps its tab.
                    let path = doc.path().map(Path::to_path_buf);
                    if path.as_deref().is_some_and(|p| this.tab_index_of(p, cx).is_some()) {
                        continue;
                    }
                    if was_active {
                        restored_active = restored.len();
                    }
                    let editor = this.new_editor(doc, stamp, view, cx);
                    restored.push(editor);
                }
                log::info!("restored {} tab(s) from the last session", restored.len());
                let count = restored.len();
                this.tabs.splice(0..0, restored);
                if open_before > 0 {
                    // Keep the tab that was opened meanwhile in front.
                    this.active += count;
                    this.activate(this.active, window, cx);
                } else if count > 0 {
                    this.activate(restored_active, window, cx);
                } else {
                    this.persist_session(cx);
                }
                for path in then_open {
                    this.open_path(path, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Writes the open tabs to `session.json` when they differ from what was last written. Only the
    /// window that owns the session does this, and not while it is still restoring it.
    fn persist_session(&mut self, cx: &App) {
        if self.restoring || self.session.is_none() {
            return;
        }
        let current = Session::capture(self.tabs.iter().map(|t| t.read(cx).path()), self.active);
        if self.session.as_ref() != Some(&current) {
            current.save();
            self.session = Some(current);
        }
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.active_editor().cloned();
        if let Some(old) = &old {
            old.update(cx, |ed, cx| ed.finish_editing(window, cx));
        }
        self.active = index.min(self.tabs.len().saturating_sub(1));
        let new = self.active_editor().cloned();
        let tab_changed = old.as_ref() != new.as_ref();
        if tab_changed && let Some(old) = old {
            old.update(cx, |ed, cx| ed.set_search_highlights(Arc::default(), cx));
            Self::remember_views(&[old], cx);
        }
        if let Some(editor) = &new {
            editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        if tab_changed || self.find.needs_sync(new.as_ref().map(Entity::entity_id)) {
            self.sync_find_to_active_tab(cx);
        }
        self.persist_session(cx);
        cx.notify();
    }

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(tr!("dialog.open"))
            .add_filter(tr!("dialog.filter_csv_tsv"), &["csv", "tsv", "tab"])
            .add_filter(tr!("dialog.filter_all"), &["*"])
            .pick_files();
        cx.spawn_in(window, async move |this, cx| {
            let handles = dialog.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.dialog_open = false;
                if let Some(handles) = handles {
                    for handle in handles {
                        this.open_path(handle.path().to_path_buf(), window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        // An empty quoted field gives the new file an editable first cell without a header.
        let doc = Document::from_bytes(b"\"\"".to_vec(), Some(Dialect::default()));
        let editor = self.new_editor(doc, None, None, cx);
        self.tabs.push(editor);
        self.message = None;
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn new_window(&mut self, _: &NewWindow, _: &mut Window, cx: &mut Context<Self>) {
        // A plain invocation opens a separate window and leaves file-open forwarding with the primary instance.
        match std::env::current_exe().and_then(|exe| Command::new(exe).spawn()) {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => {
                self.message = Some(tr!("msg.new_window_failed", error = error.to_string()).into());
                cx.notify();
            }
        }
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        if editor.read(cx).path().is_none() {
            self.save_as(&SaveAs, window, cx);
            return;
        }
        editor.update(cx, |ed, cx| {
            if let Err(e) = ed.save(None, window, cx) {
                ed.set_message(tr!("msg.save_failed", error = i18n::save_error(&e)), cx);
            }
        });
    }

    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        let Some(editor) = self.active_editor().cloned() else { return };
        let (current, delimiter) = {
            let ed = editor.read(cx);
            (ed.path(), ed.document().dialect().delimiter)
        };
        let dir = current
            .as_ref()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let name = current.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let is_tab_ext =
            current.as_deref().and_then(Path::extension).is_some_and(|ext| ext.eq_ignore_ascii_case("tab"));
        let tsv_exts: &[&str] = if is_tab_ext { &["tab", "tsv"] } else { &["tsv", "tab"] };
        let (csv, tsv) = (tr!("dialog.filter_csv"), tr!("dialog.filter_tsv"));

        self.dialog_open = true;
        let builder = rfd::AsyncFileDialog::new().set_parent(window).set_title(tr!("dialog.save_as"));
        // The saved file's extension decides its delimiter, so each format is its own type, the current one
        // first: rfd defaults to the first type's first extension and the Windows dialog then follows
        // whichever type is picked.
        let builder = if delimiter == b'\t' {
            builder.add_filter(tsv, tsv_exts).add_filter(csv, &["csv"])
        } else {
            builder.add_filter(csv, &["csv"]).add_filter(tsv, tsv_exts)
        };
        let mut builder = builder.add_filter(tr!("dialog.filter_all"), &["*"]);
        if dir.is_dir() {
            builder = builder.set_directory(&dir);
        }
        if let Some(name) = name {
            builder = builder.set_file_name(name);
        }
        let dialog = builder.save_file();
        cx.spawn_in(window, async move |this, cx| {
            let handle = dialog.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.dialog_open = false;
                let Some(handle) = handle else { return };
                let path = handle.path().to_path_buf();
                let saved = editor.update(cx, |ed, cx| match ed.save(Some(path.clone()), window, cx) {
                    Ok(()) => true,
                    Err(e) => {
                        ed.set_message(tr!("msg.save_failed", error = i18n::save_error(&e)), cx);
                        false
                    }
                });
                if saved {
                    this.remember(&path, cx);
                    this.persist_session(cx);
                }
            });
        })
        .detach();
    }

    /// Records `path` as the most recently opened file and refreshes File > Open Recent.
    fn remember(&mut self, path: &Path, cx: &mut Context<Self>) {
        if RecentFiles::update(cx, |recent| recent.push(path)) {
            self.reload_menus(cx);
        }
    }

    fn open_recent(&mut self, action: &OpenRecent, window: &mut Window, cx: &mut Context<Self>) {
        let path = action.path.clone();
        if let Err(e) = std::fs::metadata(&path) {
            // Drop entries whose file is gone so the menu does not keep offering them.
            if RecentFiles::update(cx, |recent| recent.remove(&path)) {
                self.reload_menus(cx);
            }
            self.message = Some(tr!("msg.open_failed", error = format!("{}: {e}", path.display())).into());
            cx.notify();
            return;
        }
        self.open_path(path, window, cx);
    }

    fn clear_recent(&mut self, _: &ClearRecent, _: &mut Window, cx: &mut Context<Self>) {
        if RecentFiles::update(cx, RecentFiles::clear) {
            self.reload_menus(cx);
        }
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_index(self.active, window, cx);
    }

    fn close_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.tabs.get(index).cloned() else { return };
        editor.update(cx, |ed, cx| ed.finish_editing(window, cx));
        if !editor.read(cx).is_dirty() {
            self.remove_tabs(&[editor], window, cx);
            return;
        }
        let message = tr!("prompt.close_tab", title = editor.read(cx).title());
        self.confirm_close_tabs(vec![editor], &message, window, cx);
    }

    fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        self.finish_active_edit(window, cx);
        let tabs = self.tabs.clone();
        if !tabs.iter().any(|tab| tab.read(cx).is_dirty()) {
            self.remove_tabs(&tabs, window, cx);
            return;
        }
        self.confirm_close_tabs(tabs, &tr!("prompt.close_all_tabs"), window, cx);
    }

    fn copy_active_tab_path(&mut self, _: &CopyFullPath, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_editor() {
            Self::copy_tab_path(tab, cx);
        }
    }

    fn copy_tab_path(tab: &Entity<CsvEditor>, cx: &mut App) {
        if let Some(path) = tab.read(cx).path().and_then(|path| std::path::absolute(path).ok()) {
            cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
        }
    }

    fn confirm_close_tabs(
        &self,
        tabs: Vec<Entity<CsvEditor>>,
        message: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(
            PromptLevel::Warning,
            message,
            Some(&tr!("prompt.close_tab_detail")),
            &[PromptButton::new(tr!("prompt.close_confirm")), PromptButton::cancel(tr!("prompt.cancel"))],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| this.remove_tabs(&tabs, window, cx));
            }
        })
        .detach();
    }

    fn remove_tabs(&mut self, tabs: &[Entity<CsvEditor>], window: &mut Window, cx: &mut Context<Self>) {
        Self::remember_views(tabs, cx);
        let removed_before_active = self.tabs.iter().take(self.active).filter(|tab| tabs.contains(tab)).count();
        self.tabs.retain(|tab| !tabs.contains(tab));
        self.active -= removed_before_active;
        self.tab_drag = None;
        if self.tabs.is_empty() {
            self.active = 0;
            self.close_bar(window, cx);
            window.focus(&self.empty_focus, cx);
            self.persist_session(cx);
            cx.notify();
        } else {
            self.activate(self.active, window, cx);
        }
    }

    fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let n = self.tabs.len() as isize;
        let next = (self.active as isize + delta).rem_euclid(n) as usize;
        self.activate(next, window, cx);
    }

    fn set_theme(&mut self, choice: ThemeChoice, window: &mut Window, cx: &mut Context<Self>) {
        Settings::update(cx, |s| s.theme = choice);
        palette::apply_theme(choice, window, cx);
        self.reload_menus(cx);
    }

    fn set_language(&mut self, language: Language, window: &mut Window, cx: &mut Context<Self>) {
        Settings::update(cx, |s| s.language = language);
        i18n::apply(language);
        self.message = None;
        for tab in self.tabs.clone() {
            tab.update(cx, |ed, cx| ed.relocalize(window, cx));
        }
        self.relocalize_find(window, cx);
        self.reload_menus(cx);
        cx.refresh_windows();
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let zoom = settings::clamp_zoom(zoom);
        if zoom == Settings::get(cx).zoom {
            return;
        }
        Settings::update(cx, |s| s.zoom = zoom);
        if let Some(editor) = self.active_editor().cloned() {
            editor.update(cx, |ed, cx| {
                ed.sync_zoom(None, cx);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn reload_menus(&mut self, cx: &mut Context<Self>) {
        menus::install(cx);
        self.menu_bar.update(cx, |bar, cx| bar.reload(cx));
        cx.notify();
    }

    /// Self-drawn title bar (Windows, or Linux client-side decorations such as GNOME on Wayland) holding
    /// the app icon and the menus; the rest of it drags the window.
    fn render_title_bar(&self) -> impl IntoElement + use<> {
        let tabs = self.tabs.clone();
        TitleBar::new()
            // Keep the height odd: below the 1px bottom border the content height is then even, so the
            // menus and window control icons center on whole pixels instead of rounding apart.
            .h(TITLE_BAR_HEIGHT + px(3.))
            .on_close_window(move |_, window, cx| {
                if Self::confirm_quit(&tabs, window, cx) {
                    window.remove_window();
                }
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap_2()
                    .child(img(crate::APP_ICON_ASSET).size(px(16.)).flex_none())
                    .child(div().min_w_0().h(px(30.)).child(self.menu_bar.clone())),
            )
    }

    fn render_menu_bar(&self, palette: &Palette) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(30.))
            .px_1()
            .bg(palette.menu_bar)
            .border_b_1()
            .border_color(palette.menu_bar_border)
            .child(self.menu_bar.clone())
    }

    fn render_tabs(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = *palette;
        self.tab_bounds.borrow_mut().resize(self.tabs.len(), Bounds::default());
        let carried = self.tab_drag.filter(|d| d.moving);
        let drag_overlay = carried.and_then(|drag| self.render_tab_drag(drag, &palette, cx));
        let workspace = cx.entity().downgrade();
        div()
            .id("tabs")
            .flex()
            .flex_none()
            .h(px(34.))
            .bg(palette.tab_bar)
            .overflow_x_scroll()
            .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                let ed = tab.read(cx);
                let active = i == self.active;
                let title = ed.title();
                let dirty = ed.is_dirty();
                let group = SharedString::from(format!("tab-{i}"));
                let layer = || div().absolute().inset_0().flex().items_center().justify_center();
                let close_icon = layer().child(Icon::new(IconName::Close).size(px(14.)));
                let dot = layer().text_color(palette.tab_active_foreground).child(unsaved_dot());
                let close = div()
                    .id(("close", i))
                    .relative()
                    .flex_none()
                    .size(px(22.))
                    .rounded_sm()
                    .text_color(palette.muted_foreground)
                    .hover(|d| d.bg(palette.hover).text_color(palette.hover_foreground))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if !this.tab_drag.is_some_and(|d| d.moving) {
                            this.close_index(i, window, cx);
                        }
                    }))
                    .map(|d| match (active, dirty) {
                        (true, false) => d.child(close_icon),
                        (true, true) => d.child(dot),
                        // Background tabs reveal the close button only while the tab is hovered; an unsaved
                        // one shows its dot otherwise. The slot keeps its width so tabs never shift.
                        (false, _) => d
                            .child(close_icon.invisible().group_hover(group.clone(), |s| s.visible()))
                            .when(dirty, |d| d.child(dot.group_hover(group.clone(), |s| s.invisible()))),
                    });
                div()
                    .id(ElementId::View(tab.entity_id()))
                    .group(group)
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .pl_3()
                    .pr_1()
                    .h_full()
                    .border_r_1()
                    .border_color(palette.border)
                    .text_sm()
                    // Reserve the 1px bottom border height so tab text and the close button stay at the same Y as inactive tabs.
                    .when(active, |d| d.pb(px(1.)).bg(palette.background).text_color(palette.tab_active_foreground))
                    // Tabs keep their color on hover; only the close button inside reacts.
                    .when(!active, |d| d.border_b_1().bg(palette.tab).text_color(palette.tab_foreground))
                    // The carried tab stays in its slot, faded, until it is dropped elsewhere.
                    .when(carried.is_some_and(|d| d.index == i), |d| d.opacity(0.4))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // A release that ends a carry is a drop, handled by the tab bar, not a click.
                        if !this.tab_drag.is_some_and(|d| d.moving) {
                            this.activate(i, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, _| this.press_tab(i, ev.position.x)),
                    )
                    .relative()
                    .child({
                        let bounds = self.tab_bounds.clone();
                        canvas(
                            move |b, _, _| {
                                if let Some(slot) = bounds.borrow_mut().get_mut(i) {
                                    *slot = b;
                                }
                            },
                            |_, _, _, _| {},
                        )
                        // An absolute child with no insets would sit at the tab's content box (past the
                        // `pl_3` padding) and be sized to its padding box. Pin it to the corner and pull it
                        // over the 1px right border (and the bottom border on inactive tabs) so it measures
                        // the whole tab, which is what the drop gaps and the carried copy are measured from.
                        .absolute()
                        .top_0()
                        .left_0()
                        .right(px(-1.))
                        .bottom(if active { px(0.) } else { px(-1.) })
                    })
                    .child(title)
                    .child(close)
                    .context_menu({
                        let workspace = workspace.clone();
                        let tab = tab.clone();
                        move |menu, window, cx| {
                            let close_tab = {
                                let workspace = workspace.clone();
                                let tab = tab.clone();
                                menu_item_with_shortcut(tr!("context.tab.close"), &CloseTab, window).on_click(
                                    move |_, window, cx| {
                                        if let Some(workspace) = workspace.upgrade() {
                                            workspace.update(cx, |this, cx| {
                                                if let Some(index) = this.tabs.iter().position(|t| t == &tab) {
                                                    this.close_index(index, window, cx);
                                                }
                                            });
                                        }
                                    },
                                )
                            };
                            let close_all = {
                                let workspace = workspace.clone();
                                menu_item_with_shortcut(tr!("context.tab.close_all"), &CloseAllTabs, window).on_click(
                                    move |_, window, cx| {
                                        if let Some(workspace) = workspace.upgrade() {
                                            workspace.update(cx, |this, cx| this.close_all_tabs(window, cx));
                                        }
                                    },
                                )
                            };
                            let copy_path =
                                menu_item_with_shortcut(tr!("context.tab.copy_full_path"), &CopyFullPath, window)
                                    .disabled(tab.read(cx).path().is_none())
                                    .on_click({
                                        let tab = tab.clone();
                                        move |_, _, cx| Self::copy_tab_path(&tab, cx)
                                    });
                            menu.item(close_tab).item(close_all).separator().item(copy_path)
                        }
                    })
            }))
            .child(div().flex_1().min_w(px(8.)).h_full().border_b_1().border_color(palette.border))
            // Follow the pointer anywhere in the window while a tab is held, so drifting off the bar
            // vertically does not stall the carry.
            .child({
                let ws = cx.entity().downgrade();
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble
                                && let Some(ws) = ws.upgrade()
                            {
                                ws.update(cx, |ws, cx| ws.drag_tab_to(ev.position.x, ev.dragging(), cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_full()
            })
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| this.drop_tab(window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, window, cx| this.drop_tab(window, cx)))
            .children(drag_overlay)
    }

    /// The carried tab (drawn like a selected tab, following the pointer sideways) and a glowing line in
    /// the gap it would be inserted into.
    fn render_tab_drag(&self, drag: TabDrag, palette: &Palette, cx: &App) -> Option<impl IntoElement + use<>> {
        let bounds = self.tab_bounds.borrow();
        let tab = *bounds.get(drag.index)?;
        let title = self.tabs.get(drag.index)?.read(cx).title();
        let face = div()
            .flex()
            .items_center()
            .pl_3()
            .pb(px(1.))
            .w(tab.size.width)
            .h(tab.size.height)
            .border_r_1()
            .border_color(palette.border)
            .bg(palette.background)
            .text_sm()
            .text_color(palette.tab_active_foreground)
            // Slightly see-through, so the insertion line drawn over it stays readable.
            .opacity(0.85)
            .child(title);
        let carried = anchored().position(point(drag.x - drag.grab, tab.top())).snap_to_window().child(face);
        let line = self.tab_drop_slot(&drag).map(|slot| {
            let x = bounds.get(slot).map_or_else(|| bounds[bounds.len() - 1].right(), |b| b.left());
            let glow = BoxShadow {
                color: palette.active_cell.opacity(0.7),
                offset: point(px(0.), px(0.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            };
            // Snapped so the line before the first tab is not half cut off by the window's left edge.
            anchored()
                .position(point(x - px(1.), tab.top()))
                .snap_to_window()
                .child(div().w(px(2.)).h(tab.size.height).bg(palette.active_cell).shadow(vec![glow]))
        });
        Some(deferred(div().child(carried).children(line)).with_priority(1))
    }

    fn press_tab(&mut self, index: usize, x: Pixels) {
        let left = self.tab_bounds.borrow().get(index).map_or(x, |b| b.left());
        self.tab_drag = Some(TabDrag { index, grab: x - left, start: x, x, moving: false });
    }

    fn drag_tab_to(&mut self, x: Pixels, pressed: bool, cx: &mut Context<Self>) {
        let Some(mut drag) = self.tab_drag else { return };
        if !pressed {
            // The button was released outside the window.
            self.tab_drag = None;
            cx.notify();
            return;
        }
        drag.x = x;
        drag.moving |= f32::from(x - drag.start).abs() > TAB_DRAG_THRESHOLD;
        self.tab_drag = Some(drag);
        if drag.moving {
            cx.notify();
        }
    }

    /// The gap a carried tab would be inserted into (0 = before the first tab, `len` = after the last), or
    /// `None` when that gap is on either side of the tab itself, so dropping would not move it.
    fn tab_drop_slot(&self, drag: &TabDrag) -> Option<usize> {
        let bounds = self.tab_bounds.borrow();
        let n = self.tabs.len().min(bounds.len());
        drop_slot(&bounds[..n], drag.index, drag.x - drag.grab)
    }

    fn drop_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.take() else { return };
        if !drag.moving {
            return;
        }
        match self.tab_drop_slot(&drag) {
            // Removing the tab first shifts the later gaps left by one.
            Some(slot) => self.move_tab(drag.index, if slot > drag.index { slot - 1 } else { slot }, window, cx),
            None => cx.notify(),
        }
    }

    /// Moves the tab at `from` into slot `to` and selects it.
    fn move_tab(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if from >= self.tabs.len() {
            return;
        }
        let to = to.min(self.tabs.len() - 1);
        // Keep `active` on the same editor so `activate` finishes the right tab's edit.
        let active = self.active_editor().cloned();
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if let Some(active) = active {
            self.active = self.tabs.iter().position(|t| *t == active).unwrap_or(to);
        }
        self.activate(to, window, cx);
    }

    fn render_status(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut left: Vec<String> = Vec::new();
        let mut right: Vec<String> = Vec::new();
        let mut message = self.message.clone();

        if let Some(editor) = self.active_editor() {
            let stats = editor.update(cx, |ed, _| ed.selection_stats());
            let ed = editor.read(cx);
            let doc = ed.document();
            if doc.is_loading() {
                left.push(tr!("status.loading", percent = format!("{:.0}", doc.load_progress() * 100.)));
            }
            left.push(tr!("status.size", rows = group_digits(doc.row_count()), cols = doc.col_count()));
            // Compact numeric `line:column` of the active cell; line is the 1-based file line.
            if doc.row_count() > 0 && doc.col_count() > 0 {
                let active = ed.selection.active();
                left.push(format!("{}:{}", doc.line_of(active.row), active.col + 1));
            }
            if let Some(s) = format_selection_status(&stats) {
                left.push(s);
            }
            let dialect = doc.dialect();
            right.push(i18n::delimiter_name(dialect.delimiter));
            right.push(if dialect.has_header { tr!("status.header_on") } else { tr!("status.header_off") });
            right.push(dialect.line_ending.label().into());
            right.push(dialect.encoding.label().into());
            if message.is_none() {
                message = ed.message().cloned();
            }
        }

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_4()
            .h(px(26.))
            .px_3()
            .bg(palette.status_bar)
            .border_t_1()
            .border_color(palette.status_bar_border)
            .text_xs()
            .text_color(palette.muted_foreground)
            .child(
                div()
                    .flex()
                    .gap_4()
                    .overflow_hidden()
                    .children(left)
                    .children(message.map(|m| div().text_color(palette.foreground).child(m))),
            )
            .child(
                div().flex().flex_none().items_center().gap_3().children(self.render_zoom(palette, cx)).children(right),
            )
    }

    fn render_zoom(&self, palette: &Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.active_editor()?;
        let (hover, hover_foreground) = (palette.hover, palette.hover_foreground);
        let percent = (Settings::get(cx).zoom * 100.).round();
        Some(
            div()
                .id("zoom")
                .px_1()
                .rounded_sm()
                .hover(|d| d.bg(hover).text_color(hover_foreground))
                .child(format!("{percent}%"))
                .on_click(cx.listener(|this, _, _, cx| this.set_zoom(1.0, cx))),
        )
    }

    fn render_empty(&self, palette: &Palette) -> impl IntoElement + use<> {
        div().size_full().key_context(EDITOR).child(
            div()
                .key_context(GRID)
                .track_focus(&self.empty_focus)
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(palette.muted_foreground)
                .child(img(crate::APP_ICON_ASSET).size(px(64.)).mb_1())
                .child(div().text_xl().text_color(palette.foreground).child(crate::cli::APP_NAME))
                .child(tr!("empty.open_hint"))
                .child(div().text_xs().child(tr!("empty.other_ways"))),
        )
    }

    /// Restores focus after view dismissal so keybindings and menu shortcuts keep working.
    fn ensure_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_prompt() || window.focused(cx).is_some() {
            return;
        }
        self.focus_content(window, cx);
    }

    /// Focuses the active tab's grid, or the empty-state placeholder when no tab is open.
    pub(crate) fn focus_content(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_editor().cloned() {
            Some(editor) => editor.update(cx, |ed, cx| ed.focus(window, cx)),
            None => window.focus(&self.empty_focus, cx),
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_focus(window, cx);
        let palette = Palette::of(cx);
        let content = match self.active_editor() {
            Some(editor) => editor.clone().into_any_element(),
            None => self.render_empty(&palette).into_any_element(),
        };
        let title = match self.active_editor() {
            Some(ed) => {
                let ed = ed.read(cx);
                format!("{}{} — {}", if ed.is_dirty() { "● " } else { "" }, ed.title(), crate::cli::APP_NAME)
            }
            None => crate::cli::APP_NAME.to_string(),
        };
        window.set_window_title(&title);
        // A self-drawn title bar (always on Windows, or Linux client-side decorations) holds the menus;
        // under a system title bar they get a row of their own.
        let own_title_bar =
            cfg!(target_os = "windows") || matches!(window.window_decorations(), Decorations::Client { .. });
        let tabs = (!self.tabs.is_empty()).then(|| self.render_tabs(&palette, cx));
        let (menu_state, fallback_focus) = match self.active_editor() {
            Some(ed) => {
                let ed = ed.read(cx);
                let (multiple_rows, multiple_columns) = ed.multiple_axes_selected();
                let state =
                    DocumentMenuState { has_header: ed.document().has_header(), multiple_rows, multiple_columns };
                (state, ed.focus_handle(cx))
            }
            None => (DocumentMenuState::default(), self.empty_focus.clone()),
        };
        self.menu_bar.update(cx, |bar, _| bar.sync_state(menu_state, fallback_focus));
        let top_bar = if own_title_bar {
            self.render_title_bar().into_any_element()
        } else {
            self.render_menu_bar(&palette).into_any_element()
        };
        let status = self.render_status(&palette, cx);

        let root = div()
            .key_context(WORKSPACE)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::new_window))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_recent))
            .on_action(cx.listener(Self::clear_recent))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(|this, _: &CloseAllTabs, window, cx| this.close_all_tabs(window, cx)))
            .on_action(cx.listener(Self::copy_active_tab_path))
            .on_action(cx.listener(Self::exit))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| this.cycle_tab(-1, window, cx)))
            .on_action(
                cx.listener(|this, _: &ZoomIn, _, cx| this.set_zoom(settings::zoom_in(Settings::get(cx).zoom), cx)),
            )
            .on_action(
                cx.listener(|this, _: &ZoomOut, _, cx| this.set_zoom(settings::zoom_out(Settings::get(cx).zoom), cx)),
            )
            .on_action(cx.listener(|this, _: &ResetZoom, _, cx| this.set_zoom(1.0, cx)))
            .on_action(cx.listener(|this, _: &ThemeSystem, window, cx| this.set_theme(ThemeChoice::System, window, cx)))
            .on_action(cx.listener(|this, _: &ThemeLight, window, cx| this.set_theme(ThemeChoice::Light, window, cx)))
            .on_action(cx.listener(|this, _: &ThemeDark, window, cx| this.set_theme(ThemeChoice::Dark, window, cx)))
            .on_action(
                cx.listener(|this, _: &LanguageSystem, window, cx| this.set_language(Language::Auto, window, cx)),
            )
            .on_action(cx.listener(|this, _: &LanguageEnglish, window, cx| this.set_language(Language::En, window, cx)))
            .on_action(
                cx.listener(|this, _: &LanguageJapanese, window, cx| this.set_language(Language::Ja, window, cx)),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                for path in paths.paths() {
                    this.open_path(path.clone(), window, cx);
                }
            }));
        let root = crate::find::register_actions(root, cx);
        root.size_full()
            .flex()
            .flex_col()
            .bg(palette.background)
            .text_color(palette.foreground)
            .text_size(px(13.))
            .child(top_bar)
            .children(tabs)
            .child(div().flex_1().min_h_0().child(content))
            .children(crate::find::render_bar(self, &palette, cx))
            .child(status)
    }
}

fn format_selection_status(stats: &SelectionStats) -> Option<String> {
    if stats.cells <= 1 {
        return None;
    }
    let cells = group_digits(stats.cells);
    if stats.truncated {
        return Some(format!("{}{}", tr!("status.selection", cells = cells), tr!("status.stats_skipped")));
    }
    let mut s = if stats.numeric > 0 && stats.numeric < stats.cells {
        if stats.numeric == 1 {
            tr!("status.selection_numeric_one", cells = cells)
        } else {
            tr!("status.selection_numeric", cells = cells, count = group_digits(stats.numeric))
        }
    } else {
        tr!("status.selection", cells = cells)
    };
    if stats.numeric > 0 {
        s.push_str("  ");
        s.push_str(&tr!(
            "status.stats",
            sum = fmt_num(stats.sum),
            avg = fmt_num(stats.sum / stats.numeric as f64),
            min = fmt_num(stats.min),
            max = fmt_num(stats.max)
        ));
    }
    Some(s)
}

fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0. && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, Pixels, point, px, size};

    use super::{SelectionStats, drop_slot, format_selection_status};

    /// Tabs of the given widths laid side by side from x = 0.
    fn tabs(widths: &[f32]) -> Vec<Bounds<Pixels>> {
        let mut x = 0.;
        widths
            .iter()
            .map(|&w| {
                let b = Bounds::new(point(px(x), px(0.)), size(px(w), px(34.)));
                x += w;
                b
            })
            .collect()
    }

    #[test]
    fn drop_slot_follows_the_carried_tab_middle() {
        let t = tabs(&[100., 100., 100., 100.]);
        // Still over its own slot, or not yet past a neighbor's middle: no move.
        assert_eq!(drop_slot(&t, 1, px(100.)), None);
        assert_eq!(drop_slot(&t, 1, px(51.)), None);
        assert_eq!(drop_slot(&t, 1, px(149.)), None);
        // Middle past the left neighbor's middle: before it.
        assert_eq!(drop_slot(&t, 1, px(-1.)), Some(0));
        // Middle past the right neighbor's middle: after it.
        assert_eq!(drop_slot(&t, 1, px(201.)), Some(3));
        // Dragged beyond the last tab: after all of them.
        assert_eq!(drop_slot(&t, 1, px(900.)), Some(4));
        assert_eq!(drop_slot(&t, 9, px(0.)), None);
    }

    #[test]
    fn selection_status_omits_numeric_count_unless_mixed() {
        let prev_locale = rust_i18n::locale().to_string();
        rust_i18n::set_locale("en");

        assert_eq!(format_selection_status(&SelectionStats::default()), None);
        assert_eq!(format_selection_status(&SelectionStats { cells: 1, ..Default::default() }), None);
        assert_eq!(
            format_selection_status(&SelectionStats { cells: 500, truncated: true, ..Default::default() }).as_deref(),
            Some("500 cells selected(statistics skipped)")
        );
        assert_eq!(
            format_selection_status(&SelectionStats { cells: 17, ..Default::default() }).as_deref(),
            Some("17 cells selected")
        );
        assert_eq!(
            format_selection_status(&SelectionStats {
                cells: 17,
                numeric: 17,
                sum: 4537.0,
                min: 200.0,
                max: 504.0,
                truncated: false,
            })
            .as_deref(),
            Some("17 cells selected  Sum 4537  Avg 266.8824  Min 200  Max 504")
        );
        assert_eq!(
            format_selection_status(&SelectionStats {
                cells: 5,
                numeric: 1,
                sum: 42.0,
                min: 42.0,
                max: 42.0,
                truncated: false,
            })
            .as_deref(),
            Some("5 cells selected (1 number)  Sum 42  Avg 42  Min 42  Max 42")
        );
        assert_eq!(
            format_selection_status(&SelectionStats {
                cells: 2000,
                numeric: 1500,
                sum: 3000.0,
                min: 1.0,
                max: 5.0,
                truncated: false,
            })
            .as_deref(),
            Some("2,000 cells selected (1,500 numbers)  Sum 3000  Avg 2  Min 1  Max 5")
        );

        rust_i18n::set_locale("ja");
        assert_eq!(
            format_selection_status(&SelectionStats {
                cells: 17,
                numeric: 17,
                sum: 4537.0,
                min: 200.0,
                max: 504.0,
                truncated: false,
            })
            .as_deref(),
            Some("選択 17 セル  合計 4537  平均 266.8824  最小 200  最大 504")
        );
        assert_eq!(
            format_selection_status(&SelectionStats {
                cells: 20,
                numeric: 17,
                sum: 4537.0,
                min: 200.0,
                max: 504.0,
                truncated: false,
            })
            .as_deref(),
            Some("選択 20 セル（数値 17）  合計 4537  平均 266.8824  最小 200  最大 504")
        );

        rust_i18n::set_locale(&prev_locale);
    }
}
