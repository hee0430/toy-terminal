//! 업데이트 서명 도구: 설치 파일에 minisign 서명(.sig)을 만들고 검증한다.
//!
//! 형식은 앱(`gpui/src/update.rs`)이 읽는 것과 같다. 키·공개키·서명 파일은 모두 minisign 텍스트를 base64로
//! 한 번 더 감싼 모양이고, 서명은 prehash(ED)다. 앱은 `allow_legacy=false`로 검증하므로 prehash가 아니면 거절된다.
//!
//!   signer sign <파일>                          환경변수 TOYTERM_SIGNING_KEY_PATH, TOYTERM_SIGNING_KEY_PASSWORD
//!   signer verify <파일> <.sig> <공개키 파일>

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::process::ExitCode;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use minisign::{SecretKey, SecretKeyBox};

/// 틀린 암호일 때 이 문구를 출력한다. publish.ps1이 이 문구로 "다시 입력"을 판단한다.
const WRONG_PASSWORD: &str = "Wrong password";

fn unwrap_b64(b64: &str) -> Result<String, String> {
    let bytes = STANDARD.decode(b64.trim()).map_err(|e| format!("base64 형식이 아닙니다: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("텍스트가 아닙니다: {e}"))
}

/// 감싼 비밀 키 파일 내용을 풀고 암호로 연다.
fn load_secret_key(wrapped: &str, password: &str) -> Result<SecretKey, String> {
    let text = unwrap_b64(wrapped).map_err(|e| format!("키 파일 형식 오류: {e}"))?;
    let parse = || SecretKeyBox::from_string(&text).map_err(|e| format!("키 파일 형식 오류: {e}"));
    if let Ok(sk) = parse()?.into_secret_key(Some(password.to_string())) {
        return Ok(sk);
    }
    // 암호 없이 만든 키는 빈 암호로도 열린다.
    if password.is_empty() {
        if let Ok(sk) = parse()?.into_unencrypted_secret_key() {
            return Ok(sk);
        }
    }
    Err(WRONG_PASSWORD.to_string())
}

/// 데이터에 서명하고 base64로 감싼 .sig 내용을 돌려준다. trusted comment는 `timestamp:<초>\tfile:<이름>`.
fn sign_bytes(sk: &SecretKey, data: &[u8], file_name: &str, timestamp: u64) -> Result<String, String> {
    if sk.algorithm() != minisign::KeyAlgorithm::Ed25519 {
        return Err("Ed25519 키만 지원합니다 (앱의 서명 검증이 Ed25519 prehash만 받습니다)".to_string());
    }
    let trusted = format!("timestamp:{timestamp}\tfile:{file_name}");
    let sig = minisign::sign(None, sk, Cursor::new(data), Some(&trusted), Some("signature from toyterm secret key"))
        .map_err(|e| format!("서명하지 못했습니다: {e}"))?;
    Ok(STANDARD.encode(sig.into_string()))
}

/// 앱(update.rs)과 같은 조건(prehash만 허용)으로 검증한다.
fn verify_bytes(pubkey_b64: &str, data: &[u8], sig_b64: &str) -> Result<(), String> {
    let key = minisign_verify::PublicKey::decode(&unwrap_b64(pubkey_b64)?).map_err(|e| format!("공개 키 오류: {e}"))?;
    let sig = minisign_verify::Signature::decode(&unwrap_b64(sig_b64)?).map_err(|e| format!("서명 오류: {e}"))?;
    key.verify(data, &sig, false).map_err(|e| format!("서명이 맞지 않습니다: {e}"))
}

fn read(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{path}을(를) 읽을 수 없습니다: {e}"))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["sign", file] => {
            let key_path = std::env::var("TOYTERM_SIGNING_KEY_PATH").map_err(|_| "환경변수 TOYTERM_SIGNING_KEY_PATH가 없습니다".to_string())?;
            let password = std::env::var("TOYTERM_SIGNING_KEY_PASSWORD").unwrap_or_default();
            let sk = load_secret_key(&read(&key_path)?, &password)?;
            let data = fs::read(file).map_err(|e| format!("{file}을(를) 읽을 수 없습니다: {e}"))?;
            let name = Path::new(file).file_name().and_then(|n| n.to_str()).unwrap_or("file");
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
            let out = format!("{file}.sig");
            fs::write(&out, sign_bytes(&sk, &data, name, now)?).map_err(|e| format!("{out}을(를) 쓸 수 없습니다: {e}"))?;
            println!("서명 파일: {out}");
            Ok(())
        }
        ["verify", file, sig, pubkey] => {
            let data = fs::read(file).map_err(|e| format!("{file}을(를) 읽을 수 없습니다: {e}"))?;
            verify_bytes(&read(pubkey)?, &data, &read(sig)?)?;
            println!("서명이 맞습니다");
            Ok(())
        }
        _ => Err("사용법: signer sign <파일> | signer verify <파일> <.sig> <공개키 파일>".to_string()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minisign::{KeyAlgorithm, KeyPair};

    /// 임시 키쌍(암호 있음)을 앱이 읽는 감싼 형식으로 만든다.
    fn wrapped_pair(password: Option<&str>) -> (String, String) {
        let kp = match password {
            Some(p) => KeyPair::generate_encrypted_keypair(KeyAlgorithm::Ed25519, Some(p.to_string())).unwrap(),
            None => KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap(),
        };
        let sk = STANDARD.encode(kp.sk.to_box(None).unwrap().into_string());
        let pk = STANDARD.encode(kp.pk.to_box().unwrap().into_string());
        (sk, pk)
    }

    #[test]
    fn 서명은_앱과_같은_조건으로_검증된다() {
        let (sk_b64, pk_b64) = wrapped_pair(Some("pw"));
        let sk = load_secret_key(&sk_b64, "pw").unwrap();
        let sig = sign_bytes(&sk, b"installer bytes", "setup.exe", 1_700_000_000).unwrap();
        verify_bytes(&pk_b64, b"installer bytes", &sig).unwrap();
        assert!(verify_bytes(&pk_b64, b"installer bytez", &sig).is_err(), "내용이 바뀌면 실패");
    }

    #[test]
    fn 서명은_prehash이고_감싼_형식이며_trusted_comment가_맞다() {
        let (sk_b64, _) = wrapped_pair(Some("pw"));
        let sk = load_secret_key(&sk_b64, "pw").unwrap();
        let sig = sign_bytes(&sk, b"x", "a.exe", 42).unwrap();
        let text = unwrap_b64(&sig).unwrap();
        let sb = minisign::SignatureBox::from_string(&text).unwrap();
        assert!(sb.is_prehashed(), "앱은 allow_legacy=false라 prehash가 아니면 거절한다");
        assert_eq!(sb.trusted_comment().unwrap(), "timestamp:42\tfile:a.exe");
    }

    #[test]
    fn 틀린_암호는_wrong_password() {
        let (sk_b64, _) = wrapped_pair(Some("pw"));
        assert_eq!(load_secret_key(&sk_b64, "nope").err().as_deref(), Some(WRONG_PASSWORD));
    }

    #[test]
    fn 암호_없는_키는_빈_암호로_열린다() {
        let (sk_b64, pk_b64) = wrapped_pair(None);
        let sk = load_secret_key(&sk_b64, "").unwrap();
        let sig = sign_bytes(&sk, b"d", "f", 1).unwrap();
        verify_bytes(&pk_b64, b"d", &sig).unwrap();
    }

    #[test]
    fn 다른_키의_서명은_실패한다() {
        let (sk_b64, _) = wrapped_pair(None);
        let (_, other_pk) = wrapped_pair(None);
        let sig = sign_bytes(&load_secret_key(&sk_b64, "").unwrap(), b"d", "f", 1).unwrap();
        assert!(verify_bytes(&other_pk, b"d", &sig).is_err());
    }

    #[test]
    fn 깨진_키_파일은_형식_오류() {
        let e = load_secret_key("%%%", "").err().unwrap();
        assert!(e.starts_with("키 파일 형식 오류"), "{e}");
    }
}
