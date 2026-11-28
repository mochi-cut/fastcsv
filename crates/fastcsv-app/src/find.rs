use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use fastcsv_core::{CellPos, Matcher, SearchQuery, Selection};
use gpui_kit::{
    assets::IconName,
    component::{
        Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{actions::*, editor::CsvEditor, palette::Palette, workspace::Workspace};

const MATCH_LIMIT: usize = 100_000;
const DEBOUNCE: Duration = Duration::from_millis(150);
const BAR_GAP: f32 = 6.;
const TOGGLE_WIDTH: f32 = 24.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BarMode {
    #[default]
    Hidden,
    Find,
    Replace,
    GoTo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterSearch {
    JumpFromActive,
    ReplaceAll,
}

#[derive(Default)]
pub(crate) struct FindState {
    pub(crate) mode: BarMode,
    query_input: Option<Entity<InputState>>,
    replace_input: Option<Entity<InputState>>,
    goto_input: Option<Entity<InputState>>,
    case_sensitive: bool,
    whole_cell: bool,
    regex: bool,
    /// Sorted in row-major order (required for `binary_search` / `partition_point`).
    matches: Arc<[CellPos]>,
    truncated: bool,
    searching: bool,
    matches_editor: Option<EntityId>,
    matches_version: Option<u64>,
    error: Option<SharedString>,
    matcher: Option<Matcher>,
    after_search: Option<AfterSearch>,
    cancel: Arc<AtomicBool>,
    _search_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl FindState {
    fn is_searching_mode(&self) -> bool {
        matches!(self.mode, BarMode::Find | BarMode::Replace)
    }

    pub(crate) fn needs_sync(&self, active_editor: Option<EntityId>) -> bool {
        self.is_searching_mode() && self.matches_editor != active_editor
    }

    fn cancel_running(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self._search_task = None;
        self.searching = false;
    }

    fn clear_matches(&mut self) {
        self.matches = Arc::default();
        self.matches_editor = None;
        self.matches_version = None;
        self.truncated = false;
    }
}

impl Workspace {
    fn query(&self, cx: &App) -> SearchQuery {
        SearchQuery {
            text: self.find.query_input.as_ref().map(|i| i.read(cx).value().to_string()).unwrap_or_default(),
            case_sensitive: self.find.case_sensitive,
            whole_cell: self.find.whole_cell,
            regex: self.find.regex,
        }
    }

    /// Focuses `input` and re-checks on `window.defer` because closing a menu bar restores focus
    /// to the grid afterward; GPUI diffs focus on draw, so the transient blur does not close it.
    fn focus_find_input(
        &self,
        input: &Entity<InputState>,
        still_wanted: impl Fn(&Workspace) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = input.read(cx).focus_handle(cx);
        let input = input.clone();
        input.update(cx, |s, cx| s.focus(window, cx));
        let this = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let Some(this) = this.upgrade() else { return };
            if still_wanted(this.read(cx)) && !handle.is_focused(window) {
                input.update(cx, |s, cx| s.focus(window, cx));
            }
        });
    }

    fn ensure_find_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.query_input.is_some() {
            return;
        }
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("find.placeholder")));
        let replace = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("find.replace_placeholder")));
        let goto = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("find.goto_placeholder")));
        let query_sub = cx.subscribe_in(&query, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Change => this.schedule_search(Some(AfterSearch::JumpFromActive), cx),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
            _ => {}
        });
        self.find._subscriptions.push(query_sub);
        for input in [&replace, &goto] {
            let sub = cx.subscribe_in(input, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Focus | InputEvent::Blur) {
                    cx.notify();
                }
            });
            self.find._subscriptions.push(sub);
        }
        self.find.query_input = Some(query);
        self.find.replace_input = Some(replace);
        self.find.goto_input = Some(goto);
    }

    pub(crate) fn relocalize_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inputs = [
            (self.find.query_input.clone(), tr!("find.placeholder")),
            (self.find.replace_input.clone(), tr!("find.replace_placeholder")),
            (self.find.goto_input.clone(), tr!("find.goto_placeholder")),
        ];
        for (input, placeholder) in inputs {
            if let Some(input) = input {
                input.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
            }
        }
    }

    pub(crate) fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        editor.update(cx, |ed, cx| ed.finish_editing(window, cx));
        self.ensure_find_inputs(window, cx);
        let was_open = self.find.is_searching_mode();
        self.find.mode = if replace { BarMode::Replace } else { BarMode::Find };
        if let Some(input) = self.find.query_input.clone() {
            input.update(cx, |state, cx| state.select_all(window, cx));
            // Retain focus when opened via MenuBar, which restores prior focus on dismiss.
            self.focus_find_input(&input, |ws| ws.find.is_searching_mode() && ws.active_editor().is_some(), window, cx);
        }
        if !was_open || !self.matches_are_fresh(&editor, cx) {
            self.run_search(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_editor().is_none() {
            return;
        }
        match self.find.mode {
            BarMode::Find => {
                self.find.mode = BarMode::Replace;
                let has_query = self.find.query_input.as_ref().is_some_and(|i| !i.read(cx).value().is_empty());
                let target = if has_query { self.find.replace_input.clone() } else { self.find.query_input.clone() };
                if let Some(input) = target {
                    self.focus_find_input(
                        &input,
                        |ws| ws.find.is_searching_mode() && ws.active_editor().is_some(),
                        window,
                        cx,
                    );
                }
                cx.notify();
            }
            BarMode::Replace => {
                self.find.mode = BarMode::Find;
                if let Some(input) = self.find.query_input.clone() {
                    self.focus_find_input(
                        &input,
                        |ws| ws.find.is_searching_mode() && ws.active_editor().is_some(),
                        window,
                        cx,
                    );
                }
                cx.notify();
            }
            BarMode::Hidden | BarMode::GoTo => {}
        }
    }

    pub(crate) fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        editor.update(cx, |ed, cx| {
            ed.finish_editing(window, cx);
            ed.set_search_highlights(Arc::default(), cx);
        });
        self.ensure_find_inputs(window, cx);
        self.find.cancel_running();
        self.find.clear_matches();
        self.find.mode = BarMode::GoTo;
        if let Some(input) = self.find.goto_input.clone() {
            input.update(cx, |state, cx| state.set_value("", window, cx));
            self.focus_find_input(
                &input,
                |ws| ws.find.mode == BarMode::GoTo && ws.active_editor().is_some(),
                window,
                cx,
            );
        }
        cx.notify();
    }

    pub(crate) fn confirm_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        let text = self.find.goto_input.as_ref().map(|i| i.read(cx).value().to_string()).unwrap_or_default();
        if editor.update(cx, |ed, cx| ed.jump_to_goto(&text, cx)) {
            self.close_bar(window, cx);
        }
    }

    pub(crate) fn close_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.mode == BarMode::Hidden {
            return;
        }
        self.find.cancel_running();
        self.find.mode = BarMode::Hidden;
        self.find.clear_matches();
        if let Some(editor) = self.active_editor().cloned() {
            editor.update(cx, |ed, cx| ed.set_search_highlights(Arc::default(), cx));
        }
        self.focus_content(window, cx);
        cx.notify();
    }

    pub(crate) fn sync_find_to_active_tab(&mut self, cx: &mut Context<Self>) {
        if !self.find.is_searching_mode() {
            return;
        }
        self.find.cancel_running();
        self.find.clear_matches();
        if self.active_editor().is_some() {
            self.run_search(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn on_editor_changed(&mut self, editor: &Entity<CsvEditor>, cx: &mut Context<Self>) {
        if self.find.is_searching_mode()
            && self.active_editor().is_some_and(|active| active == editor)
            && self.find.matches_version != Some(editor.read(cx).version)
        {
            self.schedule_search(None, cx);
        }
    }

    fn schedule_search(&mut self, after: Option<AfterSearch>, cx: &mut Context<Self>) {
        self.find.cancel.store(true, Ordering::Relaxed);
        self.find.searching = true;
        if after.is_some() {
            self.find.after_search = after;
        }
        self.find._search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |ws, cx| ws.run_search(None, cx)).ok();
        }));
        cx.notify();
    }

    fn run_search(&mut self, after: Option<AfterSearch>, cx: &mut Context<Self>) {
        if after.is_some() {
            self.find.after_search = after;
        }
        self.find.cancel.store(true, Ordering::Relaxed);
        let Some(editor) = self.active_editor().cloned() else {
            self.find.clear_matches();
            self.find.searching = false;
            self.find.after_search = None;
            self.find._search_task = None;
            cx.notify();
            return;
        };
        let editor_id = editor.entity_id();
        let (snapshot, version) = {
            let ed = editor.read(cx);
            (ed.doc.snapshot(), ed.version)
        };
        let matcher = match Matcher::new(&self.query(cx)) {
            Ok(Some(m)) => m,
            other => {
                self.find.error = other.err().map(Into::into);
                self.find.matcher = None;
                self.find.matches = Arc::default();
                self.find.matches_editor = Some(editor_id);
                self.find.matches_version = Some(version);
                self.find.truncated = false;
                self.find.searching = false;
                self.find.after_search = None;
                self.find._search_task = None;
                editor.update(cx, |ed, cx| ed.set_search_highlights(Arc::default(), cx));
                cx.notify();
                return;
            }
        };
        self.find.error = None;
        self.find.matcher = Some(matcher.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.find.cancel = cancel.clone();
        self.find.searching = true;
        let cancel_bg = cancel.clone();
        self.find._search_task = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { snapshot.find_all(&matcher, MATCH_LIMIT, &cancel_bg) }).await;
            if result.cancelled || cancel.load(Ordering::Relaxed) {
                return;
            }
            let matches: Arc<[CellPos]> = result.cells.into();
            this.update(cx, |ws, cx| {
                if !ws.find.is_searching_mode() || ws.active_editor().is_none_or(|ed| ed.entity_id() != editor_id) {
                    return;
                }
                ws.find.matches = matches.clone();
                ws.find.truncated = result.truncated;
                ws.find.matches_editor = Some(editor_id);
                ws.find.matches_version = Some(version);
                ws.find.searching = false;
                editor.update(cx, |ed, cx| ed.set_search_highlights(matches, cx));
                match ws.find.after_search.take() {
                    Some(AfterSearch::JumpFromActive) => {
                        let active = editor.read(cx).selection.active();
                        if let Some(i) = ws.match_at_or_after(active, true) {
                            ws.go_to_match(&editor, i, cx);
                        }
                    }
                    Some(AfterSearch::ReplaceAll) => ws.replace_all(cx),
                    None => {}
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn matches_are_fresh(&self, editor: &Entity<CsvEditor>, cx: &App) -> bool {
        !self.find.searching
            && self.find.matches_editor == Some(editor.entity_id())
            && self.find.matches_version == Some(editor.read(cx).version)
    }

    fn match_at_or_after(&self, pos: CellPos, inclusive: bool) -> Option<usize> {
        let m = &self.find.matches;
        if m.is_empty() {
            return None;
        }
        let i = if inclusive { m.partition_point(|p| *p < pos) } else { m.partition_point(|p| *p <= pos) };
        Some(if i < m.len() { i } else { 0 })
    }

    fn match_before(&self, pos: CellPos) -> Option<usize> {
        let m = &self.find.matches;
        if m.is_empty() {
            return None;
        }
        let i = m.partition_point(|p| *p < pos);
        Some(if i == 0 { m.len() - 1 } else { i - 1 })
    }

    fn go_to_match(&mut self, editor: &Entity<CsvEditor>, index: usize, cx: &mut Context<Self>) {
        let Some(&pos) = self.find.matches.get(index) else { return };
        editor.update(cx, |ed, cx| {
            ed.selection = Selection::at(pos);
            ed.reveal(pos);
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn find_next(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        if !self.find.is_searching_mode() {
            self.open_find(false, window, cx);
            return;
        }
        if !self.matches_are_fresh(&editor, cx) {
            self.run_search(Some(AfterSearch::JumpFromActive), cx);
            return;
        }
        let active = editor.read(cx).selection.active();
        let index = if forward { self.match_at_or_after(active, false) } else { self.match_before(active) };
        match index {
            Some(i) => self.go_to_match(&editor, i, cx),
            None => cx.notify(),
        }
    }

    fn replacement(&self, cx: &App) -> String {
        self.find.replace_input.as_ref().map(|i| i.read(cx).value().to_string()).unwrap_or_default()
    }

    pub(crate) fn replace_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        let pos = editor.read(cx).selection.active();
        let on_match = self.matches_are_fresh(&editor, cx) && self.find.matches.binary_search(&pos).is_ok();
        let Some(matcher) = self.find.matcher.clone().filter(|_| on_match) else {
            self.find_next(true, window, cx);
            return;
        };
        let replacement = self.replacement(cx);
        let next = self.match_at_or_after(pos, false);
        editor.update(cx, |ed, cx| {
            let current = ed.doc.cell(pos.row, pos.col).into_owned();
            let replaced = matcher.replace(&current, &replacement).into_owned();
            if replaced != current {
                ed.doc.edit(pos, |e| e.set_cells([(pos, replaced)]));
                ed.changed(cx);
            }
        });
        // Editing one cell leaves other match positions valid, so advance using the existing list.
        if let Some(i) = next.filter(|&i| self.find.matches[i] != pos) {
            self.go_to_match(&editor, i, cx);
        }
    }

    pub(crate) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        if !self.matches_are_fresh(&editor, cx) {
            self.run_search(Some(AfterSearch::ReplaceAll), cx);
            return;
        }
        let Some(matcher) = self.find.matcher.clone() else { return };
        let replacement = self.replacement(cx);
        let matches = self.find.matches.clone();
        let truncated = self.find.truncated;
        editor.update(cx, |ed, cx| {
            let changes: Vec<(CellPos, String)> = matches
                .iter()
                .filter_map(|&pos| {
                    let current = ed.doc.cell(pos.row, pos.col);
                    let replaced = matcher.replace(&current, &replacement);
                    (replaced != current).then(|| (pos, replaced.into_owned()))
                })
                .collect();
            if changes.is_empty() {
                ed.set_message(tr!("msg.nothing_replaced"), cx);
                return;
            }
            let count = changes.len();
            let before = ed.selection.active();
            ed.doc.edit(before, |e| e.set_cells(changes));
            ed.changed(cx);
            let message = if truncated {
                tr!("msg.replaced_truncated", count = count, limit = MATCH_LIMIT)
            } else {
                tr!("msg.replaced", count = count)
            };
            ed.set_message(message, cx);
        });
    }

    fn toggle_option(&mut self, option: fn(&mut FindState) -> &mut bool, cx: &mut Context<Self>) {
        let flag = option(&mut self.find);
        *flag = !*flag;
        if self.find.is_searching_mode() {
            self.run_search(None, cx);
        }
        cx.notify();
    }
}

pub(crate) fn register_actions(div: Div, cx: &mut Context<Workspace>) -> Div {
    div.on_action(cx.listener(|this, _: &OpenFind, window, cx| this.open_find(false, window, cx)))
        .on_action(cx.listener(|this, _: &OpenReplace, window, cx| this.open_find(true, window, cx)))
        .on_action(cx.listener(|this, _: &OpenGoToLine, window, cx| this.open_goto(window, cx)))
        .on_action(cx.listener(|this, _: &FindNext, window, cx| this.find_next(true, window, cx)))
        .on_action(cx.listener(|this, _: &FindPrev, window, cx| this.find_next(false, window, cx)))
        .on_action(cx.listener(|this, _: &CloseBar, window, cx| this.close_bar(window, cx)))
        .on_action(cx.listener(|this, _: &ReplaceNext, window, cx| this.replace_next(window, cx)))
        .on_action(cx.listener(|this, _: &ReplaceAll, _, cx| {
            if this.find.mode == BarMode::Replace {
                this.replace_all(cx)
            }
        }))
        .on_action(
            cx.listener(|this, _: &ToggleCaseSensitive, _, cx| this.toggle_option(|f| &mut f.case_sensitive, cx)),
        )
        .on_action(cx.listener(|this, _: &ToggleWholeCell, _, cx| this.toggle_option(|f| &mut f.whole_cell, cx)))
        .on_action(cx.listener(|this, _: &ToggleRegex, _, cx| this.toggle_option(|f| &mut f.regex, cx)))
        .on_action(cx.listener(|this, _: &ConfirmGoToLine, window, cx| this.confirm_goto(window, cx)))
}

#[derive(IntoElement)]
struct FindInput {
    state: Entity<InputState>,
    palette: Palette,
    error: bool,
    suffix: Option<AnyElement>,
}

impl FindInput {
    fn new(state: Entity<InputState>, palette: Palette) -> Self {
        Self { state, palette, error: false, suffix: None }
    }

    fn error(mut self, error: bool) -> Self {
        self.error = error;
        self
    }

    fn suffix(mut self, suffix: impl IntoElement) -> Self {
        self.suffix = Some(suffix.into_any_element());
        self
    }
}

impl RenderOnce for FindInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let border_color = if self.error {
            self.palette.error_foreground
        } else if focused {
            self.palette.active_cell
        } else {
            self.palette.border
        };
        Input::new(&self.state)
            .small()
            .appearance(false)
            .bordered(false)
            .bg(self.palette.background)
            .border_1()
            .border_color(border_color)
            .rounded_sm()
            .when_some(self.suffix, |input, suffix| input.suffix(suffix))
    }
}

pub(crate) fn render_bar(workspace: &Workspace, palette: &Palette, cx: &mut Context<Workspace>) -> Option<AnyElement> {
    let find = &workspace.find;
    if find.mode == BarMode::Hidden {
        return None;
    }
    let editor = workspace.active_editor()?.read(cx);
    let palette = *palette;
    let bar = div()
        .key_context(FIND_BAR)
        .occlude()
        .cursor_default()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py(px(6.))
        .bg(palette.dialog)
        .text_color(palette.foreground)
        .border_t_1()
        .border_color(palette.border)
        .text_size(px(13.));

    let inner = match find.mode {
        BarMode::Hidden => return None,
        BarMode::GoTo => {
            let input = find.goto_input.clone()?;
            let first = 1 + editor.doc.has_header() as usize;
            let last = editor.doc.line_of(editor.doc.row_count().saturating_sub(1));
            bar.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().flex_none().whitespace_nowrap().child(tr!("find.goto_label")))
                            .child(
                                div()
                                    .key_context(GOTO_LINE)
                                    .w(px(240.))
                                    .min_w(px(140.))
                                    .flex_shrink(1.)
                                    .child(FindInput::new(input, palette)),
                            )
                            .child(
                                div().min_w_0().truncate().text_xs().text_color(palette.muted_foreground).child(tr!(
                                    "find.goto_hint",
                                    first = first,
                                    last = last
                                )),
                            ),
                    )
                    .child(
                        Button::new("goto-close")
                            .icon(IconName::Close)
                            .small()
                            .ghost()
                            .tab_stop(false)
                            .accessibility_label(tr!("find.close"))
                            .tooltip(tr!("find.close"))
                            .on_click(cx.listener(|this, _, window, cx| this.close_bar(window, cx))),
                    ),
            )
        }
        BarMode::Find | BarMode::Replace => {
            let query = find.query_input.clone()?;
            let replace = find.replace_input.clone()?;
            let is_replace = find.mode == BarMode::Replace;
            let has_query = !query.read(cx).value().is_empty();
            let active = editor.selection.active();
            let plus = if find.truncated { "+" } else { "" };
            let count = format!("{}{plus}", find.matches.len());
            let error_text = find.error.as_ref().map(|e| tr!("find.invalid_regex", detail = e.to_string()));
            let status = if error_text.is_some() || !has_query {
                String::new()
            } else if find.searching && find.matches.is_empty() {
                tr!("find.searching")
            } else if find.matches.is_empty() {
                tr!("find.no_results")
            } else if let Ok(i) = find.matches.binary_search(&active) {
                tr!("find.position", index = i + 1, count = count)
            } else {
                tr!("find.count", count = count)
            };

            let toggle = |id: &'static str, icon: IconName, on: bool, a11y: String, tooltip: String| {
                Button::new(id)
                    .icon(icon)
                    .accessibility_label(a11y)
                    .with_size(px(20.))
                    .ghost()
                    .tab_stop(false)
                    .selected(on)
                    .toggled(on)
                    .when(on, |b| b.border_1().border_color(palette.selection_border).bg(palette.selection))
                    .tooltip(tooltip)
            };
            let toggles = div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    toggle(
                        "find-case",
                        IconName::CaseSensitive,
                        find.case_sensitive,
                        tr!("find.case_sensitive"),
                        tr!("find.case_sensitive"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_option(|f| &mut f.case_sensitive, cx))),
                )
                .child(
                    toggle(
                        "find-whole",
                        IconName::WholeWord,
                        find.whole_cell,
                        tr!("find.whole_cell"),
                        tr!("find.whole_cell_tooltip"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_option(|f| &mut f.whole_cell, cx))),
                )
                .child(
                    toggle("find-regex", IconName::Regex, find.regex, tr!("find.regex"), tr!("find.regex"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_option(|f| &mut f.regex, cx))),
                );

            let find_row = div()
                .flex()
                .items_center()
                .gap(px(BAR_GAP))
                .min_w_0()
                .child(
                    div()
                        .key_context(FIND_QUERY)
                        .w(px(280.))
                        .min_w(px(150.))
                        .flex_shrink(1.)
                        .child(FindInput::new(query, palette).error(error_text.is_some()).suffix(toggles)),
                )
                .child(
                    div()
                        .min_w(px(72.))
                        .px_1()
                        .text_xs()
                        .whitespace_nowrap()
                        .text_color(palette.muted_foreground)
                        .child(status),
                )
                .child(
                    Button::new("find-prev")
                        .icon(IconName::ArrowUp)
                        .small()
                        .ghost()
                        .tab_stop(false)
                        .accessibility_label(tr!("find.prev"))
                        .tooltip(tr!("find.prev"))
                        .on_click(cx.listener(|this, _, window, cx| this.find_next(false, window, cx))),
                )
                .child(
                    Button::new("find-next")
                        .icon(IconName::ArrowDown)
                        .small()
                        .ghost()
                        .tab_stop(false)
                        .accessibility_label(tr!("find.next"))
                        .tooltip(tr!("find.next"))
                        .on_click(cx.listener(|this, _, window, cx| this.find_next(true, window, cx))),
                );

            let rows =
                div().flex().flex_col().flex_1().min_w_0().gap(px(BAR_GAP)).child(find_row).when(is_replace, |col| {
                    col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(BAR_GAP))
                            .min_w_0()
                            .child(
                                div()
                                    .key_context(REPLACE_QUERY)
                                    .w(px(280.))
                                    .min_w(px(150.))
                                    .flex_shrink(1.)
                                    .child(FindInput::new(replace, palette)),
                            )
                            .child(
                                Button::new("replace-one")
                                    .label(tr!("find.replace"))
                                    .small()
                                    .tab_stop(false)
                                    .tooltip(tr!("find.replace_tooltip"))
                                    .on_click(cx.listener(|this, _, window, cx| this.replace_next(window, cx))),
                            )
                            .child(
                                Button::new("replace-all")
                                    .label(tr!("find.replace_all"))
                                    .small()
                                    .tab_stop(false)
                                    .tooltip(tr!("find.replace_all_tooltip"))
                                    .on_click(cx.listener(|this, _, _, cx| this.replace_all(cx))),
                            ),
                    )
                });

            let toggle_replace_btn = Button::new("find-toggle-replace")
                .icon(if is_replace { IconName::ChevronDown } else { IconName::ChevronRight })
                .accessibility_label(tr!("find.toggle_replace"))
                .tooltip(tr!("find.toggle_replace"))
                .aria_expanded(is_replace)
                .small()
                .ghost()
                .tab_stop(false)
                .w(px(TOGGLE_WIDTH))
                .when(is_replace, |b| b.h_auto())
                .on_click(cx.listener(|this, _, window, cx| this.toggle_replace(window, cx)));

            let close_btn = Button::new("find-close")
                .icon(IconName::Close)
                .small()
                .ghost()
                .tab_stop(false)
                .accessibility_label(tr!("find.close"))
                .tooltip(tr!("find.close"))
                .on_click(cx.listener(|this, _, window, cx| this.close_bar(window, cx)));

            let error_indent = TOGGLE_WIDTH + BAR_GAP;

            bar.child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .flex()
                            .items_stretch()
                            .flex_1()
                            .min_w_0()
                            .gap(px(BAR_GAP))
                            .child(toggle_replace_btn)
                            .child(rows),
                    )
                    .child(close_btn),
            )
            .when_some(error_text, |bar, err| {
                bar.child(div().pl(px(error_indent)).text_xs().text_color(palette.error_foreground).child(err))
            })
        }
    };

    // Keep `EDITOR` in the key-context chain so Ctrl+F / Ctrl+H / F3 / Ctrl+G still work from inside the bar.
    Some(div().key_context(EDITOR).flex_none().w_full().child(inner).into_any_element())
}
