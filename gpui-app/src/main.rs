#![cfg_attr(windows, windows_subsystem = "windows")]
//! ToyTerm GPUI 앱: 시작 지점.
mod app;
mod buffer;
mod dialogs;
mod edit;
mod highlight;
mod i18n;
mod hostkeys;
mod master_form;
mod paths;
mod profile_form;
mod profiles;
mod secrets;
mod settings;
mod sftp;
mod sftp_view;
mod settings_form;
mod ssh;
mod terminal;
mod text_field;
mod widgets;

use gpui::{App, AppContext, Bounds, KeyBinding, WindowBounds, WindowOptions, px, size};
use gpui_platform::application;

use app::{AppView, CloseTab, NewTab, NextTab, OpenSettings, PrevTab, ToggleSidebar};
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
    edit::cleanup_stale();
    application().run(move |cx: &mut App| {
        let (settings, load_error) = match settings::load() {
            Ok(s) => (s, None),
            Err(e) => (settings::Settings::default(), Some(e)),
        };
        let dark = match settings.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => !matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight),
        };
        cx.set_global(settings::Look { load_error, ..settings::Look::new(settings, dark) });
        text_field::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-t", NewTab, None),
            KeyBinding::new("ctrl-shift-w", CloseTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PrevTab, None),
            KeyBinding::new("ctrl-b", ToggleSidebar, None),
            KeyBinding::new("ctrl-,", OpenSettings, None),
        ]);
        let bounds = Bounds::centered(None, size(px(1100.), px(700.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(600.), px(400.))),
                titlebar: Some(gpui::TitlebarOptions { title: Some("ToyTerm".into()), appears_transparent: true, ..Default::default() }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| AppView::new(initial_ssh, window, cx)),
        )
        .unwrap();
        cx.activate(true);
    });
}
