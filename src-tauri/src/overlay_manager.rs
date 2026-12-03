use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::state::{ActiveOverlaySession, AppState};
use crate::stream_manager::stop_managed_stream;

pub const OVERLAY_LABEL: &str = "overlay";
const OVERLAY_WIDTH: f64 = 640.0;
const OVERLAY_HEIGHT: f64 = 56.0;

static OVERLAY_WATCHER_GEN: AtomicU64 = AtomicU64::new(0);

fn raise_window_topmost(ov: &tauri::WebviewWindow) {
    let _ = ov.set_always_on_top(true);
    #[cfg(windows)]
    {
        if let Ok(hwnd) = ov.hwnd() {
            finedesk_core::platform::raise_overlay_topmost(hwnd.0 as isize);
        }
    }
}

/// Spawn or re-expand the top-center trigger overlay bar and start a single authoritative
/// watcher task that handles:
/// 1) Re-asserting `HWND_TOPMOST` above borderless fullscreen Moonlight
/// 2) Expanding smoothly when cursor enters the top-center 8px trigger zone
/// 3) Collapsing & enabling click-through after 3.5 seconds idle (zero JS/Rust desync)
/// 4) Physical OS-level hotkey fallback (`Ctrl+Alt+Shift+Q` to quit, `Ctrl+Alt+Home` to reveal)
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
        *guard = Some(session.clone());
    }

    let screen_width = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.size().width as f64 / m.scale_factor())
        .unwrap_or(1920.0);
    let pos_x = ((screen_width - OVERLAY_WIDTH) / 2.0).max(0.0);

    let win = if let Some(existing) = app.get_webview_window(OVERLAY_LABEL) {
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
    let fallback_right = (pos_x + OVERLAY_WIDTH) as i32;

    tauri::async_runtime::spawn(async move {
        let mut expanded = true;
        // Give Moonlight ~4s to finish opening fullscreen while overlay stays visible on top
        let mut last_active = tokio::time::Instant::now() + Duration::from_millis(800);
        let mut tick_idx: u32 = 0;
        let mut quit_triggered = false;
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

            // 1. Re-assert HWND_TOPMOST periodically during initial 12s so Moonlight's newly
            //    created DX11 borderless fullscreen window never buries our overlay bar.
            if tick_idx <= 240 && tick_idx % 10 == 0 {
                raise_window_topmost(&ov);
            }

            // 2. Physical OS-level hotkey fallback (works even if Moonlight/IME swallows keys)
            let is_live_stream = {
                let st = app_handle.state::<AppState>();
                st.active_session
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| !s.is_preview_mode))
                    .unwrap_or(false)
            };
            if let Some(action) = finedesk_core::platform::poll_physical_stream_hotkey() {
                match action {
                    "quit" if is_live_stream && !quit_triggered => {
                        quit_triggered = true;
                        let h_quit = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = stop_managed_stream(&h_quit).await;
                        });
                        break;
                    }
                    "show_overlay" => {
                        last_active = tokio::time::Instant::now() + Duration::from_secs(2);
                        expanded = true;
                        raise_window_topmost(&ov);
                        let _ = ov.set_ignore_cursor_events(false);
                        let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
                        continue;
                    }
                    _ => {}
                }
            }

            // 3. Cursor top-center trigger zone (physical DPI pixels)
            let (left, right, height) = match (ov.outer_position(), ov.outer_size()) {
                (Ok(pos), Ok(size)) => (pos.x, pos.x + size.width as i32, size.height as i32),
                _ => (fallback_left, fallback_right, OVERLAY_HEIGHT as i32),
            };
            if let Some((cx, cy)) = finedesk_core::platform::get_cursor_position() {
                let in_top_trigger = cy <= 8 && cx >= (left - 50) && cx <= (right + 50);
                let in_expanded_zone =
                    expanded && cy <= (height + 24) && cx >= (left - 24) && cx <= (right + 24);

                if in_top_trigger || in_expanded_zone {
                    last_active = tokio::time::Instant::now();
                    if !expanded {
                        expanded = true;
                        raise_window_topmost(&ov);
                        let _ = ov.set_ignore_cursor_events(false);
                        let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", true);
                    }
                } else if expanded
                    && tokio::time::Instant::now().saturating_duration_since(last_active)
                        >= Duration::from_millis(3200)
                {
                    expanded = false;
                    let _ = ov.set_ignore_cursor_events(true);
                    let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay://hover-state", false);
                }
            } else if expanded && tick_idx >= 70 {
                // Fallback only if `GetCursorPos` is denied (e.g. non-interactive session)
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
