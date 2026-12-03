use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::platform::{self, StreamHotkey};

use crate::overlay_manager::{OVERLAY_LABEL, destroy_overlay_window};
use crate::state::{ActiveOverlaySession, AppState};
use crate::stream_manager::stop_managed_stream;

#[tauri::command]
pub async fn trigger_overlay_hotkey(
    app: AppHandle,
    hotkey: StreamHotkey,
) -> Result<(), String> {
    let (is_preview, target_pid) = {
        let state = app.state::<AppState>();
        let preview = state
            .active_session
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.is_preview_mode))
            .unwrap_or(true);
        let pid = state
            .managed_stream
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|p| p.pid));
        (preview, pid)
    };

    if hotkey == StreamHotkey::QuitStream {
        if is_preview {
            destroy_overlay_window(&app)?;
        } else {
            stop_managed_stream(&app).await?;
        }
        return Ok(());
    }

    if !is_preview {
        tokio::task::spawn_blocking(move || platform::send_stream_hotkey_to_pid(target_pid, hotkey))
            .await
            .map_err(|e| format!("发送快捷键任务异常: {e}"))??;
    }

    if hotkey == StreamHotkey::ToggleFullscreen {
        let updated = {
            let state = app.state::<AppState>();
            let mut guard = state.active_session.lock().ok();
            guard.as_mut().and_then(|opt| {
                opt.as_mut().map(|sess| {
                    sess.is_windowed = !sess.is_windowed;
                    sess.pixel_aligned = !sess.is_windowed;
                    sess.clone()
                })
            })
        };
        if let Some(sess) = updated {
            let _ = app.emit_to(OVERLAY_LABEL, "overlay://session-update", sess);
        }
    }

    Ok(())
}

#[tauri::command]
pub async fn set_overlay_click_through(app: AppHandle, ignore: bool) -> Result<(), String> {
    if let Some(ov) = app.get_webview_window(OVERLAY_LABEL) {
        ov.set_ignore_cursor_events(ignore)
            .map_err(|e| format!("设置悬浮条穿透失败: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn set_overlay_pinned(pinned: bool) -> Result<(), String> {
    crate::overlay_manager::set_overlay_pinned(pinned);
    Ok(())
}

#[tauri::command]
pub async fn get_overlay_session_state(
    app: AppHandle,
) -> Result<ActiveOverlaySession, String> {
    let state = app.state::<AppState>();
    let guard = state
        .active_session
        .lock()
        .map_err(|_| "State lock poisoned".to_string())?;
    Ok(guard.clone().unwrap_or_default())
}
