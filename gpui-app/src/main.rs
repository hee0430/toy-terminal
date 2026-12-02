//! ToyTerm GPUI 앱: 창, 탭 바, 단축키.
mod hostkeys;
mod paths;
mod ssh;
mod terminal;

use gpui::{
    App, Bounds, Context, Entity, Focusable, KeyBinding, Window, WindowBounds, WindowOptions,
    actions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

use ssh::SshParams;
use terminal::{DEFAULT_BG, TerminalEvent, TerminalView};

/// 개발·시험용 명령줄: `gpui-app --ssh 사용자@호스트[:포트] [--key 키파일]`
fn parse_cli(args: &[String]) -> Option<SshParams> {
    let target = args.iter().position(|a| a == "--ssh").and_then(|i| args.get(i + 1))?;
    let key_path = args.iter().position(|a| a == "--key").and_then(|i| args.get(i + 1)).cloned();
    let (user, rest) = target.split_once('@')?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (rest, 22),
    };
    Some(SshParams { host: host.into(), port, user: user.into(), key_path, keepalive_secs: 30, ..Default::default() })
}

actions!(app, [NewTab, CloseTab, NextTab, PrevTab]);

struct AppView {
    tabs: Vec<Entity<TerminalView>>,
    active: usize,
    counter: usize,
}

impl AppView {
    fn new(initial_ssh: Option<SshParams>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self { tabs: Vec::new(), active: 0, counter: 0 };
        match initial_ssh {
            Some(params) => view.new_ssh_tab(params, window, cx),
            None => view.new_tab(window, cx),
        }
        view
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.counter += 1;
        let title = format!("PowerShell {}", self.counter);
        let tab = cx.new(|cx| TerminalView::new_local(title, "powershell.exe".into(), cx));
        self.add_tab(tab, window, cx);
    }

    fn new_ssh_tab(&mut self, params: SshParams, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("{}@{}", params.user, params.host);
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
}

impl Render for AppView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_bar = div()
            .flex()
            .flex_row()
            .h(px(34.))
            .flex_none()
            .bg(rgb(0x2d2d2d))
            .text_color(rgb(0xcccccc))
            .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                let active = i == self.active;
                div()
                    .id(("tab", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .bg(if active { rgb(0x1e1e1e) } else { rgb(0x2d2d2d) })
                    .child(tab.read(cx).title.clone())
                    .child(
                        div()
                            .id(("close", i))
                            .px_1()
                            .child("×")
                            .hover(|s| s.bg(rgb(0x555555)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_at(i, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.select(i, window, cx)))
            }))
            .child(
                div()
                    .id("new-tab")
                    .flex()
                    .items_center()
                    .px_3()
                    .child("+")
                    .hover(|s| s.bg(rgb(0x444444)))
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(DEFAULT_BG))
            .on_action(cx.listener(|this, _: &NewTab, w, cx| this.new_tab(w, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| this.close_at(this.active, w, cx)))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| {
                let n = (this.active + 1) % this.tabs.len();
                this.select(n, w, cx)
            }))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| {
                let n = (this.active + this.tabs.len() - 1) % this.tabs.len();
                this.select(n, w, cx)
            }))
            .child(tab_bar)
            .child(div().flex_1().w_full().child(self.tabs[self.active].clone()))
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let initial_ssh = parse_cli(&args);
    application().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-t", NewTab, None),
            KeyBinding::new("ctrl-shift-w", CloseTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        ]);
        let bounds = Bounds::centered(None, size(px(1010.), px(720.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| AppView::new(initial_ssh, window, cx)),
            )
            .unwrap();
        cx.activate(true);
        let _ = window;
    });
}
