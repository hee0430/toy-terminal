//! 앱 밖(탐색기·바탕화면)으로 끌어내기.
//! 끌고 가는 동안에는 "이런 이름의 파일이 있다"(FileGroupDescriptorW)만 알려 둬서, 탐색기·바탕화면 위에서는
//! 복사 커서가, 받을 수 없는 곳에서는 윈도우가 🚫 커서를 보여 준다.
//! 버튼을 놓는 순간 끌기를 취소하고, 놓은 자리가 바탕화면이나 탐색기 창이면 그 폴더 경로만 돌려준다.
//! 실제 내려받기는 앱의 전송 큐가 한다 (탐색기가 내용을 읽어 가게 하지 않는다).
use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::rc::Rc;

use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, DV_E_TYMED, E_NOTIMPL, HWND, OLE_E_ADVISENOTSUPPORTED, POINT, S_OK,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DoDragDrop, IDropSource, IDropSource_Impl};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FILEDESCRIPTORW, FOLDERID_Desktop, IShellWindows, IWebBrowserApp, KF_FLAG_DEFAULT, PathCreateFromUrlW, SHCreateStdEnumFmtEtc, SHGetKnownFolderPath, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, WindowFromPoint};
use windows::core::{BOOL, HRESULT, Interface, implement, w};

/// 끌고 가는 파일 하나 (이름만 알린다)
pub struct VFile {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[implement(IDataObject)]
struct VData {
    files: Vec<VFile>,
    cf_desc: u16,
    cf_contents: u16,
}

impl VData {
    fn fmt(&self, cf: u16, lindex: i32, tymed: i32) -> FORMATETC {
        FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex, tymed: tymed as u32 }
    }

    /// 파일 목록(FILEGROUPDESCRIPTORW)을 전역 메모리에 만든다
    fn descriptor(&self) -> windows::core::Result<STGMEDIUM> {
        let item = std::mem::size_of::<FILEDESCRIPTORW>();
        let total = 4 + item * self.files.len();
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, total)?;
            let p = GlobalLock(h) as *mut u8;
            std::ptr::write_unaligned(p as *mut u32, self.files.len() as u32);
            for (i, f) in self.files.iter().enumerate() {
                let mut d = FILEDESCRIPTORW::default();
                d.dwFlags = if f.is_dir { FD_ATTRIBUTES.0 as u32 } else { (FD_FILESIZE.0 | FD_PROGRESSUI.0) as u32 };
                d.dwFileAttributes = if f.is_dir { 0x10 } else { 0x80 }; // FILE_ATTRIBUTE_DIRECTORY / NORMAL
                d.nFileSizeHigh = (f.size >> 32) as u32;
                d.nFileSizeLow = f.size as u32;
                for (j, c) in f.name.encode_utf16().take(259).enumerate() {
                    d.cFileName[j] = c;
                }
                std::ptr::write_unaligned(p.add(4 + item * i) as *mut FILEDESCRIPTORW, d);
            }
            let _ = GlobalUnlock(h);
            Ok(STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: ManuallyDrop::new(None) })
        }
    }
}

#[allow(non_snake_case)]
impl IDataObject_Impl for VData_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        let f = unsafe { &*pformatetcin };
        if f.cfFormat == self.cf_desc {
            if f.tymed & TYMED_HGLOBAL.0 as u32 == 0 {
                return Err(DV_E_TYMED.into());
            }
            return self.descriptor();
        }
        // 내용은 내주지 않는다: 놓는 순간 끌기를 취소하므로 탐색기가 읽을 일이 없다
        Err(DV_E_FORMATETC.into())
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        let f = unsafe { &*pformatetc };
        if f.cfFormat == self.cf_desc && f.tymed & TYMED_HGLOBAL.0 as u32 != 0 {
            S_OK
        } else if f.cfFormat == self.cf_contents && f.tymed & TYMED_ISTREAM.0 as u32 != 0 {
            // 받는 쪽이 "받을 수 있는 끌기"로 알아보게 하려고 형식만 있다고 답한다
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
        DATA_S_SAMEFORMATETC
    }

    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> windows::core::Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let mut list = vec![self.fmt(self.cf_desc, -1, TYMED_HGLOBAL.0)];
        for (i, _) in self.files.iter().enumerate().filter(|(_, f)| !f.is_dir) {
            list.push(self.fmt(self.cf_contents, i as i32, TYMED_ISTREAM.0));
        }
        unsafe { SHCreateStdEnumFmtEtc(&list) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: windows::core::Ref<IAdviseSink>) -> windows::core::Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> windows::core::Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

#[implement(IDropSource)]
struct VSource {
    /// 버튼을 놓은 자리의 폴더 (바탕화면·탐색기 창일 때만)
    dest: Rc<RefCell<Option<PathBuf>>>,
}

#[allow(non_snake_case)]
impl IDropSource_Impl for VSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() {
            DRAGDROP_S_CANCEL
        } else if grfkeystate.0 & MK_LBUTTON.0 == 0 {
            // 놓는 순간: 받는 쪽이 읽어 가게 두지 않고 취소한 뒤, 놓은 자리만 알려 준다
            *self.dest.borrow_mut() = drop_dir();
            DRAGDROP_S_CANCEL
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// 마우스 아래가 바탕화면이나 탐색기 창이면 그 폴더 경로
fn drop_dir() -> Option<PathBuf> {
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok()?;
        let root = GetAncestor(WindowFromPoint(pt), GA_ROOT);
        if root.0.is_null() {
            return None;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(root, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        match class.as_str() {
            // 바탕화면 (배경 그림 창 두 가지)
            "Progman" | "WorkerW" => SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok().map(|p| PathBuf::from(p.to_string().unwrap_or_default())),
            "CabinetWClass" => explorer_dir(root),
            _ => None,
        }
    }
}

/// 탐색기 창이 보여 주는 폴더. 탭이 여럿이면 같은 창의 탭 중 마지막으로 찾은 것을 쓴다.
fn explorer_dir(root: HWND) -> Option<PathBuf> {
    unsafe {
        let wins: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let mut found = None;
        for i in 0..wins.Count().ok()? {
            let Ok(item) = wins.Item(&VARIANT::from(i)) else { continue };
            let Ok(app) = item.cast::<IWebBrowserApp>() else { continue };
            if app.HWND().ok()?.0 != root.0 as isize {
                continue;
            }
            let Ok(url) = app.LocationURL() else { continue };
            let mut path = [0u16; 520];
            let mut len = path.len() as u32;
            let wide: Vec<u16> = url.to_string().encode_utf16().chain(std::iter::once(0)).collect();
            if PathCreateFromUrlW(windows::core::PCWSTR(wide.as_ptr()), windows::core::PWSTR(path.as_mut_ptr()), &mut len, 0).is_ok() {
                let n = path.iter().position(|&c| c == 0).unwrap_or(0);
                found = Some(PathBuf::from(String::from_utf16_lossy(&path[..n])));
            }
        }
        found.filter(|p| p.is_dir())
    }
}

/// 끌기를 시작하고 끝날 때까지 돌아오지 않는다 (윈도우가 안에서 메시지를 돌린다).
/// 바탕화면이나 탐색기 창에 놓았으면 그 폴더를, 아니면 None을 돌려준다.
pub fn start(files: Vec<VFile>) -> Result<Option<PathBuf>, String> {
    unsafe {
        let cf_desc = RegisterClipboardFormatW(w!("FileGroupDescriptorW")) as u16;
        let cf_contents = RegisterClipboardFormatW(w!("FileContents")) as u16;
        let data: IDataObject = VData { files, cf_desc, cf_contents }.into();
        let dest = Rc::new(RefCell::new(None));
        let source: IDropSource = VSource { dest: dest.clone() }.into();
        let mut effect = DROPEFFECT(0);
        let hr = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
        if hr == DRAGDROP_S_CANCEL || hr.is_ok() {
            Ok(dest.borrow_mut().take())
        } else {
            Err(format!("DoDragDrop 실패: {hr:?}"))
        }
    }
}
