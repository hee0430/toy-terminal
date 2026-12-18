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

use crate::buffer;
use crate::i18n::t;
use crate::highlight::{HighlightWord, find_matches};
use crate::text_field::{TextField, TextFieldEvent};
use crate::settings::{Look, Palette, hex_u32};
use crate::ssh::{self, SshParams, UiMsg};

/// 이벤트로 내보내는 한 번만 쓸 수 있는 답장 통로 (이벤트는 참조로 전달되므로 꺼내 쓰게 감싼다)
pub(crate) struct Reply<T>(Arc<std::sync::Mutex<Option<tokio::sync::oneshot::Sender<T>>>>);

impl<T> Reply<T> {
    fn new(tx: tokio::sync::oneshot::Sender<T>) -> Self {
        Reply(Arc::new(std::sync::Mutex::new(Some(tx))))
    }

    pub(crate) fn clone_handle(&self) -> Self {
        Reply(self.0.clone())
    }

    pub(crate) fn send(&self, v: T) {
        if let Some(tx) = self.0.lock().unwrap().take() {
            let _ = tx.send(v);
        }
    }
}

pub(crate) enum TerminalEvent {
    /// 줄바꿈이 든 붙여넣기: 확인을 받은 뒤 `paste_confirmed`로 보낸다
    ConfirmPaste(String),
    /// 보이지 않던 탭에 새 출력이 생겼다
    Unread,
    /// 검색줄이 새로 열렸다 (검색줄은 창에 하나라서 다른 칸의 것은 앱이 닫는다)
    SearchOpened,
    /// SSH 접속이 성공했다 / 실패했다 (탭이 화면에 붙기 전 접속 단계)
    SshConnected,
    SshFailed(String),
    /// 호스트 키를 어떻게 할지 묻는다
    HostKey { host_id: String, algorithm: String, fingerprint: String, old: Option<String>, reply: Reply<ssh::HostKeyAnswer> },
    /// 키 파일 암호를 묻는다
    KeyPass { name: String, reply: Reply<Option<String>> },
    /// Ctrl+휠: 글자 크기를 이만큼 바꾸자는 요청
    Zoom(i32),
    /// 셸이 알려 준 현재 폴더 (OSC 7)
    Cwd(String),
    /// 사용자가 친 입력 (동시 입력이 켜져 있을 때만, 같은 묶음의 다른 세션에 보내려고)
    Typed(Vec<u8>),
}

/// 붙여넣을 글에서 제어 문자를 지운다 (탭, 줄바꿈은 남긴다). 글 안의 ESC로 붙여넣기 감싸기를 빠져나가
/// 뒤의 글을 직접 친 것처럼 실행시키는 공격(pastejacking)을 막는다. C0/C1 제어 문자와 DEL을 모두 지운다.
pub(crate) fn sanitize_paste(text: &str) -> String {
    text.chars().filter(|c| !matches!(*c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}')).collect()
}

const COLS: usize = 100;
const LINES: usize = 30;

/// 마지막으로 그린 터미널의 칸 수 (새 탭이 이 크기로 열리게 한다. 아직 없으면 COLS x LINES)
static LAST_DIMS: std::sync::Mutex<Option<(usize, usize)>> = std::sync::Mutex::new(None);

fn initial_dims() -> (usize, usize) {
    LAST_DIMS.lock().ok().and_then(|d| *d).unwrap_or((COLS, LINES))
}
const DEFAULT_LINE_HEIGHT: f32 = 22.0;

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
    line_h: Pixels,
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

/// 검색줄 상태. 일치 위치는 (줄 번호, 시작 칸, 칸 수)
struct Search {
    field: Entity<TextField>,
    case_sensitive: bool,
    /// 일치마다 그 글자들의 (줄, 칸). 너비 때문에 꺾인 줄에 걸친 일치도 하나로 찾는다.
    matches: Vec<Vec<(i32, usize)>>,
    current: Option<usize>,
}

pub(crate) struct TerminalView {
    /// 이 탭을 연 프로필 (다시 연결할 때 쓴다)
    pub(crate) profile: Option<crate::profiles::Profile>,
    search: Option<Search>,
    /// 검색줄을 닫아도 남겨 두는 마지막 검색어와 대소문자 구분 (다시 열면 되살린다)
    last_search: (String, bool),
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
    /// SSH 프로필로 연 탭 (관리자 셸은 아니다)
    ssh_tab: bool,
    /// 탭 제목 아래에 보일 접속 호스트 (SSH 탭만)
    pub(crate) host: Option<String>,
    // IME 조합 중인 글자 (아직 셸로 보내지 않음)
    preedit: String,
    metrics: Option<Metrics>,
    selecting: bool,
    /// 드래그 중 마지막 마우스 위치와, 마지막으로 자동 스크롤한 시각 (창 밖으로 나가도 계속 스크롤하려고)
    drag_pos: Option<gpui::Point<Pixels>>,
    drag_tick: std::time::Instant,
    /// 스크롤바 막대 영역(그릴 때 갱신)과, 엄지를 끄는 중이면 엄지 위쪽에서 잡은 위치
    sb: Option<Bounds<Pixels>>,
    sb_drag: Option<f32>,
    /// 마우스 보고 중 눌린 버튼 (0 왼쪽, 2 오른쪽)과 마지막으로 보고한 칸
    mouse_btn: Option<u8>,
    mouse_last: Option<(usize, usize)>,
    scroll_acc: f32,
    _poll: gpui::Task<()>,
    /// 관리자 권한 셸 탭 (SSH와 같은 방식으로 입출력하지만 SSH는 아니다)
    pub(crate) admin: bool,
    /// SSH 접속 작업. 탭을 버리면(접속 취소 포함) 함께 멈춘다
    ssh_task: Option<tokio::task::JoinHandle<()>>,
    /// 화면에 보이는 탭인가, 보이지 않는 동안 새 출력이 있었나 (탭의 파란 점)
    pub(crate) visible: bool,
    pub(crate) unread: bool,
    /// SFTP 편집용 임시 폴더 이름과, 이 탭에서 시작한 편집 감시를 멈추는 깃발들
    pub(crate) edit_key: String,
    pub(crate) edit_cancels: Arc<std::sync::Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>>,
    /// 셸의 현재 폴더 알림을 읽는 중인 출력 해석기와 마지막 폴더
    osc7: crate::osc7::Osc7,
    cwd: Option<String>,
    /// 사용자가 입력하던 글자가 있다고 추정되는가 (위치 훅을 넣을 때 그 줄을 보존하려고)
    typed: bool,
    /// 위치 훅을 셸에 넣었는가 / 전체 화면 프로그램이 끝나면 넣을 예정인가
    hooked: bool,
    pending_hook: bool,
    /// 위치 훅을 넣은 직후: 셸이 되돌려 주는 글자(에코)를 화면에 그리지 않고 모아 둔다. 위치 알림이 오면 에코를 버리고,
    /// 오지 않아도 `HIDE_TIMEOUT`이 지나면 모은 출력을 그대로 보여 준다(출력이 사라지지 않게).
    hide: Option<(Vec<u8>, std::time::Instant)>,
    /// 동시 입력이 켜진 묶음의 한 칸인가 (앱이 정한다)
    pub(crate) bcast: bool,
}

/// bash(PROMPT_COMMAND)와 zsh(precmd)에서 프롬프트마다 OSC 7을 내보내게 하는 한 줄.
/// 앞의 공백은 bash 기록(HISTCONTROL=ignorespace)에 남지 않게 하기 위함.
/// 훅 에코를 기다리는 최대 시간. 셸이 bash/zsh가 아니어서 알림이 안 오는 경우에 대비한 안전장치.
const HIDE_TIMEOUT: Duration = Duration::from_millis(1500);

const CWD_HOOK: &str = " __toy_cwd(){ printf '\\033]7;file://%s%s\\a' \"$HOSTNAME\" \"$PWD\"; }; if [ -n \"$ZSH_VERSION\" ]; then precmd_functions+=(__toy_cwd); else PROMPT_COMMAND=\"__toy_cwd${PROMPT_COMMAND:+;$PROMPT_COMMAND}\"; fi; __toy_cwd\r";

/// 입력한 바이트로 "입력하던 글자가 있는가"를 갱신한다. Enter, Ctrl+C, Ctrl+U면 비었다고 보고,
/// 글자·Tab·위아래 화살표(기록 불러오기)면 있다고 본다. Backspace는 바꾸지 않는다.
fn track_typing(typed: bool, data: &[u8]) -> bool {
    if data.iter().any(|b| matches!(b, b'\r' | b'\n' | 0x03 | 0x15)) {
        false
    } else if data == b"\x7f" {
        typed
    } else if data == b"\x1b[A" || data == b"\x1b[B" || data == b"\t" || !data.starts_with(b"\x1b") {
        true
    } else {
        typed
    }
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
            profile: None,
            search: None,
            last_search: (String::new(), false),
            title,
            focus_handle: cx.focus_handle(),
            term,
            term_rx,
            transport,
            ui_rx,
            parser: Processor::new(),
            prompt: None,
            closed: false,
            ssh_tab: false,
            host: None,
            preedit: String::new(),
            metrics: None,
            selecting: false,
            drag_pos: None,
            drag_tick: std::time::Instant::now(),
            sb: None,
            sb_drag: None,
            mouse_btn: None,
            mouse_last: None,
            scroll_acc: 0.0,
            _poll: poll,
            admin: false,
            ssh_task: None,
            visible: true,
            unread: false,
            edit_key: format!("t{}", crate::profiles::new_id().replace(|c: char| !c.is_ascii_alphanumeric(), "")),
            edit_cancels: Arc::new(std::sync::Mutex::new(Vec::new())),
            osc7: Default::default(),
            cwd: None,
            typed: false,
            hooked: false,
            pending_hook: false,
            hide: None,
            bcast: false,
        }
    }

    /// 설정에서 스크롤백을 바꿨을 때 열린 탭에도 적용한다
    pub(crate) fn set_scrollback(&mut self, n: usize) {
        self.term.lock().set_options(Config { scrolling_history: n, ..Config::default() });
    }

    fn new_term(scrollback: usize) -> (Arc<FairMutex<Term<Listener>>>, Listener, Receiver<TermEvent>) {
        let (tx, rx): (Sender<TermEvent>, Receiver<TermEvent>) = channel();
        let listener = Listener(tx);
        let term = Arc::new(FairMutex::new(Term::new(
            Config { scrolling_history: scrollback, ..Config::default() },
            &{ let (cols, lines) = initial_dims(); Dims { cols, lines } },
            listener.clone(),
        )));
        (term, listener, rx)
    }

    /// 이 PC의 셸을 연다.
    /// 셸을 띄우지 못했을 때 자리만 채우는 빈 화면 (바로 버려진다)
    pub(crate) fn placeholder(cx: &mut Context<Self>) -> Self {
        let (term, _listener, rx) = Self::new_term(1000);
        Self::build(String::new(), term, rx, Transport::None, None, cx)
    }

    /// 셸을 띄우지 못하면(프로그램이 없는 등) 오류 문구를 돌려준다. 이 경우 화면은 탭으로 쓰지 않고 버린다.
    pub(crate) fn new_local(title: String, program: String, args: Vec<String>, cx: &mut Context<Self>) -> Result<Self, String> {
        let (term, listener, rx) = Self::new_term(cx.global::<Look>().settings.scrollback as usize);
        let options = tty::Options {
            shell: Some(tty::Shell::new(program.clone(), args)),
            // 시작 폴더는 사용자 홈 (기존 앱과 같다)
            working_directory: std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from),
            // 앱을 켠 뒤 바꾼 환경변수도 새 세션에 들어오게 한다
            env: crate::freshenv::current(),
            ..Default::default()
        };
        let window_size = WindowSize {
            num_lines: initial_dims().1 as u16,
            num_cols: initial_dims().0 as u16,
            cell_width: 10,
            cell_height: DEFAULT_LINE_HEIGHT as u16,
        };
        let pty = tty::new(&options, window_size, 0).map_err(|e| format!("'{program}' 실행 실패: {e}"))?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false).map_err(|e| format!("'{program}' 실행 실패: {e}"))?;
        let pty_tx = event_loop.channel();
        let _io = event_loop.spawn();
        Ok(Self::build(title, term, rx, Transport::Local(pty_tx), None, cx))
    }

    /// SSH 서버에 접속한다. 접속은 비동기로 진행되고, 진행 상황과 질문이 이 화면에 나온다.
    pub(crate) fn new_ssh(title: String, mut params: SshParams, cx: &mut Context<Self>) -> Self {
        let (term, _listener, rx) = Self::new_term(cx.global::<Look>().settings.scrollback as usize);
        (params.cols, params.rows) = (initial_dims().0 as u16, initial_dims().1 as u16);
        let (ui_tx, ui_rx) = channel::<UiMsg>();
        let (input_tx, input_rx) = tokio::sync::mpsc::unbounded_channel();
        let host = params.host.clone();
        let task = ssh::runtime().spawn(ssh::run(params, ui_tx, input_rx));
        let mut view = Self::build(title, term, rx, Transport::Ssh(input_tx), Some(ui_rx), cx);
        view.ssh_task = Some(task);
        view.ssh_tab = true;
        view.host = Some(host);
        view
    }

    /// 관리자 권한으로 로컬 셸을 연다 (UAC 승인 뒤 승격된 도우미가 붙으면 접속 성공으로 알린다).
    pub(crate) fn new_admin(title: String, shell: String, cx: &mut Context<Self>) -> Self {
        let (term, _listener, rx) = Self::new_term(cx.global::<Look>().settings.scrollback as usize);
        let (ui_tx, ui_rx) = channel::<UiMsg>();
        let (input_tx, input_rx) = tokio::sync::mpsc::unbounded_channel();
        let task = ssh::runtime().spawn(crate::admin::run(shell, initial_dims().0 as u16, initial_dims().1 as u16, ui_tx, input_rx));
        let mut view = Self::build(title, term, rx, Transport::Ssh(input_tx), Some(ui_rx), cx);
        view.ssh_task = Some(task);
        view.admin = true;
        view
    }

    /// SSH 탭이면 이 접속 위에 SFTP 채널을 열어 달라고 요청하고 결과를 기다리는 쪽을 돌려준다.
    pub fn is_ssh(&self) -> bool {
        // 끊긴 뒤에도 SSH 탭이다 (SFTP 탭이 사라지지 않고 오류를 보여 준다)
        self.ssh_tab
    }

    pub fn request_sftp(&self) -> Option<tokio::sync::oneshot::Receiver<Result<std::sync::Arc<russh_sftp::client::SftpSession>, String>>> {
        let Transport::Ssh(tx) = &self.transport else { return None };
        let (reply, rx) = tokio::sync::oneshot::channel();
        tx.send(ssh::Input::Sftp(reply)).ok()?;
        Some(rx)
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

    fn transport_resize(&self, dims: Dims, cell_w: Pixels, line_h: Pixels) {
        match &self.transport {
            Transport::Local(tx) => {
                tx.send(Msg::Resize(WindowSize {
                    num_lines: dims.lines as u16,
                    num_cols: dims.cols as u16,
                    cell_width: f32::from(cell_w) as u16,
                    cell_height: f32::from(line_h) as u16,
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

    /// 셸에서 온 출력을 화면에 반영하고 위치 알림을 찾는다.
    fn handle_output(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.feed(bytes);
        for path in self.osc7.push(bytes) {
            // 프롬프트마다 오므로 바뀔 때만 알린다
            if self.cwd.as_deref() != Some(path.as_str()) {
                self.cwd = Some(path.clone());
                cx.emit(TerminalEvent::Cwd(path));
            }
        }
    }

    /// 출력 한 조각. 훅 에코를 숨기는 중이면 모아 두다가, 첫 위치 알림이 오면 그 앞(훅 에코와 줄바꿈)은 버리고
    /// 프롬프트 줄을 지운 뒤 나머지를 보여 준다. 새 프롬프트가 그 줄을 대신 그린다.
    fn output(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Some((buf, _)) = self.hide.as_mut() else {
            return self.handle_output(&bytes, cx);
        };
        buf.extend_from_slice(&bytes);
        if let Some(at) = crate::osc7::first_start(buf) {
            let rest = buf[at..].to_vec();
            self.hide = None;
            self.feed(b"\r\x1b[2K");
            self.handle_output(&rest, cx);
        }
    }

    /// 16ms마다 불린다: 터미널 이벤트와 접속 작업의 메시지를 처리한다.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;
        while let Ok(ev) = self.term_rx.try_recv() {
            match ev {
                TermEvent::Wakeup => dirty = true,
                TermEvent::PtyWrite(s) => self.transport_write(s.into_bytes()),
                TermEvent::Exit | TermEvent::ChildExit(_) if matches!(self.transport, Transport::Local(_)) => {
                    self.transport = Transport::None;
                    self.closed = true;
                    self.feed(format!("\r\n\x1b[90m{}\x1b[0m\r\n", crate::i18n::t("term.ended")).as_bytes());
                    dirty = true;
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
                UiMsg::Output(bytes) => self.output(bytes, cx),
                UiMsg::Ask { text, secret, reply } => {
                    self.feed(text.as_bytes());
                    self.prompt = Some(Prompt { secret, buf: String::new(), reply: Some(reply) });
                }
                UiMsg::Connected => cx.emit(TerminalEvent::SshConnected),
                UiMsg::Failed(e) => {
                    self.transport = Transport::None;
                    self.closed = true;
                    cx.emit(TerminalEvent::SshFailed(e));
                }
                UiMsg::HostKey { host_id, algorithm, fingerprint, old, reply } => cx.emit(TerminalEvent::HostKey { host_id, algorithm, fingerprint, old, reply: Reply::new(reply) }),
                UiMsg::KeyPass { name, reply } => cx.emit(TerminalEvent::KeyPass { name, reply: Reply::new(reply) }),
                UiMsg::Closed => {
                    self.transport = Transport::None;
                    self.closed = true;
                    self.feed(format!("\r\n\x1b[90m{}\x1b[0m\r\n", crate::i18n::t("term.ended")).as_bytes());
                }
            }
        }
        if self.hide.as_ref().is_some_and(|(_, since)| since.elapsed() > HIDE_TIMEOUT) {
            if let Some((buf, _)) = self.hide.take() {
                self.handle_output(&buf, cx);
                dirty = true;
            }
        }
        if self.drag_autoscroll(cx) {
            dirty = true;
        }
        if self.pending_hook && !self.in_alt_screen() {
            self.inject_hook();
        }
        if dirty && self.search.as_ref().is_some_and(|s| !s.field.read(cx).text().is_empty()) {
            // 새 출력으로 줄 번호가 밀려도 일치 위치가 글자를 따라가게 다시 찾는다
            self.refresh_matches(false, cx);
        }
        if dirty {
            if !self.visible && !self.unread {
                self.unread = true;
                cx.emit(TerminalEvent::Unread);
            }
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
            // 끝난 칸에서 친 입력도 동시 입력이면 같은 묶음의 살아 있는 칸에는 보낸다 (기존과 같다)
            if self.bcast {
                cx.emit(TerminalEvent::Typed(bytes));
            }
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
        self.typed = track_typing(self.typed, &bytes);
        if self.bcast {
            cx.emit(TerminalEvent::Typed(bytes.clone()));
        }
        self.transport_write(bytes);
    }

    /// 같은 묶음의 다른 칸에서 온 동시 입력. 끝난 세션이나 한 줄 입력 중인 칸에는 보내지 않는다.
    pub fn write_broadcast(&mut self, bytes: Vec<u8>) {
        if !self.closed && self.prompt.is_none() {
            self.transport_write(bytes);
        }
    }

    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    pub fn in_alt_screen(&self) -> bool {
        self.term.lock().mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn hooked(&self) -> bool {
        self.hooked
    }

    pub fn pending_hook(&self) -> bool {
        self.pending_hook
    }

    /// 전체 화면 프로그램이 끝난 뒤에 위치 훅을 넣도록 미루거나(true) 취소한다(false)
    pub fn set_pending_hook(&mut self, on: bool) {
        self.pending_hook = on;
    }

    /// 위치 훅을 셸에 입력한다. 입력하던 줄이 있으면 Ctrl+U로 잘라 두었다가 Ctrl+Y로 되붙여 보존한다.
    pub fn inject_hook(&mut self) {
        self.hooked = true;
        self.pending_hook = false;
        self.hide = Some((Vec::new(), std::time::Instant::now()));
        let data = if self.typed { format!("\x15{CWD_HOOK}\x19") } else { CWD_HOOK.to_string() };
        self.transport_write(data.into_bytes());
    }

    /// 세션이 끝났는가
    pub fn is_dead(&self) -> bool {
        self.closed
    }

    /// 버퍼 전체(스크롤백 포함)를 텍스트로
    pub fn export_lines(&self) -> Vec<String> {
        buffer::lines(&*self.term.lock())
    }

    // ---------- 검색 ----------

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let field = cx.new(|cx| TextField::new(&t("term.searchPh"), false, cx));
            cx.subscribe(&field, |this, _, ev: &TextFieldEvent, cx| match ev {
                // 입력이 바뀌면 다시 찾아 가장 아래(최근) 일치로, Enter는 다음(아래), Shift+Enter는 이전(위) 일치로
                TextFieldEvent::Changed => this.recompute_search(true, cx),
                TextFieldEvent::Enter => this.step_search(1, cx),
                TextFieldEvent::EnterBack => this.step_search(-1, cx),
                TextFieldEvent::Blur => {}
            })
            .detach();
            let (query, case_sensitive) = self.last_search.clone();
            field.update(cx, |f, cx| {
                f.set_text(&query, cx);
                f.select_all_text(cx);
            });
            self.search = Some(Search { field, case_sensitive, matches: Vec::new(), current: None });
            if !query.is_empty() {
                self.recompute_search(true, cx);
            }
            cx.emit(TerminalEvent::SearchOpened);
        }
        if let Some(s) = &self.search {
            window.focus(&s.field.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_search(cx);
        window.focus(&self.focus_handle, cx);
    }

    /// 검색줄을 닫는다 (검색어는 남겨 둔다). 탭을 옮길 때도 이걸로 닫는다.
    pub(crate) fn dismiss_search(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.search.take() {
            self.last_search = (s.field.read(cx).text().to_string(), s.case_sensitive);
            cx.notify();
        }
    }

    fn recompute_search(&mut self, jump_to_last: bool, cx: &mut Context<Self>) {
        self.refresh_matches(jump_to_last, cx);
        self.scroll_to_current();
        cx.notify();
    }

    /// 일치 목록만 다시 만든다 (스크롤하지 않는다). 새 출력이 와서 줄 번호가 밀렸을 때도 쓴다.
    fn refresh_matches(&mut self, jump_to_last: bool, cx: &mut Context<Self>) {
        let Some(s) = &self.search else { return };
        let query = s.field.read(cx).text().to_string();
        let word = HighlightWord { text: query.clone(), color: String::new(), bg: String::new(), case_sensitive: s.case_sensitive };
        let mut found = Vec::new();
        if !query.is_empty() {
            let rows = buffer::rows(&*self.term.lock());
            let mut i = 0;
            while i < rows.len() {
                // 꺾여서 이어지는 줄은 한 줄로 이어 붙여서 찾는다
                let mut cells: Vec<(i32, usize, char)> = Vec::new();
                loop {
                    let r = &rows[i];
                    cells.extend(r.cells.iter().map(|(c, ch)| (r.line, *c, *ch)));
                    i += 1;
                    if !r.wrapped || i >= rows.len() {
                        break;
                    }
                }
                let text: String = cells.iter().map(|c| c.2).collect();
                for m in find_matches(&text, std::slice::from_ref(&word)) {
                    found.push(cells[m.start..m.start + m.len].iter().map(|c| (c.0, c.1)).collect());
                }
            }
        }
        let keep = if jump_to_last { None } else { s.current.filter(|i| *i < found.len()) };
        let cur = keep.or(found.len().checked_sub(1));
        if let Some(s) = self.search.as_mut() {
            s.matches = found;
            s.current = cur;
        }
    }

    /// delta=1은 아래(최근), -1은 위(이전)쪽 일치. 끝에서는 반대쪽 끝으로 돈다.
    fn step_search(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.recompute_search(false, cx);
        let Some(s) = self.search.as_mut() else { return };
        let n = s.matches.len() as i32;
        if n == 0 {
            return;
        }
        let cur = s.current.map_or(if delta > 0 { -1 } else { n }, |c| c as i32);
        s.current = Some((cur + delta).rem_euclid(n) as usize);
        self.scroll_to_current();
        cx.notify();
    }

    /// 현재 일치가 화면 가운데쯤 오도록 스크롤한다.
    fn scroll_to_current(&mut self) {
        let Some(&(line, _)) = self.search.as_ref().and_then(|s| s.current.and_then(|i| s.matches.get(i))).and_then(|m| m.first()) else { return };
        let screen = self.metrics.map_or(LINES, |m| m.dims.lines) as i32;
        let mut term = self.term.lock();
        let offset = term.grid().display_offset() as i32;
        // 이미 보이는 줄이면 그대로 둔다
        if line >= -offset && line < -offset + screen {
            return;
        }
        term.scroll_display(Scroll::Bottom);
        term.scroll_display(Scroll::Delta((screen / 2 - line).max(0)));
    }

    /// 화면에 보이는 일치 칸 → 현재 일치인가
    fn search_cells(&self, display_offset: i32, lines: usize) -> std::collections::HashMap<(i32, usize), bool> {
        let mut out = std::collections::HashMap::new();
        let Some(s) = &self.search else { return out };
        for (i, m) in s.matches.iter().enumerate() {
            for (line, col) in m {
                if *line >= -display_offset && *line < -display_offset + lines as i32 {
                    out.insert((*line, *col), s.current == Some(i));
                }
            }
        }
        out
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return;
        };
        self.paste_text(&text, cx);
    }

    /// 글을 셸에 붙여넣는다 (클립보드 붙여넣기와 스니펫이 같이 쓴다). 줄바꿈이 있으면 앱이 먼저 확인한다.
    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = sanitize_paste(text);
        if text.is_empty() {
            return;
        }
        // 줄바꿈이 있으면 줄마다 명령이 실행될 수 있으므로 앱이 먼저 확인한다
        if text.contains(['\r', '\n']) {
            cx.emit(TerminalEvent::ConfirmPaste(text));
        } else {
            self.paste_confirmed(&text, cx);
        }
    }

    /// 확인을 마친(또는 한 줄짜리) 글을 셸로 보낸다.
    pub fn paste_confirmed(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        self.term.lock().selection = None;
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
        let fy = f32::from(pos.y - m.origin.y) / f32::from(m.line_h);
        let col = (fx.floor().max(0.) as usize).min(m.dims.cols - 1);
        let row = (fy.floor().max(0.) as usize).min(m.dims.lines - 1);
        let side = if fx - fx.floor() < 0.5 { Side::Left } else { Side::Right };
        let offset = self.term.lock().grid().display_offset();
        Some((viewport_to_point(offset, TPoint::new(row, Column(col))), side))
    }

    /// 프로그램(vim, tmux 등)이 마우스를 켰고 Shift를 누르지 않았으면 마우스는 프로그램 것이다.
    fn mouse_reporting(&self, shift: bool) -> bool {
        !shift && self.term.lock().mode().intersects(TermMode::MOUSE_MODE)
    }

    /// 화면 좌표의 보이는 칸 (열, 행), 0부터
    fn viewport_cell(&self, pos: gpui::Point<Pixels>) -> Option<(usize, usize)> {
        let m = self.metrics?;
        let fx = f32::from(pos.x - m.origin.x) / f32::from(m.cell_w);
        let fy = f32::from(pos.y - m.origin.y) / f32::from(m.line_h);
        Some(((fx.floor().max(0.) as usize).min(m.dims.cols - 1), (fy.floor().max(0.) as usize).min(m.dims.lines - 1)))
    }

    /// 마우스 사건을 프로그램에 알린다. `code`는 버튼 번호에 움직임(+32)·휠(+64)·보조키 비트를 더한 값.
    fn report_mouse(&mut self, code: u8, cell: (usize, usize), release: bool, cx: &mut Context<Self>) {
        let sgr = self.term.lock().mode().contains(TermMode::SGR_MOUSE);
        self.send(mouse_bytes(code, cell, release, sgr), cx);
    }

    /// 스크롤바 위를 눌렀으면 처리하고 true. 위·아래 화살표는 3줄, 엄지 위·아래 빈 곳은 한 화면, 엄지는 끌기.
    fn sb_mouse_down(&mut self, pos: gpui::Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(tr) = self.sb else { return false };
        if !tr.contains(&pos) {
            return false;
        }
        let y = f32::from(pos.y - tr.origin.y);
        let h = f32::from(tr.size.height);
        let (history, screen, offset) = {
            let t = self.term.lock();
            (t.history_size(), t.screen_lines(), t.grid().display_offset())
        };
        if y < SB_W {
            self.term.lock().scroll_display(Scroll::Delta(3));
        } else if y > h - SB_W {
            self.term.lock().scroll_display(Scroll::Delta(-3));
        } else if history > 0 {
            let (top, th) = sb_thumb(h, screen, history, offset);
            if y >= top && y < top + th {
                self.sb_drag = Some(y - top);
            } else if y < top {
                self.term.lock().scroll_display(Scroll::Delta(screen as i32));
            } else {
                self.term.lock().scroll_display(Scroll::Delta(-(screen as i32)));
            }
        }
        cx.notify();
        true
    }

    /// 엄지를 끄는 중 마우스의 세로 위치로 스크롤 위치를 옮긴다
    fn sb_drag_move(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let (Some(grab), Some(tr)) = (self.sb_drag, self.sb) else { return };
        let h = f32::from(tr.size.height);
        let (history, screen, offset) = {
            let t = self.term.lock();
            (t.history_size(), t.screen_lines(), t.grid().display_offset())
        };
        if history == 0 {
            return;
        }
        let (_, th) = sb_thumb(h, screen, history, offset);
        let room = (h - 2.0 * SB_W - th).max(1.0);
        let frac = ((f32::from(y - tr.origin.y) - grab - SB_W) / room).clamp(0.0, 1.0);
        let want = ((1.0 - frac) * history as f32).round() as i32;
        self.term.lock().scroll_display(Scroll::Delta(want - offset as i32));
        cx.notify();
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.sb_mouse_down(ev.position, cx) {
            return;
        }
        if self.mouse_reporting(ev.modifiers.shift) {
            if let Some(cell) = self.viewport_cell(ev.position) {
                self.mouse_btn = Some(0);
                self.mouse_last = Some(cell);
                self.report_mouse(mouse_mods(0, &ev.modifiers), cell, false, cx);
            }
            return;
        }
        let Some((p, side)) = self.cell_at(ev.position) else {
            return;
        };
        // Shift+클릭: 있던 선택의 끝을 여기로 늘린다
        if ev.modifiers.shift && ev.click_count == 1 {
            let mut term = self.term.lock();
            if let Some(sel) = term.selection.as_mut() {
                sel.update(p, side);
                drop(term);
                self.selecting = true;
                cx.notify();
                return;
            }
        }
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
        if self.mouse_btn.is_some() || self.mouse_reporting(ev.modifiers.shift) {
            let mode = *self.term.lock().mode();
            let drag = self.mouse_btn.is_some() && mode.contains(TermMode::MOUSE_DRAG);
            let any = mode.contains(TermMode::MOUSE_MOTION);
            if drag || any {
                if let Some(cell) = self.viewport_cell(ev.position) {
                    if self.mouse_last != Some(cell) {
                        self.mouse_last = Some(cell);
                        let btn = self.mouse_btn.unwrap_or(3);
                        self.report_mouse(mouse_mods(btn + 32, &ev.modifiers), cell, false, cx);
                    }
                }
            }
            return;
        }
        if !self.selecting {
            return;
        }
        self.drag_pos = Some(ev.position);
        if let Some((p, side)) = self.cell_at(ev.position) {
            if let Some(sel) = self.term.lock().selection.as_mut() {
                sel.update(p, side);
            }
            cx.notify();
        }
    }

    fn mouse_up(&mut self, ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.sb_drag.take().is_some() {
            cx.notify();
            return;
        }
        if let Some(btn) = self.mouse_btn.take() {
            if let Some(cell) = self.viewport_cell(ev.position) {
                self.report_mouse(mouse_mods(btn, &ev.modifiers), cell, true, cx);
            }
            return;
        }
        self.selecting = false;
        self.drag_pos = None;
        // 클릭만 하고 끌지 않았으면 빈 선택이므로 지운다
        let mut term = self.term.lock();
        match term.selection_to_string() {
            Some(t) if !t.is_empty() => {
                // 기존처럼 선택이 멈추고 200ms 뒤에 복사한다 (그 사이 선택이 풀리면 복사하지 않는다)
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    this.update(cx, |v, cx| {
                        if let Some(t) = v.term.lock().selection_to_string().filter(|t| !t.is_empty()) {
                            cx.write_to_clipboard(ClipboardItem::new_string(t));
                        }
                    })
                    .ok();
                })
                .detach();
            }
            _ => term.selection = None,
        }
        cx.notify();
    }

    /// 드래그 중 마우스가 터미널 밖에 있을 때의 이동 (선택 끝을 가장자리 칸으로)
    fn drag_move(&mut self, pos: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        self.drag_pos = Some(pos);
        if let Some((p, side)) = self.cell_at(pos) {
            if let Some(sel) = self.term.lock().selection.as_mut() {
                sel.update(p, side);
            }
            cx.notify();
        }
    }

    /// 드래그 중 마우스가 위·아래로 벗어나 있으면 50ms마다 버퍼를 스크롤한다 (xterm.js와 같은 속도 식).
    fn drag_autoscroll(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(pos), Some(m)) = (self.drag_pos, self.metrics) else { return false };
        if !self.selecting || self.drag_tick.elapsed() < Duration::from_millis(50) {
            return false;
        }
        let height = f32::from(m.line_h) * m.dims.lines as f32;
        let mut offset = f32::from(pos.y - m.origin.y);
        if (0.0..=height).contains(&offset) {
            return false;
        }
        if offset > 0.0 {
            offset -= height;
        }
        let offset = offset.clamp(-50.0, 50.0) / 50.0;
        let amount = offset.signum() as i32 + (offset * 14.0).round() as i32;
        self.drag_tick = std::time::Instant::now();
        {
            let mut term = self.term.lock();
            // 위로 벗어나면 과거 쪽으로, 아래로 벗어나면 최근 쪽으로
            term.scroll_display(Scroll::Delta(-amount));
        }
        self.drag_move(pos, cx);
        true
    }

    /// 우클릭: 선택이 있으면 복사해 두고 선택을 풀고, 바로 붙여넣는다.
    fn right_click(&mut self, ev: &MouseDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.mouse_reporting(ev.modifiers.shift) {
            if let Some(cell) = self.viewport_cell(ev.position) {
                self.report_mouse(mouse_mods(2, &ev.modifiers), cell, false, cx);
                self.report_mouse(mouse_mods(2, &ev.modifiers), cell, true, cx);
            }
            return;
        }
        let selected = self.term.lock().selection_to_string().filter(|t| !t.is_empty());
        if let Some(t) = selected {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
            self.term.lock().selection = None;
        }
        self.paste(cx);
        cx.notify();
    }

    fn scroll(&mut self, ev: &ScrollEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let line_h = self.metrics.map_or(DEFAULT_LINE_HEIGHT, |m| f32::from(m.line_h));
        // 기존(웹뷰)은 휠 한 칸(윈도우 기본 3줄)을 100px로 보고 칸 높이로 나눈다. Alt를 누르면 5배(xterm 기본)
        let px_y = match ev.delta {
            gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
            gpui::ScrollDelta::Lines(l) => l.y * 100.0 / 3.0,
        };
        let dy = px_y / line_h * if ev.modifiers.alt { 5.0 } else { 1.0 };
        if ev.modifiers.control {
            // Ctrl+휠: 글자 크기 (위로 돌리면 키운다)
            if dy != 0.0 {
                cx.emit(TerminalEvent::Zoom(if dy > 0.0 { 1 } else { -1 }));
            }
            return;
        }
        self.scroll_acc += dy;
        let lines = self.scroll_acc.trunc() as i32;
        if lines != 0 {
            self.scroll_acc -= lines as f32;
            let mode = *self.term.lock().mode();
            if self.mouse_reporting(ev.modifiers.shift) {
                // 프로그램이 마우스를 켰으면 휠은 프로그램에: 64 위, 65 아래
                if let Some(cell) = self.viewport_cell(ev.position) {
                    for _ in 0..lines.unsigned_abs() {
                        self.report_mouse(mouse_mods(if lines > 0 { 64 } else { 65 }, &ev.modifiers), cell, false, cx);
                    }
                }
            } else if mode.contains(TermMode::ALT_SCREEN) {
                // vim, less 같은 전체 화면 프로그램: 휠을 방향키로
                let up = lines > 0;
                let seq = match (up, mode.contains(TermMode::APP_CURSOR)) {
                    (true, true) => "OA",
                    (true, false) => "[A",
                    (false, true) => "OB",
                    (false, false) => "[B",
                };
                self.send(seq.repeat(lines.unsigned_abs() as usize).into_bytes(), cx);
            } else {
                self.term.lock().scroll_display(Scroll::Delta(lines));
                cx.notify();
            }
        }
    }

    // 문자로 표현되지 않는 키(엔터, 화살표, Ctrl+글자 등)만 여기서 보낸다.
    // 일반 글자는 IME 핸들러(replace_text_in_range)로 들어온다.
    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.control && !m.shift && !m.alt && k.key == "f" {
            return self.open_search(window, cx);
        }
        // 검색 입력칸에 포커스가 있으면 키는 그쪽 것이다 (셸로 보내지 않는다). Esc로 닫는다.
        if let Some(s) = &self.search {
            if s.field.focus_handle(cx).is_focused(window) {
                if k.key == "escape" {
                    self.close_search(window, cx);
                }
                return;
            }
        }
        // 붙여넣기 단축키는 없다 (우클릭으로 붙여넣는다). Ctrl+V는 셸의 리터럴 입력(^V)이라 그대로 보낸다.
        // Shift+PageUp/Down: 버퍼를 스크롤
        if m.shift && !m.control && !m.alt && (k.key == "pageup" || k.key == "pagedown") {
            let s = if k.key == "pageup" { Scroll::PageUp } else { Scroll::PageDown };
            self.term.lock().scroll_display(s);
            cx.notify();
            return;
        }
        let app_cursor = self.term.lock().mode().contains(TermMode::APP_CURSOR);
        let mods = KeyMods { shift: m.shift, alt: m.alt, ctrl: m.control };
        if let Some(bytes) = key_bytes(&k.key, k.key_char.as_deref(), mods, app_cursor) {
            self.send(bytes, cx);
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
        let line_h = self.metrics.map_or(px(DEFAULT_LINE_HEIGHT), |m| m.line_h);
        Some(Bounds::new(
            point(
                bounds.left() + cell_w * cur.column.0 as f32,
                bounds.top() + line_h * cur.line.0 as f32,
            ),
            size(cell_w, line_h),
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

impl Drop for TerminalView {
    fn drop(&mut self) {
        // 탭이 닫히면 이 탭의 파일 편집 감시를 멈추고 임시 파일을 지운다
        if let Some(t) = &self.ssh_task {
            t.abort();
        }
        for c in self.edit_cancels.lock().unwrap().iter() {
            c.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        crate::edit::remove_tab_dir(&self.edit_key);
    }
}



impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn resolve(color: TermColor, is_fg: bool, pal: &Palette) -> Hsla {
    let hs = |v: u32| -> Hsla { rgb(v).into() };
    let rgb_u32 = |c: Rgb| ((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32;
    match color {
        TermColor::Spec(c) => hs(rgb_u32(c)),
        TermColor::Named(NamedColor::Foreground) => hs(pal.fg),
        TermColor::Named(NamedColor::Background) => hs(pal.bg),
        TermColor::Named(n) if (n as usize) < 16 => hs(pal.ansi[n as usize]),
        TermColor::Named(_) => hs(if is_fg { pal.fg } else { pal.bg }),
        TermColor::Indexed(i) => {
            let i = i as usize;
            if i < 16 {
                hs(pal.ansi[i])
            } else if i < 232 {
                let n = i - 16;
                let step = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                hs(rgb_u32(Rgb { r: step(n / 36), g: step((n / 6) % 6), b: step(n % 6) }))
            } else {
                let g = (8 + (i - 232) * 10) as u8;
                hs(rgb_u32(Rgb { r: g, g, b: g }))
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
        // 오른쪽 SB_W는 스크롤바 자리 (기존 앱의 xterm 스크롤바처럼 늘 보이고, 그만큼 칸 수가 줄어든다)
        let full = bounds;
        let bounds = Bounds::new(full.origin, size((full.size.width - px(SB_W)).max(px(1.)), full.size.height));
        let focus = self.view.read(cx).focus_handle.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        let (family, size_pt, palette, highlight) = {
            let look = cx.global::<Look>();
            (look.settings.font_family.clone(), look.settings.font_size as f32, look.palette.clone(), look.settings.highlight.clone())
        };
        let font_size = px(size_pt);
        let base_font: Font = font(if family.is_empty() { "JetBrains Mono".to_string() } else { family });
        let font_id = window.text_system().resolve_font(&base_font);
        // 줄 높이: xterm처럼 글꼴의 글자 높이(위+아래)를 화면 점 단위로 올림한다
        let scale = window.scale_factor();
        let glyph_h = f32::from(window.text_system().ascent(font_id, font_size)) + f32::from(window.text_system().descent(font_id, font_size)).abs();
        let line_h = px((glyph_h * scale).ceil() / scale);
        let cell_w = window
            .text_system()
            .advance(font_id, font_size, 'M')
            .map(|s| s.width)
            .unwrap_or(px(10.));
        // 칸 너비를 화면 점 단위 정수로 맞춘다 (소수면 칸마다 배경 사각형의 경계가 화면 점 사이에 걸려 선택 영역에 세로줄이 생긴다)
        let cell_w = px(((f32::from(cell_w) * scale).round().max(1.)) / scale);

        // 창 크기에 맞춰 격자 크기를 다시 계산하고, 바뀌었으면 터미널과 셸에 알린다
        let dims = Dims {
            cols: ((f32::from(bounds.size.width) / f32::from(cell_w)).floor() as usize).max(2),
            lines: ((f32::from(bounds.size.height) / f32::from(line_h)).floor() as usize).max(1),
        };
        let metrics = Metrics { origin: bounds.origin, cell_w, line_h, dims };
        // 드래그 선택 중에는 마우스가 터미널 밖으로 나가도 위치를 받는다 (밖으로 끌면 자동 스크롤)
        if self.view.read(cx).selecting {
            let view = self.view.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _w, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    view.update(cx, |v, cx| v.drag_move(ev.position, cx));
                }
            });
        }
        if self.view.read(cx).sb_drag.is_some() {
            let view = self.view.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _w, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    view.update(cx, |v, cx| v.sb_drag_move(ev.position.y, cx));
                }
            });
        }
        let (term_arc, preedit) = self.view.update(cx, |v, _| {
            let changed = v.metrics.is_none_or(|m| m.dims != dims);
            if let Ok(mut d) = LAST_DIMS.lock() {
                *d = Some((dims.cols, dims.lines));
            }
            v.metrics = Some(metrics);
            if changed {
                v.term.lock().resize(dims);
                v.transport_resize(dims, cell_w, line_h);
            }
            (v.term.clone(), v.preedit.clone())
        });
        let term = term_arc.lock();
        let content = term.renderable_content();
        let cursor_point = content.cursor.point;
        let display_offset = content.display_offset as i32;
        let selection = content.selection;
        let search_cells = self.view.read(cx).search_cells(display_offset, dims.lines);

        // 키워드 강조: 줄마다 글자를 이어 붙여 단어를 찾고, 해당 칸의 색을 바꾼다
        let mut overrides: std::collections::HashMap<(i32, usize), (Option<Hsla>, Option<Hsla>)> = std::collections::HashMap::new();
        // vim, less 같은 전체 화면 프로그램에는 칠하지 않는다 (기존 앱과 같다)
        let alt_screen = term.mode().contains(TermMode::ALT_SCREEN);
        if highlight.enabled && !highlight.words.is_empty() && !alt_screen {
            let mut rows: std::collections::BTreeMap<i32, Vec<(usize, char)>> = std::collections::BTreeMap::new();
            for indexed in term.renderable_content().display_iter {
                if indexed.cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                rows.entry(indexed.point.line.0).or_default().push((indexed.point.column.0, indexed.cell.c));
            }
            let color = |hex: &str| if hex.is_empty() { None } else { Some(Hsla::from(rgb(hex_u32(hex)))) };
            for (row, cells) in rows {
                let text: String = cells.iter().map(|c| c.1).collect();
                for m in find_matches(&text, &highlight.words) {
                    for (col, _) in &cells[m.start..m.start + m.len] {
                        overrides.insert((row, *col), (color(&m.word.color), color(&m.word.bg)));
                    }
                }
            }
        }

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
            // 굵게 + ANSI 0~7번 글자색은 밝은 색(8~15번)으로 (xterm의 기본 동작)
            let fg_color = match cell.fg {
                TermColor::Named(n) if cell.flags.contains(Flags::BOLD) && (n as usize) < 8 => TermColor::Indexed(n as u8 + 8),
                TermColor::Indexed(i) if cell.flags.contains(Flags::BOLD) && i < 8 => TermColor::Indexed(i + 8),
                c => c,
            };
            let (mut fg, mut bg) = (resolve(fg_color, true, &palette), resolve(cell.bg, false, &palette));
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if let Some((f, b)) = overrides.get(&(indexed.point.line.0, col)) {
                fg = f.unwrap_or(fg);
                bg = b.unwrap_or(bg);
            }
            if let Some(current) = search_cells.get(&(indexed.point.line.0, col)) {
                (bg, fg) = if *current { (rgb(0xf59e0b).into(), rgb(0x000000).into()) } else { (rgb(0x6b5b1a).into(), rgb(0xffffff).into()) };
            }
            if selection.is_some_and(|s| s.contains(indexed.point)) {
                bg = rgb(palette.selection).into();
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                cell_w * 2.
            } else {
                cell_w
            };
            if bg != resolve(TermColor::Named(NamedColor::Background), false, &palette) {
                window.paint_quad(fill(Bounds::new(origin, size(width, line_h)), bg));
            }
            // 흐리게(DIM)는 글자색을 반투명하게
            if cell.flags.contains(Flags::DIM) {
                fg.a *= 0.5;
            }
            let underlined = cell.flags.intersects(Flags::ALL_UNDERLINES);
            let struck = cell.flags.contains(Flags::STRIKEOUT);
            if (cell.c != ' ' || underlined || struck) && !cell.flags.contains(Flags::HIDDEN) {
                // 박스 그리기·블록 문자는 글꼴 대신 사각형으로 직접 그린다 (칸마다 빈틈 없이 이어진다)
                let snap = |v: Pixels| (f32::from(v) * scale).round() as i32;
                if let Some(dr) = crate::box_glyph::draw(
                    cell.c,
                    snap(origin.x),
                    snap(origin.y),
                    snap(origin.x + cell_w),
                    snap(origin.y + line_h),
                    (scale.round() as i32).max(1),
                ) {
                    let color = Hsla { a: fg.a * dr.alpha, ..fg };
                    for (l, t, r, b) in dr.rects {
                        let (l, t, r, b) = (l as f32 / scale, t as f32 / scale, r as f32 / scale, b as f32 / scale);
                        window.paint_quad(fill(Bounds::new(point(px(l), px(t)), size(px(r - l), px(b - t))), color));
                    }
                    continue;
                }
                let text: String = cell.c.to_string();
                let run = TextRun {
                    len: text.len(),
                    font: Font {
                        weight: if cell.flags.contains(Flags::BOLD) {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        },
                        style: if cell.flags.contains(Flags::ITALIC) { FontStyle::Italic } else { FontStyle::Normal },
                        features: FontFeatures::default(),
                        ..base_font.clone()
                    },
                    color: fg,
                    background_color: None,
                    underline: underlined.then(|| gpui::UnderlineStyle { color: Some(fg), thickness: px(1.), wavy: cell.flags.contains(Flags::UNDERCURL) }),
                    strikethrough: struck.then(|| gpui::StrikethroughStyle { color: Some(fg), thickness: px(1.) }),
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
                Hsla { a: 0.6, ..Hsla::from(rgb(palette.cursor)) },
            ));
        }

        // IME 조합 중인 글자: 커서 위치에 밑줄과 함께
        if !preedit.is_empty() {
            let text = preedit;
            let run = TextRun {
                len: text.len(),
                font: base_font.clone(),
                color: rgb(0xffffff).into(),
                background_color: Some(rgb(palette.selection).into()),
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

        // 스크롤바: 막대, 위·아래 화살표, 엄지 (기존 앱의 Chromium 어두운 스크롤바 모양)
        let track = Bounds::new(point(full.right() - px(SB_W), full.top()), size(px(SB_W), full.size.height));
        let (history, screen) = (term.history_size(), term.screen_lines());
        let white = |a: f32| Hsla { a, ..gpui::white() };
        window.paint_quad(fill(track, white(0.07)));
        if history > 0 {
            let (top, th) = sb_thumb(f32::from(track.size.height), screen, history, term.grid().display_offset());
            let thumb = Bounds::new(point(track.left() + px(3.), track.top() + px(top)), size(px(SB_W - 6.), px(th)));
            window.paint_quad(fill(thumb, white(0.35)));
        }
        for (glyph, y) in [("\u{25B2}", track.top()), ("\u{25BC}", track.bottom() - px(SB_W))] {
            let run = TextRun { len: glyph.len(), font: base_font.clone(), color: white(0.6), background_color: None, underline: None, strikethrough: None };
            let arrow = window.text_system().shape_line(glyph.into(), px(8.), &[run], None);
            let origin = point(track.left() + (px(SB_W) - arrow.width) / 2., y + (px(SB_W) - px(10.)) / 2.);
            let _ = arrow.paint(origin, px(10.), gpui::TextAlign::Left, None, window, cx);
        }
        drop(term);
        self.view.update(cx, |v, _| v.sb = Some(track));
    }
}

impl Render for TerminalView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self.search.as_ref().map(|s| {
            let count = match s.current {
                Some(i) => format!("{}/{}", i + 1, s.matches.len()),
                None => "0".to_string(),
            };
            let case = s.case_sensitive;
            div()
                .absolute()
                .top(px(8.))
                .right(px(24.))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .p_1()
                .rounded_md()
                .bg(rgb(crate::widgets::panel_bg()))
                .border_1()
                .border_color(rgb(crate::widgets::line()))
                .text_color(rgb(crate::widgets::text()))
                .child(div().w(px(200.)).child(s.field.clone()))
                .child(div().text_size(px(12.)).w(px(48.)).child(count))
                .child(crate::widgets::button("search-case", "Aa", case).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(s) = this.search.as_mut() {
                        s.case_sensitive = !s.case_sensitive;
                    }
                    this.recompute_search(true, cx);
                })))
                .child(crate::widgets::button("search-prev", "▲", false).on_click(cx.listener(|this, _, _, cx| this.step_search(-1, cx))))
                .child(crate::widgets::button("search-next", "▼", false).on_click(cx.listener(|this, _, _, cx| this.step_search(1, cx))))
                .child(crate::widgets::button("search-close", "×", false).on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))))
        });
        div()
            .relative()
            .size_full()
            .bg(rgb(cx.global::<Look>().palette.bg))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_click))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(TerminalElement { view: cx.entity() })
            .children(bar)
    }
}
/// 스크롤바 폭과 화살표 칸 크기
const SB_W: f32 = 15.0;

/// 스크롤바 엄지의 (막대 위쪽에서 떨어진 거리, 길이). `h`는 막대 전체 높이, `offset`은 맨 아래에서 올라온 줄 수.
fn sb_thumb(h: f32, screen: usize, history: usize, offset: usize) -> (f32, f32) {
    let room = (h - 2.0 * SB_W).max(1.0);
    let total = (screen + history).max(1) as f32;
    let th = (room * screen as f32 / total).clamp(20.0_f32.min(room), room);
    let frac = if history == 0 { 1.0 } else { 1.0 - offset.min(history) as f32 / history as f32 };
    (SB_W + frac * (room - th), th)
}

/// 마우스 보고에 보조키 비트(Shift 4, Alt 8, Ctrl 16)를 더한다
fn mouse_mods(code: u8, m: &gpui::Modifiers) -> u8 {
    code + 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.control as u8
}

/// 마우스 사건을 프로그램에 보낼 바이트로. SGR(1006)이면 `[<b;x;yM/m`, 아니면 X10(`[M` + 세 바이트).
fn mouse_bytes(code: u8, (col, row): (usize, usize), release: bool, sgr: bool) -> Vec<u8> {
    if sgr {
        let fin = if release { 'm' } else { 'M' };
        return format!("[<{};{};{}{fin}", code, col + 1, row + 1).into_bytes();
    }
    // X10 방식은 좌표가 223을 넘으면 표현할 수 없다
    let code = if release { 3 + (code & !3) } else { code };
    vec![0x1b, b'[', b'M', 32 + code, 32 + (col + 1).min(223) as u8, 32 + (row + 1).min(223) as u8]
}

/// 눌린 보조키
#[derive(Clone, Copy, Default)]
struct KeyMods {
    shift: bool,
    alt: bool,
    ctrl: bool,
}

/// 문자로 입력되지 않는 키를 셸로 보낼 바이트로 바꾼다 (xterm과 같은 규칙).
/// `key`는 GPUI의 키 이름, `key_char`는 그 키가 만드는 글자. 일반 글자(보조키 없음)는 None.
fn key_bytes(key: &str, key_char: Option<&str>, m: KeyMods, app_cursor: bool) -> Option<Vec<u8>> {
    // CSI 수정자 값: 1 + shift(1) + alt(2) + ctrl(4)
    let md = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let modded = md > 1;
    let s = |v: &str| Some(v.as_bytes().to_vec());
    // 수정자가 붙는 `\x1b[1;{m}{final}` / `\x1b[{n};{m}~` 꼴
    let cursor = |fin: char| -> Option<Vec<u8>> {
        if modded {
            s(&format!("\x1b[1;{md}{fin}"))
        } else if app_cursor {
            s(&format!("\x1bO{fin}"))
        } else {
            s(&format!("\x1b[{fin}"))
        }
    };
    let tilde = |n: u8| -> Option<Vec<u8>> {
        if modded {
            s(&format!("\x1b[{n};{md}~"))
        } else {
            s(&format!("\x1b[{n}~"))
        }
    };
    let ss3 = |fin: char| -> Option<Vec<u8>> {
        if modded { s(&format!("\x1b[1;{md}{fin}")) } else { s(&format!("\x1bO{fin}")) }
    };
    let with_alt = |mut v: Vec<u8>| {
        if m.alt {
            v.insert(0, 0x1b);
        }
        Some(v)
    };
    match key {
        "enter" => with_alt(b"\r".to_vec()),
        "backspace" => {
            if m.ctrl {
                with_alt(vec![0x08])
            } else {
                with_alt(vec![0x7f])
            }
        }
        "tab" => {
            if m.shift { s("\x1b[Z") } else { with_alt(b"\t".to_vec()) }
        }
        "escape" => with_alt(vec![0x1b]),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => ss3('P'),
        "f2" => ss3('Q'),
        "f3" => ss3('R'),
        "f4" => ss3('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ => {
            if m.ctrl {
                // Ctrl+글자와 제어 기호
                let b = match key {
                    "space" => Some(0u8),
                    "[" => Some(0x1b),
                    "\\" => Some(0x1c),
                    "]" => Some(0x1d),
                    "6" if m.shift => Some(0x1e),
                    "-" if m.shift => Some(0x1f),
                    k if k.len() == 1 && k.as_bytes()[0].is_ascii_lowercase() => Some(k.as_bytes()[0] - b'a' + 1),
                    _ => None,
                };
                return b.and_then(|b| with_alt(vec![b]));
            }
            if m.alt {
                // Alt+글자: ESC 접두어
                let ch = if key == "space" { Some(" ") } else { key_char.filter(|c| !c.is_empty()).or(Some(key)) };
                return ch.filter(|c| c.chars().count() == 1).and_then(|c| with_alt(c.as_bytes().to_vec()));
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyMods, SB_W, key_bytes, mouse_bytes, sb_thumb};

    #[test]
    fn 스크롤바_엄지는_맨_아래에서_막대_끝에_붙고_맨_위에서_위쪽_끝에_붙는다() {
        let (h, screen, history) = (300.0, 30, 270);
        let room = h - 2.0 * SB_W;
        let (top, th) = sb_thumb(h, screen, history, 0);
        assert!((top + th - (h - SB_W)).abs() < 0.01, "맨 아래");
        assert!((th - room * 0.1).abs() < 0.01, "화면/전체 비율");
        let (top, _) = sb_thumb(h, screen, history, history);
        assert!((top - SB_W).abs() < 0.01, "맨 위");
    }

    #[test]
    fn 스크롤바_엄지는_너무_작아지지_않는다() {
        let (_, th) = sb_thumb(300.0, 30, 100_000, 0);
        assert!(th >= 20.0);
    }

    #[test]
    fn 마우스_보고_바이트() {
        assert_eq!(mouse_bytes(0, (0, 0), false, true), b"[<0;1;1M");
        assert_eq!(mouse_bytes(0, (9, 4), true, true), b"[<0;10;5m");
        assert_eq!(mouse_bytes(64, (1, 1), false, true), b"[<64;2;2M");
        assert_eq!(mouse_bytes(0, (0, 0), false, false), vec![0x1b, b'[', b'M', 32, 33, 33]);
        assert_eq!(mouse_bytes(0, (0, 0), true, false), vec![0x1b, b'[', b'M', 35, 33, 33]);
    }

    fn kb(key: &str, shift: bool, alt: bool, ctrl: bool, app: bool) -> Option<String> {
        key_bytes(key, None, KeyMods { shift, alt, ctrl }, app).map(|v| String::from_utf8_lossy(&v).into_owned())
    }

    #[test]
    fn 특수키_바이트는_xterm과_같다() {
        assert_eq!(kb("up", false, false, false, false).as_deref(), Some("\x1b[A"));
        assert_eq!(kb("up", false, false, false, true).as_deref(), Some("\x1bOA"));
        assert_eq!(kb("right", false, false, true, true).as_deref(), Some("\x1b[1;5C"));
        assert_eq!(kb("left", true, true, false, false).as_deref(), Some("\x1b[1;4D"));
        assert_eq!(kb("tab", true, false, false, false).as_deref(), Some("\x1b[Z"));
        assert_eq!(kb("f1", false, false, false, false).as_deref(), Some("\x1bOP"));
        assert_eq!(kb("f5", false, false, false, false).as_deref(), Some("\x1b[15~"));
        assert_eq!(kb("f12", false, false, true, false).as_deref(), Some("\x1b[24;5~"));
        assert_eq!(kb("insert", false, false, false, false).as_deref(), Some("\x1b[2~"));
        assert_eq!(kb("delete", false, false, true, false).as_deref(), Some("\x1b[3;5~"));
        assert_eq!(kb("backspace", false, false, true, false).as_deref(), Some("\x08"));
        assert_eq!(kb("backspace", false, true, false, false).as_deref(), Some("\x1b\x7f"));
        assert_eq!(kb("home", false, false, false, true).as_deref(), Some("\x1bOH"));
    }

    #[test]
    fn ctrl과_alt_글자() {
        assert_eq!(kb("c", false, false, true, false).as_deref(), Some("\x03"));
        assert_eq!(kb("space", false, false, true, false).as_deref(), Some("\0"));
        assert_eq!(kb("[", false, false, true, false).as_deref(), Some("\x1b"));
        assert_eq!(kb("]", false, false, true, false).as_deref(), Some("\x1d"));
        assert_eq!(kb("b", false, true, false, false).as_deref(), Some("\x1bb")); // key_char 없으면 key로 대신한다
        assert_eq!(key_bytes("b", Some("b"), KeyMods { alt: true, ..Default::default() }, false), Some(b"\x1bb".to_vec()));
        assert_eq!(key_bytes("a", Some("a"), KeyMods::default(), false), None);
    }

    #[test]
    fn 입력하던_글자_추정() {
        use super::track_typing as tt;
        assert!(tt(false, b"l"));
        assert!(!tt(true, b"\r"));
        assert!(!tt(true, b"\x03"));
        assert!(!tt(true, b"\x15"));
        assert!(tt(true, b"\x7f"));
        assert!(!tt(false, b"\x7f"));
        assert!(tt(false, b"\x1b[A"));
        assert!(!tt(false, b"\x1b[C"));
        assert!(tt(false, b"\t"));
    }

    use super::sanitize_paste;

    #[test]
    fn 붙여넣기에서_제어문자는_지우고_줄바꿈과_탭은_남긴다() {
        assert_eq!(sanitize_paste("a\x1b[201~b\tc\r\nd\x7f\u{85}e\0"), "a[201~b\tc\r\nde");
        assert_eq!(sanitize_paste("한글 abc"), "한글 abc");
    }
}
