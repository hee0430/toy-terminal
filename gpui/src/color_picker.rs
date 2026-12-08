//! 색 선택기: 색조(가로) × 채도(세로) 사각형, 명도 띠, 미리보기, #rrggbb와 빨강·녹색·파랑 입력.
//! 사용자 지정 색상 편집기에서 색 견본을 누르면 뜬다. 고르면 `Picked("#rrggbb")`, 취소하면 `Cancelled`.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, Context, Div, Entity, EventEmitter, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, Window, canvas, div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba};

use crate::highlight::normalize_hex;
use crate::i18n::t;
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{cancel_button, line, ok_button};

pub enum PickerEvent {
    Picked(String),
    Cancelled,
}

/// 사각형 한 변, 명도 띠 폭 (px)
const SQ: f32 = 180.;
const BAR_W: f32 = 16.;
/// 미리보기 사각형 폭 (px)
const PREVIEW_W: f32 = 44.;
const MARKER: f32 = 12.;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Square,
    Bar,
}

/// 값이 바뀐 곳. 사용자가 치고 있는 입력칸은 다시 쓰지 않는다 (커서가 튀므로).
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Hex,
    Rgb,
    Pointer,
}

pub struct ColorPicker {
    /// 색조 0..360, 채도·명도 0..1. RGB만 두면 회색에서 색조를 잃으므로 따로 들고 있는다.
    h: f32,
    s: f32,
    v: f32,
    hex: Entity<TextField>,
    rgb: [Entity<TextField>; 3],
    square: Rc<Cell<Bounds<Pixels>>>,
    bar: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<Drag>,
}

impl EventEmitter<PickerEvent> for ColorPicker {}

/// h 0..360, s·v 0..1 → (r, g, b)
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.) / 60.;
    let c = v * s;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = v - c;
    let to = |n: f32| ((n + m) * 255.).round().clamp(0., 255.) as u8;
    (to(r), to(g), to(b))
}

/// (r, g, b) → (h, s, v). 색조가 정해지지 않는 회색이면 `prev_h`를 그대로 돌려준다.
pub fn rgb_to_hsv(r: u8, g: u8, b: u8, prev_h: f32) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255., g as f32 / 255., b as f32 / 255.);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d == 0. {
        prev_h
    } else if max == r {
        60. * ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        60. * ((b - r) / d + 2.)
    } else {
        60. * ((r - g) / d + 4.)
    };
    (h, if max == 0. { 0. } else { d / max }, max)
}

fn hex_of(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn hex_to_rgb(hex: &str) -> (u8, u8, u8) {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    ((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

fn color_u32(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

impl ColorPicker {
    pub fn new(initial: &str, cx: &mut Context<Self>) -> Self {
        let field = |cx: &mut Context<Self>, ph: &str, src: Source| {
            let f = cx.new(|cx| TextField::new(ph, false, cx));
            cx.subscribe(&f, move |this: &mut Self, _, ev: &TextFieldEvent, cx| {
                if matches!(ev, TextFieldEvent::Changed) {
                    this.typed(src, cx);
                }
            })
            .detach();
            f
        };
        let (r, g, b) = hex_to_rgb(&normalize_hex(initial).unwrap_or_else(|| "#000000".into()));
        let (h, s, v) = rgb_to_hsv(r, g, b, 0.);
        let this = Self {
            h,
            s,
            v,
            hex: field(cx, "#rrggbb", Source::Hex),
            rgb: [field(cx, "0", Source::Rgb), field(cx, "0", Source::Rgb), field(cx, "0", Source::Rgb)],
            square: Default::default(),
            bar: Default::default(),
            drag: None,
        };
        this.sync(Source::Pointer, cx);
        this
    }

    fn current(&self) -> (u8, u8, u8) {
        hsv_to_rgb(self.h, self.s, self.v)
    }

    /// 입력칸을 현재 색에 맞춘다 (source로 바뀐 곳은 건드리지 않는다)
    fn sync(&self, source: Source, cx: &mut Context<Self>) {
        let (r, g, b) = self.current();
        if source != Source::Hex {
            let hex = hex_of(r, g, b);
            self.hex.update(cx, |f, cx| f.set_text(&hex, cx));
        }
        if source != Source::Rgb {
            for (f, n) in self.rgb.iter().zip([r, g, b]) {
                f.update(cx, |f, cx| f.set_text(&n.to_string(), cx));
            }
        }
    }

    /// 입력칸에 친 값이 올바르면 색을 바꾼다. 틀린 동안에는 마지막 올바른 색을 유지한다.
    fn typed(&mut self, source: Source, cx: &mut Context<Self>) {
        let rgb_in = if source == Source::Hex {
            normalize_hex(self.hex.read(cx).text()).map(|h| hex_to_rgb(&h))
        } else {
            let n: Vec<Option<u8>> = self.rgb.iter().map(|f| f.read(cx).text().trim().parse::<u8>().ok()).collect();
            if let [Some(r), Some(g), Some(b)] = n[..] { Some((r, g, b)) } else { None }
        };
        let Some((r, g, b)) = rgb_in else { return };
        (self.h, self.s, self.v) = rgb_to_hsv(r, g, b, self.h);
        self.sync(source, cx);
        cx.notify();
    }

    fn pick(&mut self, drag: Drag, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let ratio = |b: Bounds<Pixels>, horizontal: bool| {
            let (d, len) = if horizontal { (pos.x - b.origin.x, b.size.width) } else { (pos.y - b.origin.y, b.size.height) };
            (f32::from(d) / f32::from(len).max(1.)).clamp(0., 1.)
        };
        match drag {
            Drag::Square => {
                let b = self.square.get();
                self.h = ratio(b, true) * 360.;
                self.s = 1. - ratio(b, false);
            }
            Drag::Bar => self.v = 1. - ratio(self.bar.get(), false),
        }
        self.sync(Source::Pointer, cx);
        cx.notify();
    }

    fn marker(x: f32, y: f32) -> Div {
        div()
            .absolute()
            .left(px(x - MARKER / 2.))
            .top(px(y - MARKER / 2.))
            .size(px(MARKER))
            .rounded_full()
            .border_2()
            .border_color(rgb(0xffffff))
            .shadow_sm()
    }
}

impl Render for ColorPicker {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (r, g, b) = self.current();
        let full = hsv_to_rgb(self.h, self.s, 1.);
        let hues = [0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000];
        let square_bounds = self.square.clone();
        let bar_bounds = self.bar.clone();

        // 색조는 2색 그라데이션 6구간을 이어 붙이고, 그 위에 투명 → 흰색을 덮어 채도를 만든다
        let square = div()
            .id("picker-square")
            .relative()
            .flex_none()
            .size(px(SQ))
            .cursor_crosshair()
            .child(div().size_full().flex().flex_row().children(hues.windows(2).map(|p| div().flex_1().h_full().bg(linear_gradient(90., linear_color_stop(rgb(p[0]), 0.), linear_color_stop(rgb(p[1]), 1.))))))
            .child(div().absolute().top_0().left_0().right_0().bottom_0().bg(linear_gradient(180., linear_color_stop(rgba(0xffffff00), 0.), linear_color_stop(rgba(0xffffffff), 1.))))
            .child(Self::marker(self.h / 360. * SQ, (1. - self.s) * SQ))
            .child(canvas(move |b, _, _| square_bounds.set(b), |_, _, _, _| {}).absolute().top_0().left_0().right_0().bottom_0())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                this.drag = Some(Drag::Square);
                this.pick(Drag::Square, ev.position, cx);
            }));

        let bar = div()
            .id("picker-bar")
            .relative()
            .flex_none()
            .w(px(BAR_W))
            .h(px(SQ))
            .rounded_sm()
            .border_1()
            .border_color(rgb(line()))
            .cursor_pointer()
            .bg(linear_gradient(180., linear_color_stop(rgb(color_u32(full.0, full.1, full.2)), 0.), linear_color_stop(rgb(0x000000), 1.)))
            .child(Self::marker(BAR_W / 2., (1. - self.v) * SQ))
            .child(canvas(move |b, _, _| bar_bounds.set(b), |_, _, _, _| {}).absolute().size_full())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                this.drag = Some(Drag::Bar);
                this.pick(Drag::Bar, ev.position, cx);
            }));

        let preview = div().flex_none().w(px(PREVIEW_W)).h(px(SQ)).rounded_sm().border_1().border_color(rgb(line())).bg(rgb(color_u32(r, g, b)));

        let channel = |label: String, f: &Entity<TextField>| div().flex().flex_row().items_center().gap_2().child(div().w(px(60.)).child(f.clone())).child(div().text_size(px(11.)).child(label));
        let fields = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().w(px(100.)).child(self.hex.clone()))
            .child(channel(t("settings.colors.picker.red"), &self.rgb[0]))
            .child(channel(t("settings.colors.picker.green"), &self.rgb[1]))
            .child(channel(t("settings.colors.picker.blue"), &self.rgb[2]));

        // 드래그는 창 안 어디서든 이어지고, 버튼을 떼면(어디서든) 끝난다
        div()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some(d) = this.drag {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.pick(d, ev.position, cx);
                    } else {
                        this.drag = None;
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None))
            .child(div().flex().flex_row().gap_3().child(square).child(preview).child(bar).child(fields))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .child(cancel_button("picker-cancel", t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Cancelled))))
                    .child(ok_button("picker-ok", t("common.ok"), false).on_click(cx.listener(|this, _, _, cx| {
                        let (r, g, b) = this.current();
                        cx.emit(PickerEvent::Picked(hex_of(r, g, b)));
                    }))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 기본색은_왕복해도_같다() {
        for &(r, g, b) in &[(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0), (18, 52, 86), (0, 0, 0), (255, 255, 255), (128, 128, 128)] {
            let (h, s, v) = rgb_to_hsv(r, g, b, 0.);
            assert_eq!(hsv_to_rgb(h, s, v), (r, g, b), "{r},{g},{b}");
        }
    }

    #[test]
    fn 회색이면_색조를_유지한다() {
        assert_eq!(rgb_to_hsv(80, 80, 80, 200.).0, 200.);
        assert_eq!(rgb_to_hsv(0, 0, 0, 120.).0, 120.);
    }

    #[test]
    fn 색조_끝은_빨강으로_이어진다() {
        assert_eq!(hsv_to_rgb(360., 1., 1.), (255, 0, 0));
        assert_eq!(hsv_to_rgb(0., 1., 1.), (255, 0, 0));
    }

    #[test]
    fn 육진수_변환() {
        assert_eq!(hex_of(1, 2, 255), "#0102ff");
        assert_eq!(hex_to_rgb("#0102ff"), (1, 2, 255));
    }
}
