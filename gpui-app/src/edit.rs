//! SFTP 파일 편집: 임시 폴더에 내려받아 편집기로 열고, 저장하면 서버에 올릴지 묻고 올린다.
//! 기존 앱(src-tauri/src/edit.rs)에서 Tauri 의존을 걷어낸 것이다.
//! 임시 파일은 `%TEMP%\toyterm-gpui-edit\<탭 키>\<난수>\<파일 이름>`에 두고, 탭을 닫거나 앱을 시작할 때 지운다.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::sftp;

pub const MAX_EDIT_BYTES: u64 = 5 * 1024 * 1024;
const POLL: Duration = Duration::from_secs(1);

/// 편집 감시가 화면에 보내는 메시지
pub enum EditEvent {
    /// 저장이 끝난 파일을 올릴지 묻는다. conflict는 내려받은 뒤 서버 파일이 바뀌었다는 뜻이다.
    Confirm { name: String, conflict: bool, reply: oneshot::Sender<bool> },
    /// 올린 결과 (실패하면 원인)
    Status { name: String, error: Option<String> },
}

pub type EditTx = std::sync::mpsc::Sender<EditEvent>;

pub fn root_dir() -> PathBuf {
    std::env::temp_dir().join("toyterm-gpui-edit")
}

/// 지난번에 남은 임시 편집 파일을 모두 지운다. 편집기가 잡고 있는 파일은 지우지 못하지만 다음 시작 때 다시 지운다.
pub fn cleanup_stale() {
    let _ = std::fs::remove_dir_all(root_dir());
}

/// 탭의 임시 파일을 지운다 (편집기가 잡고 있으면 지우지 못해도 무시).
pub fn remove_tab_dir(key: &str) {
    // 앱이 만든 키(영숫자와 _ 만)만 경로로 쓴다
    if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        let _ = std::fs::remove_dir_all(root_dir().join(key));
    }
}

// 텍스트로 보는 확장자. 확장자가 없거나 .bashrc 같은 점 파일도 편집 대상이다. 이진 파일은 내용으로 한 번 더 거른다.
const TEXT_EXT: &str = "txt md log json xml yml yaml ini conf cfg csv toml properties sh bash zsh fish py js mjs ts tsx jsx html htm css scss env service timer \
    sql rb pl php java c h cpp hpp cs go rs lua tf tfvars gradle kt swift r bat cmd ps1 vim list repo rules lock tpl j2 gitignore";

/// 이름만 보고 텍스트 파일로 볼 수 있는가 (크기는 보지 않는다)
pub fn has_text_name(name: &str) -> bool {
    match name.rfind('.') {
        Some(dot) if dot > 0 => TEXT_EXT.split_whitespace().any(|e| e == name[dot + 1..].to_lowercase()),
        _ => true,
    }
}

/// 텍스트인지 볼 때 서버에서 읽는 앞부분 크기
pub const HEAD_BYTES: usize = 8192;

/// 파일 앞부분이 텍스트로 보이는가: 널 바이트가 없고 UTF-8이다 (읽다가 끊긴 마지막 글자는 봐준다)
pub fn looks_like_text(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    }
}

pub fn is_editable(name: &str, size: u64) -> bool {
    size <= MAX_EDIT_BYTES && has_text_name(name)
}

type Stamp = (SystemTime, u64);

fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

#[derive(Debug, PartialEq)]
enum Step {
    /// 바뀐 것이 없다
    Idle,
    /// 바뀌었다. 한 번 더 같은 값이면(저장이 끝났다는 뜻) 올린다.
    Wait(Stamp),
    Upload(Stamp),
}

/// 편집기는 저장 도중(임시 파일 쓰기, 이름 바꾸기)에 파일이 여러 번 바뀐다. 값이 한 번 더 같아야 올린다.
fn decide(last: Stamp, pending: Option<Stamp>, cur: Stamp) -> Step {
    if cur == last {
        Step::Idle
    } else if pending == Some(cur) {
        Step::Upload(cur)
    } else {
        Step::Wait(cur)
    }
}

/// 앞부분에 NUL 바이트가 없으면 텍스트로 본다 (이진 파일은 거의 항상 NUL을 포함한다).
fn is_text_head(head: &[u8]) -> bool {
    !head.contains(&0)
}

async fn upload(tx: &EditTx, sftp: &SftpSession, remote: &str, local: &Path, name: &str, baseline: &mut Option<u32>) -> Result<bool, String> {
    let conflict = matches!(sftp.metadata(remote.to_string()).await, Ok(m) if m.mtime != *baseline);
    let (reply, rx) = oneshot::channel();
    if tx.send(EditEvent::Confirm { name: name.into(), conflict, reply }).is_err() || !rx.await.unwrap_or(false) {
        return Ok(false);
    }
    let mut src = tokio::fs::File::open(local).await.map_err(|e| format!("임시 파일을 읽을 수 없습니다: {e}"))?;
    // 지우고 새로 만들지 않고 기존 파일을 덮어써서 서버의 권한과 소유자를 유지한다.
    let mut dst = sftp.create(remote.to_string()).await.map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
    }
    dst.shutdown().await.map_err(|e| e.to_string())?;
    if let Ok(m) = sftp.metadata(remote.to_string()).await {
        *baseline = m.mtime;
    }
    Ok(true)
}

async fn watch(tx: EditTx, sftp: Arc<SftpSession>, remote: String, local: PathBuf, name: String, mut baseline: Option<u32>, cancel: Arc<AtomicBool>) {
    let Some(mut last) = stamp(&local) else { return };
    let mut pending: Option<Stamp> = None;
    loop {
        tokio::time::sleep(POLL).await;
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        // 편집기가 이름을 바꿔 저장하는 순간에는 파일이 잠깐 없을 수 있다.
        let Some(cur) = stamp(&local) else { continue };
        match decide(last, pending, cur) {
            Step::Idle => pending = None,
            Step::Wait(s) => pending = Some(s),
            Step::Upload(s) => {
                pending = None;
                last = s;
                match upload(&tx, &sftp, &remote, &local, &name, &mut baseline).await {
                    Ok(true) => {
                        let _ = tx.send(EditEvent::Status { name: name.clone(), error: None });
                    }
                    Ok(false) => {}
                    Err(e) => {
                        let _ = tx.send(EditEvent::Status { name: name.clone(), error: Some(e) });
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
fn hide_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}
#[cfg(not(windows))]
fn hide_window(_cmd: &mut Command) {}

/// 편집기로 연다. 지정한 편집기가 있으면 그것으로, 없으면 Windows가 이 파일 형식의 "편집" 동작에 지정한 프로그램으로,
/// 그것도 없으면 메모장으로 연다. "열기"가 아니라 "편집" 동작만 쓰므로 .bat 같은 파일이 실행되지는 않는다.
async fn open_editor(path: &Path, editor: Option<&str>) -> Result<(), String> {
    let editor = editor.map(str::trim).filter(|s| !s.is_empty());
    if let Some(e) = editor {
        let mut cmd = Command::new(e);
        cmd.arg(path);
        hide_window(&mut cmd);
        return cmd.spawn().map(|_| ()).map_err(|err| format!("편집기를 실행할 수 없습니다 ({e}): {err}"));
    }
    let p = path.to_path_buf();
    let opened = tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new("powershell.exe");
        // 경로는 환경 변수로 넘겨 따옴표 등이 명령으로 해석되지 않게 한다.
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", "try { Start-Process -FilePath $env:TOYTERM_EDIT_PATH -Verb Edit -ErrorAction Stop } catch { exit 1 }"]).env("TOYTERM_EDIT_PATH", &p);
        hide_window(&mut cmd);
        cmd.status().map(|s| s.success()).unwrap_or(false)
    })
    .await
    .unwrap_or(false);
    if opened {
        return Ok(());
    }
    Command::new("notepad.exe").arg(path).spawn().map(|_| ()).map_err(|e| format!("메모장을 실행할 수 없습니다: {e}"))
}

/// 서버 파일을 내려받아 편집기로 열고, 저장을 감시한다. 감시는 `cancel`이 켜질 때까지 계속된다.
pub async fn start(sftp: Arc<SftpSession>, tab_key: &str, remote: &str, editor: Option<String>, tx: EditTx, cancel: Arc<AtomicBool>) -> Result<(), String> {
    let meta = sftp.metadata(remote.to_string()).await.map_err(|e| e.to_string())?;
    if meta.file_type().is_dir() {
        return Err("폴더는 편집할 수 없습니다".into());
    }
    if meta.size.unwrap_or(0) > MAX_EDIT_BYTES {
        return Err(format!("파일이 너무 큽니다 (최대 {}MB)", MAX_EDIT_BYTES / 1024 / 1024));
    }
    let name = remote.rsplit('/').next().unwrap_or("").to_string();
    if !sftp::safe_name(&name) {
        return Err("파일 이름에 Windows에서 쓸 수 없는 문자가 있어 편집할 수 없습니다".into());
    }
    if tab_key.is_empty() || !tab_key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("잘못된 탭 키입니다".into());
    }

    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|e| e.to_string())?;
    let dir = root_dir().join(tab_key).join(rnd.iter().map(|b| format!("{b:02x}")).collect::<String>());
    tokio::fs::create_dir_all(&dir).await.map_err(|e| format!("임시 폴더를 만들 수 없습니다: {e}"))?;
    let local = dir.join(&name);

    let result: Result<(), String> = async {
        let mut src = sftp.open(remote.to_string()).await.map_err(|e| e.to_string())?;
        let mut dst = tokio::fs::File::create(&local).await.map_err(|e| e.to_string())?;
        tokio::io::copy(&mut src, &mut dst).await.map_err(|e| e.to_string())?;
        dst.flush().await.map_err(|e| e.to_string())?;
        let mut head = vec![0u8; 8192];
        let n = tokio::fs::File::open(&local).await.map_err(|e| e.to_string())?.read(&mut head).await.map_err(|e| e.to_string())?;
        if !is_text_head(&head[..n]) {
            return Err("텍스트 파일이 아니라 편집할 수 없습니다".into());
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }

    tokio::spawn(watch(tx, sftp.clone(), remote.to_string(), local.clone(), name, meta.mtime, cancel.clone()));
    if let Err(e) = open_editor(&local, editor.as_deref()).await {
        cancel.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 앞부분이_텍스트인지_본다() {
        assert!(looks_like_text(b"hello\nworld\n"));
        assert!(looks_like_text("안녕하세요".as_bytes()));
        assert!(looks_like_text(b""));
        assert!(!looks_like_text(b"abc\0def"), "널 바이트");
        assert!(!looks_like_text(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0]), "PNG");
        assert!(!looks_like_text(&[0xff, 0xfe, 0xfd, b'a']), "UTF-8이 아님");
        // 8KB에서 한글 한 글자가 중간에 끊겨도 텍스트다
        let cut = &"가".as_bytes()[..2];
        assert!(looks_like_text(&[b"abc".as_slice(), cut].concat()));
    }

    fn at(secs: u64, len: u64) -> Stamp {
        (SystemTime::UNIX_EPOCH + Duration::from_secs(secs), len)
    }

    #[test]
    fn upload_only_after_the_file_settles() {
        let last = at(10, 100);
        assert_eq!(decide(last, None, last), Step::Idle);
        assert_eq!(decide(last, None, at(11, 120)), Step::Wait(at(11, 120)));
        assert_eq!(decide(last, Some(at(11, 120)), at(11, 150)), Step::Wait(at(11, 150)));
        assert_eq!(decide(last, Some(at(11, 120)), at(11, 120)), Step::Upload(at(11, 120)));
    }

    #[test]
    fn binary_files_are_rejected() {
        assert!(is_text_head("echo 안녕\n".as_bytes()));
        assert!(is_text_head(b""));
        assert!(!is_text_head(b"MZ\x90\x00\x03"));
    }

    #[test]
    fn 편집_가능한_파일_판정() {
        assert!(is_editable("a.txt", 10));
        assert!(is_editable(".bashrc", 10));
        assert!(is_editable("Makefile", 10));
        assert!(!is_editable("a.png", 10));
        assert!(!is_editable("a.txt", MAX_EDIT_BYTES + 1));
    }

    #[test]
    fn 탭_키는_영숫자만_경로로_쓴다() {
        // 잘못된 키는 아무것도 지우지 않는다 (panic 없이 돌아온다)
        remove_tab_dir("..");
        remove_tab_dir("a/b");
        remove_tab_dir("");
    }
}
