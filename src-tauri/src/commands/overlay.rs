use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::engines::pairing_bridge::{RemoteTypeTextResponse, send_remote_type_text};
use finedesk_core::platform::{self, StreamHotkey};

use crate::overlay_manager::{OVERLAY_LABEL, destroy_overlay_window, set_overlay_voice_active};
use crate::state::{ActiveOverlaySession, AppState, load_peer_access_password};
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

#[tauri::command]
pub async fn open_overlay_voice_input(
    app: AppHandle,
    trigger_win_h: bool,
) -> Result<(), String> {
    set_overlay_voice_active(&app, true)?;
    if trigger_win_h {
        tokio::time::sleep(Duration::from_millis(140)).await;
        let _ = tokio::task::spawn_blocking(platform::trigger_windows_voice_typing).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn close_overlay_voice_input(app: AppHandle) -> Result<(), String> {
    set_overlay_voice_active(&app, false)
}

#[tauri::command]
pub async fn trigger_local_voice_typing() -> Result<(), String> {
    tokio::time::sleep(Duration::from_millis(60)).await;
    tokio::task::spawn_blocking(platform::trigger_windows_voice_typing)
        .await
        .map_err(|e| format!("唤起系统语音键入失败: {e}"))?
}

#[tauri::command]
pub async fn send_remote_voice_text(
    app: AppHandle,
    text: String,
    press_enter: bool,
    keep_open: bool,
) -> Result<RemoteTypeTextResponse, String> {
    let clean = text.trim_matches('\0').to_string();
    if clean.trim().is_empty() && !press_enter {
        return Err("请先说出或输入要发送到被控机的文字".to_string());
    }

    let (is_preview, host_ip, ephemeral_pwd, stream_pid) = {
        let state = app.state::<AppState>();
        let sess = state
            .active_session
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let (preview, ip) = match sess {
            Some(s) => (s.is_preview_mode, s.host_ip),
            None => (true, String::new()),
        };
        let (ephem, pid) = state
            .managed_stream
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .map(|p| (p.ephemeral_close_password.clone(), Some(p.pid)))
            })
            .unwrap_or((None, None));
        (preview, ip, ephem, pid)
    };

    if is_preview {
        if !keep_open {
            let _ = set_overlay_voice_active(&app, false);
        }
        return Ok(RemoteTypeTextResponse {
            status: "ok".into(),
            injected_chars: clean.chars().count(),
            message: format!("预览模式模拟发送成功（共 {} 字）", clean.chars().count()),
        });
    }

    if host_ip.trim().is_empty() {
        return Err("当前未检测到活动的远程主机会话".to_string());
    }

    let password = ephemeral_pwd
        .filter(|s| !s.trim().is_empty())
        .or_else(|| load_peer_access_password(&host_ip))
        .ok_or_else(|| {
            "本机尚未保存该主机的连接密码，请先在主界面对该电脑进行一次免密配对或导入专属码"
                .to_string()
        })?;

    if !keep_open {
        let _ = set_overlay_voice_active(&app, false);
    } else if let Some(pid) = stream_pid {
        let _ = platform::focus_window_by_pid(pid);
    }
    // Brief yield so Moonlight regains foreground focus cleanly if needed
    tokio::time::sleep(Duration::from_millis(45)).await;

    send_remote_type_text(&host_ip, &password, &clean, press_enter).await
}
