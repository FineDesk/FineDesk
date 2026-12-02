use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::state::{ActiveOverlaySession, AppState};

pub const OVERLAY_LABEL: &str = "overlay";
const OVERLAY_WIDTH: f64 = 520.0;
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

    // Start lightweight top-center 1px trigger watcher for this overlay lifecycle
    let app_handle = app.clone();
    let trigger_left = pos_x as i32;
    let trigger_right = (pos_x + OVERLAY_WIDTH) as i32;
    tauri::async_runtime::spawn(async move {
        let mut expanded = false;
        let mut ticker = tokio::time::interval(Duration::from_millis(45));
        loop {
            ticker.tick().await;
            let Some(ov) = app_handle.get_webview_window(OVERLAY_LABEL) else {
                break;
            };
            if let Some((cx, cy)) = finedesk_core::platform::get_cursor_position() {
                let in_top_trigger = cy <= 2 && cx >= trigger_left && cx <= trigger_right;
                let in_expanded_zone =
                    expanded && cy <= (OVERLAY_HEIGHT as i32 + 12) && cx >= trigger_left && cx <= trigger_right;
                let should_expand = in_top_trigger || in_expanded_zone;

                if should_expand != expanded {
                    expanded = should_expand;
                    let _ = ov.set_ignore_cursor_events(!expanded);
                    let _ = ov.emit("overlay://hover-state", expanded);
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
