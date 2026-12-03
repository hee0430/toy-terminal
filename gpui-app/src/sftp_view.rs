//! SFTP 파일 창: 서버 폴더를 보고, 올리고, 내려받고, 폴더를 만들고, 지운다.
//! 목록의 줄을 누르면 선택이 켜지고 꺼지며, 폴더는 `열기`로 들어간다.
use crate::i18n::{t, t_args};
use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, PathPromptOptions, Window, div, prelude::*, px, rgb};
use russh_sftp::client::SftpSession;

use crate::sftp::{self, DownloadPlan, Entry, RemoteItem, UploadPlan};
use crate::ssh;
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{hover2, accent, danger, hover, panel_bg, text, text_dim, button, label, line};

/// 파일 편집(더블클릭)에 필요한 것: 감시 결과를 보낼 곳, 탭 키, 이 탭의 감시 깃발 목록
pub struct EditCtx {
    pub tx: crate::edit::EditTx,
    pub key: String,
    pub cancels: Arc<std::sync::Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>>,
}

pub enum SftpEvent {
    Close,
}

/// 같은 이름의 파일을 덮어써도 되는지 사용자 확인을 기다리는 전송
enum Pending {
    Download(DownloadPlan),
    Upload(UploadPlan),
}

pub struct SftpView {
    edit: EditCtx,
    sftp: Option<Arc<SftpSession>>,
    path: String,
    entries: Vec<Entry>,
    selected: BTreeSet<String>,
    path_field: Entity<TextField>,
    new_folder: Entity<TextField>,
    /// 진행 중인 일 설명 (있으면 버튼이 잠긴다)
    busy: Option<String>,
    /// 전송 진행: (끝난 개수, 전체 개수)
    progress: Option<(Arc<std::sync::atomic::AtomicUsize>, usize)>,
    message: Option<String>,
    error: Option<String>,
    pending: Option<Pending>,
    confirm_delete: bool,
    focus_handle: FocusHandle,
}

impl EventEmitter<SftpEvent> for SftpView {}

fn human(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[i]) }
}

impl SftpView {
    /// `rx`는 SSH 접속이 열어 주는 SFTP 채널을 기다리는 쪽
    pub fn new(rx: tokio::sync::oneshot::Receiver<Result<Arc<SftpSession>, String>>, edit: EditCtx, cx: &mut Context<Self>) -> Self {
        let path_field = cx.new(|cx| TextField::new("/", false, cx));
        let new_folder = cx.new(|cx| TextField::new(&t("sftp.newFolderPh"), false, cx));
        cx.subscribe(&path_field, |this, field, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                let p = field.read(cx).text().trim().to_string();
                this.refresh(p, cx);
            }
        })
        .detach();
        cx.subscribe(&new_folder, |this, _, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                this.make_folder(cx);
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err(t("sftp.sshClosed").into()));
            this.update(cx, |this, cx| match res {
                Ok(s) => {
                    this.sftp = Some(s);
                    this.refresh(String::new(), cx);
                }
                Err(e) => {
                    this.error = Some(t_args("sftp.openFailed", &[("error", &e)]));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        Self {
            edit,
            sftp: None,
            path: String::new(),
            entries: Vec::new(),
            selected: BTreeSet::new(),
            path_field,
            new_folder,
            busy: Some(t("sftp.opening").into()),
            progress: None,
            message: None,
            error: None,
            pending: None,
            confirm_delete: false,
            focus_handle: cx.focus_handle(),
        }
    }

    /// 접속 작업(비동기)을 돌리고 끝나면 화면 쪽에서 `done`을 실행한다.
    fn run<T: Send + 'static>(
        &mut self,
        what: String,
        fut: impl Future<Output = Result<T, String>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        self.busy = Some(what);
        self.error = None;
        self.message = None;
        let task = ssh::runtime().spawn(fut);
        cx.spawn(async move |this, cx| {
            let res = task.await.unwrap_or_else(|e| Err(e.to_string()));
            this.update(cx, |this, cx| {
                this.busy = None;
                this.progress = None;
                match res {
                    Ok(v) => done(this, v, cx),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        self.pending = None;
        self.confirm_delete = false;
        self.run(t("sftp.loading"), async move { sftp::list(&s, &path).await }, cx, |this, l, cx| {
            this.path = l.path.clone();
            this.entries = l.entries;
            this.selected.clear();
            this.path_field.update(cx, |f, cx| f.set_text(&l.path, cx));
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.refresh(self.path.clone(), cx);
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        self.refresh(sftp::normalize(&format!("{}/..", self.path)), cx);
    }

    fn make_folder(&mut self, cx: &mut Context<Self>) {
        let name = self.new_folder.read(cx).text().trim().to_string();
        if name.is_empty() || !sftp::safe_name(&name) {
            self.error = Some(t("sftp.badFolderName").into());
            return cx.notify();
        }
        let Some(s) = self.sftp.clone() else { return };
        let full = sftp::join(&self.path, &name);
        self.run(t("sftp.creating"), async move { sftp::mkdirs(&s, &[full]).await }, cx, |this, _, cx| {
            this.new_folder.update(cx, |f, cx| f.set_text("", cx));
            this.reload(cx);
        });
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_delete {
            self.confirm_delete = true;
            return cx.notify();
        }
        self.confirm_delete = false;
        let Some(s) = self.sftp.clone() else { return };
        let items: Vec<(String, bool)> = self.entries.iter().filter(|e| self.selected.contains(&e.name)).map(|e| (sftp::join(&self.path, &e.name), e.is_dir)).collect();
        self.run(
            t("sftp.deleting"),
            async move {
                for (p, is_dir) in &items {
                    sftp::remove(&s, p, *is_dir).await?;
                }
                Ok(items.len())
            },
            cx,
            |this, n, cx| {
                this.reload(cx);
                this.message = Some(t_args("sftp.deleted", &[("n", &n.to_string())]));
            },
        );
    }

    /// 전송을 시작하며 진행 표시를 켠다. 끝나면 `run`이 지운다. 표시를 갱신하려고 잠깐씩 화면을 다시 그린다.
    fn track(&mut self, total: usize, cx: &mut Context<Self>) -> Arc<std::sync::atomic::AtomicUsize> {
        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.progress = Some((counter.clone(), total));
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                match this.update(cx, |this, cx| {
                    cx.notify();
                    this.progress.is_some()
                }) {
                    Ok(true) => {}
                    _ => return,
                }
            }
        })
        .detach();
        counter
    }

    /// 파일별 실패를 모아 한 줄로 만든다 (앞 3개만 보이고 나머지는 개수로)
    fn failure_summary(fails: &[String]) -> Option<String> {
        if fails.is_empty() {
            return None;
        }
        let shown = fails.iter().take(3).cloned().collect::<Vec<_>>().join("
");
        Some(if fails.len() > 3 { format!("{shown}
{}", t_args("sftp.moreFails", &[("n", &(fails.len() - 3).to_string())])) } else { shown })
    }

    // ---------- 내려받기 ----------

    fn start_download(&mut self, cx: &mut Context<Self>) {
        let items: Vec<RemoteItem> =
            self.entries.iter().filter(|e| self.selected.contains(&e.name)).map(|e| RemoteItem { path: sftp::join(&self.path, &e.name), name: e.name.clone(), is_dir: e.is_dir }).collect();
        if items.is_empty() {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(t("sftp.pickDest").into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dirs))) = rx.await else { return };
            let Some(dest) = dirs.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                let Some(s) = this.sftp.clone() else { return };
                this.run(t("sftp.planDown"), async move { sftp::plan_download(&s, items, &dest).await }, cx, |this, plan, cx| {
                    let overwrite = plan.files.iter().any(|f| f.exists);
                    if overwrite {
                        this.pending = Some(Pending::Download(plan));
                    } else {
                        this.do_download(plan, cx);
                    }
                });
            })
            .ok();
        })
        .detach();
    }

    fn do_download(&mut self, plan: DownloadPlan, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let skipped = plan.skipped;
        let counter = self.track(plan.files.len(), cx);
        self.run(
            t("sftp.downloading"),
            async move {
                sftp::local_mkdirs(&plan.dirs).await?;
                let mut fails = Vec::new();
                for f in &plan.files {
                    if let Err(e) = sftp::download(&s, &f.remote, &f.local).await {
                        fails.push(format!("{}: {e}", f.remote));
                    }
                    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Ok((plan.files.len() - fails.len(), fails))
            },
            cx,
            move |this, (n, fails), _| {
                this.error = Self::failure_summary(&fails);
                this.message = Some(if skipped > 0 { t_args("sftp.downloadedSkipped", &[("n", &n.to_string()), ("skipped", &skipped.to_string())]) } else { t_args("sftp.downloaded", &[("n", &n.to_string())]) });
            },
        );
    }

    // ---------- 올리기 ----------

    fn start_upload(&mut self, directories: bool, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: !directories, directories, multiple: !directories, prompt: Some(t("sftp.pickUpload").into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update(cx, |this, cx| {
                let Some(s) = this.sftp.clone() else { return };
                let dest = this.path.clone();
                let paths: Vec<PathBuf> = paths;
                this.run(t("sftp.planUp"), async move { sftp::plan_upload(&s, paths, &dest).await }, cx, |this, plan, cx| {
                    if plan.existing > 0 {
                        this.pending = Some(Pending::Upload(plan));
                    } else {
                        this.do_upload(plan, cx);
                    }
                });
            })
            .ok();
        })
        .detach();
    }

    fn do_upload(&mut self, plan: UploadPlan, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let skipped = plan.skipped;
        let counter = self.track(plan.files.len(), cx);
        self.run(
            t("sftp.uploading"),
            async move {
                sftp::mkdirs(&s, &plan.dirs).await?;
                let mut fails = Vec::new();
                for (l, r) in &plan.files {
                    if let Err(e) = sftp::upload(&s, l, r).await {
                        fails.push(format!("{r}: {e}"));
                    }
                    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Ok((plan.files.len() - fails.len(), fails))
            },
            cx,
            move |this, (n, fails), cx| {
                this.reload(cx);
                let err = Self::failure_summary(&fails);
                this.message = Some(if skipped > 0 { t_args("sftp.uploadedSkipped", &[("n", &n.to_string()), ("skipped", &skipped.to_string())]) } else { t_args("sftp.uploaded", &[("n", &n.to_string())]) });
                this.error = err;
            },
        );
    }

    /// 서버 파일을 내려받아 편집기로 연다. 저장하면 올릴지 묻는다.
    fn edit_remote(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let remote = sftp::join(&self.path, &name);
        let editor = Some(cx.global::<crate::settings::Look>().settings.editor.clone()).filter(|e| !e.is_empty());
        let (tx, key) = (self.edit.tx.clone(), self.edit.key.clone());
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.edit.cancels.lock().unwrap().push(cancel.clone());
        let what = t_args("sftp.editOpening", &[("name", &name)]);
        self.run(what, async move { crate::edit::start(s, &key, &remote, editor, tx, cancel).await }, cx, |this, _, _| {
            this.message = Some(t("sftp.editOpened"));
        });
    }

    /// 줄을 두 번 눌렀을 때: 폴더는 열고, 파일은 설정의 "더블클릭 동작"을 따른다.
    fn double_click(&mut self, e: Entry, cx: &mut Context<Self>) {
        if e.is_dir {
            let p = sftp::join(&self.path, &e.name);
            return self.refresh(p, cx);
        }
        let mode = cx.global::<crate::settings::Look>().settings.dblclick.clone();
        if mode == "none" {
            return;
        }
        if crate::edit::is_editable(&e.name, e.size) {
            return self.edit_remote(e.name, cx);
        }
        if e.size > crate::edit::MAX_EDIT_BYTES && crate::edit::has_text_name(&e.name) {
            self.message = Some(t_args("sftp.tooBig", &[("name", &e.name), ("size", &human(e.size)), ("max", &(crate::edit::MAX_EDIT_BYTES / 1024 / 1024).to_string())]));
        }
        if mode == "edit-download" {
            self.selected.clear();
            self.selected.insert(e.name);
            self.start_download(cx);
        }
    }

    fn confirm_pending(&mut self, ok: bool, cx: &mut Context<Self>) {
        match (self.pending.take(), ok) {
            (Some(Pending::Download(p)), true) => self.do_download(p, cx),
            (Some(Pending::Upload(p)), true) => self.do_upload(p, cx),
            _ => cx.notify(),
        }
    }
}

impl Focusable for SftpView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SftpView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.busy.is_none() && self.sftp.is_some();
        let has_sel = !self.selected.is_empty();
        // 잠긴 버튼은 눌러도 반응하지 않게 흐리게만 보이고, 핸들러는 idle일 때만 일한다.
        let btn = |id: &'static str, text: String, enabled: bool| button(id, text, false).when(!enabled, |b| b.opacity(0.4));

        let toolbar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1()
            .child(btn("sftp-up", t("sftp.up"), idle).on_click(cx.listener(|this, _, _, cx| {
                if this.busy.is_none() {
                    this.go_up(cx)
                }
            })))
            .child(btn("sftp-reload", t("sftp.reload"), idle).on_click(cx.listener(|this, _, _, cx| {
                if this.busy.is_none() {
                    this.reload(cx)
                }
            })))
            .child(btn("sftp-upload", t("sftp.uploadFile"), idle).on_click(cx.listener(|this, _, _, cx| {
                if this.busy.is_none() && this.sftp.is_some() {
                    this.start_upload(false, cx)
                }
            })))
            .child(btn("sftp-upload-dir", t("sftp.uploadDir"), idle).on_click(cx.listener(|this, _, _, cx| {
                if this.busy.is_none() && this.sftp.is_some() {
                    this.start_upload(true, cx)
                }
            })))
            .child(btn("sftp-download", t("sftp.download"), idle && has_sel).on_click(cx.listener(|this, _, _, cx| {
                if this.busy.is_none() {
                    this.start_download(cx)
                }
            })))
            .child(
                button("sftp-delete", if self.confirm_delete { t("sftp.confirmDelete") } else { t("common.delete") }, false)
                    .text_color(rgb(danger()))
                    .when(!(idle && has_sel), |b| b.opacity(0.4))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.busy.is_none() && !this.selected.is_empty() {
                            this.delete_selected(cx)
                        }
                    })),
            );

        let rows = self.entries.iter().enumerate().map(|(i, e)| {
            let selected = self.selected.contains(&e.name);
            let (name, is_dir) = (e.name.clone(), e.is_dir);
            let open_name = e.name.clone();
            let entry = e.clone();
            div()
                .id(("sftp-row", i))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .h(px(26.))
                .px_2()
                .gap_2()
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(rgb(text()))
                .when(selected, |d| d.bg(rgb(0x2a4a7a)))
                .when(!selected, |d| d.hover(|s| s.bg(rgb(hover()))))
                .child(div().flex().flex_row().gap_2().overflow_hidden().child(if is_dir { "📁" } else { "📄" }).child(e.name.clone()))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .when(is_dir, |d| {
                            d.child(div().id(("sftp-open", i)).px_2().text_color(rgb(accent())).hover(|s| s.bg(rgb(hover2()))).child(t("sftp.open")).on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.busy.is_none() {
                                    let p = sftp::join(&this.path, &open_name);
                                    this.refresh(p, cx);
                                }
                            })))
                        })
                        .when(!is_dir, |d| d.child(div().text_color(rgb(text_dim())).child(human(e.size)))),
                )
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    this.confirm_delete = false;
                    if ev.click_count() >= 2 {
                        if this.busy.is_none() {
                            this.double_click(entry.clone(), cx);
                        }
                        return;
                    }
                    if !this.selected.remove(&name) {
                        this.selected.insert(name.clone());
                    }
                    cx.notify();
                }))
        });

        let pending = self.pending.as_ref().map(|p| match p {
            Pending::Download(plan) => t_args("sftp.overwriteDown", &[("n", &plan.files.iter().filter(|f| f.exists).count().to_string())]),
            Pending::Upload(plan) => t_args("sftp.overwriteUp", &[("n", &plan.existing.to_string())]),
        });

        div()
            .track_focus(&self.focus_handle)
            .w(px(720.))
            .h(px(520.))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_md()
            .bg(rgb(panel_bg()))
            .border_1()
            .border_color(rgb(line()))
            .text_color(rgb(text()))
            .child(label(t("sftp.title")).text_size(px(14.)).text_color(rgb(text())))
            .child(self.path_field.clone())
            .child(toolbar)
            .child(div().id("sftp-list").flex_1().min_h_0().overflow_y_scroll().border_1().border_color(rgb(line())).children(rows))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(div().flex_1().child(self.new_folder.clone()))
                    .child(btn("sftp-mkdir", t("sftp.mkdir"), idle).on_click(cx.listener(|this, _, _, cx| {
                        if this.busy.is_none() && this.sftp.is_some() {
                            this.make_folder(cx)
                        }
                    }))),
            )
            .when_some(pending, |d, text| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().text_size(px(12.)).text_color(rgb(danger())).child(text))
                        .child(button("sftp-ow-yes", t("sftp.overwrite"), true).on_click(cx.listener(|this, _, _, cx| this.confirm_pending(true, cx))))
                        .child(button("sftp-ow-no", t("common.cancel"), false).on_click(cx.listener(|this, _, _, cx| this.confirm_pending(false, cx)))),
                )
            })
            .when_some(self.busy.clone(), |d, t| {
                let t = match &self.progress {
                    Some((c, total)) => format!("{t} ({}/{total})", c.load(std::sync::atomic::Ordering::Relaxed).min(*total)),
                    None => t,
                };
                d.child(div().text_size(px(12.)).text_color(rgb(accent())).child(t))
            })
            .when_some(self.message.clone(), |d, t| d.child(div().text_size(px(12.)).text_color(rgb(text_dim())).child(t)))
            .when_some(self.error.clone(), |d, t| d.child(div().text_size(px(12.)).text_color(rgb(danger())).child(t)))
            .child(div().flex().flex_row().justify_end().child(button("sftp-close", t("common.close"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(SftpEvent::Close)))))
    }
}

#[cfg(test)]
mod tests {
    use super::human;

    #[test]
    fn human_sizes() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1536), "1.5 KB");
        assert_eq!(human(5 * 1024 * 1024), "5.0 MB");
    }
}
