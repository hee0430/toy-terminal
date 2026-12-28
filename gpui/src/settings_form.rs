//! 설정 창 (기존 `settingsUi.ts`와 같다): 왼쪽 메뉴 + 페이지(일반, 색상, 글꼴, 키워드 강조, 편집기, 언어, 도움말, 정보).
//! 확인 버튼 없이 바꾸는 즉시 적용·저장하고, ✕로 닫는다. (AI 페이지는 이 앱에 AI가 없어 없다.)
use std::ops::Range;

use crate::highlight::{HighlightWord, MAX_WORDS, MAX_WORD_LENGTH, normalize_hex};
use crate::i18n::{t, t_args};
use gpui::{AnyElement, App, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window, div, prelude::*, px, rgb, uniform_list};

use crate::settings::{
    AUTO, CUSTOM, DEFAULT_KEEPALIVE, DEFAULT_SCROLLBACK, DEFAULT_SIZE, MIN_KEEPALIVE, Scheme, Settings, bundled_schemes,
    clamp_keepalive, clamp_scrollback, clamp_size, hex_u32,
};
use crate::color_picker::{ColorPicker, PickerEvent};
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{accent, btn, btn_hover, button, cancel_button, checkbox, danger, hover, line, ok_button, panel_bg, radio, selected, side_bg, text, text_dim};

pub enum SettingsEvent {
    /// 바꾼 설정을 적용하고 저장한다 (창은 그대로 둔다)
    Changed(Box<Settings>),
    Closed,
    /// 비밀번호 저장소 작업은 앱이 맡는다
    ChangeMaster,
    ResetVault,
}

/// 저장된 비밀번호 상태 (일반 페이지에 보인다)
#[derive(Clone, Copy, Default)]
pub struct VaultInfo {
    pub exists: bool,
    pub unlocked: bool,
    pub count: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Colors,
    Font,
    Highlight,
    Editor,
    Language,
    Help,
    About,
}

const PAGES: [(Page, &str); 8] = [
    (Page::General, "settings.menu.general"),
    (Page::Colors, "settings.menu.colors"),
    (Page::Font, "settings.menu.font"),
    (Page::Highlight, "settings.menu.highlight"),
    (Page::Editor, "settings.menu.editor"),
    (Page::Language, "settings.menu.language"),
    (Page::Help, "settings.menu.help"),
    (Page::About, "settings.menu.about"),
];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    All,
    Dark,
    Light,
}

/// 스킴의 ANSI 16색 순서. 문구 키는 settings.ansi.<이름>
const ANSI_NAMES: [&str; 16] = [
    "black", "red", "green", "yellow", "blue", "purple", "cyan", "white", "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightPurple", "brightCyan", "brightWhite",
];
/// 목록 한 행의 높이(px)
const ROW_H: f32 = 154.;
const BUNDLED_FONTS: [&str; 2] = ["JetBrains Mono", "Cascadia Mono"];
const WINDOWS_FONTS: [&str; 2] = ["Consolas", "Courier New"];

/// 키워드 단어 한 줄
struct WordRow {
    text: Entity<TextField>,
    color: Entity<TextField>,
    bg: Entity<TextField>,
    use_bg: bool,
    case_sensitive: bool,
    /// 입력 중에 형식이 틀려도 마지막으로 올바랐던 색을 쓴다
    color_ok: String,
    bg_ok: String,
}

/// 색상 목록의 한 항목. special은 맨 위에 고정된 항목(앱 테마에 맞춤, 내 색상 구성)
struct Entry {
    id: String,
    name: String,
    scheme: Option<Scheme>,
    special: bool,
    light: bool,
}

/// 내 색상 구성 편집: 배경, 글자, 커서, 선택 영역, ANSI 16색을 #RRGGBB로 입력한다
struct CustomEditor {
    fields: Vec<(String, Entity<TextField>)>,
    error: Option<String>,
    /// 색 견본을 눌러 연 색 선택기 (몇 번째 칸인지, 선택기)
    picker: Option<(usize, Entity<ColorPicker>)>,
}

pub struct SettingsForm {
    settings: Settings,
    page: Page,
    scrollback: Entity<TextField>,
    keepalive: Entity<TextField>,
    font_family: Entity<TextField>,
    font_size: Entity<TextField>,
    editor_path: Entity<TextField>,
    scheme_search: Entity<TextField>,
    words: Vec<WordRow>,
    entries: Vec<Entry>,
    shown: Vec<usize>,
    mode: Mode,
    list_scroll: UniformListScrollHandle,
    custom_editor: Option<CustomEditor>,
    /// 마지막으로 문구를 맞춘 언어 (바뀌면 다시 맞춘다)
    en_shown: bool,
    vault: VaultInfo,
    vault_msg: Option<String>,
    data_msg: Option<String>,
    copied: bool,
    focus_handle: FocusHandle,
}

impl EventEmitter<SettingsEvent> for SettingsForm {}

fn is_light(hex: &str) -> bool {
    let lin = |i: usize| {
        let c = u8::from_str_radix(hex.get(1 + i * 2..3 + i * 2).unwrap_or("00"), 16).unwrap_or(0) as f64 / 255.;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(0) + 0.7152 * lin(1) + 0.0722 * lin(2) > 0.179
}

/// a와 b를 섞는다. ratio 0이면 a, 1이면 b. 입력은 "#rrggbb".
fn mix_hex(a: &str, b: &str, ratio: f64) -> String {
    let ch = |h: &str, i: usize| u8::from_str_radix(h.get(1 + i * 2..3 + i * 2).unwrap_or("00"), 16).unwrap_or(0) as f64;
    let m = |i: usize| (ch(a, i) * (1. - ratio) + ch(b, i) * ratio).round() as u8;
    format!("#{:02x}{:02x}{:02x}", m(0), m(1), m(2))
}

/// ls 출력 예시. 스킴의 배경, 글자, ANSI 색으로 그린다.
fn scheme_preview(s: &Scheme, family: &str) -> Div {
    let span = |text: &str, color: Option<&str>, bg: Option<&str>, bold: bool| {
        let mut d = div().child(text.to_string());
        if let Some(c) = color {
            d = d.text_color(rgb(hex_u32(c)));
        }
        if let Some(b) = bg {
            d = d.bg(rgb(hex_u32(b)));
        }
        if bold {
            d = d.font_weight(gpui::FontWeight::BOLD);
        }
        d
    };
    let line = |parts: Vec<Div>| div().flex().flex_row().children(parts);
    let a = |i: usize| s.a.get(i).map(String::as_str);
    let ls = |name: &str, color: Option<&str>, bg: Option<&str>| line(vec![span("-rwxr-xr-x 1 root ", None, None, false), span(name, color, bg, true)]);
    div()
        .flex()
        .flex_col()
        .p(px(8.))
        .rounded_sm()
        .font_family(family.to_string())
        .text_size(px(11.))
        .bg(rgb(hex_u32(&s.b)))
        .text_color(rgb(hex_u32(&s.f)))
        .child(line(vec![span("john", a(2), None, false), span("@", None, None, false), span("doe-pc", a(4), None, false), span("$", a(1), None, false), span(" ls", None, None, false), span(" ", None, Some(&s.c), false)]))
        .child(ls("Documents", a(3), None))
        .child(ls("Downloads", Some(&s.b), a(2)))
        .child(ls("Pictures", Some(&s.b), a(8)))
        // PowerShell 7은 폴더 이름을 파랑(ANSI 4) 배경에 굵은 글자로 그린다
        .child(line(vec![span("d----       2026-01-01 ", None, None, false), span("src", None, a(4), true)]))
}

impl SettingsForm {
    pub fn new(settings: Settings, vault: VaultInfo, cx: &mut Context<Self>) -> Self {
        let mk = |ph: &str, text: String, cx: &mut Context<Self>| {
            let f = cx.new(|cx| TextField::new(ph, false, cx));
            f.update(cx, |f, cx| f.set_text(&text, cx));
            f
        };
        let scrollback = mk("10000", settings.scrollback.to_string(), cx);
        let keepalive = mk("30", settings.keepalive.to_string(), cx);
        let font_family = mk(&t("settings.font.placeholder"), settings.font_family.clone(), cx);
        let font_size = mk("14", settings.font_size.to_string(), cx);
        let editor_path = mk(&t("settings.editor.placeholder"), settings.editor.clone(), cx);
        let scheme_search = mk(&t("settings.colors.search"), String::new(), cx);

        // 입력을 마치면(Enter 또는 포커스를 옮기면) 범위에 맞춘 값으로 입력칸도 고치고 적용한다.
        // 숫자 칸이 비었거나 숫자가 아니면 0으로 보고 범위에 맞춘다 (브라우저 숫자 입력칸과 같다).
        fn done(ev: &TextFieldEvent) -> bool {
            matches!(ev, TextFieldEvent::Enter | TextFieldEvent::Blur)
        }
        cx.subscribe(&scrollback, |this, f, ev: &TextFieldEvent, cx| {
            if done(ev) {
                this.settings.scrollback = clamp_scrollback(f.read(cx).text().trim().parse::<f64>().unwrap_or(0.));
                let v = this.settings.scrollback.to_string();
                f.update(cx, |f, cx| f.set_text(&v, cx));
                this.commit(cx);
            }
        })
        .detach();
        cx.subscribe(&keepalive, |this, f, ev: &TextFieldEvent, cx| {
            if done(ev) {
                this.settings.keepalive = clamp_keepalive(f.read(cx).text().trim().parse::<f64>().unwrap_or(0.));
                let v = this.settings.keepalive.to_string();
                f.update(cx, |f, cx| f.set_text(&v, cx));
                this.commit(cx);
            }
        })
        .detach();
        cx.subscribe(&font_family, |this, f, ev: &TextFieldEvent, cx| {
            if done(ev) {
                this.settings.font_family = f.read(cx).text().trim().to_string();
                this.commit(cx);
            }
        })
        .detach();
        cx.subscribe(&font_size, |this, f, ev: &TextFieldEvent, cx| {
            if done(ev) {
                this.settings.font_size = clamp_size(f.read(cx).text().trim().parse::<f64>().unwrap_or(0.));
                let v = this.settings.font_size.to_string();
                f.update(cx, |f, cx| f.set_text(&v, cx));
                this.commit(cx);
            }
        })
        .detach();
        cx.subscribe(&editor_path, |this, f, ev: &TextFieldEvent, cx| {
            if done(ev) {
                this.settings.editor = f.read(cx).text().trim().to_string();
                this.commit(cx);
            }
        })
        .detach();
        cx.subscribe(&scheme_search, |this, _, _: &TextFieldEvent, cx| this.refilter(false, cx)).detach();

        let dark = crate::widgets::is_dark();
        let auto = Settings { scheme: AUTO.into(), custom: None, ..settings.clone() }.resolve_scheme(dark);
        let mut entries = vec![
            Entry { id: AUTO.into(), name: t("settings.colors.auto"), scheme: Some(auto), special: true, light: false },
            Entry { id: CUSTOM.into(), name: t("settings.colors.custom"), scheme: settings.custom.clone(), special: true, light: false },
        ];
        entries.extend(bundled_schemes().iter().map(|s| Entry { id: s.n.clone(), name: s.n.clone(), scheme: Some(s.clone()), special: false, light: is_light(&s.b) }));
        // 처음에는 선택된 색상 구성이 보이는 쪽(없으면 지금 앱 모드)만 보여 준다.
        let picked = entries.iter().find(|e| !e.special && e.id == settings.scheme);
        let mode = match picked {
            Some(e) if e.light => Mode::Light,
            Some(_) => Mode::Dark,
            None if dark => Mode::Dark,
            None => Mode::Light,
        };
        let mut words = Vec::new();
        for w in settings.highlight.words.clone() {
            words.push(Self::word_row(&w.text, &w.color, &w.bg, w.case_sensitive, cx));
        }
        let mut this = Self {
            settings,
            page: Page::General,
            scrollback,
            keepalive,
            font_family,
            font_size,
            editor_path,
            scheme_search,
            words,
            entries,
            shown: Vec::new(),
            mode,
            list_scroll: UniformListScrollHandle::new(),
            custom_editor: None,
            en_shown: crate::i18n::is_english(),
            vault,
            vault_msg: None,
            data_msg: None,
            copied: false,
            focus_handle: cx.focus_handle(),
        };
        this.refilter(true, cx);
        this
    }

    /// 앱이 비밀번호 저장소 작업을 끝낸 뒤 상태와 결과 문구를 알린다
    pub fn set_vault(&mut self, info: VaultInfo, msg: Option<String>, cx: &mut Context<Self>) {
        self.vault = info;
        self.vault_msg = msg;
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Changed(Box::new(self.settings.clone())));
        cx.notify();
    }

    fn word_row(text: &str, color: &str, bg: &str, case_sensitive: bool, cx: &mut Context<Self>) -> WordRow {
        let mk = |ph: String, v: &str, cx: &mut Context<Self>| {
            let f = cx.new(|cx| TextField::new(&ph, false, cx));
            f.update(cx, |f, cx| f.set_text(v, cx));
            cx.subscribe(&f, |this, _, ev: &TextFieldEvent, cx| {
                if matches!(ev, TextFieldEvent::Enter | TextFieldEvent::Blur) {
                    this.sync_words(cx);
                }
            })
            .detach();
            f
        };
        let color = if color.is_empty() { "#ffffff" } else { color };
        WordRow {
            text: {
                let f = mk(t("settings.highlight.word"), text, cx);
                f.update(cx, |f, _| f.set_max_chars(MAX_WORD_LENGTH));
                f
            },
            color: mk("#ffffff".into(), color, cx),
            bg: mk("#c62828".into(), if bg.is_empty() { "#c62828" } else { bg }, cx),
            use_bg: !bg.is_empty(),
            case_sensitive,
            color_ok: color.to_string(),
            bg_ok: if bg.is_empty() { "#c62828".into() } else { bg.to_string() },
        }
    }

    /// 단어 줄들의 현재 값을 설정에 반영한다 (빈 단어는 저장하지 않는다)
    fn sync_words(&mut self, cx: &mut Context<Self>) {
        let mut words = Vec::new();
        for i in 0..self.words.len() {
            let (color, bg) = {
                let r = &self.words[i];
                (normalize_hex(r.color.read(cx).text()), normalize_hex(r.bg.read(cx).text()))
            };
            let r = &mut self.words[i];
            if let Some(c) = color {
                r.color_ok = c;
            }
            if let Some(b) = bg {
                r.bg_ok = b;
            }
            let text: String = r.text.read(cx).text().trim().chars().take(MAX_WORD_LENGTH).collect();
            if text.is_empty() {
                continue;
            }
            words.push(HighlightWord { text, color: r.color_ok.clone(), bg: if r.use_bg { r.bg_ok.clone() } else { String::new() }, case_sensitive: r.case_sensitive });
        }
        self.settings.highlight.words = words;
        self.commit(cx);
    }

    /// 언어가 바뀌었을 때 만들 때 정해 둔 문구(입력칸 안내, 색상 목록의 고정 항목 이름)를 새 언어로 바꾼다
    fn refresh_lang(&mut self, cx: &mut Context<Self>) {
        self.en_shown = crate::i18n::is_english();
        let set = |f: &Entity<TextField>, key: &str, cx: &mut Context<Self>| {
            let ph = t(key);
            f.update(cx, |f, _| f.set_placeholder(&ph));
        };
        set(&self.font_family, "settings.font.placeholder", cx);
        set(&self.editor_path, "settings.editor.placeholder", cx);
        set(&self.scheme_search, "settings.colors.search", cx);
        for r in &self.words {
            set(&r.text, "settings.highlight.word", cx);
        }
        for e in self.entries.iter_mut() {
            if e.id == AUTO {
                e.name = t("settings.colors.auto");
            } else if e.id == CUSTOM {
                e.name = t("settings.colors.custom");
            }
        }
    }

    /// 색 페이지를 열 때마다 처음 상태로 (기존은 페이지를 열 때마다 새로 만든다): 검색어 비움, 필터는 고른 구성이 있는 쪽
    fn reset_colors(&mut self, cx: &mut Context<Self>) {
        let dark = crate::widgets::is_dark();
        let picked = self.entries.iter().find(|e| !e.special && e.id == self.settings.scheme);
        self.mode = match picked {
            Some(e) if e.light => Mode::Light,
            Some(_) => Mode::Dark,
            None if dark => Mode::Dark,
            None => Mode::Light,
        };
        self.scheme_search.update(cx, |f, cx| f.set_text("", cx));
        self.refilter(true, cx);
    }

    fn refilter(&mut self, to_selected: bool, cx: &mut Context<Self>) {
        let q = self.scheme_search.read(cx).text().trim().to_lowercase();
        self.shown = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| (e.special || self.mode == Mode::All || (self.mode == Mode::Light) == e.light) && (q.is_empty() || e.name.to_lowercase().contains(&q)))
            .map(|(i, _)| i)
            .collect();
        // 처음 열 때는 선택된 항목이 화면 가운데에 오게 스크롤한다.
        let at = if to_selected { self.shown.iter().position(|&i| self.entries[i].id == self.settings.scheme) } else { None };
        self.list_scroll.scroll_to_item(at.unwrap_or(0), if at.is_some() { ScrollStrategy::Center } else { ScrollStrategy::Top });
        cx.notify();
    }

    fn open_custom_editor(&mut self, cx: &mut Context<Self>) {
        let base = self.settings.custom.clone().unwrap_or_else(|| self.settings.resolve_scheme(crate::widgets::is_dark()));
        let sel = if base.s.is_empty() { mix_hex(&base.b, &base.f, 0.3) } else { base.s.clone() };
        let mut values = vec![
            (t("settings.colors.field.background"), base.b.clone()),
            (t("settings.colors.field.foreground"), base.f.clone()),
            (t("settings.colors.field.cursor"), base.c.clone()),
            (t("settings.colors.field.selection"), sel),
        ];
        for (i, n) in ANSI_NAMES.iter().enumerate() {
            values.push((t(&format!("settings.ansi.{n}")), base.a.get(i).cloned().unwrap_or_else(|| "#000000".into())));
        }
        let fields = values
            .into_iter()
            .map(|(label, v)| {
                let f = cx.new(|cx| TextField::new("#rrggbb", false, cx));
                f.update(cx, |f, cx| f.set_text(&v, cx));
                cx.subscribe(&f, |_, _, _: &TextFieldEvent, cx| cx.notify()).detach();
                (label, f)
            })
            .collect();
        self.custom_editor = Some(CustomEditor { fields, error: None, picker: None });
        cx.notify();
    }

    /// i번째 칸의 색을 고르는 선택기를 연다. 확인하면 그 칸에 #rrggbb가 들어간다.
    fn open_picker(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(ed) = &self.custom_editor else { return };
        let Some((_, field)) = ed.fields.get(i) else { return };
        let initial = field.read(cx).text().to_string();
        let picker = cx.new(|cx| ColorPicker::new(&initial, cx));
        cx.subscribe(&picker, move |this, _, ev: &PickerEvent, cx| {
            let Some(ed) = &mut this.custom_editor else { return };
            if let (PickerEvent::Picked(hex), Some((_, f))) = (ev, ed.fields.get(i)) {
                f.update(cx, |f, cx| f.set_text(hex, cx));
            }
            ed.picker = None;
            cx.notify();
        })
        .detach();
        if let Some(ed) = &mut self.custom_editor {
            ed.picker = Some((i, picker));
        }
        cx.notify();
    }

    fn save_custom(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &self.custom_editor else { return };
        let v: Vec<Option<String>> = ed.fields.iter().map(|(_, f)| normalize_hex(f.read(cx).text())).collect();
        if v.iter().any(Option::is_none) {
            if let Some(ed) = &mut self.custom_editor {
                ed.error = Some(t("settings.colors.invalidHex"));
            }
            return cx.notify();
        }
        let c: Vec<String> = v.into_iter().flatten().collect();
        let scheme = Scheme { n: CUSTOM.into(), b: c[0].clone(), f: c[1].clone(), c: c[2].clone(), s: c[3].clone(), a: c[4..].to_vec() };
        self.settings.custom = Some(scheme.clone());
        self.settings.scheme = CUSTOM.into();
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == CUSTOM) {
            e.scheme = Some(scheme);
        }
        self.custom_editor = None;
        self.commit(cx);
    }

    fn family(&self) -> String {
        if self.settings.font_family.is_empty() { "JetBrains Mono".into() } else { self.settings.font_family.clone() }
    }

    // ---------- 페이지 ----------

    fn heading(s: String) -> Div {
        div().text_size(px(14.)).font_weight(gpui::FontWeight::BOLD).mb_1().child(s)
    }

    fn hint(s: String) -> Div {
        div().text_size(px(10.)).text_color(rgb(text_dim())).child(s)
    }

    /// 입력칸 앞에 라벨이 붙은 한 줄
    fn row(label: String, input: impl IntoElement) -> Div {
        div().flex().flex_row().items_center().gap_2().child(div().w(px(150.)).flex_none().text_size(px(12.)).child(label)).child(div().w(px(160.)).child(input))
    }

    fn radios(&self, name: &'static str, options: Vec<(&'static str, String)>, current: &str, cx: &mut Context<Self>, set: impl Fn(&mut Settings, &str) + Clone + 'static) -> Div {
        div().flex().flex_col().gap_1().children(options.into_iter().map(|(value, label)| {
            let set = set.clone();
            radio(gpui::SharedString::from(format!("{name}-{value}")), label, current == value).on_click(cx.listener(move |this, _, _, cx| {
                set(&mut this.settings, value);
                this.commit(cx);
            }))
        }))
    }

    fn general_page(&self, cx: &mut Context<Self>) -> Div {
        let state = if !self.vault.exists {
            t("settings.vault.none")
        } else {
            let lock = if self.vault.unlocked { t("settings.vault.unlocked") } else { t("settings.vault.locked") };
            t_args("settings.vault.state", &[("count", &self.vault.count.to_string()), ("lock", &lock)])
        };
        let off = |d: gpui::Stateful<Div>, on: bool| if on { d } else { d.opacity(0.4) };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::heading(t("settings.general.heading")))
            .child(Self::row(t("settings.general.scrollback"), self.scrollback.clone()))
            .child(Self::hint(t("settings.general.hint")))
            .child(Self::row(t("settings.general.keepalive"), self.keepalive.clone()))
            .child(Self::hint(t_args("settings.general.keepaliveHint", &[("min", &MIN_KEEPALIVE.to_string())])))
            .child(div().flex().child(button("general-reset", t("settings.general.reset"), false).on_click(cx.listener(|this, _, _, cx| {
                this.settings.scrollback = DEFAULT_SCROLLBACK;
                this.settings.keepalive = DEFAULT_KEEPALIVE;
                for (f, v) in [(&this.scrollback, DEFAULT_SCROLLBACK), (&this.keepalive, DEFAULT_KEEPALIVE)] {
                    f.update(cx, |f, cx| f.set_text(&v.to_string(), cx));
                }
                this.commit(cx);
            }))))
            .child(Self::heading(t("settings.general.windowHeading")).mt_2())
            .child(
                checkbox("remember-window", t("settings.general.rememberWindow"), self.settings.remember_window).on_click(cx.listener(|this, _, _, cx| {
                    this.settings.remember_window = !this.settings.remember_window;
                    this.commit(cx);
                })),
            )
            .child(Self::heading(t("settings.general.dataHeading")).mt_2())
            .child(div().flex().child(button("open-data", t("settings.general.openData"), false).on_click(cx.listener(|this, _, _, cx| {
                this.data_msg = match crate::paths::data_dir().and_then(|d| std::process::Command::new("explorer").arg(d).spawn().map(|_| ()).map_err(|e| e.to_string())) {
                    Ok(()) => None,
                    Err(e) => Some(t_args("settings.general.openDataFailed", &[("error", &e)])),
                };
                cx.notify();
            }))))
            .child(Self::hint(t("settings.general.openDataHint")))
            .children(self.data_msg.clone().map(Self::hint))
            .child(Self::heading(t("settings.vault.heading")).mt_2())
            .child(Self::hint(state))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_1()
                    .child(off(button("vault-change", t("settings.vault.change"), false), self.vault.exists).on_click(cx.listener(|this, _, _, cx| {
                        if this.vault.exists {
                            cx.emit(SettingsEvent::ChangeMaster);
                        }
                    })))
                    .child(off(button("vault-reset", t("settings.vault.reset"), false), self.vault.exists).on_click(cx.listener(|this, _, _, cx| {
                        if this.vault.exists {
                            cx.emit(SettingsEvent::ResetVault);
                        }
                    }))),
            )
            .children(self.vault_msg.clone().map(Self::hint))
            .child(Self::hint(t("settings.vault.hint")))
    }

    fn colors_page(&mut self, cx: &mut Context<Self>) -> Div {
        if let Some(ed) = &self.custom_editor {
            let read = |ed: &CustomEditor| -> Option<Scheme> {
                let v: Vec<String> = ed.fields.iter().map(|(_, f)| normalize_hex(f.read(cx).text())).collect::<Option<_>>()?;
                Some(Scheme { n: CUSTOM.into(), b: v[0].clone(), f: v[1].clone(), c: v[2].clone(), s: v[3].clone(), a: v[4..].to_vec() })
            };
            let preview = read(ed).map(|s| scheme_preview(&s, &self.family()));
            let grid = div().flex().flex_row().flex_wrap().gap_x_3().gap_y_1().children(ed.fields.iter().enumerate().map(|(i, (label, f))| {
                let valid = normalize_hex(f.read(cx).text());
                let swatch = div()
                    .id(("swatch", i))
                    .flex_none()
                    .w(px(18.))
                    .h(px(18.))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if valid.is_some() { line() } else { 0xd24c4c }))
                    .bg(rgb(valid.as_deref().map(hex_u32).unwrap_or(0)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.open_picker(i, cx)));
                div().w(px(250.)).flex().flex_row().items_center().gap_2().child(swatch).child(div().w(px(70.)).flex_none().text_size(px(11.)).child(label.clone())).child(div().w(px(90.)).child(f.clone()))
            }));
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(Self::heading(t("settings.colors.editorTitle")))
                .children(preview)
                .child(grid)
                .children(ed.error.clone().map(|e| div().text_size(px(11.)).text_color(rgb(danger())).child(e)))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .mt_2()
                        .child(cancel_button("custom-cancel", t("common.cancel")).on_click(cx.listener(|this, _, _, cx| {
                            this.custom_editor = None;
                            cx.notify();
                        })))
                        .child(ok_button("custom-save", t("common.save"), false).on_click(cx.listener(|this, _, _, cx| this.save_custom(cx)))),
                );
        }

        let theme = self.radios(
            "theme",
            vec![("dark", t("settings.theme.dark")), ("light", t("settings.theme.light")), ("system", t("settings.theme.system"))],
            &self.settings.theme,
            cx,
            |s, v| s.theme = v.into(),
        );
        let modes = div().flex().flex_row().gap_1().children([(Mode::All, "all"), (Mode::Dark, "dark"), (Mode::Light, "light")].into_iter().map(|(m, key)| {
            button(gpui::SharedString::from(format!("mode-{key}")), t(&format!("settings.colors.filter.{key}")), false).when(self.mode == m, |d| d.border_color(rgb(accent()))).on_click(cx.listener(move |this, _, _, cx| {
                this.mode = m;
                this.refilter(true, cx);
            }))
        }));
        let list = if self.shown.is_empty() {
            div().child(t("settings.colors.noResult")).into_any_element()
        } else {
            uniform_list(
                "schemes",
                self.shown.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| range.map(|ix| this.scheme_row(ix, cx)).collect::<Vec<AnyElement>>()),
            )
            .track_scroll(&self.list_scroll)
            .w_full()
            .h(px(300.))
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::heading(t("settings.theme.heading")))
            .child(theme)
            .child(Self::heading(t("settings.colors.heading")).mt_2())
            .child(modes)
            .child(self.scheme_search.clone())
            .child(list)
    }

    fn scheme_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(&entry_ix) = self.shown.get(ix) else { return div().into_any_element() };
        let e = &self.entries[entry_ix];
        let on = e.id == self.settings.scheme;
        let id = e.id.clone();
        let has_scheme = e.scheme.is_some();
        let is_custom = e.id == CUSTOM;
        let family = self.family();
        div()
            .id(("scheme", ix))
            .w_full()
            .h(px(ROW_H))
            .flex_none()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap_1()
            .border_1()
            .border_color(rgb(if on { accent() } else { line() }))
            .rounded_sm()
            .cursor_pointer()
            .when(on, |d| d.bg(rgb(selected())))
            .hover(|s| s.bg(rgb(hover())))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(14.)).text_color(rgb(accent())).child(if on { "✓" } else { "" }))
                    .child(div().flex_1().text_size(px(12.)).child(e.name.clone()))
                    .when(is_custom, |d| {
                        d.child(button("custom-edit", if has_scheme { t("settings.colors.edit") } else { t("settings.colors.createCustom") }, false).on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_custom_editor(cx);
                        })))
                    }),
            )
            .children(e.scheme.as_ref().map(|s| scheme_preview(s, &family)))
            .on_click(cx.listener(move |this, _, _, cx| {
                // 아직 만들지 않은 내 색상 구성은 고를 수 없다
                if has_scheme {
                    this.settings.scheme = id.clone();
                    this.commit(cx);
                }
            }))
            .into_any_element()
    }

    fn font_page(&self, cx: &mut Context<Self>) -> Div {
        let chips = |names: &[&'static str], cx: &mut Context<Self>| {
            div().flex().flex_row().flex_wrap().gap_1().children(names.iter().map(|&name| {
                button(gpui::SharedString::from(format!("font-{name}")), name, false).font_family(name.to_string()).on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.font_family = name.to_string();
                    this.font_family.update(cx, |f, cx| f.set_text(name, cx));
                    this.commit(cx);
                }))
            }))
        };
        let pal = &cx.global::<crate::settings::Look>().palette;
        let sample = div()
            .p(px(8.))
            .rounded_sm()
            .font_family(self.family())
            .text_size(px(self.settings.font_size as f32))
            .bg(rgb(pal.bg))
            .text_color(rgb(pal.fg))
            .child(t("settings.font.sample"));
        let mut all: Vec<&'static str> = BUNDLED_FONTS.to_vec();
        all.extend(WINDOWS_FONTS);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::heading(t("settings.font.heading")))
            .child(Self::hint(t("settings.font.bundled")))
            .child(chips(&all, cx))
            .child(Self::row(t("settings.font.family"), self.font_family.clone()))
            .child(Self::row(t("settings.font.size"), self.font_size.clone()))
            .child(sample)
            .child(Self::hint(t("settings.font.hint")))
            .child(div().flex().child(button("font-reset", t("settings.font.reset"), false).on_click(cx.listener(|this, _, _, cx| {
                this.settings.font_family = String::new();
                this.settings.font_size = DEFAULT_SIZE;
                this.font_family.update(cx, |f, cx| f.set_text("", cx));
                this.font_size.update(cx, |f, cx| f.set_text(&DEFAULT_SIZE.to_string(), cx));
                this.commit(cx);
            }))))
    }

    fn highlight_page(&self, cx: &mut Context<Self>) -> Div {
        let on = self.settings.highlight.enabled;
        let toggle = button("hl-toggle", if on { t("settings.highlight.on") } else { t("settings.highlight.off") }, on).on_click(cx.listener(|this, _, _, cx| {
            this.settings.highlight.enabled = !this.settings.highlight.enabled;
            this.commit(cx);
        }));
        let swatch = |hex: &str| div().flex_none().w(px(18.)).h(px(18.)).rounded_sm().border_1().border_color(rgb(line())).bg(rgb(hex_u32(hex)));
        let rows = self.words.iter().enumerate().map(|(i, r)| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(div().flex_1().min_w_0().child(r.text.clone()))
                .child(swatch(&r.color_ok))
                .child(div().w(px(76.)).child(r.color.clone()))
                .child(checkbox(("word-usebg", i), "", r.use_bg).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(r) = this.words.get_mut(i) {
                        r.use_bg = !r.use_bg;
                    }
                    this.sync_words(cx);
                })))
                .child(div().when(!r.use_bg, |d| d.opacity(0.4)).flex().flex_row().items_center().gap_1().child(swatch(&r.bg_ok)).child(div().w(px(76.)).child(r.bg.clone())))
                .child(checkbox(("word-case", i), t("settings.highlight.case"), r.case_sensitive).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(r) = this.words.get_mut(i) {
                        r.case_sensitive = !r.case_sensitive;
                    }
                    this.sync_words(cx);
                })))
                .child(button(("word-del", i), "✕", false).on_click(cx.listener(move |this, _, _, cx| {
                    if i < this.words.len() {
                        this.words.remove(i);
                    }
                    this.sync_words(cx);
                })))
        });
        let can_add = self.words.len() < MAX_WORDS;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::heading(t("settings.highlight.heading")))
            .child(div().flex().flex_row().items_center().gap_2().child(div().text_size(px(12.)).child(t("settings.highlight.enabled"))).child(toggle))
            .child(div().flex().flex_col().gap_1().when(!on, |d| d.opacity(0.4)).children(rows))
            .child(div().flex().child(button("word-add", t("settings.highlight.add"), false).when(!can_add, |d| d.opacity(0.4)).on_click(cx.listener(|this, _, _, cx| {
                if this.words.len() < MAX_WORDS {
                    let row = Self::word_row("", "#ffffff", "#c62828", true, cx);
                    this.words.push(row);
                }
                cx.notify();
            }))))
            .child(Self::hint(t_args("settings.highlight.hint", &[("max", &MAX_WORDS.to_string())])))
    }

    fn editor_page(&self, cx: &mut Context<Self>) -> Div {
        let browse = button("editor-browse", t("profile.browse"), false).on_click(cx.listener(|_, _, _, cx| {
            let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(Some(paths))) = rx.await {
                    if let Some(p) = paths.first() {
                        let s = p.to_string_lossy().to_string();
                        let _ = this.update(cx, |this, cx| {
                            this.editor_path.update(cx, |f, cx| f.set_text(&s, cx));
                            this.settings.editor = s;
                            this.commit(cx);
                        });
                    }
                }
            })
            .detach();
        }));
        let dbl = self.radios(
            "dblclick",
            vec![("edit-download", t("settings.editor.dblEditDownload")), ("edit", t("settings.editor.dblEdit")), ("none", t("settings.editor.dblNone"))],
            &self.settings.dblclick,
            cx,
            |s, v| s.dblclick = v.into(),
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::heading(t("settings.editor.heading")))
            .child(div().flex().flex_row().gap_2().child(div().flex_1().child(self.editor_path.clone())).child(browse))
            .child(Self::hint(t("settings.editor.hint")))
            .child(Self::hint(t("settings.editor.dblclick")).mt_2())
            .child(dbl)
            .child(
                checkbox("sftp-follow-default", t("settings.editor.followDefault"), self.settings.sftp_follow)
                    .mt_2()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.sftp_follow = !this.settings.sftp_follow;
                        this.commit(cx);
                    })),
            )
    }

    fn language_page(&self, cx: &mut Context<Self>) -> Div {
        let langs = self.radios(
            "lang",
            vec![("system", t("settings.language.system")), ("ko", t("settings.language.ko")), ("en-US", t("settings.language.en"))],
            &self.settings.lang,
            cx,
            |s, v| s.lang = v.into(),
        );
        div().flex().flex_col().gap_2().child(Self::heading(t("settings.language.heading"))).child(langs)
    }

    /// 항목마다 제목(settings.help.<이름>.title)과 줄 단위 본문(settings.help.<이름>.body)을 보여 준다.
    fn help_page(&self) -> Div {
        let mut d = div().flex().flex_col().gap_1();
        for s in ["connect", "tabs", "terminal", "sidebar", "tools", "data", "update"] {
            d = d.child(Self::heading(t(&format!("settings.help.{s}.title"))).mt_2());
            d = d.children(t(&format!("settings.help.{s}.body")).lines().map(|l| div().text_size(px(11.)).child(format!("• {l}"))).collect::<Vec<_>>());
        }
        d
    }

    fn about_page(&self, cx: &mut Context<Self>) -> Div {
        const REPO_URL: &str = "https://github.com/hee0430/toy-terminal";
        let version = format!("v{}", env!("CARGO_PKG_VERSION"));
        let copy = button("about-copy", if self.copied { t("settings.about.copied") } else { t("settings.about.copy") }, false).on_click(cx.listener(|this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(format!("ToyTerm v{}", env!("CARGO_PKG_VERSION"))));
            this.copied = true;
            cx.notify();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                let _ = this.update(cx, |this, cx| {
                    this.copied = false;
                    cx.notify();
                });
            })
            .detach();
        }));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::heading("ToyTerm".into()))
            .child(div().flex().flex_row().items_center().gap_2().child(div().text_size(px(12.)).child(t("settings.about.version"))).child(div().font_weight(gpui::FontWeight::BOLD).child(version)).child(copy))
            .child(div().id("about-repo").text_size(px(12.)).text_color(rgb(accent())).cursor_pointer().child(REPO_URL).on_click(|_, _, cx| cx.open_url(REPO_URL)))
            .child(Self::hint(t("settings.about.components")))
            .child(div().p(px(8.)).rounded_sm().border_1().border_color(rgb(line())).flex().flex_col().text_size(px(11.)).children(t("settings.about.componentsList").lines().map(|l| div().child(l.to_string())).collect::<Vec<_>>()))
    }
}

impl Focusable for SettingsForm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsForm {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.en_shown != crate::i18n::is_english() {
            self.refresh_lang(cx);
        }
        let menu = div().w(px(150.)).flex_none().flex().flex_col().gap_1().p(px(8.)).bg(rgb(side_bg())).border_r_1().border_color(rgb(line())).children(PAGES.iter().enumerate().map(|(i, (page, key))| {
            let page = *page;
            div()
                .id(("smenu", i))
                .px(px(10.))
                .py(px(6.))
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(12.))
                .border_1()
                .border_color(rgb(if self.page == page { accent() } else { side_bg() }))
                .when(self.page == page, |d| d.bg(rgb(btn())))
                .hover(|s| s.bg(rgb(btn_hover())))
                .child(t(key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page = page;
                    this.custom_editor = None;
                    if page == Page::Colors {
                        this.reset_colors(cx);
                    }
                    cx.notify();
                }))
        }));
        let page = match self.page {
            Page::General => self.general_page(cx),
            Page::Colors => self.colors_page(cx),
            Page::Font => self.font_page(cx),
            Page::Highlight => self.highlight_page(cx),
            Page::Editor => self.editor_page(cx),
            Page::Language => self.language_page(cx),
            Page::Help => self.help_page(),
            Page::About => self.about_page(cx),
        };
        // 색 선택기는 설정 창 위에 작은 모달로 띄운다 (바깥 클릭은 막고, Esc는 선택기만 닫는다)
        let picker = self.custom_editor.as_ref().and_then(|ed| ed.picker.as_ref()).map(|(_, p)| p.clone());
        div()
            .font_family(crate::widgets::UI_FONT).line_height(gpui::relative(1.33))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    if let Some(ed) = this.custom_editor.as_mut().filter(|ed| ed.picker.is_some()) {
                        ed.picker = None;
                        cx.notify();
                    } else {
                        cx.emit(SettingsEvent::Closed);
                    }
                }
            }))
            .relative()
            .w(px(780.))
            .h(px(580.))
            .flex()
            .flex_col()
            .rounded_lg()
            .bg(rgb(panel_bg()))
            .border_1()
            .border_color(rgb(line()))
            .text_color(rgb(text()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(line()))
                    .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(t("settings.title")))
                    .child(div().id("settings-close").px_2().cursor_pointer().hover(|s| s.bg(rgb(hover()))).child("✕").on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Closed)))),
            )
            .child(div().flex().flex_row().flex_1().min_h_0().child(menu).child(div().id("settings-page").flex_1().min_w_0().overflow_y_scroll().p_4().child(page)))
            .children(picker.map(|p| {
                div()
                    .absolute()
                    .size_full()
                    .rounded_lg()
                    .bg(gpui::rgba(0x00000080))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .child(crate::widgets::dialog_box(430.).child(Self::heading(t("settings.colors.picker.title"))).child(p))
            }))
    }
}
