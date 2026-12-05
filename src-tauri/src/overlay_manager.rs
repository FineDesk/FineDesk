use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, LogicalSize, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::state::{ActiveOverlaySession, AppState};
use crate::stream_manager::stop_managed_stream;

pub const OVERLAY_LABEL: &str = "overlay";
const OVERLAY_WIDTH: f64 = 640.0;
const OVERLAY_HEIGHT: f64 = 52.0;
const OVERLAY_VOICE_HEIGHT: f64 = 178.0;

static OVERLAY_WATCHER_GEN: AtomicU64 = AtomicU64::new(0);
static OVERLAY_PINNED: AtomicBool = AtomicBool::new(false);
static OVERLAY_VOICE_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn overlay_width_for_displays(display_count: u8) -> f64 {
    match display_count {
        0..=2 => 600.0,
        3..=4 => 680.0,
        _ => 760.0,
    }
}

pub fn resize_overlay_for_displays(app: &AppHandle, display_count: u8) {
    let Some(ov) = app.get_webview_window(OVERLAY_LABEL) else {
        return;
    };
    let width = overlay_width_for_displays(display_count);
    let height = if OVERLAY_VOICE_ACTIVE.load(Ordering::SeqCst) {
        OVERLAY_VOICE_HEIGHT
    } else {
        OVERLAY_HEIGHT
    };
    let screen_width = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.size().width as f64 / m.scale_factor())
        .unwrap_or(1920.0);
    let pos_x = ((screen_width - width) / 2.0).max(0.0);
    let _ = ov.set_size(LogicalSize::new(width, height));
    let _ = ov.set_position(tauri::LogicalPosition::new(pos_x, 0.0));
}

pub fn set_overlay_pinned(pinned: bool) {
    OVERLAY_PINNED.store(pinned, Ordering::SeqCst);
}

pub fn set_overlay_voice_active(app: &AppHandle, active: bool) -> Result<(), String> {
    OVERLAY_VOICE_ACTIVE.store(active, Ordering::SeqCst);
    let Some(ov) = app.get_webview_window(OVERLAY_LABEL) else {
        return Err("顶边悬浮条当前未打开".to_string());
    };
    let target_h = if active {
        OVERLAY_VOICE_HEIGHT
    } else {
        OVERLAY_HEIGHT
    };
    let _ = ov.set_size(LogicalSize::new(OVERLAY_WIDTH, target_h));
    if active {
        let _ = ov.set_ignore_cursor_events(false);
        let _ = ov.show();
        raise_window_topmost(&ov);
        let _ = ov.set_focus();
        let _ = app.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
        let _ = app.emit_to(OVERLAY_LABEL, "overlay://voice-mode", true);
    } else {
        let _ = app.emit_to(OVERLAY_LABEL, "overlay://voice-mode", false);
        let target_pid = app
            .state::<AppState>()
            .managed_stream
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|p| p.pid));
        if let Some(pid) = target_pid {
            let _ = finedesk_core::platform::focus_window_by_pid(pid);
        }
    }
    Ok(())
}

fn raise_window_topmost(ov: &tauri::WebviewWindow) {
    let _ = ov.set_always_on_top(true);
    #[cfg(windows)]
    {
        if let Ok(hwnd) = ov.hwnd() {
            finedesk_core::platform::raise_overlay_topmost(hwnd.0 as isize);
        }
    }
}

/// Spawn or re-expand the top-center control overlay bar and run a single authoritative watcher:
/// 1) Keeps `HWND_TOPMOST` continuously asserted during active streaming so DX11 borderless
///    fullscreen Moonlight never buries the top pull-tab handle or expanded control bar.
/// 2) Stays expanded for 6 seconds on stream start (past Moonlight's 2-3s connection splash)
///    before tucking into a visible sleek top-center pull-tab handle (unless pinned).
/// 3) Expands smoothly when cursor hits the top-center 10px trigger zone (or `Ctrl+Alt+Home`).
/// 4) Provides OS-level physical `Ctrl+Alt+Shift+Q` quit fallback via `GetAsyncKeyState`.
pub fn spawn_overlay_window(
    app: &AppHandle,
    session: ActiveOverlaySession,
) -> Result<(), String> {
    OVERLAY_PINNED.store(false, Ordering::SeqCst);
    OVERLAY_VOICE_ACTIVE.store(false, Ordering::SeqCst);
    {
        let state = app.state::<AppState>();
        let mut guard = state
            .active_session
            .lock()
            .map_err(|_| "State lock poisoned".to_string())?;
        *guard = Some(session.clone());
    }

    let initial_width = overlay_width_for_displays(session.remote_display_count);
    let screen_width = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.size().width as f64 / m.scale_factor())
        .unwrap_or(1920.0);
    let pos_x = ((screen_width - initial_width) / 2.0).max(0.0);

    let win = if let Some(existing) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = existing.set_size(LogicalSize::new(initial_width, OVERLAY_HEIGHT));
        let _ = existing.set_position(tauri::LogicalPosition::new(pos_x, 0.0));
        let _ = existing.set_ignore_cursor_events(false);
        let _ = existing.show();
        raise_window_topmost(&existing);
        let _ = app.emit_to(OVERLAY_LABEL, "overlay://session-update", session);
        let _ = app.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
        existing
    } else {
        let created =
            WebviewWindowBuilder::new(app, OVERLAY_LABEL, WebviewUrl::App("overlay.html".into()))
                .title("FineDesk Overlay")
                .inner_size(initial_width, OVERLAY_HEIGHT)
                .position(pos_x, 0.0)
                .decorations(false)
                .transparent(true)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .focused(false)
                .shadow(false)
                .build()
                .map_err(|e| format!("创建顶边悬浮条窗口失败: {e}"))?;

        #[cfg(windows)]
        {
            if let Ok(hwnd) = created.hwnd() {
                let _ = finedesk_core::platform::configure_overlay_window_native(hwnd.0 as isize);
            }
        }
        created
    };

    let _ = win.set_ignore_cursor_events(false);
    raise_window_topmost(&win);

    let my_gen = OVERLAY_WATCHER_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let app_handle = app.clone();
    let fallback_left = pos_x as i32;
    let fallback_right = (pos_x + initial_width) as i32;

    tauri::async_runtime::spawn(async move {
        let mut expanded = true;
        // Stay visibly open for 6 seconds after launch so user clearly sees the live bar
        // AFTER Moonlight's 2-3s startup splash completes.
        let mut last_active = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut tick_idx: u32 = 0;
        let mut ticker = tokio::time::interval(Duration::from_millis(50));

        loop {
            ticker.tick().await;
            if OVERLAY_WATCHER_GEN.load(Ordering::SeqCst) != my_gen {
                break;
            }
            let Some(ov) = app_handle.get_webview_window(OVERLAY_LABEL) else {
                break;
            };
            tick_idx = tick_idx.wrapping_add(1);

            let is_live_stream = {
                let st = app_handle.state::<AppState>();
                st.active_session
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| !s.is_preview_mode))
                    .unwrap_or(false)
            };

            // 1. Keep HWND_TOPMOST continuously asserted during live streaming (every 0.5s in first
            //    15s, then every 1.5s) so Moonlight DX11 DirectFlip never buries our top pull-tab.
            if (tick_idx <= 300 && tick_idx % 10 == 0) || (is_live_stream && tick_idx % 30 == 0) {
                raise_window_topmost(&ov);
            }

            // 2. Physical OS-level hotkey fallback (works regardless of IME or Moonlight hook)
            if let Some(action) = finedesk_core::platform::poll_physical_stream_hotkey() {
                match action {
                    "quit" if is_live_stream => {
                        let h_quit = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = stop_managed_stream(&h_quit).await;
                        });
                        break;
                    }
                    "show_overlay" => {
                        last_active = tokio::time::Instant::now() + Duration::from_secs(3);
                        expanded = true;
                        raise_window_topmost(&ov);
                        let _ = ov.set_ignore_cursor_events(false);
                        let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
                        continue;
                    }
                    "toggle_mic" => {
                        let app_mic = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let next = !crate::commands::overlay::is_remote_mic_active();
                            let _ = crate::commands::overlay::toggle_remote_mic_passthrough(
                                app_mic, next,
                            )
                            .await;
                        });
                        last_active = tokio::time::Instant::now() + Duration::from_secs(2);
                        expanded = true;
                        raise_window_topmost(&ov);
                        let _ = ov.set_ignore_cursor_events(false);
                        let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
                        tokio::time::sleep(Duration::from_millis(320)).await;
                        continue;
                    }
                    "voice_input" => {
                        let next_voice = !OVERLAY_VOICE_ACTIVE.load(Ordering::SeqCst);
                        last_active = tokio::time::Instant::now() + Duration::from_secs(5);
                        expanded = true;
                        let _ = set_overlay_voice_active(&app_handle, next_voice);
                        if next_voice {
                            tauri::async_runtime::spawn(async {
                                tokio::time::sleep(Duration::from_millis(180)).await;
                                let _ = tokio::task::spawn_blocking(
                                    finedesk_core::platform::trigger_windows_voice_typing,
                                )
                                .await;
                            });
                        }
                        tokio::time::sleep(Duration::from_millis(320)).await;
                        continue;
                    }
                    _ => {}
                }
            }

            // 3. Cursor top-center trigger zone (physical DPI pixels)
            let pinned = OVERLAY_PINNED.load(Ordering::SeqCst)
                || OVERLAY_VOICE_ACTIVE.load(Ordering::SeqCst);
            let (left, right, height) = match (ov.outer_position(), ov.outer_size()) {
                (Ok(pos), Ok(size)) => (pos.x, pos.x + size.width as i32, size.height as i32),
                _ => (fallback_left, fallback_right, OVERLAY_HEIGHT as i32),
            };
            if let Some((cx, cy)) = finedesk_core::platform::get_cursor_position() {
                // Tight trigger zone matching only the visible top-center capsule (minimizes dual-cursor area)
                let in_top_trigger = cy <= 6 && cx >= left && cx <= right;
                let in_expanded_zone =
                    expanded && cy <= (height + 8) && cx >= left && cx <= right;

                if pinned || in_top_trigger || in_expanded_zone {
                    last_active = tokio::time::Instant::now();
                    if !expanded {
                        expanded = true;
                        raise_window_topmost(&ov);
                        let _ = ov.set_ignore_cursor_events(false);
                        let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
                    }
                } else if expanded
                    && tokio::time::Instant::now().saturating_duration_since(last_active)
                        >= Duration::from_millis(1100)
                {
                    expanded = false;
                    let _ = ov.set_ignore_cursor_events(true);
                    let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", false);
                    // Return focus cleanly to Moonlight so local system cursor disappears immediately
                    let target_pid = app_handle
                        .state::<AppState>()
                        .managed_stream
                        .lock()
                        .ok()
                        .and_then(|g| g.as_ref().map(|p| p.pid));
                    if let Some(pid) = target_pid {
                        let _ = finedesk_core::platform::focus_window_by_pid(pid);
                    }
                }
            } else if !pinned && expanded && tick_idx >= 120 {
                // Fallback only if `GetCursorPos` is denied (non-interactive session)
                expanded = false;
                let _ = ov.set_ignore_cursor_events(true);
                let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", false);
            }
        }
    });

    Ok(())
}

pub fn destroy_overlay_window(app: &AppHandle) -> Result<(), String> {
    OVERLAY_WATCHER_GEN.fetch_add(1, Ordering::SeqCst);
    OVERLAY_PINNED.store(false, Ordering::SeqCst);
    OVERLAY_VOICE_ACTIVE.store(false, Ordering::SeqCst);
    if let Some(win) = app.get_webview_window(OVERLAY_LABEL) {
        win.close()
            .map_err(|e| format!("关闭顶边悬浮条失败: {e}"))?;
    }
    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.active_session.lock() {
        *guard = None;
    }
    Ok(())
}
