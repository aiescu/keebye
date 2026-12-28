//! A native folder picker on its own single-threaded COM apartment.
use super::{Kind, Selection, UNAVAILABLE};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::core::{HRESULT, HSTRING};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
    FOS_NODEREFERENCELINKS, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

pub(crate) fn pick(owner: usize, kind: Kind) -> Selection {
    match dialog(HWND(owner as *mut _), kind) {
        Ok(path) => Ok(Some(path)),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(None),
        Err(_) => Err(UNAVAILABLE.into()),
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: paired with a successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() }
    }
}

fn dialog(owner: HWND, kind: Kind) -> windows::core::Result<PathBuf> {
    // SAFETY: all COM calls and releases are confined to this fresh STA,
    // and the parent HWND must still belong to this process.
    unsafe {
        let mut pid = 0;
        if GetWindowThreadProcessId(owner, Some(&mut pid)) == 0 || pid != std::process::id() {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let _apartment = Apartment;
        let picker: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        picker.SetOptions(
            picker.GetOptions()?
                | FOS_PICKFOLDERS
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_NOCHANGEDIR
                | FOS_NODEREFERENCELINKS
                | FOS_DONTADDTORECENT,
        )?;
        picker.SetTitle(&HSTRING::from(kind.request().trim_end_matches('.')))?;
        picker.SetOkButtonLabel(&HSTRING::from(kind.button()))?;
        picker.Show(Some(owner))?;
        let name = picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        if name.is_null() {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        }
        // SIGDN_FILESYSPATH transfers a NUL-terminated COM allocation.
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path)
    }
}
