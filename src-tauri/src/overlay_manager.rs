use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::state::{ActiveOverlaySession, AppState};

pub const OVERLAY_LABEL: &str = "overlay";
const OVERLAY_WIDTH: f64 = 640.0;
const OVERLAY_HEIGHT: f64 = 56.0;

/// Spawn or re-show the top-center 1px trigger overlay bar without stealing focus
/// from the fullscreen Moonlight window.
pub fn spawn_overlay_window(
    app: &AppHandle,
    session: ActiveOverlaySession,
) -> Result<(), String> {
    {
        let state = app.state::<AppState>();
        let mut guard = state
            .active_session
            .lock()
            .map_err(|_| "State lock poisoned".to_string())?;
        *guard = Some(session);
    }

    if let Some(existing) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = existing.show();
        return Ok(());
    }

    // Center horizontally at y = 0 on primary monitor
    let screen_width = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.size().width as f64 / m.scale_factor())
        .unwrap_or(1920.0);
    let pos_x = ((screen_width - OVERLAY_WIDTH) / 2.0).max(0.0);

    let win = WebviewWindowBuilder::new(app, OVERLAY_LABEL, WebviewUrl::App("overlay.html".into()))
        .title("FineDesk Overlay")
        .inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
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
        if let Ok(hwnd) = win.hwnd() {
            let _ = finedesk_core::platform::configure_overlay_window_native(hwnd.0 as isize);
        }
    }

    // Start lightweight top-center 1px trigger watcher with 3-second idle fade-out auto-collapse.
    // Uses physical `outer_position()` + `outer_size()` so cursor hit-testing matches Win32
    // `GetCursorPos()` 1:1 across 100% / 125% / 150% / 200% DPI scaling.
    let app_handle = app.clone();
    let fallback_left = pos_x as i32;
    let fallback_right = (pos_x + OVERLAY_WIDTH) as i32;
    tauri::async_runtime::spawn(async move {
        let mut expanded = true;
        // Include ~600ms grace so WebView2 mounts before the 3-second initial display finishes
        let mut last_active = tokio::time::Instant::now() + Duration::from_millis(600);
        let mut ticker = tokio::time::interval(Duration::from_millis(50));
        loop {
            ticker.tick().await;
            let Some(ov) = app_handle.get_webview_window(OVERLAY_LABEL) else {
                break;
            };
            let (left, right, height) = match (ov.outer_position(), ov.outer_size()) {
                (Ok(pos), Ok(size)) => (pos.x, pos.x + size.width as i32, size.height as i32),
                _ => (fallback_left, fallback_right, OVERLAY_HEIGHT as i32),
            };
            if let Some((cx, cy)) = finedesk_core::platform::get_cursor_position() {
                let in_top_trigger = cy <= 3 && cx >= left && cx <= right;
                let in_expanded_zone =
                    expanded && cy <= (height + 16) && cx >= left && cx <= right;

                if in_top_trigger || in_expanded_zone {
                    last_active = tokio::time::Instant::now();
                    if !expanded {
                        expanded = true;
                        let _ = ov.set_ignore_cursor_events(false);
                        let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
                    }
                } else if expanded
                    && tokio::time::Instant::now().saturating_duration_since(last_active)
                        >= Duration::from_secs(3)
                {
                    expanded = false;
                    let _ = ov.set_ignore_cursor_events(true);
                    let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", false);
                }
            }
        }
    });

    Ok(())
}

pub fn destroy_overlay_window(app: &AppHandle) -> Result<(), String> {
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
