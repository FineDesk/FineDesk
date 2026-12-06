use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const STARTUP_APPROVED_SUBKEY: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const AUTOSTART_VALUE_NAME: PCWSTR = w!("FineDesk");
pub const AUTOSTART_MINIMIZED_FLAG: &str = "--minimized";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoStartStatus {
    pub enabled: bool,
    pub matches_current_exe: bool,
    pub starts_minimized: bool,
    #[serde(default)]
    pub blocked_by_task_manager: bool,
    #[serde(default)]
    pub running_from_temp_dir: bool,
    pub registered_command: Option<String>,
    pub current_exe_path: String,
}

/// Detect whether FineDesk is being launched directly out of an archive preview / Windows `%TEMP%`
/// folder (e.g. double-clicking `FineDesk.exe` inside a `.zip` without extracting first).
/// Registering an ephemeral temp exe path into `HKCU\...\Run` would break on next reboot.
pub fn is_ephemeral_temp_exe_path(exe_path: &Path) -> bool {
    let lower = exe_path.to_string_lossy().to_ascii_lowercase();
    if lower.contains(r"\appdata\local\temp\")
        || lower.contains(r"\inetcache\")
        || lower.contains(r"\rar$ex")
        || lower.contains(r"\7zo")
        || lower.contains(r"\wzse")
        || lower.contains(r"\temp\temp1_")
    {
        return true;
    }
    if let Ok(temp_dir) = std::env::var("TEMP").or_else(|_| std::env::var("TMP")) {
        let t = temp_dir.trim().trim_end_matches('\\').to_ascii_lowercase();
        if !t.is_empty() && lower.starts_with(&format!("{t}\\")) {
            return true;
        }
    }
    false
}

/// Windows Task Manager stores a 12-byte binary flag in `Explorer\StartupApproved\Run`:
/// odd first byte (`0x03`, `0x07`, ...) means disabled by user/Task Manager; even (`0x02`) means enabled.
pub fn startup_approved_bytes_indicate_disabled(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|b| (b & 1) == 1)
}

fn read_startup_approved_disabled() -> bool {
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            STARTUP_APPROVED_SUBKEY,
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if status.is_err() {
        return false;
    }

    let mut data_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            AUTOSTART_VALUE_NAME,
            None,
            Some(&mut data_type),
            None,
            Some(&mut byte_len),
        )
    };
    if q1.is_err() || byte_len == 0 || byte_len > 256 {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return false;
    }

    let mut buf = vec![0u8; byte_len as usize];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            AUTOSTART_VALUE_NAME,
            None,
            Some(&mut data_type),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if q2.is_err() {
        return false;
    }
    startup_approved_bytes_indicate_disabled(&buf)
}

fn clear_startup_approved_disable_override() {
    let mut hkey = HKEY::default();
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            STARTUP_APPROVED_SUBKEY,
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open_status.is_ok() {
        let _ = unsafe { RegDeleteValueW(hkey, AUTOSTART_VALUE_NAME) };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn format_autostart_command(exe_path: &Path, start_minimized: bool) -> String {
    let exe = exe_path.to_string_lossy();
    if start_minimized {
        format!("\"{exe}\" {AUTOSTART_MINIMIZED_FLAG}")
    } else {
        format!("\"{exe}\"")
    }
}

pub fn extract_exe_from_command(cmd: &str) -> String {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest).trim().to_string()
    } else {
        trimmed
            .split_whitespace()
            .next()
            .unwrap_or(trimmed)
            .trim()
            .to_string()
    }
}

pub fn command_matches_exe(cmd: &str, exe_path: &Path) -> bool {
    let reg_exe = extract_exe_from_command(cmd);
    if reg_exe.is_empty() {
        return false;
    }
    let cur = exe_path.to_string_lossy();
    reg_exe.eq_ignore_ascii_case(cur.trim())
}

pub fn command_has_minimized_flag(cmd: &str) -> bool {
    cmd.split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case(AUTOSTART_MINIMIZED_FLAG) || tok.eq_ignore_ascii_case("--autostart"))
}

fn read_autostart_command_from_registry() -> Option<String> {
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if status.is_err() {
        return None;
    }

    let mut data_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            AUTOSTART_VALUE_NAME,
            None,
            Some(&mut data_type),
            None,
            Some(&mut byte_len),
        )
    };
    if q1.is_err() || byte_len == 0 {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            AUTOSTART_VALUE_NAME,
            None,
            Some(&mut data_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if q2.is_err() {
        return None;
    }

    let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = std::ffi::OsString::from_wide(&buf[..nul_pos])
        .to_string_lossy()
        .trim()
        .to_string();
    if text.is_empty() { None } else { Some(text) }
}

pub fn probe_windows_autostart() -> AutoStartStatus {
    let exe_path = std::env::current_exe().unwrap_or_default();
    let registered_command = read_autostart_command_from_registry();
    let enabled = registered_command.is_some();
    let matches_current_exe = registered_command
        .as_deref()
        .is_some_and(|cmd| command_matches_exe(cmd, &exe_path));
    let starts_minimized = registered_command
        .as_deref()
        .is_some_and(command_has_minimized_flag);

    let blocked_by_task_manager = enabled && read_startup_approved_disabled();
    let running_from_temp_dir = is_ephemeral_temp_exe_path(&exe_path);

    AutoStartStatus {
        enabled,
        matches_current_exe,
        starts_minimized,
        blocked_by_task_manager,
        running_from_temp_dir,
        registered_command,
        current_exe_path: exe_path.to_string_lossy().into_owned(),
    }
}

/// Enable or disable per-user Windows auto-start (`HKCU\...\Run\FineDesk`, zero UAC required).
pub fn set_windows_autostart(enabled: bool, start_minimized: bool) -> Result<AutoStartStatus, String> {
    if enabled {
        let exe_path = std::env::current_exe()
            .map_err(|e| format!("无法获取当前程序路径: {e}"))?;
        let command = format_autostart_command(&exe_path, start_minimized);
        let wide = to_wide_null(&command);

        let mut hkey = HKEY::default();
        let create_status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if create_status.is_err() {
            return Err(format!("打开当前用户开机启动注册表失败: {create_status:?}"));
        }

        let bytes = unsafe {
            std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2)
        };
        let set_status = unsafe {
            RegSetValueExW(
                hkey,
                AUTOSTART_VALUE_NAME,
                Some(0),
                REG_SZ,
                Some(bytes),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if set_status.is_err() {
            return Err(format!("写入开机自启注册表项失败: {set_status:?}"));
        }
        clear_startup_approved_disable_override();
    } else {
        let mut hkey = HKEY::default();
        let open_status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if open_status.is_ok() {
            let del_status = unsafe { RegDeleteValueW(hkey, AUTOSTART_VALUE_NAME) };
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            if del_status.is_err() && del_status != ERROR_FILE_NOT_FOUND {
                return Err(format!("移除开机自启注册表项失败: {del_status:?}"));
            }
        }
    }

    Ok(probe_windows_autostart())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn formats_and_matches_quoted_autostart_command() {
        let p = PathBuf::from(r"D:\FineDesk\FineDesk App\FineDesk.exe");
        let cmd = format_autostart_command(&p, true);
        assert_eq!(cmd, r#""D:\FineDesk\FineDesk App\FineDesk.exe" --minimized"#);
        assert!(command_matches_exe(&cmd, &p));
        assert!(command_matches_exe(
            &cmd,
            &PathBuf::from(r"d:\finedesk\finedesk app\finedesk.exe")
        ));
        assert!(command_has_minimized_flag(&cmd));

        let visible_cmd = format_autostart_command(&p, false);
        assert_eq!(visible_cmd, r#""D:\FineDesk\FineDesk App\FineDesk.exe""#);
        assert!(!command_has_minimized_flag(&visible_cmd));
    }

    #[test]
    fn probes_hkcu_autostart_safely_without_uac() {
        let st = probe_windows_autostart();
        assert!(!st.current_exe_path.is_empty());
    }

    #[test]
    fn detects_windows_startup_approved_disabled_bytes() {
        assert!(startup_approved_bytes_indicate_disabled(&[
            0x03, 0x00, 0x00, 0x00, 0xEE, 0x5E, 0xFA, 0xDB, 0x4E, 0x7D, 0xDD, 0x01
        ]));
        assert!(!startup_approved_bytes_indicate_disabled(&[
            0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
        ]));
        assert!(!startup_approved_bytes_indicate_disabled(&[]));
    }

    #[test]
    fn detects_ephemeral_archive_temp_exe_paths() {
        assert!(is_ephemeral_temp_exe_path(Path::new(
            r"C:\Users\alice\AppData\Local\Temp\Rar$EXa1234.5678\FineDesk\FineDesk.exe"
        )));
        assert!(is_ephemeral_temp_exe_path(Path::new(
            r"C:\Users\alice\AppData\Local\Temp\Temp1_FineDesk.zip\FineDesk\FineDesk.exe"
        )));
        assert!(!is_ephemeral_temp_exe_path(Path::new(
            r"D:\FineDesk\FineDesk.exe"
        )));
    }
}
