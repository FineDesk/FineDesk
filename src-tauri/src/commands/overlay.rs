use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::engines::pairing_bridge::{
    PAIRING_BRIDGE_PORT, RemoteTypeTextResponse, open_remote_mic_tcp_stream,
    send_remote_display_sync, send_remote_type_text,
};
use finedesk_core::platform::{self, StreamHotkey};

use crate::overlay_manager::{OVERLAY_LABEL, destroy_overlay_window, set_overlay_voice_active};
use crate::state::{ActiveOverlaySession, AppState, load_peer_access_password};
use crate::stream_manager::stop_managed_stream;

static ACTIVE_CLIENT_MIC_STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

#[derive(Debug, Clone, Serialize)]
pub struct MicPassthroughState {
    pub active: bool,
    pub level: u8,
    pub error: Option<String>,
}

pub fn is_remote_mic_active() -> bool {
    ACTIVE_CLIENT_MIC_STOP
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|f| !f.load(Ordering::Relaxed)))
        .unwrap_or(false)
}

pub fn stop_remote_mic_passthrough(app: &AppHandle) {
    if let Ok(mut g) = ACTIVE_CLIENT_MIC_STOP.lock() {
        if let Some(flag) = g.take() {
            flag.store(true, Ordering::SeqCst);
        }
    }
    let _ = app.emit_to(
        OVERLAY_LABEL,
        "overlay://mic-state",
        MicPassthroughState {
            active: false,
            level: 0,
            error: None,
        },
    );
}

fn hotkey_monitor_index(hotkey: StreamHotkey) -> Option<u8> {
    match hotkey {
        StreamHotkey::SwitchMonitor1 => Some(1),
        StreamHotkey::SwitchMonitor2 => Some(2),
        StreamHotkey::SwitchMonitor3 => Some(3),
        StreamHotkey::SwitchMonitor4 => Some(4),
        StreamHotkey::SwitchMonitor5 => Some(5),
        StreamHotkey::SwitchMonitor6 => Some(6),
        _ => None,
    }
}

fn parse_resolution_label(label: &str) -> Option<(u32, u32)> {
    let cleaned = label.trim().replace(['×', 'X'], "x");
    let (w_str, h_str) = cleaned.split_once('x')?;
    let w = w_str.trim().parse::<u32>().ok()?;
    let h = h_str.trim().parse::<u32>().ok()?;
    if w >= 640 && h >= 480 {
        Some((w, h))
    } else {
        None
    }
}

#[tauri::command]
pub async fn trigger_overlay_hotkey(
    app: AppHandle,
    hotkey: StreamHotkey,
) -> Result<(), String> {
    let (is_preview, target_pid, sync_target) = {
        let state = app.state::<AppState>();
        let sess_opt = state
            .active_session
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let preview = sess_opt.as_ref().map(|s| s.is_preview_mode).unwrap_or(true);
        let (pid, ephemeral_pwd) = state
            .managed_stream
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .map(|p| (Some(p.pid), p.ephemeral_close_password.clone()))
            })
            .unwrap_or((None, None));
        let sync = if !preview {
            hotkey_monitor_index(hotkey)
                .filter(|&idx| idx >= 2)
                .and_then(|mon_idx| {
                    let sess = sess_opt.as_ref()?;
                    let (w, h) = parse_resolution_label(&sess.resolution_label)?;
                    let pwd = ephemeral_pwd
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| load_peer_access_password(&sess.host_ip))?;
                    Some((sess.host_ip.clone(), pwd, mon_idx, w, h, sess.fps))
                })
        } else {
            None
        };
        (preview, pid, sync)
    };

    if hotkey == StreamHotkey::QuitStream {
        if is_preview {
            destroy_overlay_window(&app)?;
        } else {
            stop_managed_stream(&app).await?;
        }
        return Ok(());
    }

    // Best-effort secondary monitor resolution match BEFORE Sunshine switches capture target,
    // so Monitor 2..6 immediately render at 1:1 client resolution (e.g. 1080P instead of shrunk 2K).
    if let Some((host_ip, pwd, mon_idx, w, h, fps)) = sync_target {
        let _ = tokio::time::timeout(
            Duration::from_millis(1200),
            send_remote_display_sync(&host_ip, &pwd, mon_idx, w, h, fps),
        )
        .await;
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

#[tauri::command]
pub async fn get_remote_mic_state() -> Result<MicPassthroughState, String> {
    Ok(MicPassthroughState {
        active: is_remote_mic_active(),
        level: 0,
        error: None,
    })
}

/// Route A: Real-time client->host virtual microphone passthrough toggle.
/// Streams 48kHz mono 16-bit PCM via WASAPI over `:47995/v1/mic-stream` into host's VB-CABLE.
#[tauri::command]
pub async fn toggle_remote_mic_passthrough(
    app: AppHandle,
    enabled: bool,
) -> Result<MicPassthroughState, String> {
    if !enabled {
        stop_remote_mic_passthrough(&app);
        let pid = app
            .state::<AppState>()
            .managed_stream
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|p| p.pid));
        if let Some(p) = pid {
            let _ = platform::focus_window_by_pid(p);
        }
        return Ok(MicPassthroughState {
            active: false,
            level: 0,
            error: None,
        });
    }

    start_remote_mic_passthrough_inner(app, None, false).await
}

/// Silent auto-start invoked right after a remote stream connects when
/// `auto_enable_mic_on_connect` is enabled and the host reports `virtual_mic_ready == true`.
/// Checks `expected_pid` before and after connecting so a rapid disconnect never leaves mic open.
pub async fn start_remote_mic_passthrough_auto(app: AppHandle, expected_pid: u32) {
    let _ = start_remote_mic_passthrough_inner(app, Some(expected_pid), true).await;
}

fn is_permanent_mic_error(err: &str) -> bool {
    err.contains("VIRTUAL_MIC_MISSING")
        || err.contains("连接密码不正确")
        || err.contains("密码错误次数过多")
        || err.contains("版本较旧")
        || err.contains("未检测到音频输入")
        || err.contains("没有可用的麦克风")
        || err.contains("初始化录音")
}

fn sleep_interruptible(total: Duration, stop: &AtomicBool) -> bool {
    let started = Instant::now();
    while started.elapsed() < total {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    stop.load(Ordering::SeqCst)
}

fn is_expected_stream_alive(app: &AppHandle, expected_pid: Option<u32>) -> bool {
    let Some(target) = expected_pid else {
        return true;
    };
    app.state::<AppState>()
        .managed_stream
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|p| p.pid == target))
        .unwrap_or(false)
}

async fn start_remote_mic_passthrough_inner(
    app: AppHandle,
    expected_pid: Option<u32>,
    silent_auto: bool,
) -> Result<MicPassthroughState, String> {
    if !is_expected_stream_alive(&app, expected_pid) {
        return Err("远程会话已结束".to_string());
    }

    // Stop any previous capture cleanly first
    stop_remote_mic_passthrough(&app);

    let (is_preview, host_ip, ephemeral_pwd, stream_pid) = {
        let state = app.state::<AppState>();
        let sess = state.active_session.lock().ok().and_then(|g| g.clone());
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
        return Err("当前为样式预览模式，请先真实连接一台电脑后再开启麦克风透传。".to_string());
    }
    if host_ip.trim().is_empty() {
        return Err("未检测到活动远程会话".to_string());
    }

    let password = ephemeral_pwd
        .filter(|s| !s.trim().is_empty())
        .or_else(|| load_peer_access_password(&host_ip))
        .ok_or_else(|| "尚未保存该主机的连接密码，请先导入 8 位专属连接码或完成配对。".to_string())?;

    let ip_connect = host_ip.clone();
    let pwd_connect = password.clone();
    let mut tcp = tokio::task::spawn_blocking(move || {
        open_remote_mic_tcp_stream(&ip_connect, PAIRING_BRIDGE_PORT, &pwd_connect)
    })
    .await
    .map_err(|e| format!("建立麦克风通道任务异常: {e}"))??;

    // Re-check stream liveness after network handshake to prevent race on rapid disconnect
    if !is_expected_stream_alive(&app, expected_pid) {
        return Err("远程会话已结束".to_string());
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = ACTIVE_CLIENT_MIC_STOP.lock() {
        *g = Some(stop_flag.clone());
    }

    let initial_state = MicPassthroughState {
        active: true,
        level: 0,
        error: None,
    };
    let _ = app.emit_to(OVERLAY_LABEL, "overlay://mic-state", initial_state.clone());

    // When user clicked the overlay button manually, immediately return focus to Moonlight
    if !silent_auto {
        if let Some(pid) = stream_pid {
            let _ = platform::focus_window_by_pid(pid);
        }
    }

    let app_bg = app.clone();
    let worker_stop = stop_flag.clone();
    let reconnect_host = host_ip.clone();
    let reconnect_pwd = password.clone();
    let watch_pid = expected_pid.or(stream_pid);
    std::thread::spawn(move || {
        const MAX_RECONNECT_ATTEMPTS: usize = 10;
        let mut last_emit = Instant::now();
        let mut final_err: Option<String> = None;

        'mic_session: while !worker_stop.load(Ordering::SeqCst) {
            let res = platform::run_client_mic_capture(worker_stop.clone(), |frame, level| {
                tcp.write_all(frame)
                    .map_err(|e| format!("麦克风实时音频通道中断: {e}"))?;
                if last_emit.elapsed() >= Duration::from_millis(160) {
                    last_emit = Instant::now();
                    let _ = app_bg.emit_to(
                        OVERLAY_LABEL,
                        "overlay://mic-state",
                        MicPassthroughState {
                            active: true,
                            level,
                            error: None,
                        },
                    );
                }
                Ok(())
            });

            if worker_stop.load(Ordering::SeqCst) {
                break;
            }

            let err = match res {
                Ok(()) => break,
                Err(e) => e,
            };

            if !is_expected_stream_alive(&app_bg, watch_pid) {
                break;
            }
            if is_permanent_mic_error(&err) {
                final_err = Some(err);
                break;
            }

            // Transient WAN blip broke `/v1/mic-stream`: keep mic logically active and auto-reconnect
            // seamlessly (the host's generation-token preemption safely replaces the stale socket
            // without flapping Windows' default microphone).
            let _ = app_bg.emit_to(
                OVERLAY_LABEL,
                "overlay://mic-state",
                MicPassthroughState {
                    active: true,
                    level: 0,
                    error: Some("网络短暂波动，正在自动重连麦克风…".into()),
                },
            );

            let mut reconnected = false;
            for attempt in 1..=MAX_RECONNECT_ATTEMPTS {
                let backoff_ms = match attempt {
                    1 => 700,
                    2 => 1400,
                    3 => 2000,
                    _ => 3000,
                };
                if sleep_interruptible(Duration::from_millis(backoff_ms), &worker_stop) {
                    break 'mic_session;
                }
                if !is_expected_stream_alive(&app_bg, watch_pid) {
                    break 'mic_session;
                }
                match open_remote_mic_tcp_stream(
                    &reconnect_host,
                    PAIRING_BRIDGE_PORT,
                    &reconnect_pwd,
                ) {
                    Ok(new_tcp) => {
                        tcp = new_tcp;
                        reconnected = true;
                        let _ = app_bg.emit_to(
                            OVERLAY_LABEL,
                            "overlay://mic-state",
                            MicPassthroughState {
                                active: true,
                                level: 0,
                                error: None,
                            },
                        );
                        break;
                    }
                    Err(e) if is_permanent_mic_error(&e) => {
                        final_err = Some(e);
                        break 'mic_session;
                    }
                    Err(_) => {}
                }
            }

            if !reconnected {
                final_err = Some("网络波动导致麦克风断开，已自动重连多次未果，请点击麦克风图标重试。".into());
                break;
            }
        }

        let stopped_intentionally = worker_stop.swap(true, Ordering::SeqCst);
        if let Ok(mut g) = ACTIVE_CLIENT_MIC_STOP.lock() {
            if g.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &worker_stop)) {
                *g = None;
            }
        }
        let err_msg = if stopped_intentionally {
            None
        } else {
            final_err
        };
        let _ = app_bg.emit_to(
            OVERLAY_LABEL,
            "overlay://mic-state",
            MicPassthroughState {
                active: false,
                level: 0,
                error: err_msg,
            },
        );
    });

    Ok(initial_state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_overlay_resolution_labels() {
        assert_eq!(parse_resolution_label("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_resolution_label("2560×1440"), Some((2560, 1440)));
        assert_eq!(parse_resolution_label(" 3840X2160 "), Some((3840, 2160)));
        assert_eq!(parse_resolution_label("320x240"), None);
        assert_eq!(parse_resolution_label("invalid"), None);
    }

    #[test]
    fn maps_switch_monitor_hotkeys_to_indices() {
        assert_eq!(hotkey_monitor_index(StreamHotkey::SwitchMonitor1), Some(1));
        assert_eq!(hotkey_monitor_index(StreamHotkey::SwitchMonitor2), Some(2));
        assert_eq!(hotkey_monitor_index(StreamHotkey::SwitchMonitor6), Some(6));
        assert_eq!(hotkey_monitor_index(StreamHotkey::ToggleFullscreen), None);
    }

    #[test]
    fn classifies_permanent_vs_transient_mic_errors() {
        assert!(is_permanent_mic_error("VIRTUAL_MIC_MISSING: 缺少虚拟声卡"));
        assert!(is_permanent_mic_error("连接密码不正确，无法建立麦克风通道"));
        assert!(is_permanent_mic_error("被控端 FineDesk 版本较旧"));
        assert!(!is_permanent_mic_error("麦克风实时音频通道中断: broken pipe"));
        assert!(!is_permanent_mic_error("无法连接被控端 FineDesk 音频通道: timed out"));
    }
}
