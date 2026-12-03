//! 아이콘 선택 창 (기존 `iconPicker.ts`와 같다): 기본 아이콘(Font Awesome, 검색, 150개씩 더 보기) /
//! 받은 아이콘(목록, 마우스를 올리면 ✕로 지우기) / URL 내려받기 세 탭.
use std::collections::HashMap;

use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Window, div, prelude::*, px, rgb};

use crate::dialogs::{ConfirmEvent, ConfirmView};
use crate::i18n::{t, t_args};
use crate::icons::{self, Icon};
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{accent, btn, btn_hover, button, danger, dialog_box, line, text, text_dim};

const CHUNK: usize = 150;

pub enum PickEvent {
    /// 아이콘을 골랐다. None이면 기본값으로 되돌린다.
    Chosen(Option<Icon>),
    /// 받은 아이콘 파일을 지우려 한다 (이 아이콘을 쓰는 프로필 정리를 부탁한다)
    Release(String),
    Closed,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Builtin,
    Saved,
    Url,
}

pub struct IconPicker {
    tab: Tab,
    search: Entity<TextField>,
    /// 검색에 맞는 항목: (표 번호, 스타일 번호)
    shown: Vec<(usize, usize)>,
    count: usize,
    saved: Vec<String>,
    url: Entity<TextField>,
    message: Option<String>,
    downloading: bool,
    /// 파일을 쓰는 프로필 수 (지울 때 경고에 쓴다)
    usage: HashMap<String, usize>,
    confirm: Option<(String, Entity<ConfirmView>)>,
    focus_handle: FocusHandle,
}

impl EventEmitter<PickEvent> for IconPicker {}

impl IconPicker {
    pub fn new(usage: HashMap<String, usize>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new(&t("icon.search"), false, cx));
        cx.subscribe(&search, |this, _, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Changed) {
                this.refilter(cx);
            }
        })
        .detach();
        let url = cx.new(|cx| TextField::new("https://...", false, cx));
        cx.subscribe(&url, |this, _, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                this.download(cx);
            }
        })
        .detach();
        let mut this = Self {
            tab: Tab::Builtin,
            search,
            shown: Vec::new(),
            count: 0,
            saved: Vec::new(),
            url,
            message: None,
            downloading: false,
            usage,
            confirm: None,
            focus_handle: cx.focus_handle(),
        };
        this.refilter(cx);
        this
    }

    /// 처음 글자를 칠 곳 (기본 아이콘 탭의 검색창)
    pub fn first_focus(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let q = self.search.read(cx).text().trim().to_lowercase();
        self.shown = icons::fa_entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || e.name.contains(&q) || e.terms.contains(&q))
            .flat_map(|(i, e)| (0..e.styles.len()).map(move |s| (i, s)))
            .collect();
        self.count = CHUNK.min(self.shown.len());
        cx.notify();
    }

    fn show_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.message = None;
        match tab {
            Tab::Builtin => window.focus(&self.search.focus_handle(cx), cx),
            Tab::Saved => match icons::list() {
                Ok(files) => self.saved = files,
                Err(e) => self.message = Some(t_args("icon.failed", &[("error", &e)])),
            },
            Tab::Url => window.focus(&self.url.focus_handle(cx), cx),
        }
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let url = self.url.read(cx).text().trim().to_string();
        if url.is_empty() || self.downloading {
            return;
        }
        self.downloading = true;
        self.message = Some(t("icon.downloading"));
        let job = crate::ssh::runtime().spawn(icons::download(url));
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.downloading = false;
                match result {
                    Ok(file) => cx.emit(PickEvent::Chosen(Some(Icon::File { file }))),
                    Err(e) => {
                        this.message = Some(t_args("icon.failed", &[("error", &e)]));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// 받은 아이콘을 지울지 묻는다. 쓰는 프로필이 있으면 그 사실도 함께 알린다.
    fn ask_delete(&mut self, file: String, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.usage.get(&file).copied().unwrap_or(0);
        let msg = if n > 0 { t_args("icon.deleteInUse", &[("count", &n.to_string())]) } else { t("icon.deleteConfirm") };
        let view = cx.new(|cx| ConfirmView::new(msg, t("common.delete"), cx));
        let target = file.clone();
        cx.subscribe_in(&view, window, move |this, _, ev: &ConfirmEvent, window, cx| {
            this.confirm = None;
            window.focus(&this.focus_handle, cx);
            if matches!(ev, ConfirmEvent::Yes) {
                // 프로필 쪽 정리를 먼저 한다. 파일을 먼저 지우고 실패하면 깨진 이미지가 남는다.
                cx.emit(PickEvent::Release(target.clone()));
                match icons::delete(&target) {
                    Ok(()) => this.saved.retain(|f| *f != target),
                    Err(e) => this.message = Some(t_args("icon.failed", &[("error", &e)])),
                }
            }
            cx.notify();
        })
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.confirm = Some((file, view));
        cx.notify();
    }

    fn cell(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
        div().id(id).flex().items_center().justify_center().w(px(40.)).h(px(36.)).rounded_sm().border_1().border_color(rgb(line())).bg(rgb(btn())).cursor_pointer().hover(|s| s.bg(rgb(btn_hover())))
    }
}

impl Focusable for IconPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for IconPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((_, c)) = &self.confirm {
            return div().child(c.clone()).into_any_element();
        }
        let _ = window;
        let tab_button = |id: &'static str, caption: String, tab: Tab, cx: &mut Context<Self>| {
            button(id, caption, false)
                .when(self.tab == tab, |d| d.border_color(rgb(accent())))
                .on_click(cx.listener(move |this, _, window, cx| this.show_tab(tab, window, cx)))
        };
        let tabs = div()
            .flex()
            .flex_row()
            .gap_1()
            .child(tab_button("tab-fa", t("icon.tabBuiltin"), Tab::Builtin, cx))
            .child(tab_button("tab-saved", t("icon.tabSaved"), Tab::Saved, cx))
            .child(tab_button("tab-url", t("icon.tabUrl"), Tab::Url, cx));

        let message = |m: &Option<String>| m.clone().map(|m| div().text_size(px(12.)).text_color(rgb(danger())).child(m));
        let pane = match self.tab {
            Tab::Builtin => {
                let entries = icons::fa_entries();
                let more = self.count < self.shown.len();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.search.clone())
                    .child(
                        div().id("fa-grid").flex().flex_row().flex_wrap().gap_1().max_h(px(280.)).overflow_y_scroll().children(self.shown[..self.count].iter().enumerate().map(|(i, &(e, s))| {
                            let entry = &entries[e];
                            let class = format!("{} fa-{}", entry.styles[s], entry.name);
                            let icon = Icon::Fa { name: class };
                            let cell = Self::cell(("fa", i)).child(icons::icon_element(Some(&icon), "", 16.));
                            cell.on_click(cx.listener(move |_, _, _, cx| cx.emit(PickEvent::Chosen(Some(icon.clone())))))
                        })),
                    )
                    .when(more, |d| {
                        d.child(div().flex().justify_center().child(button("fa-more", t("icon.more"), false).on_click(cx.listener(|this, _, _, cx| {
                            this.count = (this.count + CHUNK).min(this.shown.len());
                            cx.notify();
                        }))))
                    })
            }
            Tab::Saved => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().id("saved-grid").flex().flex_row().flex_wrap().gap_1().max_h(px(280.)).overflow_y_scroll().children(self.saved.iter().enumerate().map(|(i, file)| {
                    let (pick, del) = (file.clone(), file.clone());
                    let group = gpui::SharedString::from(format!("saved-{i}"));
                    div()
                        .group(group.clone())
                        .relative()
                        .child(
                            Self::cell(("saved", i))
                                .w(px(48.))
                                .h(px(44.))
                                .child(icons::icon_element(Some(&Icon::File { file: file.clone() }), "…", 28.))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PickEvent::Chosen(Some(Icon::File { file: pick.clone() }))))),
                        )
                        .child(
                            div()
                                .id(("saved-del", i))
                                .absolute()
                                .top_0()
                                .right_0()
                                .w(px(14.))
                                .h(px(14.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.))
                                .opacity(0.)
                                .group_hover(group, |s| s.opacity(0.6))
                                .hover(|s| s.opacity(1.).bg(rgb(crate::widgets::BTN_RED)))
                                .child("✕")
                                .on_click(cx.listener(move |this, _, window, cx| this.ask_delete(del.clone(), window, cx))),
                        )
                })))
                .when(self.saved.is_empty(), |d| d.child(div().text_size(px(11.)).text_color(rgb(text_dim())).child(t("icon.savedEmpty"))))
                .children(message(&self.message)),
            Tab::Url => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(crate::widgets::field(t("icon.urlLabel"), self.url.clone()))
                .child(div().text_size(px(11.)).text_color(rgb(text_dim())).child(t("icon.urlHint")))
                .child(div().flex().child(button("download", t("icon.download"), false).when(self.downloading, |d| d.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.download(cx)))))
                .children(message(&self.message)),
        };

        dialog_box(520.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(PickEvent::Closed);
                }
            }))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(t("icon.pickTitle")))
            .child(tabs)
            .child(pane)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .mt_2()
                    .child(button("reset", t("icon.reset"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(PickEvent::Chosen(None)))))
                    .child(button("close", t("common.close"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(PickEvent::Closed)))),
            )
            .text_color(rgb(text()))
            .into_any_element()
    }
}
