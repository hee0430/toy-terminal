//! SSH 호스트 키 지문 확인. 처음 보는 서버는 사용자에게 묻고, 저장된 지문과 달라지면 경고한다.
//! 저장 위치는 known_hosts.json (`호스트:포트` → `SHA256:...`).

use std::collections::BTreeMap;
use std::path::Path;

use crate::ssh::{HostKeyAnswer, Ui, UiMsg};

#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// 저장된 지문과 같다
    Known,
    /// 처음 보는 서버
    New,
    /// 저장된 지문과 다르다 (값은 저장돼 있던 지문)
    Changed(String),
}

pub type Hosts = BTreeMap<String, String>;

pub fn judge(hosts: &Hosts, host_id: &str, fingerprint: &str) -> Verdict {
    match hosts.get(host_id) {
        None => Verdict::New,
        Some(saved) if saved == fingerprint => Verdict::Known,
        Some(saved) => Verdict::Changed(saved.clone()),
    }
}

/// 파일이 없으면 빈 목록. 깨진 파일은 오류로 돌려준다 (조용히 비우면 지문 검증이 사라지기 때문).
pub fn load_from(path: &Path) -> Result<Hosts, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("known_hosts.json 형식이 올바르지 않습니다: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Hosts::new()),
        Err(e) => Err(format!("known_hosts.json을 읽을 수 없습니다: {e}")),
    }
}

pub fn save_to(path: &Path, hosts: &Hosts) -> Result<(), String> {
    let json = serde_json::to_string_pretty(hosts).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    let werr = |e: std::io::Error| format!("지문을 저장할 수 없습니다 ({}): {e}", path.display());
    std::fs::write(&tmp, json).map_err(werr)?;
    std::fs::rename(&tmp, path).map_err(werr)
}

fn default_path() -> Result<std::path::PathBuf, String> {
    crate::paths::data_path("known_hosts.json")
}

pub fn remember(host_id: &str, fingerprint: &str) -> Result<(), String> {
    let path = default_path()?;
    let mut hosts = load_from(&path)?;
    hosts.insert(host_id.to_string(), fingerprint.to_string());
    save_to(&path, &hosts)
}

/// 접속 도중 호스트 키를 판단한다. true면 접속을 계속한다.
/// 처음이거나 달라졌으면 터미널 화면에서 물어본다: y(신뢰하고 저장) / o(이번만) / 그 밖(취소).
pub async fn verify(ui: &Ui, host: &str, port: u16, algorithm: String, fingerprint: String) -> Result<bool, String> {
    let host_id = format!("{host}:{port}");
    let old = match judge(&load_from(&default_path()?)?, &host_id, &fingerprint) {
        Verdict::Known => return Ok(true),
        Verdict::New => None,
        Verdict::Changed(old) => Some(old),
    };

    let (tx, rx) = tokio::sync::oneshot::channel();
    if ui.send(UiMsg::HostKey { host_id: host_id.clone(), algorithm, fingerprint: fingerprint.clone(), old, reply: tx }).is_err() {
        return Ok(false);
    }
    match rx.await.unwrap_or(HostKeyAnswer::Cancel) {
        HostKeyAnswer::Trust => {
            remember(&host_id, &fingerprint)?;
            Ok(true)
        }
        HostKeyAnswer::Once => Ok(true),
        HostKeyAnswer::Cancel => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() -> Hosts {
        Hosts::from([("a.example:22".to_string(), "SHA256:aaa".to_string())])
    }

    #[test]
    fn judge_cases() {
        assert_eq!(judge(&hosts(), "a.example:22", "SHA256:aaa"), Verdict::Known);
        assert_eq!(judge(&hosts(), "b.example:22", "SHA256:aaa"), Verdict::New);
        assert_eq!(judge(&hosts(), "a.example:22", "SHA256:bbb"), Verdict::Changed("SHA256:aaa".into()));
        // 포트가 다르면 다른 서버로 본다
        assert_eq!(judge(&hosts(), "a.example:2222", "SHA256:aaa"), Verdict::New);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join("toyterm-gpui-hostkeys-test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("known_hosts.json");
        let _ = std::fs::remove_file(&p);
        assert!(load_from(&p).unwrap().is_empty()); // 파일 없음 = 빈 목록
        save_to(&p, &hosts()).unwrap();
        assert_eq!(load_from(&p).unwrap(), hosts());
    }

    #[test]
    fn broken_file_is_an_error_not_empty() {
        let dir = std::env::temp_dir().join("toyterm-gpui-hostkeys-test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("broken.json");
        std::fs::write(&p, "{not json").unwrap();
        assert!(load_from(&p).unwrap_err().contains("올바르지 않습니다"));
    }
}
