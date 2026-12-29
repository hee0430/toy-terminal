//! 앱 본체: 탭 바, 프로필 사이드바, 편집 창, 단축키.
use crate::i18n::{t, t_args};
use gpui::{AnyView, Context, Entity, Focusable, Window, div, prelude::*, px, rgb, rgba};

use crate::dialogs::{ChooseEvent, ChooseView, ConfirmEvent, ConfirmView, ConnectingEvent, ConnectingView, Opt, PermsEvent, PermsView, PromptEvent, PromptView, QuickConnectEvent, QuickConnectView, SaveRangeEvent, SaveRangeView};
use crate::profile_form::{FormEvent, ProfileForm};
use crate::profiles::{self, Folder, Node, Profile};
use crate::secrets::Secrets;
use crate::ssh::SshParams;
use crate::settings::{self, Look};
use crate::settings_form::{SettingsEvent, SettingsForm, VaultInfo};
use crate::snippets::{self, Snippet};
use crate::sftp_view::{SftpAct, SftpEvent, SftpView};
use crate::terminal::{TerminalEvent, TerminalView};
use crate::widgets::{btn_hover, selected, accent, danger, hover, hover2, line, panel_bg, side_bg, tab_active_bg, text};

/// 탭을 끌어 순서를 바꿀 때 끄는 값
#[derive(Clone)]
struct DraggedTab(usize);

/// 끌고 있는 탭 모양
struct TabGhost(String);

/// 사이드바에서 끌고 있는 프로필/폴더
#[derive(Clone)]
struct DraggedNode(String, String);

impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().font_family(crate::widgets::UI_FONT).line_height(gpui::relative(1.33)).px_3().py_1().bg(rgb(tab_active_bg())).border_1().border_color(rgb(accent())).text_size(px(12.)).text_color(rgb(text())).child(self.0.clone())
    }
}

/// 마스터 비밀번호 창이 닫힌 뒤(풀렸든 건너뛰었든) 이어서 할 일
type After = Box<dyn FnOnce(&mut AppView, &mut Window, &mut Context<AppView>)>;

/// 프로필(와 그 아래 폴더)에 든 모든 프로필 id
fn profile_ids(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Profile(p) => out.push(p.id.clone()),
        Node::Folder(f) => f.children.iter().for_each(|c| profile_ids(c, out)),
    }
}

/// 묶인 탭의 색 (기존 CSS의 --group)
fn group_color() -> u32 {
    if crate::widgets::is_dark() { 0xe0a43a } else { 0xb87400 }
}

/// base 위에 over를 a만큼 섞은 색 (CSS의 color-mix)
fn mix(base: u32, over: u32, a: f32) -> u32 {
    let ch = |shift: u32| {
        let (b, o) = (((base >> shift) & 0xff) as f32, ((over >> shift) & 0xff) as f32);
        (b + (o - b) * a).round() as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// 접속 중인 탭의 이름
fn title_of(this: &AppView, cx: &Context<AppView>) -> String {
    this.pending.as_ref().map(|t| t.read(cx).title.clone()).unwrap_or_default()
}

/// 메뉴 항목 앞에 그릴 아이콘. 지금은 SFTP 메뉴만 있다.
fn menu_icon(action: &MenuAction) -> Option<&'static str> {
    match action {
        MenuAction::Sftp(_, act) => crate::sftp_view::sftp_icon(act),
        _ => None,
    }
}

/// 우클릭 메뉴 항목이 하는 일
#[derive(Clone)]
enum MenuAction {
    RenameTab(Entity<TerminalView>),
    Reconnect(Entity<TerminalView>),
    CloseAll,
    Separator,
    ExportTab(Entity<TerminalView>),
    CopyHost(String),
    Connect(Profile),
    EditNode(Node),
    DeleteNode(String),
    AddProfile(String),
    AddFolder(String),
    Sftp(Entity<SftpView>, SftpAct),
    SplitAdd(Entity<TerminalView>),
    SplitRemove(Entity<TerminalView>),
    SplitClear,
    ToggleBroadcast,
    SplitFlip,
    RenameSnippet(usize),
    ReplaceSnippet(usize),
    DeleteSnippet(usize),
}

/// 분할 화면에 묶을 수 있는 최대 칸 수
const MAX_SPLIT: usize = 4;
/// 칸 사이 경계를 끌어서 바꾸는 비율의 범위
const MIN_RATIO: f32 = 0.15;

struct MenuState {
    pos: gpui::Point<gpui::Pixels>,
    items: Vec<(String, MenuAction)>,
}

pub struct AppView {
    edit_tx: std::sync::mpsc::Sender<crate::edit::EditEvent>,
    _edit_poll: gpui::Task<()>,
    menu: Option<MenuState>,
    /// 우클릭 메뉴가 떠 있는 동안의 키 포커스 (Esc로 닫기)
    menu_focus: gpui::FocusHandle,
    /// 세션 목록에서 선택한 행(노드 id). F2로 편집한다.
    selected_node: Option<String>,
    list_scroll: gpui::ScrollHandle,
    /// 세션 목록의 키 포커스 (포커스가 있을 때만 F2를 가로챈다)
    list_focus: gpui::FocusHandle,
    /// 마지막으로 그린 지금 탭 (바뀌면 검색줄을 닫는다)
    search_tab: Option<gpui::EntityId>,
    secrets: Secrets,
    tabs: Vec<Entity<TerminalView>>,
    active: usize,
    profiles: Folder,
    /// profiles.json을 읽지 못했으면 false. 이때 저장하면 깨진 파일을 덮어쓰므로 저장을 막는다.
    profiles_ok: bool,
    /// 명령 스니펫 목록. snippets.json을 읽지 못했으면 snippets_ok가 false이고, 이때 저장하면 깨진 파일을 덮어쓰므로 저장을 막는다.
    snippets: Vec<Snippet>,
    snippets_ok: bool,
    /// 사이드바가 스니펫 패널을 보이는 중인가
    snip_pane: bool,
    sidebar_open: bool,
    /// 분할 화면: 한 화면에 묶은 탭들(묶음은 하나뿐), 2~3칸일 때 위아래 배열인지, 동시 입력, 첫 열 너비·첫 행 높이의 비율
    group: Vec<Entity<TerminalView>>,
    split_rows: bool,
    broadcast: bool,
    col_ratio: f32,
    row_ratio: f32,
    /// 경계를 끄는 중이면 어느 쪽인지 (true = 세로 경계, 좌우 비율)
    gutter: Option<bool>,
    /// 터미널 영역의 화면 위치 (경계를 끌 때 비율을 계산하려고 그릴 때마다 적어 둔다)
    terms_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// 사이드바가 SFTP 패널을 보이는 중인가 (아니면 세션 목록)
    sftp_pane: bool,
    /// SSH 탭마다 하나씩 만든 SFTP 패널
    sftp_views: Vec<(Entity<TerminalView>, Entity<SftpView>)>,
    /// 접속 중인 SSH 탭(아직 화면에 붙지 않음). 접속 중에는 다른 접속을 막는다.
    pending: Option<Entity<TerminalView>>,
    /// 열려 있는 설정 창. 다른 대화상자(마스터 비밀번호 등)가 그 위에 뜨면 `under`에 맡겨 두었다가 닫을 때 되돌린다.
    settings_form: Option<Entity<SettingsForm>>,
    under: Option<gpui::AnyView>,
    connecting: bool,
    sidebar_w: f32,
    tab_scroll: gpui::ScrollHandle,
    /// 프로필을 끌고 있을 때 놓일 자리 (대상 id, 앞/뒤/안)
    drop_hint: Option<(String, profiles::DropPos)>,
    resizing: bool,
    modal: Option<AnyView>,
    /// 새 세션 창으로 시작한 접속 (성공하면 최근 접속에 남긴다)
    quick_last: Option<crate::recent::Entry>,
    /// 삭제 확인을 기다리는 항목 id (한 번 더 누르면 지운다)

    status: Option<String>,
}

impl AppView {
    pub fn new(initial_ssh: Option<SshParams>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // 창을 닫을 때 위치와 크기를 저장한다 (옵션을 켠 경우만)
        window.on_window_should_close(cx, |window, cx| {
            let mut s = cx.global::<Look>().settings.clone();
            if s.remember_window {
                let (b, maximized) = match window.window_bounds() {
                    gpui::WindowBounds::Windowed(b) => (b, false),
                    gpui::WindowBounds::Maximized(b) => (b, true),
                    gpui::WindowBounds::Fullscreen(b) => (b, false),
                };
                s.window = Some(settings::WindowState { x: f32::from(b.origin.x), y: f32::from(b.origin.y), w: f32::from(b.size.width), h: f32::from(b.size.height), maximized });
                if let Err(e) = settings::save(&s) {
                    crate::log::error(&e);
                }
            }
            true
        });
        let (profiles, profiles_ok, status) = match profiles::load() {
            Ok(p) => (p, true, None),
            Err(e) => {
                crate::log::error(&e);
                (profiles::default_tree(), false, Some(t_args("profile.loadFailed", &[("error", &e)])))
            }
        };
        let (snippets, snippets_ok, snip_status) = match snippets::load() {
            Ok(l) => (l, true, None),
            Err(e) => {
                crate::log::error(&e);
                (Vec::new(), false, Some(t_args("snippet.loadFailed", &[("error", &e)])))
            }
        };
        let status = status.or(snip_status).or_else(|| cx.global::<Look>().load_error.clone());
        // 테마가 "시스템"이면 OS의 밝은/어두운 모드가 바뀔 때 바로 따라간다
        cx.observe_window_appearance(window, |_, _, cx| {
            let s = cx.global::<Look>().settings.clone();
            if s.theme != "dark" && s.theme != "light" {
                let dark = !matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight);
                cx.set_global(Look::new(s, dark));
                cx.notify();
            }
        })
        .detach();
        // 창이 포커스를 잃으면 우클릭 메뉴를 닫는다 (기존의 window blur)
        cx.observe_window_activation(window, |this, window, cx| {
            if this.menu.is_some() && !window.is_window_active() {
                this.menu = None;
                cx.notify();
            }
        })
        .detach();
        // 앱 전체 단축키: 터미널에 포커스가 있어도 먼저 받는다. F2 = SFTP 선택 항목 이름 변경 또는 세션 목록 선택 행 편집, Ctrl+, = 설정, Ctrl+Shift+T/W = 새 탭/탭 닫기, Ctrl+Tab = 탭 전환, Alt+숫자 = 탭 이동
        let weak = cx.weak_entity();
        cx.intercept_keystrokes(move |ev, window, cx| {
            if let Ok(true) = weak.update(cx, |this, cx| this.app_shortcut(&ev.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        })
        .detach();
        let sidebar_w0 = cx.global::<Look>().settings.sidebar_width as f32;
        // 파일 편집 감시가 보내는 메시지(올릴지 묻기, 결과)를 받아 화면에 보인다
        let (edit_tx, edit_rx) = std::sync::mpsc::channel::<crate::edit::EditEvent>();
        let edit_poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                while let Ok(ev) = edit_rx.try_recv() {
                    if this.update_in(cx, |this, window, cx| this.on_edit_event(ev, window, cx)).is_err() {
                        return;
                    }
                }
            }
        });
        let mut view = Self {
            edit_tx,
            _edit_poll: edit_poll,
            menu: None,
            menu_focus: cx.focus_handle(),
            selected_node: None,
            list_scroll: gpui::ScrollHandle::new(),
            list_focus: cx.focus_handle(),
            search_tab: None,
            secrets: Secrets::default(),
            tabs: Vec::new(),
            active: 0,
            profiles,
            profiles_ok,
            snippets,
            snippets_ok,
            snip_pane: false,
            sidebar_open: true,
            group: Vec::new(),
            split_rows: false,
            broadcast: false,
            col_ratio: 0.5,
            row_ratio: 0.5,
            gutter: None,
            terms_bounds: Default::default(),
            sftp_pane: false,
            sftp_views: Vec::new(),
            pending: None,
            settings_form: None,
            under: None,
            connecting: false,
            sidebar_w: sidebar_w0,
            tab_scroll: gpui::ScrollHandle::new(),
            drop_hint: None,
            resizing: false,
            modal: None,
            quick_last: None,

            status,
        };
        match initial_ssh {
            Some(params) => view.open_ssh(params.host.clone(), params, None, window, cx),
            None => {}
        }
        view.check_update(window, cx);
        view
    }

    /// 시작할 때 한 번 새 버전을 확인한다. 설치형만 대상이고, 확인 단계의 실패(오프라인 등)는 조용히 넘긴다.
    fn check_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !crate::update::is_installed() {
            return;
        }
        let job = crate::ssh::runtime().spawn(crate::update::check());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(found))) = job.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                // 다른 창이 떠 있으면 방해하지 않고 이번에는 넘긴다
                if this.modal.is_some() {
                    return;
                }
                let msg = t_args("update.available", &[("version", &found.version)]);
                this.confirm(msg, t("update.install"), Box::new(move |this, _, cx| this.install_update(found, cx)), window, cx);
            });
        })
        .detach();
    }

    /// 승인한 뒤: 내려받아 설치 프로그램을 실행하고 앱을 끝낸다. 실패하면 알린다.
    fn install_update(&mut self, found: crate::update::Available, cx: &mut Context<Self>) {
        self.status = Some(t("update.downloading"));
        cx.notify();
        let job = crate::ssh::runtime().spawn(async move { crate::update::download_and_launch(&found).await });
        cx.spawn(async move |this, cx| {
            match job.await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(()) => {
                    let _ = cx.update(|cx| cx.quit());
                }
                Err(e) => {
                    crate::log::error(&format!("업데이트 실패: {e}"));
                    let _ = this.update(cx, |this, cx| {
                        this.status = Some(t_args("update.failed", &[("error", &e)]));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn open_profile(&mut self, p: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        if p.is_ssh() {
            if self.connecting {
                return;
            }
            self.connecting = true;
            self.status = None;
            let params = SshParams {
                host: p.host.clone().unwrap_or_default(),
                port: p.port.unwrap_or(22),
                user: p.user.clone().unwrap_or_default(),
                key_path: if p.uses_key() { p.key_path.clone() } else { None },
                forwards: p.parsed_forwards(),
                keepalive_secs: cx.global::<Look>().settings.keepalive as u64,
                ..Default::default()
            };
            let title = p.name.clone();
            let id = p.id.clone();
            let profile = Some(p.clone());
            self.ssh_ask_user(title, id, params, profile, window, cx);
        } else if p.admin == Some(true) {
            // 관리자 실행은 UAC 승인을 거치므로 접속 중 모달을 보인다
            if self.connecting {
                return;
            }
            if !matches!(p.kind.as_str(), "pwsh" | "powershell" | "cmd") {
                // 기존과 같은 오류 (관리자 실행은 이 세 종류만 된다)
                self.status = Some(t_args("connect.failed", &[("error", "관리자 실행은 pwsh / powershell / cmd 만 지원합니다")]));
                cx.notify();
                return;
            }
            self.connecting = true;
            self.status = Some(t("connect.uac"));
            let (title, shell) = (p.name.clone(), p.kind.clone());
            let tab = cx.new(|cx| TerminalView::new_admin(title.clone(), shell, cx));
            self.begin_connect(title, tab, Some(p.clone()), window, cx);
        } else {
            let title = p.name.clone();
            let (program, args) = match p.local_command() {
                Ok(c) => c,
                Err(e) => {
                    self.status = Some(t_args("connect.failed", &[("error", &e)]));
                    cx.notify();
                    return;
                }
            };
            self.status = None;
            // cx.new 안에서는 실패를 돌려줄 수 없어서 오류를 밖으로 꺼내 둔다
            let mut failed = None;
            let tab = cx.new(|cx| {
                let r = TerminalView::new_local(title, program, args, cx);
                if let Err(e) = &r {
                    failed = Some(e.clone());
                }
                r.unwrap_or_else(|_| TerminalView::placeholder(cx))
            });
            match failed {
                Some(e) => {
                    self.status = Some(t_args("connect.failed", &[("error", &e)]));
                    cx.notify();
                }
                None => self.add_tab(tab, Some(p.clone()), window, cx),
            }
        }
    }

    /// 새 세션 버튼: 호스트·포트·사용자만 받아 저장 없이 바로 접속한다 (사용자를 비우면 접속 흐름이 먼저 묻는다)
    fn quick_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting || self.modal.is_some() {
            return;
        }
        let view = cx.new(QuickConnectView::new);
        cx.subscribe_in(&view, window, |this, _, ev: &QuickConnectEvent, window, cx| {
            this.close_modal(window, cx);
            let QuickConnectEvent::Connect { host, port, user } = ev else { return };
            this.connecting = true;
            this.status = None;
            this.quick_last = Some(crate::recent::Entry { host: host.clone(), port: *port, user: user.clone() });
            let params = SshParams { host: host.clone(), port: *port, user: user.clone(), keepalive_secs: cx.global::<Look>().settings.keepalive as u64, ..Default::default() };
            this.ssh_ask_user(host.clone(), String::new(), params, None, window, cx);
        })
        .detach();
        window.focus(&view.read(cx).first_focus(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    /// 명령줄(`--ssh`)로 받은 접속
    fn open_ssh(&mut self, title: String, params: SshParams, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        self.connecting = true;
        self.ssh_ask_password(title, String::new(), params, profile, window, cx);
    }

    /// 접속 흐름 1: 계정이 저장돼 있지 않으면 묻는다 (취소하면 중단)
    fn ssh_ask_user(&mut self, title: String, id: String, params: SshParams, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        if !params.user.is_empty() {
            return self.ssh_ask_password(title, id, params, profile, window, cx);
        }
        let label = t_args("connect.userLabel", &[("host", &params.host)]);
        self.ask_input(t("connect.userTitle"), label, false, window, cx, move |this, answer, window, cx| {
            match answer.map(|a| a.trim().to_string()).filter(|a| !a.is_empty()) {
                Some(user) => {
                    let mut params = params;
                    params.user = user;
                    this.ssh_ask_password(title, id, params, profile, window, cx);
                }
                None => this.connecting = false,
            }
        });
    }

    /// 접속 흐름 2: 키를 쓰지 않으면 저장된 비밀번호(마스터로 풀어서)나 입력창으로 비밀번호를 얻는다
    fn ssh_ask_password(&mut self, title: String, id: String, params: SshParams, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        let has_key = params.key_path.as_deref().is_some_and(|k| !k.is_empty());
        if has_key && !id.is_empty() && self.secrets.ids().contains(&id) {
            return self.with_unlock(
                window,
                cx,
                Box::new(move |this, window, cx| {
                    let mut params = params;
                    params.passphrase = this.secrets.get(&id).ok().flatten();
                    this.ssh_spawn(title, params, profile, window, cx);
                }),
            );
        }
        if has_key || params.password.is_some() {
            return self.ssh_spawn(title, params, profile, window, cx);
        }
        let ask = move |this: &mut AppView, params: SshParams, profile: Option<Profile>, title: String, window: &mut Window, cx: &mut Context<AppView>| {
            let label = format!("{}@{}", params.user, params.host);
            this.ask_input(t("connect.passwordTitle"), label, true, window, cx, move |this, answer, window, cx| match answer {
                Some(pw) => {
                    let mut params = params;
                    params.password = Some(pw);
                    this.ssh_spawn(title, params, profile, window, cx);
                }
                None => this.connecting = false,
            });
        };
        if !id.is_empty() && self.secrets.ids().contains(&id) {
            // 저장된 비밀번호가 있으면 잠금을 풀고 쓴다. 풀지 못하면 직접 묻는다.
            self.with_unlock(
                window,
                cx,
                Box::new(move |this, window, cx| {
                    let mut params = params;
                    params.password = this.secrets.get(&id).ok().flatten();
                    if params.password.is_some() {
                        this.ssh_spawn(title, params, profile, window, cx);
                    } else {
                        ask(this, params, profile, title, window, cx);
                    }
                }),
            );
        } else {
            ask(self, params, profile, title, window, cx);
        }
    }

    /// 접속 흐름 3: 탭을 만들어 접속을 시작하고 "접속 중" 모달을 띄운다. 성공해야 탭이 화면에 붙는다.
    fn ssh_spawn(&mut self, title: String, params: SshParams, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        let title = if title.is_empty() { format!("{}@{}", params.user, params.host) } else { title };
        self.status = Some(t("connect.connecting"));
        let tab = cx.new(|cx| TerminalView::new_ssh(title.clone(), params, cx));
        self.begin_connect(title, tab, profile, window, cx);
    }

    /// 접속 중인 탭의 결과를 기다린다: 성공하면 탭을 붙이고, 실패하면 상태줄에 알린다. 그동안 "접속 중" 모달을 보인다.
    fn begin_connect(&mut self, title: String, tab: Entity<TerminalView>, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        let id = tab.entity_id();
        cx.subscribe_in(&tab, window, move |this, _, ev: &TerminalEvent, window, cx| {
            // 취소했거나 다른 접속으로 넘어갔으면 무시
            if this.pending.as_ref().map(|p| p.entity_id()) != Some(id) {
                return;
            }
            match ev {
                TerminalEvent::SshConnected => {
                    let tab = this.pending.take().unwrap();
                    // 새 세션 창으로 연 접속이 성공하면 최근 접속에 남긴다
                    if profile.is_none() {
                        if let Some(e) = this.quick_last.take() {
                            crate::recent::push(e);
                        }
                    }
                    this.connecting = false;
                    this.status = None;
                    this.close_modal(window, cx);
                    this.add_tab(tab, profile.clone(), window, cx);
                    this.show_sftp(window, cx);
                }
                TerminalEvent::SshFailed(e) => {
                    this.pending = None;
                    this.connecting = false;
                    // 키 암호 입력을 취소한 것은 실패가 아니라 조용한 중단이다
                    this.status = if e.ends_with(crate::ssh::KEY_CANCELED) { None } else { Some(t_args("connect.failed", &[("error", e)])) };
                    this.close_modal(window, cx);
                }
                TerminalEvent::HostKey { host_id, algorithm, fingerprint, old, reply } => {
                    let (title, mut lines, options) = match old {
                        None => (
                            t("hostkey.newTitle"),
                            vec![format!("{host_id} ({algorithm})"), t_args("hostkey.fingerprint", &[("value", fingerprint)]), t("hostkey.newGuide")],
                            vec![
                                ("cancel".to_string(), t("common.cancel"), Opt::Cancel),
                                ("trust".to_string(), t("hostkey.trust"), Opt::Ok),
                            ],
                        ),
                        Some(old) => (
                            t("hostkey.changedTitle"),
                            vec![
                                format!("{host_id} ({algorithm})"),
                                t("hostkey.changedWarn"),
                                t_args("hostkey.savedFingerprint", &[("value", old)]),
                                t_args("hostkey.currentFingerprint", &[("value", fingerprint)]),
                            ],
                            vec![
                                ("cancel".to_string(), t("common.cancel"), Opt::Cancel),
                                ("once".to_string(), t("hostkey.once"), Opt::Plain),
                                ("trust".to_string(), t("hostkey.replace"), Opt::Ok),
                            ],
                        ),
                    };
                    lines.retain(|l| !l.is_empty());
                    let view = cx.new(|cx| ChooseView::new(title, lines, options, cx));
                    let reply = reply.clone_handle();
                    let name = title_of(this, cx);
                    cx.subscribe_in(&view, window, move |this, _, ev: &ChooseEvent, window, cx| {
                        let ChooseEvent::Picked(v) = ev;
                        reply.send(match v.as_str() {
                            "trust" => crate::ssh::HostKeyAnswer::Trust,
                            "once" => crate::ssh::HostKeyAnswer::Once,
                            _ => crate::ssh::HostKeyAnswer::Cancel,
                        });
                        // 취소하면 접속이 곧 실패로 돌아온다. 그 전까지 "접속 중"을 보인다
                        this.show_connecting(name.clone(), window, cx);
                    })
                    .detach();
                    window.focus(&view.focus_handle(cx), cx);
                    this.modal = Some(view.into());
                    cx.notify();
                }
                TerminalEvent::KeyPass { name: file, reply } => {
                    let reply = reply.clone_handle();
                    let label = t_args("connect.keyPassLabel", &[("name", file)]);
                    let view = cx.new(|cx| PromptView::with(t("connect.keyPassTitle"), label, "", true, cx));
                    let name = title_of(this, cx);
                    cx.subscribe_in(&view, window, move |this, _, ev: &PromptEvent, window, cx| {
                        reply.send(match ev {
                            PromptEvent::Submit(v) if !v.is_empty() => Some(v.clone()),
                            _ => None,
                        });
                        this.show_connecting(name.clone(), window, cx);
                    })
                    .detach();
                    window.focus(&view.read(cx).first_focus(cx), cx);
                    this.modal = Some(view.into());
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        self.pending = Some(tab);
        self.show_connecting(title, window, cx);
    }

    /// "접속 중" 모달 (취소하면 접속 작업과 탭을 버린다)
    fn show_connecting(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| ConnectingView::new(t_args("connect.progress", &[("name", &name)]), cx));
        cx.subscribe_in(&view, window, |this, _, _: &ConnectingEvent, window, cx| {
            this.pending = None;
            this.connecting = false;
            this.status = None;
            this.close_modal(window, cx);
        })
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    /// 제목·라벨·한 줄 입력창. 확인하면 Some(입력), 취소(Esc 포함)하면 None으로 `then`을 실행한다.
    fn ask_input(&mut self, title: String, label: String, password: bool, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut AppView, Option<String>, &mut Window, &mut Context<AppView>) + 'static) {
        self.ask_input_ext(title, label, String::new(), password, Vec::new(), None, window, cx, then)
    }

    /// 안내 항목(`notes`)과 처음부터 보일 오류가 붙는 입력창 (기존 `ask`의 notes·error)
    #[allow(clippy::too_many_arguments)]
    fn ask_input_ext(&mut self, title: String, label: String, initial: String, password: bool, notes: Vec<String>, error: Option<String>, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut AppView, Option<String>, &mut Window, &mut Context<AppView>) + 'static) {
        // 입력창이 이어질 때 앞 입력창을 닫으며 되돌려 놓은 설정 창을, 다음 입력창 밑으로 다시 맡겨 둔다
        if self.modal.is_some() {
            self.under = self.modal.take();
        }
        let view = cx.new(|cx| {
            let mut v = PromptView::with(title, label, &initial, password, cx).notes(notes).stacked();
            if let Some(e) = error {
                v.set_error(e, cx);
            }
            v
        });
        let mut then = Some(then);
        cx.subscribe_in(&view, window, move |this, _, ev: &PromptEvent, window, cx| {
            this.close_modal(window, cx);
            let answer = match ev {
                PromptEvent::Submit(v) => Some(v.clone()),
                PromptEvent::Cancel => None,
            };
            if let Some(f) = then.take() {
                f(this, answer, window, cx);
            }
        })
        .detach();
        window.focus(&view.read(cx).first_focus(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    fn add_tab(&mut self, tab: Entity<TerminalView>, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        tab.update(cx, |t, _| t.profile = profile);
        cx.subscribe_in(&tab, window, |this, src, ev: &TerminalEvent, window, cx| match ev {
            TerminalEvent::Zoom(d) => {
                let mut s = cx.global::<Look>().settings.clone();
                let next = settings::clamp_size(s.font_size as f64 + *d as f64);
                if next != s.font_size {
                    s.font_size = next;
                    this.apply_settings(s, cx);
                }
            }
            TerminalEvent::Unread => cx.notify(),
            TerminalEvent::SearchOpened => {
                for other in this.tabs.clone() {
                    if other != *src {
                        other.update(cx, |t, cx| t.dismiss_search(cx));
                    }
                }
            }
            // 접속 단계의 이벤트는 접속을 시작한 곳(`ssh_spawn`)이 따로 받는다
            TerminalEvent::SshConnected | TerminalEvent::SshFailed(_) | TerminalEvent::HostKey { .. } | TerminalEvent::KeyPass { .. } => {}
            // 셸 위치는 그 탭의 SFTP 패널이 직접 받는다
            TerminalEvent::Cwd(_) => {}
            // 동시 입력: 같은 묶음의 다른 세션에도 보낸다
            TerminalEvent::Typed(bytes) => {
                if this.broadcast {
                    for other in this.group.clone() {
                        if other != *src {
                            other.update(cx, |t, _| t.write_broadcast(bytes.clone()));
                        }
                    }
                }
            }
            TerminalEvent::ConfirmPaste(text) => {
                let lines = text.trim_end_matches(['\r', '\n']).split(['\r', '\n']).count();
                // 확인을 기다리는 동안 활성 칸이 바뀌어도 붙여넣기를 시작한 칸에 보낸다
                let (text, tab) = (text.clone(), Some(src.clone()));
                this.confirm_with(
                    t_args("term.pasteMultiline", &[("count", &lines.to_string())]),
                    t("term.paste"),
                    true,
                    Box::new(move |_, _, cx| {
                        if let Some(tab) = tab {
                            tab.update(cx, |tv, cx| tv.paste_confirmed(&text, cx));
                        }
                    }),
                    window,
                    cx,
                );
            }
        })
        .detach();
        self.tabs.push(tab);
        self.select(self.tabs.len() - 1, window, cx);
    }

    /// 예/아니오를 묻고, 예일 때만 `then`을 실행한다.
    fn confirm(&mut self, message: String, ok_label: String, then: After, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_with(message, ok_label, false, then, window, cx);
    }

    /// `default_yes`면 처음 포커스가 확인 버튼에 있다 (Enter로 바로 진행).
    fn confirm_with(&mut self, message: String, ok_label: String, default_yes: bool, then: After, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| {
            let v = ConfirmView::new(message, ok_label, cx);
            if default_yes { v.default_yes() } else { v }
        });
        let mut then = Some(then);
        cx.subscribe_in(&view, window, move |this, _, ev: &ConfirmEvent, window, cx| {
            this.close_modal(window, cx);
            if matches!(ev, ConfirmEvent::Yes) {
                if let Some(then) = then.take() {
                    then(this, window, cx);
                }
            }
        })
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    /// 탭을 닫는다. 아직 실행 중인 세션이면 먼저 확인한다.
    fn request_close(&mut self, tab: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let dead = tab.read(cx).is_dead();
        let tab_title = tab.read(cx).title.clone();
        let close = move |this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>| {
            if let Some(ix) = this.tabs.iter().position(|t| *t == tab) {
                this.close_at(ix, window, cx);
            }
        };
        if dead {
            close(self, window, cx);
        } else {
            let name = tab_title;
            self.confirm(t_args("tabs.closeConfirm", &[("name", &name)]), t("common.close"), Box::new(close), window, cx);
        }
    }

    fn rename_tab(&mut self, tab: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let current = tab.read(cx).title.clone();
        let view = cx.new(|cx| PromptView::new(t("tabs.renameTitle"), &current, cx));
        cx.subscribe_in(&view, window, move |this, _, ev: &PromptEvent, window, cx| {
            if let PromptEvent::Submit(name) = ev {
                if !name.is_empty() {
                    tab.update(cx, |t, _| t.title = name.clone());
                }
            }
            this.close_modal(window, cx);
        })
        .detach();
        window.focus(&view.read(cx).first_focus(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    /// 끊긴 탭의 프로필을 다시 열고, 끊긴 탭은 닫는다.
    fn reconnect(&mut self, tab: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = tab.read(cx).profile.clone() else { return };
        self.open_profile(&p, window, cx);
        if let Some(ix) = self.tabs.iter().position(|t| *t == tab) {
            self.close_at(ix, window, cx);
        }
    }

    fn open_menu(&mut self, pos: gpui::Point<gpui::Pixels>, items: Vec<(String, MenuAction)>, cx: &mut Context<Self>) {
        self.menu = Some(MenuState { pos, items });
        cx.notify();
    }

    fn run_menu(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match action {
            MenuAction::RenameTab(tab) => self.rename_tab(tab, window, cx),
            MenuAction::Reconnect(tab) => self.reconnect(tab, window, cx),
            MenuAction::CloseAll => {
                let live = self.tabs.iter().filter(|t| !t.read(cx).is_dead()).count();
                let close_all = |this: &mut AppView, _window: &mut Window, cx: &mut Context<AppView>| {
                    this.tabs.clear();
                    this.clear_split(cx);
                    this.active = 0;
                    cx.notify();
                };
                if live == 0 {
                    close_all(self, window, cx);
                } else {
                    self.confirm(t_args("tabs.closeAllConfirm", &[("count", &live.to_string())]), t("common.close"), Box::new(close_all), window, cx);
                }
            }
            MenuAction::Separator => {}
            MenuAction::RenameSnippet(i) => {
                let Some(initial) = self.snippets.get(i).map(|s| s.name.clone()) else { return };
                self.ask_text(t("snippet.renameTitle"), t("common.name"), &initial, window, cx, move |this, name, cx| {
                    if let Some(s) = this.snippets.get_mut(i) {
                        s.name = name;
                    }
                    this.persist_snippets();
                    cx.notify();
                });
            }
            MenuAction::ReplaceSnippet(i) => {
                if let Some(command) = self.clipboard_command(cx) {
                    if let Some(s) = self.snippets.get_mut(i) {
                        s.command = command;
                    }
                    self.persist_snippets();
                    cx.notify();
                }
            }
            MenuAction::DeleteSnippet(i) => {
                let Some(name) = self.snippets.get(i).map(|s| s.name.clone()) else { return };
                let then: After = Box::new(move |this, _, cx| {
                    if i < this.snippets.len() {
                        this.snippets.remove(i);
                    }
                    this.persist_snippets();
                    cx.notify();
                });
                self.confirm(t_args("snippet.deleteConfirm", &[("name", &name)]), t("common.delete"), then, window, cx);
            }
            MenuAction::Sftp(view, act) => view.update(cx, |v, cx| v.act(act, cx)),
            MenuAction::SplitAdd(tab) => {
                let Some(active) = self.tabs.get(self.active).cloned() else { return };
                if self.group.is_empty() {
                    self.col_ratio = 0.5;
                    self.row_ratio = 0.5;
                    self.group = vec![active, tab];
                } else {
                    self.group.push(tab);
                }
                self.sync_broadcast(cx);
                cx.notify();
            }
            MenuAction::SplitRemove(tab) => {
                self.leave_split(&tab, cx);
                cx.notify();
            }
            MenuAction::SplitClear => {
                self.clear_split(cx);
                cx.notify();
            }
            MenuAction::ToggleBroadcast => {
                self.broadcast = !self.broadcast;
                self.sync_broadcast(cx);
                cx.notify();
            }
            MenuAction::SplitFlip => {
                self.split_rows = !self.split_rows;
                cx.notify();
            }
            MenuAction::CopyHost(host) => cx.write_to_clipboard(gpui::ClipboardItem::new_string(host)),
            MenuAction::ExportTab(tab) => {
                if let Some(ix) = self.tabs.iter().position(|t| *t == tab) {
                    self.active = ix;
                    self.export_active(window, cx);
                }
            }
            MenuAction::Connect(p) => self.open_profile(&p, window, cx),
            MenuAction::EditNode(node) => match &node {
                Node::Profile(p) => self.show_form(p.clone(), true, "root".into(), window, cx),
                Node::Folder(f) => {
                    let id = f.id.clone();
                    self.ask_text(t("folder.renameTitle"), t("common.name"), &f.name, window, cx, move |this, name, _| {
                        if let Some(f) = this.profiles.find_folder_mut(&id) {
                            f.name = name;
                        }
                        this.persist();
                    });
                }
            },
            MenuAction::DeleteNode(id) => {
                let found = self.profiles.visible_rows().into_iter().find_map(|(_, n)| match n {
                    Node::Profile(p) if p.id == id => Some((p.name.clone(), 0usize, false)),
                    Node::Folder(f) if f.id == id => {
                        let mut ids = Vec::new();
                        profile_ids(n, &mut ids);
                        Some((f.name.clone(), ids.len(), !f.children.is_empty()))
                    }
                    _ => None,
                });
                let (name, count, has_children) = found.unwrap_or_default();
                let msg = if has_children {
                    t_args("delete.confirmWithChildren", &[("name", &name), ("count", &count.to_string())])
                } else {
                    t_args("delete.confirm", &[("name", &name)])
                };
                self.confirm(msg, t("common.delete"), Box::new(move |this, _, cx| this.delete_node(&id, cx)), window, cx);
            }
            MenuAction::AddProfile(parent) => self.show_form(Profile::new("", "ssh"), false, parent, window, cx),
            MenuAction::AddFolder(parent) => {
                self.ask_text(t("folder.newTitle"), t("common.name"), "", window, cx, move |this, name, _| {
                    if let Some(p) = this.profiles.find_folder_mut(&parent) {
                        p.open = true;
                        p.children.push(Node::Folder(Folder { id: profiles::new_id(), name, open: true, children: vec![] }));
                    }
                    this.persist();
                });
            }
        }
        cx.notify();
    }

    /// 제목·라벨·한 줄 입력창을 띄우고, 비어 있지 않게 확인하면 `then`을 실행한다 (기존 `ask`).
    fn ask_text(&mut self, title: String, label: String, initial: &str, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut AppView, String, &mut Context<AppView>) + 'static) {
        let view = cx.new(|cx| PromptView::with(title, label, initial, false, cx));
        let mut then = Some(then);
        cx.subscribe_in(&view, window, move |this, _, ev: &PromptEvent, window, cx| {
            this.close_modal(window, cx);
            if let PromptEvent::Submit(v) = ev {
                let v = v.trim().to_string();
                if !v.is_empty() {
                    if let Some(f) = then.take() {
                        f(this, v, cx);
                    }
                }
            }
        })
        .detach();
        window.focus(&view.read(cx).first_focus(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    /// 프로필·폴더를 지우고, 그 아래 프로필에 저장된 비밀번호도 함께 지운다 (마스터 비밀번호 없이 가능).
    fn delete_node(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut ids = Vec::new();
        for (_, n) in self.profiles.visible_rows() {
            if match n {
                Node::Profile(p) => p.id == id,
                Node::Folder(f) => f.id == id,
            } {
                profile_ids(n, &mut ids);
            }
        }
        self.profiles.remove(id);
        self.persist();
        for sid in ids {
            if let Err(e) = self.secrets.delete(&sid) {
                self.status = Some(e);
            }
        }
        cx.notify();
    }

    /// 탭 `from`을 `to` 자리로 옮긴다 (보던 탭은 그대로 보인다)
    fn move_tab(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let current = self.tabs[self.active].clone();
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        let ix = self.tabs.iter().position(|t| *t == current).unwrap_or(0);
        self.select(ix, window, cx);
    }

    fn select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix;
        self.tab_scroll.scroll_to_item(ix);
        window.focus(&self.tabs[ix].focus_handle(cx), cx);
        if self.sftp_pane {
            self.sync_sftp(window, cx);
        }
        cx.notify();
    }

    fn close_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let was_active = ix == self.active;
        let current = self.tabs.get(self.active).cloned();
        let closing = self.tabs[ix].clone();
        self.leave_split(&closing, cx);
        self.tabs.remove(ix);
        if self.tabs.is_empty() {
            self.active = 0;
            self.menu = None;
            return cx.notify();
        }
        // 활성 탭을 닫으면 가장 마지막 탭이, 아니면 보던 탭이 그대로 활성
        let next = if was_active { self.tabs.len() - 1 } else { current.and_then(|c| self.tabs.iter().position(|t| *t == c)).unwrap_or(0) };
        self.select(next, window, cx);
    }

    fn persist_snippets(&mut self) {
        if !self.snippets_ok {
            self.status = Some(t("snippet.notSaved").into());
            return;
        }
        if let Err(e) = snippets::save(&self.snippets) {
            self.status = Some(t_args("snippet.saveFailed", &[("error", &e)]));
        }
    }

    /// 클립보드의 글. 비었으면 상태줄에 안내하고 None.
    fn clipboard_command(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let text = cx.read_from_clipboard().and_then(|i| i.text()).map(|s| s.replace("\r\n", "\n").trim_end_matches('\n').to_string()).filter(|s| !s.trim().is_empty());
        if text.is_none() {
            self.status = Some(t("snippet.emptyClipboard").into());
            cx.notify();
        }
        text
    }

    /// 클립보드의 글을 이름을 붙여 스니펫으로 저장한다
    fn add_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self.clipboard_command(cx) else { return };
        self.ask_text(t("snippet.nameTitle"), t("common.name"), "", window, cx, move |this, name, cx| {
            this.snippets.push(Snippet { name, command });
            this.persist_snippets();
            cx.notify();
        });
    }

    /// 스니펫을 지금 탭에 입력한다 (Enter는 누르지 않는다). 여러 줄이면 붙여넣기와 같은 확인을 거친다.
    fn insert_snippet(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(sn), Some(tab)) = (self.snippets.get(ix).cloned(), self.tabs.get(self.active).cloned()) else { return };
        tab.update(cx, |v, cx| v.paste_text(&sn.command, cx));
        window.focus(&tab.focus_handle(cx), cx);
    }

    fn persist(&mut self) {
        if !self.profiles_ok {
            self.status = Some(t("app.profilesNotSaved").into());
            return;
        }
        // 성공해도 상태줄의 다른 문구는 그대로 둔다 (기존은 실패할 때만 갱신한다)
        if let Err(e) = profiles::save(&self.profiles) {
            self.status = Some(t_args("profile.saveFailed", &[("error", &e)]));
        }
    }

    fn show_form(&mut self, profile: Profile, editing: bool, parent: String, window: &mut Window, cx: &mut Context<Self>) {
        let usage = self.profiles.icon_usage();
        let form = cx.new(|cx| ProfileForm::new(profile, editing, usage, cx));
        cx.subscribe_in(&form, window, move |this, _, ev: &FormEvent, window, cx| {
            match ev {
                FormEvent::Cancelled => {}
                // 받은 아이콘 파일을 지웠다: 쓰던 프로필을 기본 아이콘으로 되돌리고 저장한다 (창은 그대로 둔다)
                FormEvent::ReleaseIcon(file) => {
                    if this.profiles.release_icon(file) {
                        this.persist();
                    }
                    return;
                }
                FormEvent::Saved(p, password, clear) => {
                    if !this.profiles.replace_profile(p) {
                        if let Some(f) = this.profiles.find_folder_mut(&parent) {
                            f.open = true;
                            f.children.push(Node::Profile(p.clone()));
                        }
                    }
                    this.persist();
                    let id = p.id.clone();
                    if *clear {
                        if let Err(e) = this.secrets.delete(&id) {
                            this.status = Some(e);
                        }
                    }
                    if let Some(pw) = password.clone() {
                        // 이 창을 닫은 뒤 마스터 비밀번호 창이 뜨도록 close_modal 다음에 예약한다
                        this.close_modal(window, cx);
                        this.with_unlock(
                            window,
                            cx,
                            Box::new(move |this, _, cx| {
                                // 마스터 비밀번호 입력을 취소해 잠겨 있으면 프로필만 저장된 채 안내한다
                                if !this.secrets.is_unlocked() {
                                    this.status = Some(t("vault.notSaved"));
                                } else if let Err(e) = this.secrets.save(&id, &pw) {
                                    this.status = Some(t_args("vault.saveFailed", &[("error", &e)]));
                                }
                                cx.notify();
                            }),
                        );
                        return;
                    }
                }
            }
            this.close_modal(window, cx);
        })
        .detach();
        window.focus(&form.focus_handle(cx), cx);
        self.modal = Some(form.into());
        cx.notify();
    }

    /// 잠금이 풀려 있으면 바로, 아니면 마스터 비밀번호를 묻고(정하고) 난 뒤(취소해도) `then`을 실행한다.
    /// 흐름은 기존 앱과 같다: 마스터가 없으면 입력창 두 번으로 정하고, 있으면 맞을 때까지 묻는다.
    fn with_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>, then: After) {
        if self.secrets.is_unlocked() {
            return then(self, window, cx);
        }
        match self.secrets.exists() {
            Ok(true) => self.unlock_loop(None, then, window, cx),
            Ok(false) => self.setup_loop(None, then, window, cx),
            Err(e) => {
                self.status = Some(e);
                then(self, window, cx)
            }
        }
    }

    fn setup_loop(&mut self, error: Option<String>, then: After, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_new_master(
            t("vault.setupTitle"),
            error,
            window,
            cx,
            Box::new(move |this, pw, window, cx| {
                let Some(pw) = pw else { return then(this, window, cx) };
                match this.secrets.setup(&pw) {
                    Ok(()) => then(this, window, cx),
                    // 8자 미만 같은 입력 오류는 처음 창부터 다시 묻는다
                    Err(e) => this.setup_loop(Some(t_args("vault.failed", &[("error", &e)])), then, window, cx),
                }
            }),
        );
    }

    fn unlock_loop(&mut self, error: Option<String>, then: After, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_input_ext(t("vault.unlockTitle"), t("vault.masterLabel"), String::new(), true, vec![t("vault.unlockNote")], error, window, cx, move |this, pw, window, cx| {
            let Some(pw) = pw else { return then(this, window, cx) };
            match this.secrets.unlock(&pw) {
                Ok(()) => then(this, window, cx),
                Err(e) => this.unlock_loop(Some(t_args("vault.failed", &[("error", &e)])), then, window, cx),
            }
        });
    }

    /// 마스터 비밀번호를 새로 정한다 (입력창 두 번). 취소하면 None. 두 입력이 다르면 오류와 함께 처음부터 다시 묻는다.
    fn ask_new_master(
        &mut self,
        title: String,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: Box<dyn FnOnce(&mut AppView, Option<String>, &mut Window, &mut Context<AppView>)>,
    ) {
        let notes = vec![t("vault.noteLength"), t("vault.noteLost")];
        let again_title = title.clone();
        self.ask_input_ext(title, t("vault.masterLabel"), String::new(), true, notes, error, window, cx, move |this, pw, window, cx| {
            let Some(pw) = pw else { return then(this, None, window, cx) };
            let retry_title = again_title.clone();
            this.ask_input(again_title, t("vault.confirmLabel"), true, window, cx, move |this, again, window, cx| match again {
                None => then(this, None, window, cx),
                Some(a) if a == pw => then(this, Some(pw), window, cx),
                Some(_) => this.ask_new_master(retry_title, Some(t("vault.mismatch")), window, cx, then),
            });
        });
    }

    fn on_edit_event(&mut self, ev: crate::edit::EditEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            crate::edit::EditEvent::Status { name, error } => {
                match self.active_sftp(cx) {
                    Some(v) => v.update(cx, |v, cx| v.edit_status(&name, error.as_deref(), cx)),
                    None => {
                        self.status = error.map(|e| t_args("sftp.edit.failed", &[("name", &name), ("error", &e)]));
                        cx.notify();
                    }
                }
            }
            crate::edit::EditEvent::Confirm { name, conflict, reply } => {
                let (title, body, ok) = if conflict {
                    (t("sftp.edit.conflictTitle"), t_args("sftp.edit.conflictBody", &[("name", &name)]), t("sftp.overwrite"))
                } else {
                    (t("sftp.edit.confirmTitle"), t_args("sftp.edit.confirmBody", &[("name", &name)]), t("sftp.upload"))
                };
                let options = vec![("cancel".to_string(), t("common.cancel"), Opt::Cancel), ("upload".to_string(), ok, Opt::Ok)];
                // 취소(또는 창이 닫힘)면 reply가 버려져 올리지 않는다
                self.choose_dialog(title, vec![body], options, Box::new(move |this, v, _, cx| {
                    if v == "upload" {
                        let _ = reply.send(true);
                    } else if let Some(view) = this.active_sftp(cx) {
                        view.update(cx, |view, cx| view.edit_skipped(&name, cx));
                    }
                }), window, cx);
            }
        }
    }

    /// 지금 탭의 터미널 내용(스크롤백 포함)을 텍스트 파일로 저장한다.
    /// 제목 + 본문 + 버튼들. 고른 버튼의 값으로 `then`을 실행한다 (Esc는 취소 값).
    fn choose_dialog(&mut self, title: String, lines: Vec<String>, options: Vec<(String, String, Opt)>, then: Box<dyn FnOnce(&mut AppView, String, &mut Window, &mut Context<AppView>)>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| ChooseView::new(title, lines, options, cx));
        let mut then = Some(then);
        cx.subscribe_in(&view, window, move |this, _, ev: &ChooseEvent, window, cx| {
            let ChooseEvent::Picked(v) = ev;
            this.close_modal(window, cx);
            if let Some(f) = then.take() {
                f(this, v.clone(), window, cx);
            }
        })
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    /// SFTP 권한 창. 적용하면 Some(새 권한), 취소하면 None으로 `then`을 부른다.
    fn perms_dialog(&mut self, title: String, mode: u32, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut AppView, Option<u32>, &mut Window, &mut Context<AppView>) + 'static) {
        let view = cx.new(|cx| PermsView::new(title, mode, cx));
        let mut then = Some(then);
        cx.subscribe_in(&view, window, move |this, _, ev: &PermsEvent, window, cx| {
            this.close_modal(window, cx);
            if let Some(f) = then.take() {
                f(this, if let PermsEvent::Apply(m) = ev { Some(*m) } else { None }, window, cx);
            }
        })
        .detach();
        window.focus(&view.read(cx).first_focus(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    /// 탭 내용 저장: 범위를 고르고 → 저장 대화상자 `{이름}_{YYYYMMDD_HHmm}.txt`. 어느 쪽에서든 취소할 수 있다.
    fn export_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let (lines, title) = {
            let t = tab.read(cx);
            (t.export_lines(), t.title.clone())
        };
        let view = cx.new(|cx| SaveRangeView::new(lines.len(), 1000, cx));
        cx.subscribe_in(&view, window, move |this, _, ev: &SaveRangeEvent, window, cx| {
            this.close_modal(window, cx);
            if let SaveRangeEvent::Done(last) = ev {
                this.save_text(&title, crate::buffer::join(&lines, *last), window, cx);
            }
        })
        .detach();
        window.focus(&view.read(cx).first_focus(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    fn save_text(&mut self, title: &str, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("{}_{}.txt", crate::buffer::safe_file_name(title), chrono::Local::now().format("%Y%m%d_%H%M"));
        let dir = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            if let Err(e) = std::fs::write(&path, text) {
                let msg = t_args("app.saveFailed", &[("path", &path.display().to_string()), ("error", &e.to_string())]);
                // 실패는 확인 창으로 알린다 (기존 앱과 같다)
                this.update_in(cx, |this, window, cx| this.confirm(msg, t("common.close"), Box::new(|_, _, _| {}), window, cx)).ok();
            }
        })
        .detach();
    }

    /// 화면에 보이는 탭들: 지금 탭이 묶음에 있으면 묶음 전체, 아니면 지금 탭만 (묶음은 기억해 둔다)
    fn visible_tabs(&self) -> Vec<Entity<TerminalView>> {
        match self.tabs.get(self.active) {
            Some(a) if self.group.contains(a) => self.group.clone(),
            Some(a) => vec![a.clone()],
            None => Vec::new(),
        }
    }

    /// 동시 입력 표시를 묶음의 각 탭에 알린다
    fn sync_broadcast(&mut self, cx: &mut Context<Self>) {
        for tab in self.tabs.clone() {
            let on = self.broadcast && self.group.contains(&tab);
            if tab.read(cx).bcast != on {
                tab.update(cx, |t, _| t.bcast = on);
            }
        }
    }

    fn clear_split(&mut self, cx: &mut Context<Self>) {
        self.group.clear();
        self.broadcast = false;
        self.col_ratio = 0.5;
        self.row_ratio = 0.5;
        self.sync_broadcast(cx);
    }

    /// 묶음에서 탭을 뺀다. 한 칸만 남으면 묶음이 없어진다.
    fn leave_split(&mut self, tab: &Entity<TerminalView>, cx: &mut Context<Self>) {
        self.group.retain(|t| t != tab);
        if self.group.len() < 2 {
            self.clear_split(cx);
        } else {
            self.sync_broadcast(cx);
        }
        tab.update(cx, |t, _| t.bcast = false);
    }

    /// 터미널 영역: 한 칸이면 지금 탭만, 묶음이면 2~4칸 격자(칸 사이 경계를 끌어 크기를 바꾼다)
    fn terms(&mut self, term_bg: u32, cx: &mut Context<Self>) -> gpui::Div {
        use gpui::{AnyElement, relative};
        let vis = self.visible_tabs();
        let n = vis.len();
        let split = n > 1;
        let bounds = self.terms_bounds.clone();
        let root = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .child(gpui::canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().top_0().bottom_0().right_0().left_0());
        // 왼쪽 여백(칸마다): 사이드바 크기 조절 손잡이(터미널 쪽으로 3px 겹침)를 글씨에서 떼어 놓는다
        if !split {
            return root.when_some(vis.first().cloned(), |d, t| d.child(div().size_full().pl(px(8.)).child(t)));
        }
        let (c, r) = (self.col_ratio, self.row_ratio);
        let bc = self.broadcast;
        let active = self.tabs.get(self.active).cloned();
        let cells: Vec<AnyElement> = vis
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let focus = active.as_ref() == Some(tab);
                let tab_ix = self.tabs.iter().position(|t| t == tab).unwrap_or(0);
                div()
                    .id(("pane", i))
                    .relative()
                    .size_full()
                    .pl(px(8.))
                    .overflow_hidden()
                    .bg(rgb(term_bg))
                    .child(tab.clone())
                    // 테두리는 터미널(스크롤바 포함) 위에 얹는다: 포커스된 칸은 accent, 동시 입력 중이면 모든 칸이 danger
                    .when(focus || bc, |d| d.child(div().absolute().top_0().left_0().right(px(1.)).bottom(px(1.)).border_2().border_color(rgb(if bc { danger() } else { accent() }))))
                    // 칸을 누르면(어느 버튼이든) 그 탭이 활성이 된다 (터미널 안의 클릭보다 먼저)
                    .capture_any_mouse_down(cx.listener(move |this, _ev: &gpui::MouseDownEvent, window, cx| {
                        if this.active != tab_ix {
                            this.select(tab_ix, window, cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        let mut cells: Vec<Option<AnyElement>> = cells.into_iter().map(Some).collect();
        let mut cell = |i: usize| cells[i].take().unwrap();
        // 경계: 얇은 선 (끌면 비율이 바뀌고, 더블클릭하면 반반)
        let gutter = |id: &'static str, vertical: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_none()
                .bg(rgb(line()))
                .hover(|s| s.bg(rgb(accent())))
                .when(vertical, |d| d.w(px(4.)).h_full().cursor_col_resize())
                .when(!vertical, |d| d.h(px(4.)).w_full().cursor_row_resize())
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        if vertical {
                            this.col_ratio = 0.5;
                        } else {
                            this.row_ratio = 0.5;
                        }
                    } else {
                        this.gutter = Some(vertical);
                    }
                    cx.notify();
                }))
        };
        // 크기 비율을 가진 칸 / 남는 자리를 채우는 칸
        let wide = |el: AnyElement, w: f32| div().flex_none().w(relative(w)).min_w_0().overflow_hidden().child(el);
        let tall = |el: AnyElement, h: f32| div().flex_none().h(relative(h)).min_h_0().overflow_hidden().child(el);
        let rest = |el: AnyElement| div().flex_1().min_w_0().min_h_0().overflow_hidden().child(el);
        let rows = self.split_rows;
        let body: AnyElement = match (n, rows) {
            (2, false) => div().size_full().flex().flex_row().child(wide(cell(0), c)).child(gutter("gv", true, cx)).child(rest(cell(1))).into_any_element(),
            (2, true) => div().size_full().flex().flex_col().child(tall(cell(0), r)).child(gutter("gh", false, cx)).child(rest(cell(1))).into_any_element(),
            // 3칸 좌우 배열: 위 두 칸 + 가로로 이어진 아래 칸
            (3, false) => {
                let top = div().flex_none().h(relative(r)).w_full().flex().flex_row().child(wide(cell(0), c)).child(gutter("gv", true, cx)).child(rest(cell(1)));
                div().size_full().flex().flex_col().child(top).child(gutter("gh", false, cx)).child(rest(cell(2))).into_any_element()
            }
            // 3칸 위아래 배열: 세로로 이어진 왼쪽 칸 + 오른쪽 위아래 두 칸
            (3, true) => {
                let right = div().flex_1().min_w_0().h_full().flex().flex_col().child(tall(cell(1), r)).child(gutter("gh", false, cx)).child(rest(cell(2)));
                div().size_full().flex().flex_row().child(wide(cell(0), c)).child(gutter("gv", true, cx)).child(right).into_any_element()
            }
            _ => {
                // 4칸: 경계는 위·아래로 나뉘지 않고 한 줄씩 전체를 가로지른다 (칸 사이는 빈 틈, 경계는 그 위에 얹는다)
                let top = div().flex_none().h(relative(r)).w_full().flex().flex_row().child(wide(cell(0), c)).child(div().flex_none().w(px(4.)).h_full()).child(rest(cell(1)));
                let bottom = div().flex_1().min_h_0().w_full().flex().flex_row().child(wide(cell(2), c)).child(div().flex_none().w(px(4.)).h_full()).child(rest(cell(3)));
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(top)
                    .child(div().flex_none().h(px(4.)).w_full())
                    .child(bottom)
                    .child(gutter("gv", true, cx).absolute().top_0().left(relative(c)))
                    .child(gutter("gh", false, cx).absolute().left_0().top(relative(r)))
                    .into_any_element()
            }
        };
        root.child(body)
    }

    /// 앱 단축키. 처리했으면 true (그 키는 터미널로 가지 않는다). 이 창이 포커스일 때만 동작한다.
    fn app_shortcut(&mut self, k: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &k.modifiers;
        if !window.is_window_active() || m.platform {
            return false;
        }
        // 대화상자나 메뉴가 떠 있으면 그쪽 것이다
        if self.modal.is_some() || self.menu.is_some() {
            return false;
        }
        // 탭 단축키. 셸이 쓰는 Ctrl+글자·Alt+글자와 겹치지 않게 Ctrl+Shift+글자, Ctrl+Tab, Alt+숫자만 쓴다.
        let n = self.tabs.len();
        if m.control && !m.alt && !self.tabs.is_empty() && k.key == "tab" {
            let next = if m.shift { (self.active + n - 1) % n } else { (self.active + 1) % n };
            self.select(next, window, cx);
            return true;
        }
        if m.control && m.shift && !m.alt {
            match k.key.as_str() {
                "t" => {
                    self.quick_connect(window, cx);
                    return true;
                }
                "w" => {
                    let Some(tab) = self.tabs.get(self.active).cloned() else { return false };
                    self.request_close(tab, window, cx);
                    return true;
                }
                _ => {}
            }
        }
        if m.alt && !m.control && !m.shift {
            if let Some(ix) = k.key.parse::<usize>().ok().filter(|d| (1..=9).contains(d)).map(|d| d - 1) {
                if ix < n {
                    self.select(ix, window, cx);
                    return true;
                }
            }
        }
        if m.alt || m.shift {
            return false;
        }
        if m.control && k.key == "," {
            self.show_settings(window, cx);
            return true;
        }
        if !m.control && k.key == "f2" && self.sidebar_open && self.sftp_pane {
            if let Some(view) = self.active_sftp(cx) {
                return view.update(cx, |v, cx| v.rename_selected(cx));
            }
        }
        // 세션 목록: 선택한 행의 편집 창 (목록에 포커스가 있을 때만. 터미널 프로그램의 F2는 건드리지 않는다)
        if !m.control && k.key == "f2" && self.sidebar_open && !self.sftp_pane && !self.snip_pane && self.list_focus.is_focused(window) {
            let Some(id) = self.selected_node.clone() else { return false };
            let found = self.profiles.visible_rows().into_iter().map(|(_, n)| n.clone()).find(|n| match n {
                Node::Profile(p) => p.id == id,
                Node::Folder(f) => f.id == id,
            });
            if let Some(node) = found {
                self.run_menu(MenuAction::EditNode(node), window, cx);
                return true;
            }
        }
        false
    }

    /// 지금 탭의 SFTP 패널
    fn active_sftp(&self, _cx: &gpui::App) -> Option<Entity<SftpView>> {
        let tab = self.tabs.get(self.active)?;
        self.sftp_views.iter().find(|(t, _)| t == tab).map(|(_, v)| v.clone())
    }

    /// 사이드바에 SFTP 패널을 보인다 (SSH 탭일 때만)
    fn show_sftp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = true;
        self.snip_pane = false;
        self.sftp_pane = true;
        self.sync_sftp(window, cx);
        cx.notify();
    }

    /// 패널이 보이는 중이면 지금 탭의 패널을 준비해 새로 읽는다. SSH 탭이 아니면 세션 목록으로 돌아간다.
    fn sync_sftp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active).cloned() else {
            self.sftp_pane = false;
            return;
        };
        if !tab.read(cx).is_ssh() {
            self.sftp_pane = false;
            return;
        }
        if let Some(v) = self.active_sftp(cx) {
            v.update(cx, |v, cx| v.activated(cx));
            return;
        }
        let edit = crate::sftp_view::EditCtx { tx: self.edit_tx.clone(), key: tab.read(cx).edit_key.clone(), cancels: tab.read(cx).edit_cancels.clone() };
        let view = cx.new(|cx| SftpView::new(tab.clone(), edit, cx));
        cx.subscribe_in(&view, window, |this, view, ev: &SftpEvent, window, cx| match ev {
            SftpEvent::Menu(pos, items) => {
                let items = items.iter().map(|(l, a)| if matches!(a, SftpAct::Separator) { (String::new(), MenuAction::Separator) } else { (l.clone(), MenuAction::Sftp(view.clone(), a.clone())) }).collect();
                this.open_menu(*pos, items, cx);
            }
            SftpEvent::Confirm { message, ok, then } => {
                let (view, then) = (view.clone(), then.clone());
                this.confirm(message.clone(), ok.clone(), Box::new(move |_, _, cx| view.update(cx, |v, cx| then.call(v, String::new(), cx))), window, cx);
            }
            SftpEvent::Choose { title, lines, options, then } => {
                let (view, then) = (view.clone(), then.clone());
                this.choose_dialog(title.clone(), lines.clone(), options.clone(), Box::new(move |_, v, _, cx| view.update(cx, |view, cx| then.call(view, v, cx))), window, cx);
            }
            SftpEvent::Perms { title, mode, then } => {
                let (view, then) = (view.clone(), then.clone());
                this.perms_dialog(title.clone(), *mode, window, cx, move |_, m, _, cx| {
                    if let Some(m) = m {
                        view.update(cx, |v, cx| then.call(v, format!("{m:o}"), cx));
                    }
                });
            }
            SftpEvent::Prompt { title, label, initial, then } => {
                let (view, then) = (view.clone(), then.clone());
                this.ask_input_ext(title.clone(), label.clone(), initial.clone(), false, Vec::new(), None, window, cx, move |_, answer, _, cx| {
                    if let Some(a) = answer {
                        view.update(cx, |v, cx| then.call(v, a, cx));
                    }
                });
            }
        })
        .detach();
        // 설정에서 켜 두었으면 처음부터 터미널 위치를 따라간다
        if cx.global::<Look>().settings.sftp_follow {
            view.update(cx, |v, cx| v.enable_follow(cx));
        }
        self.sftp_views.push((tab, view));
    }

    fn vault_info(&self) -> VaultInfo {
        VaultInfo { exists: matches!(self.secrets.exists(), Ok(true)), unlocked: self.secrets.is_unlocked(), count: self.secrets.ids().len() }
    }

    /// 비밀번호 저장소 작업이 끝났다: 열려 있는 설정 창에 상태와 결과를 알린다 (없으면 상태줄에)
    fn vault_done(&mut self, msg: String, cx: &mut Context<Self>) {
        let info = self.vault_info();
        match self.settings_form.clone() {
            Some(f) => f.update(cx, |f, cx| f.set_vault(info, Some(msg), cx)),
            None => self.status = Some(msg),
        }
        cx.notify();
    }

    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = cx.global::<Look>().settings.clone();
        let info = self.vault_info();
        let form = cx.new(|cx| SettingsForm::new(current, info, cx));
        cx.subscribe_in(&form, window, |this, _, ev: &SettingsEvent, window, cx| {
            match ev {
                SettingsEvent::Changed(s) => return this.apply_settings((**s).clone(), cx),
                // 설정 창 위에 대화상자를 띄운다. 그 대화상자를 닫으면 설정 창으로 돌아온다.
                SettingsEvent::ChangeMaster => {
                    this.under = this.modal.take();
                    return this.change_master(window, cx);
                }
                SettingsEvent::ResetVault => {
                    this.under = this.modal.take();
                    return this.confirm(
                        t("settings.vault.resetConfirm"),
                        t("settings.vault.reset"),
                        Box::new(|this, _, cx| {
                            let msg = match this.secrets.reset() {
                                Ok(()) => t("settings.vault.resetDone"),
                                Err(e) => e,
                            };
                            this.vault_done(msg, cx);
                        }),
                        window,
                        cx,
                    );
                }
                SettingsEvent::Closed => this.settings_form = None,
            }
            this.close_modal(window, cx);
        })
        .detach();
        window.focus(&form.focus_handle(cx), cx);
        self.settings_form = Some(form.clone());
        self.modal = Some(form.into());
        cx.notify();
    }

    /// 마스터 비밀번호 바꾸기: 지금 것을 받고, 새 것을 두 번 받은 뒤 바꾼다 (현재 것의 검증은 바꿀 때 한다).
    fn change_master(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.secrets.exists(), Ok(true)) {
            self.status = Some(t("vault.noVault"));
            return cx.notify();
        }
        self.ask_input(t("settings.vault.oldTitle"), t("settings.vault.oldLabel"), true, window, cx, move |this, old, window, cx| {
            let Some(old) = old else { return };
            this.ask_new_master(
                t("settings.vault.newTitle"),
                None,
                window,
                cx,
                Box::new(move |this, new, _, cx| {
                    let Some(new) = new else { return };
                    let msg = match this.secrets.change_master(&old, &new) {
                        Ok(()) => t("settings.vault.changed"),
                        Err(e) => t_args("vault.failed", &[("error", &e)]),
                    };
                    this.vault_done(msg, cx);
                }),
            );
        });
    }

    /// 설정을 적용(색·글꼴은 열린 탭에 바로)하고 파일에 저장한다.
    fn apply_settings(&mut self, s: settings::Settings, cx: &mut Context<Self>) {
        let dark = match s.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => !matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight),
        };
        self.status = settings::save(&s).err();
        // 스크롤백은 열린 탭에도 바로 적용한다
        for tab in &self.tabs {
            tab.update(cx, |t, _| t.set_scrollback(s.scrollback as usize));
        }
        cx.set_global(Look::new(s, dark));
        cx.notify();
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = self.under.take();
        match (&self.modal, &self.settings_form) {
            (Some(_), Some(f)) => window.focus(&f.focus_handle(cx), cx),
            _ => {
                if let Some(tab) = self.tabs.get(self.active) {
                    window.focus(&tab.focus_handle(cx), cx);
                }
            }
        }
        cx.notify();
    }

    /// 세로쓰기 글자 (한글은 똑바로 쌓고 영문은 눕힌다)
    fn stacked(text: &str, size: f32, arial: bool) -> gpui::Canvas<()> {
        crate::vtext::vertical_text(text, size, rgb(crate::widgets::text()).into(), arial)
    }

    /// 세션 목록의 키: ↑/↓ 선택 이동, ←/→ 폴더 접기·펼치기, Enter 접속(폴더는 접기·펼치기).
    fn session_list_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<Node> = self.profiles.visible_rows().into_iter().map(|(_, n)| n.clone()).collect();
        let cur = rows.iter().position(|n| {
            let id = match n {
                Node::Folder(f) => &f.id,
                Node::Profile(p) => &p.id,
            };
            self.selected_node.as_ref() == Some(id)
        });
        match (key, cur.map(|i| &rows[i])) {
            ("up" | "down", _) => {
                let Some(i) = crate::sftp_view::step(cur, rows.len(), key == "down") else { return };
                self.selected_node = Some(match &rows[i] {
                    Node::Folder(f) => f.id.clone(),
                    Node::Profile(p) => p.id.clone(),
                });
                self.list_scroll.scroll_to_item(i);
            }
            ("enter", Some(Node::Profile(p))) => self.open_profile(p, window, cx),
            ("enter" | "left" | "right", Some(Node::Folder(f))) => {
                let open = match key {
                    "left" => false,
                    "right" => true,
                    _ => !f.open,
                };
                if open == f.open {
                    return;
                }
                if let Some(folder) = self.profiles.find_folder_mut(&f.id) {
                    folder.open = open;
                }
                self.persist();
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn sidebar(&mut self, ssh_active: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<(usize, Node)> = self.profiles.visible_rows().into_iter().map(|(d, n)| (d, n.clone())).collect();
        // 왼쪽 세로 탭 줄(26px): 세션 / SFTP(SSH 탭일 때만), 맨 아래 버전
        let side_tab = |id: &'static str, label: String, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w_full()
                .min_h(px(58.))
                .py(px(12.))
                .px(px(4.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(rgb(text()))
                .bg(if on { rgb(panel_bg()) } else { rgb(side_bg()) })
                .when(on, |d| d.border_r_2().border_color(rgb(accent())))
                .when(!on, |d| d.opacity(0.65).hover(|s| s.opacity(1.)))
                .child(Self::stacked(&label, 12., true))
        };
        let side = div()
            .flex_none()
            .w(px(26.))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(side_bg()))
            .border_r_1()
            .border_color(rgb(line()))
            .child(side_tab("side-sessions", t("side.sessions"), !self.sftp_pane && !self.snip_pane).on_click(cx.listener(|this, _, _, cx| {
                // 이미 보던 탭을 다시 누르면 접고, 접힌 상태에서(또는 다른 패널을 보다가) 누르면 펼쳐 보인다
                if this.sidebar_open && !this.sftp_pane && !this.snip_pane {
                    this.sidebar_open = false;
                } else {
                    this.sidebar_open = true;
                    this.sftp_pane = false;
                    this.snip_pane = false;
                }
                cx.notify();
            })))
            .when(ssh_active, |d| {
                d.child(side_tab("side-sftp", t("side.sftp"), self.sftp_pane).on_click(cx.listener(|this, _, window, cx| {
                    if this.sidebar_open && this.sftp_pane {
                        this.sidebar_open = false;
                        cx.notify();
                    } else {
                        this.show_sftp(window, cx);
                    }
                })))
            })
            .child(side_tab("side-snippets", t("side.snippets"), self.snip_pane).on_click(cx.listener(|this, _, _, cx| {
                if this.sidebar_open && this.snip_pane {
                    this.sidebar_open = false;
                } else {
                    this.sidebar_open = true;
                    this.sftp_pane = false;
                    this.snip_pane = true;
                }
                cx.notify();
            })))
            .child(
                div()
                    .mt_auto()
                    .pb(px(6.))
                    .flex()
                    .justify_center()
                    .text_size(px(10.))
                    .opacity(0.45)
                    .child(Self::stacked(&format!("v{}", env!("CARGO_PKG_VERSION")), 10., false)),
            );
        if !self.sidebar_open {
            return div().flex().flex_row().h_full().flex_none().child(side);
        }

        let root_hint = matches!(&self.drop_hint, Some((h, _)) if h == "root");
        let list = div()
            .id("profile-list")
            .track_focus(&self.list_focus)
            .flex_1()
            .min_h_0()
            .py(px(4.))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if !ev.keystroke.modifiers.modified() {
                    this.session_list_key(&ev.keystroke.key, window, cx);
                }
            }))
            .when(root_hint, |d| d.border_1().border_color(rgb(accent())))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                let items = vec![(t("menu.addProfile"), MenuAction::AddProfile("root".into())), (t("menu.addFolder"), MenuAction::AddFolder("root".into()))];
                this.open_menu(ev.position, items, cx);
            }))
            .children(rows.into_iter().enumerate().map(|(i, (depth, node))| {
                let (id, title, open, has_children) = match &node {
                    Node::Folder(f) => (f.id.clone(), f.name.clone(), f.open, !f.children.is_empty()),
                    Node::Profile(p) => (p.id.clone(), p.name.clone(), false, false),
                };
                let icon: gpui::AnyElement = match &node {
                    Node::Folder(_) => div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().w(px(12.)).flex().justify_center().child(if open { "▾" } else { "▸" }))
                        .child(div().w(px(16.)).flex().justify_center().child(if open { "📂" } else { "📁" }))
                        .into_any_element(),
                    // 폴더의 화살표 자리를 비워 두어 폴더와 프로필의 아이콘·이름이 같은 세로선에 선다
                    Node::Profile(p) => div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().w(px(12.)))
                        .child(div().w(px(16.)).flex().justify_center().child(crate::icons::icon_element(p.icon().as_ref(), if p.is_ssh() { "🔐" } else { "💻" }, 13.)))
                        .into_any_element(),
                };
                let admin = matches!(&node, Node::Profile(p) if p.admin == Some(true));
                let open_id = id.clone();
                let open_node = node.clone();
                let is_folder = matches!(node, Node::Folder(_));
                let first_ok = is_folder && open && has_children;
                let hint = self.drop_hint.as_ref().filter(|(h, _)| *h == id).map(|(_, p)| *p);
                let sel = self.selected_node.as_deref() == Some(id.as_str());
                let (drag_id, hover_id, drop_id, sel_id) = (id.clone(), id.clone(), id.clone(), id.clone());
                let ghost = title.clone();
                let menu_items: Vec<(String, MenuAction)> = match &node {
                    Node::Folder(f) => vec![
                        (t("menu.addProfile"), MenuAction::AddProfile(f.id.clone())),
                        (t("menu.addFolder"), MenuAction::AddFolder(f.id.clone())),
                        (String::new(), MenuAction::Separator),
                        (t("menu.edit"), MenuAction::EditNode(node.clone())),
                        (String::new(), MenuAction::Separator),
                        (t("menu.delete"), MenuAction::DeleteNode(f.id.clone())),
                    ],
                    Node::Profile(p) => vec![
                        (t("menu.connect"), MenuAction::Connect(p.clone())),
                        (String::new(), MenuAction::Separator),
                        (t("menu.edit"), MenuAction::EditNode(node.clone())),
                        (String::new(), MenuAction::Separator),
                        (t("menu.delete"), MenuAction::DeleteNode(p.id.clone())),
                    ],
                };
                div()
                    .id(("row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .py(px(3.))
                    // 선택 줄(왼쪽 2px)만큼 여백을 줄여 내용이 밀리지 않게 한다
                    .pl(px(8. + 20. * depth as f32 - if sel { 2. } else { 0. }))
                    .pr(px(8.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(rgb(text()))
                    .when(sel, |d| d.bg(rgb(selected())).border_l_2().border_color(rgb(accent())))
                    .when(!sel, |d| d.hover(|s| s.bg(rgb(hover()))))
                    .when(hint == Some(profiles::DropPos::Before), |d| d.border_t_2().border_color(rgb(accent())))
                    .when(matches!(hint, Some(profiles::DropPos::After | profiles::DropPos::First)), |d| d.border_b_2().border_color(rgb(accent())))
                    .when(hint == Some(profiles::DropPos::Inside), |d| d.bg(rgb(selected())).border_1().border_color(rgb(accent())))
                    .on_drag(DraggedNode(drag_id, ghost.clone()), move |d, _, _, cx| {
                        let name = d.1.clone();
                        cx.new(|_| TabGhost(name))
                    })
                    .on_drag_move(cx.listener(move |this, ev: &gpui::DragMoveEvent<DraggedNode>, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let rel = f32::from(ev.event.position.y - ev.bounds.origin.y) / f32::from(ev.bounds.size.height).max(1.);
                        let pos = if is_folder {
                            if rel < 0.25 {
                                profiles::DropPos::Before
                            } else if rel > 0.75 {
                                if first_ok { profiles::DropPos::First } else { profiles::DropPos::After }
                            } else {
                                profiles::DropPos::Inside
                            }
                        } else if rel < 0.5 {
                            profiles::DropPos::Before
                        } else {
                            profiles::DropPos::After
                        };
                        let next = Some((hover_id.clone(), pos));
                        if this.drop_hint != next {
                            this.drop_hint = next;
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &DraggedNode, _, cx| {
                        let pos = match this.drop_hint.take() {
                            Some((h, p)) if h == drop_id => p,
                            _ => profiles::DropPos::After,
                        };
                        if this.profiles.move_node(&d.0, &drop_id, pos) {
                            this.persist();
                        }
                        cx.notify();
                    }))
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                            .when(admin, |d| d.child(div().flex_none().ml(px(5.)).opacity(0.75).child(crate::icons::icon_element(Some(&crate::icons::Icon::Fa { name: "fas fa-shield".into() }), "", 11.)))),
                    )
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_menu(ev.position, menu_items.clone(), cx)
                    }))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        this.selected_node = Some(sel_id.clone());
                        cx.notify();
                        match &open_node {
                            Node::Folder(_) => {
                                if let Some(f) = this.profiles.find_folder_mut(&open_id) {
                                    f.open = !f.open;
                                }
                                this.persist();
                            }
                            Node::Profile(p) => {
                                if ev.click_count() >= 2 {
                                    this.open_profile(p, window, cx)
                                }
                            }
                        }
                    }))
            }))
            // 트리의 빈 곳: 여기에 놓으면 루트 맨 끝으로 간다
            .child(
                div()
                    .id("tree-empty")
                    .flex_1()
                    .min_h(px(12.))
                    .on_drag_move(cx.listener(|this, ev: &gpui::DragMoveEvent<DraggedNode>, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let next = Some(("root".to_string(), profiles::DropPos::Inside));
                        if this.drop_hint != next {
                            this.drop_hint = next;
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(|this, d: &DraggedNode, _, cx| {
                        this.drop_hint = None;
                        if this.profiles.move_node(&d.0, "root", profiles::DropPos::Inside) {
                            this.persist();
                        }
                        cx.notify();
                    })),
            );

        // 하단 상태줄: 접속 중, 실패 등 (항상 위험색, 작은 글자)
        let status = div().flex_none().px(px(8.)).py(px(4.)).min_h(px(18.)).text_size(px(10.)).opacity(0.8).text_color(rgb(danger())).child(self.status.clone().unwrap_or_default());

        // 스니펫 패널: 위에 추가 버튼, 가운데 목록(누르면 입력), 아래 안내
        let snip_list = div()
            .id("snippet-list")
            .flex_1()
            .min_h_0()
            .py(px(4.))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .when(self.snippets.is_empty(), |d| d.child(div().px(px(10.)).py(px(8.)).text_size(px(11.)).opacity(0.6).children(t("snippet.empty").lines().map(|l| div().child(l.to_string())).collect::<Vec<_>>())))
            .children(self.snippets.iter().enumerate().map(|(i, s)| {
                let mut lines = s.command.lines();
                let first = lines.next().unwrap_or("").to_string();
                let preview = if lines.next().is_some() { format!("{first} …") } else { first };
                div()
                    .id(("snip", i))
                    .flex()
                    .flex_col()
                    .px(px(10.))
                    .py(px(4.))
                    .cursor_pointer()
                    .text_color(rgb(text()))
                    .hover(|st| st.bg(rgb(hover())))
                    .child(div().text_size(px(12.)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(s.name.clone()))
                    .child(div().text_size(px(10.)).opacity(0.55).whitespace_nowrap().overflow_hidden().text_ellipsis().child(preview))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let items = vec![
                            (t("snippet.rename"), MenuAction::RenameSnippet(i)),
                            (t("snippet.replace"), MenuAction::ReplaceSnippet(i)),
                            (String::new(), MenuAction::Separator),
                            (t("menu.delete"), MenuAction::DeleteSnippet(i)),
                        ];
                        this.open_menu(ev.position, items, cx);
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.insert_snippet(i, window, cx)))
            }));
        let snip_head = div().flex_none().px(px(8.)).py(px(6.)).border_b_1().border_color(rgb(line())).child(
            crate::widgets::button("snip-add", t("snippet.add"), false).w_full().flex().justify_center().on_click(cx.listener(|this, _, window, cx| this.add_snippet(window, cx))),
        );
        let snip_hint = div().flex_none().px(px(8.)).py(px(4.)).text_size(px(10.)).opacity(0.55).child(t("snippet.hint"));

        let sftp_body = if self.sftp_pane { self.active_sftp(cx) } else { None };
        let pane = div().w(px(self.sidebar_w)).flex_none().h_full().flex().flex_col().bg(rgb(panel_bg())).border_r_1().border_color(rgb(line()));
        let pane = match sftp_body {
            _ if self.snip_pane => pane.child(snip_head).child(snip_list).child(snip_hint).child(status),
            Some(v) => pane.child(v),
            None => pane
                .child(
                    div().flex_none().px(px(8.)).py(px(6.)).border_b_1().border_color(rgb(line())).child(
                        crate::widgets::button("quick-new", t("connect.quickButton"), false)
                            .w_full()
                            .flex()
                            .justify_center()
                            .on_click(cx.listener(|this, _, window, cx| this.quick_connect(window, cx))),
                    ),
                )
                .child(list)
                .child(status),
        };
        let splitter = div()
            .id("sidebar-splitter")
            .flex_none()
            .w(px(5.))
            .h_full()
            .ml(px(-2.))
            .mr(px(-2.))
            .cursor_col_resize()
            .hover(|s| s.bg(rgb(accent())).opacity(0.6))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                if ev.click_count >= 2 {
                    this.sidebar_w = 260.;
                    this.save_sidebar_width(cx);
                } else {
                    this.resizing = true;
                }
                cx.notify();
            }));
        div().flex().flex_row().h_full().flex_none().child(side).child(pane).child(splitter)
    }

    fn save_sidebar_width(&mut self, cx: &mut Context<Self>) {
        let mut s = cx.global::<Look>().settings.clone();
        s.sidebar_width = self.sidebar_w.round() as u32;
        self.status = settings::save(&s).err();
        let dark = crate::widgets::is_dark();
        cx.set_global(Look::new(s, dark));
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let term_bg = cx.global::<Look>().palette.bg;
        if self.menu.is_some() && !self.menu_focus.is_focused(window) {
            window.focus(&self.menu_focus, cx);
        }
        // 보이는 탭만 "보임"으로 표시하고, 지금 탭의 안 읽음 점은 지운다
        // 탭을 옮기면 검색줄을 닫는다 (기존 앱은 검색줄이 창에 하나라서 탭을 옮길 때 닫는다)
        let now = self.tabs.get(self.active).map(|t| t.entity_id());
        if self.search_tab != now {
            self.search_tab = now;
            for tab in self.tabs.clone() {
                tab.update(cx, |t, cx| t.dismiss_search(cx));
            }
        }
        let shown = self.visible_tabs();
        for tab in self.tabs.iter() {
            let active = shown.contains(tab);
            let (vis, unread) = { let t = tab.read(cx); (t.visible, t.unread) };
            if vis != active || (active && unread) {
                tab.update(cx, |t, _| {
                    t.visible = active;
                    if active {
                        t.unread = false;
                    }
                });
            }
        }
        // 닫힌 탭의 SFTP 패널을 버리고, 지금 보이는 패널에 알린다
        let tabs = self.tabs.clone();
        self.sftp_views.retain(|(t, _)| tabs.contains(t));
        let ssh_now = self.tabs.get(self.active).is_some_and(|t| t.read(cx).is_ssh());
        if self.sftp_pane && !ssh_now {
            self.sftp_pane = false;
        }
        for (t, v) in &self.sftp_views {
            let shown = self.sftp_pane && self.tabs.get(self.active) == Some(t);
            if v.read(cx).shown != shown {
                v.update(cx, |v, _| v.shown = shown);
            }
        }
        let win_btn = |id: &'static str, glyph: &'static str, area: gpui::WindowControlArea, close: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h_full()
                .flex_none()
                .text_size(px(11.))
                .window_control_area(area)
                .hover(move |s| if close { s.bg(rgb(0xe81123)).text_color(rgb(0xffffff)) } else { s.bg(rgb(hover2())) })
                .child(glyph)
        };
        let scroll = self.tab_scroll.clone();
        let overflow = scroll.max_offset().x > px(1.);
        let scroll_btn = |id: &'static str, glyph: &'static str, dir: f32| {
            let scroll = scroll.clone();
            let at_end = if dir < 0. { scroll.offset().x >= px(0.) } else { scroll.offset().x <= -scroll.max_offset().x };
            div().id(id).flex().items_center().justify_center().w(px(26.)).h_full().flex_none().text_size(px(18.)).when(!overflow, |d| d.hidden()).when(at_end, |d| d.opacity(0.35)).when(!at_end, |d| d.cursor_pointer().hover(|s| s.bg(rgb(hover())))).child(glyph).on_click(move |_, _, cx| {
                let mut o = scroll.offset();
                o.x = (o.x - px(dir * 170.)).min(px(0.)).max(-scroll.max_offset().x);
                scroll.set_offset(o);
                cx.refresh_windows();
            })
        };
        let tab_bar = div()
            .flex()
            .flex_row()
            .h(px(44.))
            .flex_none()
            .bg(rgb(panel_bg()))
            .border_b_1()
            .border_color(rgb(line()))
            .text_color(rgb(text()))
            .child(scroll_btn("tabs-left", "‹", -1.0))
            .child(
                div()
                    .id("tab-strip")
                    .flex()
                    .flex_row()
                    .h_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                        let active = i == self.active;
                        let dead = tab.read(cx).is_dead();
                        let unread = tab.read(cx).unread && !active;
                        let title = tab.read(cx).title.clone();
                        let grouped = self.group.contains(tab);
                        let bcast = self.broadcast && grouped;
                        // 묶인 탭은 노란 줄과 옅은 노랑, 동시 입력 중이면 빨강 (기존 CSS의 .grouped, .bcast)
                        let bar = if bcast { danger() } else { group_color() };
                        let tab_bg = if !grouped {
                            if active { tab_active_bg() } else { panel_bg() }
                        } else if active {
                            mix(crate::widgets::bg(), group_color(), 0.22)
                        } else {
                            mix(panel_bg(), if bcast { danger() } else { group_color() }, 0.22)
                        };
                        div()
                            .id(("tab", i))
                            .relative()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px(px(12.))
                            .flex_none()
                            .border_r_1()
                            .border_color(rgb(line()))
                            .border_b_2()
                            .border_color(if active { rgb(accent()) } else { rgb(panel_bg()) })
                            .bg(rgb(tab_bg))
                            .cursor_pointer()
                            .hover(|s| if active { s } else { s.bg(rgb(hover())) })
                            .when(grouped, |d| d.child(div().absolute().left_0().top_0().bottom_0().w(px(3.)).bg(rgb(bar))))
                            .on_drag(DraggedTab(i), move |_, _, _, cx| cx.new(|_| TabGhost(title.clone())))
                            .drag_over::<DraggedTab>(|s, _, _, _| s.bg(rgb(hover2())))
                            .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| this.move_tab(d.0, i, window, cx)))
                            .when(unread, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(rgb(accent()))))
                            .when_some(tab.read(cx).profile.as_ref(), |d, p| d.child(crate::icons::icon_element(p.icon().as_ref(), if p.is_ssh() { "🔐" } else { "💻" }, 16.)))
                            .child(
                                div()
                                    .w(px(113.))
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .when(active, |d| d.font_weight(gpui::FontWeight::BOLD))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .text_size(px(12.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .when(!active, |d| d.opacity(0.7))
                                                    .when(dead, |d| d.line_through())
                                                    .child(tab.read(cx).title.clone()),
                                            )
                                            .when(tab.read(cx).admin, |d| d.child(div().flex_none().ml(px(5.)).opacity(0.75).child(crate::icons::icon_element(Some(&crate::icons::Icon::Fa { name: "fas fa-shield".into() }), "", 11.)))),
                                    )
                                    // 호스트가 없는 탭은 제목만 세로 가운데에 둔다
                                    .when_some(tab.read(cx).host.clone(), |d, host| {
                                        d.child(
                                            div()
                                                .h(px(13.))
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(10.))
                                                .font_weight(gpui::FontWeight::NORMAL)
                                                .opacity(0.55)
                                                .child(host),
                                        )
                                    }),
                            )
                            .child(div().id(("close", i)).px_1().opacity(0.6).child("×").hover(|s| s.bg(rgb(hover2())).opacity(1.)).on_click({
                                let tab = tab.clone();
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.request_close(tab.clone(), window, cx);
                                })
                            }))
                            .on_mouse_down(gpui::MouseButton::Right, {
                                let tab = tab.clone();
                                let dead = dead && tab.read(cx).profile.is_some();
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    let mut items = vec![(t("tabs.rename"), MenuAction::RenameTab(tab.clone()))];
                                    if let Some(host) = tab.read(cx).host.clone() {
                                        items.push((t("tabs.copyHost"), MenuAction::CopyHost(host)));
                                    }
                                    if dead {
                                        items.push((t("tabs.reconnect"), MenuAction::Reconnect(tab.clone())));
                                    }
                                    // 분할 항목은 구분선 아래에
                                    let group_start = items.len();
                                    let in_group = this.group.contains(&tab);
                                    let active = this.tabs.get(this.active).cloned();
                                    if !in_group && active.as_ref().is_some_and(|a| *a != tab && (this.group.is_empty() || (this.group.contains(a) && this.group.len() < MAX_SPLIT))) {
                                        items.push((t("tabs.splitAdd"), MenuAction::SplitAdd(tab.clone())));
                                    }
                                    if in_group {
                                        items.push((t("tabs.splitRemove"), MenuAction::SplitRemove(tab.clone())));
                                        items.push((t("tabs.splitClear"), MenuAction::SplitClear));
                                        items.push((if this.broadcast { t("tabs.broadcastOff") } else { t("tabs.broadcastOn") }, MenuAction::ToggleBroadcast));
                                        if this.group.len() < MAX_SPLIT {
                                            items.push((t("tabs.splitFlip"), MenuAction::SplitFlip));
                                        }
                                    }
                                    if items.len() > group_start {
                                        items.insert(group_start, (String::new(), MenuAction::Separator));
                                    }
                                    items.push((String::new(), MenuAction::Separator));
                                    items.push((t("tabs.export"), MenuAction::ExportTab(tab.clone())));
                                    items.push((t("tabs.closeAll"), MenuAction::CloseAll));
                                    this.open_menu(ev.position, items, cx);
                                })
                            })
                            .on_click(cx.listener(move |this, _, window, cx| this.select(i, window, cx)))
                    })),
            )
            .child(scroll_btn("tabs-right", "›", 1.0))
            // 남는 자리는 창을 끄는 영역
            // 마지막 탭 뒤 빈 자리에 놓으면 맨 끝으로 옮긴다 (기존은 끝까지 끌면 맨 끝)
            .child(
                div()
                    .id("tab-tail")
                    .flex_1()
                    .h_full()
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .drag_over::<DraggedTab>(|s, _, _, _| s.bg(rgb(hover2())))
                    .on_drop(cx.listener(|this, d: &DraggedTab, window, cx| {
                        let last = this.tabs.len().saturating_sub(1);
                        this.move_tab(d.0, last, window, cx);
                    })),
            )
            .child(
                div().id("open-settings").flex().items_center().px_3().flex_none().cursor_pointer().child("⚙").hover(|s| s.bg(rgb(hover()))).on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))),
            )
            .child(win_btn("win-min", "—", gpui::WindowControlArea::Min, false))
            .child(win_btn("win-max", if window.is_maximized() { "❐" } else { "☐" }, gpui::WindowControlArea::Max, false))
            .child(win_btn("win-close", "✕", gpui::WindowControlArea::Close, true));

        let content = self.terms(term_bg, cx);
        let ssh_active = self.tabs.get(self.active).is_some_and(|t| t.read(cx).is_ssh());
        let content = div().flex().flex_row().flex_1().min_h_0().child(self.sidebar(ssh_active, cx)).child(content);

        div()
            .font_family(crate::widgets::UI_FONT).line_height(gpui::relative(1.33))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(term_bg))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                if let Some(vertical) = this.gutter {
                    let b = this.terms_bounds.get();
                    let ratio = if vertical { f32::from(ev.position.x - b.origin.x) / f32::from(b.size.width).max(1.) } else { f32::from(ev.position.y - b.origin.y) / f32::from(b.size.height).max(1.) };
                    let ratio = ratio.clamp(MIN_RATIO, 1. - MIN_RATIO);
                    if vertical {
                        this.col_ratio = ratio;
                    } else {
                        this.row_ratio = ratio;
                    }
                    cx.notify();
                }
                if this.resizing {
                    let limit = (f32::from(window.viewport_size().width) * 0.6).floor().clamp(160., 700.);
                    this.sidebar_w = (f32::from(ev.position.x) - 26. - 1.).round().clamp(160., limit);
                    cx.notify();
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.gutter.take().is_some() {
                    cx.notify();
                }
                if this.drop_hint.take().is_some() {
                    cx.notify();
                }
                if this.resizing {
                    this.resizing = false;
                    this.save_sidebar_width(cx);
                    cx.notify();
                }
            }))
            .child(tab_bar)
            .child(content)
            .when_some(self.menu.as_ref().map(|m| (m.pos, m.items.clone())), |d, (pos, items)| {
                // 메뉴 크기를 어림해서 창 밖으로 나가지 않게 한다
                // 아이콘이 있는 항목이 하나라도 있으면 모든 항목 앞에 같은 폭의 자리를 둬서 글자 줄을 맞춘다
                let has_icons = items.iter().any(|(_, a)| menu_icon(a).is_some());
                let icon_w = if has_icons { 24. } else { 0. };
                let widest = items.iter().map(|(l, _)| l.chars().map(|c| if c.is_ascii() { 8. } else { 14. }).sum::<f32>() + icon_w).fold(0., f32::max);
                let (w, h) = ((widest + 28.).max(140.), items.iter().map(|(_, a)| if matches!(a, MenuAction::Separator) { 9. } else { 31. }).sum::<f32>() + 8.);
                let vp = window.viewport_size();
                let pos = gpui::point(
                    px(f32::from(pos.x).min(f32::from(vp.width) - w - 4.).max(0.)),
                    px(f32::from(pos.y).min(f32::from(vp.height) - h - 4.).max(0.)),
                );
                // 바깥을 누르면 닫히는 투명 판 위에 메뉴를 띄운다. 판은 눌림을 막지 않아서, 바깥을 우클릭하면 닫히면서 그 자리의 메뉴가 바로 열린다.
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .track_focus(&self.menu_focus)
                        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                            if ev.keystroke.key == "escape" {
                                this.menu = None;
                                if let Some(tab) = this.tabs.get(this.active) {
                                    window.focus(&tab.focus_handle(cx), cx);
                                }
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .absolute()
                                .left(pos.x)
                                .top(pos.y)
                                .min_w(px(140.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(rgb(panel_bg()))
                                .border_1()
                                .border_color(rgb(line()))
                                .text_size(px(12.))
                                .text_color(rgb(text()))
                                .children(items.into_iter().enumerate().map(|(i, (label, action))| {
                                    if matches!(action, MenuAction::Separator) {
                                        return div().h(px(1.)).my(px(4.)).bg(rgb(line())).into_any_element();
                                    }
                                    let icon = menu_icon(&action).map(|name| crate::icons::Icon::Fa { name: name.to_string() });
                                    div()
                                        .id(("menu-item", i))
                                        .px(px(14.))
                                        .py(px(6.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgb(btn_hover())))
                                        .when(has_icons, |d| {
                                            d.flex().items_center().gap(px(8.)).child(
                                                div().w(px(16.)).flex().justify_center().opacity(0.75).children(icon.map(|i| crate::icons::icon_element(Some(&i), "", 12.))),
                                            )
                                        })
                                        .child(label)
                                        // 항목을 누르는 동안 바깥 판의 "누르면 닫기"가 먼저 메뉴를 지우지 않게 한다
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(move |this, _, window, cx| this.run_menu(action.clone(), window, cx)))
                                        .into_any_element()
                                })),
                        ),
                )
            })
            .when_some(self.modal.clone(), |d, form| {
                d.child(
                    div()
                        .key_context("Modal")
                        .on_action(|_: &crate::text_field::FocusNext, window, cx| window.focus_next(cx))
                        .on_action(|_: &crate::text_field::FocusPrev, window, cx| window.focus_prev(cx))
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgba(0x000000aa))
                        .occlude()
                        .child(form),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::mix;

    #[test]
    fn 색을_섞는다() {
        assert_eq!(mix(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(mix(0x000000, 0xffffff, 1.0), 0xffffff);
        assert_eq!(mix(0x102030, 0x102030, 0.22), 0x102030);
        // 22%: 0 → 255 * .22 = 56 (0x38)
        assert_eq!(mix(0x000000, 0xff0000, 0.22), 0x380000);
    }
}
