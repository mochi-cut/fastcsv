//! Custom menu bar mirroring `gpui_component::menu::AppMenuBar`, using `.top_0()` instead of `.top_1()` so dropdowns sit flush under trigger buttons.

use gpui_kit::{
    Action, Anchor, App, AppContext as _, ClickEvent, Context, DismissEvent, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyContext, Keystroke, MouseButton, OwnedMenu, OwnedMenuItem,
    ParentElement as _, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, anchored,
    base::{
        Selectable as _,
        actions::{Cancel, SelectLeft, SelectRight},
    },
    component::{
        ActiveTheme as _, GlobalState, InteractiveElementExt as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        kbd::Kbd,
        menu::{PopupMenu, PopupMenuItem},
        scroll::ScrollableMask,
    },
    deferred, div,
    prelude::FluentBuilder as _,
    px, relative,
};

use crate::actions::{self, DeleteColumns, DeleteRows, Open, ToggleHeader, Undo};

/// Reuses the Escape / Left / Right bindings registered by `gpui_component::menu::app_menu_bar::init`.
const CONTEXT: &str = "AppMenuBar";

/// Canonical contexts searched in precedence order when resolving displayed menu shortcut hints.
/// Resolving from these contexts rather than the transient focused handle ensures shortcuts never
/// disappear when focus is in an input (Find/Cell editor), button, chrome, or unmounted handle.
const SHORTCUT_CONTEXTS: [&str; 3] = [actions::GRID, actions::EDITOR, actions::WORKSPACE];

pub struct MenuBar {
    menus: Vec<Entity<MenuEntry>>,
    selected_index: Option<usize>,
    /// Focus captured before opening a menu so menu actions dispatch to (and restore) it.
    action_context: Option<FocusHandle>,
    /// Active content focus (active editor's grid, or empty placeholder) used when `window.focused`
    /// is absent, outside `CsvEditor`, or an ephemeral edit input that unmounts on blur.
    fallback_focus: Option<FocusHandle>,
    document_menu: DocumentMenuState,
    /// Focus handle of the open dropdown, used to tell whether the menu still holds focus when it closes.
    popup_focus: Option<FocusHandle>,
    scroll_handle: ScrollHandle,
}

#[derive(Clone, Copy, Default)]
pub struct DocumentMenuState {
    pub has_header: bool,
    pub multiple_rows: bool,
    pub multiple_columns: bool,
}

impl MenuBar {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self {
                menus: Vec::new(),
                selected_index: None,
                action_context: None,
                fallback_focus: None,
                document_menu: DocumentMenuState::default(),
                popup_focus: None,
                scroll_handle: ScrollHandle::new(),
            };
            this.reload(cx);
            this
        })
    }

    pub fn sync_state(&mut self, document_menu: DocumentMenuState, fallback_focus: FocusHandle) {
        self.document_menu = document_menu;
        self.fallback_focus = Some(fallback_focus);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let menu_bar = cx.entity();
        let menus: Vec<OwnedMenu> = GlobalState::global(cx).app_menus().to_vec();
        self.menus =
            menus.iter().enumerate().map(|(ix, menu)| MenuEntry::new(ix, menu, menu_bar.clone(), cx)).collect();
        self.selected_index = None;
        self.action_context = None;
        self.popup_focus = None;
        cx.notify();
    }

    fn capture_action_context(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        if let Some(focused) = window.focused(cx)
            // Keep current focus only when it is mounted inside `Grid` (so menu actions dispatch
            // to the active editor rather than a Workspace-hosted FindBar, ephemeral cell/preview
            // edit input, chrome button, or unmounted handle).
            && window.highest_precedence_binding_for_action_in(&Undo, &focused).is_some()
        {
            return Some(focused);
        }
        self.fallback_focus.clone().or_else(|| window.focused(cx))
    }

    fn on_move_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected_index) = self.selected_index else {
            return;
        };
        if self.menus.is_empty() {
            return;
        }
        let new_ix =
            if selected_index == 0 { self.menus.len().saturating_sub(1) } else { selected_index.saturating_sub(1) };
        self.set_selected_index(Some(new_ix), window, cx);
    }

    fn on_move_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected_index) = self.selected_index else {
            return;
        };
        if self.menus.is_empty() {
            return;
        }
        let new_ix = if selected_index + 1 >= self.menus.len() { 0 } else { selected_index + 1 };
        self.set_selected_index(Some(new_ix), window, cx);
    }

    fn on_cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        self.set_selected_index(None, window, cx);
    }

    fn set_selected_index(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_index.is_none() && ix.is_some() {
            self.action_context = self.capture_action_context(window, cx);
        } else if ix.is_none() {
            // Hand focus back only while the closing menu still holds it (or nothing does). A menu action
            // may have moved focus on purpose (Next Tab focuses the new tab's editor), and pulling it back to
            // the old, now hidden, editor would strand keyboard input and every later menu action.
            let menu_has_focus = window
                .focused(cx)
                .is_none_or(|_| self.popup_focus.as_ref().is_some_and(|h| h.contains_focused(window, cx)));
            if let Some(action_context) = self.action_context.take()
                && menu_has_focus
            {
                let live = window.highest_precedence_binding_for_action_in(&Open, &action_context).is_some();
                let target = if live { Some(action_context) } else { self.fallback_focus.clone() };
                if let Some(target) = target {
                    target.focus(window, cx);
                }
            }
            self.popup_focus = None;
        }

        self.selected_index = ix;
        cx.notify();
    }

    #[inline]
    fn has_activated_menu(&self) -> bool {
        self.selected_index.is_some()
    }
}

impl Render for MenuBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(
                h_flex()
                    .id("app-menu-bar")
                    .role(Role::MenuBar)
                    .key_context(CONTEXT)
                    .on_action(cx.listener(Self::on_move_left))
                    .on_action(cx.listener(Self::on_move_right))
                    .on_action(cx.listener(Self::on_cancel))
                    .size_full()
                    .gap_x_1()
                    .overflow_x_scroll()
                    .lock_scroll_axis()
                    .track_scroll(&self.scroll_handle)
                    .children(self.menus.clone()),
            )
            .child(ScrollableMask::vertical_wheel(&self.scroll_handle))
    }
}

struct MenuEntry {
    menu_bar: Entity<MenuBar>,
    ix: usize,
    name: SharedString,
    menu: OwnedMenu,
    popup_menu: Option<Entity<PopupMenu>>,
    _subscription: Option<Subscription>,
}

impl MenuEntry {
    fn new(ix: usize, menu: &OwnedMenu, menu_bar: Entity<MenuBar>, cx: &mut App) -> Entity<Self> {
        let name = menu.name.clone();
        cx.new(|_| Self { ix, menu_bar, name, menu: menu.clone(), popup_menu: None, _subscription: None })
    }

    fn is_open(&self, cx: &App) -> bool {
        self.menu_bar.read(cx).selected_index == Some(self.ix)
    }

    fn build_popup_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<PopupMenu> {
        let popup_menu = match self.popup_menu.as_ref() {
            None => {
                let items = self.menu.items.clone();
                let (action_context, document_menu) = {
                    let bar = self.menu_bar.read(cx);
                    (bar.action_context.clone(), bar.document_menu)
                };
                let popup_menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                    populate_menu_items(menu, items, action_context, document_menu, window, cx)
                });
                self._subscription = Some(cx.subscribe_in(&popup_menu, window, Self::handle_dismiss));
                self.popup_menu = Some(popup_menu.clone());
                popup_menu
            }
            Some(menu) => menu.clone(),
        };

        let focus_handle = popup_menu.read(cx).focus_handle(cx);
        if !focus_handle.contains_focused(window, cx) {
            focus_handle.focus(window, cx);
        }
        self.menu_bar.update(cx, |bar, _| bar.popup_focus = Some(focus_handle));

        popup_menu
    }

    fn handle_dismiss(&mut self, _: &Entity<PopupMenu>, _: &DismissEvent, window: &mut Window, cx: &mut Context<Self>) {
        self._subscription.take();
        self.popup_menu.take();
        if self.is_open(cx) {
            self.menu_bar.update(cx, |state, cx| {
                state.on_cancel(&Cancel, window, cx);
            });
        }
    }

    fn handle_trigger_click(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(event, ClickEvent::Mouse(_)) {
            return;
        }
        self.toggle(window, cx);
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_open = self.is_open(cx);
        self.menu_bar.update(cx, |state, cx| {
            let new_ix = if is_open { None } else { Some(self.ix) };
            state.set_selected_index(new_ix, window, cx);
        });
    }

    fn handle_hover(&mut self, hovered: &bool, window: &mut Window, cx: &mut Context<Self>) {
        if !*hovered {
            return;
        }
        if !self.menu_bar.read(cx).has_activated_menu() {
            return;
        }
        self.menu_bar.update(cx, |state, cx| {
            state.set_selected_index(Some(self.ix), window, cx);
        });
    }
}

impl Render for MenuEntry {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_open = self.is_open(cx);
        if !is_open && self.popup_menu.is_some() {
            self._subscription = None;
            self.popup_menu = None;
        }

        div()
            .id(self.ix)
            .relative()
            // Inside the title bar's drag area, Windows decides caption vs. client from the hitboxes
            // under the pointer before any event runs; occluding keeps menu clicks from moving the window.
            .occlude()
            .child(
                Button::new("menu")
                    .small()
                    .py_0p5()
                    .compact()
                    .ghost()
                    .label(self.name.clone())
                    .open(is_open)
                    .on_mouse_down(
                        MouseButton::Left,
                        window.listener_for(&cx.entity(), move |this, _, window, cx| {
                            // Prevent window drag or parent handlers from intercepting the click.
                            window.prevent_default();
                            cx.stop_propagation();
                            this.toggle(window, cx);
                        }),
                    )
                    .on_click(cx.listener(Self::handle_trigger_click)),
            )
            .on_hover(cx.listener(Self::handle_hover))
            .when(is_open, |this| {
                this.child(deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(px(8.))
                        .child(div().size_full().occlude().top_0().child(self.build_popup_menu(window, cx))),
                ))
            })
    }
}

fn resolve_menu_shortcut(action: &dyn Action, window: &Window) -> Option<SharedString> {
    if let Some(label) = crate::menus::shortcut_label(action) {
        return Some(SharedString::from(label));
    }
    let binding = SHORTCUT_CONTEXTS
        .iter()
        .find_map(|ctx| {
            let key_ctx = KeyContext::parse(ctx).ok()?;
            window.highest_precedence_binding_for_action_in_context(action, key_ctx)
        })
        .or_else(|| window.highest_precedence_binding_for_action_in_context(action, KeyContext::default()))?;
    let stroke = binding.keystrokes().first()?;
    let formatted =
        Kbd::format(&Keystroke { modifiers: *stroke.modifiers(), key: stroke.key().into(), key_char: None });
    Some(SharedString::from(formatted))
}

fn shortcut_contents(name: String, shortcut: SharedString) -> impl Fn(&mut Window, &mut App) -> Div {
    move |_, cx| {
        h_flex()
            .flex_grow(1.)
            .gap_3()
            .items_center()
            .justify_between()
            .child(div().whitespace_nowrap().child(name.clone()))
            .child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_xs()
                    .line_height(relative(1.))
                    .text_color(cx.theme().muted_foreground)
                    .child(shortcut.clone()),
            )
    }
}

pub(crate) fn menu_item_with_shortcut(name: String, action: &dyn Action, window: &Window) -> PopupMenuItem {
    match resolve_menu_shortcut(action, window) {
        Some(shortcut) => PopupMenuItem::element(shortcut_contents(name, shortcut)),
        None => PopupMenuItem::new(name),
    }
}

fn populate_menu_items(
    mut menu: PopupMenu,
    items: Vec<OwnedMenuItem>,
    action_context: Option<FocusHandle>,
    document_menu: DocumentMenuState,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    if let Some(handle) = action_context.clone() {
        menu = menu.action_context(handle);
    }

    let mut count = 0usize;
    for item in items {
        match item {
            OwnedMenuItem::Action { name, action, checked, disabled, .. } => {
                count += 1;
                let action_type = action.as_any();
                let is_header_toggle = action_type.is::<ToggleHeader>();
                let checked = if is_header_toggle { document_menu.has_header } else { checked };
                let name = if action_type.is::<DeleteRows>() {
                    crate::menus::delete_rows_label(document_menu.multiple_rows)
                } else if action_type.is::<DeleteColumns>() {
                    crate::menus::delete_columns_label(document_menu.multiple_columns)
                } else {
                    name
                };
                let shortcut = resolve_menu_shortcut(action.as_ref(), window);
                let boxed = action.boxed_clone();
                match shortcut {
                    Some(shortcut) => {
                        let render_item = shortcut_contents(name, shortcut);
                        if is_header_toggle && !disabled {
                            menu = menu.menu_element_with_check(checked, boxed, render_item);
                        } else {
                            menu = menu.item(
                                PopupMenuItem::element(render_item).action(boxed).disabled(disabled).checked(checked),
                            );
                        }
                    }
                    None => {
                        if is_header_toggle {
                            menu = menu.menu_with_check_and_disabled(name, checked, boxed, disabled);
                        } else {
                            menu =
                                menu.item(PopupMenuItem::new(name).action(boxed).disabled(disabled).checked(checked));
                        }
                    }
                }
            }
            OwnedMenuItem::Separator => {
                count += 1;
                menu = menu.separator();
            }
            OwnedMenuItem::Submenu(submenu) => {
                count += 1;
                let sub_items = submenu.items.clone();
                let sub_ctx = action_context.clone();
                menu = menu.submenu(submenu.name, window, cx, move |sub, window, cx| {
                    populate_menu_items(sub, sub_items.clone(), sub_ctx.clone(), document_menu, window, cx)
                });
            }
            OwnedMenuItem::SystemMenu(_) => {}
        }
    }

    if count > 20 {
        menu = menu.scrollable(true);
    }

    menu
}
