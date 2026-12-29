//! 공통 대화상자: 예/아니오 확인, 한 줄 입력, 여러 선택지, "접속 중". 모양은 기존 앱(src/ui.ts, style.css)을 따른다:
//! 취소는 회색으로 왼쪽 끝, 확인은 초록(삭제면 빨강)으로 오른쪽 끝. Esc는 취소, Enter는 확인.
use std::time::Duration;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, TimedTransformation, Transformation, Window, div, prelude::*, px,
    rgb, svg,
};

use crate::i18n::t;
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{cancel_button, dialog_box, ok_button, radio, text, text_dim};

pub enum ConfirmEvent {
    Yes,
    No,
}

pub struct ConfirmView {
    message: String,
    ok_label: String,
    focus_handle: FocusHandle,
    /// 취소·확인 버튼의 포커스. 처음엔 취소에 있고, Enter는 포커스된 버튼을 누른다 (기존 대화상자와 같다)
    no_focus: FocusHandle,
    yes_focus: FocusHandle,
    /// true면 처음 포커스가 확인에 있다
    default_yes: bool,
}

impl EventEmitter<ConfirmEvent> for ConfirmView {}

impl ConfirmView {
    pub fn new(message: String, ok_label: String, cx: &mut Context<Self>) -> Self {
        Self { message, ok_label, focus_handle: cx.focus_handle(), no_focus: cx.focus_handle().tab_index(0).tab_stop(true), yes_focus: cx.focus_handle().tab_index(0).tab_stop(true), default_yes: false }
    }

    /// 처음 포커스를 확인 버튼에 둔다
    pub fn default_yes(mut self) -> Self {
        self.default_yes = true;
        self
    }
}

impl Focusable for ConfirmView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        if self.default_yes { self.yes_focus.clone() } else { self.no_focus.clone() }
    }
}

impl Render for ConfirmView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (no_focus, yes_focus) = (self.no_focus.clone(), self.yes_focus.clone());
        // 라벨이 "삭제"일 때만 빨강 (기존 앱 규칙)
        let danger = self.ok_label == t("common.delete");
        dialog_box(380.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| match ev.keystroke.key.as_str() {
                "escape" => cx.emit(ConfirmEvent::No),
                "enter" => cx.emit(if this.yes_focus.is_focused(window) { ConfirmEvent::Yes } else { ConfirmEvent::No }),
                _ => {}
            }))
            .child(div().my_2().text_size(px(12.)).child(self.message.clone()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_2()
                    .mt_2()
                    .child(cancel_button("confirm-no", t("common.cancel")).track_focus(&no_focus).on_click(cx.listener(|_, _, _, cx| cx.emit(ConfirmEvent::No))))
                    .child(ok_button("confirm-yes", self.ok_label.clone(), danger).track_focus(&yes_focus).on_click(cx.listener(|_, _, _, cx| cx.emit(ConfirmEvent::Yes)))),
            )
    }
}

pub enum PromptEvent {
    Submit(String),
    Cancel,
}

/// 제목 + 라벨 + 한 줄 입력 (기존 `ask`). 비밀번호면 가려서 보인다.
pub struct PromptView {
    title: String,
    label: String,
    field: Entity<TextField>,
    error: Option<String>,
    notes: Vec<String>,
    /// 라벨을 입력칸 위에 세운다 (마스터 비밀번호 창). 아니면 라벨은 왼쪽, 입력칸은 오른쪽.
    stacked: bool,
    focus_handle: FocusHandle,
}

impl EventEmitter<PromptEvent> for PromptView {}

impl PromptView {
    pub fn new(title: String, initial: &str, cx: &mut Context<Self>) -> Self {
        Self::with(title, t("common.name"), initial, false, cx)
    }

    pub fn with(title: String, label: String, initial: &str, password: bool, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new("", password, cx));
        field.update(cx, |f, cx| f.set_text(initial, cx));
        cx.subscribe(&field, |this, field, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                cx.emit(PromptEvent::Submit(field.read(cx).text().to_string()));
                let _ = this;
            }
        })
        .detach();
        Self { title, label, field, error: None, notes: Vec::new(), stacked: false, focus_handle: cx.focus_handle() }
    }

    pub fn notes(mut self, notes: Vec<String>) -> Self {
        self.notes = notes;
        self
    }

    pub fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }

    pub fn set_error(&mut self, msg: String, cx: &mut Context<Self>) {
        self.error = Some(msg);
        cx.notify();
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
        dialog_box(380.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(PromptEvent::Cancel);
                }
            }))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(self.title.clone()))
            .child(if self.stacked {
                div().flex().flex_col().gap_1().my_1().child(div().text_size(px(12.)).child(self.label.clone())).child(self.field.clone())
            } else {
                crate::widgets::field_row(&self.label, self.field.clone()).my_1()
            })
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(11.)).text_color(rgb(crate::widgets::danger())).child(e)))
            .children(self.notes.iter().map(|n| div().text_size(px(10.)).text_color(rgb(text_dim())).child(format!("• {n}"))))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_2()
                    .mt_2()
                    .child(cancel_button("prompt-cancel", t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEvent::Cancel))))
                    .child(ok_button("prompt-ok", t("common.ok"), false).on_click(cx.listener(|this, _, _, cx| {
                        let v = this.field.read(cx).text().to_string();
                        cx.emit(PromptEvent::Submit(v));
                    }))),
            )
    }
}

/// 선택지 하나의 종류
#[derive(Clone, Copy, PartialEq)]
pub enum Opt {
    /// 회색 취소 (Esc도 이 값)
    Cancel,
    Plain,
    /// 초록 확인
    Ok,
}

pub enum ChooseEvent {
    Picked(String),
}

/// 제목 + 본문 줄 + 여러 버튼 (기존 `choose`). Esc는 취소 값.
pub struct ChooseView {
    title: String,
    lines: Vec<String>,
    options: Vec<(String, String, Opt)>,
    focus_handle: FocusHandle,
}

impl EventEmitter<ChooseEvent> for ChooseView {}

impl ChooseView {
    pub fn new(title: String, lines: Vec<String>, options: Vec<(String, String, Opt)>, cx: &mut Context<Self>) -> Self {
        Self { title, lines, options, focus_handle: cx.focus_handle() }
    }
}

impl Focusable for ChooseView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ChooseView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cancel_value = self.options.iter().find(|o| o.2 == Opt::Cancel).map(|o| o.0.clone()).unwrap_or_default();
        dialog_box(380.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(move |_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(ChooseEvent::Picked(cancel_value.clone()));
                }
            }))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(self.title.clone()))
            .child(div().flex().flex_col().gap_1().my_2().text_size(px(12.)).children(self.lines.iter().map(|l| div().child(l.clone()))))
            .child(div().flex().flex_row().justify_between().gap_2().mt_2().children(self.options.iter().enumerate().map(|(i, (value, label, kind))| {
                let v = value.clone();
                let on = cx.listener(move |_, _, _, cx| cx.emit(ChooseEvent::Picked(v.clone())));
                match kind {
                    Opt::Cancel => cancel_button(("choose", i), label.clone()).on_click(on),
                    Opt::Ok => ok_button(("choose", i), label.clone(), false).on_click(on),
                    Opt::Plain => crate::widgets::button(("choose", i), label.clone(), false).on_click(on),
                }
            })))
    }
}

pub enum PermsEvent {
    /// 새 권한 (아래 12비트)
    Apply(u32),
    Cancel,
}

/// SFTP 권한 창: 읽기/쓰기/실행 체크 상자 9개와 8진수 입력칸이 서로 맞물린다.
pub struct PermsView {
    title: String,
    mode: u32,
    octal: Entity<TextField>,
    error: Option<String>,
    focus_handle: FocusHandle,
}

impl EventEmitter<PermsEvent> for PermsView {}

impl PermsView {
    pub fn new(title: String, mode: u32, cx: &mut Context<Self>) -> Self {
        let mode = mode & 0o7777;
        let octal = cx.new(|cx| TextField::new("", false, cx));
        octal.update(cx, |f, cx| f.set_text(&format!("{mode:03o}"), cx));
        cx.subscribe(&octal, |this, f, ev: &TextFieldEvent, cx| match ev {
            // 8진수 칸을 고치면 체크 상자가 따라간다 (올바른 값일 때만)
            TextFieldEvent::Changed => {
                match crate::sftp::parse_octal(f.read(cx).text()) {
                    Some(m) => {
                        this.mode = m;
                        this.error = None;
                    }
                    None => this.error = Some(t("sftp.permsInvalid")),
                }
                cx.notify();
            }
            TextFieldEvent::Enter => this.submit(cx),
            TextFieldEvent::Blur | TextFieldEvent::EnterBack => {}
        })
        .detach();
        Self { title, mode, octal, error: None, focus_handle: cx.focus_handle() }
    }

    pub fn first_focus(&self, cx: &App) -> FocusHandle {
        self.octal.focus_handle(cx)
    }

    fn toggle(&mut self, bit: u32, cx: &mut Context<Self>) {
        self.mode ^= bit;
        self.error = None;
        let text = format!("{:03o}", self.mode);
        self.octal.update(cx, |f, cx| f.set_text(&text, cx));
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match crate::sftp::parse_octal(self.octal.read(cx).text()) {
            Some(m) => cx.emit(PermsEvent::Apply(m)),
            None => {
                self.error = Some(t("sftp.permsInvalid"));
                cx.notify();
            }
        }
    }
}

impl Focusable for PermsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PermsView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = [("sftp.permsOwner", 0o100u32), ("sftp.permsGroup", 0o010), ("sftp.permsOther", 0o001)];
        let cols = [("sftp.permsRead", 4u32), ("sftp.permsWrite", 2), ("sftp.permsExec", 1)];
        dialog_box(380.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(PermsEvent::Cancel);
                }
            }))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(self.title.clone()))
            .child(div().text_size(px(12.)).font_family("Cascadia Mono").child(crate::sftp::perm_string(self.mode)))
            .children(rows.into_iter().map(|(who, unit)| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(70.)).text_size(px(12.)).font_weight(gpui::FontWeight::BOLD).child(t(who)))
                    .children(cols.into_iter().map(|(what, n)| {
                        let bit = unit * n;
                        div().w(px(90.)).child(crate::widgets::checkbox(("perm", bit as usize), t(what), self.mode & bit != 0).on_click(cx.listener(move |this, _, _, cx| this.toggle(bit, cx))))
                    }))
            }))
            .child(crate::widgets::field_row(t("sftp.permsOctal"), self.octal.clone()))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(11.)).text_color(rgb(crate::widgets::danger())).child(e)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_2()
                    .mt_2()
                    .child(cancel_button("perms-cancel", t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(PermsEvent::Cancel))))
                    .child(ok_button("perms-ok", t("sftp.permsApply"), false).on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
            )
    }
}

pub enum SaveRangeEvent {
    /// 마지막 N줄(Some) 또는 전체(None)
    Done(Option<usize>),
    Cancel,
}

/// 탭 내용 저장 범위: 마지막 N줄(기본 1000) 또는 전체 (기존 `askSaveLines`)
pub struct SaveRangeView {
    total: usize,
    all: bool,
    field: Entity<TextField>,
    error: Option<String>,
    focus_handle: FocusHandle,
}

impl EventEmitter<SaveRangeEvent> for SaveRangeView {}

impl SaveRangeView {
    pub fn new(total: usize, default_lines: usize, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new("", false, cx));
        field.update(cx, |f, cx| f.set_text(&default_lines.to_string(), cx));
        cx.subscribe(&field, |this, _, ev: &TextFieldEvent, cx| match ev {
            // 숫자 칸을 만지면 "마지막 N줄"이 선택된다
            TextFieldEvent::Changed => {
                this.all = false;
                cx.notify();
            }
            TextFieldEvent::Enter => this.submit(cx),
            TextFieldEvent::Blur | TextFieldEvent::EnterBack => {}
        })
        .detach();
        Self { total, all: false, field, error: None, focus_handle: cx.focus_handle() }
    }

    pub fn first_focus(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.all {
            return cx.emit(SaveRangeEvent::Done(None));
        }
        match self.field.read(cx).text().trim().parse::<usize>() {
            Ok(n) if n >= 1 => cx.emit(SaveRangeEvent::Done(Some(n))),
            _ => {
                // 닫지 않고 오류를 보인다
                self.error = Some(crate::i18n::t("tabs.saveInvalid"));
                cx.notify();
            }
        }
    }
}

impl Focusable for SaveRangeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SaveRangeView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog_box(380.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(SaveRangeEvent::Cancel);
                }
            }))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(t("tabs.saveTitle")))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .my_1()
                    .child(radio("save-n", t("tabs.saveLast"), !self.all).on_click(cx.listener(|this, _, _, cx| {
                        this.all = false;
                        cx.notify();
                    })))
                    .child(div().w(px(90.)).child(self.field.clone())),
            )
            .child(radio("save-all", t("tabs.saveAll"), self.all).on_click(cx.listener(|this, _, _, cx| {
                this.all = true;
                cx.notify();
            })))
            .child(div().text_size(px(10.)).text_color(rgb(text_dim())).child(crate::i18n::t_args("tabs.saveHint", &[("total", &self.total.to_string())])))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(11.)).text_color(rgb(crate::widgets::danger())).child(e)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_2()
                    .mt_2()
                    .child(cancel_button("save-cancel", t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(SaveRangeEvent::Cancel))))
                    .child(ok_button("save-ok", t("common.ok"), false).on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
            )
    }
}

pub enum QuickConnectEvent {
    /// 호스트, 포트, 사용자(비어 있을 수 있다)
    Connect { host: String, port: u16, user: String },
    Cancel,
}

/// 저장하지 않는 SSH 접속 입력창: 호스트, 포트(기본 22), 사용자(선택)
pub struct QuickConnectView {
    host: Entity<TextField>,
    port: Entity<TextField>,
    user: Entity<TextField>,
    recent: Vec<crate::recent::Entry>,
    error: Option<String>,
    focus_handle: FocusHandle,
}

impl EventEmitter<QuickConnectEvent> for QuickConnectView {}

impl QuickConnectView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let field = |initial: &str, cx: &mut Context<Self>| {
            let f = cx.new(|cx| TextField::new("", false, cx));
            f.update(cx, |f, cx| f.set_text(initial, cx));
            cx.subscribe(&f, |this, _, ev: &TextFieldEvent, cx| {
                if matches!(ev, TextFieldEvent::Enter) {
                    this.submit(cx);
                }
            })
            .detach();
            f
        };
        let (host, port, user) = (field("", cx), field("22", cx), field("", cx));
        Self { host, port, user, recent: crate::recent::load(), error: None, focus_handle: cx.focus_handle() }
    }

    pub fn first_focus(&self, cx: &App) -> FocusHandle {
        self.host.focus_handle(cx)
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let host = self.host.read(cx).text().trim().to_string();
        let port = self.port.read(cx).text().trim().to_string();
        if host.is_empty() {
            self.error = Some(t("connect.quickHostEmpty"));
            return cx.notify();
        }
        let Some(port) = port.parse::<u16>().ok().filter(|p| *p >= 1) else {
            self.error = Some(t("connect.quickPortInvalid"));
            return cx.notify();
        };
        let user = self.user.read(cx).text().trim().to_string();
        cx.emit(QuickConnectEvent::Connect { host, port, user });
    }

    /// 최근 항목을 세 칸에 채운다
    fn fill(&mut self, e: &crate::recent::Entry, cx: &mut Context<Self>) {
        self.host.update(cx, |f, cx| f.set_text(&e.host, cx));
        self.port.update(cx, |f, cx| f.set_text(&e.port.to_string(), cx));
        self.user.update(cx, |f, cx| f.set_text(&e.user, cx));
        self.error = None;
        cx.notify();
    }
}

impl Focusable for QuickConnectView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for QuickConnectView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog_box(380.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(QuickConnectEvent::Cancel);
                }
            }))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(t("connect.quickTitle")))
            .child(crate::widgets::field_row(t("connect.quickHost"), self.host.clone()).my_1())
            .child(crate::widgets::field_row(t("connect.quickPort"), self.port.clone()).my_1())
            .child(crate::widgets::field_row(t("connect.quickUser"), self.user.clone()).my_1())
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(11.)).text_color(rgb(crate::widgets::danger())).child(e)))
            .when(!self.recent.is_empty(), |d| {
                d.child(div().mt_1().text_size(px(11.)).text_color(rgb(text_dim())).child(t("connect.quickRecent"))).child(
                    div().flex().flex_col().max_h(px(180.)).children(self.recent.iter().cloned().enumerate().map(|(i, e)| {
                        let caption = format!("{}{}{}", if e.user.is_empty() { String::new() } else { format!("{}@", e.user) }, e.host, if e.port == 22 { String::new() } else { format!(":{}", e.port) });
                        let (pick, del) = (e.clone(), e);
                        div()
                            .id(("quick-recent", i))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .hover(|s| s.bg(rgb(crate::widgets::hover())))
                            .child(caption)
                            .child(
                                div()
                                    .id(("quick-recent-del", i))
                                    .px_1()
                                    .text_size(px(11.))
                                    .text_color(rgb(text_dim()))
                                    .hover(|s| s.text_color(rgb(text())))
                                    // 지우기를 눌러도 아래 항목의 클릭(채우기)이 함께 동작하지 않게 한다
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.recent = crate::recent::remove(&del);
                                        cx.notify();
                                    }))
                                    .child("✕"),
                            )
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                if ev.click_count() >= 2 {
                                    cx.emit(QuickConnectEvent::Connect { host: pick.host.clone(), port: pick.port, user: pick.user.clone() });
                                } else {
                                    this.fill(&pick, cx);
                                }
                            }))
                    })),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_2()
                    .mt_2()
                    .child(cancel_button("quick-cancel", t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(QuickConnectEvent::Cancel))))
                    .child(ok_button("quick-ok", t("connect.quickConnect"), false).on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
            )
    }
}

const SPINNER_SVG: &[u8] = include_bytes!("../assets/spinner.svg");

pub enum ConnectingEvent {
    Cancel,
}

/// "접속 중" 모달: 돌아가는 고리와 문구, 취소 버튼. Esc로는 닫히지 않는다 (기존 앱 규칙).
pub struct ConnectingView {
    message: String,
    focus_handle: FocusHandle,
}

impl EventEmitter<ConnectingEvent> for ConnectingView {}

impl ConnectingView {
    pub fn new(message: String, cx: &mut Context<Self>) -> Self {
        Self { message, focus_handle: cx.focus_handle() }
    }
}

impl Focusable for ConnectingView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ConnectingView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 0.9초에 한 바퀴. 색은 SVG가 아니라 text_color를 따른다
        let spinner = svg()
            .data(SPINNER_SVG)
            .size(px(30.))
            .text_color(rgb(text()))
            .with_timed_transformation(TimedTransformation::rotation(Duration::from_millis(900), Transformation::default()));
        dialog_box(300.)
            .track_focus(&self.focus_handle)
            .items_center()
            .child(div().my_2().child(spinner))
            .child(div().text_size(px(12.)).text_color(rgb(text())).child(self.message.clone()))
            .child(div().mt_2().child(cancel_button("connecting-cancel", t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectingEvent::Cancel)))))
    }
}
