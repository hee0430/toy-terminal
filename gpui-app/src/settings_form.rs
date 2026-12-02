//! 설정 창: 글꼴, 글자 크기, 스크롤백, 연결 유지, 테마, 색상 구성, 키워드 강조 켜기/끄기.
//! 키워드 단어 목록과 AI 설정은 이 창에서 고치지 않고 settings.json에 그대로 남는다.
use crate::i18n::t;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, Window, div, prelude::*, px, rgb};

use crate::settings::{AUTO, Settings, bundled_schemes, clamp_keepalive, clamp_scrollback, clamp_size};
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{ACCENT, HOVER_BG, PANEL_BG, TEXT, TEXT_DIM, button, field, label};

pub enum SettingsEvent {
    Saved(Box<Settings>),
    Cancelled,
}

pub struct SettingsForm {
    settings: Settings,
    font_family: Entity<TextField>,
    font_size: Entity<TextField>,
    scrollback: Entity<TextField>,
    keepalive: Entity<TextField>,
    scheme_search: Entity<TextField>,
    focus_handle: FocusHandle,
}

impl EventEmitter<SettingsEvent> for SettingsForm {}

impl SettingsForm {
    pub fn new(settings: Settings, cx: &mut Context<Self>) -> Self {
        let mk = |ph: &str, text: String, cx: &mut Context<Self>| {
            let f = cx.new(|cx| TextField::new(ph, false, cx));
            f.update(cx, |f, cx| f.set_text(&text, cx));
            f
        };
        let font_family = mk("Cascadia Mono", settings.font_family.clone(), cx);
        let font_size = mk("14", settings.font_size.to_string(), cx);
        let scrollback = mk("10000", settings.scrollback.to_string(), cx);
        let keepalive = mk("30", settings.keepalive.to_string(), cx);
        let scheme_search = mk(&t("settings.schemeSearch"), String::new(), cx);
        // 검색어가 바뀌면 목록을 다시 그린다
        cx.subscribe(&scheme_search, |_, _, _: &TextFieldEvent, cx| cx.notify()).detach();
        Self { settings, font_family, font_size, scrollback, keepalive, scheme_search, focus_handle: cx.focus_handle() }
    }

    fn num(entity: &Entity<TextField>, cx: &Context<Self>) -> f64 {
        entity.read(cx).text().trim().parse::<f64>().unwrap_or(f64::NAN)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let mut s = self.settings.clone();
        s.font_family = self.font_family.read(cx).text().trim().to_string();
        s.font_size = clamp_size(Self::num(&self.font_size, cx));
        s.scrollback = clamp_scrollback(Self::num(&self.scrollback, cx));
        s.keepalive = clamp_keepalive(Self::num(&self.keepalive, cx));
        cx.emit(SettingsEvent::Saved(Box::new(s)));
    }
}

impl Focusable for SettingsForm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsForm {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = |id: &'static str, text: String, selected: bool| button(id, text, selected);

        let theme = div()
            .flex()
            .flex_row()
            .gap_1()
            .child(choice("theme-dark", t("settings.dark"), self.settings.theme == "dark").on_click(cx.listener(|this, _, _, cx| {
                this.settings.theme = "dark".into();
                cx.notify();
            })))
            .child(choice("theme-light", t("settings.light"), self.settings.theme == "light").on_click(cx.listener(|this, _, _, cx| {
                this.settings.theme = "light".into();
                cx.notify();
            })))
            .child(choice("theme-system", t("settings.system"), self.settings.theme == "system").on_click(cx.listener(|this, _, _, cx| {
                this.settings.theme = "system".into();
                cx.notify();
            })));

        let lang = div()
            .flex()
            .flex_row()
            .gap_1()
            .child(choice("lang-system", t("settings.system"), self.settings.lang == "system").on_click(cx.listener(|this, _, _, cx| {
                this.settings.lang = "system".into();
                cx.notify();
            })))
            .child(choice("lang-ko", "한국어".to_string(), self.settings.lang == "ko").on_click(cx.listener(|this, _, _, cx| {
                this.settings.lang = "ko".into();
                cx.notify();
            })))
            .child(choice("lang-en", "English".to_string(), self.settings.lang == "en-US").on_click(cx.listener(|this, _, _, cx| {
                this.settings.lang = "en-US".into();
                cx.notify();
            })));

        let highlight = div()
            .flex()
            .flex_row()
            .gap_1()
            .child(choice("hl-on", t("settings.on"), self.settings.highlight.enabled).on_click(cx.listener(|this, _, _, cx| {
                this.settings.highlight.enabled = true;
                cx.notify();
            })))
            .child(choice("hl-off", t("settings.off"), !self.settings.highlight.enabled).on_click(cx.listener(|this, _, _, cx| {
                this.settings.highlight.enabled = false;
                cx.notify();
            })));

        // 색상 구성: 자동 + 검색 결과 최대 8개
        let query = self.scheme_search.read(cx).text().trim().to_lowercase();
        let matches: Vec<String> = if query.is_empty() {
            Vec::new()
        } else {
            bundled_schemes().iter().filter(|s| s.n.to_lowercase().contains(&query)).take(8).map(|s| s.n.clone()).collect()
        };
        let current = if self.settings.scheme == AUTO { t("settings.schemeAutoLabel").to_string() } else { self.settings.scheme.clone() };
        let scheme = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().text_size(px(13.)).text_color(rgb(ACCENT)).child(current))
                    .child(button("scheme-auto", t("settings.schemeAuto"), false).on_click(cx.listener(|this, _, _, cx| {
                        this.settings.scheme = AUTO.into();
                        cx.notify();
                    }))),
            )
            .child(self.scheme_search.clone())
            .children(matches.into_iter().enumerate().map(|(i, name)| {
                let n = name.clone();
                div()
                    .id(("scheme", i))
                    .px_2()
                    .py_1()
                    .text_size(px(13.))
                    .text_color(rgb(TEXT))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.scheme = n.clone();
                        cx.notify();
                    }))
            }));

        let row = |a: Div2, b: Div2| div().flex().flex_row().gap_3().child(div().flex_1().child(a)).child(div().flex_1().child(b));
        type Div2 = gpui::Div;

        div()
            .track_focus(&self.focus_handle)
            .w(px(520.))
            .max_h(px(660.))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_md()
            .bg(rgb(PANEL_BG))
            .border_1()
            .border_color(rgb(0x555555))
            .text_color(rgb(TEXT))
            .child(label(t("settings.title")).text_size(px(14.)).text_color(rgb(TEXT)))
            .child(row(field(t("settings.font"), self.font_family.clone()), field(t("settings.fontSize"), self.font_size.clone())))
            .child(row(field(t("settings.scrollback"), self.scrollback.clone()), field(t("settings.keepalive"), self.keepalive.clone())))
            .child(field(t("settings.language"), lang))
            .child(field(t("settings.theme"), theme))
            .child(field(t("settings.scheme"), scheme))
            .child(field(t("settings.highlight"), highlight))
            .child(div().text_size(px(11.)).text_color(rgb(TEXT_DIM)).child(t("settings.note")))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(button("settings-cancel", t("common.cancel"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Cancelled))))
                    .child(button("settings-save", t("common.save"), true).on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
            )
    }
}
