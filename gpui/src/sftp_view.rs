//! SFTP 사이드바 패널: 서버 폴더를 보고, 올리고, 내려받고, 편집하고, 폴더를 만들고, 지운다.
//! 기존 앱(`src/main.ts`의 SFTP 패널)과 같은 동작이다. SSH 탭마다 하나씩 두어 경로·이동 기록이 탭마다 따로 남는다.
//! 대화상자(확인, 선택, 이름 입력)와 우클릭 메뉴는 앱이 띄우므로 이벤트로 부탁하고, 답은 콜백으로 받는다.
use crate::i18n::{t, t_args};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui::{App, Context, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable, KeyDownEvent, MouseButton, NavigationDirection, PathPromptOptions, Pixels, Point, Window, div, prelude::*, px, rgb};
use russh_sftp::client::SftpSession;

use crate::dialogs::Opt;
use crate::sftp::{self, DownloadPlan, Entry, RemoteItem, UploadPlan};
use crate::ssh;
use crate::terminal::{TerminalEvent, TerminalView};
use crate::text_field::{TextField, TextFieldEvent};
use crate::widgets::{accent, checkbox, hover, line, panel_bg, selected, text, tip};

/// 파일 편집(더블클릭)에 필요한 것: 감시 결과를 보낼 곳, 탭 키, 이 탭의 감시 깃발 목록
pub struct EditCtx {
    pub tx: crate::edit::EditTx,
    pub key: String,
    pub cancels: Arc<std::sync::Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>>,
}

/// SFTP 패널 아래 탭: 파일 목록 / 받기 큐
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Files,
    Transfers,
}

/// 우클릭 메뉴 항목이 하는 일
#[derive(Clone)]
pub enum SftpAct {
    Edit(String),
    Rename(String),
    /// 메뉴의 구분선 (아무 일도 하지 않는다)
    Separator,
    CopyPath,
    Perms(String),
    Props(String),
    Download,
    Delete,
    Mkdir,
    NewFile,
    Upload,
}

/// 우클릭 메뉴 항목 앞에 그릴 Font Awesome 아이콘 (구분선은 없다).
/// 일부러 `_` 없이 모든 항목을 적어서, 항목을 늘리면 아이콘도 정하게 한다.
pub fn sftp_icon(act: &SftpAct) -> Option<&'static str> {
    Some(match act {
        SftpAct::Edit(_) => "fas fa-square-pen",
        SftpAct::Rename(_) => "fas fa-i-cursor",
        SftpAct::Separator => return None,
        SftpAct::CopyPath => "fas fa-copy",
        SftpAct::Perms(_) => "fas fa-lock",
        SftpAct::Props(_) => "fas fa-circle-info",
        SftpAct::Download => "fas fa-download",
        SftpAct::Delete => "fas fa-trash-can",
        SftpAct::Mkdir => "fas fa-folder-plus",
        SftpAct::NewFile => "fas fa-file-circle-plus",
        SftpAct::Upload => "fas fa-upload",
    })
}

/// 대화상자의 답을 받는 콜백 (한 번만 불린다)
#[derive(Clone)]
pub struct Callback(Rc<RefCell<Option<Box<dyn FnOnce(&mut SftpView, String, &mut Context<SftpView>)>>>>);

impl Callback {
    fn new(f: impl FnOnce(&mut SftpView, String, &mut Context<SftpView>) + 'static) -> Self {
        Self(Rc::new(RefCell::new(Some(Box::new(f)))))
    }

    pub fn call(&self, view: &mut SftpView, value: String, cx: &mut Context<SftpView>) {
        let f = self.0.borrow_mut().take();
        if let Some(f) = f {
            f(view, value, cx);
        }
    }
}

pub enum SftpEvent {
    Menu(Point<Pixels>, Vec<(String, SftpAct)>),
    /// 예/아니오. 예면 콜백을 ""로 부른다.
    Confirm { message: String, ok: String, then: Callback },
    /// 제목 + 본문 + 버튼들. 고른 버튼의 값으로 콜백을 부른다.
    Choose { title: String, lines: Vec<String>, options: Vec<(String, String, Opt)>, then: Callback },
    /// 한 줄 입력. 확인하면 입력값으로 콜백을 부른다.
    Prompt { title: String, label: String, initial: String, then: Callback },
    /// 권한 창. 적용하면 8진수 문자열로 콜백을 부른다.
    Perms { title: String, mode: u32, then: Callback },
}

const FLASH_MS: u64 = 4000;
/// 전송 탭 한 줄의 높이 (목록이 보이는 줄만 만들려고 모두 같게 둔다)
const QUEUE_ROW_H: f32 = 24.;
const QUEUE_SIZE_W: f32 = 64.;
const QUEUE_STATUS_W: f32 = 56.;
/// 패널의 정사각 버튼 크기 (논리 픽셀). 위쪽(↑ ⟳)과 아래쪽(다운로드 등)이 같다.
const BTN: f32 = 30.;

fn human(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[i]) }
}

/// 여러 조각을 쉼표로 잇는다 (기존의 `joinList`)
fn join_list(parts: &[String]) -> String {
    parts.join(", ")
}

/// 상위 폴더 (`/`면 그대로)
fn parent_path(p: &str) -> String {
    let t = p.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(i) => t[..i].to_string(),
    }
}

/// ↑/↓로 옮길 행. 선택이 없으면 ↓는 첫 항목, ↑는 마지막 항목이고 끝에서는 멈춘다.
pub(crate) fn step(cursor: Option<usize>, len: usize, down: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match cursor {
        None => if down { 0 } else { last },
        Some(c) if down => (c + 1).min(last),
        Some(c) => c.saturating_sub(1),
    })
}

pub struct SftpView {
    edit: EditCtx,
    term: Entity<TerminalView>,
    sftp: Option<Arc<SftpSession>>,
    path: String,
    back: Vec<String>,
    fwd: Vec<String>,
    entries: Vec<Entry>,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    /// 마지막으로 클릭한(또는 ↑/↓로 옮긴) 행. anchor는 Shift+클릭에 안 바뀌어 따로 둔다.
    cursor: Option<usize>,
    /// `..` 행을 골랐는지. 이때는 선택 항목이 없어 삭제·다운로드 대상이 아니다.
    on_parent: bool,
    list_scroll: gpui::ScrollHandle,
    path_field: Entity<TextField>,
    message: String,
    msg_gen: u64,
    follow: bool,
    /// 이 패널이 지금 화면에 보이는가 (앱이 알려 준다). 보일 때만 터미널 위치를 따라간다.
    pub shown: bool,
    focus_handle: FocusHandle,
    /// 파일 행에서 왼쪽 버튼을 누른 위치. 6px 넘게 움직이면 탐색기로 끌어내기를 시작한다 (실험).
    drag_origin: Option<(Point<Pixels>, usize)>,
    /// 받기 큐 (연결이 바뀌면 새로 만든다). 전송 탭에 보인다.
    queue: Option<(Arc<SftpSession>, crate::transfer::Queue)>,
    /// 큐가 일하는 동안 화면을 0.2초마다 새로 그리는 작업이 돌고 있는가
    ticking: bool,
    /// 목록을 읽는 중인 작업 (취소 버튼이 멈춘다)
    listing: Option<tokio::task::AbortHandle>,
    tab: Tab,
    queue_scroll: gpui::UniformListScrollHandle,
}

impl EventEmitter<SftpEvent> for SftpView {}

impl SftpView {
    pub fn new(term: Entity<TerminalView>, edit: EditCtx, cx: &mut Context<Self>) -> Self {
        // 요청이 안 가면(끊긴 탭) 보내는 쪽을 바로 버려 "열 수 없음"으로 알린다
        let rx = term.read(cx).request_sftp().unwrap_or_else(|| tokio::sync::oneshot::channel().1);
        let path_field = cx.new(|cx| {
            let mut f = TextField::new("", false, cx);
            f.set_select_all_on_focus(true);
            f
        });
        cx.subscribe(&path_field, |this, _, ev: &TextFieldEvent, cx| {
            if matches!(ev, TextFieldEvent::Enter) {
                this.refresh(None, true, None, cx);
            }
        })
        .detach();
        cx.subscribe(&term, |this, _, ev: &TerminalEvent, cx| {
            if let TerminalEvent::Cwd(p) = ev {
                if this.follow && this.shown {
                    this.refresh(Some(p.clone()), true, None, cx);
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("SSH".into()));
            this.update(cx, |this, cx| match res {
                Ok(s) => {
                    this.sftp = Some(s);
                    this.activated(cx);
                }
                Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
            })
            .ok();
        })
        .detach();
        Self {
            edit,
            term,
            sftp: None,
            path: String::new(),
            back: Vec::new(),
            fwd: Vec::new(),
            entries: Vec::new(),
            selected: BTreeSet::new(),
            anchor: None,
            cursor: None,
            on_parent: false,
            list_scroll: gpui::ScrollHandle::new(),
            path_field,
            message: String::new(),
            msg_gen: 0,
            follow: false,
            shown: false,
            focus_handle: cx.focus_handle(),
            drag_origin: None,
            queue: None,
            ticking: false,
            listing: None,
            tab: Tab::Files,
            queue_scroll: gpui::UniformListScrollHandle::new(),
        }
    }

    /// 패널이 보이게 됐거나 이 탭으로 돌아왔다: 다른 탭의 경로가 아니라 이 탭이 보던 경로(또는 터미널 위치)로 연다.
    pub fn activated(&mut self, cx: &mut Context<Self>) {
        let target = match self.term.read(cx).cwd() {
            Some(c) if self.follow => c.to_string(),
            _ => self.path.clone(),
        };
        self.refresh(Some(target), true, None, cx);
    }

    /// 하단 메시지. ms를 주면 그 시간 뒤에 (그동안 다른 메시지로 바뀌지 않았다면) 지운다.
    pub fn flash(&mut self, msg: String, ms: u64, cx: &mut Context<Self>) {
        self.msg_gen += 1;
        self.message = msg;
        let gen_ = self.msg_gen;
        if ms > 0 {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                this.update(cx, |this, cx| {
                    if this.msg_gen == gen_ {
                        this.message.clear();
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// 편집 감시가 알려 준 업로드 결과. 실패는 원인을 읽을 시간이 필요하므로 남겨 두고, 성공은 잠깐 보여 준다.
    pub fn edit_status(&mut self, name: &str, error: Option<&str>, cx: &mut Context<Self>) {
        match error {
            Some(e) => self.flash(t_args("sftp.edit.failed", &[("name", name), ("error", e)]), 0, cx),
            None => {
                // 올린 파일의 크기·수정 시간이 목록에 반영되게 다시 읽고, 새로고침이 덮어쓴 문구를 되돌린다
                let name = name.to_string();
                self.refresh(None, false, Some(Box::new(move |this, ok, cx| {
                    if ok {
                        this.flash(t_args("sftp.edit.uploaded", &[("name", &name)]), FLASH_MS, cx);
                    }
                })), cx)
            }
        }
    }

    pub fn edit_skipped(&mut self, name: &str, cx: &mut Context<Self>) {
        self.flash(t_args("sftp.edit.skipped", &[("name", name)]), FLASH_MS, cx);
    }

    /// `io`와 같지만 목록을 읽는 동안 취소할 수 있다. 취소하면 `done`은 불리지 않는다.
    fn io_listing<T: Send + 'static>(
        &mut self,
        fut: impl Future<Output = Result<T, String>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let task = ssh::runtime().spawn(fut);
        self.listing = Some(task.abort_handle());
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| {
                this.listing = None;
                match res {
                    Ok(r) => done(this, r, cx),
                    Err(e) if e.is_cancelled() => this.flash(t("sftp.cancelled"), FLASH_MS, cx),
                    Err(e) => done(this, Err(e.to_string()), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn cancel_listing(&mut self) {
        if let Some(h) = self.listing.take() {
            h.abort();
        }
    }

    /// 백엔드 작업(비동기)을 돌리고 끝나면 화면 쪽에서 `done`을 실행한다.
    fn io<T: Send + 'static>(
        &mut self,
        fut: impl Future<Output = Result<T, String>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let task = ssh::runtime().spawn(fut);
        cx.spawn(async move |this, cx| {
            let res = task.await.unwrap_or_else(|e| Err(e.to_string()));
            this.update(cx, |this, cx| done(this, res, cx)).ok();
        })
        .detach();
    }

    /// 목록을 읽어 보여 준다. `record`면 이전 폴더를 이동 기록에 남긴다 (같은 폴더 새로고침은 남기지 않는다).
    /// `done`에는 성공 여부를 알려 준다.
    fn refresh(&mut self, path: Option<String>, record: bool, done: Option<Box<dyn FnOnce(&mut Self, bool, &mut Context<Self>)>>, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let path = path.unwrap_or_else(|| self.path_field.read(cx).text().trim().to_string());
        self.io(async move { sftp::list(&s, &path).await }, cx, move |this, res, cx| {
            let ok = match res {
                Ok(l) => {
                    if record && !this.path.is_empty() && this.path != l.path {
                        this.back.push(this.path.clone());
                        this.fwd.clear();
                    }
                    // 바로 위 폴더로 올라왔으면 방금 있던 폴더 이름
                    let came_from = (this.path != l.path && parent_path(&this.path) == l.path)
                        .then(|| this.path.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string());
                    this.path = l.path.clone();
                    this.path_field.update(cx, |f, cx| f.set_text(&l.path, cx));
                    let count = l.entries.len();
                    this.entries = l.entries;
                    this.selected.clear();
                    this.anchor = None;
                    this.cursor = None;
                    this.on_parent = false;
                    if let Some(i) = came_from.and_then(|name| this.entries.iter().position(|e| e.name == name)) {
                        this.select_row(i, false, false);
                        this.list_scroll.scroll_to_item(i + this.has_parent_row() as usize);
                    }
                    this.flash(t_args("sftp.items", &[("count", &count.to_string())]), 0, cx);
                    true
                }
                Err(e) => {
                    this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx);
                    false
                }
            };
            if let Some(d) = done {
                d(this, ok, cx);
            }
            cx.notify();
        });
    }

    /// 이동 기록에서 한 칸 뒤(dir -1) 또는 앞(dir 1)으로. 폴더가 없어졌으면 기록을 되돌리고 제자리에 둔다.
    fn history(&mut self, dir: i32, cx: &mut Context<Self>) {
        let from = if dir < 0 { &mut self.back } else { &mut self.fwd };
        let Some(p) = from.pop() else { return };
        let here = self.path.clone();
        self.refresh(
            Some(p.clone()),
            false,
            Some(Box::new(move |this, ok, _cx| {
                let (from, to) = if dir < 0 { (&mut this.back, &mut this.fwd) } else { (&mut this.fwd, &mut this.back) };
                if ok { to.push(here) } else { from.push(p) }
            })),
            cx,
        );
    }

    // ---------- 선택 (Ctrl+클릭: 토글, Shift+클릭: 범위) ----------

    fn select_row(&mut self, i: usize, shift: bool, ctrl: bool) {
        match (shift, self.anchor) {
            (true, Some(a)) => {
                let (lo, hi) = if a < i { (a, i) } else { (i, a) };
                if !ctrl {
                    self.selected.clear();
                }
                self.selected.extend(lo..=hi);
            }
            _ if ctrl => {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
                self.anchor = Some(i);
            }
            _ => {
                self.selected.clear();
                self.selected.insert(i);
                self.anchor = Some(i);
            }
        }
        self.cursor = Some(i);
        self.on_parent = false;
    }

    fn select_parent(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.on_parent = true;
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        let p = parent_path(&self.path);
        self.refresh(Some(p), true, None, cx);
    }

    /// `..` 행은 `/`가 아닐 때만 보인다.
    fn has_parent_row(&self) -> bool {
        !self.path.is_empty() && self.path != "/"
    }

    /// ↑/↓: 한 항목만 선택하고 보이게 스크롤한다. Enter: 선택한 항목에 더블클릭과 같은 동작(`..`이면 상위 폴더).
    fn list_key(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "up" | "down" => {
                // 화면의 행 번호로 계산한다. `..` 행이 있으면 항목 번호가 하나 밀린다.
                let top = self.has_parent_row() as usize;
                let row = if self.on_parent { Some(0) } else { self.cursor.map(|c| c + top) };
                let Some(row) = step(row, self.entries.len() + top, key == "down") else { return };
                if row < top {
                    self.select_parent();
                } else {
                    self.select_row(row - top, false, false);
                }
                self.list_scroll.scroll_to_item(row);
                cx.notify();
            }
            "backspace" if self.has_parent_row() => self.go_up(cx),
            "enter" if self.on_parent => self.go_up(cx),
            "enter" => {
                let entry = self.cursor.filter(|i| self.selected.contains(i)).and_then(|i| self.entries.get(i));
                if let Some(e) = entry.cloned() {
                    self.open_entry(e, cx);
                }
            }
            _ => {}
        }
    }

    fn selected_entries(&self) -> Vec<Entry> {
        self.selected.iter().filter_map(|i| self.entries.get(*i).cloned()).collect()
    }

    // ---------- 내려받기 ----------

    fn download_items(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(t("sftp.pickDest").into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dirs))) = rx.await else { return };
            let Some(dest) = dirs.into_iter().next() else { return };
            this.update(cx, |this, cx| this.plan_download(items, dest, cx)).ok();
        })
        .detach();
    }

    fn plan_download(&mut self, items: Vec<Entry>, dest: PathBuf, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let remote: Vec<RemoteItem> = items.iter().map(|e| RemoteItem { path: sftp::join(&self.path, &e.name), name: e.name.clone(), is_dir: e.is_dir }).collect();
        self.flash(t("sftp.listing"), 0, cx);
        self.io_listing(async move { sftp::plan_download(&s, remote, &dest).await }, cx, |this, res, cx| match res {
            Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
            Ok(plan) => {
                let existing = plan.files.iter().filter(|f| f.exists).count();
                if existing == 0 {
                    return this.run_download(plan, false, 0, cx);
                }
                cx.emit(SftpEvent::Choose {
                    title: t("sftp.existsTitle"),
                    lines: vec![t_args("sftp.existsBody", &[("count", &existing.to_string())])],
                    options: vec![
                        ("cancel".into(), t("common.cancel"), Opt::Cancel),
                        ("skip".into(), t("sftp.skip"), Opt::Plain),
                        ("overwrite".into(), t("sftp.overwrite"), Opt::Ok),
                    ],
                    then: Callback::new(move |this, c, cx| match c.as_str() {
                        "skip" => this.run_download(plan, true, existing, cx),
                        "overwrite" => this.run_download(plan, false, existing, cx),
                        _ => this.flash(t("sftp.cancelled"), 0, cx),
                    }),
                });
            }
        });
    }

    /// 받을 파일을 전송 큐에 넣는다. 폴더(빈 폴더 포함)는 먼저 만들어 둔다.
    fn run_download(&mut self, plan: DownloadPlan, skip_existing: bool, existing: usize, cx: &mut Context<Self>) {
        let unsafe_count = plan.skipped;
        let todo: Vec<_> = plan.files.into_iter().filter(|f| !(skip_existing && f.exists)).collect();
        let dirs = plan.dirs;
        self.io(async move { sftp::local_mkdirs(&dirs).await }, cx, move |this, res, cx| {
            if let Err(e) = res {
                return this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx);
            }
            let n = todo.len();
            let files = todo.into_iter().map(|f| (f.remote.rsplit('/').next().unwrap_or_default().to_string(), f.remote, f.local)).collect();
            this.enqueue(files, cx);
            let mut parts = vec![t_args("sftp.queued", &[("count", &n.to_string())])];
            if skip_existing && existing > 0 {
                parts.push(t_args("sftp.skippedExisting", &[("count", &existing.to_string())]));
            }
            if unsafe_count > 0 {
                parts.push(t_args("sftp.unsafe", &[("count", &unsafe_count.to_string())]));
            }
            this.flash(join_list(&parts), FLASH_MS, cx);
        });
    }

    /// 큐에 넣으면 바로 받기 시작한다 (일시정지 중이면 재개할 때까지 기다린다).
    fn enqueue(&mut self, files: Vec<(String, String, PathBuf)>, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp.clone() else { return };
        // 연결이 새로 맺어졌으면 큐도 새로 만든다 (이전 연결의 큐는 버려진다)
        if !matches!(&self.queue, Some((s, _)) if Arc::ptr_eq(s, &sftp)) {
            self.queue = Some((sftp.clone(), crate::transfer::Queue::new(sftp)));
        }
        if let Some((_, q)) = &self.queue {
            q.add(files);
        }
        self.pump(cx);
    }

    /// 큐가 일하는 동안 화면을 0.2초마다 새로 그린다. 할 일이 없어지면 멈춘다.
    fn pump(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                let busy = this.update(cx, |this, cx| {
                    cx.notify();
                    this.queue.as_ref().is_some_and(|(_, q)| q.busy())
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(200)).await;
            }
            this.update(cx, |this, cx| {
                this.ticking = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        if let Some((_, q)) = &self.queue {
            let paused = q.summary().2;
            q.set_paused(!paused);
        }
        self.pump(cx);
        cx.notify();
    }

    fn clear_queue(&mut self, cx: &mut Context<Self>) {
        if let Some((_, q)) = &self.queue {
            q.clear();
        }
        self.pump(cx);
        cx.notify();
    }

    /// 전송 한 번. 끝날 때까지 0.15초마다 "i/n"으로 메시지를 갱신한다.
    fn transfer<T: Send + 'static, F: Future<Output = Result<T, String>> + Send + 'static>(
        &mut self,
        progress_key: &'static str,
        total: usize,
        job: impl FnOnce(Arc<AtomicUsize>) -> F,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let counter = Arc::new(AtomicUsize::new(0));
        let task = ssh::runtime().spawn(job(counter.clone()));
        cx.spawn(async move |this, cx| {
            while !task.is_finished() {
                let i = (counter.load(Ordering::Relaxed) + 1).min(total.max(1));
                if this.update(cx, |this, cx| this.flash(t_args(progress_key, &[("i", &i.to_string()), ("n", &total.to_string())]), 0, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(150)).await;
            }
            let res = task.await.unwrap_or_else(|e| Err(e.to_string()));
            this.update(cx, |this, cx| done(this, res, cx)).ok();
        })
        .detach();
    }

    // ---------- 올리기 ----------

    /// 파일 선택 창으로 골라 지금 보는 폴더에 올린다.
    fn upload_here(&mut self, cx: &mut Context<Self>) {
        if self.sftp.is_none() {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(files))) = rx.await else { return };
            this.update(cx, |this, cx| this.upload_files(files, cx)).ok();
        })
        .detach();
    }

    fn upload_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        // 기존처럼 경로 입력창의 글자를 기준으로 올린다 (엔터 치기 전에 고쳐 둔 경로도 그대로)
        let base = self.path_field.read(cx).text().to_string();
        // 지금 올리는 파일 이름. 파일마다 "업로드 중: 이름"으로 메시지를 갱신한다.
        let current = Arc::new(std::sync::Mutex::new(String::new()));
        let shown = current.clone();
        let task = ssh::runtime().spawn(async move {
            for local in &files {
                let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                *current.lock().unwrap() = name.clone();
                sftp::upload(&s, local, &sftp::join(&base, &name)).await?;
            }
            Ok::<(), String>(())
        });
        cx.spawn(async move |this, cx| {
            while !task.is_finished() {
                let name = shown.lock().unwrap().clone();
                if !name.is_empty() && this.update(cx, |this, cx| this.flash(t_args("sftp.uploading", &[("name", &name)]), 0, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(150)).await;
            }
            let res = task.await.unwrap_or_else(|e| Err(e.to_string()));
            this.update(cx, |this, cx| match res {
                Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
                Ok(()) => {
                    this.flash(t("sftp.uploaded"), FLASH_MS, cx);
                    this.refresh(None, true, None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 탐색기에서 끌어다 놓은 파일과 폴더(하위 전체)를 서버의 dest 폴더로 올린다.
    fn upload_paths(&mut self, paths: Vec<PathBuf>, dest: String, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        self.flash(t("sftp.listing"), 0, cx);
        self.io_listing(async move { sftp::plan_upload(&s, paths, &dest).await }, cx, |this, res, cx| match res {
            Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
            Ok(plan) => {
                if plan.files.is_empty() && plan.dirs.is_empty() {
                    return this.flash(t("sftp.upNothing"), FLASH_MS, cx);
                }
                if plan.existing == 0 {
                    return this.run_upload(plan, cx);
                }
                cx.emit(SftpEvent::Choose {
                    title: t("sftp.upExistsTitle"),
                    lines: vec![t_args("sftp.upExistsBody", &[("count", &plan.existing.to_string())])],
                    options: vec![("cancel".into(), t("common.cancel"), Opt::Cancel), ("overwrite".into(), t("sftp.overwrite"), Opt::Ok)],
                    then: Callback::new(move |this, c, cx| {
                        if c == "overwrite" {
                            this.run_upload(plan, cx)
                        } else {
                            this.flash(t("sftp.cancelled"), FLASH_MS, cx)
                        }
                    }),
                });
            }
        });
    }

    fn run_upload(&mut self, plan: UploadPlan, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let skipped = plan.skipped;
        let (files, dirs) = (plan.files, plan.dirs);
        let n = files.len();
        self.transfer(
            "sftp.upProgress",
            n,
            move |counter| async move {
                sftp::mkdirs(&s, &dirs).await?; // 빈 폴더도 만든다
                let (mut ok, mut failed, mut last) = (0usize, 0usize, String::new());
                for (local, remote) in &files {
                    match sftp::upload(&s, local, remote).await {
                        Ok(()) => ok += 1,
                        Err(e) => {
                            failed += 1;
                            last = e;
                        }
                    }
                    counter.fetch_add(1, Ordering::Relaxed);
                }
                Ok((ok, failed, last))
            },
            cx,
            move |this, res, cx| match res {
                Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
                Ok((ok, failed, last)) => {
                    this.refresh(Some(this.path.clone()), true, None, cx);
                    let mut parts = vec![t_args("sftp.upDone", &[("count", &ok.to_string())])];
                    if failed > 0 {
                        parts.push(t_args("sftp.failed", &[("count", &failed.to_string()), ("error", &last)]));
                    }
                    if skipped > 0 {
                        parts.push(t_args("sftp.upSkipped", &[("count", &skipped.to_string())]));
                    }
                    // 목록 갱신 메시지를 덮어쓰도록 갱신 뒤에 보인다
                    let msg = join_list(&parts);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(300)).await;
                        this.update(cx, |this, cx| this.flash(msg, if failed > 0 { 0 } else { FLASH_MS }, cx)).ok();
                    })
                    .detach();
                }
            },
        );
    }

    // ---------- 폴더 만들기, 지우기 ----------

    fn mkdir_here(&mut self, cx: &mut Context<Self>) {
        cx.emit(SftpEvent::Prompt {
            title: t("sftp.mkdir"),
            label: t("sftp.mkdirLabel"),
            initial: String::new(),
            then: Callback::new(|this, name, cx| {
                // 이름은 다듬지 않는다 (기존 앱과 같다). 비었을 때만 무시한다.
                let Some(s) = this.sftp.clone() else { return };
                if name.is_empty() {
                    return;
                }
                if let Err(e) = sftp::check_new_name(&name) {
                    this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx);
                    return;
                }
                let full = sftp::join(this.path_field.read(cx).text(), &name);
                this.io(async move { sftp::mkdir(&s, &full).await }, cx, |this, res, cx| match res {
                    Ok(()) => this.refresh(None, true, None, cx),
                    Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
                });
            }),
        });
    }

    /// 지금 보고 있는 폴더에 빈 파일을 만든다 (같은 이름이 있으면 덮어쓰지 않고 오류)
    fn new_file_here(&mut self, cx: &mut Context<Self>) {
        cx.emit(SftpEvent::Prompt {
            title: t("sftp.newFile"),
            label: t("sftp.newFileLabel"),
            initial: String::new(),
            then: Callback::new(|this, name, cx| {
                let Some(s) = this.sftp.clone() else { return };
                if name.is_empty() {
                    return;
                }
                if let Err(e) = sftp::check_new_name(&name) {
                    this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx);
                    return;
                }
                let full = sftp::join(this.path_field.read(cx).text(), &name);
                this.io(async move { sftp::create_file(&s, &full).await }, cx, |this, res, cx| match res {
                    Ok(()) => this.refresh(None, true, None, cx),
                    Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
                });
            }),
        });
    }

    /// 한 항목의 이름을 바꾼다 (현재 이름이 채워진 입력창, 같은 이름이 있으면 오류)
    fn rename_entry(&mut self, old: String, cx: &mut Context<Self>) {
        let dir = self.path.clone();
        cx.emit(SftpEvent::Prompt {
            title: t("sftp.rename"),
            label: t("sftp.renameLabel"),
            initial: old.clone(),
            then: Callback::new(move |this, new, cx| {
                let Some(s) = this.sftp.clone() else { return };
                if new.is_empty() || new == old {
                    return;
                }
                this.io(async move { sftp::rename(&s, &dir, &old, &new).await }, cx, |this, res, cx| match res {
                    Ok(()) => this.refresh(Some(this.path.clone()), true, None, cx),
                    Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
                });
            }),
        });
    }

    /// 선택한 항목들의 서버 경로를 클립보드에 넣는다 (여러 개면 줄마다 하나)
    fn copy_paths(&mut self, cx: &mut Context<Self>) {
        let items = self.selected_entries();
        if items.is_empty() {
            return;
        }
        let text = items.iter().map(|e| sftp::join(&self.path, &e.name)).collect::<Vec<_>>().join("\n");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.flash(t("sftp.pathCopied"), FLASH_MS, cx);
    }

    /// 크기, 수정한 날짜, 소유자, 그룹, 권한을 보여 준다
    fn show_props(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let Some(is_dir) = self.entries.iter().find(|e| e.name == name).map(|e| e.is_dir) else { return };
        let full = sftp::join(&self.path, &name);
        self.io(async move { sftp::stat(&s, &full).await }, cx, move |this, res, cx| match res {
            Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
            Ok(p) => {
                let time = p
                    .modified
                    .and_then(|s| chrono::DateTime::from_timestamp(s as i64, 0))
                    .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                let lines = vec![
                    t_args("sftp.propSize", &[("size", &human(p.size))]),
                    t_args("sftp.propModified", &[("time", &time)]),
                    t_args("sftp.propOwner", &[("owner", &p.owner)]),
                    t_args("sftp.propGroup", &[("group", &p.group)]),
                    t_args("sftp.propMode", &[("mode", &sftp::mode_string(p.mode, is_dir))]),
                ];
                cx.emit(SftpEvent::Choose { title: name, lines, options: vec![("ok".into(), t("common.ok"), Opt::Ok)], then: Callback::new(|_, _, _| {}) });
            }
        });
    }

    /// 권한 창을 띄우고, 적용하면 chmod 한 뒤 목록을 새로 읽는다 (파일 종류 비트와 특수 비트는 그대로 둔다)
    fn edit_perms(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let full = sftp::join(&self.path, &name);
        let target = full.clone();
        self.io(async move { sftp::stat(&s, &target).await }, cx, move |this, res, cx| match res {
            Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
            Ok(p) => {
                let old = p.mode;
                cx.emit(SftpEvent::Perms {
                    title: t_args("sftp.permsTitle", &[("name", &name)]),
                    mode: old & 0o7777,
                    then: Callback::new(move |this, octal, cx| {
                        let (Some(s), Some(new)) = (this.sftp.clone(), sftp::parse_octal(&octal)) else { return };
                        let mode = (old & !0o7777) | new;
                        this.io(async move { sftp::chmod(&s, &full, mode).await }, cx, |this, res, cx| match res {
                            Ok(()) => this.refresh(Some(this.path.clone()), true, None, cx),
                            Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
                        });
                    }),
                });
            }
        });
    }

    /// 선택한 항목들을 지운다. 하나라도 실패하면 거기서 멈추고 원인을 알린다.
    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        let items = self.selected_entries();
        if items.is_empty() {
            return;
        }
        let message = if items.len() == 1 { t_args("sftp.removeConfirm", &[("name", &items[0].name)]) } else { t_args("sftp.removeConfirmMany", &[("count", &items.len().to_string())]) };
        cx.emit(SftpEvent::Confirm {
            message,
            ok: t("common.delete"),
            then: Callback::new(move |this, _, cx| {
                let Some(s) = this.sftp.clone() else { return };
                let targets: Vec<(String, bool)> = items.iter().map(|e| (sftp::join(&this.path, &e.name), e.is_dir)).collect();
                this.io(
                    async move {
                        for (p, is_dir) in &targets {
                            sftp::remove(&s, p, *is_dir).await?;
                        }
                        Ok(())
                    },
                    cx,
                    |this, res, cx| {
                        // 기존과 같은 순서: 오류를 알리고 바로 목록을 새로 읽는다 (목록 문구가 오류 문구를 덮는다)
                        if let Err(e) = res {
                            this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx);
                        }
                        this.refresh(Some(this.path.clone()), true, None, cx);
                    },
                );
            }),
        });
    }

    // ---------- 파일 편집 (임시 폴더에 내려받아 편집기로 열고, 저장하면 자동 업로드) ----------

    /// 편집 메뉴: 확장자가 텍스트 목록에 없으면 앞부분을 보고, 텍스트면 편집기로 열고 아니면 이유를 알린다
    fn edit_checked(&mut self, name: String, cx: &mut Context<Self>) {
        if crate::edit::has_text_name(&name) {
            return self.edit_remote(name, cx);
        }
        self.probe_text(name.clone(), cx, |this, name, is_text, cx| {
            if is_text {
                this.edit_remote(name, cx);
            } else {
                this.flash(t_args("sftp.edit.notText", &[("name", &name)]), FLASH_MS, cx);
            }
        });
    }

    /// 파일 앞부분을 읽어 텍스트인지 보고 `then`을 부른다
    fn probe_text(&mut self, name: String, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, String, bool, &mut Context<Self>) + 'static) {
        let Some(s) = self.sftp.clone() else { return };
        let full = sftp::join(&self.path, &name);
        self.flash(t_args("sftp.edit.checking", &[("name", &name)]), 0, cx);
        self.io(async move { sftp::read_head(&s, &full, crate::edit::HEAD_BYTES).await }, cx, move |this, res, cx| match res {
            Ok(head) => then(this, name, crate::edit::looks_like_text(&head), cx),
            Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
        });
    }

    fn edit_remote(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(s) = self.sftp.clone() else { return };
        let remote = sftp::join(&self.path, &name);
        let editor = Some(cx.global::<crate::settings::Look>().settings.editor.clone()).filter(|e| !e.is_empty());
        let (tx, key) = (self.edit.tx.clone(), self.edit.key.clone());
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.edit.cancels.lock().unwrap().push(cancel.clone());
        self.flash(t_args("sftp.edit.opening", &[("name", &name)]), 0, cx);
        self.io(async move { crate::edit::start(s, &key, &remote, editor, tx, cancel).await }, cx, move |this, res, cx| match res {
            Ok(()) => this.flash(t_args("sftp.edit.opened", &[("name", &name)]), FLASH_MS, cx),
            Err(e) => this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx),
        });
    }

    /// 줄을 두 번 눌렀을 때: 폴더는 항상 연다. 파일은 설정의 "더블클릭 동작"을 따른다.
    /// edit-download = 편집 가능하면 편집기, 아니면 다운로드 / edit = 편집 가능한 것만 / none = 아무 동작 없음.
    /// 텍스트 파일인데 너무 커서 편집이 안 되면 (none이 아닌 한) 이유를 알려 준다.
    fn open_entry(&mut self, e: Entry, cx: &mut Context<Self>) {
        if e.is_dir {
            return self.refresh(Some(sftp::join(&self.path, &e.name)), true, None, cx);
        }
        let mode = cx.global::<crate::settings::Look>().settings.dblclick.clone();
        if mode == "none" {
            return;
        }
        if !e.is_dir && crate::edit::is_editable(&e.name, e.size) {
            return self.edit_remote(e.name, cx);
        }
        // 확장자가 목록에 없다: 앞부분을 보고 텍스트면 편집기, 아니면 설정에 따라 다운로드
        if e.size <= crate::edit::MAX_EDIT_BYTES && !crate::edit::has_text_name(&e.name) {
            let download = mode == "edit-download";
            let name = e.name.clone();
            return self.probe_text(name, cx, move |this, name, is_text, cx| {
                if is_text {
                    this.edit_remote(name, cx);
                } else if download {
                    this.download_items(vec![e], cx);
                }
            });
        }
        if e.size > crate::edit::MAX_EDIT_BYTES && crate::edit::has_text_name(&e.name) {
            self.flash(t_args("sftp.edit.tooBig", &[("name", &e.name), ("size", &human(e.size)), ("max", &(crate::edit::MAX_EDIT_BYTES / 1024 / 1024).to_string())]), FLASH_MS, cx);
        }
        if mode == "edit-download" {
            self.download_items(vec![e], cx);
        }
    }

    /// F2: 항목 하나가 선택돼 있으면 이름 변경 창을 띄우고 true
    pub fn rename_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let items = self.selected_entries();
        match items.as_slice() {
            [e] => {
                self.rename_entry(e.name.clone(), cx);
                true
            }
            _ => false,
        }
    }

    /// 설정의 "SFTP를 열면 따라가기"에 따라 처음부터 따라가기를 켠다
    pub fn enable_follow(&mut self, cx: &mut Context<Self>) {
        if !self.follow {
            self.toggle_follow(cx);
        }
    }

    pub fn act(&mut self, act: SftpAct, cx: &mut Context<Self>) {
        match act {
            SftpAct::Edit(name) => self.edit_checked(name, cx),
            SftpAct::Rename(name) => self.rename_entry(name, cx),
            SftpAct::Separator => {}
            SftpAct::CopyPath => self.copy_paths(cx),
            SftpAct::Perms(name) => self.edit_perms(name, cx),
            SftpAct::Props(name) => self.show_props(name, cx),
            SftpAct::Download => {
                let items = self.selected_entries();
                self.download_items(items, cx)
            }
            SftpAct::Delete => self.remove_selected(cx),
            SftpAct::Mkdir => self.mkdir_here(cx),
            SftpAct::NewFile => self.new_file_here(cx),
            SftpAct::Upload => self.upload_here(cx),
        }
    }

    // ---------- 터미널 위치 따라가기 ----------

    fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        if self.follow {
            self.follow = false;
            self.term.update(cx, |t, _| t.set_pending_hook(false));
            return cx.notify();
        }
        let (hooked, pending, alt) = {
            let t = self.term.read(cx);
            (t.hooked(), t.pending_hook(), t.in_alt_screen())
        };
        if !hooked && !pending {
            if alt {
                // 전체 화면 프로그램(vim, less 등)이 떠 있으면 명령이 그 프로그램에 입력되므로, 끝난 뒤에 적용하도록 물어본다.
                cx.emit(SftpEvent::Choose {
                    title: t("sftp.altScreenTitle"),
                    lines: vec![t("sftp.altScreenBody")],
                    options: vec![("cancel".into(), t("common.cancel"), Opt::Cancel), ("wait".into(), t("sftp.waitApply"), Opt::Ok)],
                    then: Callback::new(|this, c, cx| {
                        if c != "wait" {
                            return;
                        }
                        // 묻는 동안 프로그램이 끝났을 수 있다.
                        this.term.update(cx, |t, _| if t.in_alt_screen() { t.set_pending_hook(true) } else { t.inject_hook() });
                        this.start_follow(cx);
                    }),
                });
                return;
            }
            self.term.update(cx, |t, _| t.inject_hook());
        }
        self.start_follow(cx);
    }

    fn start_follow(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        if let Some(c) = self.term.read(cx).cwd().map(|c| c.to_string()) {
            self.refresh(Some(c), true, None, cx);
        }
        cx.notify();
    }
}

impl Focusable for SftpView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SftpView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sel_count = self.selected.len();
        let icon_btn = |id: &'static str, fa: &'static str, color: u32, enabled: bool| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap_1()
                // 위쪽 버튼과 같은 크기 (논리 픽셀)
                .min_w(px(BTN))
                .h(px(BTN))
                .px(px(4.))
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(line()))
                .bg(rgb(crate::widgets::btn()))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(crate::widgets::btn_hover()))))
                .when(!enabled, |d| d.opacity(0.4))
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(div().text_color(rgb(color)).child(crate::icons::icon_element(Some(&crate::icons::Icon::Fa { name: fa.into() }), "", 14.)))
        };
        let text_btn = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                // 가로세로 30px(논리 픽셀), 글자(아이콘) 크기는 기본 그대로
                .w(px(BTN))
                .h(px(BTN))
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(line()))
                .bg(rgb(crate::widgets::btn()))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(crate::widgets::btn_hover())))
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(label)
        };
        let dark = crate::widgets::is_dark();
        let (c_down, c_up, c_folder) = if dark { (0x5aa9ff, 0x4cc985, 0xf5b83d) } else { (0x1f6fd6, 0x1f9a58, 0xd68a00) };

        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .p(px(6.))
            .child(text_btn("sftp-up", "↑").tooltip(tip(t("sftp.up"))).on_click(cx.listener(|this, _, _, cx| this.go_up(cx))))
            .child(div().flex_1().min_w_0().on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()).child(self.path_field.clone()))
            .child(text_btn("sftp-refresh", "⟳").tooltip(tip(t("sftp.refresh"))).on_click(cx.listener(|this, _, _, cx| this.refresh(None, true, None, cx))));

        let rows = self.entries.iter().enumerate().map(|(i, e)| {
            let sel = self.selected.contains(&i);
            let entry = e.clone();
            let menu_entry = e.clone();
            let drop_entry = e.clone();
            let is_dir = e.is_dir;
            div()
                .id(("sftp-row", i))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .py(px(4.))
                .text_size(px(12.))
                .text_color(rgb(text()))
                .when(sel, |d| d.bg(rgb(selected())))
                .when(!sel, |d| d.hover(|s| s.bg(rgb(hover()))))
                .when(is_dir, |d| d.drag_over::<ExternalPaths>(|s, _, _, _| s.bg(rgb(selected())).border_1().border_color(rgb(accent()))))
                .child(div().flex_none().child(if is_dir { "📁" } else { "📄" }))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(e.name.clone()))
                .when(!is_dir, |d| d.child(div().flex_none().text_size(px(10.)).opacity(0.55).child(human(e.size))))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    // 두 번째 클릭에서만 연다 (세 번째 클릭부터는 보통 클릭, 기존 dblclick과 같다)
                    if ev.click_count() == 2 {
                        return this.open_entry(entry.clone(), cx);
                    }
                    let m = ev.modifiers();
                    this.select_row(i, m.shift, m.control || m.platform);
                    cx.notify();
                }))
                // 탐색기로 끌어내기: 눌렀다가 6px 넘게 움직이면 가상 파일 끌기를 시작한다. 선택 안의 행이면 선택 전체, 아니면 그 행만 끌고 간다.
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                    this.drag_origin = Some((ev.position, i));
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &gpui::MouseUpEvent, _, _| {
                    this.drag_origin = None;
                }))
                .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _window, cx| {
                    let Some((o, row)) = this.drag_origin else { return };
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.drag_origin = None;
                        return;
                    }
                    let (dx, dy) = (f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y));
                    if dx * dx + dy * dy < 36. {
                        return;
                    }
                    this.drag_origin = None;
                    #[cfg(windows)]
                    {
                        let rows: Vec<usize> = if this.selected.contains(&row) { this.selected.iter().copied().collect() } else { vec![row] };
                        let items: Vec<Entry> = rows.iter().filter_map(|r| this.entries.get(*r)).cloned().collect();
                        if items.is_empty() {
                            return;
                        }
                        // 끌고 가는 동안은 이름만 알린다. 놓은 자리가 바탕화면·탐색기 창이면 그 폴더로 받는다.
                        let files = items.iter().map(|e| crate::vdrag::VFile { name: e.name.clone(), size: e.size, is_dir: e.is_dir }).collect();
                        // 끌기는 앱 상태를 빌리지 않은 비동기 작업에서 부른다 (defer에서 부르면 already borrowed로 죽는다)
                        cx.spawn(async move |this, cx| match crate::vdrag::start(files) {
                            Ok(Some(dest)) => {
                                this.update(cx, |this, cx| this.plan_download(items, dest, cx)).ok();
                            }
                            Ok(None) => {}
                            Err(e) => {
                                this.update(cx, |this, cx| this.flash(t_args("sftp.error", &[("error", &e)]), 0, cx)).ok();
                            }
                        })
                        .detach();
                    }
                    #[cfg(not(windows))]
                    let _ = (row, _window, cx);
                }))
                // 우클릭: 선택 밖의 항목이면 그 항목만 선택하고, 선택 안의 항목이면 선택 전체에 적용한다.
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !this.selected.contains(&i) {
                        this.select_row(i, false, false);
                    }
                    let count = this.selected.len();
                    // 연관된 기능끼리 묶고 묶음 사이에 구분선을 둔다: 열기·받기 / 이름·삭제 / 경로·정보·권한 / 현재 폴더에 만들기·올리기
                    let mut open = Vec::new();
                    // 확장자가 목록에 없는 파일도 보여 준다 (누르면 앞부분을 보고 텍스트가 아니면 알린다)
                    if count == 1 && !menu_entry.is_dir && menu_entry.size <= crate::edit::MAX_EDIT_BYTES {
                        open.push((t("sftp.menuEdit"), SftpAct::Edit(menu_entry.name.clone())));
                    }
                    open.push((if count > 1 { t_args("sftp.downloadCount", &[("count", &count.to_string())]) } else { t("sftp.download") }, SftpAct::Download));
                    let mut change = Vec::new();
                    if count == 1 {
                        change.push((t("sftp.rename"), SftpAct::Rename(menu_entry.name.clone())));
                    }
                    change.push((t("common.delete"), SftpAct::Delete));
                    let mut info = vec![(t("sftp.copyPath"), SftpAct::CopyPath)];
                    if count == 1 {
                        info.push((t("sftp.props"), SftpAct::Props(menu_entry.name.clone())));
                        info.push((t("sftp.perms"), SftpAct::Perms(menu_entry.name.clone())));
                    }
                    // 현재 보고 있는 경로에 만들거나 올린다 (선택한 항목과 무관)
                    let here = vec![(t("sftp.mkdir"), SftpAct::Mkdir), (t("sftp.newFile"), SftpAct::NewFile), (t("sftp.upload"), SftpAct::Upload)];
                    let mut items = Vec::new();
                    for group in [open, change, info, here] {
                        if !items.is_empty() {
                            items.push((String::new(), SftpAct::Separator));
                        }
                        items.extend(group);
                    }
                    cx.emit(SftpEvent::Menu(ev.position, items));
                    cx.notify();
                }))
                // 폴더 행 위에 놓으면 그 폴더 안으로 올린다
                .when(is_dir, |d| {
                    d.on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                        let dest = sftp::join(&this.path, &drop_entry.name);
                        this.upload_paths(paths.paths().to_vec(), dest, cx);
                    }))
                })
        });

        let parent_row = self.has_parent_row().then(|| {
            div()
                .id("sftp-parent")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .py(px(4.))
                .text_size(px(12.))
                .text_color(rgb(text()))
                .when(self.on_parent, |d| d.bg(rgb(selected())))
                .when(!self.on_parent, |d| d.hover(|s| s.bg(rgb(hover()))))
                .child(div().flex_none().child("📁"))
                .child("..")
                .on_click(cx.listener(|this, ev: &gpui::ClickEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    if ev.click_count() == 2 {
                        return this.go_up(cx);
                    }
                    this.select_parent();
                    cx.notify();
                }))
        });
        let list = div()
            .id("sftp-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .children(parent_row)
            .children(rows);

        // ---- 받기 큐 (전송 탭) ----
        let (queue_len, unfinished, queue_paused) = self.queue.as_ref().map(|(_, q)| q.summary()).unwrap_or_default();
        // 일시정지 중이면 재개할 수 있어야 하므로 켜 둔다. 아니면 끝나지 않은 항목이 있을 때만 쓴다.
        let pause_enabled = queue_paused || unfinished > 0;
        // 지울 항목이 없으면 눌러도 달라지는 게 없다
        let clear_enabled = queue_len > 0;
        let q_btn = |id: &'static str, label: String, enabled: bool| {
            div()
                .id(id)
                .px(px(10.))
                .py(px(4.))
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(line()))
                .bg(rgb(crate::widgets::btn()))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(crate::widgets::btn_hover()))))
                .when(!enabled, |d| d.opacity(0.4))
                .text_size(px(11.))
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(label)
        };
        // 항목이 많아도 보이는 줄만 만든다 (줄 높이는 모두 같다)
        // 표 형태: 이름(남는 폭) | 크기 | 상태. 머리글과 줄이 같은 열 폭을 쓴다.
        let cell = |w: Option<f32>, right: bool| {
            let d = div().h_full().flex().items_center().overflow_hidden().whitespace_nowrap().text_ellipsis().px(px(6.));
            let d = match w {
                Some(w) => d.w(px(w)).flex_none(),
                None => d.flex_1().min_w_0(),
            };
            if right { d.justify_end() } else { d }
        };
        let queue_rows = move |it: crate::transfer::Item| {
            use crate::transfer::State;
            let pct = if it.size > 0 { ((it.done as f64 / it.size as f64) * 100.0).min(100.0) } else { 0.0 };
            let pct_text = if it.size > 0 { format!("{pct:.0}%") } else { human(it.done) };
            let status = match &it.state {
                State::Waiting => t("sftp.stateWaiting"),
                State::Running => pct_text,
                State::Paused => t_args("sftp.statePausedAt", &[("progress", &pct_text)]),
                State::Done => t("sftp.stateDone"),
                State::Failed(_) => t("sftp.stateFailed"),
            };
            let show_bar = it.size > 0 && matches!(it.state, State::Running | State::Paused);
            let size_text = if it.size > 0 { human(it.size) } else { "-".to_string() };
            // 실패한 줄은 상태 칸에 마우스를 올리면 사유 전체를 보여 준다
            let fail_hint = if let State::Failed(e) = &it.state { Some(e.clone()) } else { None };
            div()
                .w_full()
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .h(px(QUEUE_ROW_H))
                .text_size(px(11.))
                .border_b_1()
                .border_color(rgb(line()))
                .child(cell(None, false).child(it.name.clone()))
                .child(cell(Some(QUEUE_SIZE_W), true).opacity(0.8).child(size_text))
                .child(match fail_hint {
                    Some(h) => cell(Some(QUEUE_STATUS_W), false).id(("queue-fail", it.id as usize)).opacity(0.8).child(status).tooltip(crate::widgets::tip(h)).into_any_element(),
                    None => cell(Some(QUEUE_STATUS_W), false).opacity(0.8).child(status).into_any_element(),
                })
                // 진행 막대는 줄 아래쪽에 얇게 깐다
                .when(show_bar, |d| {
                    d.child(div().absolute().left_0().bottom_0().h(px(2.)).bg(rgb(accent())).w(gpui::relative((pct / 100.0) as f32)))
                })
        };
        let queue_head = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .h(px(QUEUE_ROW_H))
            .text_size(px(11.))
            .opacity(0.7)
            .border_b_1()
            .border_color(rgb(line()))
            .child(cell(None, false).child(t("sftp.colName")))
            .child(cell(Some(QUEUE_SIZE_W), true).child(t("sftp.colSize")))
            .child(cell(Some(QUEUE_STATUS_W), false).child(t("sftp.colStatus")));
        let transfers = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .p(px(6.))
                    .child(q_btn("queue-pause", if queue_paused { t("sftp.resume") } else { t("sftp.pause") }, pause_enabled).when(pause_enabled, |d| d.on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx)))))
                    .child(q_btn("queue-clear", t("sftp.clearAll"), clear_enabled).when(clear_enabled, |d| d.on_click(cx.listener(|this, _, _, cx| this.clear_queue(cx))))),
            )
            .child(queue_head)
            .child(
                if queue_len == 0 {
                    div().flex_1().p(px(10.)).text_size(px(11.)).opacity(0.6).child(t("sftp.queueEmpty")).into_any_element()
                } else {
                    gpui::uniform_list(
                        "queue-list",
                        queue_len,
                        cx.processor(move |this, range: std::ops::Range<usize>, _w, _cx| {
                            let items = this.queue.as_ref().map(|(_, q)| q.range(range)).unwrap_or_default();
                            items.into_iter().map(queue_rows).collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.queue_scroll)
                    .flex_1()
                    .min_h_0()
                    .into_any_element()
                },
            );
        let tab_btn = |id: &'static str, label: String, active: bool| {
            div()
                .id(id)
                .px(px(12.))
                .py(px(5.))
                .text_size(px(11.))
                .cursor_pointer()
                .border_t_2()
                .border_color(rgb(if active { accent() } else { panel_bg() }))
                .when(!active, |d| d.opacity(0.65))
                .child(label)
        };
        let tabs = div()
            .flex()
            .flex_row()
            .border_t_1()
            .border_color(rgb(line()))
            .child(tab_btn("tab-files", t("sftp.tabFiles"), self.tab == Tab::Files).on_click(cx.listener(|this, _, _, cx| {
                this.tab = Tab::Files;
                cx.notify();
            })))
            .child(
                tab_btn(
                    "tab-transfers",
                    if unfinished > 0 { t_args("sftp.tabTransfersCount", &[("count", &unfinished.to_string())]) } else { t("sftp.tabTransfers") },
                    self.tab == Tab::Transfers,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab = Tab::Transfers;
                    cx.notify();
                })),
            );

        let foot = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .p(px(6.))
            .child({
                let title = if sel_count > 1 { t_args("sftp.downloadCount", &[("count", &sel_count.to_string())]) } else { t("sftp.downloadTitle") };
                let mut b = icon_btn("sftp-download", "fas fa-circle-arrow-down", c_down, sel_count > 0).tooltip(tip(title)).on_click(cx.listener(|this, _, _, cx| this.act(SftpAct::Download, cx)));
                if sel_count > 1 {
                    // 여러 개를 골랐을 때만 개수를 옆에 작게 보여 준다
                    b = b.child(div().text_size(px(10.)).child(sel_count.to_string()));
                }
                b
            })
            .child(icon_btn("sftp-upload", "fas fa-circle-arrow-up", c_up, true).tooltip(tip(t("sftp.upload"))).on_click(cx.listener(|this, _, _, cx| this.act(SftpAct::Upload, cx))))
            .child(icon_btn("sftp-mkdir", "fas fa-folder-plus", c_folder, true).tooltip(tip(t("sftp.mkdir"))).on_click(cx.listener(|this, _, _, cx| this.act(SftpAct::Mkdir, cx))))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_right().text_size(px(10.)).opacity(0.8).child(self.message.clone()))
            .when(self.listing.is_some(), |d| {
                d.child(
                    div()
                        .id("sftp-listing-cancel")
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(line()))
                        .bg(rgb(crate::widgets::btn()))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(crate::widgets::btn_hover())))
                        .text_size(px(11.))
                        .child(t("common.cancel"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_listing();
                            cx.notify();
                        })),
                )
            });

        let follow = checkbox("sftp-follow", t("sftp.follow"), self.follow).text_size(px(11.)).on_click(cx.listener(|this, _, _, cx| this.toggle_follow(cx)));

        div()
            .id("sftp-panel")
            .group("sftp")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .text_color(rgb(text()))
            .bg(rgb(panel_bg()))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_2().border_color(rgb(accent())))
            // 빈 곳 우클릭: 패널 전체에서 새 폴더/업로드 (행, 버튼, 입력창은 자기 것을 처리하고 여기까지 오지 않는다)
            .on_mouse_down(MouseButton::Right, cx.listener(|_, ev: &gpui::MouseDownEvent, _, cx| {
                cx.emit(SftpEvent::Menu(ev.position, vec![(t("sftp.mkdir"), SftpAct::Mkdir), (t("sftp.newFile"), SftpAct::NewFile), (t("sftp.upload"), SftpAct::Upload)]));
            }))
            // 마우스 뒤로(3)/앞으로(4) 버튼과 Alt+←/→는 패널에서만 쓴다 (터미널의 vim, readline과 겹치지 않게)
            .on_mouse_up(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|this, _, _, cx| this.history(-1, cx)))
            .on_mouse_up(MouseButton::Navigate(NavigationDirection::Forward), cx.listener(|this, _, _, cx| this.history(1, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let m = ev.keystroke.modifiers;
                // 경로 입력창에 포커스가 있으면 건드리지 않는다
                if !m.modified() && this.tab == Tab::Files && this.focus_handle.is_focused(window) {
                    this.list_key(&ev.keystroke.key, cx);
                }
                if m.alt && !m.control && !m.platform && !m.shift {
                    match ev.keystroke.key.as_str() {
                        "left" => this.history(-1, cx),
                        "right" => this.history(1, cx),
                        _ => {}
                    }
                }
            }))
            // 목록 밖(머리·꼬리)에 놓으면 지금 보는 폴더로 올린다
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                let dest = this.path.clone();
                this.upload_paths(paths.paths().to_vec(), dest, cx);
            }))
            .child(head)
            .child(if self.tab == Tab::Files { list.into_any_element() } else { transfers.into_any_element() })
            .child(tabs)
            .child(foot)
            .child(div().border_t_1().border_color(rgb(line())).px(px(8.)).pt(px(6.)).pb(px(8.)).text_size(px(11.)).opacity(0.85).child(follow))
            .child(
                div()
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(56.))
                    .p(px(6.))
                    .rounded(px(6.))
                    .bg(rgb(panel_bg()))
                    .border_1()
                    .border_color(rgb(accent()))
                    .text_size(px(11.))
                    .text_center()
                    .invisible()
                    .group_drag_over::<ExternalPaths>("sftp", |s| s.visible())
                    .child(t("sftp.dropHere")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{SftpAct, human, parent_path, sftp_icon, step};

    #[test]
    fn 화살표는_한_칸씩_움직이고_끝에서_멈춘다() {
        assert_eq!(step(Some(1), 3, true), Some(2));
        assert_eq!(step(Some(1), 3, false), Some(0));
        assert_eq!(step(Some(2), 3, true), Some(2));
        assert_eq!(step(Some(0), 3, false), Some(0));
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(None, 0, true), None);
    }

    #[test]
    fn 메뉴_아이콘은_모두_아이콘_표에_있다() {
        let n = String::new;
        let all = [
            SftpAct::Edit(n()), SftpAct::Rename(n()), SftpAct::CopyPath, SftpAct::Perms(n()), SftpAct::Props(n()),
            SftpAct::Download, SftpAct::Delete, SftpAct::Mkdir, SftpAct::NewFile, SftpAct::Upload,
        ];
        for act in &all {
            let class = sftp_icon(act).expect("구분선이 아닌 항목은 아이콘이 있어야 한다");
            assert!(crate::icons::fa_glyph(class).is_some(), "아이콘 표에 없음: {class}");
        }
        assert!(sftp_icon(&SftpAct::Separator).is_none());
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1536), "1.5 KB");
        assert_eq!(human(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn 상위_폴더() {
        assert_eq!(parent_path("/a/b/c"), "/a/b");
        assert_eq!(parent_path("/a/b/"), "/a");
        assert_eq!(parent_path("/a"), "/");
        assert_eq!(parent_path("/"), "/");
    }
}
