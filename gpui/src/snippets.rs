//! 명령 스니펫: 이름을 붙여 저장해 두고 터미널에 입력하는 명령 목록 (snippets.json).
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    /// 여러 줄일 수 있다
    pub command: String,
}

fn path() -> Result<std::path::PathBuf, String> {
    crate::paths::data_path("snippets.json")
}

fn parse(s: &str) -> Result<Vec<Snippet>, String> {
    serde_json::from_str(s).map_err(|e| format!("snippets.json 형식이 올바르지 않습니다: {e}"))
}

/// 파일이 없으면 빈 목록. 깨진 파일은 오류로 돌려준다 (조용히 덮어쓰면 목록을 잃는다).
pub fn load() -> Result<Vec<Snippet>, String> {
    match std::fs::read_to_string(path()?) {
        Ok(s) => parse(&s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("snippets.json을 읽을 수 없습니다: {e}")),
    }
}

pub fn save(list: &[Snippet]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    let p = path()?;
    let tmp = p.with_extension("json.tmp");
    let werr = |e: std::io::Error| format!("스니펫을 저장할 수 없습니다 ({}): {e}", p.display());
    std::fs::write(&tmp, json).map_err(werr)?;
    std::fs::rename(&tmp, &p).map_err(werr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 여러_줄_명령이_저장_형식을_거쳐_그대로_돌아온다() {
        let list = vec![Snippet { name: "디스크".into(), command: "df -h | awk '{\n  print $1\n}'".into() }];
        let json = serde_json::to_string_pretty(&list).unwrap();
        assert_eq!(parse(&json).unwrap(), list);
    }

    #[test]
    fn 빈_목록은_빈_배열이다() {
        assert_eq!(parse("[]").unwrap(), Vec::new());
    }

    #[test]
    fn 깨진_파일은_오류다() {
        assert!(parse("{").is_err());
        assert!(parse(r#"[{"name": "a"}]"#).is_err());
    }
}
