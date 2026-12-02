//! 키워드 강조: 터미널 출력의 단어(ERROR 등)에 색을 입힌다. 설정 모델과 한 줄에서 단어를 찾는 순수 함수.
//! 기존 앱(src/highlight.ts)의 동작을 그대로 따른다.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_WORDS: usize = 50;
pub const MAX_WORD_LENGTH: usize = 100;
const MAX_PER_LINE: usize = 20;

/// 강조할 단어. 색은 "#rrggbb"이고 빈 문자열이면 칠하지 않는다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HighlightWord {
    pub text: String,
    pub color: String,
    pub bg: String,
    pub case_sensitive: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Highlight {
    pub enabled: bool,
    pub words: Vec<HighlightWord>,
}

fn word(text: &str, bg: &str) -> HighlightWord {
    HighlightWord { text: text.into(), color: "#ffffff".into(), bg: bg.into(), case_sensitive: true }
}

impl Default for Highlight {
    fn default() -> Self {
        Highlight {
            enabled: true,
            words: vec![word("ERROR", "#c62828"), word("FAIL", "#c62828"), word("WARN", "#b26a00"), word("SUCCESS", "#2e7d32")],
        }
    }
}

/// "#RRGGBB", "RRGGBB", "#RGB"를 소문자 "#rrggbb"로 바꾼다. 형식이 틀리면 None.
pub fn normalize_hex(v: &str) -> Option<String> {
    let s = v.trim().trim_start_matches('#');
    if !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        3 => Some(format!("#{}", s.chars().flat_map(|c| [c, c]).collect::<String>().to_lowercase())),
        6 => Some(format!("#{}", s.to_lowercase())),
        _ => None,
    }
}

/// 파일에서 읽은 값을 믿지 않고 항목별로 검사한다. 단어 목록이 없으면 기본 목록.
pub fn sanitize(raw: Option<&Value>) -> Highlight {
    let mut out = Highlight::default();
    let Some(obj) = raw.and_then(Value::as_object) else { return out };
    out.enabled = obj.get("enabled") != Some(&Value::Bool(false));
    let Some(words) = obj.get("words").and_then(Value::as_array) else { return out };
    out.words.clear();
    for w in words {
        if out.words.len() >= MAX_WORDS {
            break;
        }
        let Some(w) = w.as_object() else { continue };
        let text = w.get("text").and_then(Value::as_str).unwrap_or("");
        if text.is_empty() || text.chars().count() > MAX_WORD_LENGTH {
            continue;
        }
        let hex = |k: &str| w.get(k).and_then(Value::as_str).and_then(normalize_hex).unwrap_or_default();
        let (color, bg) = (hex("color"), hex("bg"));
        let color = if color.is_empty() && bg.is_empty() { "#ffffff".to_string() } else { color };
        out.words.push(HighlightWord { text: text.into(), color, bg, case_sensitive: w.get("caseSensitive") != Some(&Value::Bool(false)) });
    }
    out
}

#[derive(Debug, PartialEq)]
pub struct Match<'a> {
    /// 글자 번호 (바이트가 아님)
    pub start: usize,
    pub len: usize,
    pub word: &'a HighlightWord,
}

/// 한 줄에서 단어가 나온 곳을 찾는다. 겹치면 앞에 있는 것, 같은 자리면 더 긴 것이 이긴다.
pub fn find_matches<'a>(text: &str, words: &'a [HighlightWord]) -> Vec<Match<'a>> {
    let chars: Vec<char> = text.chars().collect();
    // 소문자로 바꿨을 때 글자 수가 달라지는 글자가 있으면 대소문자 무시 단어는 건너뛴다
    let lower: Option<Vec<char>> = chars
        .iter()
        .map(|c| {
            let mut l = c.to_lowercase();
            match (l.next(), l.next()) {
                (Some(x), None) => Some(x),
                _ => None,
            }
        })
        .collect();

    let mut found: Vec<Match> = Vec::new();
    for w in words {
        if w.text.is_empty() {
            continue;
        }
        let needle: Vec<char> = if w.case_sensitive {
            w.text.chars().collect()
        } else {
            w.text.chars().flat_map(|c| c.to_lowercase()).collect()
        };
        let hay: &[char] = if w.case_sensitive {
            &chars
        } else {
            match &lower {
                Some(l) => l,
                None => continue,
            }
        };
        if needle.is_empty() || hay.len() < needle.len() {
            continue;
        }
        let mut i = 0;
        while i + needle.len() <= hay.len() && found.len() < MAX_PER_LINE * 4 {
            if hay[i..i + needle.len()] == needle[..] {
                found.push(Match { start: i, len: needle.len(), word: w });
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }
    found.sort_by(|a, b| a.start.cmp(&b.start).then(b.len.cmp(&a.len)));
    let mut out = Vec::new();
    let mut end = 0;
    for m in found {
        if m.start < end {
            continue;
        }
        end = m.start + m.len;
        out.push(m);
        if out.len() >= MAX_PER_LINE {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn w(text: &str, case_sensitive: bool) -> HighlightWord {
        HighlightWord { text: text.into(), color: "#ffffff".into(), bg: "#c62828".into(), case_sensitive }
    }

    #[test]
    fn 대소문자_구분_여부에_따라_찾는다() {
        let text = "Error error ERROR";
        let ws = [w("ERROR", true)];
        assert_eq!(find_matches(text, &ws).iter().map(|m| m.start).collect::<Vec<_>>(), [12]);
        let ws = [w("error", false)];
        assert_eq!(find_matches(text, &ws).iter().map(|m| m.start).collect::<Vec<_>>(), [0, 6, 12]);
    }

    #[test]
    fn 겹치면_앞에_있는_것_같은_자리면_긴_단어가_이긴다() {
        let ws = [w("FAIL", true), w("FAILED", true), w("ILE", true)];
        let m = find_matches("FAILED", &ws);
        assert_eq!(m.iter().map(|x| x.word.text.as_str()).collect::<Vec<_>>(), ["FAILED"]);
    }

    #[test]
    fn 한_줄에서_찾는_개수에_상한이_있다() {
        let ws = [w("E", true)];
        assert!(find_matches(&"E ".repeat(500), &ws).len() <= 20);
    }

    #[test]
    fn 글자_번호는_한글에서도_글자_단위다() {
        let ws = [w("오류", true)];
        let m = find_matches("가나 오류 발생", &ws);
        assert_eq!((m[0].start, m[0].len), (3, 2));
    }

    #[test]
    fn 단어_목록이_없으면_기본_목록_있으면_잘못된_항목만_버린다() {
        assert_eq!(sanitize(None), Highlight::default());
        let s = sanitize(Some(&json!({
            "enabled": false,
            "words": [{"text":"ok","color":"#abc","bg":"zzz"}, {"text":""}, {"text":"x".repeat(MAX_WORD_LENGTH + 1)}, null, "str"]
        })));
        assert!(!s.enabled);
        assert_eq!(s.words, vec![HighlightWord { text: "ok".into(), color: "#aabbcc".into(), bg: "".into(), case_sensitive: true }]);
    }

    #[test]
    fn 단어_개수에_상한이_있다() {
        let words: Vec<_> = (0..MAX_WORDS + 10).map(|i| json!({"text": format!("w{i}"), "color": "#fff"})).collect();
        assert_eq!(sanitize(Some(&json!({ "words": words }))).words.len(), MAX_WORDS);
    }

    #[test]
    fn 색_정규화() {
        assert_eq!(normalize_hex("#ABC").as_deref(), Some("#aabbcc"));
        assert_eq!(normalize_hex("A1B2C3").as_deref(), Some("#a1b2c3"));
        assert_eq!(normalize_hex("#12"), None);
        assert_eq!(normalize_hex("zzzzzz"), None);
    }
}
