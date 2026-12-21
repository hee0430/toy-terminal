//! 새 세션에 줄 최신 환경변수.
//! 셸은 앱 프로세스 환경을 상속하는데, 그러면 앱을 켠 뒤 바꾼 환경변수가 새 세션에 안 들어온다.
//! 그래서 Windows가 레지스트리 기준으로 만들어 주는 환경(시스템+사용자 합침, `%..%` 확장 끝)을 받아 쓴다.

use std::collections::HashMap;

/// 최신 환경변수. 얻지 못하면 빈 맵(= 앱 환경 상속).
#[cfg(windows)]
pub fn current() -> HashMap<String, String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return HashMap::new();
        }
        let mut block = std::ptr::null_mut();
        let made = CreateEnvironmentBlock(&mut block, Some(token), false);
        let _ = CloseHandle(token);
        if made.is_err() || block.is_null() {
            return HashMap::new();
        }
        let mut units = Vec::new();
        let mut p = block as *const u16;
        // 블록은 "이름=값\0" 이 이어지고 빈 문자열(\0\0)로 끝난다
        while *p != 0 || units.last() != Some(&0) {
            units.push(*p);
            p = p.add(1);
        }
        let _ = DestroyEnvironmentBlock(block);
        parse(&units)
    }
}

#[cfg(not(windows))]
pub fn current() -> HashMap<String, String> {
    HashMap::new()
}

/// `이름=값\0이름=값\0` 형태의 UTF-16 조각을 맵으로. `=C:=C:\` 같은 이름이 `=`로 시작하는 항목은 건너뛴다.
#[cfg(any(windows, test))]
fn parse(units: &[u16]) -> HashMap<String, String> {
    units
        .split(|&u| u == 0)
        .filter_map(|s| {
            let s = String::from_utf16_lossy(s);
            if s.starts_with('=') {
                return None;
            }
            let i = s.get(1..)?.find('=')? + 1;
            Some((s[..i].to_string(), s[i + 1..].to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_splits_name_and_value() {
        let units: Vec<u16> = "A=1\0Path=x=y;z\0=C:=C:\\\0".encode_utf16().collect();
        let m = parse(&units);
        assert_eq!(m.get("A").map(String::as_str), Some("1"));
        assert_eq!(m.get("Path").map(String::as_str), Some("x=y;z"));
        assert_eq!(m.len(), 2);
    }

    /// 앱을 켠 뒤 바뀐 사용자 변수가 들어오는지 (임시 변수를 만들고 지운다)
    #[cfg(windows)]
    #[test]
    fn sees_user_variable_set_after_process_start() {
        let name = "TOYTERM_FRESHENV_PROBE";
        let ps = |cmd: String| {
            std::process::Command::new("powershell").args(["-NoProfile", "-Command", &cmd]).status().unwrap()
        };
        assert!(ps(format!("[Environment]::SetEnvironmentVariable('{name}','fresh','User')")).success());
        let got = current();
        let _ = ps(format!("[Environment]::SetEnvironmentVariable('{name}',$null,'User')"));
        assert_eq!(got.get(name).map(String::as_str), Some("fresh"));
        assert!(std::env::var_os(name).is_none());
        assert!(got.get("Path").is_some_and(|p| p.to_lowercase().contains("system32") && !p.contains('%')));
    }
}
