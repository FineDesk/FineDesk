use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use finedesk_core::engines::file_browser::{
    FsListResponse, create_local_directory, list_directory,
};
use finedesk_core::engines::file_transfer::{
    FileTransferProgress, FileUploadResponse, create_remote_dir, download_file_from_peer,
    fetch_remote_dir_list, send_file_to_peer_with_options,
};

#[derive(Debug, Clone, Serialize)]
pub struct FileManagerTransferProgress {
    pub transfer_id: String,
    /// "upload" (local -> remote) | "download" (remote -> local)
    pub direction: String,
    pub file_name: String,
    pub sent_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f64,
    /// "packing" | "hashing" | "uploading" | "remote_preparing" | "downloading" | "verifying" | "done"
    pub stage: String,
}

async fn resolve_peer_password(
    clean_ip: &str,
    access_password: Option<String>,
) -> Result<(String, bool), String> {
    let explicit_pwd = match access_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(crate::stream_manager::resolve_connect_credential(raw).await?),
        None => None,
    };

    match explicit_pwd {
        Some(p) => Ok((p, false)),
        None => match crate::state::load_peer_access_password(clean_ip) {
            Some(saved) => Ok((saved, true)),
            None => Err(
                "NEEDS_PASSWORD: 首次浏览或互传该设备文件请输入对方 8 位专属连接码或 6 位本机密码（验证一次后自动双向免密）"
                    .to_string(),
            ),
        },
    }
}

fn on_peer_auth_succeeded(
    app: &AppHandle,
    clean_ip: &str,
    effective_pwd: &str,
    used_saved_pwd: bool,
) {
    if !used_saved_pwd
        && crate::state::save_peer_access_password(clean_ip, effective_pwd).is_ok()
    {
        let _ = app.emit(
            "client://peer-passwords-updated",
            crate::state::list_saved_peer_password_hosts(),
        );
        let app_trust = app.clone();
        let trust_ip = clean_ip.to_string();
        let trust_pwd = effective_pwd.to_string();
        tauri::async_runtime::spawn(async move {
            let _ = crate::stream_manager::announce_mutual_trust_to_host(
                &app_trust, &trust_ip, &trust_pwd,
            )
            .await;
        });
    }
}

fn map_peer_auth_error(
    app: &AppHandle,
    clean_ip: &str,
    used_saved_pwd: bool,
    err: String,
) -> String {
    if used_saved_pwd && err.contains("密码不正确") {
        let _ = crate::state::clear_peer_access_password(clean_ip);
        let _ = app.emit(
            "client://peer-passwords-updated",
            crate::state::list_saved_peer_password_hosts(),
        );
        return format!(
            "SAVED_PASSWORD_REJECTED: 对方连接密码可能已更换，请重新输入最新 6 位密码或 8 位连接码（{err}）"
        );
    }
    err
}

#[tauri::command]
pub async fn fm_list_local_dir(
    path: Option<String>,
    show_hidden: bool,
) -> Result<FsListResponse, String> {
    tokio::task::spawn_blocking(move || list_directory(path.as_deref(), show_hidden))
        .await
        .map_err(|e| format!("读取本机目录任务异常: {e}"))?
}

#[tauri::command]
pub async fn fm_create_local_dir(
    parent_dir: String,
    folder_name: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || create_local_directory(&parent_dir, &folder_name))
        .await
        .map_err(|e| format!("本机新建文件夹任务异常: {e}"))?
}

#[tauri::command]
pub async fn fm_list_remote_dir(
    app: AppHandle,
    host_ip: String,
    access_password: Option<String>,
    path: Option<String>,
    show_hidden: bool,
) -> Result<FsListResponse, String> {
    let clean_ip = host_ip.trim().to_string();
    let (effective_pwd, used_saved_pwd) = resolve_peer_password(&clean_ip, access_password).await?;

    match fetch_remote_dir_list(&clean_ip, &effective_pwd, path, show_hidden).await {
        Ok(res) => {
            on_peer_auth_succeeded(&app, &clean_ip, &effective_pwd, used_saved_pwd);
            Ok(res)
        }
        Err(err) => Err(map_peer_auth_error(&app, &clean_ip, used_saved_pwd, err)),
    }
}

#[tauri::command]
pub async fn fm_create_remote_dir(
    app: AppHandle,
    host_ip: String,
    access_password: Option<String>,
    parent_dir: String,
    folder_name: String,
) -> Result<String, String> {
    let clean_ip = host_ip.trim().to_string();
    let (effective_pwd, used_saved_pwd) = resolve_peer_password(&clean_ip, access_password).await?;

    match create_remote_dir(&clean_ip, &effective_pwd, &parent_dir, &folder_name).await {
        Ok(res) => {
            on_peer_auth_succeeded(&app, &clean_ip, &effective_pwd, used_saved_pwd);
            Ok(res.created_path.unwrap_or_default())
        }
        Err(err) => Err(map_peer_auth_error(&app, &clean_ip, used_saved_pwd, err)),
    }
}

#[tauri::command]
pub async fn fm_upload_to_remote_dir(
    app: AppHandle,
    transfer_id: String,
    host_ip: String,
    access_password: Option<String>,
    local_path: String,
    remote_target_dir: String,
    overwrite: bool,
) -> Result<FileUploadResponse, String> {
    let clean_ip = host_ip.trim().to_string();
    let (effective_pwd, used_saved_pwd) = resolve_peer_password(&clean_ip, access_password).await?;

    let clean_local = PathBuf::from(local_path.trim().trim_matches('"'));
    let sender_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FineDesk-Client".to_string());

    let app_prog = app.clone();
    let tid = transfer_id;
    match send_file_to_peer_with_options(
        &clean_ip,
        &effective_pwd,
        &clean_local,
        &sender_name,
        Some(remote_target_dir.trim()),
        overwrite,
        true,
        move |p: FileTransferProgress| {
            let _ = app_prog.emit(
                "file-manager://transfer-progress",
                FileManagerTransferProgress {
                    transfer_id: tid.clone(),
                    direction: "upload".into(),
                    file_name: p.file_name,
                    sent_bytes: p.sent_bytes,
                    total_bytes: p.total_bytes,
                    speed_mbps: p.speed_mbps,
                    stage: p.stage,
                },
            );
        },
    )
    .await
    {
        Ok(res) => {
            on_peer_auth_succeeded(&app, &clean_ip, &effective_pwd, used_saved_pwd);
            Ok(res)
        }
        Err(err) => Err(map_peer_auth_error(&app, &clean_ip, used_saved_pwd, err)),
    }
}

#[tauri::command]
pub async fn fm_download_from_remote_dir(
    app: AppHandle,
    transfer_id: String,
    host_ip: String,
    access_password: Option<String>,
    remote_path: String,
    local_target_dir: String,
    overwrite: bool,
) -> Result<FileUploadResponse, String> {
    let clean_ip = host_ip.trim().to_string();
    let (effective_pwd, used_saved_pwd) = resolve_peer_password(&clean_ip, access_password).await?;

    let target_pb = PathBuf::from(local_target_dir.trim().trim_matches('"'));
    let app_prog = app.clone();
    let tid = transfer_id;
    match download_file_from_peer(
        &clean_ip,
        &effective_pwd,
        remote_path.trim(),
        &target_pb,
        overwrite,
        move |p: FileTransferProgress| {
            let _ = app_prog.emit(
                "file-manager://transfer-progress",
                FileManagerTransferProgress {
                    transfer_id: tid.clone(),
                    direction: "download".into(),
                    file_name: p.file_name,
                    sent_bytes: p.sent_bytes,
                    total_bytes: p.total_bytes,
                    speed_mbps: p.speed_mbps,
                    stage: p.stage,
                },
            );
        },
    )
    .await
    {
        Ok(res) => {
            on_peer_auth_succeeded(&app, &clean_ip, &effective_pwd, used_saved_pwd);
            Ok(res)
        }
        Err(err) => Err(map_peer_auth_error(&app, &clean_ip, used_saved_pwd, err)),
    }
}
