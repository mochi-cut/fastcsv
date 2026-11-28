//! Custom `window.prompt` dialog replacing Windows `TaskDialog` (which ignores dark mode and hardcodes an English title).

use gpui_kit::{
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::palette::Palette;

const CONTEXT: &str = "Prompt";

actions!(prompt, [Confirm, Dismiss, SelectNext, SelectPrev]);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, Some(CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("tab", SelectNext, Some(CONTEXT)),
        KeyBinding::new("right", SelectNext, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SelectPrev, Some(CONTEXT)),
        KeyBinding::new("left", SelectPrev, Some(CONTEXT)),
    ]);
    cx.set_prompt_builder(|level, message, detail, buttons, handle, window, cx| {
        let view = cx.new(|cx| PromptDialog::new(level, message, detail, buttons, cx));
        handle.with_view(view, window, cx)
    });
}

struct PromptDialog {
    level: PromptLevel,
    message: SharedString,
    detail: Option<SharedString>,
    buttons: Vec<PromptButton>,
    selected: usize,
    focus: FocusHandle,
}

impl PromptDialog {
    fn new(
        level: PromptLevel,
        message: &str,
        detail: Option<&str>,
        buttons: &[PromptButton],
        cx: &mut Context<Self>,
    ) -> Self {
        let cancel = buttons.iter().position(PromptButton::is_cancel).unwrap_or(buttons.len().saturating_sub(1));
        Self {
            level,
            message: message.to_string().into(),
            detail: detail.map(|d| d.to_string().into()),
            buttons: buttons.to_vec(),
            selected: cancel,
            focus: cx.focus_handle(),
        }
    }

    fn cancel_index(&self) -> usize {
        self.buttons.iter().position(PromptButton::is_cancel).unwrap_or(self.buttons.len().saturating_sub(1))
    }

    fn respond(&mut self, index: usize, cx: &mut Context<Self>) {
        cx.emit(PromptResponse(index));
    }

    fn select(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.buttons.len() as isize;
        if n > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(n) as usize;
            cx.notify();
        }
    }
}

impl EventEmitter<PromptResponse> for PromptDialog {}

impl Focusable for PromptDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PromptDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Reclaim focus while open: dismissing the menu bar restores focus to the grid.
        if !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let palette = Palette::of(cx);
        let icon = match self.level {
            PromptLevel::Info => "ℹ",
            PromptLevel::Warning => "⚠",
            PromptLevel::Critical => "⛔",
        };
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.respond(this.selected, cx)))
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.respond(this.cancel_index(), cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.select(-1, cx)))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(palette.overlay)
            .occlude()
            .child(
                div()
                    .w(px(440.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .bg(palette.dialog)
                    .text_color(palette.foreground)
                    .border_1()
                    .border_color(palette.border)
                    .rounded_lg()
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_3()
                            .child(div().flex_none().text_size(px(18.)).child(icon))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_size(px(14.)).child(self.message.clone()))
                                    .children(self.detail.clone().map(|detail| {
                                        div().text_size(px(13.)).text_color(palette.muted_foreground).child(detail)
                                    })),
                            ),
                    )
                    .child(div().flex().justify_end().gap_2().children(self.buttons.iter().enumerate().map(
                        |(i, button)| {
                            Button::new(("prompt-button", i))
                                .label(button.label().clone())
                                .small()
                                .when(i == self.selected, |b| b.primary())
                                .when(i != self.selected, |b| b.outline())
                                .on_click(cx.listener(move |this, _, _, cx| this.respond(i, cx)))
                        },
                    ))),
            )
    }
}
