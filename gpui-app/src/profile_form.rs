//! 프로필(또는 폴더) 편집 창. 저장하면 `FormEvent::Saved`, 닫으면 `Cancelled`를 낸다.
use crate::i18n::{t, t_args};
use gpui::{Context, Entity, EventEmitter, FocusHandle, Focusable, Window, div, prelude::*, px, rgb};

use crate::profiles::{Profile, format_forward, parse_forward};
use crate::text_field::TextField;
use crate::widgets::{danger, panel_bg, text, button, field, label, line};

pub enum FormTarget {
    Profile(Profile),
    Folder { id: String, name: String },
}

pub enum FormEvent {
    /// 프로필과, 새로 입력한 SSH 비밀번호 (비워 두면 None)
    SavedProfile(Profile, Option<String>),
    SavedFolder { id: String, name: String },
    Cancelled,
}

pub struct ProfileForm {
    target: FormTarget,
    name: Entity<TextField>,
    host: Entity<TextField>,
    port: Entity<TextField>,
    user: Entity<TextField>,
    key_path: Entity<TextField>,
    distro: Entity<TextField>,
    forwards: Entity<TextField>,
    password: Entity<TextField>,
    kind: String,
    use_key: bool,
    /// 이 프로필의 비밀번호가 저장소에 있나 (있으면 지우는 버튼을 보인다)
    has_saved: bool,
    error: Option<String>,
    focus_handle: FocusHandle,
}

impl EventEmitter<FormEvent> for ProfileForm {}

const KINDS: [(&str, &str); 5] =
    [("powershell", "Windows PowerShell"), ("pwsh", "PowerShell 7"), ("cmd", "cmd"), ("wsl", "WSL"), ("ssh", "SSH")];

impl ProfileForm {
    pub fn new(target: FormTarget, cx: &mut Context<Self>) -> Self {
        let mk = |ph: &str, cx: &mut Context<Self>| cx.new(|cx| TextField::new(ph, false, cx));
        let (name, host, port, user, key_path, distro, forwards) =
            (mk(&t("common.name"), cx), mk("example.com", cx), mk("22", cx), mk(&t("profile.user"), cx), mk("~/.ssh/id_ed25519", cx), mk(&t("profile.distroPh"), cx), mk("-L 8080:localhost:80; -R 9000:localhost:3000", cx));
        let password = cx.new(|cx| TextField::new(&t("profile.passwordPh"), true, cx));
        let (mut kind, mut use_key) = ("powershell".to_string(), false);
        match &target {
            FormTarget::Folder { name: n, .. } => name.update(cx, |f, cx| f.set_text(n, cx)),
            FormTarget::Profile(p) => {
                kind = p.kind.clone();
                use_key = p.uses_key();
                name.update(cx, |f, cx| f.set_text(&p.name, cx));
                host.update(cx, |f, cx| f.set_text(p.host.as_deref().unwrap_or(""), cx));
                if let Some(port_n) = p.port {
                    port.update(cx, |f, cx| f.set_text(&port_n.to_string(), cx));
                }
                user.update(cx, |f, cx| f.set_text(p.user.as_deref().unwrap_or(""), cx));
                key_path.update(cx, |f, cx| f.set_text(p.key_path.as_deref().unwrap_or(""), cx));
                distro.update(cx, |f, cx| f.set_text(p.distro.as_deref().unwrap_or(""), cx));
                let fw: Vec<String> = p.parsed_forwards().iter().map(format_forward).collect();
                forwards.update(cx, |f, cx| f.set_text(&fw.join("; "), cx));
            }
        }
        let has_saved = matches!(&target, FormTarget::Profile(p) if crate::secrets::Secrets::default().ids().contains(&p.id));
        Self { has_saved, target, name, host, port, user, key_path, distro, forwards, password, kind, use_key, error: None, focus_handle: cx.focus_handle() }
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

    fn delete_saved(&mut self, cx: &mut Context<Self>) {
        if let FormTarget::Profile(p) = &self.target {
            self.error = crate::secrets::Secrets::default().delete(&p.id).err();
            self.has_saved = self.error.is_some();
        }
        cx.notify();
    }

    fn text(entity: &Entity<TextField>, cx: &Context<Self>) -> String {
        entity.read(cx).text().trim().to_string()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = Self::text(&self.name, cx);
        if name.is_empty() {
            self.error = Some(t("profile.errName").into());
            return cx.notify();
        }
        let FormTarget::Profile(orig) = &self.target else {
            if let FormTarget::Folder { id, .. } = &self.target {
                cx.emit(FormEvent::SavedFolder { id: id.clone(), name });
            }
            return;
        };
        let mut p = orig.clone();
        p.name = name;
        p.kind = self.kind.clone();
        let opt = |s: String| if s.is_empty() { None } else { Some(s) };
        match self.kind.as_str() {
            "ssh" => {
                let host = Self::text(&self.host, cx);
                let user = Self::text(&self.user, cx);
                if host.is_empty() || user.is_empty() {
                    self.error = Some(t("profile.errHostUser").into());
                    return cx.notify();
                }
                let port_text = Self::text(&self.port, cx);
                let port = if port_text.is_empty() { Some(22) } else { port_text.parse::<u16>().ok().filter(|p| *p >= 1) };
                let Some(port) = port else {
                    self.error = Some(t("profile.errPort").into());
                    return cx.notify();
                };
                let fw_text = Self::text(&self.forwards, cx);
                let mut forwards = Vec::new();
                for part in fw_text.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    match parse_forward(part) {
                        Some(f) => forwards.push(format_forward(&f)),
                        None => {
                            self.error = Some(t_args("profile.errForward", &[("part", part)]));
                            return cx.notify();
                        }
                    }
                }
                p.host = Some(host);
                p.port = Some(port);
                p.user = Some(user);
                p.use_key = Some(self.use_key);
                p.key_path = if self.use_key { opt(Self::text(&self.key_path, cx)) } else { None };
                p.forwards = if forwards.is_empty() { None } else { Some(forwards) };
                p.distro = None;
            }
            "wsl" => p.distro = opt(Self::text(&self.distro, cx)),
            _ => {}
        }
        let pw = self.password.read(cx).text().to_string();
        let new_pw = if self.kind == "ssh" && !self.use_key && !pw.is_empty() { Some(pw) } else { None };
        cx.emit(FormEvent::SavedProfile(p, new_pw));
    }
}

impl Focusable for ProfileForm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

use gpui::App;

impl Render for ProfileForm {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_folder = matches!(self.target, FormTarget::Folder { .. });
        let mut body = div().flex().flex_col().gap_3().child(field(t("common.name"), self.name.clone()));

        if !is_folder {
            let kinds = div().flex().flex_row().flex_wrap().gap_1().children(KINDS.iter().map(|(k, text)| {
                let selected = self.kind == *k;
                let k = k.to_string();
                button(gpui::SharedString::from(format!("kind-{k}")), *text, selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind = k.clone();
                        cx.notify();
                    }))
            }));
            body = body.child(field(t("profile.kind"), kinds));

            match self.kind.as_str() {
                "ssh" => {
                    let auth = div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .child(button("auth-pw", t("profile.authPassword"), !self.use_key).on_click(cx.listener(|this, _, _, cx| {
                            this.use_key = false;
                            cx.notify();
                        })))
                        .child(button("auth-key", t("profile.authKey"), self.use_key).on_click(cx.listener(|this, _, _, cx| {
                            this.use_key = true;
                            cx.notify();
                        })));
                    body = body
                        .child(div().flex().flex_row().gap_2().child(div().flex_1().child(field(t("profile.host"), self.host.clone()))).child(div().w(px(90.)).child(field(t("profile.port"), self.port.clone()))))
                        .child(field(t("profile.user"), self.user.clone()))
                        .child(field(t("profile.auth"), auth));
                    if self.use_key {
                        let browse = button("browse-key", t("profile.browse"), false).on_click(cx.listener(|this, _, _, cx| this.browse_key(cx)));
                        body = body.child(field(t("profile.keyPath"), div().flex().flex_row().gap_2().child(div().flex_1().child(self.key_path.clone())).child(browse)));
                    } else {
                        body = body.child(field(t("profile.savePassword"), self.password.clone()));
                        if self.has_saved {
                            body = body.child(div().flex().flex_row().child(button("del-saved", t("profile.deleteSaved"), false).on_click(cx.listener(|this, _, _, cx| this.delete_saved(cx)))));
                        }
                    }
                    body = body.child(field(t("profile.forwards"), self.forwards.clone()));
                }
                "wsl" => body = body.child(field(t("profile.distro"), self.distro.clone())),
                _ => {}
            }
        }

        if let Some(e) = &self.error {
            body = body.child(div().text_color(rgb(danger())).text_size(px(12.)).child(e.clone()));
        }

        let buttons = div()
            .flex()
            .flex_row()
            .justify_end()
            .gap_2()
            .child(button("cancel", t("common.cancel"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancelled))))
            .child(button("save", t("common.save"), true).on_click(cx.listener(|this, _, _, cx| this.save(cx))));

        div()
            .track_focus(&self.focus_handle)
            .w(px(460.))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_md()
            .bg(rgb(panel_bg()))
            .border_1()
            .border_color(rgb(line()))
            .text_color(rgb(text()))
            .child(label(if is_folder { t("common.folder") } else { t("common.profile") }).text_size(px(14.)).text_color(rgb(text())))
            .child(body)
            .child(buttons)
    }
}
