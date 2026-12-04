//! SFTP 백엔드. 기존 앱(src-tauri/src/sftp.rs)에서 Tauri 의존을 걷어낸 것이다.
//! SSH 접속 위에서 열린 `SftpSession` 하나를 받아 목록, 올리기·내려받기 계획, 전송, 폴더 만들기·삭제를 한다.

use std::path::{Path, PathBuf};

use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// unix epoch 초
    pub modified: u64,
}

pub struct Listing {
    /// 서버가 해석한 절대 경로
    pub path: String,
    pub entries: Vec<Entry>,
}

/// '.', '..', 중복 '/'만 정리한다. 심볼릭 링크는 풀지 않는다.
pub fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
}

/// 원격 경로 뒤에 이름을 붙인다.
pub fn join(dir: &str, name: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), name)
}

pub async fn list(sftp: &SftpSession, path: &str) -> Result<Listing, String> {
    // 절대 경로는 심볼릭 링크를 풀지 않고 그대로 보여 준다(셸의 cd 경로와 같은 방식).
    // 비어 있거나 상대 경로일 때만 서버에 물어 홈 디렉터리 등을 알아낸다.
    let path = if path.starts_with('/') {
        normalize(path)
    } else {
        sftp.canonicalize(if path.is_empty() { "." } else { path }).await.map_err(|e| e.to_string())?
    };
    let mut entries: Vec<Entry> = vec![];
    for e in sftp.read_dir(path.clone()).await.map_err(|e| e.to_string())? {
        let name = e.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let m = e.metadata();
        let mut is_dir = e.file_type().is_dir();
        // 폴더를 가리키는 심볼릭 링크는 폴더로 보여 줘야 들어갈 수 있다.
        if e.file_type().is_symlink() {
            if let Ok(target) = sftp.metadata(join(&path, &name)).await {
                is_dir = target.file_type().is_dir();
            }
        }
        entries.push(Entry { name, is_dir, size: m.size.unwrap_or(0), modified: m.mtime.unwrap_or(0) as u64 });
    }
    // 폴더 먼저, 이름순
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(Listing { path, entries })
}

#[derive(Clone)]
pub struct RemoteItem {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone)]
pub struct PlanFile {
    pub remote: String,
    pub local: PathBuf,
    /// 저장할 위치에 같은 이름의 파일이 이미 있는가
    pub exists: bool,
}

#[derive(Clone, Default)]
pub struct DownloadPlan {
    pub files: Vec<PlanFile>,
    /// 만들어야 할 로컬 폴더 (빈 폴더 포함)
    pub dirs: Vec<PathBuf>,
    /// 이름이 안전하지 않아 제외한 항목 수
    pub skipped: usize,
}

/// Windows가 파일이 아니라 장치로 다루는 이름 (확장자가 붙어도 같다: `CON.txt`, `nul.log`).
const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

fn is_reserved_device_name(name: &str) -> bool {
    // 첫 '.' 앞이 이름이다. Windows는 이름 끝의 공백도 무시한다 (`CON .txt`).
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    RESERVED.contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9')))
}

/// 서버가 준 이름이 로컬 경로를 벗어나거나 엉뚱한 곳에 쓰이지 못하도록 막는다.
/// - 경로를 벗어나는 이름: `..`, `a/b`, `..\..\x`, `C:x`
/// - Windows 장치 이름(`CON`, `NUL`, `COM1`…): 파일 대신 장치에 쓰게 된다
/// - 끝이 점이나 공백인 이름: Windows가 그 문자를 지워서 다른 파일과 같은 이름이 된다 (`a.txt.` → `a.txt`)
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
        && !name.ends_with(['.', ' '])
        && !is_reserved_device_name(name)
}

/// 선택한 파일·폴더를 하위까지 풀어서 내려받을 파일 목록을 만든다. 심볼릭 링크 폴더는 따라가지 않는다.
pub async fn plan_download(sftp: &SftpSession, items: Vec<RemoteItem>, dest: &Path) -> Result<DownloadPlan, String> {
    let mut plan = DownloadPlan::default();
    let mut stack: Vec<(String, PathBuf)> = vec![];

    fn add_file(plan: &mut DownloadPlan, remote: String, local: PathBuf) {
        plan.files.push(PlanFile { remote, exists: local.exists(), local });
    }

    for it in items {
        if !safe_name(&it.name) {
            plan.skipped += 1;
            continue;
        }
        let local = dest.join(&it.name);
        if it.is_dir {
            stack.push((it.path, local));
        } else {
            add_file(&mut plan, it.path, local);
        }
    }
    while let Some((remote, local)) = stack.pop() {
        plan.dirs.push(local.clone());
        let entries = sftp.read_dir(remote.clone()).await.map_err(|e| format!("{remote}: {e}"))?;
        for e in entries {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            if !safe_name(&name) {
                plan.skipped += 1;
                continue;
            }
            let r = join(&remote, &name);
            let l = local.join(&name);
            if e.file_type().is_dir() {
                stack.push((r, l));
            } else {
                add_file(&mut plan, r, l);
            }
        }
    }
    Ok(plan)
}

pub async fn local_mkdirs(paths: &[PathBuf]) -> Result<(), String> {
    for p in paths {
        tokio::fs::create_dir_all(p).await.map_err(|e| format!("폴더를 만들 수 없습니다 ({}): {e}", p.display()))?;
    }
    Ok(())
}

pub async fn download(sftp: &SftpSession, remote: &str, local: &Path) -> Result<(), String> {
    let mut src = sftp.open(remote.to_string()).await.map_err(|e| format!("{remote}: {e}"))?;
    let mut dst = tokio::fs::File::create(local).await.map_err(|e| format!("{}: {e}", local.display()))?;
    tokio::io::copy(&mut src, &mut dst).await.map_err(|e| format!("{remote}: {e}"))?;
    dst.flush().await.map_err(|e| e.to_string())
}

pub async fn upload(sftp: &SftpSession, local: &Path, remote: &str) -> Result<(), String> {
    let mut src = tokio::fs::File::open(local).await.map_err(|e| format!("{}: {e}", local.display()))?;
    let mut dst = sftp.create(remote.to_string()).await.map_err(|e| format!("{remote}: {e}"))?;
    // 큰 파일도 메모리를 다 쓰지 않도록 청크 단위로 복사
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await.map_err(|e| format!("{remote}: {e}"))?;
    }
    dst.shutdown().await.map_err(|e| e.to_string())
}

#[derive(Clone, Default)]
pub struct UploadPlan {
    pub files: Vec<(PathBuf, String)>,
    /// 만들어야 할 원격 폴더. 상위 폴더가 항상 먼저 온다.
    pub dirs: Vec<String>,
    /// 올릴 항목 중 서버에 같은 이름이 이미 있는 수
    pub existing: usize,
    /// 심볼릭 링크처럼 올리지 않고 건너뛴 수
    pub skipped: usize,
}

const MAX_UPLOAD_ITEMS: usize = 20_000;

struct Walk {
    files: Vec<(PathBuf, String)>,
    dirs: Vec<String>,
    /// 최상위 항목의 원격 경로 (이미 있는지 확인용)
    tops: Vec<String>,
    skipped: usize,
}

/// 로컬 경로들을 하위까지 풀어 (올릴 파일, 만들 원격 폴더)를 만든다. 심볼릭 링크는 따라가지 않는다.
fn walk_local(paths: &[PathBuf], dest: &str) -> Result<Walk, String> {
    let base = dest.trim_end_matches('/');
    let mut w = Walk { files: vec![], dirs: vec![], tops: vec![], skipped: 0 };
    let mut stack: Vec<(PathBuf, String)> = vec![];
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());

    for p in paths {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            w.skipped += 1;
            continue;
        };
        let remote = format!("{base}/{name}");
        let ft = std::fs::symlink_metadata(p).map_err(|e| err(p, e))?.file_type();
        if ft.is_dir() {
            w.tops.push(remote.clone());
            stack.push((p.clone(), remote));
        } else if ft.is_file() {
            w.tops.push(remote.clone());
            w.files.push((p.clone(), remote));
        } else {
            w.skipped += 1; // 심볼릭 링크 등
        }
    }
    // 폴더는 꺼낼 때 dirs에 넣으므로, 자식은 항상 부모보다 뒤에 온다.
    while let Some((local, remote)) = stack.pop() {
        w.dirs.push(remote.clone());
        for entry in std::fs::read_dir(&local).map_err(|e| err(&local, e))? {
            let entry = entry.map_err(|e| err(&local, e))?;
            let ft = entry.file_type().map_err(|e| err(&entry.path(), e))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                w.skipped += 1;
                continue;
            };
            let r = format!("{remote}/{name}");
            if ft.is_dir() {
                stack.push((entry.path(), r));
            } else if ft.is_file() {
                w.files.push((entry.path(), r));
            } else {
                w.skipped += 1;
            }
            if w.files.len() + w.dirs.len() > MAX_UPLOAD_ITEMS {
                return Err(format!("항목이 너무 많습니다 (최대 {MAX_UPLOAD_ITEMS}개)"));
            }
        }
    }
    Ok(w)
}

/// 고른 파일·폴더를 하위까지 풀어서 올릴 목록을 만든다.
pub async fn plan_upload(sftp: &SftpSession, paths: Vec<PathBuf>, dest: &str) -> Result<UploadPlan, String> {
    let dest2 = dest.to_string();
    // 폴더가 크면 오래 걸리므로 비동기 작업을 막지 않게 따로 돌린다.
    let w = tokio::task::spawn_blocking(move || walk_local(&paths, &dest2)).await.map_err(|e| e.to_string())??;
    let mut existing = 0;
    for top in &w.tops {
        if sftp.metadata(top.clone()).await.is_ok() {
            existing += 1;
        }
    }
    Ok(UploadPlan { files: w.files, dirs: w.dirs, existing, skipped: w.skipped })
}

/// 원격 폴더들을 만든다. 이미 있으면 넘어간다.
pub async fn mkdirs(sftp: &SftpSession, paths: &[String]) -> Result<(), String> {
    for p in paths {
        if sftp.metadata(p.clone()).await.is_ok() {
            continue;
        }
        sftp.create_dir(p.clone()).await.map_err(|e| format!("{p}: {e}"))?;
    }
    Ok(())
}

/// 폴더 하나를 만든다. 이미 있으면 서버의 오류를 그대로 돌려준다.
pub async fn mkdir(sftp: &SftpSession, path: &str) -> Result<(), String> {
    sftp.create_dir(path.to_string()).await.map_err(|e| e.to_string())
}

/// 이름 바꾸기에 쓸 새 이름을 검사한다. 비었거나 경로 구분자가 있거나 `.`/`..`이면 오류.
pub fn check_new_name(new: &str) -> Result<(), String> {
    if new.is_empty() || new == "." || new == ".." || new.contains(['/', '\\', '\0']) {
        return Err(format!("올바르지 않은 이름입니다: {new}"));
    }
    Ok(())
}

/// `dir` 안의 `old`를 `new`로 바꾼다. 같은 이름이 이미 있으면 덮어쓰지 않고 오류를 돌려준다.
pub async fn rename(sftp: &SftpSession, dir: &str, old: &str, new: &str) -> Result<(), String> {
    check_new_name(new)?;
    if new == old {
        return Ok(());
    }
    let to = join(dir, new);
    if sftp.metadata(to.clone()).await.is_ok() {
        return Err(format!("{to}: 이미 있는 이름입니다"));
    }
    sftp.rename(join(dir, old), to.clone()).await.map_err(|e| format!("{to}: {e}"))
}

/// 속성 창에 보일 내용
pub struct Props {
    pub size: u64,
    /// unix epoch 초
    pub modified: Option<u64>,
    pub owner: String,
    pub group: String,
    /// 파일 종류 비트를 포함한 모드
    pub mode: u32,
}

/// 이름이 오지 않는 서버가 많아서, 이름이 없으면 번호를 보인다 (0번은 root)
fn who(name: Option<String>, id: Option<u32>) -> String {
    match (name, id) {
        (Some(n), _) if !n.is_empty() => n,
        (_, Some(0)) => "root".to_string(),
        (_, Some(n)) => n.to_string(),
        _ => String::new(),
    }
}

pub async fn stat(sftp: &SftpSession, path: &str) -> Result<Props, String> {
    let m = sftp.metadata(path.to_string()).await.map_err(|e| format!("{path}: {e}"))?;
    Ok(Props { size: m.size.unwrap_or(0), modified: m.mtime.map(u64::from), owner: who(m.user, m.uid), group: who(m.group, m.gid), mode: m.permissions.unwrap_or(0) })
}

/// 권한만 바꾼다 (소유자, 크기, 시각은 건드리지 않는다)
pub async fn chmod(sftp: &SftpSession, path: &str, mode: u32) -> Result<(), String> {
    let attrs = russh_sftp::protocol::FileAttributes { permissions: Some(mode), ..Default::default() };
    sftp.set_metadata(path.to_string(), attrs).await.map_err(|e| format!("{path}: {e}"))
}

/// 모드의 아래 9비트를 `rw-r--r--` 꼴로
pub fn perm_string(mode: u32) -> String {
    let bit = |m: u32, c: char| if mode & m != 0 { c } else { '-' };
    [(0o400, 'r'), (0o200, 'w'), (0o100, 'x'), (0o040, 'r'), (0o020, 'w'), (0o010, 'x'), (0o004, 'r'), (0o002, 'w'), (0o001, 'x')].iter().map(|&(m, c)| bit(m, c)).collect()
}

/// `-rw-r--r--`, 폴더는 `drwxr-xr-x`
pub fn mode_string(mode: u32, is_dir: bool) -> String {
    format!("{}{}", if is_dir { 'd' } else { '-' }, perm_string(mode))
}

/// 8진수 3~4자리(0~7)만 받는다
pub fn parse_octal(s: &str) -> Option<u32> {
    let s = s.trim();
    if !(3..=4).contains(&s.len()) || !s.chars().all(|c| ('0'..='7').contains(&c)) {
        return None;
    }
    u32::from_str_radix(s, 8).ok()
}

/// 파일 앞 `n`바이트만 읽는다 (텍스트인지 보려고)
pub async fn read_head(sftp: &SftpSession, path: &str, n: usize) -> Result<Vec<u8>, String> {
    let mut f = sftp.open(path.to_string()).await.map_err(|e| format!("{path}: {e}"))?;
    let mut buf = vec![0u8; n];
    let mut got = 0;
    while got < n {
        let r = f.read(&mut buf[got..]).await.map_err(|e| format!("{path}: {e}"))?;
        if r == 0 {
            break;
        }
        got += r;
    }
    buf.truncate(got);
    Ok(buf)
}

pub async fn remove(sftp: &SftpSession, path: &str, is_dir: bool) -> Result<(), String> {
    let r = if is_dir { sftp.remove_dir(path.to_string()).await } else { sftp.remove_file(path.to_string()).await };
    r.map_err(|e| format!("{path}: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn 모드_문자열() {
        assert_eq!(mode_string(0o100644, false), "-rw-r--r--");
        assert_eq!(mode_string(0o040755, true), "drwxr-xr-x");
        assert_eq!(perm_string(0o000), "---------");
        assert_eq!(perm_string(0o777), "rwxrwxrwx");
    }

    #[test]
    fn 팔진수_입력은_3에서_4자리_0에서_7만() {
        assert_eq!(parse_octal("644"), Some(0o644));
        assert_eq!(parse_octal(" 0755 "), Some(0o755));
        assert_eq!(parse_octal("4755"), Some(0o4755));
        for bad in ["", "64", "888", "64a", "77777", "-644"] {
            assert_eq!(parse_octal(bad), None, "{bad}");
        }
    }

    use super::{check_new_name, join, mode_string, normalize, parse_octal, perm_string, safe_name, walk_local};
    use std::path::PathBuf;

    #[test]
    fn 새_이름은_경로_구분자와_점을_거절한다() {
        for ok in ["a.txt", "새 이름", ".hidden", "a..b"] {
            assert!(check_new_name(ok).is_ok(), "{ok:?}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
            assert!(check_new_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn walk_local_lists_files_and_parents_first() {
        let root = std::env::temp_dir().join("toyterm-gpui-walk-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("proj/sub")).unwrap();
        std::fs::write(root.join("proj/a.txt"), "a").unwrap();
        std::fs::write(root.join("proj/sub/b.txt"), "b").unwrap();
        std::fs::write(root.join("top.txt"), "t").unwrap();

        let w = walk_local(&[root.join("proj"), root.join("top.txt")], "/srv/").unwrap();
        let mut remotes: Vec<&str> = w.files.iter().map(|(_, r)| r.as_str()).collect();
        remotes.sort();
        assert_eq!(remotes, ["/srv/proj/a.txt", "/srv/proj/sub/b.txt", "/srv/top.txt"]);
        // 부모 폴더가 자식보다 먼저 만들어져야 한다
        let pos = |d: &str| w.dirs.iter().position(|x| x == d).unwrap();
        assert!(pos("/srv/proj") < pos("/srv/proj/sub"));
        assert_eq!(w.tops, ["/srv/proj", "/srv/top.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn walk_local_rejects_missing_path() {
        assert!(walk_local(&[PathBuf::from("Z:/no/such/path/xyz")], "/").is_err());
    }

    #[test]
    fn normalize_keeps_symlink_names() {
        assert_eq!(normalize("/data/link/../x//y/."), "/data/x/y");
        assert_eq!(normalize("/"), "/");
        assert_eq!(normalize("/a/../.."), "/");
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/x/", "a"), "/x/a");
    }

    #[test]
    fn safe_name_blocks_path_escape() {
        assert!(safe_name("file.txt"));
        assert!(safe_name("한글 폴더"));
        for bad in ["", ".", "..", "a/b", "..\\..\\x", "C:evil", "a\0b"] {
            assert!(!safe_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn safe_name_blocks_windows_device_and_trailing_dot_names() {
        for bad in ["CON", "con", "Nul.txt", "AUX.tar.gz", "PRN", "COM1", "lpt9.log", "COM5.txt", "CON .txt", "a.txt.", "a.txt ", "name "] {
            assert!(!safe_name(bad), "{bad:?}");
        }
        for ok in ["console.log", "COM", "COM0", "COM10", "LPT", "conf", "nulls.txt", "auxiliary", ".bashrc", "a.b"] {
            assert!(safe_name(ok), "{ok:?}");
        }
    }
}
