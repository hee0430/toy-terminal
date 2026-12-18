#![cfg_attr(windows, windows_subsystem = "windows")]
//! ToyTerm GPUI 앱: 시작 지점.
mod admin;
mod app;
mod box_glyph;
mod buffer;
mod color_picker;
mod dialogs;
mod edit;
mod fonts;
mod freshenv;
mod highlight;
mod icon_picker;
mod i18n;
mod log;
mod hostkeys;
mod icons;
mod paths;
mod profile_form;
mod profiles;
mod recent;
mod secrets;
mod settings;
mod sftp;
mod osc7;
mod sftp_view;
mod snippets;
#[cfg(windows)]
mod vdrag;
mod vtext;
mod settings_form;
mod single;
mod ssh;
mod terminal;
mod transfer;
mod update;
mod text_field;
mod widgets;

use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use gpui_platform::application;

use app::AppView;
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
    log::install_panic_hook();
    let args: Vec<String> = std::env::args().collect();
    // 관리자 셸 도우미로 승격 실행된 경우: 화면 없이 셸만 중계하고 끝낸다
    if args.iter().any(|a| a == "--admin-helper") {
        std::process::exit(admin::run_helper(&args));
    }
    // 같은 데이터 폴더의 앱이 이미 떠 있으면 그 창을 앞으로 보이고 끝낸다 (임시 편집 파일을 지우기 전에 확인한다)
    if !single::acquire() {
        return;
    }
    let initial_ssh = parse_cli(&args);
    edit::cleanup_stale();
    application().run(move |cx: &mut App| {
        // 끝낼 때도 임시 편집 파일을 지운다
        cx.on_app_quit(|_| async { edit::cleanup_stale() }).detach();
        let (settings, load_error) = match settings::load() {
            Ok(s) => (s, None),
            Err(e) => {
                log::error(&e);
                (settings::Settings::default(), Some(e))
            }
        };
        let dark = match settings.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => !matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight),
        };
        cx.set_global(settings::Look { load_error, ..settings::Look::new(settings, dark) });
        text_field::bind_keys(cx);
        fonts::register(cx);
        let centered = Bounds::centered(None, size(px(1100.), px(700.)), cx);
        let saved = cx.global::<settings::Look>().settings.clone();
        let window_bounds = match saved.window.filter(|_| saved.remember_window) {
            // 저장된 창이 지금 연결된 모니터 어디에도 걸치지 않으면(모니터를 뗀 경우) 가운데로 연다
            Some(w) => {
                let b = Bounds::new(gpui::point(px(w.x), px(w.y)), size(px(w.w), px(w.h)));
                if cx.displays().iter().any(|d| d.bounds().intersects(&b)) {
                    if w.maximized { WindowBounds::Maximized(b) } else { WindowBounds::Windowed(b) }
                } else {
                    WindowBounds::Windowed(centered)
                }
            }
            None => WindowBounds::Windowed(centered),
        };
        cx.open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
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
