//! 저장한 비밀번호(SSH 비밀번호, 키 암호). 사용자가 입력하는 마스터 비밀번호로 암호화하고, 마스터 비밀번호 자체는 어디에도 저장하지 않는다.
//! 기존 앱(src-tauri/src/secrets.rs)과 같은 파일 형식이라 secrets.json을 그대로 읽는다.
//!
//! - 키: 마스터 비밀번호 + 무작위 salt → Argon2id → 32바이트. 키도 디스크에 쓰지 않고, 잠금을 푼 뒤 앱이 켜져 있는 동안 메모리에만 둔다.
//! - 암호화: AES-256-GCM, 항목마다 무작위 nonce. 항목 id(프로필 id)를 추가 인증 데이터로 묶어서 항목끼리 바꿔치기할 수 없다.
//! - 마스터 비밀번호가 맞는지는 고정 문구를 암호화해 둔 검증값으로 확인한다.
//! - 마스터 비밀번호를 잊으면 복구할 수 없다. 그때는 전체 삭제(`reset`) 후 새로 정한다.

use std::collections::BTreeMap;
use std::path::PathBuf;

use aes_gcm::aead::{Aead, Generate, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const VERIFY_PLAIN: &[u8] = b"toyterm-vault-ok";
/// 검증값의 추가 인증 데이터. 프로필 id와 겹치지 않는 값
const VERIFY_AAD: &str = "\u{0}verify";
pub const MIN_MASTER_LEN: usize = 8;
const WRONG_MASTER: &str = "마스터 비밀번호가 틀렸습니다";
const BROKEN: &str = "저장된 비밀번호 파일이 손상되었습니다";
const LOCKED: &str = "잠겨 있습니다. 마스터 비밀번호를 먼저 입력하세요";
const NO_MASTER: &str = "마스터 비밀번호가 아직 없습니다";

type Key = Zeroizing<[u8; 32]>;

#[derive(Serialize, Deserialize, Clone)]
pub struct Sealed {
    nonce: String,
    ct: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Vault {
    version: u32,
    salt: String,
    verifier: Sealed,
    entries: BTreeMap<String, Sealed>,
}

fn derive(master: &str, salt: &[u8]) -> Result<Key, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::default().hash_password_into(master.as_bytes(), salt, &mut *key).map_err(|e| format!("키를 만들 수 없습니다: {e}"))?;
    Ok(key)
}

fn seal(key: &Key, aad: &str, plain: &[u8]) -> Result<Sealed, String> {
    let cipher = Aes256Gcm::new_from_slice(&key[..]).map_err(|e| e.to_string())?;
    let nonce = Nonce::generate();
    let ct = cipher.encrypt(&nonce, Payload { msg: plain, aad: aad.as_bytes() }).map_err(|_| "암호화하지 못했습니다".to_string())?;
    Ok(Sealed { nonce: B64.encode(nonce.as_slice()), ct: B64.encode(ct) })
}

fn open(key: &Key, aad: &str, s: &Sealed) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(&key[..]).map_err(|e| e.to_string())?;
    let nonce_bytes = B64.decode(&s.nonce).map_err(|_| BROKEN.to_string())?;
    let nonce = Nonce::try_from(&nonce_bytes[..]).map_err(|_| BROKEN.to_string())?;
    let ct = B64.decode(&s.ct).map_err(|_| BROKEN.to_string())?;
    cipher.decrypt(&nonce, Payload { msg: &ct, aad: aad.as_bytes() }).map_err(|_| WRONG_MASTER.to_string())
}

fn check_master(master: &str) -> Result<(), String> {
    if master.chars().count() < MIN_MASTER_LEN {
        return Err(format!("마스터 비밀번호는 {MIN_MASTER_LEN}자 이상이어야 합니다"));
    }
    Ok(())
}

impl Vault {
    fn create(master: &str) -> Result<(Vault, Key), String> {
        check_master(master)?;
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).map_err(|e| format!("난수를 만들 수 없습니다: {e}"))?;
        let key = derive(master, &salt)?;
        let verifier = seal(&key, VERIFY_AAD, VERIFY_PLAIN)?;
        Ok((Vault { version: 1, salt: B64.encode(salt), verifier, entries: BTreeMap::new() }, key))
    }

    fn unlock(&self, master: &str) -> Result<Key, String> {
        let salt = B64.decode(&self.salt).map_err(|_| BROKEN.to_string())?;
        let key = derive(master, &salt)?;
        match open(&key, VERIFY_AAD, &self.verifier) {
            Ok(p) if p == VERIFY_PLAIN => Ok(key),
            _ => Err(WRONG_MASTER.to_string()),
        }
    }

    /// 새 마스터 비밀번호로 모든 항목을 다시 암호화한다. 새 salt를 쓴다.
    fn rekey(&self, old: &str, new: &str) -> Result<(Vault, Key), String> {
        let old_key = self.unlock(old)?;
        let (mut fresh, new_key) = Vault::create(new)?;
        for (id, s) in &self.entries {
            let plain = Zeroizing::new(open(&old_key, id, s)?);
            fresh.entries.insert(id.clone(), seal(&new_key, id, &plain)?);
        }
        Ok((fresh, new_key))
    }
}

// ---------- 파일과 상태 ----------

/// secrets.json (profiles.json과 같은 폴더)
fn path() -> Result<PathBuf, String> {
    crate::paths::data_path("secrets.json")
}

fn load() -> Result<Option<Vault>, String> {
    match std::fs::read_to_string(path()?) {
        Ok(s) => serde_json::from_str(&s).map(Some).map_err(|_| BROKEN.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn store(v: &Vault) -> Result<(), String> {
    let p = path()?;
    let tmp = p.with_extension("json.tmp");
    let werr = |e: std::io::Error| format!("비밀번호를 저장할 수 없습니다 ({}): {e}", p.display());
    let json = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(werr)?;
    std::fs::rename(&tmp, &p).map_err(werr)
}

/// 잠금을 푼 키를 메모리에만 들고 있는 저장소 핸들
#[derive(Default)]
pub struct Secrets {
    key: Option<Key>,
}

impl Secrets {
    pub fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    /// 마스터 비밀번호가 이미 정해져 있는가
    pub fn exists(&self) -> Result<bool, String> {
        Ok(load()?.is_some())
    }

    /// 비밀번호가 저장된 프로필 id (잠겨 있어도 알 수 있다)
    pub fn ids(&self) -> Vec<String> {
        load().ok().flatten().map(|v| v.entries.keys().cloned().collect()).unwrap_or_default()
    }

    /// 처음 마스터 비밀번호를 정한다. 이미 있으면 거부한다.
    pub fn setup(&mut self, master: &str) -> Result<(), String> {
        if load()?.is_some() {
            return Err("마스터 비밀번호가 이미 있습니다".into());
        }
        let (vault, key) = Vault::create(master)?;
        store(&vault)?;
        self.key = Some(key);
        Ok(())
    }

    pub fn unlock(&mut self, master: &str) -> Result<(), String> {
        let vault = load()?.ok_or(NO_MASTER)?;
        self.key = Some(vault.unlock(master)?);
        Ok(())
    }

    pub fn save(&self, id: &str, secret: &str) -> Result<(), String> {
        let key = self.key.as_ref().ok_or(LOCKED)?;
        let mut vault = load()?.ok_or(NO_MASTER)?;
        vault.entries.insert(id.to_string(), seal(key, id, secret.as_bytes())?);
        store(&vault)
    }

    pub fn get(&self, id: &str) -> Result<Option<String>, String> {
        let key = self.key.as_ref().ok_or(LOCKED)?;
        let Some(vault) = load()? else { return Ok(None) };
        let Some(s) = vault.entries.get(id) else { return Ok(None) };
        let plain = Zeroizing::new(open(key, id, s)?);
        String::from_utf8(plain.to_vec()).map(Some).map_err(|_| BROKEN.to_string())
    }

    /// 항목 하나를 지운다. 지우는 데는 마스터 비밀번호가 필요 없다.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let Some(mut vault) = load()? else { return Ok(()) };
        if vault.entries.remove(id).is_some() {
            store(&vault)?;
        }
        Ok(())
    }

    pub fn change_master(&mut self, old: &str, new: &str) -> Result<(), String> {
        let vault = load()?.ok_or(NO_MASTER)?;
        let (fresh, key) = vault.rekey(old, new)?;
        store(&fresh)?;
        self.key = Some(key);
        Ok(())
    }

    /// 마스터 비밀번호를 잊었을 때: 저장된 비밀번호와 마스터 비밀번호를 모두 지운다. 되돌릴 수 없다.
    pub fn reset(&mut self) -> Result<(), String> {
        match std::fs::remove_file(path()?) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        self.key = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault_with(master: &str, items: &[(&str, &str)]) -> (Vault, Key) {
        let (mut v, key) = Vault::create(master).unwrap();
        for (id, secret) in items {
            v.entries.insert((*id).into(), seal(&key, id, secret.as_bytes()).unwrap());
        }
        (v, key)
    }

    #[test]
    fn right_master_opens_wrong_master_is_rejected() {
        let (v, key) = vault_with("correct horse", &[("a", "pw-a")]);
        let again = v.unlock("correct horse").unwrap();
        assert_eq!(open(&again, "a", &v.entries["a"]).unwrap(), b"pw-a");
        assert_eq!(v.unlock("wrong horse!").err().unwrap(), WRONG_MASTER);
        assert_eq!(key[..], again[..]);
    }

    #[test]
    fn short_master_is_refused() {
        assert!(Vault::create("short").is_err());
    }

    #[test]
    fn entry_cannot_be_moved_to_another_id() {
        let (v, key) = vault_with("correct horse", &[("a", "pw-a")]);
        assert!(open(&key, "b", &v.entries["a"]).is_err());
    }

    #[test]
    fn secrets_are_not_stored_in_plain_text() {
        let (v, _) = vault_with("correct horse", &[("a", "very-secret-pw")]);
        let json = serde_json::to_string(&v).unwrap();
        assert!(!json.contains("very-secret-pw"));
        assert!(!json.contains("correct horse"));
    }

    #[test]
    fn changing_master_keeps_entries_and_drops_the_old_master() {
        let (v, _) = vault_with("old master pw", &[("a", "pw-a"), ("b", "pw-b")]);
        let (fresh, key) = v.rekey("old master pw", "new master pw").unwrap();
        assert_eq!(open(&key, "b", &fresh.entries["b"]).unwrap(), b"pw-b");
        assert!(fresh.unlock("old master pw").is_err());
        assert!(fresh.unlock("new master pw").is_ok());
        assert!(v.rekey("not the master", "new master pw").is_err());
    }

    /// 파일을 거치는 전체 흐름 (설정 → 저장 → 잠금 → 다시 풀기 → 읽기 → 삭제 → 초기화). 환경변수를 쓰므로 한 테스트에서만 한다.
    #[test]
    fn file_roundtrip_with_secrets_handle() {
        let dir = std::env::temp_dir().join("toyterm-gpui-secrets-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: 이 파일에서 TOYTERM_DATA를 바꾸는 테스트는 이것뿐이다
        unsafe { std::env::set_var("TOYTERM_DATA", &dir) };

        let mut s = Secrets::default();
        assert!(!s.exists().unwrap());
        s.setup("correct horse").unwrap();
        assert!(s.setup("another one!").is_err());
        s.save("p1", "서버 비밀번호").unwrap();
        assert_eq!(s.ids(), ["p1"]);

        let mut again = Secrets::default();
        assert_eq!(again.get("p1").unwrap_err(), LOCKED);
        assert_eq!(again.unlock("wrong horse!").unwrap_err(), WRONG_MASTER);
        again.unlock("correct horse").unwrap();
        assert_eq!(again.get("p1").unwrap().as_deref(), Some("서버 비밀번호"));
        assert_eq!(again.get("없음").unwrap(), None);

        again.delete("p1").unwrap();
        assert!(again.ids().is_empty());
        again.reset().unwrap();
        assert!(!again.exists().unwrap());
        assert!(!again.is_unlocked());
    }
}
