//! ToyTerm GPUI 앱: 시작 지점.
mod app;
mod hostkeys;
mod paths;
mod profile_form;
mod profiles;
mod ssh;
mod terminal;
mod text_field;
mod widgets;

use gpui::{App, AppContext, Bounds, KeyBinding, WindowBounds, WindowOptions, px, size};
use gpui_platform::application;

use app::{AppView, CloseTab, NewTab, NextTab, PrevTab, ToggleSidebar};
use ssh::SshParams;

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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let initial_ssh = parse_cli(&args);
    application().run(move |cx: &mut App| {
        text_field::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-t", NewTab, None),
            KeyBinding::new("ctrl-shift-w", CloseTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PrevTab, None),
            KeyBinding::new("ctrl-b", ToggleSidebar, None),
        ]);
        let bounds = Bounds::centered(None, size(px(1250.), px(740.)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            |window, cx| cx.new(|cx| AppView::new(initial_ssh, window, cx)),
        )
        .unwrap();
        cx.activate(true);
    });
}
