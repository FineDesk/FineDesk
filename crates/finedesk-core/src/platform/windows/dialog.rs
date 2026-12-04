use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH,
};
use windows::core::{PCWSTR, PWSTR};

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Parse a Windows `OFN_ALLOWMULTISELECT | OFN_EXPLORER` double-NUL-terminated buffer:
/// - Single file: `C:\dir\file.txt\0\0` -> `["C:\dir\file.txt"]`
/// - Multi file:  `C:\dir\0a.txt\0b.txt\0\0` -> `["C:\dir\a.txt", "C:\dir\b.txt"]`
pub(crate) fn parse_multiselect_wide_buffer(buf: &[u16]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    while start < buf.len() {
        let rel_end = buf[start..].iter().position(|&c| c == 0).unwrap_or(0);
        if rel_end == 0 {
            break;
        }
        let s = OsString::from_wide(&buf[start..start + rel_end])
            .to_string_lossy()
            .into_owned();
        parts.push(s);
        start += rel_end + 1;
    }

    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        return parts;
    }

    let base_dir = PathBuf::from(&parts[0]);
    parts
        .into_iter()
        .skip(1)
        .map(|name| base_dir.join(name).to_string_lossy().into_owned())
        .collect()
}

/// Open a native Windows Explorer single-file picker dialog without changing process CWD.
pub fn pick_local_file_dialog(title: &str) -> Option<String> {
    let mut file_buf = vec![0u16; 32768];
    let title_w = to_wide_null(title);
    let filter_w: Vec<u16> = "所有文件 (*.*)\0*.*\0\0".encode_utf16().collect();

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND::default(),
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if !ok.as_bool() {
        return None;
    }
    parse_multiselect_wide_buffer(&file_buf).into_iter().next()
}

/// Open a native Windows Explorer multi-file picker dialog (`OFN_ALLOWMULTISELECT | OFN_EXPLORER`).
pub fn pick_local_files_dialog(title: &str) -> Vec<String> {
    let mut file_buf = vec![0u16; 65536];
    let title_w = to_wide_null(title);
    let filter_w: Vec<u16> = "所有文件 (*.*)\0*.*\0\0".encode_utf16().collect();

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND::default(),
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_EXPLORER
            | OFN_ALLOWMULTISELECT
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if !ok.as_bool() {
        return Vec::new();
    }
    parse_multiselect_wide_buffer(&file_buf)
}

/// Open the modern Windows Explorer folder picker dialog (`IFileOpenDialog` + `FOS_PICKFOLDERS`).
pub fn pick_local_folder_dialog(title: &str) -> Option<String> {
    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let should_uninit = init_hr.is_ok();

        let result = (|| -> Option<String> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .ok()?;
            let title_w = to_wide_null(title);
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

            if dialog.Show(None).is_err() {
                return None;
            }
            let item = dialog.GetResult().ok()?;
            let path_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = path_pwstr.to_string().ok();
            CoTaskMemFree(Some(path_pwstr.0 as *const _));
            path_str
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_and_multi_file_ofn_buffers() {
        let single: Vec<u16> = "D:\\docs\\report.pdf\0\0".encode_utf16().collect();
        assert_eq!(
            parse_multiselect_wide_buffer(&single),
            vec!["D:\\docs\\report.pdf".to_string()]
        );

        let multi: Vec<u16> = "D:\\docs\0a.txt\0中文文档.docx\0\0"
            .encode_utf16()
            .collect();
        assert_eq!(
            parse_multiselect_wide_buffer(&multi),
            vec![
                "D:\\docs\\a.txt".to_string(),
                "D:\\docs\\中文文档.docx".to_string()
            ]
        );
    }
}
