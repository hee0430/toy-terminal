//! 세로 탭의 세로쓰기 글자 (기존 CSS의 `writing-mode: vertical-rl`).
//! GPUI에는 글자 회전이 없어서 글꼴의 윤곽선을 읽어 직접 그린다.
//! 한글은 똑바로 위에서 아래로 쌓고, 영문·숫자는 오른쪽으로 90도 눕힌다 (브라우저의 기본 방식과 같다).
use gpui::{Hsla, PathBuilder, Pixels, Point, canvas, point, prelude::*, px};
use ttf_parser::{Face, OutlineBuilder};

use crate::fonts::UI_FONT;

/// 한 글자를 그릴 때 쓰는 변환 + 윤곽선 → GPUI 경로
struct Outline {
    builder: PathBuilder,
    /// 글꼴 좌표(x는 오른쪽, y는 위)를 화면 좌표로
    map: Box<dyn Fn(f32, f32) -> Point<Pixels>>,
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder.move_to((self.map)(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to((self.map)(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.builder.curve_to((self.map)(x, y), (self.map)(x1, y1));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.builder.cubic_bezier_to((self.map)(x, y), (self.map)(x1, y1), (self.map)(x2, y2));
    }
    fn close(&mut self) {
        self.builder.close();
    }
}

fn upright(c: char) -> bool {
    !c.is_ascii()
}

/// 글자 하나가 세로 방향으로 차지하는 길이 (px)
fn advance(face: &Face, c: char, size: f32) -> f32 {
    if upright(c) {
        return size;
    }
    let units = face.units_per_em() as f32;
    face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g)).map(|a| a as f32 / units * size).unwrap_or(size * 0.5)
}

/// 영문·숫자를 그릴 글꼴 파일. `arial`이면 윈도우의 Arial (옛 앱의 버튼 글꼴), 없으면 앱 글꼴.
fn latin_bytes(arial: bool) -> &'static [u8] {
    static ARIAL: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    if arial {
        if let Some(b) = ARIAL.get_or_init(|| std::fs::read(r"C:\Windows\Fontsrial.ttf").ok().filter(|b| Face::parse(b, 0).is_ok())) {
            return b;
        }
    }
    UI_FONT
}

/// 세로쓰기 글자의 길이 (px). 영역 높이를 정할 때 쓴다.
pub fn length(text: &str, size: f32, arial: bool) -> f32 {
    match Face::parse(latin_bytes(arial), 0) {
        Ok(face) => text.chars().map(|c| advance(&face, c, size)).sum(),
        Err(_) => size * text.chars().count() as f32,
    }
}

/// 세로쓰기 글자 한 줄. 너비는 `size * 1.4`, 높이는 글자 길이.
pub fn vertical_text(text: &str, size: f32, color: Hsla, arial: bool) -> gpui::Canvas<()> {
    let text = text.to_string();
    let (w, h) = (size * 1.4, length(&text, size, arial));
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (Ok(latin), Ok(wide)) = (Face::parse(latin_bytes(arial), 0), Face::parse(UI_FONT, 0)) else { return };
            let (left, mut top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let col = f32::from(bounds.size.width);
            for c in text.chars() {
                let face = if upright(c) { &wide } else { &latin };
                let scale = size / face.units_per_em() as f32;
                let adv = advance(face, c, size);
                let Some(g) = face.glyph_index(c) else {
                    top += adv;
                    continue;
                };
                let (cx_, cy_) = (left, top);
                let map: Box<dyn Fn(f32, f32) -> Point<Pixels>> = if upright(c) {
                    // 칸(size × size)의 가운데에 똑바로: 기준선은 칸 위에서 0.85em 아래
                    let x0 = cx_ + (col - size) / 2.0;
                    Box::new(move |x, y| point(px(x0 + x * scale), px(cy_ + size * 0.85 - y * scale)))
                } else {
                    // 오른쪽으로 눕힘: 글자의 오른쪽(진행 방향)이 아래, 글자의 위쪽이 오른쪽
                    let x0 = cx_ + col / 2.0 - size * 0.35;
                    Box::new(move |x, y| point(px(x0 + y * scale), px(cy_ + x * scale)))
                };
                let mut o = Outline { builder: PathBuilder::fill(), map };
                if face.outline_glyph(g, &mut o).is_some() {
                    if let Ok(path) = o.builder.build() {
                        window.paint_path(path, color);
                    }
                }
                top += adv;
            }
        },
    )
    .w(px(w))
    .h(px(h))
}
