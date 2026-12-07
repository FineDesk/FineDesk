use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Theme};

use finedesk_core::engines::chat::{ChatMessage, local_hms_now, send_chat_message_to_peer};
use finedesk_core::engines::file_transfer::{
    FileTransferProgress, FileUploadResponse, send_file_to_peer, summarize_local_transfer_item,
};
use finedesk_core::engines::installer::{
    MoonlightRuntimeStatus, default_moonlight_runtime_dir, download_and_install_moonlight,
    extract_moonlight_zip, inspect_moonlight_runtime, load_moonlight_component,
};
use finedesk_core::engines::moonlight::{ensure_portable_base_config, launch_emergency_rdp};
use finedesk_core::engines::negotiator::negotiate_stream_config;
use finedesk_core::engines::relay::{ShortCodeClaimResult, claim_short_code};
use finedesk_core::engines::tailscale::{
    TailscalePingResult, ping_tailscale_peer, query_local_tailscale,
};
use finedesk_core::model::{DeviceCard, StreamLaunchConfig, TailscaleStatus};
use finedesk_core::platform;

use crate::overlay_manager::{destroy_overlay_window, spawn_overlay_window};
use crate::state::{ActiveOverlaySession, AppState};
use crate::stream_manager::{
    ImportShareCodeResult, PairLaunchInfo, ParsedInvitePreview, SmartConnectResult,
    connect_via_temp_invite_flow, import_and_pair_share_code_flow, parse_and_probe_invite,
    smart_connect_flow, start_managed_stream, start_pairing_session, stop_managed_stream,
};

#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgressEvent {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub stage: String, // "downloading" | "verifying" | "extracting" | "done"
}

/// Upgrade-proof per-user devices file (`%APPDATA%/FineDesk/devices.json`, auto-migrated from
/// legacy `<exe_dir>/finedesk-data/devices.json`) so upgrading/moving FineDesk never loses cards.
fn devices_store_path() -> PathBuf {
    crate::state::config_file_path("devices.json")
}

#[tauri::command]
pub async fn set_window_theme(app: AppHandle, dark: bool) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }))
            .map_err(|e| format!("同步窗口主题失败: {e}"))?;
    }
    Ok(())
}

pub fn load_saved_devices_sync() -> Vec<DeviceCard> {
    let path = devices_store_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<DeviceCard>>(&raw).ok())
        .unwrap_or_default()
}

pub fn upsert_saved_device(card: DeviceCard) -> Result<Vec<DeviceCard>, String> {
    let path = devices_store_path();
    let mut list: Vec<DeviceCard> = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<DeviceCard>>(&raw).ok())
        .unwrap_or_default();
    if let Some(pos) = list
        .iter()
        .position(|c| c.id == card.id || c.tailscale_ip == card.tailscale_ip)
    {
        list[pos] = card;
    } else {
        list.insert(0, card);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败: {e}"))?;
    }
    let json = serde_json::to_string_pretty(&list).map_err(|e| format!("序列化设备列表失败: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("保存设备列表失败: {e}"))?;
    Ok(list)
}

#[tauri::command]
pub async fn import_and_pair_share_code(
    app: AppHandle,
    raw_text: String,
    relay_url_override: Option<String>,
) -> Result<ImportShareCodeResult, String> {
    import_and_pair_share_code_flow(&app, raw_text, relay_url_override).await
}

#[tauri::command]
pub async fn claim_relay_short_code(
    code: String,
    relay_url_override: Option<String>,
) -> Result<ShortCodeClaimResult, String> {
    let effective_url = relay_url_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::state::load_relay_settings().relay_url);
    claim_short_code(&effective_url, &code).await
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
pub async fn get_moonlight_runtime_status() -> Result<MoonlightRuntimeStatus, String> {
    let dir = default_moonlight_runtime_dir();
    Ok(inspect_moonlight_runtime(&dir))
}

#[tauri::command]
pub async fn install_moonlight_online(app: AppHandle) -> Result<MoonlightRuntimeStatus, String> {
    let dir = default_moonlight_runtime_dir();
    let app_clone = app.clone();
    download_and_install_moonlight(&dir, move |downloaded, total, stage| {
        let _ = app_clone.emit(
            "runtime://moonlight-progress",
            DownloadProgressEvent {
                downloaded_bytes: downloaded,
                total_bytes: total,
                stage: stage.to_string(),
            },
        );
    })
    .await?;

    let _ = ensure_portable_base_config(&dir);
    let _ = app.emit(
        "runtime://moonlight-progress",
        DownloadProgressEvent {
            downloaded_bytes: 1,
            total_bytes: Some(1),
            stage: "done".to_string(),
        },
    );
    Ok(inspect_moonlight_runtime(&dir))
}

#[tauri::command]
pub async fn install_moonlight_from_local_zip(
    zip_path: String,
    strict_sha256: bool,
) -> Result<MoonlightRuntimeStatus, String> {
    let dir = default_moonlight_runtime_dir();
    let expected_sha = if strict_sha256 {
        load_moonlight_component().ok().and_then(|c| c.sha256)
    } else {
        None
    };

    let zip_buf = PathBuf::from(zip_path.trim().trim_matches('"'));
    let dir_clone = dir.clone();
    tokio::task::spawn_blocking(move || {
        extract_moonlight_zip(&zip_buf, &dir_clone, expected_sha.as_deref())
    })
    .await
    .map_err(|e| format!("离线安装任务异常: {e}"))??;

    let _ = ensure_portable_base_config(&dir);
    Ok(inspect_moonlight_runtime(&dir))
}

#[tauri::command]
pub async fn smart_connect_device(
    app: AppHandle,
    card: DeviceCard,
    access_password: Option<String>,
    ask_host_approval: bool,
) -> Result<SmartConnectResult, String> {
    smart_connect_flow(&app, card, access_password, ask_host_approval).await
}

#[tauri::command]
pub async fn parse_invite_code(raw_text: String) -> Result<ParsedInvitePreview, String> {
    parse_and_probe_invite(&raw_text).await
}

#[tauri::command]
pub async fn connect_with_temp_invite(
    app: AppHandle,
    raw_text: String,
    prefer_windowed: bool,
) -> Result<StreamLaunchConfig, String> {
    connect_via_temp_invite_flow(&app, &raw_text, prefer_windowed).await
}

#[tauri::command]
pub async fn launch_managed_stream(
    app: AppHandle,
    card: DeviceCard,
) -> Result<StreamLaunchConfig, String> {
    start_managed_stream(&app, card).await
}

#[tauri::command]
pub async fn stop_active_stream(app: AppHandle) -> Result<(), String> {
    stop_managed_stream(&app).await
}

#[tauri::command]
pub async fn pair_host_device(host_ip: String) -> Result<PairLaunchInfo, String> {
    start_pairing_session(&host_ip)
}

#[tauri::command]
pub async fn launch_rdp_fallback(host_ip: String) -> Result<(), String> {
    launch_emergency_rdp(&host_ip)
}

#[derive(Debug, Clone, Serialize)]
pub struct PickedFileInfo {
    pub path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub is_folder: bool,
    pub item_count: u32,
}

fn build_picked_info(path_str: String) -> Result<PickedFileInfo, String> {
    let path_buf = PathBuf::from(&path_str);
    let (file_name, size_bytes, is_folder, item_count) = summarize_local_transfer_item(&path_buf)?;
    Ok(PickedFileInfo {
        path: path_str,
        file_name,
        size_bytes,
        is_folder,
        item_count,
    })
}

#[tauri::command]
pub async fn ping_device_latency(host_ip: String) -> Result<TailscalePingResult, String> {
    tokio::task::spawn_blocking(move || ping_tailscale_peer(&host_ip))
        .await
        .map_err(|e| format!("延迟探测失败: {e}"))
}

#[tauri::command]
pub async fn pick_local_file_to_send() -> Result<Option<PickedFileInfo>, String> {
    let selected = tokio::task::spawn_blocking(|| {
        platform::pick_local_file_dialog("选择要极速直传给对方的文件 - FineDesk")
    })
    .await
    .map_err(|e| format!("打开系统文件选择器失败: {e}"))?;

    let Some(path_str) = selected else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || build_picked_info(path_str))
        .await
        .map_err(|e| format!("读取文件信息失败: {e}"))?
        .map(Some)
}

#[tauri::command]
pub async fn pick_local_files_to_send() -> Result<Vec<PickedFileInfo>, String> {
    let paths = tokio::task::spawn_blocking(|| {
        platform::pick_local_files_dialog("选择要发送的一个或多个文件（支持按住 Ctrl / Shift 多选）- FineDesk")
    })
    .await
    .map_err(|e| format!("打开多文件选择器失败: {e}"))?;

    if paths.is_empty() {
        return Ok(Vec::new());
    }
    tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for p in paths {
            if let Ok(info) = build_picked_info(p) {
                out.push(info);
            }
        }
        out
    })
    .await
    .map_err(|e| format!("解析所选文件失败: {e}"))
}

#[tauri::command]
pub async fn pick_local_folder_to_send() -> Result<Option<PickedFileInfo>, String> {
    let selected = tokio::task::spawn_blocking(|| {
        platform::pick_local_folder_dialog("选择要整目录极速直传的文件夹 - FineDesk")
    })
    .await
    .map_err(|e| format!("打开系统文件夹选择器失败: {e}"))?;

    let Some(path_str) = selected else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || build_picked_info(path_str))
        .await
        .map_err(|e| format!("统计文件夹信息失败: {e}"))?
        .map(Some)
}

#[tauri::command]
pub async fn inspect_local_paths(paths: Vec<String>) -> Result<Vec<PickedFileInfo>, String> {
    tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for raw in paths {
            let cleaned = raw.trim().trim_matches('"').to_string();
            if cleaned.is_empty() {
                continue;
            }
            if let Ok(info) = build_picked_info(cleaned) {
                out.push(info);
            }
        }
        out
    })
    .await
    .map_err(|e| format!("解析拖入路径失败: {e}"))
}

#[tauri::command]
pub async fn get_saved_peer_password_hosts() -> Result<Vec<String>, String> {
    Ok(crate::state::list_saved_peer_password_hosts())
}

#[tauri::command]
pub async fn clear_saved_peer_password(
    app: AppHandle,
    host_ip: String,
) -> Result<Vec<String>, String> {
    crate::state::clear_peer_access_password(&host_ip)?;
    let list = crate::state::list_saved_peer_password_hosts();
    let _ = app.emit("client://peer-passwords-updated", list.clone());
    Ok(list)
}

#[tauri::command]
pub async fn send_file_to_device(
    app: AppHandle,
    host_ip: String,
    access_password: Option<String>,
    local_file_path: String,
) -> Result<FileUploadResponse, String> {
    let clean_ip = host_ip.trim().to_string();
    let explicit_pwd = match access_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(crate::stream_manager::resolve_connect_credential(raw).await?),
        None => None,
    };

    let (effective_pwd, used_saved_pwd) = match explicit_pwd {
        Some(p) => (p, false),
        None => match crate::state::load_peer_access_password(&clean_ip) {
            Some(saved) => (saved, true),
            None => {
                return Err(
                    "NEEDS_PASSWORD: 首次向该设备发送内容请输入对方 8 位专属连接码或 6 位本机密码（互绑或验证一次后自动双向免密）"
                        .to_string(),
                );
            }
        },
    };

    let clean_path = PathBuf::from(local_file_path.trim().trim_matches('"'));
    let sender_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FineDesk-Client".to_string());

    let app_prog = app.clone();
    match send_file_to_peer(
        &clean_ip,
        &effective_pwd,
        &clean_path,
        &sender_name,
        move |prog: FileTransferProgress| {
            let _ = app_prog.emit("client://file-transfer-progress", prog);
        },
    )
    .await
    {
        Ok(res) => {
            if res.status == "ok" {
                if !used_saved_pwd
                    && crate::state::save_peer_access_password(&clean_ip, &effective_pwd).is_ok()
                {
                    let _ = app.emit(
                        "client://peer-passwords-updated",
                        crate::state::list_saved_peer_password_hosts(),
                    );
                    let app_trust = app.clone();
                    let trust_ip = clean_ip.clone();
                    let trust_pwd = effective_pwd.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = crate::stream_manager::announce_mutual_trust_to_host(
                            &app_trust, &trust_ip, &trust_pwd,
                        )
                        .await;
                    });
                }

                // Also append an outgoing file/folder bubble to the P2P chat timeline with this peer
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let display_name = res
                    .file_name
                    .clone()
                    .or_else(|| {
                        clean_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "已发送文件".into());
                let chat_msg = ChatMessage {
                    id: format!("file-out-{now_ms}"),
                    peer_ip: clean_ip.clone(),
                    sender_name: sender_name.clone(),
                    direction: "outgoing".into(),
                    kind: if res.is_folder { "folder" } else { "file" }.into(),
                    text: if res.is_folder {
                        format!("发送了文件夹「{display_name}」（共 {} 个文件）", res.item_count)
                    } else {
                        format!("发送了文件「{display_name}」")
                    },
                    file_name: Some(display_name),
                    file_path: Some(clean_path.to_string_lossy().into_owned()),
                    size_bytes: Some(res.size_bytes),
                    item_count: Some(res.item_count),
                    timestamp: local_hms_now(),
                    created_at_ms: now_ms,
                };
                if let Ok(saved_msg) = crate::state::append_chat_message(chat_msg) {
                    let _ = app.emit("client://chat-updated", saved_msg);
                }
            }
            Ok(res)
        }
        Err(err) => {
            if used_saved_pwd && err.contains("密码不正确") {
                let _ = crate::state::clear_peer_access_password(&clean_ip);
                let _ = app.emit(
                    "client://peer-passwords-updated",
                    crate::state::list_saved_peer_password_hosts(),
                );
                return Err(format!(
                    "SAVED_PASSWORD_REJECTED: 对方连接密码可能已更换，请重新输入最新密码（{err}）"
                ));
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn send_chat_text(
    app: AppHandle,
    host_ip: String,
    access_password: Option<String>,
    text: String,
) -> Result<ChatMessage, String> {
    let clean_ip = host_ip.trim().to_string();
    let clean_text = text.trim().to_string();
    if clean_text.is_empty() {
        return Err("消息内容不能为空".into());
    }

    let explicit_pwd = match access_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(crate::stream_manager::resolve_connect_credential(raw).await?),
        None => None,
    };

    let (effective_pwd, used_saved_pwd) = match explicit_pwd {
        Some(p) => (p, false),
        None => match crate::state::load_peer_access_password(&clean_ip) {
            Some(saved) => (saved, true),
            None => {
                return Err(
                    "NEEDS_PASSWORD: 首次向该设备发消息请输入对方 8 位专属连接码或 6 位本机密码（互绑或验证一次后自动双向免密）"
                        .to_string(),
                );
            }
        },
    };

    let sender_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FineDesk-Client".to_string());
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let msg_id = format!("chat-out-{now_ms}");

    match send_chat_message_to_peer(&clean_ip, &effective_pwd, &sender_name, &clean_text, &msg_id)
        .await
    {
        Ok(_) => {
            if !used_saved_pwd
                && crate::state::save_peer_access_password(&clean_ip, &effective_pwd).is_ok()
            {
                let _ = app.emit(
                    "client://peer-passwords-updated",
                    crate::state::list_saved_peer_password_hosts(),
                );
                let app_trust = app.clone();
                let trust_ip = clean_ip.clone();
                let trust_pwd = effective_pwd.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::stream_manager::announce_mutual_trust_to_host(
                        &app_trust, &trust_ip, &trust_pwd,
                    )
                    .await;
                });
            }
            let chat_msg = ChatMessage {
                id: msg_id,
                peer_ip: clean_ip,
                sender_name,
                direction: "outgoing".into(),
                kind: "text".into(),
                text: clean_text,
                file_name: None,
                file_path: None,
                size_bytes: None,
                item_count: None,
                timestamp: local_hms_now(),
                created_at_ms: now_ms,
            };
            let saved = crate::state::append_chat_message(chat_msg)?;
            let _ = app.emit("client://chat-updated", saved.clone());
            Ok(saved)
        }
        Err(err) => {
            if used_saved_pwd && err.contains("密码不正确") {
                let _ = crate::state::clear_peer_access_password(&clean_ip);
                let _ = app.emit(
                    "client://peer-passwords-updated",
                    crate::state::list_saved_peer_password_hosts(),
                );
                return Err(format!(
                    "SAVED_PASSWORD_REJECTED: 对方连接密码可能已更换，请重新输入最新密码（{err}）"
                ));
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn get_chat_history(host_ip: String) -> Result<Vec<ChatMessage>, String> {
    Ok(crate::state::load_chat_history(&host_ip))
}

#[tauri::command]
pub async fn get_all_chat_histories() -> Result<BTreeMap<String, Vec<ChatMessage>>, String> {
    Ok(crate::state::load_all_chat_histories())
}

#[tauri::command]
pub async fn clear_chat_history(host_ip: String) -> Result<(), String> {
    crate::state::clear_chat_history_for_peer(&host_ip)
}

#[tauri::command]
pub async fn is_stream_active(app: AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    let mut guard = state
        .managed_stream
        .lock()
        .map_err(|_| "状态锁异常".to_string())?;
    if let Some(proc_info) = guard.as_mut() {
        if proc_info.child.try_wait().ok().flatten().is_none() {
            return Ok(true);
        }
        *guard = None;
    }
    Ok(false)
}

#[tauri::command]
pub async fn negotiate_card_launch(card: DeviceCard) -> Result<StreamLaunchConfig, String> {
    let local_gpus = platform::probe_gpus();
    let local_displays = platform::probe_displays();
    let primary_disp = local_displays
        .iter()
        .find(|d| d.is_primary)
        .or_else(|| local_displays.first());
    let native_res = primary_disp.map(|d| (d.current_width, d.current_height));
    let client_hz = primary_disp.map(|d| {
        if d.current_refresh_hz >= 30 {
            d.current_refresh_hz
        } else {
            d.max_refresh_hz
        }
    });

    Ok(negotiate_stream_config(
        &card,
        &local_gpus,
        native_res,
        client_hz,
    ))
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
    // CRITICAL: If a real managed stream is currently active, NEVER overwrite `active_session`
    // with `is_preview_mode = true`! Simply re-raise and re-expand the live session overlay.
    let existing_live_session = {
        let state = app.state::<AppState>();
        let stream_alive = state
            .managed_stream
            .lock()
            .ok()
            .and_then(|mut g| {
                g.as_mut()
                    .map(|p| p.child.try_wait().ok().flatten().is_none())
            })
            .unwrap_or(false);
        if stream_alive {
            state
                .active_session
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .filter(|s| !s.is_preview_mode)
        } else {
            None
        }
    };

    if let Some(live_sess) = existing_live_session {
        return spawn_overlay_window(&app, live_sess);
    }

    let session = match card {
        Some(c) => ActiveOverlaySession {
            host_name: c.name,
            host_ip: c.tailscale_ip,
            connection_kind: "direct_p2p".into(),
            latency_ms: Some(11),
            resolution_label: format!("{}x{}", c.preferred_width, c.preferred_height),
            fps: c.target_fps.min(c.host_max_refresh_hz.max(60)),
            bitrate_mbps: c.bitrate_kbps / 1000,
            video_codec_label: if c.yuv444 {
                "HEVC 4:4:4".into()
            } else {
                "HEVC 4:2:0".into()
            },
            pixel_aligned: !c.prefer_windowed,
            is_windowed: c.prefer_windowed,
            is_preview_mode: true,
            remote_display_count: platform::count_active_displays(),
        },
        None => ActiveOverlaySession::default(),
    };
    spawn_overlay_window(&app, session)
}

#[tauri::command]
pub async fn close_overlay_preview(app: AppHandle) -> Result<(), String> {
    destroy_overlay_window(&app)
}
