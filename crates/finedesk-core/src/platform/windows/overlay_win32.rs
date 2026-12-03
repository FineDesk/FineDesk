use std::ffi::c_void;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAP_VIRTUAL_KEY_TYPE, MapVirtualKeyW, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_F1, VK_F2, VK_HOME, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU,
    VK_Q, VK_S, VK_SHIFT, VK_X,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, GetWindowThreadProcessId,
    HWND_TOPMOST, IsWindowVisible, PostMessageW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, WM_CLOSE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::BOOL;

use crate::platform::StreamHotkey;

/// Configure a Tauri overlay window HWND as a topmost tool window.
/// Note: We intentionally do NOT set `WS_EX_NOACTIVATE` because WebView2/Chromium can swallow
/// React button clicks and Windows blocks `SetForegroundWindow(moonlight_hwnd)` from non-foreground
/// callers. Instead, hover/show/raise calls use `SWP_NOACTIVATE` so peeking never steals focus,
/// and button clicks immediately re-focus Moonlight before injecting hotkeys.
pub fn configure_overlay_hwnd(hwnd_raw: isize) -> Result<(), String> {
    if hwnd_raw == 0 {
        return Err("Invalid null HWND".to_string());
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);

    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = (current | (WS_EX_TOPMOST.0 as isize) | (WS_EX_TOOLWINDOW.0 as isize))
            & !(windows::Win32::UI::WindowsAndMessaging::WS_EX_NOACTIVATE.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);

        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        )
        .map_err(|e| format!("SetWindowPos(HWND_TOPMOST) failed: {e}"))?;
    }
    Ok(())
}

/// Re-assert `HWND_TOPMOST` above borderless fullscreen DX11/SDL windows (e.g. Moonlight)
/// without activating or stealing keyboard focus.
pub fn raise_overlay_topmost(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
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

fn is_vk_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

/// Physical OS-level hotkey check (works regardless of IME, focus, or Moonlight LL keyboard hook):
/// - `Ctrl + Alt + Shift + Q` -> `Some("quit")`
/// - `Ctrl + Alt + Home` -> `Some("show_overlay")`
pub fn poll_physical_stream_hotkey() -> Option<&'static str> {
    let ctrl = is_vk_down(VK_CONTROL);
    let alt = is_vk_down(VK_MENU);
    if !(ctrl && alt) {
        return None;
    }
    if is_vk_down(VK_SHIFT) && is_vk_down(VK_Q) {
        return Some("quit");
    }
    if is_vk_down(VK_HOME) {
        return Some("show_overlay");
    }
    None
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

fn make_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAP_VIRTUAL_KEY_TYPE(0)) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    if matches!(vk, VK_HOME) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }

    // Populate BOTH `wVk` and `wScan` so both Windows WM_KEYDOWN/WM_SYSKEYDOWN and SDL2/SDL3
    // raw scancode & modifier state (`SDL_GetModState`) register the chord reliably.
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_inputs_checked(inputs: &[INPUT], phase: &str) -> Result<(), String> {
    let input_size = std::mem::size_of::<INPUT>() as i32;
    let sent = unsafe { SendInput(inputs, input_size) };
    if sent != inputs.len() as u32 {
        return Err(format!(
            "SendInput({phase}) only sent {sent}/{} events (possible UIPI mismatch)",
            inputs.len()
        ));
    }
    Ok(())
}

/// Focus the target Moonlight PID window (if given) and inject a staged
/// `LCtrl + LAlt + LShift + <Key>` chord so SDL/Moonlight & Sunshine reliably capture it.
pub fn send_stream_hotkey_to_pid(target_pid: Option<u32>, hotkey: StreamHotkey) -> Result<(), String> {
    if let Some(pid) = target_pid {
        if focus_window_by_pid(pid) {
            thread::sleep(Duration::from_millis(60));
        }
    }
    send_stream_hotkey(hotkey)
}

/// Inject staged `LCtrl + LAlt + LShift + <Key>` chord into foreground stream window.
pub fn send_stream_hotkey(hotkey: StreamHotkey) -> Result<(), String> {
    let target_vk = match hotkey {
        StreamHotkey::SwitchMonitor1 => VK_F1,
        StreamHotkey::SwitchMonitor2 => VK_F2,
        StreamHotkey::ToggleFullscreen => VK_X,
        StreamHotkey::ToggleStatsOverlay => VK_S,
        StreamHotkey::QuitStream => VK_Q,
    };

    // Stage 1: Hold modifiers down so SDL updates `SDL_GetModState()` cleanly
    let mods_down = [
        make_key_input(VK_LCONTROL, false),
        make_key_input(VK_LMENU, false),
        make_key_input(VK_LSHIFT, false),
    ];
    send_inputs_checked(&mods_down, "mods_down")?;
    thread::sleep(Duration::from_millis(30));

    // Stage 2: Press & hold target key (`F1` / `F2` / `S` / `Q`)
    let key_down = [make_key_input(target_vk, false)];
    send_inputs_checked(&key_down, "key_down")?;
    thread::sleep(Duration::from_millis(60));

    // Stage 3: Release target key first, then release modifiers
    let key_up = [make_key_input(target_vk, true)];
    send_inputs_checked(&key_up, "key_up")?;
    thread::sleep(Duration::from_millis(25));

    let mods_up = [
        make_key_input(VK_LSHIFT, true),
        make_key_input(VK_LMENU, true),
        make_key_input(VK_LCONTROL, true),
    ];
    send_inputs_checked(&mods_up, "mods_up")?;

    Ok(())
}
