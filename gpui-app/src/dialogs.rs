//! 작은 대화상자 둘: 예/아니오 확인, 한 줄 이름 입력.
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, Window, div, prelude::*, px, rgb};

use crate::i18n::t;
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{danger, panel_bg, text, button, line};

pub enum ConfirmEvent {
    Yes,
    No,
}

pub struct ConfirmView {
    message: String,
    ok_label: String,
    focus_handle: FocusHandle,
}

impl EventEmitter<ConfirmEvent> for ConfirmView {}

impl ConfirmView {
    pub fn new(message: String, ok_label: String, cx: &mut Context<Self>) -> Self {
        Self { message, ok_label, focus_handle: cx.focus_handle() }
    }
}

impl Focusable for ConfirmView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ConfirmView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .w(px(420.))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_md()
            .bg(rgb(panel_bg()))
            .border_1()
            .border_color(rgb(line()))
            .text_color(rgb(text()))
            .child(div().text_size(px(13.)).text_color(rgb(if self.ok_label == t("common.delete") { danger() } else { text() })).child(self.message.clone()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(button("confirm-no", t("common.cancel"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(ConfirmEvent::No))))
                    .child(button("confirm-yes", self.ok_label.clone(), true).on_click(cx.listener(|_, _, _, cx| cx.emit(ConfirmEvent::Yes)))),
            )
    }
}

pub enum PromptEvent {
    Submit(String),
    Cancel,
}

pub struct PromptView {
    title: String,
    field: Entity<TextField>,
    focus_handle: FocusHandle,
}

impl EventEmitter<PromptEvent> for PromptView {}

impl PromptView {
    pub fn new(title: String, initial: &str, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new("", false, cx));
        field.update(cx, |f, cx| f.set_text(initial, cx));
        cx.subscribe(&field, |this, field, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                cx.emit(PromptEvent::Submit(field.read(cx).text().trim().to_string()));
                let _ = this;
            }
        })
        .detach();
        Self { title, field, focus_handle: cx.focus_handle() }
    }

    pub fn first_focus(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Focusable for PromptView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PromptView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .w(px(380.))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_md()
            .bg(rgb(panel_bg()))
            .border_1()
            .border_color(rgb(line()))
            .text_color(rgb(text()))
            .child(div().text_size(px(13.)).child(self.title.clone()))
            .child(self.field.clone())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(button("prompt-cancel", t("common.cancel"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEvent::Cancel))))
                    .child(button("prompt-ok", t("common.ok"), true).on_click(cx.listener(|this, _, _, cx| {
                        let v = this.field.read(cx).text().trim().to_string();
                        cx.emit(PromptEvent::Submit(v));
                    }))),
            )
    }
}
