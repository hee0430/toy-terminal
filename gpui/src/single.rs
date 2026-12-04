//! 단일 인스턴스: 같은 데이터 폴더를 쓰는 앱은 하나만 띄운다.
//! 둘이 떠 있으면 같은 profiles.json·settings.json·secrets.json을 서로 덮어쓰고, 임시 편집 파일도 지워 버린다.
//! 이미 떠 있으면 새로 띄운 쪽은 기존 창을 앞으로 가져오고 바로 끝난다. 데이터 폴더가 다르면(`TOYTERM_DATA`) 따로 뜬다.

use std::path::Path;

/// 폴더마다 정해지는 이름. 대소문자와 `/`·`\` 차이는 같은 폴더로 본다. (FNV-1a: 버전이 바뀌어도 같은 값)
fn instance_name(dir: &Path) -> String {
    let key = dir.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.trim_end_matches('\\').bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("Local\\ToyTerm-{h:016x}")
}

/// 첫 번째 인스턴스면 true. 이미 떠 있으면 그 창을 앞으로 보이게 하고 false (호출한 쪽은 바로 끝낸다).
pub fn acquire() -> bool {
    #[cfg(windows)]
    {
        win::acquire()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    type Handle = *mut c_void;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const INFINITE: u32 = u32::MAX;
    const SW_RESTORE: i32 = 9;
    /// AllowSetForegroundWindow에 모든 프로세스를 허용하라는 값
    const ASFW_ANY: u32 = u32::MAX;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attrs: *mut c_void, initial_owner: i32, name: *const u16) -> Handle;
        fn CreateEventW(attrs: *mut c_void, manual_reset: i32, initial: i32, name: *const u16) -> Handle;
        fn SetEvent(h: Handle) -> i32;
        fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
        fn GetLastError() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(cb: unsafe extern "system" fn(Handle, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(h: Handle, pid: *mut u32) -> u32;
        fn IsWindowVisible(h: Handle) -> i32;
        fn IsIconic(h: Handle) -> i32;
        fn ShowWindow(h: Handle, cmd: i32) -> i32;
        fn SetForegroundWindow(h: Handle) -> i32;
        fn AllowSetForegroundWindow(pid: u32) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    struct Find {
        pid: u32,
        found: Handle,
    }

    unsafe extern "system" fn each_window(h: Handle, lparam: isize) -> i32 {
        let f = unsafe { &mut *(lparam as *mut Find) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid == f.pid && unsafe { IsWindowVisible(h) } != 0 {
            f.found = h;
            return 0; // 찾았으니 그만
        }
        1
    }

    /// 이 프로세스의 보이는 최상위 창(앱 창)을 앞으로 가져온다. 최소화돼 있으면 복원한다.
    fn raise_own_window() {
        let mut f = Find { pid: std::process::id(), found: null_mut() };
        unsafe {
            EnumWindows(each_window, &mut f as *mut Find as isize);
            if !f.found.is_null() {
                if IsIconic(f.found) != 0 {
                    ShowWindow(f.found, SW_RESTORE);
                }
                SetForegroundWindow(f.found);
            }
        }
    }

    pub fn acquire() -> bool {
        let Ok(dir) = crate::paths::data_dir() else { return true };
        let name = super::instance_name(&dir);
        unsafe {
            let mutex = CreateMutexW(null_mut(), 0, wide(&name).as_ptr());
            if mutex.is_null() {
                // 만들 수 없으면 막지 않는다 (앱이 아예 안 뜨는 것보다 낫다)
                return true;
            }
            let already = GetLastError() == ERROR_ALREADY_EXISTS;
            let ev = CreateEventW(null_mut(), 0, 0, wide(&format!("{name}-show")).as_ptr());
            if already {
                // 새로 띄운 쪽은 사용자 입력으로 시작했으므로, 기존 창이 앞으로 나올 권한을 넘겨 준다
                AllowSetForegroundWindow(ASFW_ANY);
                if !ev.is_null() {
                    SetEvent(ev);
                }
                return false;
            }
            // 첫 번째 인스턴스: 뮤텍스는 프로세스가 끝날 때까지 쥐고 있고, 두 번째가 보내는 신호를 기다려 창을 앞으로 가져온다
            if !ev.is_null() {
                let ev = ev as usize;
                std::thread::spawn(move || {
                    while WaitForSingleObject(ev as Handle, INFINITE) == 0 {
                        raise_own_window();
                    }
                });
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::instance_name;
    use std::path::Path;

    #[test]
    fn 같은_폴더는_같은_이름_다른_폴더는_다른_이름() {
        let a = instance_name(Path::new(r"D:\Apps\ToyTerm"));
        assert_eq!(a, instance_name(Path::new(r"d:/apps/toyterm/")));
        assert_ne!(a, instance_name(Path::new(r"D:\Apps\ToyTerm2")));
        assert!(a.starts_with("Local\\ToyTerm-"));
    }
}
