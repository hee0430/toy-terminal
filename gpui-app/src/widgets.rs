//! 여러 화면이 같이 쓰는 작은 부품과 색.
use gpui::{Div, ElementId, Stateful, div, prelude::*, px, rgb};

pub const PANEL_BG: u32 = 0x252526;
pub const BAR_BG: u32 = 0x2d2d2d;
pub const HOVER_BG: u32 = 0x3a3a3a;
pub const TEXT: u32 = 0xcccccc;
pub const TEXT_DIM: u32 = 0x8a8a8a;
pub const ACCENT: u32 = 0x3b82f6;
pub const DANGER: u32 = 0xf87171;

pub fn label(text: impl Into<gpui::SharedString>) -> Div {
    div().text_color(rgb(TEXT_DIM)).text_size(px(12.)).child(text.into())
}

pub fn button(id: impl Into<ElementId>, text: impl Into<gpui::SharedString>, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(rgb(if primary { 0xffffff } else { TEXT }))
        .bg(rgb(if primary { ACCENT } else { 0x444444 }))
        .hover(move |s| s.opacity(0.85))
        .child(text.into())
}

/// 라벨 위, 입력창 아래로 쌓은 한 칸
pub fn field(text: impl AsRef<str>, input: impl IntoElement) -> Div {
    div().flex().flex_col().gap_1().child(label(text.as_ref().to_string())).child(input)
}
