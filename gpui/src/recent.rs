//! 새 세션 창의 "최근 접속": 호스트·포트·사용자를 `recent.json`에 최대 10개 남긴다. 비밀번호는 저장하지 않는다.

use serde::{Deserialize, Serialize};

const MAX: usize = 10;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub host: String,
    pub port: u16,
    pub user: String,
}

fn path() -> Result<std::path::PathBuf, String> {
    crate::paths::data_path("recent.json")
}

/// 없거나 깨진 파일은 빈 목록 (편의 기능이라 접속을 막지 않는다)
pub fn load() -> Vec<Entry> {
    path().ok().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// 맨 위에 넣는다. 같은 항목은 하나로 합친다.
fn with_pushed(mut list: Vec<Entry>, e: Entry) -> Vec<Entry> {
    list.retain(|x| *x != e);
    list.insert(0, e);
    list.truncate(MAX);
    list
}

fn save(list: &[Entry]) {
    let Ok(p) = path() else { return };
    if let Ok(json) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(p, json);
    }
}

pub fn push(e: Entry) {
    save(&with_pushed(load(), e));
}

pub fn remove(e: &Entry) -> Vec<Entry> {
    let mut list = load();
    list.retain(|x| x != e);
    save(&list);
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(host: &str) -> Entry {
        Entry { host: host.into(), port: 22, user: String::new() }
    }

    #[test]
    fn 같은_항목은_맨_위로_올라온다() {
        let list = with_pushed(with_pushed(with_pushed(vec![], e("a")), e("b")), e("a"));
        assert_eq!(list, vec![e("a"), e("b")]);
    }

    #[test]
    fn 열_개를_넘으면_오래된_것이_빠진다() {
        let mut list = vec![];
        for i in 0..12 {
            list = with_pushed(list, e(&i.to_string()));
        }
        assert_eq!(list.len(), 10);
        assert_eq!(list[0], e("11"));
        assert!(!list.contains(&e("0")));
    }
}
