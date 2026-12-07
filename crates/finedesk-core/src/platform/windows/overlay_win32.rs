use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, POINT, WPARAM,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent,
    WaitForSingleObject,
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ProcessIdToSessionId(dwProcessId: u32, pSessionId: *mut u32) -> i32;
}
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAP_VIRTUAL_KEY_TYPE,
    MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_F1, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6,
    VK_H, VK_HOME, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_M, VK_MENU, VK_Q, VK_RETURN, VK_S, VK_SHIFT, VK_V, VK_X,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetCursorPos, GetWindow,
    GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, HICON, HWND_TOPMOST, ICON_BIG,
    ICON_SMALL, IsIconic, IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG, SW_HIDE, SW_RESTORE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SendMessageTimeoutW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    ShowWindow, WM_CLOSE, WM_SETICON, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::{BOOL, PCWSTR};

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
/// - `Ctrl + Alt + Shift + V` -> `Some("voice_input")`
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
    if is_vk_down(VK_SHIFT) && is_vk_down(VK_M) {
        return Some("toggle_mic");
    }
    if is_vk_down(VK_SHIFT) && is_vk_down(VK_V) {
        return Some("voice_input");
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

/// Cached process-lifetime FineDesk `(HICON_BIG, HICON_SMALL)` extracted once from our own exe
/// so cross-process `WM_SETICON` handles remain valid for the entire remote session.
fn cached_finedesk_icons() -> Option<(isize, isize)> {
    static ICONS: OnceLock<Option<(isize, isize)>> = OnceLock::new();
    *ICONS.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let wide: Vec<u16> = exe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut big = HICON::default();
        let mut small = HICON::default();
        let count = unsafe {
            ExtractIconExW(
                PCWSTR(wide.as_ptr()),
                0,
                Some(&mut big),
                Some(&mut small),
                1,
            )
        };
        if count == 0 || (big.0.is_null() && small.0.is_null()) {
            return None;
        }
        let big_raw = if !big.0.is_null() {
            big.0 as isize
        } else {
            small.0 as isize
        };
        let small_raw = if !small.0.is_null() {
            small.0 as isize
        } else {
            big.0 as isize
        };
        Some((big_raw, small_raw))
    })
}

struct RebrandCtx {
    target_pid: u32,
    desired_title: String,
    desired_wide: Vec<u16>,
    icons: Option<(isize, isize)>,
    matched: usize,
}

unsafe extern "system" fn enum_rebrand_pid_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut RebrandCtx) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid != ctx.target_pid {
        return BOOL(1);
    }
    // Only rebrand top-level unowned windows (skip IME/tooltip/child helper windows)
    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
        .ok()
        .is_some_and(|h| !h.0.is_null());
    if has_owner {
        return BOOL(1);
    }
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let mut title_buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut title_buf) } as usize;
    let cur_title = String::from_utf16_lossy(&title_buf[..len]);
    if !visible && cur_title.is_empty() {
        return BOOL(1);
    }

    ctx.matched += 1;
    if cur_title != ctx.desired_title {
        unsafe {
            let _ = SetWindowTextW(hwnd, PCWSTR(ctx.desired_wide.as_ptr()));
        }
    }
    if let Some((big, small)) = ctx.icons {
        unsafe {
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(big),
                SMTO_ABORTIFHUNG,
                150,
                None,
            );
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(small),
                SMTO_ABORTIFHUNG,
                150,
                None,
            );
            // ICON_SMALL2 (2) ensures Windows Alt+Tab and taskbar hover thumbnails use our icon
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_SETICON,
                WPARAM(2),
                LPARAM(small),
                SMTO_ABORTIFHUNG,
                150,
                None,
            );
        }
    }
    BOOL(1)
}

/// Replace the window title bar, Alt+Tab label, and taskbar icon of a managed remote-viewer
/// process with FineDesk's own title and embedded `F` icon.
pub fn rebrand_window_by_pid(pid: u32, title: &str) -> bool {
    let desired_wide: Vec<u16> = std::ffi::OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut ctx = RebrandCtx {
        target_pid: pid,
        desired_title: title.to_string(),
        desired_wide,
        icons: cached_finedesk_icons(),
        matched: 0,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_rebrand_pid_windows),
            LPARAM(&mut ctx as *mut RebrandCtx as isize),
        );
    }
    ctx.matched > 0
}

struct HideCtx {
    target_pid: u32,
    hidden: usize,
}

unsafe extern "system" fn enum_hide_pid_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut HideCtx) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid != ctx.target_pid {
        return BOOL(1);
    }
    if unsafe { IsWindowVisible(hwnd).as_bool() } {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        ctx.hidden += 1;
    }
    BOOL(1)
}

/// Immediately hide any visible Qt/GUI window spawned by a headless background helper process
/// (e.g. `Moonlight.exe pair`) so third-party branding or error dialogs never flash to the user.
pub fn hide_windows_by_pid(pid: u32) -> usize {
    let mut ctx = HideCtx {
        target_pid: pid,
        hidden: 0,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_hide_pid_windows),
            LPARAM(&mut ctx as *mut HideCtx as isize),
        );
    }
    ctx.hidden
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
        StreamHotkey::SwitchMonitor3 => VK_F3,
        StreamHotkey::SwitchMonitor4 => VK_F4,
        StreamHotkey::SwitchMonitor5 => VK_F5,
        StreamHotkey::SwitchMonitor6 => VK_F6,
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

fn make_unicode_key_input(code_unit: u16, key_up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: code_unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn build_unicode_inputs(text: &str, press_enter: bool) -> (Vec<INPUT>, usize) {
    let mut inputs = Vec::with_capacity(text.len() * 2 + 2);
    let mut char_count = 0usize;

    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        char_count += 1;
        if ch == '\n' {
            inputs.push(make_key_input(VK_RETURN, false));
            inputs.push(make_key_input(VK_RETURN, true));
            continue;
        }
        let mut utf16 = [0u16; 2];
        for unit in ch.encode_utf16(&mut utf16) {
            inputs.push(make_unicode_key_input(*unit, false));
            inputs.push(make_unicode_key_input(*unit, true));
        }
    }

    if press_enter {
        inputs.push(make_key_input(VK_RETURN, false));
        inputs.push(make_key_input(VK_RETURN, true));
    }

    (inputs, char_count)
}

/// Inject UTF-8 text (Chinese, punctuation, English, Emoji, newlines) directly into the active
/// foreground window cursor on Windows via `SendInput(KEYEVENTF_UNICODE)`.
/// Does NOT touch or overwrite the user's clipboard and bypasses remote IME layout mismatches.
pub fn inject_unicode_text(text: &str, press_enter: bool) -> Result<usize, String> {
    let (inputs, char_count) = build_unicode_inputs(text, press_enter);
    if inputs.is_empty() {
        return Ok(0);
    }

    // Send in bounded batches so long paragraphs never overflow the Windows input event queue.
    const BATCH_EVENTS: usize = 64;
    for (idx, chunk) in inputs.chunks(BATCH_EVENTS).enumerate() {
        send_inputs_checked(chunk, "unicode_text")?;
        if idx > 0 || inputs.len() > BATCH_EVENTS {
            thread::sleep(Duration::from_millis(4));
        }
    }
    Ok(char_count)
}

pub struct SingleInstanceGuard {
    handle: isize,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.handle as *mut c_void));
            }
            self.handle = 0;
        }
    }
}

struct FindFineDeskWinCtx {
    self_pid: u32,
    found_hwnd: Option<HWND>,
}

unsafe extern "system" fn enum_finedesk_main_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut FindFineDeskWinCtx) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || pid == ctx.self_pid {
        return BOOL(1);
    }
    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
        .ok()
        .is_some_and(|h| !h.0.is_null());
    if has_owner {
        return BOOL(1);
    }
    let mut buf = [0u16; 128];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..len]);
    if title == "FineDesk" {
        ctx.found_hwnd = Some(hwnd);
        return BOOL(0);
    }
    BOOL(1)
}

fn focus_existing_finedesk_window(activate_window: bool) -> bool {
    let mut ctx = FindFineDeskWinCtx {
        self_pid: std::process::id(),
        found_hwnd: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_finedesk_main_window),
            LPARAM(&mut ctx as *mut FindFineDeskWinCtx as isize),
        );
    }
    let Some(hwnd) = ctx.found_hwnd else {
        return false;
    };
    if activate_window {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
    }
    true
}

const SHOW_EVENT_NAME: &str = "Local\\FineDesk_ShowMainWindow_v1\0";

fn signal_existing_show_event(activate_window: bool) -> bool {
    let wide: Vec<u16> = SHOW_EVENT_NAME.encode_utf16().collect();
    let Ok(ev) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(wide.as_ptr())) }) else {
        return false;
    };
    if ev.0.is_null() {
        return false;
    }
    if activate_window {
        unsafe {
            let _ = SetEvent(ev);
        }
    }
    unsafe {
        let _ = CloseHandle(ev);
    }
    true
}

/// Start a zero-CPU background listener for `Local\FineDesk_ShowMainWindow_v1` so a second
/// FineDesk launch wakes up the running instance's own Tauri `win.show() / set_focus()` path
/// (guaranteeing WebView2 `SetIsVisible(TRUE)` even after `--minimized` boot or hide-to-tray).
pub fn spawn_single_instance_wakeup_listener<F>(on_wake: F)
where
    F: Fn() + Send + 'static,
{
    let wide: Vec<u16> = SHOW_EVENT_NAME.encode_utf16().collect();
    let Ok(ev) = (unsafe { CreateEventW(None, false, false, PCWSTR(wide.as_ptr())) }) else {
        return;
    };
    if ev.0.is_null() {
        return;
    }
    let raw_handle = ev.0 as isize;
    let _ = thread::Builder::new()
        .name("finedesk-tray-wake".to_string())
        .spawn(move || {
            let handle = HANDLE(raw_handle as *mut c_void);
            loop {
                let res = unsafe { WaitForSingleObject(handle, INFINITE) };
                if res.0 != 0 {
                    break;
                }
                on_wake();
            }
            unsafe {
                let _ = CloseHandle(handle);
            }
        });
}

/// Pure decision predicate for zombie cleanup:
/// NEVER kills self, NEVER kills Session 0 (`--service` LocalSystem daemon),
/// NEVER kills processes in a different Windows session, and NEVER kills `--service` or `--elevated-apply` helpers.
fn is_killable_zombie_process(
    pid: u32,
    self_pid: u32,
    session_id: u32,
    self_session_id: u32,
    command_line: Option<&str>,
) -> bool {
    if pid == 0 || pid == self_pid {
        return false;
    }
    if session_id == 0 {
        return false;
    }
    if self_session_id != 0 && session_id != self_session_id {
        return false;
    }
    if let Some(cmd) = command_line {
        let lower = cmd.to_ascii_lowercase();
        if lower.contains("--service") || lower.contains("--elevated-apply") {
            return false;
        }
    }
    true
}

fn find_same_session_zombie_pids(exe_name: &str, self_pid: u32, self_session_id: u32) -> Vec<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // Try CIM first so we inspect exact CommandLine (`--service`, `--elevated-apply`) + ProcessId.
    let escaped = exe_name.replace('\'', "''");
    let ps_script = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='{}'\" | ForEach-Object {{ \"$($_.ProcessId)`t$($_.SessionId)`t$($_.CommandLine)\" }}",
        escaped
    );
    if let Ok(out) = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut pids = Vec::new();
            for line in text.lines() {
                let mut parts = line.splitn(3, '\t');
                let Some(pid) = parts.next().and_then(|s| s.trim().parse::<u32>().ok()) else {
                    continue;
                };
                let cim_sid = parts
                    .next()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .unwrap_or(0);
                let cmdline = parts.next();

                let mut real_sid = 0u32;
                let sid = if unsafe { ProcessIdToSessionId(pid, &mut real_sid) } != 0 {
                    real_sid
                } else {
                    cim_sid
                };
                if is_killable_zombie_process(pid, self_pid, sid, self_session_id, cmdline) {
                    pids.push(pid);
                }
            }
            return pids;
        }
    }

    // Fallback: tasklist CSV + ProcessIdToSessionId (never kills Session 0!)
    let Ok(out) = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH", "/FI", &format!("IMAGENAME eq {exe_name}")])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut pids = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split("\",\"").collect();
        if cols.len() < 2 {
            continue;
        }
        let pid_str = cols[1].trim_matches('"').trim();
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let mut sid = 0u32;
        if unsafe { ProcessIdToSessionId(pid, &mut sid) } == 0 {
            continue;
        }
        if is_killable_zombie_process(pid, self_pid, sid, self_session_id, None) {
            pids.push(pid);
        }
    }
    pids
}

/// Ensure only one interactive FineDesk GUI instance holds the WebView2 `EBWebView` data directory:
/// - If no other instance exists -> acquires named mutex and returns `Some(guard)`.
/// - If another instance is alive (wakeup event OR live/tray-hidden `FineDesk` window) ->
///   signals its native Tauri wakeup event + focuses its window when `activate_if_existing` is true,
///   and returns `None` (caller exits 0).
/// - If a headless zombie process is stuck holding the mutex/WebView2 lock before setup ->
///   cleans up ONLY interactive-session zombie GUI processes (strictly protecting Session 0
///   `--service` and `--elevated-apply` helpers) so the new launch succeeds cleanly.
pub fn acquire_single_instance_or_focus_existing(
    activate_if_existing: bool,
) -> Option<SingleInstanceGuard> {
    let mutex_name: Vec<u16> = "Local\\FineDesk_SingleInstance_v1\0"
        .encode_utf16()
        .collect();

    let try_create = || -> (HANDLE, bool) {
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) }
            .unwrap_or(HANDLE::default());
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        (handle, existed)
    };

    let (handle, existed) = try_create();
    if handle.0.is_null() {
        return Some(SingleInstanceGuard { handle: 0 });
    }
    if !existed {
        return Some(SingleInstanceGuard {
            handle: handle.0 as isize,
        });
    }

    // Another instance holds the mutex. Prefer native wakeup event (works reliably even when
    // hidden in tray / booted with `--minimized`), supplemented by direct Win32 window focus.
    for attempt in 0..3 {
        let woke_event = signal_existing_show_event(activate_if_existing);
        let focused_win = focus_existing_finedesk_window(activate_if_existing);
        if woke_event || focused_win {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return None;
        }
        if attempt < 2 {
            thread::sleep(Duration::from_millis(400));
        }
    }

    // No visible/minimized FineDesk window exists after grace period -> headless zombie detected!
    // Clean up ONLY same-session GUI zombie process(es); NEVER kill Session 0 `--service` or `--elevated-apply`.
    unsafe {
        let _ = CloseHandle(handle);
    }
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_name) = exe_path.file_name().and_then(|n| n.to_str()) {
            use std::os::windows::process::CommandExt;
            let my_pid = std::process::id();
            let mut my_session_id = 0u32;
            let _ = unsafe { ProcessIdToSessionId(my_pid, &mut my_session_id) };
            let zombie_pids = find_same_session_zombie_pids(exe_name, my_pid, my_session_id);
            for zpid in &zombie_pids {
                let _ = std::process::Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &zpid.to_string()])
                    .creation_flags(0x0800_0000)
                    .output();
            }
            if !zombie_pids.is_empty() {
                thread::sleep(Duration::from_millis(450));
            }
        }
    }

    let (retry_handle, _) = try_create();
    Some(SingleInstanceGuard {
        handle: retry_handle.0 as isize,
    })
}

/// Trigger the local client PC's native Windows 10/11 Voice Typing (`Win + H`) popover
/// so the user can dictate Chinese/English with built-in Microsoft speech recognition
/// without installing any virtual audio drivers or third-party cloud API keys.
pub fn trigger_windows_voice_typing() -> Result<(), String> {
    let win_down = [make_key_input(VK_LWIN, false)];
    send_inputs_checked(&win_down, "win_h_win_down")?;
    thread::sleep(Duration::from_millis(25));

    let h_down = [make_key_input(VK_H, false)];
    send_inputs_checked(&h_down, "win_h_h_down")?;
    thread::sleep(Duration::from_millis(35));

    let h_up = [make_key_input(VK_H, true)];
    send_inputs_checked(&h_up, "win_h_h_up")?;
    thread::sleep(Duration::from_millis(20));

    let win_up = [make_key_input(VK_LWIN, true)];
    send_inputs_checked(&win_up, "win_h_win_up")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_unicode_sendinput_events_for_cjk_newline_and_emoji() {
        // "你好\nA😀" -> 2 CJK (4 events) + 1 newline (2 VK_RETURN) + 1 ASCII (2 events) + 1 surrogate-pair emoji (4 events) + enter (2 VK_RETURN) = 14 events
        let (inputs, chars) = build_unicode_inputs("你好\r\nA😀", true);
        assert_eq!(chars, 5);
        assert_eq!(inputs.len(), 14);
        unsafe {
            assert_eq!(inputs[0].Anonymous.ki.wVk, VIRTUAL_KEY(0));
            assert_eq!(inputs[0].Anonymous.ki.wScan, '你' as u16);
            assert_eq!(inputs[0].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(inputs[1].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
            assert_eq!(inputs[4].Anonymous.ki.wVk, VK_RETURN);
            assert_eq!(inputs[12].Anonymous.ki.wVk, VK_RETURN);
        }
    }

    #[test]
    fn zombie_cleanup_protects_session0_service_and_elevated_helpers() {
        // Never kill self
        assert!(!is_killable_zombie_process(100, 100, 1, 1, Some("FineDesk.exe")));
        // Never kill Session 0 (`--service` daemon)
        assert!(!is_killable_zombie_process(200, 100, 0, 1, Some("FineDesk.exe --service")));
        assert!(!is_killable_zombie_process(201, 100, 0, 1, None));
        // Never kill another user session
        assert!(!is_killable_zombie_process(202, 100, 2, 1, Some("FineDesk.exe")));
        // Never kill `--service` or `--elevated-apply` even if command line is probed in same session
        assert!(!is_killable_zombie_process(203, 100, 1, 1, Some(r#""D:\FineDesk\FineDesk.exe" --service"#)));
        assert!(!is_killable_zombie_process(204, 100, 1, 1, Some(r#""D:\FineDesk\FineDesk.exe" --elevated-apply "C:\plan.json""#)));
        // Same-session headless GUI zombie IS eligible
        assert!(is_killable_zombie_process(205, 100, 1, 1, Some(r#""D:\FineDesk\FineDesk.exe" --minimized"#)));
        assert!(is_killable_zombie_process(206, 100, 1, 1, None));
    }
}
