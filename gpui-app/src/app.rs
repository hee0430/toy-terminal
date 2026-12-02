//! 앱 본체: 탭 바, 프로필 사이드바, 편집 창, 단축키.
use crate::i18n::{t, t_args};
use gpui::{AnyView, Context, Entity, Focusable, Window, actions, div, prelude::*, px, rgb, rgba};

use crate::master_form::{MasterEvent, MasterForm};
use crate::profile_form::{FormEvent, FormTarget, ProfileForm};
use crate::profiles::{self, Folder, Node, Profile};
use crate::secrets::{MIN_MASTER_LEN, Secrets};
use crate::ssh::SshParams;
use crate::settings::{self, Look};
use crate::settings_form::{SettingsEvent, SettingsForm};
use crate::sftp_view::{SftpEvent, SftpView};
use crate::terminal::{TerminalEvent, TerminalView};
use crate::widgets::{BAR_BG, DANGER, HOVER_BG, PANEL_BG, TEXT, TEXT_DIM, button};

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

pub struct AppView {
    secrets: Secrets,
    tabs: Vec<Entity<TerminalView>>,
    active: usize,
    profiles: Folder,
    /// profiles.json을 읽지 못했으면 false. 이때 저장하면 깨진 파일을 덮어쓰므로 저장을 막는다.
    profiles_ok: bool,
    sidebar_open: bool,
    modal: Option<AnyView>,
    /// 삭제 확인을 기다리는 항목 id (한 번 더 누르면 지운다)
    confirm_delete: Option<String>,
    status: Option<String>,
}

impl AppView {
    pub fn new(initial_ssh: Option<SshParams>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (profiles, profiles_ok, status) = match profiles::load() {
            Ok(p) => (p, true, None),
            Err(e) => (profiles::default_tree(), false, Some(e)),
        };
        let status = status.or_else(|| cx.global::<Look>().load_error.clone());
        let mut view = Self {
            secrets: Secrets::default(),
            tabs: Vec::new(),
            active: 0,
            profiles,
            profiles_ok,
            sidebar_open: true,
            modal: None,
            confirm_delete: None,
            status,
        };
        match initial_ssh {
            Some(params) => view.open_ssh(params.host.clone(), params, window, cx),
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
            if has_saved {
                // 저장된 비밀번호가 있으면 잠금을 풀고 쓴다. 풀지 못하면 접속 화면에서 직접 묻는다.
                self.with_unlock(
                    window,
                    cx,
                    Box::new(move |this, window, cx| {
                        let mut params = params;
                        params.password = this.secrets.get(&id).ok().flatten();
                        this.open_ssh(title, params, window, cx);
                    }),
                );
            } else {
                self.open_ssh(title, params, window, cx);
            }
        } else {
            let (program, args) = p.local_command();
            let title = p.name.clone();
            let tab = cx.new(|cx| TerminalView::new_local(title, program, args, cx));
            self.add_tab(tab, window, cx);
        }
    }

    fn open_ssh(&mut self, title: String, params: SshParams, window: &mut Window, cx: &mut Context<Self>) {
        let title = if title.is_empty() { format!("{}@{}", params.user, params.host) } else { title };
        let tab = cx.new(|cx| TerminalView::new_ssh(title, params, cx));
        self.add_tab(tab, window, cx);
    }

    fn add_tab(&mut self, tab: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(&tab, window, |this, tab, _: &TerminalEvent, window, cx| {
            if let Some(ix) = this.tabs.iter().position(|t| t == tab) {
                this.close_at(ix, window, cx);
            }
        })
        .detach();
        self.tabs.push(tab);
        self.select(self.tabs.len() - 1, window, cx);
    }

    fn select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix;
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

    /// 지금 탭의 터미널 내용(스크롤백 포함)을 텍스트 파일로 저장한다.
    fn export_active(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let (text, name) = {
            let t = tab.read(cx);
            (t.export_text(), format!("{}.txt", crate::buffer::safe_file_name(&t.title)))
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
        let view = cx.new(|cx| SftpView::new(rx, cx));
        cx.subscribe_in(&view, window, |this, _, _: &SftpEvent, window, cx| this.close_modal(window, cx)).detach();
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some(view.into());
        cx.notify();
    }

    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = cx.global::<Look>().settings.clone();
        let form = cx.new(|cx| SettingsForm::new(current, cx));
        cx.subscribe_in(&form, window, |this, _, ev: &SettingsEvent, window, cx| {
            if let SettingsEvent::Saved(s) = ev {
                this.apply_settings((**s).clone(), cx);
            }
            this.close_modal(window, cx);
        })
        .detach();
        window.focus(&form.focus_handle(cx), cx);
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
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_2()
            .h(px(34.))
            .flex_none()
            .child(div().text_color(rgb(TEXT_DIM)).text_size(px(12.)).child(t("common.profile")))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(button("add-profile", t("sidebar.addProfile"), false).on_click(cx.listener(|this, _, window, cx| {
                        this.show_form(FormTarget::Profile(Profile::new("", "powershell")), "root".into(), window, cx)
                    })))
                    .child(button("open-settings", "⚙", false).on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))))
                    .child(button("add-folder", t("sidebar.addFolder"), false).on_click(cx.listener(|this, _, window, cx| {
                        let id = profiles::new_id();
                        this.show_form(FormTarget::Folder { id, name: t("sidebar.newFolder").into() }, "root".into(), window, cx)
                    }))),
            );

        let list = div().id("profile-list").flex_1().overflow_y_scroll().children(rows.into_iter().enumerate().map(|(i, (depth, node))| {
            let (id, title, is_folder, open) = match &node {
                Node::Folder(f) => (f.id.clone(), f.name.clone(), true, f.open),
                Node::Profile(p) => (p.id.clone(), p.name.clone(), false, false),
            };
            let icon = match &node {
                Node::Folder(_) => if open { "▾" } else { "▸" },
                Node::Profile(p) if p.is_ssh() => "🔐",
                Node::Profile(_) => "💻",
            };
            let group = gpui::SharedString::from(format!("row-{i}"));
            let confirming = self.confirm_delete.as_deref() == Some(id.as_str());

            let (open_id, del_id, add_id) = (id.clone(), id.clone(), id.clone());
            let edit_node = node.clone();
            let del_node = node.clone();
            let open_node = node.clone();

            let actions = div()
                .flex()
                .flex_row()
                .gap_1()
                .when(!confirming, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                .when(is_folder, |d| {
                    d.child(div().id(("add", i)).px_1().child("＋").hover(|s| s.bg(rgb(0x555555))).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.show_form(FormTarget::Profile(Profile::new("", "powershell")), add_id.clone(), window, cx);
                    })))
                })
                .child(div().id(("edit", i)).px_1().child("✎").hover(|s| s.bg(rgb(0x555555))).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let target = match &edit_node {
                        Node::Profile(p) => FormTarget::Profile(p.clone()),
                        Node::Folder(f) => FormTarget::Folder { id: f.id.clone(), name: f.name.clone() },
                    };
                    this.show_form(target, "root".into(), window, cx);
                })))
                .child(
                    div()
                        .id(("del", i))
                        .px_1()
                        .text_color(rgb(DANGER))
                        .child(if confirming { t("sidebar.confirmDelete") } else { "×".to_string() })
                        .hover(|s| s.bg(rgb(0x555555)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.confirm_delete.as_deref() == Some(del_id.as_str()) {
                                this.confirm_delete = None;
                                this.profiles.remove(&del_id);
                                this.persist();
                                // 지운 프로필에 저장된 비밀번호도 함께 지운다 (마스터 비밀번호 없이 가능)
                                let mut ids = Vec::new();
                                profile_ids(&del_node, &mut ids);
                                for id in ids {
                                    if let Err(e) = this.secrets.delete(&id) {
                                        this.status = Some(e);
                                    }
                                }
                            } else {
                                this.confirm_delete = Some(del_id.clone());
                            }
                            cx.notify();
                        })),
                );

            div()
                .id(("row", i))
                .group(group)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .h(px(28.))
                .pl(px(8. + 14. * depth as f32))
                .pr_2()
                .gap_1()
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(rgb(TEXT))
                .hover(|s| s.bg(rgb(HOVER_BG)))
                .child(div().flex().flex_row().gap_2().overflow_hidden().child(icon).child(title))
                .child(actions)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.confirm_delete = None;
                    match &open_node {
                        Node::Folder(_) => {
                            if let Some(f) = this.profiles.find_folder_mut(&open_id) {
                                f.open = !f.open;
                            }
                            this.persist();
                            cx.notify();
                        }
                        Node::Profile(p) => this.open_profile(p, window, cx),
                    }
                }))
        }));

        div().w(px(240.)).flex_none().h_full().flex().flex_col().bg(rgb(PANEL_BG)).child(header).child(list)
    }
}

impl Render for AppView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let term_bg = cx.global::<Look>().palette.bg;
        let tab_bar = div()
            .flex()
            .flex_row()
            .h(px(34.))
            .flex_none()
            .bg(rgb(BAR_BG))
            .text_color(rgb(TEXT))
            .child(
                div().id("toggle-sidebar").flex().items_center().px_3().child("☰").hover(|s| s.bg(rgb(HOVER_BG))).on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_open = !this.sidebar_open;
                    cx.notify();
                })),
            )
            .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                let active = i == self.active;
                div()
                    .id(("tab", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .bg(if active { rgb(term_bg) } else { rgb(BAR_BG) })
                    .child(tab.read(cx).title.clone())
                    .child(div().id(("close", i)).px_1().child("×").hover(|s| s.bg(rgb(0x555555))).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_at(i, window, cx);
                    })))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(i, window, cx)))
            }))
            .child(
                div().id("new-tab").flex().items_center().px_3().child("+").hover(|s| s.bg(rgb(HOVER_BG))).on_click(cx.listener(|this, _, window, cx| {
                    this.open_profile(&Profile::new("Windows PowerShell", "powershell"), window, cx)
                })),
            )
            .child(div().id("open-sftp").flex().items_center().px_3().child("📁 SFTP").hover(|s| s.bg(rgb(HOVER_BG))).on_click(cx.listener(|this, _, window, cx| this.show_sftp(window, cx))))
            .child(div().id("export-text").flex().items_center().px_3().child(t("app.export")).hover(|s| s.bg(rgb(HOVER_BG))).on_click(cx.listener(|this, _, _, cx| this.export_active(cx))))
            .when_some(self.status.clone(), |d, s| d.child(div().flex().items_center().px_3().text_size(px(12.)).text_color(rgb(DANGER)).child(s)));

        let content = div().flex().flex_row().flex_1().min_h_0().child(div().flex_1().min_w_0().h_full().child(self.tabs[self.active].clone()));
        let content = if self.sidebar_open { div().flex().flex_row().flex_1().min_h_0().child(self.sidebar(cx)).child(content) } else { content };

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(term_bg))
            .on_action(cx.listener(|this, _: &NewTab, w, cx| this.open_profile(&Profile::new("Windows PowerShell", "powershell"), w, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| this.close_at(this.active, w, cx)))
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
            .child(tab_bar)
            .child(content)
            .when_some(self.modal.clone(), |d, form| {
                d.child(div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().bg(rgba(0x000000aa)).occlude().child(form))
            })
    }
}
