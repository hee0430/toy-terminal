//! 세션 아이콘 (기존 앱 `icons.ts`/`icons.rs`와 같은 규칙).
//! 기본 아이콘은 Font Awesome 글자(글꼴을 앱에 넣어 둔다), 받은 아이콘은 URL의 이미지를 한 번 내려받아
//! 데이터 폴더의 `icons/`에 저장한 파일이다. SVG는 스크립트를 담을 수 있어 지원하지 않는다.
//! 형식은 확장자나 Content-Type이 아니라 파일 앞부분 바이트로 판별한다.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use gpui::{AnyElement, FontWeight, div, img, prelude::*, px};
use serde::{Deserialize, Serialize};

const MAX_BYTES: usize = 1024 * 1024;

/// 세션에 지정한 아이콘. fa는 Font Awesome 클래스(예: "fas fa-desktop"), file은 icons 폴더의 파일 이름.
/// profiles.json의 형식은 기존 앱과 같다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Icon {
    Fa { name: String },
    File { file: String },
}

// ---------- Font Awesome ----------

const TABLE: &str = include_str!("../assets/fa-icons.json");

/// 목록의 한 항목: 이름, 스타일 접두사들("fas,far"), 검색어, 글자
pub struct FaEntry {
    pub name: String,
    pub styles: Vec<String>,
    pub terms: String,
    pub glyph: char,
}

/// 기본 아이콘 전체 (선택 창의 목록). 처음 부를 때 읽는다.
pub fn fa_entries() -> &'static [FaEntry] {
    static T: OnceLock<Vec<FaEntry>> = OnceLock::new();
    T.get_or_init(|| {
        let rows: Vec<(String, String, String, String)> = serde_json::from_str(TABLE).unwrap_or_default();
        rows.into_iter()
            .filter_map(|(name, styles, terms, code)| {
                let glyph = char::from_u32(u32::from_str_radix(&code, 16).ok()?)?;
                Some(FaEntry { name, styles: styles.split(',').map(String::from).collect(), terms, glyph })
            })
            .collect()
    })
}

fn glyph_of(name: &str) -> Option<char> {
    static M: OnceLock<HashMap<&'static str, char>> = OnceLock::new();
    M.get_or_init(|| fa_entries().iter().map(|e| (e.name.as_str(), e.glyph)).collect()).get(name).copied()
}

/// "fas fa-desktop" → (글꼴 이름, 글자). 형식이 틀리거나 목록에 없으면 None.
pub fn fa_glyph(class: &str) -> Option<(&'static str, char)> {
    let (style, rest) = class.split_once(' ')?;
    let name = rest.strip_prefix("fa-")?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return None;
    }
    let family = match style {
        "fas" => "ToyIconSolid",
        "far" => "ToyIconRegular",
        "fab" => "ToyIconBrands",
        _ => return None,
    };
    Some((family, glyph_of(name)?))
}

/// 아이콘 그림. 아이콘이 없거나 읽지 못하면 fallback(이모지)을 보여 준다. 저장된 값은 믿지 않고 형식을 검사한다.
pub fn icon_element(icon: Option<&Icon>, fallback: &str, size: f32) -> AnyElement {
    match icon {
        Some(Icon::Fa { name }) => {
            if let Some((family, ch)) = fa_glyph(name) {
                return div().flex_none().font_family(family).font_weight(FontWeight::NORMAL).text_size(px(size)).child(ch.to_string()).into_any_element();
            }
        }
        Some(Icon::File { file }) => {
            if valid_file_name(file) {
                if let Ok(dir) = dir() {
                    // id가 있어야 GPUI가 움직이는 GIF의 다음 장면으로 넘어간다
                    return img(dir.join(file)).flex_none().w(px(size)).h(px(size)).id(gpui::SharedString::from(format!("icon-{file}"))).into_any_element();
                }
            }
        }
        None => {}
    }
    div().flex_none().text_size(px(size)).child(fallback.to_string()).into_any_element()
}

// ---------- 받은 아이콘 파일 ----------

fn dir() -> Result<PathBuf, String> {
    crate::paths::data_path("icons")
}

/// (확장자). 지원하지 않는 형식이면 None.
fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("gif")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("webp")
    } else if b.starts_with(&[0, 0, 1, 0]) {
        Some("ico")
    } else {
        None
    }
}

/// 파일 이름이 icons 폴더 밖을 가리키지 못하게 한다.
pub fn valid_file_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.contains("..") && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

fn check_url(url: &str) -> Result<(), String> {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Ok(())
    } else {
        Err("http:// 또는 https:// 로 시작하는 주소만 사용할 수 있습니다".into())
    }
}

/// 이미지 내용의 SHA-256 앞 16자리 + 확장자. 같은 내용은 몇 번을 받아도 같은 이름이 된다.
fn content_name(bytes: &[u8], ext: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(bytes).iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{hash}.{ext}")
}

/// 주소의 이미지를 내려받아 저장하고 파일 이름을 돌려준다. tokio 런타임 안에서 불러야 한다.
pub async fn download(url: String) -> Result<String, String> {
    check_url(&url)?;
    // reqwest는 암호 제공자를 직접 받으므로 ring을 한 번 등록한다 (이미 등록돼 있으면 무시).
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder().timeout(Duration::from_secs(5)).build().map_err(|e| e.to_string())?;
    let mut resp = client.get(url.trim()).send().await.map_err(|e| format!("아이콘을 내려받지 못했습니다: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("서버가 오류를 돌려줬습니다 (HTTP {})", resp.status().as_u16()));
    }
    if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
        return Err("아이콘이 너무 큽니다 (최대 1MB)".into());
    }
    // 길이를 알리지 않는 응답도 있으므로 받는 도중에도 한도를 지킨다.
    let mut bytes: Vec<u8> = vec![];
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("아이콘을 내려받지 못했습니다: {e}"))? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BYTES {
            return Err("아이콘이 너무 큽니다 (최대 1MB)".into());
        }
    }
    let ext = sniff(&bytes).ok_or("지원하지 않는 형식입니다 (png, jpg, gif, webp, ico만 가능, SVG 불가)")?;
    let name = content_name(&bytes, ext);
    let dir = dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("icons 폴더를 만들 수 없습니다: {e}"))?;
    let path = dir.join(&name);
    // 같은 이미지는 같은 이름이므로 이미 있으면 다시 쓰지 않는다.
    if !path.exists() {
        std::fs::write(&path, &bytes).map_err(|e| format!("아이콘을 저장할 수 없습니다: {e}"))?;
    }
    Ok(name)
}

/// 새 프로필의 기본 아이콘 (SSH = 터미널 그림, WSL = 윈도우+우분투 그림). 앱에 든 이미지를 icons 폴더에 저장해
/// 받은 아이콘과 같은 파일 아이콘으로 쓴다. 다른 종류는 None.
pub fn kind_default(kind: &str) -> Option<Icon> {
    static SSH: OnceLock<Option<String>> = OnceLock::new();
    static WSL: OnceLock<Option<String>> = OnceLock::new();
    let (cell, bytes): (&OnceLock<Option<String>>, &[u8]) = match kind {
        "ssh" => (&SSH, include_bytes!("../assets/default-ssh.png")),
        "wsl" => (&WSL, include_bytes!("../assets/default-wsl.png")),
        _ => return None,
    };
    let file = cell
        .get_or_init(|| {
            let name = content_name(bytes, "png");
            let dir = dir().ok()?;
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join(&name);
            if !path.exists() {
                std::fs::write(&path, bytes).ok()?;
            }
            Some(name)
        })
        .clone()?;
    Some(Icon::File { file })
}

/// 저장된 아이콘 파일 이름들. 최근에 받은 것이 앞에 온다. 이미지가 아니거나 이름이 올바르지 않은 파일은 뺀다.
pub fn list() -> Result<Vec<String>, String> {
    let Ok(rd) = std::fs::read_dir(dir()?) else {
        return Ok(vec![]); // 폴더가 아직 없으면 받은 아이콘이 없는 것
    };
    let mut files: Vec<(std::time::SystemTime, String)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if !valid_file_name(&name) {
                return None;
            }
            let mut head = [0u8; 12];
            let n = std::io::Read::read(&mut std::fs::File::open(e.path()).ok()?, &mut head).ok()?;
            sniff(&head[..n])?;
            Some((e.metadata().ok()?.modified().ok()?, name))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(files.into_iter().map(|(_, n)| n).collect())
}

/// 저장된 아이콘 파일을 지운다. 이 아이콘을 쓰는 세션 정리는 부르는 쪽이 먼저 한다.
pub fn delete(file: &str) -> Result<(), String> {
    if !valid_file_name(file) {
        return Err("올바르지 않은 아이콘 파일 이름입니다".into());
    }
    match std::fs::remove_file(dir()?.join(file)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("아이콘을 지울 수 없습니다 ({file}): {e}")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_accepts_images_and_rejects_svg_and_html() {
        assert!(sniff(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]).is_some());
        assert!(sniff(b"GIF89a....").is_some());
        assert!(sniff(b"RIFF\0\0\0\0WEBPVP8 ").is_some());
        // 확장자나 Content-Type을 속여도 내용으로 거른다
        assert!(sniff(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").is_none());
        assert!(sniff(b"<html><script>alert(1)</script>").is_none());
        assert!(sniff(b"").is_none());
    }

    #[test]
    fn same_content_gets_same_name() {
        let a = content_name(b"abc", "png");
        assert_eq!(a, content_name(b"abc", "png"));
        assert_ne!(a, content_name(b"abd", "png"));
        assert!(valid_file_name(&a));
    }

    #[test]
    fn file_name_cannot_escape_icons_dir() {
        assert!(valid_file_name("0a1b2c3d4e5f6071.png"));
        for bad in ["", "../x.png", "..\\x.png", "a/b.png", "C:x.png", "a b.png", &"a".repeat(65)] {
            assert!(!valid_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn url_scheme_is_limited_to_http() {
        assert!(check_url("https://example.com/a.png").is_ok());
        assert!(check_url(" HTTP://example.com/a.png").is_ok());
        for bad in ["file:///C:/x.png", "ftp://x/y.png", "javascript:alert(1)", "example.com/a.png", ""] {
            assert!(check_url(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn 기본_아이콘_표는_모두_글자로_바뀐다() {
        assert_eq!(fa_entries().len(), 1992);
        assert!(fa_glyph("fas fa-desktop").is_some());
        assert!(fa_glyph("fab fa-github").is_some());
        // 형식이 틀리거나 목록에 없는 값은 거른다
        for bad in ["fas desktop", "xyz fa-desktop", "fas fa-Desktop", "fas fa-", "fas fa-없음", "fas fa-nonexistent-icon"] {
            assert!(fa_glyph(bad).is_none(), "{bad:?}");
        }
    }
}
