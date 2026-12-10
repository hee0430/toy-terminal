//! 오류 로그. 오류가 났을 때만 `logs/toyterm.log`(데이터 폴더 안)에 한 줄씩 덧붙인다.
//! 정상 실행이면 파일도 폴더도 만들지 않는다. 쓰기에 실패해도 앱은 그대로 돈다.
//! 비밀번호·호스트·계정은 넘기지 말 것: 호출하는 쪽이 우리 쪽 오류 문구만 준다.

use std::io::Write;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 512 * 1024;
const FILE: &str = "toyterm.log";

/// 이번 실행에서 머리말을 이미 적었는지 (쓰는 동안 잠가 두 줄이 섞이지 않게 한다)
static HEADER_DONE: Mutex<bool> = Mutex::new(false);

pub fn error(msg: &str) {
    let Ok(mut done) = HEADER_DONE.lock() else { return };
    let _ = write(msg, &mut done);
}

fn write(msg: &str, header_done: &mut bool) -> std::io::Result<()> {
    let dir = crate::paths::data_dir().map_err(std::io::Error::other)?.join("logs");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(FILE);
    if std::fs::metadata(&path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join(format!("{FILE}.old")));
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    if !*header_done {
        writeln!(f, "---- {} 시작: {} ----", timestamp(), header())?;
        *header_done = true;
    }
    writeln!(f, "[{}] {}", timestamp(), msg.replace(['\r', '\n'], " "))
}

fn header() -> String {
    let kind = if crate::update::is_installed() { "설치형" } else { "포터블" };
    format!("버전 {} / {kind} / {}", env!("CARGO_PKG_VERSION"), windows_version())
}

/// `cmd /c ver` 한 줄. 오류가 났을 때 한 번만 부른다.
fn windows_version() -> String {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("cmd")
        .args(["/c", "ver"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Windows".into())
}

/// UTC `YYYY-MM-DD HH:MM:SS`
fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format_utc(secs)
}

fn format_utc(secs: u64) -> String {
    let (days, rem) = (secs / 86400, secs % 86400);
    // 날짜 계산: 1970-01-01부터의 일수를 그레고리력으로 바꾼다
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// 패닉이 나면 메시지·위치·호출 순서를 남기고 기존 훅(기본 출력)도 부른다.
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        error(&format!("패닉: {info}\n{bt}").replace('\n', " | "));
        prev(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 시각을_날짜로_바꾼다() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(format_utc(1_786_000_000 - 1_786_000_000 % 86400 + 3661), "2026-08-06 01:01:01");
    }
}
