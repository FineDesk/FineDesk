use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::engines::installer::{default_moonlight_runtime_dir, inspect_moonlight_runtime};
use finedesk_core::engines::moonlight::{
    build_pair_launch_spec, build_quit_launch_spec, build_stream_launch_spec,
    ensure_portable_config,
};
use finedesk_core::engines::negotiator::negotiate_stream_config;
use finedesk_core::engines::tailscale::ping_tailscale_peer;
use finedesk_core::model::{DeviceCard, StreamLaunchConfig};
use finedesk_core::platform::{self, StreamHotkey};

use crate::overlay_manager::{OVERLAY_LABEL, destroy_overlay_window, spawn_overlay_window};
use crate::state::{ActiveOverlaySession, AppState, ManagedStreamProcess};

#[derive(Debug, Clone, Serialize)]
pub struct StreamStateEvent {
    pub streaming: bool,
    pub host_name: Option<String>,
    pub host_ip: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairLaunchInfo {
    pub host: String,
    pub pin: String,
}

/// Launch a real managed Moonlight stream session with:
/// 1) Automated hardware negotiation (1:1 alignment, FPS ceiling clamp, HEVC 4:4:4)
/// 2) Portable INI sync preserving existing paired host certificates
/// 3) WorkingDirectory-bound `Moonlight.exe stream ...` spawn
/// 4) Automatic top-edge 1px overlay spawn + live Tailscale P2P/DERP latency watcher
pub async fn start_managed_stream(
    app: &AppHandle,
    card: DeviceCard,
) -> Result<StreamLaunchConfig, String> {
    let runtime_dir = default_moonlight_runtime_dir();
    let rt_status = inspect_moonlight_runtime(&runtime_dir);
    if !rt_status.ready {
        return Err("MOONLIGHT_NOT_READY".to_string());
    }

    // Check if a stream is already active
    {
        let state = app.state::<AppState>();
        let mut guard = state
            .managed_stream
            .lock()
            .map_err(|_| "状态锁异常".to_string())?;
        if let Some(existing) = guard.as_mut() {
            if existing.child.try_wait().ok().flatten().is_none() {
                return Err(format!("当前正在连接 {}，请先断开再发起新连接。", existing.host_name));
            }
            *guard = None;
        }
    }

    let local_gpus = platform::probe_gpus();
    let local_displays = platform::probe_displays();
    let native_res = local_displays
        .iter()
        .find(|d| d.is_primary)
        .or_else(|| local_displays.first())
        .map(|d| (d.current_width, d.current_height));

    let cfg = negotiate_stream_config(&card, &local_gpus, native_res);
    ensure_portable_config(&runtime_dir, &cfg)
        .map_err(|e| format!("写入 Moonlight 便携配置失败: {e}"))?;

    let spec = build_stream_launch_spec(&runtime_dir, &cfg);
    let child = Command::new(&spec.executable)
        .current_dir(&spec.working_dir)
        .args(&spec.args)
        .spawn()
        .map_err(|e| format!("启动 Moonlight 失败: {e}"))?;
    let pid = child.id();

    let session = ActiveOverlaySession {
        host_name: card.name.clone(),
        host_ip: cfg.host.clone(),
        connection_kind: "direct_p2p".into(),
        latency_ms: None,
        resolution_label: format!("{}x{}", cfg.width, cfg.height),
        fps: cfg.fps,
        bitrate_mbps: cfg.bitrate_kbps / 1000,
        is_preview_mode: false,
    };

    {
        let state = app.state::<AppState>();
        let mut guard = state
            .managed_stream
            .lock()
            .map_err(|_| "状态锁异常".to_string())?;
        *guard = Some(ManagedStreamProcess {
            child,
            pid,
            host_name: card.name.clone(),
            host_ip: cfg.host.clone(),
            runtime_dir: runtime_dir.clone(),
        });
    }

    let _ = spawn_overlay_window(app, session);
    let _ = app.emit(
        "stream://state-changed",
        StreamStateEvent {
            streaming: true,
            host_name: Some(card.name.clone()),
            host_ip: Some(cfg.host.clone()),
        },
    );

    // Spawn lifecycle monitor: exits overlay when Moonlight exits + refreshes live P2P RTT
    let app_handle = app.clone();
    let host_ip = cfg.host.clone();
    tauri::async_runtime::spawn(async move {
        let mut tick_count: u32 = 0;
        let mut interval = tokio::time::interval(Duration::from_millis(500));
        loop {
            interval.tick().await;
            tick_count = tick_count.wrapping_add(1);

            let still_running = {
                let state = app_handle.state::<AppState>();
                let mut guard = match state.managed_stream.lock() {
                    Ok(g) => g,
                    Err(_) => break,
                };
                match guard.as_mut() {
                    Some(proc_info) if proc_info.pid == pid => {
                        match proc_info.child.try_wait() {
                            Ok(Some(_)) => {
                                *guard = None;
                                false
                            }
                            Ok(None) => true,
                            Err(_) => {
                                *guard = None;
                                false
                            }
                        }
                    }
                    _ => false,
                }
            };

            if !still_running {
                let _ = destroy_overlay_window(&app_handle);
                let _ = app_handle.emit(
                    "stream://state-changed",
                    StreamStateEvent {
                        streaming: false,
                        host_name: None,
                        host_ip: None,
                    },
                );
                if let Some(main_win) = app_handle.get_webview_window("main") {
                    let _ = main_win.unminimize();
                    let _ = main_win.set_focus();
                }
                break;
            }

            // Every ~6 seconds (and immediately on tick 2), refresh live Tailscale P2P/DERP RTT
            if tick_count == 2 || tick_count % 12 == 0 {
                let target = host_ip.clone();
                if let Ok(ping) =
                    tokio::task::spawn_blocking(move || ping_tailscale_peer(&target)).await
                {
                    if ping.reachable {
                        let updated = {
                            let state = app_handle.state::<AppState>();
                            let mut guard = state.active_session.lock().ok();
                            guard.as_mut().and_then(|opt| {
                                if let Some(sess) = opt.as_mut() {
                                    sess.connection_kind = ping.connection_kind.clone();
                                    sess.latency_ms = ping.latency_ms;
                                    Some(sess.clone())
                                } else {
                                    None
                                }
                            })
                        };
                        if let Some(sess) = updated {
                            if let Some(ov) = app_handle.get_webview_window(OVERLAY_LABEL) {
                                let _ = ov.emit("overlay://session-update", sess);
                            }
                        }
                    }
                }
            }
        }
    });

    Ok(cfg)
}

/// Gracefully terminate the active Moonlight stream so Sunshine triggers its 1.5s display revert.
pub async fn stop_managed_stream(app: &AppHandle) -> Result<(), String> {
    let target_info: Option<(u32, String, PathBuf)> = {
        let state = app.state::<AppState>();
        let guard = state
            .managed_stream
            .lock()
            .map_err(|_| "状态锁异常".to_string())?;
        guard
            .as_ref()
            .map(|p| (p.pid, p.host_ip.clone(), p.runtime_dir.clone()))
    };

    if let Some((pid, host_ip, runtime_dir)) = target_info {
        // 1. Prefer safe Ctrl+Alt+Shift+Q so Moonlight & Sunshine cleanly revert display mode
        let _ = platform::send_stream_hotkey_to_pid(Some(pid), StreamHotkey::QuitStream);
        tokio::time::sleep(Duration::from_millis(1600)).await;

        let mut exited = check_exited(app, pid);

        // 2. Fallback: WM_CLOSE + `Moonlight.exe quit <host>`
        if !exited {
            let _ = platform::close_window_by_pid(pid);
            let quit_spec = build_quit_launch_spec(&runtime_dir, &host_ip);
            let _ = Command::new(&quit_spec.executable)
                .current_dir(&quit_spec.working_dir)
                .args(&quit_spec.args)
                .spawn();
            tokio::time::sleep(Duration::from_millis(1200)).await;
            exited = check_exited(app, pid);
        }

        // 3. Final safeguard: terminate stuck child process
        if !exited {
            let state = app.state::<AppState>();
            if let Ok(mut guard) = state.managed_stream.lock() {
                if let Some(mut proc_info) = guard.take() {
                    let _ = proc_info.child.kill();
                }
            }
        }
    }

    let _ = destroy_overlay_window(app);
    let _ = app.emit(
        "stream://state-changed",
        StreamStateEvent {
            streaming: false,
            host_name: None,
            host_ip: None,
        },
    );
    Ok(())
}

fn check_exited(app: &AppHandle, pid: u32) -> bool {
    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.managed_stream.lock() {
        if let Some(proc_info) = guard.as_mut() {
            if proc_info.pid == pid {
                if proc_info.child.try_wait().ok().flatten().is_some() {
                    *guard = None;
                    return true;
                }
                return false;
            }
        }
    }
    true
}

/// Launch `Moonlight.exe pair <host> --pin <4-digit>` with WorkingDirectory bound to portable folder.
pub fn start_pairing_session(host: &str) -> Result<PairLaunchInfo, String> {
    let runtime_dir = default_moonlight_runtime_dir();
    let rt_status = inspect_moonlight_runtime(&runtime_dir);
    if !rt_status.ready {
        return Err("MOONLIGHT_NOT_READY".to_string());
    }

    // Generate deterministic-free 4-digit PIN from system clock nanos
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(4219);
    let pin = format!("{:04}", (nanos % 9000) + 1000);

    let spec = build_pair_launch_spec(&runtime_dir, host, Some(&pin));
    Command::new(&spec.executable)
        .current_dir(&spec.working_dir)
        .args(&spec.args)
        .spawn()
        .map_err(|e| format!("启动配对流程失败: {e}"))?;

    Ok(PairLaunchInfo {
        host: host.trim().to_string(),
        pin,
    })
}
