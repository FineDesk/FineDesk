use std::ffi::c_void;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE, MAP_VIRTUAL_KEY_TYPE, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_F1,
    VK_F2, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_Q, VK_S,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, GetWindowThreadProcessId,
    HWND_TOPMOST, IsWindowVisible, PostMessageW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, WM_CLOSE, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::BOOL;

use crate::platform::StreamHotkey;

/// Configure a Tauri overlay window HWND so clicking buttons on it never steals
/// foreground focus away from Moonlight's borderless fullscreen stream window.
pub fn configure_overlay_hwnd(hwnd_raw: isize) -> Result<(), String> {
    if hwnd_raw == 0 {
        return Err("Invalid null HWND".to_string());
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);

    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = current
            | (WS_EX_TOPMOST.0 as isize)
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_NOACTIVATE.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);

        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )
        .map_err(|e| format!("SetWindowPos(HWND_TOPMOST) failed: {e}"))?;
    }
    Ok(())
}

pub fn get_cursor_pos() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

struct FindPidCtx {
    target_pid: u32,
    found_hwnd: Option<HWND>,
}

unsafe extern "system" fn enum_windows_by_pid(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut FindPidCtx) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == ctx.target_pid && unsafe { IsWindowVisible(hwnd).as_bool() } {
        ctx.found_hwnd = Some(hwnd);
        return BOOL(0); // stop enumeration
    }
    BOOL(1)
}

fn find_visible_window_for_pid(pid: u32) -> Option<HWND> {
    let mut ctx = FindPidCtx {
        target_pid: pid,
        found_hwnd: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_by_pid),
            LPARAM(&mut ctx as *mut FindPidCtx as isize),
        );
    }
    ctx.found_hwnd
}

pub fn focus_window_by_pid(pid: u32) -> bool {
    if let Some(hwnd) = find_visible_window_for_pid(pid) {
        unsafe { SetForegroundWindow(hwnd).as_bool() }
    } else {
        false
    }
}

pub fn close_window_by_pid(pid: u32) -> bool {
    if let Some(hwnd) = find_visible_window_for_pid(pid) {
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok() }
    } else {
        false
    }
}

fn make_scancode_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAP_VIRTUAL_KEY_TYPE(0)) } as u16;
    let mut flags = KEYEVENTF_SCANCODE;
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }

    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan,
                dwFlags: KEYBD_EVENT_FLAGS(flags.0),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Focus the target Moonlight PID window (if given) and inject hardware-scancode
/// `Ctrl + Alt + Shift + <Key>` combo so SDL/Moonlight reliably captures it.
pub fn send_stream_hotkey_to_pid(target_pid: Option<u32>, hotkey: StreamHotkey) -> Result<(), String> {
    if let Some(pid) = target_pid {
        if focus_window_by_pid(pid) {
            thread::sleep(Duration::from_millis(35));
        }
    }
    send_stream_hotkey(hotkey)
}

/// Inject hardware-scancode `Ctrl + Alt + Shift + <Key>` combo into foreground stream window.
pub fn send_stream_hotkey(hotkey: StreamHotkey) -> Result<(), String> {
    let target_vk = match hotkey {
        StreamHotkey::SwitchMonitor1 => VK_F1,
        StreamHotkey::SwitchMonitor2 => VK_F2,
        StreamHotkey::ToggleStatsOverlay => VK_S,
        StreamHotkey::QuitStream => VK_Q,
    };

    let down_seq = [
        make_scancode_key_input(VK_LCONTROL, false),
        make_scancode_key_input(VK_LMENU, false),
        make_scancode_key_input(VK_LSHIFT, false),
        make_scancode_key_input(target_vk, false),
    ];
    let up_seq = [
        make_scancode_key_input(target_vk, true),
        make_scancode_key_input(VK_LSHIFT, true),
        make_scancode_key_input(VK_LMENU, true),
        make_scancode_key_input(VK_LCONTROL, true),
    ];

    let input_size = std::mem::size_of::<INPUT>() as i32;
    let sent_down = unsafe { SendInput(&down_seq, input_size) };
    if sent_down != down_seq.len() as u32 {
        return Err(format!(
            "SendInput(key_down) only sent {sent_down}/{} events (possible UIPI mismatch)",
            down_seq.len()
        ));
    }

    // Brief hold so SDL/Moonlight keyboard polling reliably registers the 4-key chord
    thread::sleep(Duration::from_millis(35));

    let sent_up = unsafe { SendInput(&up_seq, input_size) };
    if sent_up != up_seq.len() as u32 {
        return Err(format!(
            "SendInput(key_up) only sent {sent_up}/{} events",
            up_seq.len()
        ));
    }

    Ok(())
}
