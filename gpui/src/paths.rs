//! 앱 데이터(profiles.json, settings.json, secrets.json, known_hosts.json)를 두는 곳.
//! 기존 앱과 같은 규칙: 실행 파일과 같은 폴더(portable). 개발 중에는 환경변수 `TOYTERM_DATA`로
//! 기존 앱의 데이터 폴더를 가리켜 같은 파일을 읽을 수 있다.

use std::path::PathBuf;

pub fn data_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("TOYTERM_DATA").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let exe = std::env::current_exe().map_err(|e| format!("실행 파일 위치를 알 수 없습니다: {e}"))?;
    exe.parent().map(PathBuf::from).ok_or_else(|| "데이터 폴더를 알 수 없습니다".to_string())
}

pub fn data_path(name: &str) -> Result<PathBuf, String> {
    Ok(data_dir()?.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 파일_이름이_경로에_붙는다() {
        let p = data_path("settings.json").unwrap();
        assert_eq!(p.file_name().unwrap(), "settings.json");
    }
}
