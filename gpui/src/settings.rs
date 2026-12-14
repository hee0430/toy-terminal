//! 설정(settings.json)과 터미널 색상 구성. 파일 형식은 기존 앱과 같고, AI 설정처럼 이 앱이 모르는 항목은 그대로 보존한다.

use gpui::Global;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::highlight::{self, Highlight, normalize_hex};

pub const AUTO: &str = "auto";
pub const CUSTOM: &str = "custom";
const AUTO_LIGHT_NAME: &str = "One Half Light";

pub const DEFAULT_SIZE: u32 = 14;
pub const MIN_SIZE: u32 = 8;
pub const MAX_SIZE: u32 = 32;
pub const DEFAULT_SCROLLBACK: u32 = 10000;
pub const MIN_SCROLLBACK: u32 = 1000;
pub const MAX_SCROLLBACK: u32 = 50000;
pub const DEFAULT_KEEPALIVE: u32 = 30;
pub const MIN_KEEPALIVE: u32 = 10;
pub const MAX_KEEPALIVE: u32 = 600;

pub fn clamp_size(n: f64) -> u32 {
    if !n.is_finite() { DEFAULT_SIZE } else { (n.round() as i64).clamp(MIN_SIZE as i64, MAX_SIZE as i64) as u32 }
}
pub fn clamp_scrollback(n: f64) -> u32 {
    if !n.is_finite() { DEFAULT_SCROLLBACK } else { (n.round() as i64).clamp(MIN_SCROLLBACK as i64, MAX_SCROLLBACK as i64) as u32 }
}
/// 0 이하는 사용 안 함(0), 그 밖에는 범위 안으로
pub fn clamp_keepalive(n: f64) -> u32 {
    if !n.is_finite() {
        DEFAULT_KEEPALIVE
    } else if n <= 0.0 {
        0
    } else {
        (n.round() as i64).clamp(MIN_KEEPALIVE as i64, MAX_KEEPALIVE as i64) as u32
    }
}

/// 터미널 색상 구성. n 이름, b 배경, f 글자, c 커서, s 선택 영역(없으면 ""), a ANSI 16색
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scheme {
    pub n: String,
    pub b: String,
    pub f: String,
    pub c: String,
    pub s: String,
    pub a: Vec<String>,
}

/// 앱 다크 테마 배경에 맞춘 기본 색상
pub fn auto_dark() -> Scheme {
    Scheme {
        n: AUTO.into(),
        b: "#1a1d29".into(),
        f: "#d6d9e5".into(),
        c: "#d6d9e5".into(),
        s: "#3a4160".into(),
        a: ["#2e3436", "#cc0000", "#4e9a06", "#c4a000", "#3465a4", "#75507b", "#06989a", "#d3d7cf", "#555753", "#ef2929", "#8ae234", "#fce94f", "#729fcf", "#ad7fa8", "#34e2e2", "#eeeeec"]
            .map(String::from)
            .to_vec(),
    }
}

/// 앱에 포함된 색상 구성 약 900개
pub fn bundled_schemes() -> &'static [Scheme] {
    static S: std::sync::OnceLock<Vec<Scheme>> = std::sync::OnceLock::new();
    S.get_or_init(|| serde_json::from_str(include_str!("../assets/schemes.json")).unwrap_or_default())
}

/// 마지막으로 닫을 때의 창 위치와 크기 (최대화면 복원 크기)
#[derive(Clone, Copy, Debug, Serialize)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub maximized: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: String,
    pub lang: String,
    pub scheme: String,
    pub custom: Option<Scheme>,
    pub editor: String,
    pub dblclick: String,
    pub font_family: String,
    pub font_size: u32,
    pub scrollback: u32,
    pub keepalive: u32,
    pub sidebar_width: u32,
    pub highlight: Highlight,
    /// SFTP 패널을 열 때 터미널 위치 따라가기를 자동으로 켠다
    pub sftp_follow: bool,
    /// 다음에 열 때 지난번 창 위치와 크기를 되살린다
    pub remember_window: bool,
    pub window: Option<WindowState>,
    /// 이 앱이 모르는 항목(AI 설정 등). 저장할 때 그대로 되돌려 쓴다.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "system".into(),
            lang: "system".into(),
            scheme: AUTO.into(),
            custom: None,
            editor: String::new(),
            dblclick: "edit-download".into(),
            font_family: String::new(),
            font_size: DEFAULT_SIZE,
            scrollback: DEFAULT_SCROLLBACK,
            keepalive: DEFAULT_KEEPALIVE,
            sidebar_width: 260,
            highlight: Highlight::default(),
            sftp_follow: false,
            remember_window: false,
            window: None,
            extra: Map::new(),
        }
    }
}

impl Settings {
    /// 파일에서 읽은 값을 믿지 않고 항목별로 검사한다. 틀린 항목은 기본값으로 둔다.
    pub fn from_value(raw: &Value) -> Settings {
        let mut s = Settings::default();
        let Some(r) = raw.as_object() else { return s };
        let text = |k: &str| r.get(k).and_then(Value::as_str);
        if let Some(v) = text("theme").filter(|v| ["dark", "light", "system"].contains(v)) {
            s.theme = v.into();
        }
        if let Some(v) = text("lang").filter(|v| ["system", "ko", "en-US"].contains(v)) {
            s.lang = v.into();
        }
        if let Some(v) = text("scheme").filter(|v| !v.is_empty()) {
            s.scheme = v.into();
        }
        if let Some(v) = text("editor").filter(|v| v.chars().count() <= 500) {
            s.editor = v.trim().into();
        }
        if let Some(v) = text("dblclick").filter(|v| ["edit-download", "edit", "none"].contains(v)) {
            s.dblclick = v.into();
        }
        if let Some(v) = text("fontFamily").filter(|v| v.chars().count() <= 100) {
            // D2Coding은 `]`가 깨져 보여 목록에서 뺐다. 이미 쓰던 사람은 기본 글꼴로 돌린다
            s.font_family = if v.trim().eq_ignore_ascii_case("D2Coding") { String::new() } else { v.trim().into() };
        }
        if let Some(n) = r.get("fontSize").and_then(Value::as_f64) {
            s.font_size = clamp_size(n);
        }
        if let Some(n) = r.get("scrollback").and_then(Value::as_f64) {
            s.scrollback = clamp_scrollback(n);
        }
        if let Some(n) = r.get("keepalive").and_then(Value::as_f64) {
            s.keepalive = clamp_keepalive(n);
        }
        if let Some(n) = r.get("sidebarWidth").and_then(Value::as_f64).filter(|n| n.is_finite()) {
            s.sidebar_width = (n.round() as i64).clamp(160, 700) as u32;
        }
        s.highlight = highlight::sanitize(r.get("highlight"));
        if let Some(b) = r.get("sftpFollow").and_then(Value::as_bool) {
            s.sftp_follow = b;
        }
        if let Some(b) = r.get("rememberWindow").and_then(Value::as_bool) {
            s.remember_window = b;
        }
        s.window = r.get("window").and_then(|w| {
            let n = |k: &str| w.get(k)?.as_f64().filter(|n| n.is_finite()).map(|n| n as f32);
            let (x, y, w2, h) = (n("x")?, n("y")?, n("w")?, n("h")?);
            if w2 < 100. || h < 100. {
                return None;
            }
            Some(WindowState { x, y, w: w2, h, maximized: w.get("maximized").and_then(Value::as_bool).unwrap_or(false) })
        });
        s.custom = r.get("custom").and_then(parse_custom);
        const KNOWN: [&str; 15] = ["theme", "lang", "scheme", "custom", "editor", "dblclick", "fontFamily", "fontSize", "scrollback", "keepalive", "sidebarWidth", "highlight", "sftpFollow", "rememberWindow", "window"];
        s.extra = r.iter().filter(|(k, _)| !KNOWN.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        s
    }

    /// 지금 설정이 가리키는 색상 구성을 실제 값으로 바꾼다. 못 찾으면 앱 테마 기본값.
    pub fn resolve_scheme(&self, dark: bool) -> Scheme {
        let auto = || {
            if dark {
                auto_dark()
            } else {
                bundled_schemes().iter().find(|x| x.n == AUTO_LIGHT_NAME).cloned().unwrap_or_else(auto_dark)
            }
        };
        match self.scheme.as_str() {
            AUTO => auto(),
            CUSTOM => self.custom.clone().unwrap_or_else(auto),
            name => bundled_schemes().iter().find(|x| x.n == name).cloned().unwrap_or_else(auto),
        }
    }
}

fn parse_custom(v: &Value) -> Option<Scheme> {
    let c = v.as_object()?;
    let hex = |k: &str| normalize_hex(c.get(k)?.as_str()?);
    let a: Vec<String> = c.get("a")?.as_array()?.iter().map(|x| normalize_hex(x.as_str().unwrap_or(""))).collect::<Option<_>>()?;
    if a.len() != 16 {
        return None;
    }
    let s = match c.get("s").and_then(Value::as_str) {
        Some(s) if !s.is_empty() => normalize_hex(s)?,
        _ => String::new(),
    };
    Some(Scheme { n: CUSTOM.into(), b: hex("b")?, f: hex("f")?, c: hex("c")?, s, a })
}

fn path() -> Result<std::path::PathBuf, String> {
    crate::paths::data_path("settings.json")
}

/// 파일이 없으면 기본값. 깨진 파일은 오류로 돌려준다.
pub fn load() -> Result<Settings, String> {
    match std::fs::read_to_string(path()?) {
        Ok(s) => serde_json::from_str::<Value>(&s).map(|v| Settings::from_value(&v)).map_err(|e| format!("settings.json 형식이 올바르지 않습니다: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("settings.json을 읽을 수 없습니다: {e}")),
    }
}

pub fn save(s: &Settings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let p = path()?;
    let tmp = p.with_extension("json.tmp");
    let werr = |e: std::io::Error| format!("설정을 저장할 수 없습니다 ({}): {e}", p.display());
    std::fs::write(&tmp, json).map_err(werr)?;
    std::fs::rename(&tmp, &p).map_err(werr)
}

/// "#rrggbb" → 0xrrggbb
pub fn hex_u32(hex: &str) -> u32 {
    u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0)
}

/// 터미널이 그릴 때 쓰는 색 (0xrrggbb)
#[derive(Clone, Debug)]
pub struct Palette {
    pub fg: u32,
    pub bg: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
}

impl Palette {
    pub fn from_scheme(s: &Scheme) -> Palette {
        let mut ansi = [0u32; 16];
        for (i, c) in s.a.iter().take(16).enumerate() {
            ansi[i] = hex_u32(c);
        }
        Palette {
            fg: hex_u32(&s.f),
            bg: hex_u32(&s.b),
            cursor: hex_u32(&s.c),
            selection: if s.s.is_empty() { 0x264f78 } else { hex_u32(&s.s) },
            ansi,
        }
    }
}

/// 앱 전체가 읽는 현재 설정과 그에 맞춘 색
pub struct Look {
    pub settings: Settings,
    pub palette: Palette,
    /// 설정 파일을 읽지 못했을 때의 안내 (이때는 기본값으로 시작한다)
    pub load_error: Option<String>,
}

impl Global for Look {}

impl Look {
    pub fn new(settings: Settings, dark: bool) -> Look {
        crate::i18n::set_lang(&settings.lang);
        crate::widgets::set_dark(dark);
        let palette = Palette::from_scheme(&settings.resolve_scheme(dark));
        Look { settings, palette, load_error: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 틀린_값은_기본값_범위를_넘는_값은_범위_안으로() {
        let s = Settings::from_value(&json!({
            "theme": "purple", "fontSize": 99, "scrollback": 5, "keepalive": 3, "sidebarWidth": 9000, "fontFamily": "  Consolas "
        }));
        assert_eq!(s.theme, "system");
        assert_eq!(s.font_size, MAX_SIZE);
        assert_eq!(s.scrollback, MIN_SCROLLBACK);
        assert_eq!(s.keepalive, MIN_KEEPALIVE);
        assert_eq!(s.sidebar_width, 700);
        assert_eq!(s.font_family, "Consolas");
        assert_eq!(Settings::from_value(&json!({"fontFamily": " d2coding "})).font_family, "");
        assert_eq!(Settings::from_value(&json!({"keepalive": 0})).keepalive, 0);
        assert_eq!(Settings::from_value(&json!("깨짐")).font_size, DEFAULT_SIZE);
    }

    #[test]
    fn 모르는_항목은_저장할_때_그대로_남는다() {
        let raw = json!({ "fontSize": 16, "ai": { "url": "http://x", "enabled": true } });
        let s = Settings::from_value(&raw);
        let back = serde_json::to_value(&s).unwrap();
        assert_eq!(back["ai"], raw["ai"]);
        assert_eq!(back["fontSize"], 16);
    }

    #[test]
    fn 사용자_색상은_검사해서_받는다() {
        let a: Vec<String> = (0..16).map(|i| format!("#{i:02x}{i:02x}{i:02x}")).collect();
        let ok = json!({ "custom": { "b": "#000", "f": "#fff", "c": "#fff", "s": "", "a": a } });
        let c = Settings::from_value(&ok).custom.unwrap();
        assert_eq!(c.b, "#000000");
        let bad = json!({ "custom": { "b": "red", "f": "#fff", "c": "#fff", "a": a } });
        assert!(Settings::from_value(&bad).custom.is_none());
    }

    #[test]
    fn 번들_색상을_이름으로_찾고_없으면_기본으로_돌아간다() {
        assert!(bundled_schemes().len() > 500);
        let mut s = Settings::default();
        s.scheme = AUTO_LIGHT_NAME.into();
        assert_eq!(s.resolve_scheme(true).n, AUTO_LIGHT_NAME);
        s.scheme = "없는 이름".into();
        assert_eq!(s.resolve_scheme(true).n, AUTO);
        s.scheme = AUTO.into();
        assert_eq!(s.resolve_scheme(false).n, AUTO_LIGHT_NAME);
    }

    #[test]
    fn 팔레트는_색_문자열을_숫자로_바꾼다() {
        let p = Palette::from_scheme(&auto_dark());
        assert_eq!(p.bg, 0x1a1d29);
        assert_eq!(p.ansi[1], 0xcc0000);
    }

    /// 실제 데이터 폴더(TOYTERM_REAL_DATA)가 주어졌을 때만: 기존 앱이 저장한 파일을 읽을 수 있는지 확인한다.
    #[test]
    fn 실제_settings_파일을_읽는다() {
        let Some(dir) = std::env::var_os("TOYTERM_REAL_DATA") else { return };
        // SAFETY: 이 테스트 파일에서 환경변수를 바꾸는 테스트는 이것뿐이다
        unsafe { std::env::set_var("TOYTERM_DATA", dir) };
        let r = crate::settings::load().map(|s| s.font_size);
        assert!(r.is_ok(), "{r:?}");
        println!("settings.json: {r:?}");
    }
}
