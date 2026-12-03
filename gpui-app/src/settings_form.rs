//! 설정 창: 글꼴, 글자 크기, 스크롤백, 연결 유지, 테마, 색상 구성, 키워드 강조 켜기/끄기.
//! 키워드 단어(글자색·배경색·대소문자)는 이 창에서 고친다. AI 설정은 고치지 않고 settings.json에 그대로 남는다.
use crate::highlight::{HighlightWord, MAX_WORDS, MAX_WORD_LENGTH, normalize_hex};
use crate::i18n::{t, t_args};
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, Window, div, prelude::*, px, rgb};

use crate::settings::{AUTO, Settings, bundled_schemes, clamp_keepalive, clamp_scrollback, clamp_size};
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{accent, hover, panel_bg, text, text_dim, button, field, label, line};

pub enum SettingsEvent {
    Saved(Box<Settings>),
    Cancelled,
    /// 비밀번호 저장소 작업은 앱이 맡는다
    ChangeMaster,
    ResetVault,
}

/// 키워드 단어 한 줄: 단어, 글자색, 배경색 (#RRGGBB, 비우면 칠하지 않음), 대소문자 구분
struct WordRow {
    text: Entity<TextField>,
    color: Entity<TextField>,
    bg: Entity<TextField>,
    case_sensitive: bool,
}

pub struct SettingsForm {
    words: Vec<WordRow>,
    error: Option<String>,
    settings: Settings,
    font_family: Entity<TextField>,
    font_size: Entity<TextField>,
    scrollback: Entity<TextField>,
    keepalive: Entity<TextField>,
    scheme_search: Entity<TextField>,
    editor: Entity<TextField>,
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
        let editor = mk(&t("settings.editorPh"), settings.editor.clone(), cx);
        let scheme_search = mk(&t("settings.schemeSearch"), String::new(), cx);
        // 검색어가 바뀌면 목록을 다시 그린다
        cx.subscribe(&scheme_search, |_, _, _: &TextFieldEvent, cx| cx.notify()).detach();
        let mut words = Vec::new();
        for w in settings.highlight.words.clone() {
            words.push(Self::word_row(&w.text, &w.color, &w.bg, w.case_sensitive, cx));
        }
        Self { words, error: None, settings, font_family, font_size, scrollback, keepalive, scheme_search, editor, focus_handle: cx.focus_handle() }
    }

    fn word_row(text: &str, color: &str, bg: &str, case_sensitive: bool, cx: &mut Context<Self>) -> WordRow {
        let mk = |ph: String, v: &str, cx: &mut Context<Self>| {
            let f = cx.new(|cx| TextField::new(&ph, false, cx));
            f.update(cx, |f, cx| f.set_text(v, cx));
            f
        };
        WordRow { text: mk(t("settings.wordPh"), text, cx), color: mk("#ffffff".into(), color, cx), bg: mk("#c62828".into(), bg, cx), case_sensitive }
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
        s.editor = self.editor.read(cx).text().trim().to_string();
        let mut words = Vec::new();
        for r in &self.words {
            let text = r.text.read(cx).text().trim().to_string();
            if text.is_empty() {
                continue; // 빈 줄은 저장하지 않는다
            }
            if text.chars().count() > MAX_WORD_LENGTH {
                self.error = Some(t_args("settings.errWordLen", &[("n", &MAX_WORD_LENGTH.to_string())]));
                return cx.notify();
            }
            let mut hex = |e: &Entity<TextField>| -> Result<String, String> {
                let v = e.read(cx).text().trim().to_string();
                if v.is_empty() { Ok(String::new()) } else { normalize_hex(&v).ok_or_else(|| t_args("settings.errColor", &[("value", &v)])) }
            };
            let (color, bg) = match (hex(&r.color), hex(&r.bg)) {
                (Ok(c), Ok(b)) => (c, b),
                (Err(e), _) | (_, Err(e)) => {
                    self.error = Some(e);
                    return cx.notify();
                }
            };
            let color = if color.is_empty() && bg.is_empty() { "#ffffff".to_string() } else { color };
            words.push(HighlightWord { text, color, bg, case_sensitive: r.case_sensitive });
        }
        s.highlight.words = words;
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
                    .child(div().text_size(px(13.)).text_color(rgb(accent())).child(current))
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
                    .text_color(rgb(text()))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(hover())))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.scheme = n.clone();
                        cx.notify();
                    }))
            }));

        let dbl = |id: &'static str, text: String, mode: &'static str, cur: &str| choice(id, text, cur == mode);
        let dblclick = div()
            .flex()
            .flex_row()
            .gap_1()
            .child(dbl("dbl-ed", t("settings.dblEditDownload"), "edit-download", &self.settings.dblclick).on_click(cx.listener(|this, _, _, cx| {
                this.settings.dblclick = "edit-download".into();
                cx.notify();
            })))
            .child(dbl("dbl-e", t("settings.dblEdit"), "edit", &self.settings.dblclick).on_click(cx.listener(|this, _, _, cx| {
                this.settings.dblclick = "edit".into();
                cx.notify();
            })))
            .child(dbl("dbl-n", t("settings.dblNone"), "none", &self.settings.dblclick).on_click(cx.listener(|this, _, _, cx| {
                this.settings.dblclick = "none".into();
                cx.notify();
            })));

        let words = div()
            .flex()
            .flex_col()
            .gap_1()
            .children(self.words.iter().enumerate().map(|(i, r)| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(r.text.clone()))
                    .child(div().w(px(84.)).child(r.color.clone()))
                    .child(div().w(px(84.)).child(r.bg.clone()))
                    .child(button(("word-case", i), "Aa", r.case_sensitive).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(r) = this.words.get_mut(i) {
                            r.case_sensitive = !r.case_sensitive;
                        }
                        cx.notify();
                    })))
                    .child(button(("word-del", i), "×", false).on_click(cx.listener(move |this, _, _, cx| {
                        if i < this.words.len() {
                            this.words.remove(i);
                        }
                        cx.notify();
                    })))
            }))
            .child(
                div().flex().flex_row().items_center().gap_2().child(div().text_size(px(11.)).text_color(rgb(text_dim())).child(t("settings.wordsHelp"))).child(
                    button("word-add", t("settings.addWord"), false).on_click(cx.listener(|this, _, _, cx| {
                        if this.words.len() < MAX_WORDS {
                            let row = Self::word_row("", "#ffffff", "#c62828", true, cx);
                            this.words.push(row);
                        }
                        cx.notify();
                    })),
                ),
            );

        let row = |a: Div2, b: Div2| div().flex().flex_row().gap_3().child(div().flex_1().child(a)).child(div().flex_1().child(b));
        type Div2 = gpui::Div;

        div()
            .id("settings-box")
            .overflow_y_scroll()
            .track_focus(&self.focus_handle)
            .w(px(560.))
            .max_h(px(680.))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_md()
            .bg(rgb(panel_bg()))
            .border_1()
            .border_color(rgb(line()))
            .text_color(rgb(text()))
            .child(label(t("settings.title")).text_size(px(14.)).text_color(rgb(text())))
            .child(row(field(t("settings.font"), self.font_family.clone()), field(t("settings.fontSize"), self.font_size.clone())))
            .child(row(field(t("settings.scrollback"), self.scrollback.clone()), field(t("settings.keepalive"), self.keepalive.clone())))
            .child(field(t("settings.language"), lang))
            .child(field(t("settings.theme"), theme))
            .child(field(t("settings.scheme"), scheme))
            .child(field(t("settings.highlight"), highlight))
            .child(field(t("settings.words"), words))
            .child(field(t("settings.editor"), self.editor.clone()))
            .child(field(t("settings.dblclick"), dblclick))
            .child(field(
                t("settings.vault"),
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_1()
                    .child(button("vault-change", t("settings.changeMaster"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ChangeMaster))))
                    .child(button("vault-reset", t("settings.resetVault"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ResetVault))))
                    .child(button("open-data", t("settings.openData"), false).on_click(|_, _, _| {
                        if let Ok(dir) = crate::paths::data_dir() {
                            let _ = std::process::Command::new("explorer").arg(dir).spawn();
                        }
                    }))
                    .child(button("restore-defaults", t("settings.restore"), false).on_click(cx.listener(|this, _, _, cx| {
                        let mut s = Settings::default();
                        s.sidebar_width = this.settings.sidebar_width;
                        cx.emit(SettingsEvent::Saved(Box::new(s)));
                    }))),
            ))
            .child(div().text_size(px(11.)).text_color(rgb(text_dim())).child(t("settings.note")))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(12.)).text_color(rgb(crate::widgets::danger())).child(e)))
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
