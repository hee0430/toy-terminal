// 5단계 프로토타입: 로컬 셸을 alacritty_terminal로 해석하고 GPUI로 셀 격자를 그린다.
// 아직 없는 것: 창 크기 변경, 스크롤, 선택, 마우스, 굵게/기울임 폰트.
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as TermColor, NamedColor, Rgb};
use gpui::{
    App, Bounds, Context, ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle,
    Focusable, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla, KeyDownEvent,
    LayoutId, Pixels, Style, TextRun, UTF16Selection, Window, WindowBounds, WindowOptions, div,
    fill, font, point, prelude::*, px, relative, rgb, size,
};
use gpui_platform::application;

const COLS: usize = 100;
const LINES: usize = 30;
const FONT_SIZE: f32 = 16.0;
const LINE_HEIGHT: f32 = 22.0;

#[derive(Clone)]
struct Listener(Sender<TermEvent>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        self.0.send(event).ok();
    }
}

struct Dims;
impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        LINES
    }
    fn screen_lines(&self) -> usize {
        LINES
    }
    fn columns(&self) -> usize {
        COLS
    }
}

struct TerminalView {
    focus_handle: FocusHandle,
    term: Arc<FairMutex<Term<Listener>>>,
    pty_tx: EventLoopSender,
    // IME 조합 중인 글자 (아직 셸로 보내지 않음)
    preedit: String,
    _poll: gpui::Task<()>,
}

impl TerminalView {
    fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx): (Sender<TermEvent>, Receiver<TermEvent>) = channel();
        let listener = Listener(tx);
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &Dims,
            listener.clone(),
        )));

        let options = tty::Options {
            shell: Some(tty::Shell::new("powershell.exe".into(), vec![])),
            ..Default::default()
        };
        let window_size = WindowSize {
            num_lines: LINES as u16,
            num_cols: COLS as u16,
            cell_width: 10,
            cell_height: LINE_HEIGHT as u16,
        };
        let pty = tty::new(&options, window_size, 0).expect("pty 생성 실패");
        let event_loop =
            EventLoop::new(term.clone(), listener, pty, true, false).expect("이벤트 루프 실패");
        let pty_tx = event_loop.channel();
        let _io = event_loop.spawn();

        // 셸 출력이 오면 화면을 다시 그린다 (프로토타입이라 16ms 폴링)
        let tx_for_poll = pty_tx.clone();
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let mut dirty = false;
                let mut exit = false;
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        TermEvent::Wakeup => dirty = true,
                        TermEvent::PtyWrite(s) => {
                            tx_for_poll
                                .send(Msg::Input(Cow::Owned(s.into_bytes())))
                                .ok();
                        }
                        TermEvent::Exit | TermEvent::ChildExit(_) => exit = true,
                        _ => {}
                    }
                }
                if exit {
                    cx.update(|cx| cx.quit());
                    return;
                }
                if dirty && this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });

        Self {
            focus_handle: cx.focus_handle(),
            term,
            pty_tx,
            preedit: String::new(),
            _poll: poll,
        }
    }

    fn send(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.pty_tx.send(Msg::Input(bytes.into())).ok();
    }

    // 문자로 표현되지 않는 키(엔터, 화살표, Ctrl+글자 등)만 여기서 보낸다.
    // 일반 글자는 IME 핸들러(replace_text_in_range)로 들어온다.
    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, _cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let seq: Option<&'static [u8]> = match k.key.as_str() {
            "enter" => Some(b"\r"),
            "backspace" => Some(b"\x7f"),
            "tab" => Some(b"\t"),
            "escape" => Some(b"\x1b"),
            "up" => Some(b"\x1b[A"),
            "down" => Some(b"\x1b[B"),
            "right" => Some(b"\x1b[C"),
            "left" => Some(b"\x1b[D"),
            "home" => Some(b"\x1b[H"),
            "end" => Some(b"\x1b[F"),
            "delete" => Some(b"\x1b[3~"),
            "pageup" => Some(b"\x1b[5~"),
            "pagedown" => Some(b"\x1b[6~"),
            _ => None,
        };
        if let Some(seq) = seq {
            self.send(seq);
            return;
        }
        if m.control && k.key.len() == 1 {
            let c = k.key.as_bytes()[0];
            if c.is_ascii_lowercase() {
                self.send(vec![c - b'a' + 1]);
            }
        }
    }

    fn utf8_len_to_utf16(&self, s: &str) -> usize {
        s.encode_utf16().count()
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _actual: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let n = self.utf8_len_to_utf16(&self.preedit);
        Some(UTF16Selection {
            range: n..n,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        if self.preedit.is_empty() {
            None
        } else {
            Some(0..self.utf8_len_to_utf16(&self.preedit))
        }
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.preedit.clear();
        cx.notify();
    }

    // 확정된 글자 (영문 포함)
    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preedit.clear();
        // 엔터·탭 등 제어문자는 on_key_down에서 이미 보냈으므로 중복 방지
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        if !text.is_empty() {
            self.send(text.into_bytes());
        }
        cx.notify();
    }

    // 조합 중인 글자 (한글 "ㅎ" → "하" → "한")
    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _sel: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preedit = text.to_string();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let term = self.term.lock();
        let cur = term.grid().cursor.point;
        let cell_w = bounds.size.width / COLS as f32;
        Some(Bounds::new(
            point(
                bounds.left() + cell_w * cur.column.0 as f32,
                bounds.top() + px(LINE_HEIGHT) * cur.line.0 as f32,
            ),
            size(cell_w, px(LINE_HEIGHT)),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range, bounds, w, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        _p: gpui::Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn ansi(i: usize) -> Rgb {
    const T: [u32; 16] = [
        0x1e1e1e, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
        0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
    ];
    let v = T[i];
    Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

const DEFAULT_FG: u32 = 0xd4d4d4;
const DEFAULT_BG: u32 = 0x1e1e1e;

fn resolve(color: TermColor, is_fg: bool) -> Hsla {
    let rgb_to_hsla = |c: Rgb| rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32).into();
    match color {
        TermColor::Spec(c) => rgb_to_hsla(c),
        TermColor::Named(NamedColor::Foreground) => rgb(DEFAULT_FG).into(),
        TermColor::Named(NamedColor::Background) => rgb(DEFAULT_BG).into(),
        TermColor::Named(n) if (n as usize) < 16 => rgb_to_hsla(ansi(n as usize)),
        TermColor::Named(_) => rgb(if is_fg { DEFAULT_FG } else { DEFAULT_BG }).into(),
        TermColor::Indexed(i) => {
            let i = i as usize;
            if i < 16 {
                rgb_to_hsla(ansi(i))
            } else if i < 232 {
                let n = i - 16;
                let step = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                rgb_to_hsla(Rgb {
                    r: step(n / 36),
                    g: step((n / 6) % 6),
                    b: step(n % 6),
                })
            } else {
                let g = (8 + (i - 232) * 10) as u8;
                rgb_to_hsla(Rgb { r: g, g, b: g })
            }
        }
    }
}

struct TerminalElement {
    view: Entity<TerminalView>,
}

impl gpui::Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _state: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus_handle.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        let font_size = px(FONT_SIZE);
        let line_h = px(LINE_HEIGHT);
        let base_font: Font = font("Cascadia Mono");
        let font_id = window.text_system().resolve_font(&base_font);
        let cell_w = window
            .text_system()
            .advance(font_id, font_size, 'M')
            .map(|s| s.width)
            .unwrap_or(px(10.));

        let (term_arc, preedit) = {
            let v = self.view.read(cx);
            (v.term.clone(), v.preedit.clone())
        };
        let term = term_arc.lock();
        let content = term.renderable_content();
        let cursor_point = content.cursor.point;

        for indexed in content.display_iter {
            let cell = &*indexed;
            let col = indexed.point.column.0;
            let row = indexed.point.line.0;
            if row < 0 || cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let origin = point(
                bounds.left() + cell_w * col as f32,
                bounds.top() + line_h * row as f32,
            );
            let (mut fg, mut bg) = (resolve(cell.fg, true), resolve(cell.bg, false));
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                cell_w * 2.
            } else {
                cell_w
            };
            if bg != resolve(TermColor::Named(NamedColor::Background), false) {
                window.paint_quad(fill(Bounds::new(origin, size(width, line_h)), bg));
            }
            if cell.c != ' ' && !cell.flags.contains(Flags::HIDDEN) {
                let text: String = cell.c.to_string();
                let run = TextRun {
                    len: text.len(),
                    font: Font {
                        weight: if cell.flags.contains(Flags::BOLD) {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        },
                        style: FontStyle::Normal,
                        features: FontFeatures::default(),
                        ..base_font.clone()
                    },
                    color: fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(text.into(), font_size, &[run], None);
                let _ = line.paint(origin, line_h, gpui::TextAlign::Left, None, window, cx);
            }
        }

        // 커서
        let cur_origin = point(
            bounds.left() + cell_w * cursor_point.column.0 as f32,
            bounds.top() + line_h * cursor_point.line.0 as f32,
        );
        window.paint_quad(fill(
            Bounds::new(cur_origin, size(cell_w, line_h)),
            gpui::hsla(0., 0., 1., 0.5),
        ));

        // IME 조합 중인 글자: 커서 위치에 밑줄과 함께
        if !preedit.is_empty() {
            let text = preedit;
            let run = TextRun {
                len: text.len(),
                font: base_font,
                color: rgb(0xffffff).into(),
                background_color: Some(rgb(0x264f78).into()),
                underline: Some(gpui::UnderlineStyle {
                    color: Some(rgb(0xffffff).into()),
                    thickness: px(1.),
                    wavy: false,
                }),
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text.into(), font_size, &[run], None);
            let _ = line.paint(cur_origin, line_h, gpui::TextAlign::Left, None, window, cx);
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(DEFAULT_BG))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(TerminalElement { view: cx.entity() })
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1010.), px(680.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(TerminalView::new),
            )
            .unwrap();
        window
            .update(cx, |view, window, cx| {
                window.focus(&view.focus_handle(cx), cx);
                cx.activate(true);
            })
            .unwrap();
    });
}
