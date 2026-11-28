use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use fastcsv_core::Document;
use gpui_kit::{
    assets::IconName,
    component::{Icon, TitleBar},
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    actions::*,
    editor::{CsvEditor, DiskStamp, EditorEvent},
    find::FindState,
    i18n::{self, Language},
    menu_bar::MenuBar,
    menus,
    palette::{self, Palette},
    recent::{self, RecentFiles},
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
    _open_requests_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        paths: Vec<PathBuf>,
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
            _open_requests_task: None,
            _subscriptions: vec![appearance, forward_focus],
        };
        window.focus(&this.empty_focus, cx);
        for path in paths {
            this.open_path(path, window, cx);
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
                    let tabs = ws.read(cx).tabs.clone();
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

    /// Returns `true` if safe to quit immediately; otherwise prompts asynchronously and returns `false`.
    fn confirm_quit(tabs: &[Entity<CsvEditor>], window: &mut Window, cx: &mut App) -> bool {
        let dirty = tabs.iter().filter(|t| t.read(cx).is_dirty()).count();
        if dirty == 0 {
            return true;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("prompt.quit", count = dirty),
            None,
            &[PromptButton::new(tr!("prompt.quit_confirm")), PromptButton::cancel(tr!("prompt.cancel"))],
            cx,
        );
        cx.spawn(async move |cx| {
            if answer.await == Ok(0) {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        false
    }

    pub(crate) fn active_editor(&self) -> Option<&Entity<CsvEditor>> {
        self.tabs.get(self.active)
    }

    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let key = recent::file_key(&path);
        if let Some(i) =
            self.tabs.iter().position(|t| t.read(cx).path().as_deref().is_some_and(|p| recent::file_key(p) == key))
        {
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
        let task = cx.background_spawn({
            let path = path.clone();
            async move {
                let doc = Document::open(&path)?;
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
                        let editor = cx.new(|cx| CsvEditor::new(doc, stamp, cx));
                        this._subscriptions.push(cx.subscribe(&editor, |this, editor, _: &EditorEvent, cx| {
                            this.on_editor_changed(&editor, cx);
                            cx.notify();
                        }));
                        this._subscriptions.push(cx.observe(&editor, |_, _, cx| cx.notify()));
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
        }
        if let Some(editor) = &new {
            editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        if tab_changed || self.find.needs_sync(new.as_ref().map(Entity::entity_id)) {
            self.sync_find_to_active_tab(cx);
        }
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
        if !editor.read(cx).is_dirty() {
            self.remove_tab(index, window, cx);
            return;
        }
        let title = editor.read(cx).title();
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("prompt.close_tab", title = title),
            Some(&tr!("prompt.close_tab_detail")),
            &[PromptButton::new(tr!("prompt.close_confirm")), PromptButton::cancel(tr!("prompt.cancel"))],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(i) = this.tabs.iter().position(|t| *t == editor) {
                        this.remove_tab(i, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let removed = self.tabs.remove(index);
        removed.update(cx, |ed, cx| ed.set_search_highlights(Arc::default(), cx));
        if self.tabs.is_empty() {
            self.active = 0;
            self.close_bar(window, cx);
            window.focus(&self.empty_focus, cx);
            cx.notify();
        } else {
            let next = if self.active > index { self.active - 1 } else { self.active };
            self.activate(next, window, cx);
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

    /// Client-side title bar rendered only when the platform uses CSD (e.g. GNOME/Mutter on Wayland).
    fn render_title_bar(&self, title: &str, palette: &Palette) -> impl IntoElement + use<> {
        let tabs = self.tabs.clone();
        let title = title.to_string();
        TitleBar::new()
            .on_close_window(move |_, window, cx| {
                if Self::confirm_quit(&tabs, window, cx) {
                    window.remove_window();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .overflow_hidden()
                    .child(img(crate::APP_ICON_ASSET).size(px(16.)).flex_none())
                    .child(div().truncate().text_xs().text_color(palette.foreground).child(title)),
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
                let dot = layer().child(unsaved_dot());
                let close = div()
                    .id(("close", i))
                    .relative()
                    .flex_none()
                    .size(px(22.))
                    .rounded_sm()
                    .text_color(palette.muted_foreground)
                    .hover(|d| d.bg(palette.hover).text_color(palette.foreground))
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
                    .id(("tab", i))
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
                    .when(!active, |d| {
                        d.border_b_1()
                            .bg(palette.tab)
                            .text_color(palette.tab_foreground)
                            .hover(|d| d.bg(palette.tab_active.opacity(0.5)))
                    })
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
            if stats.cells > 1 {
                let mut s = tr!("status.selection", cells = group_digits(stats.cells));
                if stats.truncated {
                    s.push_str(&tr!("status.stats_skipped"));
                } else if stats.numeric > 0 {
                    s.push_str("  ");
                    s.push_str(&tr!(
                        "status.stats",
                        count = stats.numeric,
                        sum = fmt_num(stats.sum),
                        avg = fmt_num(stats.sum / stats.numeric as f64),
                        min = fmt_num(stats.min),
                        max = fmt_num(stats.max)
                    ));
                }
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
        let hover = palette.hover;
        let percent = (Settings::get(cx).zoom * 100.).round();
        Some(
            div()
                .id("zoom")
                .px_1()
                .rounded_sm()
                .hover(|d| d.bg(hover))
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
                .child(div().text_xl().text_color(palette.foreground).child("Fast CSV"))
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
                format!("{}{} — Fast CSV", if ed.is_dirty() { "● " } else { "" }, ed.title())
            }
            None => "Fast CSV".to_string(),
        };
        window.set_window_title(&title);
        let title_bar = matches!(window.window_decorations(), Decorations::Client { .. })
            .then(|| self.render_title_bar(&title, &palette));
        let tabs = (!self.tabs.is_empty()).then(|| self.render_tabs(&palette, cx));
        let (has_header, fallback_focus) = match self.active_editor() {
            Some(ed) => {
                let ed = ed.read(cx);
                (ed.document().has_header(), ed.focus_handle(cx))
            }
            None => (false, self.empty_focus.clone()),
        };
        self.menu_bar.update(cx, |bar, _| bar.sync_state(has_header, fallback_focus));
        let menu_bar = self.render_menu_bar(&palette);
        let status = self.render_status(&palette, cx);

        let root = div()
            .key_context(WORKSPACE)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_recent))
            .on_action(cx.listener(Self::clear_recent))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| this.cycle_tab(-1, window, cx)))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                let tabs = this.tabs.clone();
                if Self::confirm_quit(&tabs, window, cx) {
                    cx.quit();
                }
            }))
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
            .children(title_bar)
            .child(menu_bar)
            .children(tabs)
            .child(div().flex_1().min_h_0().child(content))
            .children(crate::find::render_bar(self, &palette, cx))
            .child(status)
    }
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

    use super::drop_slot;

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
}
