//! 화면 문구 번역. 문구는 messages/ko.json, messages/en-US.json에 같은 키(중첩 JSON)로 두고 `t("ns.key")`로 쓴다.
//! 값의 `{이름}`은 `t_args`로 채운다. 없는 키는 한국어, 그것도 없으면 키 자체를 돌려준다.
//! 백엔드(접속, 저장소, 파일 전송)의 오류 문구는 번역하지 않고 한국어로 둔다.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

static EN: AtomicBool = AtomicBool::new(false);

fn flatten(prefix: &str, v: &Value, out: &mut HashMap<String, String>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(&key, v, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        _ => {}
    }
}

fn dict(src: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    flatten("", &serde_json::from_str(src).expect("messages JSON"), &mut out);
    out
}

fn ko() -> &'static HashMap<String, String> {
    static D: OnceLock<HashMap<String, String>> = OnceLock::new();
    D.get_or_init(|| dict(include_str!("messages/ko.json")))
}

fn en() -> &'static HashMap<String, String> {
    static D: OnceLock<HashMap<String, String>> = OnceLock::new();
    D.get_or_init(|| dict(include_str!("messages/en-US.json")))
}

/// 설정의 언어 값("system" | "ko" | "en-US")을 적용한다. system이면 OS 언어를 따른다.
pub fn set_lang(pref: &str) {
    let english = match pref {
        "ko" => false,
        "en-US" => true,
        _ => !sys_locale::get_locale().is_some_and(|l| l.to_lowercase().starts_with("ko")),
    };
    EN.store(english, Ordering::Relaxed);
}

/// 지금 화면 언어가 영어인가
pub fn is_english() -> bool {
    EN.load(Ordering::Relaxed)
}

pub fn t(key: &str) -> String {
    let primary = if EN.load(Ordering::Relaxed) { en() } else { ko() };
    primary.get(key).or_else(|| ko().get(key)).cloned().unwrap_or_else(|| key.to_string())
}

pub fn t_args(key: &str, args: &[(&str, &str)]) -> String {
    let mut s = t(key);
    for (name, value) in args {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 두_언어의_키가_같다() {
        let (mut a, mut b): (Vec<_>, Vec<_>) = (ko().keys().cloned().collect(), en().keys().cloned().collect());
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn 두_언어의_자리표시자가_같다() {
        let holes = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split('}').next()).map(str::to_string).collect();
            v.sort();
            v
        };
        for (k, v) in ko() {
            assert_eq!(holes(v), holes(&en()[k]), "{k}");
        }
    }

    #[test]
    fn 값을_채우고_없는_키는_키를_돌려준다() {
        set_lang("ko");
        assert_eq!(t_args("sftp.items", &[("count", "3")]), "3개 항목");
        assert_eq!(t("no.such.key"), "no.such.key");
        set_lang("en-US");
        assert_eq!(t_args("sftp.items", &[("count", "3")]), "3 items");
        set_lang("ko");
    }
}
