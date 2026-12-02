//! 마스터 비밀번호 창. 처음이면 두 번 입력해 정하고(setup), 아니면 한 번 입력해 잠금을 푼다.
//! 실제 검증은 앱이 하고, 틀리면 `set_error`로 이 창에 알려 준다.
use crate::i18n::{t, t_args};
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, Window, div, prelude::*, px, rgb};

use crate::secrets::MIN_MASTER_LEN;
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{danger, panel_bg, text, text_dim, button, field, label, line};

pub enum MasterEvent {
    /// (마스터 비밀번호, 확인 입력). 잠금 해제일 때 확인 입력은 빈 문자열
    Submit(String, String),
    Cancelled,
}

pub struct MasterForm {
    setup: bool,
    master: Entity<TextField>,
    confirm: Entity<TextField>,
    error: Option<String>,
    focus_handle: FocusHandle,
}

impl EventEmitter<MasterEvent> for MasterForm {}

impl MasterForm {
    pub fn new(setup: bool, cx: &mut Context<Self>) -> Self {
        let master = cx.new(|cx| TextField::new(&t("master.title"), true, cx));
        let confirm = cx.new(|cx| TextField::new(&t("master.confirmPh"), true, cx));
        cx.subscribe(&master, |this, _, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                this.submit(cx);
            }
        })
        .detach();
        cx.subscribe(&confirm, |this, _, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                this.submit(cx);
            }
        })
        .detach();
        Self { setup, master, confirm, error: None, focus_handle: cx.focus_handle() }
    }

    /// 처음 보이는 입력칸
    pub fn first_focus(&self, cx: &App) -> FocusHandle {
        self.master.focus_handle(cx)
    }

    pub fn set_error(&mut self, msg: String, cx: &mut Context<Self>) {
        self.error = Some(msg);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let master = self.master.read(cx).text().to_string();
        let confirm = self.confirm.read(cx).text().to_string();
        cx.emit(MasterEvent::Submit(master, if self.setup { confirm } else { String::new() }));
    }
}

impl Focusable for MasterForm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MasterForm {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = if self.setup {
            t_args("master.hintSetup", &[("n", &MIN_MASTER_LEN.to_string())])
        } else {
            t("master.hintUnlock")
        };
        let mut body = div().flex().flex_col().gap_3().child(div().text_size(px(12.)).text_color(rgb(text_dim())).child(hint)).child(field(t("master.title"), self.master.clone()));
        if self.setup {
            body = body.child(field(t("master.confirmLabel"), self.confirm.clone()));
        }
        if let Some(e) = &self.error {
            body = body.child(div().text_color(rgb(danger())).text_size(px(12.)).child(e.clone()));
        }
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
            .child(label(if self.setup { t("master.titleSetup") } else { t("master.title") }).text_size(px(14.)).text_color(rgb(text())))
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(button("master-cancel", t("common.cancel"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(MasterEvent::Cancelled))))
                    .child(button("master-ok", t("common.ok"), true).on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
            )
    }
}
