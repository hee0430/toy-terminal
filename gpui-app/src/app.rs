//! 앱 본체: 탭 바, 프로필 사이드바, 편집 창, 단축키.
use crate::i18n::{t, t_args};
use gpui::{AnyView, Context, Entity, Focusable, Window, actions, div, prelude::*, px, rgb, rgba};

use crate::dialogs::{ConfirmEvent, ConfirmView, PromptEvent, PromptView};
use crate::master_form::{MasterEvent, MasterForm};
use crate::profile_form::{FormEvent, FormTarget, ProfileForm};
use crate::profiles::{self, Folder, Node, Profile};
use crate::secrets::{MIN_MASTER_LEN, Secrets};
use crate::ssh::SshParams;
use crate::settings::{self, Look};
use crate::settings_form::{SettingsEvent, SettingsForm};
use crate::sftp_view::{SftpEvent, SftpView};
use crate::terminal::{TerminalEvent, TerminalView};
use crate::widgets::{selected, accent, danger, hover, hover2, line, panel_bg, side_bg, tab_active_bg, text, text_dim};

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
        div().px_3().py_1().bg(rgb(tab_active_bg())).border_1().border_color(rgb(accent())).text_size(px(13.)).text_color(rgb(text())).child(self.0.clone())
    }
}

actions!(app, [NewTab, CloseTab, NextTab, PrevTab, ToggleSidebar, OpenSettings]);

/// 마스터 비밀번호 창이 닫힌 뒤(풀렸든 건너뛰었든) 이어서 할 일
type After = Box<dyn FnOnce(&mut AppView, &mut Window, &mut Context<AppView>)>;

/// 프로필(와 그 아래 폴더)에 든 모든 프로필 id
fn profile_ids(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Profile(p) => out.push(p.id.clone()),
        Node::Folder(f) => f.children.iter().for_each(|c| profile_ids(c, out)),
    }
}

/// 우클릭 메뉴 항목이 하는 일
#[derive(Clone)]
enum MenuAction {
    RenameTab(Entity<TerminalView>),
    Reconnect(Entity<TerminalView>),
    CloseTab(Entity<TerminalView>),
    CloseAll,
    ExportTab(Entity<TerminalView>),
    Connect(Profile),
    EditNode(Node),
    DeleteNode(String),
    AddProfile(String),
    AddFolder(String),
}

struct MenuState {
    pos: gpui::Point<gpui::Pixels>,
    items: Vec<(String, MenuAction)>,
}

pub struct AppView {
    edit_tx: std::sync::mpsc::Sender<crate::edit::EditEvent>,
    _edit_poll: gpui::Task<()>,
    menu: Option<MenuState>,
    secrets: Secrets,
    tabs: Vec<Entity<TerminalView>>,
    active: usize,
    profiles: Folder,
    /// profiles.json을 읽지 못했으면 false. 이때 저장하면 깨진 파일을 덮어쓰므로 저장을 막는다.
    profiles_ok: bool,
    sidebar_open: bool,
    sidebar_w: f32,
    tab_scroll: gpui::ScrollHandle,
    /// 프로필을 끌고 있을 때 놓일 자리 (대상 id, 앞/뒤/안)
    drop_hint: Option<(String, profiles::DropPos)>,
    resizing: bool,
    modal: Option<AnyView>,
    /// 삭제 확인을 기다리는 항목 id (한 번 더 누르면 지운다)

    status: Option<String>,
}

impl AppView {
    pub fn new(initial_ssh: Option<SshParams>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (profiles, profiles_ok, status) = match profiles::load() {
            Ok(p) => (p, true, None),
            Err(e) => (profiles::default_tree(), false, Some(e)),
        };
        let status = status.or_else(|| cx.global::<Look>().load_error.clone());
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
            secrets: Secrets::default(),
            tabs: Vec::new(),
            active: 0,
            profiles,
            profiles_ok,
            sidebar_open: true,
            sidebar_w: sidebar_w0,
            tab_scroll: gpui::ScrollHandle::new(),
            drop_hint: None,
            resizing: false,
            modal: None,

            status,
        };
        match initial_ssh {
            Some(params) => view.open_ssh(params.host.clone(), params, None, window, cx),
            None => view.open_profile(&Profile::new("Windows PowerShell", "powershell"), window, cx),
        }
        view
    }

    fn open_profile(&mut self, p: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        if p.is_ssh() {
            let params = SshParams {
                host: p.host.clone().unwrap_or_default(),
                port: p.port.unwrap_or(22),
                user: p.user.clone().unwrap_or_default(),
                key_path: if p.uses_key() { p.key_path.clone() } else { None },
                forwards: p.parsed_forwards(),
                keepalive_secs: cx.global::<Look>().settings.keepalive as u64,
                ..Default::default()
            };
            let (title, id) = (p.name.clone(), p.id.clone());
            let has_saved = !p.uses_key() && self.secrets.ids().contains(&id);
            let profile = Some(p.clone());
            if has_saved {
                // 저장된 비밀번호가 있으면 잠금을 풀고 쓴다. 풀지 못하면 접속 화면에서 직접 묻는다.
                self.with_unlock(
                    window,
                    cx,
                    Box::new(move |this, window, cx| {
                        let mut params = params;
                        params.password = this.secrets.get(&id).ok().flatten();
                        this.open_ssh(title, params, profile, window, cx);
                    }),
                );
            } else {
                self.open_ssh(title, params, profile, window, cx);
            }
        } else {
            let (program, args) = p.local_command();
            let title = p.name.clone();
            let tab = cx.new(|cx| TerminalView::new_local(title, program, args, cx));
            self.add_tab(tab, Some(p.clone()), window, cx);
        }
    }

    fn open_ssh(&mut self, title: String, params: SshParams, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        let title = if title.is_empty() { format!("{}@{}", params.user, params.host) } else { title };
        let tab = cx.new(|cx| TerminalView::new_ssh(title, params, cx));
        self.add_tab(tab, profile, window, cx);
    }

    fn add_tab(&mut self, tab: Entity<TerminalView>, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        tab.update(cx, |t, _| t.profile = profile);
        cx.subscribe_in(&tab, window, |this, _, ev: &TerminalEvent, window, cx| match ev {
            TerminalEvent::Zoom(d) => {
                let mut s = cx.global::<Look>().settings.clone();
                let next = settings::clamp_size(s.font_size as f64 + *d as f64);
                if next != s.font_size {
                    s.font_size = next;
                    this.apply_settings(s, cx);
                }
            }
            TerminalEvent::Unread => cx.notify(),
            TerminalEvent::ConfirmPaste(text) => {
                let lines = text.trim_end_matches(['\r', '\n']).split(['\r', '\n']).count();
                let (text, tab) = (text.clone(), this.tabs.get(this.active).cloned());
                this.confirm(
                    t_args("term.pasteMultiline", &[("n", &lines.to_string())]),
                    t("term.paste"),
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
        let view = cx.new(|cx| ConfirmView::new(message, ok_label, cx));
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
        let close = move |this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>| {
            if let Some(ix) = this.tabs.iter().position(|t| *t == tab) {
                this.close_at(ix, window, cx);
            }
        };
        if dead {
            close(self, window, cx);
        } else {
            self.confirm(t("tabs.closeConfirm"), t("tabs.close"), Box::new(close), window, cx);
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
            MenuAction::CloseTab(tab) => self.request_close(tab, window, cx),
            MenuAction::CloseAll => self.confirm(t("tabs.closeAllConfirm"), t("tabs.close"), Box::new(|_, _, cx| cx.quit()), window, cx),
            MenuAction::ExportTab(tab) => {
                if let Some(ix) = self.tabs.iter().position(|t| *t == tab) {
                    self.active = ix;
                    self.export_active(cx);
                }
            }
            MenuAction::Connect(p) => self.open_profile(&p, window, cx),
            MenuAction::EditNode(node) => {
                let target = match &node {
                    Node::Profile(p) => FormTarget::Profile(p.clone()),
                    Node::Folder(f) => FormTarget::Folder { id: f.id.clone(), name: f.name.clone() },
                };
                self.show_form(target, "root".into(), window, cx);
            }
            MenuAction::DeleteNode(id) => {
                let name = self.profiles.visible_rows().into_iter().find_map(|(_, n)| match n {
                    Node::Profile(p) if p.id == id => Some(p.name.clone()),
                    Node::Folder(f) if f.id == id => Some(f.name.clone()),
                    _ => None,
                });
                let msg = t_args("sidebar.deleteConfirm", &[("name", &name.unwrap_or_default())]);
                self.confirm(msg, t("common.delete"), Box::new(move |this, _, cx| this.delete_node(&id, cx)), window, cx);
            }
            MenuAction::AddProfile(parent) => self.show_form(FormTarget::Profile(Profile::new("", "powershell")), parent, window, cx),
            MenuAction::AddFolder(parent) => {
                let id = profiles::new_id();
                self.show_form(FormTarget::Folder { id, name: t("sidebar.newFolder") }, parent, window, cx)
            }
        }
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
        cx.notify();
    }

    fn close_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.tabs.remove(ix);
        if self.tabs.is_empty() {
            cx.quit();
            return;
        }
        let next = if self.active > ix || self.active >= self.tabs.len() {
            self.active.saturating_sub(1).min(self.tabs.len() - 1)
        } else {
            self.active
        };
        self.select(next, window, cx);
    }

    fn persist(&mut self) {
        if !self.profiles_ok {
            self.status = Some(t("app.profilesNotSaved").into());
            return;
        }
        self.status = profiles::save(&self.profiles).err();
    }

    fn show_form(&mut self, target: FormTarget, parent: String, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| ProfileForm::new(target, cx));
        cx.subscribe_in(&form, window, move |this, _, ev: &FormEvent, window, cx| {
            match ev {
                FormEvent::Cancelled => {}
                FormEvent::SavedProfile(p, password) => {
                    if !this.profiles.replace_profile(p) {
                        if let Some(f) = this.profiles.find_folder_mut(&parent) {
                            f.open = true;
                            f.children.push(Node::Profile(p.clone()));
                        }
                    }
                    this.persist();
                    if let Some(pw) = password.clone() {
                        let id = p.id.clone();
                        // 이 창을 닫은 뒤 마스터 비밀번호 창이 뜨도록 close_modal 다음에 예약한다
                        this.close_modal(window, cx);
                        this.with_unlock(
                            window,
                            cx,
                            Box::new(move |this, _, cx| {
                                if let Err(e) = this.secrets.save(&id, &pw) {
                                    this.status = Some(e);
                                }
                                cx.notify();
                            }),
                        );
                        return;
                    }
                }
                FormEvent::SavedFolder { id, name } => {
                    if let Some(f) = this.profiles.find_folder_mut(id) {
                        f.name = name.clone();
                    } else if let Some(p) = this.profiles.find_folder_mut(&parent) {
                        p.open = true;
                        p.children.push(Node::Folder(Folder { id: id.clone(), name: name.clone(), open: true, children: vec![] }));
                    }
                    this.persist();
                }
            }
            this.close_modal(window, cx);
        })
        .detach();
        window.focus(&form.focus_handle(cx), cx);
        self.modal = Some(form.into());
        cx.notify();
    }

    /// 잠금이 풀려 있으면 바로, 아니면 마스터 비밀번호 창을 띄운 뒤(취소해도) `then`을 실행한다.
    fn with_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>, then: After) {
        if self.secrets.is_unlocked() {
            return then(self, window, cx);
        }
        let setup = match self.secrets.exists() {
            Ok(exists) => !exists,
            Err(e) => {
                self.status = Some(e);
                return then(self, window, cx);
            }
        };
        let form = cx.new(|cx| MasterForm::new(setup, cx));
        let mut then = Some(then);
        let form_handle = form.clone();
        cx.subscribe_in(&form, window, move |this, _, ev: &MasterEvent, window, cx| {
            let done = match ev {
                MasterEvent::Cancelled => true,
                MasterEvent::Submit(master, confirm) => {
                    let result = if setup {
                        if master != confirm {
                            Err(t("master.mismatch").to_string())
                        } else if master.chars().count() < MIN_MASTER_LEN {
                            Err(t_args("master.tooShort", &[("n", &MIN_MASTER_LEN.to_string())]))
                        } else {
                            this.secrets.setup(master)
                        }
                    } else {
                        this.secrets.unlock(master)
                    };
                    match result {
                        Ok(()) => true,
                        Err(e) => {
                            form_handle.update(cx, |f, cx| f.set_error(e, cx));
                            false
                        }
                    }
                }
            };
            if done {
                this.close_modal(window, cx);
                if let Some(then) = then.take() {
                    then(this, window, cx);
                }
            }
        })
        .detach();
        window.focus(&form.read(cx).first_focus(cx), cx);
        self.modal = Some(form.into());
        cx.notify();
    }

    fn on_edit_event(&mut self, ev: crate::edit::EditEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            crate::edit::EditEvent::Status { name, error } => {
                self.status = Some(match error {
                    Some(e) => t_args("sftp.editFailed", &[("name", &name), ("error", &e)]),
                    None => t_args("sftp.editUploaded", &[("name", &name)]),
                });
                cx.notify();
            }
            crate::edit::EditEvent::Confirm { name, conflict, reply } => {
                let (msg, ok) = if conflict {
                    (t_args("sftp.editConflict", &[("name", &name)]), t("sftp.overwrite"))
                } else {
                    (t_args("sftp.editConfirm", &[("name", &name)]), t("sftp.upload"))
                };
                // 아니오(또는 창이 닫힘)면 reply가 버려져 올리지 않는다
                self.confirm(msg, ok, Box::new(move |_, _, _| {
                    let _ = reply.send(true);
                }), window, cx);
            }
        }
    }

    /// 지금 탭의 터미널 내용(스크롤백 포함)을 텍스트 파일로 저장한다.
    fn export_active(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let (text, name) = {
            let t = tab.read(cx);
            (t.export_text(), format!("{}_{}.txt", crate::buffer::safe_file_name(&t.title), chrono::Local::now().format("%Y%m%d_%H%M%S")))
        };
        if text.is_empty() {
            self.status = Some(t("app.nothingToSave").into());
            return cx.notify();
        }
        let dir = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let result = std::fs::write(&path, text).map_err(|e| t_args("app.saveFailed", &[("path", &path.display().to_string()), ("error", &e.to_string())]));
            this.update(cx, |this, cx| {
                this.status = result.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 지금 탭(SSH)의 서버 파일 창을 연다.
    fn show_sftp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rx) = self.tabs.get(self.active).and_then(|t| t.read(cx).request_sftp()) else {
            self.status = Some(t("app.sftpNeedsSsh").into());
            return cx.notify();
        };
        let edit = crate::sftp_view::EditCtx { tx: self.edit_tx.clone(), key: self.tabs[self.active].read(cx).edit_key.clone(), cancels: self.tabs[self.active].read(cx).edit_cancels.clone() };
        let view = cx.new(|cx| SftpView::new(rx, edit, cx));
        cx.subscribe_in(&view, window, |this, _, _: &SftpEvent, window, cx| this.close_modal(window, cx)).detach();
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = cx.global::<Look>().settings.clone();
        let form = cx.new(|cx| SettingsForm::new(current, cx));
        cx.subscribe_in(&form, window, |this, _, ev: &SettingsEvent, window, cx| {
            match ev {
                SettingsEvent::Saved(s) => this.apply_settings((**s).clone(), cx),
                SettingsEvent::ChangeMaster => {
                    this.close_modal(window, cx);
                    return this.change_master(window, cx);
                }
                SettingsEvent::ResetVault => {
                    this.close_modal(window, cx);
                    return this.confirm(
                        t("vault.resetConfirm"),
                        t("common.delete"),
                        Box::new(|this, _, cx| {
                            this.status = Some(match this.secrets.reset() {
                                Ok(()) => t("vault.resetDone"),
                                Err(e) => e,
                            });
                            cx.notify();
                        }),
                        window,
                        cx,
                    );
                }
                SettingsEvent::Cancelled => {}
            }
            this.close_modal(window, cx);
        })
        .detach();
        window.focus(&form.focus_handle(cx), cx);
        self.modal = Some(form.into());
        cx.notify();
    }

    /// 마스터 비밀번호 바꾸기: 지금 것을 확인한 뒤 새 것을 두 번 받는다.
    fn change_master(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.secrets.exists(), Ok(true)) {
            self.status = Some(t("vault.noVault"));
            return cx.notify();
        }
        let form = cx.new(|cx| MasterForm::new(false, cx));
        let handle = form.clone();
        cx.subscribe_in(&form, window, move |this, _, ev: &MasterEvent, window, cx| match ev {
            MasterEvent::Cancelled => this.close_modal(window, cx),
            MasterEvent::Submit(old, _) => match this.secrets.unlock(old) {
                Ok(()) => {
                    this.close_modal(window, cx);
                    this.ask_new_master(old.clone(), window, cx);
                }
                Err(e) => handle.update(cx, |f, cx| f.set_error(e, cx)),
            },
        })
        .detach();
        window.focus(&form.read(cx).first_focus(cx), cx);
        self.modal = Some(form.into());
        cx.notify();
    }

    fn ask_new_master(&mut self, old: String, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| MasterForm::new(true, cx));
        let handle = form.clone();
        cx.subscribe_in(&form, window, move |this, _, ev: &MasterEvent, window, cx| match ev {
            MasterEvent::Cancelled => this.close_modal(window, cx),
            MasterEvent::Submit(new, confirm) => {
                let result = if new != confirm {
                    Err(t("master.mismatch").to_string())
                } else if new.chars().count() < MIN_MASTER_LEN {
                    Err(t_args("master.tooShort", &[("n", &MIN_MASTER_LEN.to_string())]))
                } else {
                    this.secrets.change_master(&old, new)
                };
                match result {
                    Ok(()) => {
                        this.status = Some(t("vault.changed"));
                        this.close_modal(window, cx);
                    }
                    Err(e) => handle.update(cx, |f, cx| f.set_error(e, cx)),
                }
            }
        })
        .detach();
        window.focus(&form.read(cx).first_focus(cx), cx);
        self.modal = Some(form.into());
        cx.notify();
    }

    /// 설정을 적용(색·글꼴은 열린 탭에 바로)하고 파일에 저장한다.
    fn apply_settings(&mut self, s: settings::Settings, cx: &mut Context<Self>) {
        let dark = match s.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => !matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight),
        };
        self.status = settings::save(&s).err();
        cx.set_global(Look::new(s, dark));
        cx.notify();
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        if let Some(tab) = self.tabs.get(self.active) {
            window.focus(&tab.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<(usize, Node)> = self.profiles.visible_rows().into_iter().map(|(d, n)| (d, n.clone())).collect();
        // 왼쪽 세로 줄: 세션 목록, SFTP
        let side_tab = |id: &'static str, icon: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .h(px(40.))
                .w_full()
                .cursor_pointer()
                .text_size(px(16.))
                .border_l_2()
                .border_color(if on { rgb(accent()) } else { rgb(side_bg()) })
                .bg(if on { rgb(panel_bg()) } else { rgb(side_bg()) })
                .hover(|s| s.bg(rgb(hover())))
                .child(icon)
        };
        let side = div()
            .flex_none()
            .w(px(36.))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(side_bg()))
            .border_r_1()
            .border_color(rgb(line()))
            .child(side_tab("side-sessions", "💻", true))
            .child(side_tab("side-sftp", "📁", false).on_click(cx.listener(|this, _, window, cx| this.show_sftp(window, cx))));

        let list = div()
            .id("profile-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                let items = vec![(t("menu.addProfile"), MenuAction::AddProfile("root".into())), (t("menu.addFolder"), MenuAction::AddFolder("root".into()))];
                this.open_menu(ev.position, items, cx);
            }))
            .children(rows.into_iter().enumerate().map(|(i, (depth, node))| {
                let (id, title, open) = match &node {
                    Node::Folder(f) => (f.id.clone(), f.name.clone(), f.open),
                    Node::Profile(p) => (p.id.clone(), p.name.clone(), false),
                };
                let icon = match &node {
                    Node::Folder(_) => if open { "▾" } else { "▸" },
                    Node::Profile(p) if p.is_ssh() => "🔐",
                    Node::Profile(_) => "💻",
                };
                let open_id = id.clone();
                let open_node = node.clone();
                let is_folder = matches!(node, Node::Folder(_));
                let hint = self.drop_hint.as_ref().filter(|(h, _)| *h == id).map(|(_, p)| *p);
                let (drag_id, hover_id, drop_id) = (id.clone(), id.clone(), id.clone());
                let ghost = title.clone();
                let menu_items: Vec<(String, MenuAction)> = match &node {
                    Node::Folder(f) => vec![
                        (t("menu.addProfile"), MenuAction::AddProfile(f.id.clone())),
                        (t("menu.addFolder"), MenuAction::AddFolder(f.id.clone())),
                        (t("menu.edit"), MenuAction::EditNode(node.clone())),
                        (t("menu.delete"), MenuAction::DeleteNode(f.id.clone())),
                    ],
                    Node::Profile(p) => vec![
                        (t("menu.connect"), MenuAction::Connect(p.clone())),
                        (t("menu.edit"), MenuAction::EditNode(node.clone())),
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
                    .pl(px(8. + 14. * depth as f32))
                    .pr(px(8.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(rgb(text()))
                    .hover(|s| s.bg(rgb(hover())))
                    .when(hint == Some(profiles::DropPos::Before), |d| d.border_t_2().border_color(rgb(accent())))
                    .when(hint == Some(profiles::DropPos::After), |d| d.border_b_2().border_color(rgb(accent())))
                    .when(hint == Some(profiles::DropPos::Inside), |d| d.bg(rgb(selected())))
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
                            if rel < 0.25 { profiles::DropPos::Before } else if rel > 0.75 { profiles::DropPos::After } else { profiles::DropPos::Inside }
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
                    .child(div().flex_none().child(icon))
                    .child(div().overflow_hidden().whitespace_nowrap().child(title))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_menu(ev.position, menu_items.clone(), cx)
                    }))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| match &open_node {
                        Node::Folder(_) => {
                            if let Some(f) = this.profiles.find_folder_mut(&open_id) {
                                f.open = !f.open;
                            }
                            this.persist();
                            cx.notify();
                        }
                        Node::Profile(p) => {
                            if ev.click_count() >= 2 {
                                this.open_profile(p, window, cx)
                            }
                        }
                    }))
            }));

        let status = div()
            .flex_none()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(rgb(line()))
            .text_size(px(12.))
            .text_color(rgb(if self.status.is_some() { danger() } else { text_dim() }))
            .child(self.status.clone().unwrap_or_else(|| t("sidebar.hint")));

        let pane = div().w(px(self.sidebar_w)).flex_none().h_full().flex().flex_col().bg(rgb(panel_bg())).child(list).child(status);
        let splitter = div()
            .id("sidebar-splitter")
            .flex_none()
            .w(px(5.))
            .h_full()
            .cursor_col_resize()
            .hover(|s| s.bg(rgb(accent())))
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
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let term_bg = cx.global::<Look>().palette.bg;
        // 보이는 탭만 "보임"으로 표시하고, 지금 탭의 안 읽음 점은 지운다
        for (i, tab) in self.tabs.iter().enumerate() {
            let active = i == self.active;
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
        let win_btn = |id: &'static str, glyph: &'static str, area: gpui::WindowControlArea, close: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h_full()
                .flex_none()
                .text_size(px(12.))
                .window_control_area(area)
                .hover(move |s| if close { s.bg(rgb(0xe81123)).text_color(rgb(0xffffff)) } else { s.bg(rgb(hover2())) })
                .child(glyph)
        };
        let scroll = self.tab_scroll.clone();
        let scroll_btn = |id: &'static str, glyph: &'static str, dir: f32| {
            let scroll = scroll.clone();
            div().id(id).flex().items_center().px_2().flex_none().cursor_pointer().child(glyph).hover(|s| s.bg(rgb(hover()))).on_click(move |_, _, cx| {
                let mut o = scroll.offset();
                o.x = (o.x - px(dir * 170.)).min(px(0.)).max(-scroll.max_offset().x);
                scroll.set_offset(o);
                cx.refresh_windows();
            })
        };
        let tab_bar = div()
            .flex()
            .flex_row()
            .h(px(36.))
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
                        div()
                            .id(("tab", i))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px(px(12.))
                            .w(px(170.))
                            .flex_none()
                            .border_r_1()
                            .border_color(rgb(line()))
                            .border_b_2()
                            .border_color(if active { rgb(accent()) } else { rgb(panel_bg()) })
                            .bg(if active { rgb(tab_active_bg()) } else { rgb(panel_bg()) })
                            .cursor_pointer()
                            .hover(|s| if active { s } else { s.bg(rgb(hover())) })
                            .on_drag(DraggedTab(i), move |_, _, _, cx| cx.new(|_| TabGhost(title.clone())))
                            .drag_over::<DraggedTab>(|s, _, _, _| s.bg(rgb(hover2())))
                            .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| this.move_tab(d.0, i, window, cx)))
                            .when(unread, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(rgb(accent()))))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(13.))
                                    .when(active, |d| d.font_weight(gpui::FontWeight::BOLD))
                                    .when(!active, |d| d.opacity(0.7))
                                    .when(dead, |d| d.line_through())
                                    .child(tab.read(cx).title.clone()),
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
                                    if dead {
                                        items.push((t("tabs.reconnect"), MenuAction::Reconnect(tab.clone())));
                                    }
                                    items.push((t("tabs.export"), MenuAction::ExportTab(tab.clone())));
                                    items.push((t("tabs.close"), MenuAction::CloseTab(tab.clone())));
                                    items.push((t("tabs.closeAll"), MenuAction::CloseAll));
                                    this.open_menu(ev.position, items, cx);
                                })
                            })
                            .on_click(cx.listener(move |this, _, window, cx| this.select(i, window, cx)))
                    })),
            )
            .child(scroll_btn("tabs-right", "›", 1.0))
            .child(
                div().id("new-tab").flex().items_center().px_3().flex_none().cursor_pointer().child("+").hover(|s| s.bg(rgb(hover()))).on_click(cx.listener(|this, _, window, cx| {
                    this.open_profile(&Profile::new("Windows PowerShell", "powershell"), window, cx)
                })),
            )
            // 남는 자리는 창을 끄는 영역
            .child(div().flex_1().h_full().window_control_area(gpui::WindowControlArea::Drag))
            .child(
                div().id("open-settings").flex().items_center().px_3().flex_none().cursor_pointer().child("⚙").hover(|s| s.bg(rgb(hover()))).on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))),
            )
            .child(win_btn("win-min", "—", gpui::WindowControlArea::Min, false))
            .child(win_btn("win-max", "☐", gpui::WindowControlArea::Max, false))
            .child(win_btn("win-close", "✕", gpui::WindowControlArea::Close, true));

        let content = div().flex().flex_row().flex_1().min_h_0().child(div().flex_1().min_w_0().h_full().child(self.tabs[self.active].clone()));
        let content = if self.sidebar_open { div().flex().flex_row().flex_1().min_h_0().child(self.sidebar(cx)).child(content) } else { content };

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(term_bg))
            .on_action(cx.listener(|this, _: &NewTab, w, cx| this.open_profile(&Profile::new("Windows PowerShell", "powershell"), w, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| {
                if let Some(tab) = this.tabs.get(this.active).cloned() {
                    this.request_close(tab, w, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| {
                let n = (this.active + 1) % this.tabs.len();
                this.select(n, w, cx)
            }))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| {
                let n = (this.active + this.tabs.len() - 1) % this.tabs.len();
                this.select(n, w, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, w, cx| this.show_settings(w, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if this.resizing {
                    let max = (f32::from(ev.position.x) - 36.).max(160.);
                    this.sidebar_w = max.clamp(160., 700.);
                    cx.notify();
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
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
                // 바깥을 누르면 닫히는 투명 판 위에 메뉴를 띄운다
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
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
                                .min_w(px(150.))
                                .py_1()
                                .rounded_md()
                                .bg(rgb(panel_bg()))
                                .border_1()
                                .border_color(rgb(line()))
                                .text_size(px(13.))
                                .text_color(rgb(text()))
                                .children(items.into_iter().enumerate().map(|(i, (label, action))| {
                                    div()
                                        .id(("menu-item", i))
                                        .px_3()
                                        .py_1()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgb(hover())))
                                        .child(label)
                                        .on_click(cx.listener(move |this, _, window, cx| this.run_menu(action.clone(), window, cx)))
                                })),
                        ),
                )
            })
            .when_some(self.modal.clone(), |d, form| {
                d.child(div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().bg(rgba(0x000000aa)).occlude().child(form))
            })
    }
}
