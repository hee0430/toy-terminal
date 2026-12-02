//! 터미널 한 개: alacritty_terminal로 해석하고 GPUI로 셀 격자를 그린다.
//! 로컬 셸(pty)과 SSH가 같은 화면을 쓴다. 접속 중 질문(호스트 키, 비밀번호)은 화면 안의 한 줄 입력으로 받는다.
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point as TPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as TermColor, NamedColor, Processor, Rgb, StdSyncHandler};
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, FontFeatures, FontStyle,
    FontWeight, GlobalElementId, Hsla, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ScrollEvent, Style, TextRun, UTF16Selection, Window,
    div, fill, font, point, prelude::*, px, relative, rgb, size,
};
use tokio::sync::oneshot;

use crate::ssh::{self, SshParams, UiMsg};

pub(crate) enum TerminalEvent {
    Exited,
}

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

#[derive(Clone, Copy, PartialEq)]
struct Dims {
    cols: usize,
    lines: usize,
}
impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// 그릴 때마다 갱신되는 화면 배치. 마우스 위치를 칸으로 바꾸는 데 쓴다.
#[derive(Clone, Copy)]
struct Metrics {
    origin: gpui::Point<Pixels>,
    cell_w: Pixels,
    dims: Dims,
}

/// 키 입력이 가는 곳
enum Transport {
    Local(EventLoopSender),
    Ssh(ssh::InputTx),
    /// 세션이 끝났다
    None,
}

/// 접속 중 사용자에게 묻는 한 줄 입력 (호스트 키 확인, 비밀번호 등)
struct Prompt {
    secret: bool,
    buf: String,
    reply: Option<oneshot::Sender<Option<String>>>,
}

pub(crate) struct TerminalView {
    pub(crate) title: String,
    focus_handle: FocusHandle,
    term: Arc<FairMutex<Term<Listener>>>,
    term_rx: Receiver<TermEvent>,
    transport: Transport,
    /// SSH 접속 작업이 보내는 메시지 (로컬 셸은 없음)
    ui_rx: Option<Receiver<UiMsg>>,
    /// 셸 밖에서 만든 출력(SSH 데이터, 안내 문구)을 터미널에 먹이는 해석기
    parser: Processor<StdSyncHandler>,
    prompt: Option<Prompt>,
    closed: bool,
    // IME 조합 중인 글자 (아직 셸로 보내지 않음)
    preedit: String,
    metrics: Option<Metrics>,
    selecting: bool,
    scroll_acc: f32,
    _poll: gpui::Task<()>,
}

impl TerminalView {
    fn build(
        title: String,
        term: Arc<FairMutex<Term<Listener>>>,
        term_rx: Receiver<TermEvent>,
        transport: Transport,
        ui_rx: Option<Receiver<UiMsg>>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 셸 출력이 오면 화면을 다시 그린다 (16ms 폴링)
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                if this.update(cx, |v, cx| v.pump(cx)).is_err() {
                    return;
                }
            }
        });
        Self {
            title,
            focus_handle: cx.focus_handle(),
            term,
            term_rx,
            transport,
            ui_rx,
            parser: Processor::new(),
            prompt: None,
            closed: false,
            preedit: String::new(),
            metrics: None,
            selecting: false,
            scroll_acc: 0.0,
            _poll: poll,
        }
    }

    fn new_term() -> (Arc<FairMutex<Term<Listener>>>, Listener, Receiver<TermEvent>) {
        let (tx, rx): (Sender<TermEvent>, Receiver<TermEvent>) = channel();
        let listener = Listener(tx);
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &Dims { cols: COLS, lines: LINES },
            listener.clone(),
        )));
        (term, listener, rx)
    }

    /// 이 PC의 셸을 연다.
    pub(crate) fn new_local(title: String, program: String, args: Vec<String>, cx: &mut Context<Self>) -> Self {
        let (term, listener, rx) = Self::new_term();
        let options = tty::Options {
            shell: Some(tty::Shell::new(program, args)),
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
        Self::build(title, term, rx, Transport::Local(pty_tx), None, cx)
    }

    /// SSH 서버에 접속한다. 접속은 비동기로 진행되고, 진행 상황과 질문이 이 화면에 나온다.
    pub(crate) fn new_ssh(title: String, mut params: SshParams, cx: &mut Context<Self>) -> Self {
        let (term, _listener, rx) = Self::new_term();
        params.cols = COLS as u16;
        params.rows = LINES as u16;
        let (ui_tx, ui_rx) = channel::<UiMsg>();
        let (input_tx, input_rx) = tokio::sync::mpsc::unbounded_channel();
        ssh::runtime().spawn(ssh::run(params, ui_tx, input_rx));
        Self::build(title, term, rx, Transport::Ssh(input_tx), Some(ui_rx), cx)
    }

    fn transport_write(&self, bytes: Vec<u8>) {
        match &self.transport {
            Transport::Local(tx) => {
                tx.send(Msg::Input(Cow::Owned(bytes))).ok();
            }
            Transport::Ssh(tx) => {
                tx.send(ssh::Input::Data(bytes)).ok();
            }
            Transport::None => {}
        }
    }

    fn transport_resize(&self, dims: Dims, cell_w: Pixels) {
        match &self.transport {
            Transport::Local(tx) => {
                tx.send(Msg::Resize(WindowSize {
                    num_lines: dims.lines as u16,
                    num_cols: dims.cols as u16,
                    cell_width: f32::from(cell_w) as u16,
                    cell_height: LINE_HEIGHT as u16,
                }))
                .ok();
            }
            Transport::Ssh(tx) => {
                tx.send(ssh::Input::Resize(dims.cols as u16, dims.lines as u16)).ok();
            }
            Transport::None => {}
        }
    }

    /// 터미널 밖에서 온 출력을 화면에 반영한다.
    fn feed(&mut self, bytes: &[u8]) {
        let mut term = self.term.lock();
        self.parser.advance(&mut *term, bytes);
    }

    /// 16ms마다 불린다: 터미널 이벤트와 접속 작업의 메시지를 처리한다.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;
        while let Ok(ev) = self.term_rx.try_recv() {
            match ev {
                TermEvent::Wakeup => dirty = true,
                TermEvent::PtyWrite(s) => self.transport_write(s.into_bytes()),
                TermEvent::Exit | TermEvent::ChildExit(_) if matches!(self.transport, Transport::Local(_)) => {
                    cx.emit(TerminalEvent::Exited);
                    return;
                }
                _ => {}
            }
        }
        let mut msgs = Vec::new();
        if let Some(rx) = &self.ui_rx {
            while let Ok(m) = rx.try_recv() {
                msgs.push(m);
            }
        }
        for m in msgs {
            dirty = true;
            match m {
                UiMsg::Output(bytes) => self.feed(&bytes),
                UiMsg::Ask { text, secret, reply } => {
                    self.feed(text.as_bytes());
                    self.prompt = Some(Prompt { secret, buf: String::new(), reply: Some(reply) });
                }
                UiMsg::Closed => {
                    self.transport = Transport::None;
                    self.closed = true;
                    self.feed("\r\n\x1b[33m[세션이 종료되었습니다. 아무 키나 누르면 탭이 닫힙니다]\x1b[0m\r\n".as_bytes());
                }
            }
        }
        if dirty {
            cx.notify();
        }
    }

    /// 한 줄 입력 중일 때의 키 처리: 글자는 모으고, Enter로 답하고, Ctrl+C로 취소한다.
    fn prompt_input(&mut self, bytes: &[u8]) {
        for ch in String::from_utf8_lossy(bytes).chars() {
            let Some(p) = self.prompt.as_mut() else { return };
            match ch {
                '\r' => {
                    let answer = std::mem::take(&mut p.buf);
                    if let Some(reply) = p.reply.take() {
                        let _ = reply.send(Some(answer));
                    }
                    self.prompt = None;
                    self.feed(b"\r\n");
                }
                '\x03' => {
                    if let Some(reply) = p.reply.take() {
                        let _ = reply.send(None);
                    }
                    self.prompt = None;
                    self.feed(b"^C\r\n");
                }
                '\x7f' | '\x08' => {
                    if p.buf.pop().is_some() {
                        self.feed(b"\x08 \x08");
                    }
                }
                c if !c.is_control() => {
                    p.buf.push(c);
                    let echo = if p.secret { '*' } else { c };
                    self.feed(echo.to_string().as_bytes());
                }
                _ => {}
            }
        }
    }

    fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if self.closed {
            cx.emit(TerminalEvent::Exited);
            return;
        }
        if self.prompt.is_some() {
            self.prompt_input(&bytes);
            cx.notify();
            return;
        }
        {
            let mut term = self.term.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        self.transport_write(bytes);
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.term.lock().selection_to_string();
        match text {
            Some(t) if !t.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(t));
                self.term.lock().selection = None;
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return;
        };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        if bracketed {
            self.send(format!("\x1b[200~{text}\x1b[201~").into_bytes(), cx);
        } else {
            self.send(text.into_bytes(), cx);
        }
    }

    /// 화면 좌표를 (격자 위치, 칸의 왼쪽/오른쪽)으로 바꾼다.
    fn cell_at(&self, pos: gpui::Point<Pixels>) -> Option<(TPoint, Side)> {
        let m = self.metrics?;
        let fx = f32::from(pos.x - m.origin.x) / f32::from(m.cell_w);
        let fy = f32::from(pos.y - m.origin.y) / LINE_HEIGHT;
        let col = (fx.floor().max(0.) as usize).min(m.dims.cols - 1);
        let row = (fy.floor().max(0.) as usize).min(m.dims.lines - 1);
        let side = if fx - fx.floor() < 0.5 { Side::Left } else { Side::Right };
        let offset = self.term.lock().grid().display_offset();
        Some((viewport_to_point(offset, TPoint::new(row, Column(col))), side))
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let Some((p, side)) = self.cell_at(ev.position) else {
            return;
        };
        let ty = match ev.click_count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.lock().selection = Some(Selection::new(ty, p, side));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        if let Some((p, side)) = self.cell_at(ev.position) {
            if let Some(sel) = self.term.lock().selection.as_mut() {
                sel.update(p, side);
            }
            cx.notify();
        }
    }

    fn mouse_up(&mut self, _ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.selecting = false;
        // 클릭만 하고 끌지 않았으면 빈 선택이므로 지운다
        let mut term = self.term.lock();
        if term.selection_to_string().is_none_or(|t| t.is_empty()) {
            term.selection = None;
        }
        cx.notify();
    }

    fn scroll(&mut self, ev: &ScrollEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let dy = f32::from(ev.delta.pixel_delta(px(LINE_HEIGHT)).y) / LINE_HEIGHT;
        self.scroll_acc += dy;
        let lines = self.scroll_acc.trunc() as i32;
        if lines != 0 {
            self.scroll_acc -= lines as f32;
            self.term.lock().scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    // 문자로 표현되지 않는 키(엔터, 화살표, Ctrl+글자 등)만 여기서 보낸다.
    // 일반 글자는 IME 핸들러(replace_text_in_range)로 들어온다.
    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        // 복사: Ctrl+Shift+C, 또는 선택이 있을 때 Ctrl+C. 붙여넣기: Ctrl+V, Ctrl+Shift+V
        if m.control && k.key == "c" {
            let has_selection = self.term.lock().selection.is_some();
            if (m.shift || has_selection) && (self.copy_selection(cx) || m.shift) {
                return;
            }
        }
        if m.control && k.key == "v" {
            self.paste(cx);
            return;
        }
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
            self.send(seq.to_vec(), cx);
            return;
        }
        if m.control && k.key.len() == 1 {
            let c = k.key.as_bytes()[0];
            if c.is_ascii_lowercase() {
                self.send(vec![c - b'a' + 1], cx);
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
            self.send(text.into_bytes(), cx);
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
        let cell_w = self.metrics.map_or(bounds.size.width / COLS as f32, |m| m.cell_w);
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

impl EventEmitter<TerminalEvent> for TerminalView {}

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
pub(crate) const DEFAULT_BG: u32 = 0x1e1e1e;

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

        // 창 크기에 맞춰 격자 크기를 다시 계산하고, 바뀌었으면 터미널과 셸에 알린다
        let dims = Dims {
            cols: ((f32::from(bounds.size.width) / f32::from(cell_w)).floor() as usize).max(2),
            lines: ((f32::from(bounds.size.height) / f32::from(line_h)).floor() as usize).max(1),
        };
        let metrics = Metrics { origin: bounds.origin, cell_w, dims };
        let (term_arc, preedit) = self.view.update(cx, |v, _| {
            let changed = v.metrics.is_none_or(|m| m.dims != dims);
            v.metrics = Some(metrics);
            if changed {
                v.term.lock().resize(dims);
                v.transport_resize(dims, cell_w);
            }
            (v.term.clone(), v.preedit.clone())
        });
        let term = term_arc.lock();
        let content = term.renderable_content();
        let cursor_point = content.cursor.point;
        let display_offset = content.display_offset as i32;
        let selection = content.selection;

        for indexed in content.display_iter {
            let cell = &*indexed;
            let col = indexed.point.column.0;
            let row = indexed.point.line.0 + display_offset;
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
            if selection.is_some_and(|s| s.contains(indexed.point)) {
                bg = rgb(0x264f78).into();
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
        if display_offset == 0 {
            window.paint_quad(fill(
                Bounds::new(cur_origin, size(cell_w, line_h)),
                gpui::hsla(0., 0., 1., 0.5),
            ));
        }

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
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(TerminalElement { view: cx.entity() })
    }
}

