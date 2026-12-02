use std::fs;
use std::path::PathBuf;

use tauri::AppHandle;

use finedesk_core::engines::negotiator::negotiate_stream_config;
use finedesk_core::engines::tailscale::query_local_tailscale;
use finedesk_core::model::{DeviceCard, StreamLaunchConfig, TailscaleStatus};
use finedesk_core::platform;

use crate::overlay_manager::{destroy_overlay_window, spawn_overlay_window};
use crate::state::ActiveOverlaySession;

/// Portable data file next to executable (`finedesk-data/devices.json`), avoiding C: clutter.
fn devices_store_path() -> PathBuf {
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("finedesk-data").join("devices.json")
}

#[tauri::command]
pub async fn load_saved_devices() -> Result<Vec<DeviceCard>, String> {
    let path = devices_store_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("读取设备列表失败: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("解析设备列表失败: {e}"))
}

#[tauri::command]
pub async fn save_devices(cards: Vec<DeviceCard>) -> Result<(), String> {
    let path = devices_store_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败: {e}"))?;
    }
    let json = serde_json::to_string_pretty(&cards)
        .map_err(|e| format!("序列化设备列表失败: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("保存设备列表失败: {e}"))
}

#[tauri::command]
pub async fn negotiate_card_launch(card: DeviceCard) -> Result<StreamLaunchConfig, String> {
    let local_gpus = platform::probe_gpus();
    let local_displays = platform::probe_displays();
    let native_res = local_displays
        .iter()
        .find(|d| d.is_primary)
        .or_else(|| local_displays.first())
        .map(|d| (d.current_width, d.current_height));

    Ok(negotiate_stream_config(&card, &local_gpus, native_res))
}

#[tauri::command]
pub async fn get_tailscale_status() -> Result<TailscaleStatus, String> {
    Ok(query_local_tailscale())
}

#[tauri::command]
pub async fn open_overlay_preview(
    app: AppHandle,
    card: Option<DeviceCard>,
) -> Result<(), String> {
    let session = match card {
        Some(c) => ActiveOverlaySession {
            host_name: c.name,
            host_ip: c.tailscale_ip,
            connection_kind: "direct_p2p".into(),
            latency_ms: Some(11),
            resolution_label: format!("{}x{}", c.preferred_width, c.preferred_height),
            fps: c.target_fps.min(c.host_max_refresh_hz.max(60)),
            bitrate_mbps: c.bitrate_kbps / 1000,
            is_preview_mode: true,
        },
        None => ActiveOverlaySession::default(),
    };
    spawn_overlay_window(&app, session)
}

#[tauri::command]
pub async fn close_overlay_preview(app: AppHandle) -> Result<(), String> {
    destroy_overlay_window(&app)
}
