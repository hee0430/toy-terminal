//! 여러 화면이 같이 쓰는 작은 부품과 색. 색은 기존 앱(src/style.css)의 어두운/밝은 테마 값을 그대로 쓴다.
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{AnyView, App, Context, Div, ElementId, Render, Stateful, Window, div, prelude::*, px, rgb};

static DARK: AtomicBool = AtomicBool::new(true);

/// 어두운 테마인지 정한다 (설정을 적용할 때 부른다)
pub fn set_dark(dark: bool) {
    DARK.store(dark, Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

fn pick(dark: u32, light: u32) -> u32 {
    if is_dark() { dark } else { light }
}

/// 앱 바탕 (--bg)
pub fn bg() -> u32 {
    pick(0x1a1d29, 0xf4f5fa)
}
/// 탭 줄, 패널, 대화상자 (--panel)
pub fn panel_bg() -> u32 {
    pick(0x232738, 0xe8eaf3)
}
/// 세로 탭 줄 (--side)
pub fn side_bg() -> u32 {
    pick(0x1d2030, 0xdde1ef)
}
/// 경계선 (--line)
pub fn line() -> u32 {
    pick(0x333950, 0xc9cee0)
}
pub fn text() -> u32 {
    pick(0xd6d9e5, 0x1f2338)
}
pub fn text_dim() -> u32 {
    pick(0x8d92a8, 0x6a7088)
}
pub fn accent() -> u32 {
    pick(0x6ea8fe, 0x2563c9)
}
/// 마우스를 올렸을 때
pub fn hover() -> u32 {
    pick(0x2f3343, 0xd9dbe3)
}
/// 더 진한 hover (--hover2)
pub fn hover2() -> u32 {
    pick(0x3d4155, 0xd0d2da)
}
pub fn btn() -> u32 {
    pick(0x2d3350, 0xdfe3f0)
}
pub fn btn_hover() -> u32 {
    pick(0x38406a, 0xcfd5ea)
}
/// 선택된 줄 (--sel)
pub fn selected() -> u32 {
    pick(0x2c3a5f, 0xc3d3f0)
}
pub fn danger() -> u32 {
    pick(0xff9b9b, 0xc0392b)
}
/// 활성 탭 바탕: accent 28%를 앱 바탕에 섞은 색
pub fn tab_active_bg() -> u32 {
    pick(0x2d3f6a, 0xc9d9f2)
}
pub const BTN_GREEN: u32 = 0x2e7d4f;
pub const BTN_GRAY: u32 = 0x5b6270;
pub const BTN_RED: u32 = 0xb3392f;

pub fn label(text: impl Into<gpui::SharedString>) -> Div {
    div().text_color(rgb(text_dim())).text_size(px(11.)).child(text.into())
}

/// 기본 버튼. primary면 초록(확인·저장)으로 칠한다.
pub fn button(id: impl Into<ElementId>, caption: impl Into<gpui::SharedString>, primary: bool) -> Stateful<Div> {
    let base = div().id(id).tab_index(0).px_3().py_1().rounded_sm().cursor_pointer().text_size(px(12.)).border_1().child(caption.into()).focus_visible(|s| s.border_color(rgb(accent())));
    if primary {
        base.text_color(rgb(0xffffff)).bg(rgb(BTN_GREEN)).border_color(rgb(BTN_GREEN)).hover(|s| s.opacity(0.85))
    } else {
        base.text_color(rgb(text())).bg(rgb(btn())).border_color(rgb(line())).hover(|s| s.bg(rgb(btn_hover())))
    }
}

/// 대화상자 취소 버튼 (회색, 흰 글자)
pub fn cancel_button(id: impl Into<ElementId>, caption: impl Into<gpui::SharedString>) -> Stateful<Div> {
    div().id(id).tab_index(0).px_3().py_1().rounded_sm().border_1().border_color(gpui::transparent_black()).cursor_pointer().text_size(px(12.)).text_color(rgb(0xffffff)).bg(rgb(BTN_GRAY)).focus_visible(|s| s.border_color(rgb(accent()))).hover(|s| s.opacity(0.85)).child(caption.into())
}

/// 대화상자 확인 버튼. danger면 빨강(삭제), 아니면 초록.
pub fn ok_button(id: impl Into<ElementId>, caption: impl Into<gpui::SharedString>, danger: bool) -> Stateful<Div> {
    let c = if danger { BTN_RED } else { BTN_GREEN };
    div().id(id).tab_index(0).px_3().py_1().rounded_sm().border_1().border_color(gpui::transparent_black()).cursor_pointer().text_size(px(12.)).text_color(rgb(0xffffff)).bg(rgb(c)).focus_visible(|s| s.border_color(rgb(accent()))).hover(|s| s.opacity(0.85)).child(caption.into())
}

/// 화면 글꼴: 기존 앱의 CSS(font: 13px "Segoe UI")와 같다. 지정하지 않으면 시스템 글꼴(한국어 Windows는 맑은 고딕)이 쓰여 글자 폭이 달라진다.
pub const UI_FONT: &str = "Segoe UI";

/// 대화상자 바깥 틀: 폭, 패널 배경, 1px 테두리, 둥근 모서리 8
pub fn dialog_box(width: f32) -> Div {
    div().font_family(UI_FONT).line_height(gpui::relative(1.33)).w(px(width)).p_4().flex().flex_col().gap_2().rounded_lg().bg(rgb(panel_bg())).border_1().border_color(rgb(line())).text_color(rgb(text()))
}

/// 체크 상자 + 글자 (눌러서 켜고 끈다)
pub fn checkbox(id: impl Into<ElementId>, caption: impl Into<gpui::SharedString>, on: bool) -> Stateful<Div> {
    let mark = div().flex_none().w(px(14.)).h(px(14.)).flex().items_center().justify_center().rounded_sm().border_1().border_color(rgb(line()));
    let mark = if on { mark.bg(rgb(accent())).border_color(rgb(accent())).text_color(rgb(0xffffff)).text_size(px(10.)).child("✓") } else { mark };
    div().id(id).tab_index(0).flex().flex_row().items_center().gap_2().rounded_sm().border_1().border_color(gpui::transparent_black()).focus_visible(|s| s.border_color(rgb(accent()))).cursor_pointer().text_size(px(12.)).child(mark).child(caption.into())
}

/// 마우스를 올리면 뜨는 설명 (기존의 title 툴팁)
pub struct Tip(gpui::SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().font_family(UI_FONT).line_height(gpui::relative(1.33)).px(px(8.)).py(px(4.)).rounded(px(4.)).bg(rgb(panel_bg())).border_1().border_color(rgb(line())).text_size(px(11.)).text_color(rgb(text())).child(self.0.clone())
    }
}

/// `.tooltip(tip(글))`로 쓴다
pub fn tip(caption: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| cx.new(|_| Tip(caption.clone().into())).into()
}

/// 라디오 단추 + 글자 (눌러서 고른다)
pub fn radio(id: impl Into<ElementId>, caption: impl Into<gpui::SharedString>, on: bool) -> Stateful<Div> {
    let ring = div().flex_none().w(px(14.)).h(px(14.)).flex().items_center().justify_center().rounded_full().border_1().border_color(rgb(if on { accent() } else { line() }));
    let ring = if on { ring.child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(accent()))) } else { ring };
    div().id(id).tab_index(0).flex().flex_row().items_center().gap_2().rounded_sm().border_1().border_color(gpui::transparent_black()).focus_visible(|s| s.border_color(rgb(accent()))).cursor_pointer().text_size(px(12.)).child(ring).child(caption.into())
}

/// 라벨 위, 입력창 아래로 쌓은 한 칸
pub fn field(text: impl AsRef<str>, input: impl IntoElement) -> Div {
    div().flex().flex_col().gap_1().child(label(text.as_ref().to_string())).child(input)
}

/// 글자는 왼쪽, 입력칸은 오른쪽 220px (기존 dialog label: space-between, 입력 폭 220px)
pub fn field_row(text: impl AsRef<str>, input: impl IntoElement) -> Div {
    div().flex().flex_row().justify_between().items_center().gap_2().text_size(px(12.)).child(div().child(text.as_ref().to_string())).child(div().w(px(220.)).flex_none().child(input))
}
