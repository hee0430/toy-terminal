//! 프로필 편집 창 (기존 앱 `editProfile`과 같은 순서·조건). 저장하면 `FormEvent::Saved`, 닫으면 `Cancelled`.
use std::collections::HashSet;

use crate::i18n::{t, t_args};
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Window, div, prelude::*, px, rgb};

use crate::icon_picker::{IconPicker, PickEvent};
use crate::icons::{self, Icon};
use crate::profiles::{Profile, parse_forward};
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{bg, button, cancel_button, checkbox, danger, dialog_box, field_row, hover, label, line, ok_button, panel_bg, text, text_dim};

pub enum FormEvent {
    /// 프로필, 새로 입력한 비밀번호(키 파일 암호, 비어 있으면 None), 저장된 비밀번호를 지울지
    Saved(Profile, Option<String>, bool),
    /// 아이콘 선택 창에서 받은 아이콘 파일을 지웠다 (쓰던 프로필을 정리해야 한다)
    ReleaseIcon(String),
    Cancelled,
}

/// 열려 있는 선택 상자
#[derive(Clone, Copy, PartialEq)]
enum Sel {
    Kind,
    Distro,
    Fw(usize),
}

/// 포트 포워딩 한 줄
struct FwRow {
    remote: bool,
    all: bool,
    listen: Entity<TextField>,
    host: Entity<TextField>,
    port: Entity<TextField>,
}

pub struct ProfileForm {
    orig: Profile,
    /// 이미 있는 프로필을 고치는 중 (종류를 바꿀 수 없다)
    editing: bool,
    name: Entity<TextField>,
    kind: String,
    distro: String,
    pwsh: bool,
    distros: Vec<String>,
    admin: bool,
    host: Entity<TextField>,
    port: Entity<TextField>,
    save_user: bool,
    user: Entity<TextField>,
    secret: Entity<TextField>,
    clear_secret: bool,
    use_key: bool,
    key_path: Entity<TextField>,
    forwards: Vec<FwRow>,
    help_open: bool,
    /// 이 프로필의 비밀번호가 저장소에 있나
    has_saved: bool,
    open: Option<Sel>,
    icon: Option<Icon>,
    picker: Option<Entity<IconPicker>>,
    icon_usage: std::collections::HashMap<String, usize>,
    error: Option<String>,
    focus_handle: FocusHandle,
}

impl EventEmitter<FormEvent> for ProfileForm {}

const KINDS: [(&str, &str); 5] = [("pwsh", "PowerShell 7"), ("powershell", "Windows PowerShell"), ("cmd", "cmd"), ("wsl", "WSL"), ("ssh", "SSH")];

/// `wsl.exe -l -q`의 출력(UTF-16LE)에서 쓸 수 있는 배포판 이름들. docker-desktop 계열은 셸로 쓸 수 없어 뺀다.
fn parse_wsl_list(out: &[u8]) -> Vec<String> {
    let units: Vec<u16> = out.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    String::from_utf16_lossy(&units)
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}'))
        .filter(|l| !l.is_empty() && !l.starts_with("docker-desktop"))
        .map(String::from)
        .collect()
}

/// 이 PC에 설치된 셸: (PowerShell 7 여부, WSL 배포판들). WSL 조회가 3초 넘게 걸리면 없는 것으로 본다.
#[cfg(windows)]
fn detect_shells() -> (bool, Vec<String>) {
    use std::os::windows::process::CommandExt;
    let pwsh = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("pwsh.exe").exists()))
        || std::path::Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe").exists();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // 0x08000000 = 콘솔 창을 띄우지 않는다
        let out = std::process::Command::new("wsl.exe").args(["-l", "-q"]).creation_flags(0x0800_0000).stdin(std::process::Stdio::null()).output();
        let _ = tx.send(out);
    });
    let distros = match rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(o)) if o.status.success() => parse_wsl_list(&o.stdout),
        _ => vec![],
    };
    (pwsh, distros)
}

#[cfg(not(windows))]
fn detect_shells() -> (bool, Vec<String>) {
    let _ = parse_wsl_list;
    (false, vec![])
}

impl ProfileForm {
    pub fn new(p: Profile, editing: bool, icon_usage: std::collections::HashMap<String, usize>, cx: &mut Context<Self>) -> Self {
        let mk = |ph: &str, cx: &mut Context<Self>| {
            let f = cx.new(|cx| TextField::new(ph, false, cx));
            // Enter는 저장 (기존 폼 제출과 같다)
            cx.subscribe(&f, |this, _, ev: &TextFieldEvent, cx| {
                if matches!(ev, TextFieldEvent::Enter) {
                    this.save(cx);
                }
            })
            .detach();
            f
        };
        let name = mk("", cx);
        let host = mk("", cx);
        let port = mk("", cx);
        let user = mk("", cx);
        let key_path = mk(&t("profile.keyPlaceholder"), cx);
        let secret = cx.new(|cx| TextField::new("", true, cx));
        cx.subscribe(&secret, |this, _, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                this.save(cx);
            }
        })
        .detach();

        let kind = if editing { p.kind.clone() } else { "ssh".to_string() };
        name.update(cx, |f, cx| f.set_text(&p.name, cx));
        host.update(cx, |f, cx| f.set_text(p.host.as_deref().unwrap_or(""), cx));
        port.update(cx, |f, cx| f.set_text(&p.port.unwrap_or(22).to_string(), cx));
        user.update(cx, |f, cx| f.set_text(p.user.as_deref().unwrap_or(""), cx));
        key_path.update(cx, |f, cx| f.set_text(p.key_path.as_deref().unwrap_or(""), cx));

        let has_saved = editing && crate::secrets::Secrets::default().ids().contains(&p.id);
        let mut this = Self {
            editing,
            name,
            kind,
            distro: p.distro.clone().unwrap_or_default(),
            // 조회가 끝나기 전에는 저장된 값만 보인다
            pwsh: false,
            distros: p.distro.iter().cloned().collect(),
            admin: p.admin.unwrap_or(false),
            host,
            port,
            // 계정이 없던 프로필은 접속할 때 묻는 쪽으로 보여 준다
            save_user: !editing || p.user.as_deref().is_some_and(|u| !u.is_empty()),
            user,
            secret,
            clear_secret: false,
            use_key: if editing { p.use_key.unwrap_or(p.key_path.as_deref().is_some_and(|k| !k.is_empty())) } else { false },
            key_path,
            forwards: Vec::new(),
            help_open: false,
            has_saved,
            open: None,
            icon: p.icon(),
            picker: None,
            icon_usage,
            error: None,
            focus_handle: cx.focus_handle(),
            orig: p,
        };
        for l in this.orig.forwards.clone().unwrap_or_default() {
            if let Some(f) = parse_forward(&l) {
                let row = this.new_row(Some(&f), cx);
                this.forwards.push(row);
            }
        }
        // 설치된 셸 조회는 느릴 수 있어 뒤에서 하고, 끝나면 종류 목록을 갱신한다
        cx.spawn(async move |this, cx| {
            let (pwsh, distros) = cx.background_executor().spawn(async { detect_shells() }).await;
            let _ = this.update(cx, |this, cx| {
                this.pwsh = pwsh;
                // 저장된 배포판이 지금은 없어도 목록에 남겨 값이 바뀌지 않게 한다
                let mut list = distros;
                if !this.distro.is_empty() && !list.contains(&this.distro) {
                    list.insert(0, this.distro.clone());
                }
                if this.distro.is_empty() {
                    this.distro = list.first().cloned().unwrap_or_default();
                }
                this.distros = list;
                cx.notify();
            });
        })
        .detach();
        this
    }

    fn new_row(&mut self, f: Option<&crate::ssh::Forward>, cx: &mut Context<Self>) -> FwRow {
        let mk = |ph: String, text: String, cx: &mut Context<Self>| {
            let e = cx.new(|cx| TextField::new(&ph, false, cx));
            e.update(cx, |e, cx| e.set_text(&text, cx));
            // 포워딩 입력칸에서도 Enter는 저장 (기존 폼 제출과 같다)
            cx.subscribe(&e, |this, _, ev: &TextFieldEvent, cx| {
                if matches!(ev, TextFieldEvent::Enter) {
                    this.save(cx);
                }
            })
            .detach();
            e
        };
        FwRow {
            remote: f.is_some_and(|f| f.remote),
            all: f.is_some_and(|f| f.all),
            listen: mk(t("profile.forwardListen"), f.map(|f| f.listen_port.to_string()).unwrap_or_default(), cx),
            host: mk(t("profile.forwardHost"), f.map(|f| f.host.clone()).unwrap_or_else(|| "localhost".into()), cx),
            port: mk(t("profile.forwardPort"), f.map(|f| f.port.to_string()).unwrap_or_default(), cx),
        }
    }

    /// 새 프로필에서 아이콘을 고르지 않았을 때 종류에 따라 정해지는 아이콘 (SSH, WSL). 나머지는 없음(기본 이모지).
    fn kind_default_icon(&self) -> Option<icons::Icon> {
        icons::kind_default(&self.kind)
    }

    /// 화면에 보이고 저장할 아이콘
    fn shown_icon(&self) -> Option<icons::Icon> {
        self.icon.clone().or_else(|| if self.editing { None } else { self.kind_default_icon() })
    }

    /// 종류 목록. 설치되지 않은 셸은 빼되, 이미 저장된 종류는 남긴다.
    fn kind_options(&self) -> Vec<(String, String)> {
        KINDS
            .iter()
            .filter(|(k, _)| *k == self.kind || match *k {
                "pwsh" => self.pwsh,
                "wsl" => !self.distros.is_empty(),
                _ => true,
            })
            .map(|(k, l)| (k.to_string(), l.to_string()))
            .collect()
    }

    fn kind_label(&self) -> String {
        KINDS.iter().find(|(k, _)| *k == self.kind).map(|(_, l)| l.to_string()).unwrap_or_else(|| self.kind.clone())
    }

    /// 키 파일을 찾아보기로 고른다
    fn browse_key(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.first() {
                    let s = p.to_string_lossy().to_string();
                    let _ = this.update(cx, |this, cx| this.key_path.update(cx, |f, cx| f.set_text(&s, cx)));
                }
            }
        })
        .detach();
    }

    fn text(entity: &Entity<TextField>, cx: &Context<Self>) -> String {
        entity.read(cx).text().trim().to_string()
    }

    fn pick(&mut self, sel: Sel, value: &str, cx: &mut Context<Self>) {
        match sel {
            Sel::Kind => self.kind = value.to_string(),
            Sel::Distro => self.distro = value.to_string(),
            Sel::Fw(i) => {
                if let Some(r) = self.forwards.get_mut(i) {
                    r.remote = value == "R";
                    // 서버 쪽 접속 범위는 서버 설정이 정하므로 원격 행에서는 이 옵션을 쓰지 않는다
                    if r.remote {
                        r.all = false;
                    }
                }
            }
        }
        self.open = None;
        cx.notify();
    }

    /// 아이콘 선택 창을 연다. 고르면 이 창의 아이콘이 바뀌고, 지운 파일을 이 창이 쓰고 있었다면 함께 비운다.
    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.new(|cx| IconPicker::new(self.icon_usage.clone(), cx));
        cx.subscribe_in(&picker, window, |this, _, ev: &PickEvent, window, cx| {
            match ev {
                PickEvent::Chosen(icon) => {
                    this.icon = icon.clone();
                    this.picker = None;
                }
                PickEvent::Release(file) => {
                    if matches!(&this.icon, Some(Icon::File { file: f }) if f == file) {
                        this.icon = None;
                    }
                    this.icon_usage.remove(file);
                    cx.emit(FormEvent::ReleaseIcon(file.clone()));
                    return;
                }
                PickEvent::Closed => this.picker = None,
            }
            window.focus(&this.focus_handle, cx);
            cx.notify();
        })
        .detach();
        window.focus(&picker.read(cx).first_focus(cx), cx);
        self.picker = Some(picker);
        cx.notify();
    }

    fn fail(&mut self, msg: String, cx: &mut Context<Self>) {
        self.error = Some(msg);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        // 아무것도 안 적었을 때만 막는다. 공백뿐인 이름은 (기존 앱처럼) 받아서 빈 이름으로 저장한다.
        if self.name.read(cx).text().is_empty() {
            return self.fail(t("profile.errName"), cx);
        }
        let name = Self::text(&self.name, cx);
        let ssh = self.kind == "ssh";
        let wsl = self.kind == "wsl";
        let host = Self::text(&self.host, cx);
        let user = Self::text(&self.user, cx);
        let key_path = Self::text(&self.key_path, cx);
        if ssh && (host.is_empty() || (self.save_user && user.is_empty())) {
            return self.fail(t("profile.err.sshNeeds"), cx);
        }
        if ssh && self.use_key && key_path.is_empty() {
            return self.fail(t("profile.err.keyNeeds"), cx);
        }
        // 아무것도 안 적은 행은 건너뛰고, 나머지는 한 줄 문법으로 바꿔 검사한다 (같은 쪽 열 포트가 겹쳐도 틀린 줄)
        let mut lines: Vec<String> = Vec::new();
        if ssh {
            let mut seen = HashSet::new();
            for r in &self.forwards {
                let (l, h, p) = (Self::text(&r.listen, cx), Self::text(&r.host, cx), Self::text(&r.port, cx));
                if l.is_empty() && p.is_empty() {
                    continue;
                }
                let all = if r.all && !r.remote { "0.0.0.0:" } else { "" };
                let line = format!("-{} {all}{l}:{h}:{p}", if r.remote { "R" } else { "L" });
                let n = lines.len() + 1;
                match parse_forward(&line) {
                    Some(f) if seen.insert((f.remote, f.listen_port)) => lines.push(line.clone()), // 입력한 모양 그대로 (다듬은 문자열) 저장한다
                    _ => return self.fail(t_args("profile.err.forwardLine", &[("line", &n.to_string())]), cx),
                }
            }
        }
        let mut p = self.orig.clone();
        p.name = name;
        p.kind = self.kind.clone();
        p.set_icon(self.shown_icon());
        p.admin = if !ssh && !wsl && self.admin { Some(true) } else { None };
        p.distro = if wsl && !self.distro.is_empty() { Some(self.distro.clone()) } else { None };
        if ssh {
            p.host = Some(host);
            p.port = Some(Self::text(&self.port, cx).parse::<u16>().ok().filter(|p| *p >= 1).unwrap_or(22));
            // 체크를 끄면 계정은 저장하지 않고 접속할 때 묻는다
            p.user = if self.save_user { Some(user) } else { None };
            p.use_key = Some(self.use_key);
            // 체크를 꺼도 경로는 남겨 두어 다시 켤 때 재선택하지 않게 한다
            p.key_path = if key_path.is_empty() { None } else { Some(key_path) };
            p.forwards = if lines.is_empty() { None } else { Some(lines) };
        } else {
            p.host = None;
            p.port = None;
            p.user = None;
            p.use_key = None;
            p.key_path = None;
            p.forwards = None;
        }
        let secret = self.secret.read(cx).text().to_string();
        let new_secret = if ssh && !secret.is_empty() { Some(secret) } else { None };
        cx.emit(FormEvent::Saved(p, new_secret, ssh && self.clear_secret));
    }

    /// 선택 상자: 현재 값 버튼 + 펼치면 아래에 항목들
    fn select(&self, id: gpui::SharedString, sel: Sel, current: String, options: Vec<(String, String)>, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.open == Some(sel);
        let mut d = div().relative().flex().flex_col().child(
            div()
                .id(id.clone())
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(line()))
                .bg(rgb(bg()))
                .cursor_pointer()
                .text_size(px(12.))
                .child(current)
                .child(div().text_size(px(10.)).child("▾"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open = if this.open == Some(sel) { None } else { Some(sel) };
                    cx.notify();
                })),
        );
        if open {
            // 목록은 위에 겹쳐 그린다 (아래 항목을 밀어내면 선택할 때마다 창 크기가 변한다)
            d = d.child(gpui::deferred(div().absolute().top(px(30.)).left_0().w_full().flex().flex_col().rounded_sm().border_1().border_color(rgb(line())).bg(rgb(panel_bg())).occlude().children(options.into_iter().enumerate().map(|(i, (value, caption))| {
                div()
                    .id(gpui::SharedString::from(format!("{id}-{i}")))
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .hover(|s| s.bg(rgb(hover())))
                    .child(caption)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(sel, &value, cx)))
            }))));
        }
        d
    }
}

impl Focusable for ProfileForm {
    /// 창이 열리면 이름 칸에 커서가 있다
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for ProfileForm {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(p) = &self.picker {
            return div().child(p.clone()).into_any_element();
        }
        let ssh = self.kind == "ssh";
        let wsl = self.kind == "wsl";
        let hint = |s: String| div().text_size(px(10.)).text_color(rgb(text_dim())).child(s);

        let mut body = div().flex().flex_col().gap(px(6.)).child(field_row(t("profile.field.name"), self.name.clone()));

        // 이미 만든 프로필은 종류를 바꿀 수 없다 (종류마다 필요한 항목이 달라 값이 섞이기 때문)
        body = body.child(field_row(
            t("profile.field.kind"),
            if self.editing {
                div().px_2().py_1().rounded_sm().border_1().border_color(rgb(line())).opacity(0.6).text_size(px(12.)).child(self.kind_label())
            } else {
                self.select("kind".into(), Sel::Kind, self.kind_label(), self.kind_options(), cx)
            },
        ));
        if wsl {
            let opts = self.distros.iter().map(|d| (d.clone(), d.clone())).collect();
            body = body.child(field_row(t("profile.field.distro"), self.select("distro".into(), Sel::Distro, self.distro.clone(), opts, cx)));
        }
        // 아이콘: 미리보기 + [변경]
        let default_emoji = if ssh { "🔐" } else { "💻" };
        body = body.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .child(div().text_size(px(12.)).child(t("profile.field.icon")))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(div().min_w(px(26.)).flex().justify_center().child(icons::icon_element(self.shown_icon().as_ref(), default_emoji, 16.)))
                        .child(button("icon-change", t("common.change"), false).on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx)))),
                ),
        );
        if !ssh && !wsl {
            body = body.child(checkbox("admin", t("profile.field.admin"), self.admin).on_click(cx.listener(|this, _, _, cx| {
                this.admin = !this.admin;
                cx.notify();
            })));
        }

        if ssh {
            body = body
                .child(field_row(t("profile.field.host"), self.host.clone()))
                .child(field_row(t("profile.field.port"), self.port.clone()))
                .child(checkbox("save-user", t("profile.field.saveUser"), self.save_user).on_click(cx.listener(|this, _, _, cx| {
                    this.save_user = !this.save_user;
                    cx.notify();
                })));
            if self.save_user {
                body = body.child(field_row(t("profile.field.user"), self.user.clone()));
            }
            // 키를 쓰면 이 칸은 키 파일 암호
            let secret_label = if self.use_key { t("profile.field.secretKey") } else { t("profile.field.secret") };
            body = body.child(field_row(secret_label, self.secret.clone())).child(hint(if self.has_saved { t("profile.secretSaved") } else { t("profile.secretHint") }));
            if self.has_saved {
                body = body.child(checkbox("clear-secret", t("profile.secretClear"), self.clear_secret).on_click(cx.listener(|this, _, _, cx| {
                    this.clear_secret = !this.clear_secret;
                    cx.notify();
                })));
            }
            body = body.child(checkbox("use-key", t("profile.field.useKey"), self.use_key).on_click(cx.listener(|this, _, _, cx| {
                this.use_key = !this.use_key;
                cx.notify();
            })));
            if self.use_key {
                let browse = button("browse-key", t("profile.browse"), false).on_click(cx.listener(|this, _, _, cx| this.browse_key(cx)));
                body = body.child(field_row(t("profile.field.keyFile"), div().flex().flex_row().gap_2().child(div().flex_1().child(self.key_path.clone())).child(browse)));
            }

            // 포트 포워딩: 머리줄(제목 + ? + 추가), 도움말(? 를 눌렀을 때만), 행 목록
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mt_1()
                    .child(label(t("profile.field.forwards")))
                    .child(button("fw-help", "?", self.help_open).on_click(cx.listener(|this, _, _, cx| {
                        this.help_open = !this.help_open;
                        cx.notify();
                    })))
                    .child(button("fw-add", t("profile.forwardAdd"), false).on_click(cx.listener(|this, _, _, cx| {
                        let row = this.new_row(None, cx);
                        this.forwards.push(row);
                        cx.notify();
                    }))),
            );
            if self.help_open {
                body = body.child(div().flex().flex_col().gap_1().children(t("profile.forwardsHint").lines().map(|l| hint(l.to_string()))));
            }
            let rows: Vec<_> = self
                .forwards
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let kind_label = if r.remote { t("profile.forwardRemote") } else { t("profile.forwardLocal") };
                    let opts = vec![("L".to_string(), t("profile.forwardLocal")), ("R".to_string(), t("profile.forwardRemote"))];
                    let mut row = div().flex().flex_col().gap_1().child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap_1()
                            .child(div().w(px(70.)).flex_none().child(self.select(format!("fw-kind-{i}").into(), Sel::Fw(i), kind_label, opts, cx)))
                            .child(div().flex_1().min_w_0().child(r.listen.clone()))
                            .child(div().pt_1().child("→"))
                            .child(div().flex_1().min_w_0().child(r.host.clone()))
                            .child(div().pt_1().child(":"))
                            .child(div().flex_1().min_w_0().child(r.port.clone()))
                            .child(div().id(gpui::SharedString::from(format!("fw-del-{i}"))).pt_1().px_1().cursor_pointer().text_color(rgb(danger())).child("✕").on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.forwards.len() {
                                    this.forwards.remove(i);
                                }
                                this.open = None;
                                cx.notify();
                            }))),
                    );
                    if !r.remote {
                        row = row.child(checkbox(gpui::SharedString::from(format!("fw-all-{i}")), t("profile.forwardAll"), r.all).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(r) = this.forwards.get_mut(i) {
                                r.all = !r.all;
                            }
                            cx.notify();
                        })));
                    }
                    row
                })
                .collect();
            body = body.children(rows);
        }

        if let Some(e) = &self.error {
            body = body.child(div().text_color(rgb(danger())).text_size(px(11.)).child(e.clone()));
        }

        dialog_box(470.)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(FormEvent::Cancelled);
                }
            }))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(if self.editing { t("profile.editTitle") } else { t("profile.newTitle") }))
            .child(div().id("profile-body").max_h(px(520.)).overflow_y_scroll().child(body))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_2()
                    .mt_2()
                    .child(cancel_button("cancel", t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancelled))))
                    .child(ok_button("save", t("common.save"), false).on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
            )
            .text_color(rgb(text()))
            .into_any_element()
    }
}
