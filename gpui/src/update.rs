//! 자동 업데이트 (기존 앱 `updater.ts`와 같은 동작): 시작할 때 한 번 새 버전을 확인하고, 있으면 물어본 뒤
//! 내려받아 설치한다. 설치형만 대상이다 (포터블과 개발 실행은 설치 폴더에 uninstall.exe가 없어 건너뛴다).
//!
//! 피드와 서명은 기존 앱과 같다: `latest.json`(Tauri 형식)과 설치 파일의 minisign 서명(.sig, base64).
//! 서명은 사용자가 만든 키로 하고, 이 앱에는 공개 키만 들어 있어서 서명이 맞지 않는 파일은 실행하지 않는다.
use std::time::Duration;

use serde::Deserialize;

const FEED: &str = "https://github.com/hee0430/toy-terminal/releases/latest/download/latest.json";
/// 기존 앱의 `tauri.conf.json` plugins.updater.pubkey와 같은 값
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDVDQzZENEIxNDQ1NDU4RDAKUldUUVdGUkVzZFRHWFBvM3BkeTFPSTNONXhXSHhiS0dSSUZjaFA1UTZSNEpCYmpVdjl2aEVBMUoK";
const PLATFORM: &str = "windows-x86_64";
const MAX_BYTES: usize = 200 * 1024 * 1024;

/// 내려받을 수 있는 새 버전
#[derive(Debug, Clone, PartialEq)]
pub struct Available {
    pub version: String,
    url: String,
    signature: String,
}

#[derive(Deserialize)]
struct Feed {
    version: String,
    platforms: std::collections::HashMap<String, Platform>,
}

#[derive(Deserialize)]
struct Platform {
    url: String,
    signature: String,
}

/// 설치형인가: 실행 파일 옆에 uninstall.exe가 있으면 설치 프로그램이 깐 것이다.
pub fn is_installed() -> bool {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("uninstall.exe").is_file())).unwrap_or(false)
}

/// "1.2.3" 또는 "v1.2.3" → 숫자 셋. 뒤에 붙은 "-beta" 같은 꼬리는 무시한다.
fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    let core = s.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next().unwrap_or("0").parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

/// 피드를 읽어 `current`보다 높은 버전이 있으면 돌려준다. 이 플랫폼 항목이 없으면 없는 것으로 본다.
fn parse_feed(json: &str, current: &str) -> Result<Option<Available>, String> {
    let feed: Feed = serde_json::from_str(json).map_err(|e| format!("업데이트 정보를 읽을 수 없습니다: {e}"))?;
    let (Some(new), Some(cur)) = (parse_version(&feed.version), parse_version(current)) else {
        return Err(format!("버전을 읽을 수 없습니다: {} / {current}", feed.version));
    };
    if new <= cur {
        return Ok(None);
    }
    let Some(p) = feed.platforms.get(PLATFORM) else { return Ok(None) };
    if !p.url.to_ascii_lowercase().starts_with("https://") {
        return Err("업데이트 주소가 https가 아닙니다".into());
    }
    Ok(Some(Available { version: feed.version.trim_start_matches('v').to_string(), url: p.url.clone(), signature: p.signature.clone() }))
}

/// base64로 감싼 minisign 텍스트(공개 키 파일, 서명 파일 내용)를 푼다.
fn unwrap_b64(b64: &str) -> Result<String, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|e| format!("서명 형식이 올바르지 않습니다: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "서명 형식이 올바르지 않습니다".to_string())
}

/// 공개 키로 `bytes`의 서명을 확인한다.
fn verify_with(pubkey_b64: &str, bytes: &[u8], signature_b64: &str) -> Result<(), String> {
    let key = minisign_verify::PublicKey::decode(&unwrap_b64(pubkey_b64)?).map_err(|e| format!("공개 키 오류: {e}"))?;
    let sig = minisign_verify::Signature::decode(&unwrap_b64(signature_b64)?).map_err(|e| format!("서명 오류: {e}"))?;
    key.verify(bytes, &sig, false).map_err(|e| format!("서명이 맞지 않습니다: {e}"))
}

fn client(timeout: Duration) -> Result<reqwest::Client, String> {
    // reqwest는 암호 제공자를 직접 받으므로 ring을 한 번 등록한다 (이미 등록돼 있으면 무시).
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder().timeout(timeout).build().map_err(|e| e.to_string())
}

/// 새 버전이 있는지 본다. tokio 런타임 안에서 불러야 한다.
pub async fn check() -> Result<Option<Available>, String> {
    let resp = client(Duration::from_secs(10))?.get(FEED).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let text = resp.text().await.map_err(|e| e.to_string())?;
    parse_feed(&text, env!("CARGO_PKG_VERSION"))
}

/// 설치 파일을 내려받아 서명을 확인하고 조용히 설치하도록 실행한다. 성공하면 호출한 쪽이 앱을 끝내야 한다
/// (설치 프로그램이 앱이 닫히기를 기다렸다가 파일을 바꾸고 앱을 다시 실행한다). tokio 런타임 안에서 불러야 한다.
pub async fn download_and_launch(a: &Available) -> Result<(), String> {
    let mut resp = client(Duration::from_secs(600))?.get(&a.url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BYTES {
            return Err("설치 파일이 너무 큽니다".into());
        }
    }
    verify_with(PUBKEY, &bytes, &a.signature)?;
    let dir = std::env::temp_dir().join("toyterm-update");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("ToyTerm_{}_x64-setup.exe", a.version));
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    // /S: 조용히 설치. 설치가 끝나면 앱을 다시 실행한다 (toyterm.nsi)
    std::process::Command::new(&path).arg("/S").spawn().map_err(|e| format!("설치 프로그램을 실행할 수 없습니다: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(version: &str) -> String {
        format!(r#"{{"version":"{version}","platforms":{{"windows-x86_64":{{"url":"https://example.com/a.exe","signature":"c2ln"}}}}}}"#)
    }

    #[test]
    fn 버전을_읽는다() {
        assert_eq!(parse_version("1.1.0"), Some((1, 1, 0)));
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("2"), Some((2, 0, 0)));
        assert_eq!(parse_version("a.b"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn 높은_버전만_새_버전이다() {
        assert!(parse_feed(&feed("1.1.1"), "1.1.0").unwrap().is_some());
        assert!(parse_feed(&feed("1.10.0"), "1.9.9").unwrap().is_some(), "문자열이 아니라 숫자로 비교");
        assert!(parse_feed(&feed("1.1.0"), "1.1.0").unwrap().is_none());
        assert!(parse_feed(&feed("1.0.10"), "1.1.0").unwrap().is_none());
        assert_eq!(parse_feed(&feed("v1.2.0"), "1.1.0").unwrap().unwrap().version, "1.2.0");
    }

    #[test]
    fn 깨진_피드와_https가_아닌_주소는_오류() {
        assert!(parse_feed("not json", "1.1.0").is_err());
        assert!(parse_feed(&feed("abc"), "1.1.0").is_err());
        let http = feed("1.2.0").replace("https://", "http://");
        assert!(parse_feed(&http, "1.1.0").is_err());
        // 이 플랫폼 항목이 없으면 새 버전 없음
        let other = feed("1.2.0").replace("windows-x86_64", "linux-x86_64");
        assert_eq!(parse_feed(&other, "1.1.0").unwrap(), None);
    }

    #[test]
    fn 틀린_서명과_틀린_키는_거른다() {
        assert!(verify_with(PUBKEY, b"data", "c2lnbmF0dXJl").is_err(), "서명 형식이 아님");
        assert!(verify_with("%%%", b"data", "c2ln").is_err());
        assert!(verify_with(PUBKEY, b"data", "").is_err());
    }

    /// 시험용으로 만든 키(버려도 되는 키)로 `tauri signer sign`을 해서 얻은 값. 앱의 진짜 키와는 무관하다.
    const TEST_PUB: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDIxODE1MkEzNkU5NzhFQkMKUldTOGpwZHVvMUtCSVgxQmtEYUt2NjByYXNjck1UT3g5QzRBY2pHV2l1YmxKSGE2Q1JIQlpyOFAK";
    const TEST_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTOGpwZHVvMUtCSWJxTUIyaW1neGdEY1pVdVlsSjR6cTVRbGlscXFEVURvek5BaDN6bTVSamxEb1NIK1ZJTHVMQnNvMlFCeWlhTVhnYWFESWtMR1puWk1qb3RFWDlWcFFvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2MzUwOTAyCWZpbGU6ZGF0YS5iaW4KaWNWWGpQZ3k1dWpsOG1JbW9BbEliUlV3c2ZRL1RPSDd3QjVabjR3TjFhdmJZSFpsV0ZtNkRWNDh6NnVnZ2tyVmFqRW5CTktYOFBDV0lzcTU4T1RqQ0E9PQo=";

    #[test]
    fn 맞는_서명은_통과하고_내용이나_키가_다르면_거른다() {
        assert!(verify_with(TEST_PUB, b"hello update", TEST_SIG).is_ok());
        assert!(verify_with(TEST_PUB, b"hello updatf", TEST_SIG).is_err(), "내용이 바뀜");
        assert!(verify_with(PUBKEY, b"hello update", TEST_SIG).is_err(), "다른 키의 서명");
    }
}
