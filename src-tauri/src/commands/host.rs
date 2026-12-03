use serde::Serialize;
use tauri::{AppHandle, Manager};

use finedesk_core::engines::negotiator::negotiate_stream_config;
use finedesk_core::engines::pairing_bridge::{
    IncomingPairApproval, PAIRING_BRIDGE_PORT, generate_six_digit_password,
};
use finedesk_core::engines::preflight::run_host_preflight;
use finedesk_core::engines::sunshine::{SunshineConfigOptions, merge_optimal_sunshine_conf};
use finedesk_core::engines::sunshine_api::verify_sunshine_credentials;
use finedesk_core::model::{DeviceCard, PortableClientBundle, PreflightReport};

use crate::state::{AppState, save_host_pairing_config};

#[derive(Debug, Clone, Serialize)]
pub struct SunshineDiffPreview {
    pub target_path: String,
    pub merged_content: String,
    pub diff_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostPairingStatusView {
    pub access_password: String,
    pub allow_password_pairing: bool,
    pub sunshine_bound: bool,
    pub sunshine_username: Option<String>,
    pub bridge_listen_ip: Option<String>,
    pub bridge_port: u16,
    pub pending_requests: Vec<IncomingPairApproval>,
}

#[tauri::command]
pub async fn run_preflight() -> Result<PreflightReport, String> {
    Ok(run_host_preflight().await)
}

#[tauri::command]
pub async fn preview_sunshine_conf_diff(
    sync_refresh_rate: bool,
    use_nvenc: bool,
) -> Result<SunshineDiffPreview, String> {
    let status = finedesk_core::platform::probe_sunshine_service().await;
    let target_path = status
        .real_config_path
        .unwrap_or_else(|| r"C:\Program Files\Sunshine\config\sunshine.conf".into());
    let existing = std::fs::read_to_string(&target_path).unwrap_or_default();

    let opts = SunshineConfigOptions {
        sync_refresh_rate,
        use_nvenc,
        revert_delay_ms: 1500,
    };
    let (merged_content, diff_lines) = merge_optimal_sunshine_conf(&existing, &opts);

    Ok(SunshineDiffPreview {
        target_path,
        merged_content,
        diff_lines,
    })
}

#[tauri::command]
pub async fn export_portable_bundle(
    device: DeviceCard,
    tailscale_auth_key: Option<String>,
) -> Result<PortableClientBundle, String> {
    let stream_cfg = negotiate_stream_config(
        &device,
        &[],
        Some((device.preferred_width, device.preferred_height)),
    );
    Ok(PortableClientBundle::new(
        device,
        stream_cfg,
        tailscale_auth_key,
    ))
}

#[tauri::command]
pub async fn get_host_pairing_status(app: AppHandle) -> Result<HostPairingStatusView, String> {
    let state = app.state::<AppState>();
    let cfg = state.pairing_bridge.get_config();
    let listen_ip = state.bridge_listen_ip.lock().ok().and_then(|g| g.clone());
    Ok(HostPairingStatusView {
        access_password: cfg.access_password.clone(),
        allow_password_pairing: cfg.allow_password_pairing,
        sunshine_bound: cfg.sunshine_bound(),
        sunshine_username: cfg.sunshine_username,
        bridge_listen_ip: listen_ip,
        bridge_port: PAIRING_BRIDGE_PORT,
        pending_requests: state.pairing_bridge.list_pending(),
    })
}

#[tauri::command]
pub async fn bind_sunshine_credentials(
    app: AppHandle,
    username: String,
    password: String,
) -> Result<HostPairingStatusView, String> {
    // Verify against real local Sunshine :47990 before persisting
    verify_sunshine_credentials(&username, &password).await?;

    let state = app.state::<AppState>();
    let mut cfg = state.pairing_bridge.get_config();
    cfg.sunshine_username = Some(username.trim().to_string());
    cfg.sunshine_password = Some(password);
    save_host_pairing_config(&cfg)?;
    state.pairing_bridge.update_config(cfg);

    get_host_pairing_status(app).await
}

#[tauri::command]
pub async fn update_host_access_password(
    app: AppHandle,
    access_password: Option<String>,
    allow_password_pairing: bool,
) -> Result<HostPairingStatusView, String> {
    let state = app.state::<AppState>();
    let mut cfg = state.pairing_bridge.get_config();
    if let Some(pwd) = access_password {
        let trimmed = pwd.trim();
        if trimmed.len() < 4 || trimmed.len() > 24 {
            return Err("连接密码长度需在 4 到 24 位之间".to_string());
        }
        cfg.access_password = trimmed.to_string();
    } else {
        cfg.access_password = generate_six_digit_password();
    }
    cfg.allow_password_pairing = allow_password_pairing;
    save_host_pairing_config(&cfg)?;
    state.pairing_bridge.update_config(cfg);

    get_host_pairing_status(app).await
}

#[tauri::command]
pub async fn decide_incoming_pair_request(
    app: AppHandle,
    request_id: String,
    approve: bool,
) -> Result<HostPairingStatusView, String> {
    let state = app.state::<AppState>();
    state
        .pairing_bridge
        .decide_pending(&request_id, approve)
        .await?;
    get_host_pairing_status(app).await
}

#[tauri::command]
pub async fn allow_pairing_bridge_firewall() -> Result<(), String> {
    #[cfg(windows)]
    {
        use finedesk_core::platform::windows::uac::{ElevatedApplyPlan, launch_self_elevated};

        let tmp = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = tmp.join(format!("finedesk_fw_plan_{stamp}.json"));
        let out_path = tmp.join(format!("finedesk_fw_out_{stamp}.json"));

        let plan = ElevatedApplyPlan {
            sunshine_config_path: None,
            sync_refresh_rate: true,
            use_nvenc: true,
            restart_sunshine_service: false,
            enable_scoped_rdp_100_64: false,
            enable_pairing_bridge_fw_100_64: true,
            status_output_path: out_path.to_string_lossy().into_owned(),
        };
        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化防火墙计划失败: {e}"))?;
        std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时计划失败: {e}"))?;
        launch_self_elevated(&plan_path)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}
