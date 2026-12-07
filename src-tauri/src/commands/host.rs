use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::engines::diagnostics::{
    DiagnosticExportResult, default_diagnostics_output_dir, export_sanitized_diagnostics_zip,
};
use finedesk_core::engines::file_transfer::IncomingFileReceived;
use finedesk_core::engines::installer::{
    HostInstallerAvailability, default_moonlight_runtime_dir, ensure_verified_component_file,
    inspect_host_installers,
};
use finedesk_core::engines::negotiator::negotiate_stream_config;
use finedesk_core::engines::pairing_bridge::{
    IncomingPairApproval, PAIRING_BRIDGE_PORT, TempInviteCodePayload, TempInviteSession,
    decode_base64url, decode_temp_invite_code, encode_base64url, encode_temp_invite_code,
    generate_six_digit_password,
};
use finedesk_core::engines::preflight::run_host_preflight;
use finedesk_core::engines::relay::{
    DEFAULT_RELAY_TTL_SECS, MAX_RELAY_TTL_SECS, MIN_RELAY_TTL_SECS, RelayHealthResult,
    RelayPayloadKind, RelaySettings, ShortCodeDepositResult, delete_short_code, deposit_short_code,
    normalize_relay_url, probe_relay_health,
};
use finedesk_core::engines::sunshine::{
    SunshineConfigOptions, merge_optimal_sunshine_conf, read_sunshine_conf_value,
    wait_for_sunshine_ready,
};
use finedesk_core::engines::sunshine_api::{
    HostIncomingSessionStatus, MANAGED_SUNSHINE_USERNAME, SunshineAuthState,
    auto_initialize_sunshine_credentials, close_active_sunshine_app, probe_sunshine_auth_state,
    probe_sunshine_serverinfo_busy, update_sunshine_config_key_and_restart,
    verify_sunshine_credentials,
};
use finedesk_core::engines::tailscale::query_local_tailscale;
use finedesk_core::model::{DeviceCard, PortableClientBundle, PreflightReport, TailscaleStatus};

use crate::state::{
    AppState, TempInviteShareMeta, host_pairing_config_path, is_host_credentials_encrypted_on_disk,
    save_host_pairing_config,
};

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
    pub allow_lan_pairing: bool,
    pub sunshine_bound: bool,
    pub sunshine_username: Option<String>,
    pub credentials_encrypted: bool,
    pub sunshine_auth_state: SunshineAuthState,
    pub firewall_rule_present: bool,
    pub firewall_scope: String, // "none" | "tailscale_only" | "tailscale_and_lan"
    pub lan_ipv4_addresses: Vec<String>,
    pub received_files_dir: String,
    pub bridge_listen_ip: Option<String>,
    pub bridge_port: u16,
    pub pending_requests: Vec<IncomingPairApproval>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostSetupOverview {
    pub sunshine_installed: bool,
    pub sunshine_running: bool,
    pub sunshine_ports_ready: bool,
    pub sunshine_auth_state: SunshineAuthState,
    pub sunshine_bound: bool,
    pub credentials_encrypted: bool,
    pub config_diff_count: usize,
    pub tailscale_installed: bool,
    pub tailscale_running: bool,
    pub tailscale_ipv4: Option<String>,
    pub lan_ipv4_addresses: Vec<String>,
    pub allow_lan_pairing: bool,
    pub pairing_bridge_fw_ready: bool,
    pub pairing_bridge_fw_scope: String,
    pub rdp_scoped_fw_ready: bool,
    pub installers: HostInstallerAvailability,
    pub needs_uac_for_enable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostSetupProgressEvent {
    pub stage: String,
    pub message: String,
    pub percent: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct OneClickHostResult {
    pub success: bool,
    pub logs: Vec<String>,
    pub backup_path: Option<String>,
    pub pairing_status: HostPairingStatusView,
    pub needs_tailscale_login: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TempInviteView {
    pub invite_id: String,
    pub temp_password: String,
    pub invite_code: String,
    pub share_text: String,
    pub candidate_ips: Vec<String>,
    pub created_at_unix: u64,
    pub expires_at_unix: u64,
    pub auto_revoke_on_disconnect: bool,
    pub status: String,
    pub guest_name: Option<String>,
    pub guest_ip: Option<String>,
    pub includes_tailscale_auth_key: bool,
}

pub fn build_temp_invite_view(
    state: &AppState,
    session: Option<TempInviteSession>,
) -> Option<TempInviteView> {
    let inv = session?;
    let meta = state
        .active_temp_invite_meta
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .filter(|m| m.invite_id == inv.invite_id);

    Some(TempInviteView {
        invite_id: inv.invite_id,
        temp_password: inv.temp_password,
        invite_code: meta
            .as_ref()
            .map(|m| m.invite_code.clone())
            .unwrap_or_default(),
        share_text: meta
            .as_ref()
            .map(|m| m.share_text.clone())
            .unwrap_or_default(),
        candidate_ips: meta
            .as_ref()
            .map(|m| m.candidate_ips.clone())
            .unwrap_or_default(),
        created_at_unix: inv.created_at_unix,
        expires_at_unix: inv.expires_at_unix,
        auto_revoke_on_disconnect: inv.auto_revoke_on_disconnect,
        status: inv.status,
        guest_name: inv.guest_name,
        guest_ip: inv.guest_ip,
        includes_tailscale_auth_key: meta
            .as_ref()
            .map(|m| m.includes_tailscale_auth_key)
            .unwrap_or(false),
    })
}

fn current_moonlight_exe_for_firewall() -> Option<String> {
    let exe = default_moonlight_runtime_dir().join("Moonlight.exe");
    exe.is_file().then(|| exe.to_string_lossy().into_owned())
}

fn emit_setup_progress(app: &AppHandle, stage: &str, message: impl Into<String>, percent: u8) {
    let _ = app.emit(
        "host://setup-progress",
        HostSetupProgressEvent {
            stage: stage.to_string(),
            message: message.into(),
            percent,
        },
    );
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
    app: AppHandle,
    mut device: DeviceCard,
    tailscale_auth_key: Option<String>,
    include_access_password: Option<bool>,
) -> Result<PortableClientBundle, String> {
    let clean_key = tailscale_auth_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // Remember host's cross-internet AuthKey encrypted via DPAPI so user only ever pastes it once
    if let Some(ref k) = clean_key {
        let _ = crate::state::save_host_wan_auth_key(k);
    }

    let embedded_pwd = if include_access_password.unwrap_or(true) {
        let state = app.state::<AppState>();
        let pwd = state.pairing_bridge.get_config().access_password;
        if pwd.trim().is_empty() {
            None
        } else {
            Some(pwd)
        }
    } else {
        None
    };

    let (lan_ips, wol_probe, wol_cfg) = tokio::task::spawn_blocking(|| {
        let lan_ips = finedesk_core::platform::detect_local_lan_ipv4s();
        let probe = finedesk_core::platform::probe_windows_wol_host();
        let wol_cfg = finedesk_core::engines::wol::load_wol_local_config_at(
            &crate::commands::wol::wol_config_path(),
        );
        (lan_ips, probe, wol_cfg)
    })
    .await
    .unwrap_or_else(|_| {
        (
            Vec::new(),
            finedesk_core::platform::WolHostProbeSnapshot {
                adapters: Vec::new(),
                fast_startup_enabled: None,
                powercfg_wake_armed_devices: Vec::new(),
                powercfg_error: None,
            },
            finedesk_core::engines::wol::WolLocalConfig::default(),
        )
    });

    let readiness = finedesk_core::engines::wol::evaluate_wol_readiness(&wol_probe);
    if device
        .mac_address
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        device.mac_address = readiness.primary_mac;
    }
    if device
        .lan_ip
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        device.lan_ip = readiness.primary_ipv4;
    }
    if device
        .subnet_mask
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        device.subnet_mask = readiness.primary_subnet_mask;
    }
    if device
        .wol_broadcast_ip
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        device.wol_broadcast_ip = readiness.primary_broadcast_ip;
    }
    if device.wol_port.is_none() {
        device.wol_port = Some(finedesk_core::engines::wol::DEFAULT_WOL_PORT);
    }

    let matching_wol_channel = if let Some(ref wanted_id) = device.wol_channel_id {
        wol_cfg
            .channels
            .iter()
            .find(|c| c.channel_id == *wanted_id && !c.secret_dpapi.trim().is_empty())
    } else {
        wol_cfg
            .channels
            .iter()
            .find(|c| !c.secret_dpapi.trim().is_empty())
    };

    if device.wol_channel_id.is_none() {
        device.wol_channel_id = matching_wol_channel.map(|c| c.channel_id.clone());
    }
    if matching_wol_channel.is_some() || device.wol_channel_id.is_some() {
        device.wol_relay_enabled = true;
    }

    let stream_cfg = negotiate_stream_config(
        &device,
        &[],
        Some((device.preferred_width, device.preferred_height)),
        None,
    );
    let mut bundle = PortableClientBundle::new(
        device,
        stream_cfg,
        clean_key,
        embedded_pwd,
        lan_ips,
    );
    if let Some(ch) = matching_wol_channel {
        let plain_secret = finedesk_core::engines::wol::decrypt_channel_secret(ch)
            .unwrap_or_else(|_| ch.secret_dpapi.clone());
        bundle = bundle.with_wol_channel(Some(ch.channel_id.clone()), Some(plain_secret));
    }
    Ok(bundle)
}

#[tauri::command]
pub async fn get_saved_host_wan_auth_key() -> Result<Option<String>, String> {
    Ok(crate::state::load_host_wan_auth_key())
}

#[tauri::command]
pub async fn get_host_pairing_status(app: AppHandle) -> Result<HostPairingStatusView, String> {
    let state = app.state::<AppState>();
    let cfg = state.pairing_bridge.get_config();
    let listen_ip = state.bridge_listen_ip.lock().ok().and_then(|g| g.clone());
    let receive_dir = state
        .pairing_bridge
        .receive_dir()
        .to_string_lossy()
        .into_owned();
    let auth_state = probe_sunshine_auth_state().await;
    let (fw_scope, lan_ips) = tokio::task::spawn_blocking(|| {
        (
            finedesk_core::platform::probe_pairing_bridge_firewall_scope(),
            finedesk_core::platform::detect_local_lan_ipv4s(),
        )
    })
    .await
    .unwrap_or_else(|_| ("none".to_string(), Vec::new()));

    Ok(HostPairingStatusView {
        access_password: cfg.access_password.clone(),
        allow_password_pairing: cfg.allow_password_pairing,
        allow_lan_pairing: cfg.allow_lan_pairing,
        sunshine_bound: cfg.sunshine_bound(),
        sunshine_username: cfg.sunshine_username,
        credentials_encrypted: is_host_credentials_encrypted_on_disk(),
        sunshine_auth_state: auth_state,
        firewall_rule_present: fw_scope != "none",
        firewall_scope: fw_scope,
        lan_ipv4_addresses: lan_ips,
        received_files_dir: receive_dir,
        bridge_listen_ip: listen_ip,
        bridge_port: PAIRING_BRIDGE_PORT,
        pending_requests: state.pairing_bridge.list_pending(),
    })
}

#[tauri::command]
pub async fn get_host_setup_overview(app: AppHandle) -> Result<HostSetupOverview, String> {
    let state = app.state::<AppState>();
    let cfg = state.pairing_bridge.get_config();
    let sunshine_bound = cfg.sunshine_bound();
    let allow_lan_pairing = cfg.allow_lan_pairing;

    let (ss, auth_state, blocking_res) = tokio::join!(
        finedesk_core::platform::probe_sunshine_service(),
        probe_sunshine_auth_state(),
        tokio::task::spawn_blocking(|| {
            let ts = query_local_tailscale();
            let gpus = finedesk_core::platform::probe_gpus();
            let fw_scope = finedesk_core::platform::probe_pairing_bridge_firewall_scope();
            let lan_ips = finedesk_core::platform::detect_local_lan_ipv4s();
            let rdp = finedesk_core::platform::probe_rdp_status();
            let installers = inspect_host_installers();
            (ts, gpus, fw_scope, lan_ips, rdp, installers)
        })
    );

    let (ts, gpus, fw_scope, lan_ips, rdp, installers) =
        blocking_res.map_err(|e| format!("检测本机环境失败: {e}"))?;
    let fw_47995 = fw_scope != "none";

    let has_nvenc = gpus.iter().any(|g| g.supports_nvenc);
    let target_conf = ss
        .real_config_path
        .clone()
        .unwrap_or_else(|| r"C:\Program Files\Sunshine\config\sunshine.conf".into());
    let existing = std::fs::read_to_string(&target_conf).unwrap_or_default();
    let (_, diffs) = merge_optimal_sunshine_conf(
        &existing,
        &SunshineConfigOptions {
            sync_refresh_rate: true,
            use_nvenc: has_nvenc,
            revert_delay_ms: 1500,
        },
    );

    let needs_uac = !ss.installed
        || !ss.service_running
        || !diffs.is_empty()
        || !fw_47995
        || (!sunshine_bound && auth_state == SunshineAuthState::Configured);

    Ok(HostSetupOverview {
        sunshine_installed: ss.installed,
        sunshine_running: ss.service_running,
        sunshine_ports_ready: ss.all_required_ports_open,
        sunshine_auth_state: auth_state,
        sunshine_bound,
        credentials_encrypted: is_host_credentials_encrypted_on_disk(),
        config_diff_count: diffs.len(),
        tailscale_installed: ts.installed,
        tailscale_running: ts.backend_state == "Running",
        tailscale_ipv4: ts.self_ipv4,
        lan_ipv4_addresses: lan_ips,
        allow_lan_pairing,
        pairing_bridge_fw_ready: fw_47995,
        pairing_bridge_fw_scope: fw_scope,
        rdp_scoped_fw_ready: rdp.scoped_firewall_rule_present,
        installers,
        needs_uac_for_enable: needs_uac,
    })
}

/// One-click ToDesk-simple host activation:
/// 1. Offline-reuse or online-download + SHA256-verify any missing official MSI (Sunshine / Tailscale).
/// 2. Run a single UAC `--elevated-apply` helper to silently install missing MSIs, backup & optimize
///    `sunshine.conf`, configure Tailscale-only firewall rules, and optionally take over pre-existing creds.
/// 3. Poll Sunshine ports up to 30s until encoder probing finishes.
/// 4. Silently auto-initialize brand-new Sunshine credentials via `POST /api/password` (zero registration)
///    and encrypt with Windows DPAPI on disk.
#[tauri::command]
pub async fn one_click_enable_host(
    app: AppHandle,
    install_tailscale: bool,
    apply_optimal_config: bool,
    enable_scoped_rdp: bool,
    takeover_existing_creds: bool,
    allow_lan_pairing: Option<bool>,
) -> Result<OneClickHostResult, String> {
    let mut logs = Vec::new();
    let mut backup_path = None;

    emit_setup_progress(&app, "checking", "正在检测本机组件与画质基线...", 5);
    let overview = get_host_setup_overview(app.clone()).await?;
    let lan_enabled = allow_lan_pairing.unwrap_or(overview.allow_lan_pairing);
    {
        let state = app.state::<AppState>();
        let mut cfg = state.pairing_bridge.get_config();
        if cfg.allow_lan_pairing != lan_enabled {
            cfg.allow_lan_pairing = lan_enabled;
            let _ = save_host_pairing_config(&cfg);
            state.pairing_bridge.update_config(cfg);
        }
    }
    let has_nvenc = tokio::task::spawn_blocking(|| {
        finedesk_core::platform::probe_gpus()
            .iter()
            .any(|g| g.supports_nvenc)
    })
    .await
    .unwrap_or(true);

    let mut sunshine_msi_path: Option<String> = None;
    let mut tailscale_msi_path: Option<String> = None;

    // 1. Prepare verified Sunshine MSI if not installed
    if !overview.sunshine_installed {
        let app_prog = app.clone();
        emit_setup_progress(
            &app,
            "preparing",
            "正在校验并准备超清被控引擎官方安装包...",
            12,
        );
        let path = ensure_verified_component_file("sunshine_windows_amd64", move |dl, total, st| {
            let pct = match st {
                "verifying" => 34,
                "ready" => 36,
                _ => {
                    if let Some(t) = total.filter(|&v| v > 0) {
                        12 + ((dl.min(t) * 20) / t) as u8
                    } else {
                        20
                    }
                }
            };
            let msg = if st == "verifying" {
                "正在校验超清被控引擎安装包 SHA256..."
            } else {
                "正在下载超清被控引擎官方安装包..."
            };
            emit_setup_progress(&app_prog, "preparing", msg, pct);
        })
        .await?;
        let p_str = path.to_string_lossy().into_owned();
        logs.push(format!("被控引擎安装包 SHA256 校验通过: {p_str}"));
        sunshine_msi_path = Some(p_str);
    }

    // 2. Prepare verified Tailscale MSI if missing and requested
    if install_tailscale && !overview.tailscale_installed {
        let app_prog = app.clone();
        emit_setup_progress(
            &app,
            "preparing",
            "正在校验并准备安全组网组件官方安装包...",
            38,
        );
        let path =
            ensure_verified_component_file("tailscale_windows_amd64", move |dl, total, st| {
                let pct = match st {
                    "verifying" => 54,
                    "ready" => 56,
                    _ => {
                        if let Some(t) = total.filter(|&v| v > 0) {
                            38 + ((dl.min(t) * 15) / t) as u8
                        } else {
                            45
                        }
                    }
                };
                let msg = if st == "verifying" {
                    "正在校验安全组网安装包 SHA256..."
                } else {
                    "正在下载安全组网组件官方安装包..."
                };
                emit_setup_progress(&app_prog, "preparing", msg, pct);
            })
            .await?;
        let p_str = path.to_string_lossy().into_owned();
        logs.push(format!("安全组网安装包 SHA256 校验通过: {p_str}"));
        tailscale_msi_path = Some(p_str);
    }

    // 3. Decide if UAC elevation is needed
    let state = app.state::<AppState>();
    let cur_cfg = state.pairing_bridge.get_config();
    let need_takeover = takeover_existing_creds
        && sunshine_msi_path.is_none()
        && !cur_cfg.sunshine_bound()
        && overview.sunshine_auth_state == SunshineAuthState::Configured;

    let takeover_creds = if need_takeover {
        Some((
            MANAGED_SUNSHINE_USERNAME.to_string(),
            finedesk_core::platform::random_secret_alphanumeric(24),
        ))
    } else {
        None
    };

    let need_conf = apply_optimal_config
        && (sunshine_msi_path.is_some() || overview.config_diff_count > 0);
    let desired_fw_scope = if lan_enabled {
        "tailscale_and_lan"
    } else {
        "tailscale_only"
    };
    let need_fw_47995 =
        !overview.pairing_bridge_fw_ready || overview.pairing_bridge_fw_scope != desired_fw_scope;
    let need_rdp = enable_scoped_rdp && !overview.rdp_scoped_fw_ready;
    let need_start_svc = overview.sunshine_installed && !overview.sunshine_running;

    let need_uac = sunshine_msi_path.is_some()
        || tailscale_msi_path.is_some()
        || need_conf
        || need_fw_47995
        || need_rdp
        || takeover_creds.is_some()
        || need_start_svc;

    #[cfg(windows)]
    if need_uac {
        use finedesk_core::platform::windows::uac::{
            ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
        };

        let ss_probe = finedesk_core::platform::probe_sunshine_service().await;
        let tmp = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = tmp.join(format!("finedesk_host_plan_{stamp}.json"));
        let out_path = tmp.join(format!("finedesk_host_out_{stamp}.json"));

        let svc_probe = finedesk_core::platform::probe_finedesk_service();
        let autostart_probe = finedesk_core::platform::probe_windows_autostart();
        let auto_service_action = if !autostart_probe.running_from_temp_dir
            && (!svc_probe.installed || !svc_probe.running || !svc_probe.matches_current_exe)
        {
            Some(finedesk_core::platform::windows::service_manager::ServiceInstallAction::InstallAndStart)
        } else {
            None
        };

        let plan = ElevatedApplyPlan {
            install_sunshine_msi_path: sunshine_msi_path.clone(),
            install_tailscale_msi_path: tailscale_msi_path.clone(),
            tailscale_auth_key: None,
            repair_tailscale_service: false,
            sunshine_config_path: if need_conf {
                ss_probe.real_config_path
            } else {
                None
            },
            apply_optimal_sunshine_config: need_conf,
            sync_refresh_rate: true,
            use_nvenc: has_nvenc,
            reset_sunshine_creds: takeover_creds.clone(),
            restart_sunshine_service: need_start_svc
                || sunshine_msi_path.is_some()
                || need_conf
                || takeover_creds.is_some(),
            enable_scoped_rdp_100_64: need_rdp,
            enable_pairing_bridge_fw_100_64: need_fw_47995,
            allow_lan_in_pairing_bridge_fw: lan_enabled,
            allow_moonlight_firewall_exe_path: current_moonlight_exe_for_firewall(),
            restore_sunshine_conf_from_latest_bak: false,
            remove_finedesk_firewall_rules: false,
            stop_sunshine_service: false,
            hide_engine_trays: true,
            set_virtual_sink: None,
            finedesk_service_action: auto_service_action,
            disable_fast_startup_hiberboot: false,
            elevated_update_install: None,
            status_output_path: out_path.to_string_lossy().into_owned(),
        };

        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化本机部署计划失败: {e}"))?;
        std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时部署计划失败: {e}"))?;

        emit_setup_progress(
            &app,
            "uac",
            "请在系统管理员确认弹窗中点击「是」，完成后将自动静默部署...",
            60,
        );
        if let Err(err) = launch_self_elevated(&plan_path) {
            let _ = std::fs::remove_file(&plan_path);
            return Err(err);
        }

        emit_setup_progress(
            &app,
            "installing",
            "正在后台静默部署被控引擎、优化画质配置与内网防火墙...",
            68,
        );

        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        let elevated_res: ElevatedApplyResult = loop {
            if out_path.is_file() {
                if let Ok(text) = std::fs::read_to_string(&out_path) {
                    if let Ok(parsed) = serde_json::from_str::<ElevatedApplyResult>(&text) {
                        let _ = std::fs::remove_file(&out_path);
                        break parsed;
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = std::fs::remove_file(&plan_path);
                return Err("等待后台提权部署结果超时（180 秒），请在高级设置中查看服务状态。".into());
            }
            tokio::time::sleep(Duration::from_millis(450)).await;
        };

        logs.extend(elevated_res.logs);
        backup_path = elevated_res.backup_path;
        if !elevated_res.success {
            return Err(format!("本机被控部署未全部成功：\n{}", logs.join("\n")));
        }
    }

    // 4. Wait up to 30s for Sunshine ports (47984/47989/47990/48010) to become ready
    emit_setup_progress(
        &app,
        "starting",
        "正在等待超清编码引擎启动就绪（首次探测显卡约 10-25 秒）...",
        80,
    );
    let open_ports = wait_for_sunshine_ready(30).await;
    logs.push(format!("被控服务端口就绪: {:?} (共 {}/4)", open_ports, open_ports.len()));

    // 5. Finalize DPAPI-encrypted local credentials (zero user registration for new installs!)
    emit_setup_progress(
        &app,
        "initializing",
        "正在静默初始化安全凭据并启用本机 DPAPI 加密保护...",
        92,
    );

    if let Some((u, p)) = takeover_creds {
        let mut verified = false;
        let mut last_err = String::new();
        for _ in 0..8 {
            match verify_sunshine_credentials(&u, &p).await {
                Ok(()) => {
                    verified = true;
                    break;
                }
                Err(e) => {
                    last_err = e;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
        if !verified {
            return Err(format!("接管底层服务凭据后验证失败: {last_err}"));
        }
        let mut cfg = state.pairing_bridge.get_config();
        cfg.sunshine_username = Some(u);
        cfg.sunshine_password = Some(p);
        save_host_pairing_config(&cfg)?;
        state.pairing_bridge.update_config(cfg);
        logs.push("已通过 Windows DPAPI 加密保存托管凭据".into());
    } else if !state.pairing_bridge.get_config().sunshine_bound() {
        let mut auth_state = SunshineAuthState::Unreachable;
        for _ in 0..8 {
            auth_state = probe_sunshine_auth_state().await;
            if auth_state != SunshineAuthState::Unreachable {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }

        match auth_state {
            SunshineAuthState::Uninitialized => {
                let (u, p) = auto_initialize_sunshine_credentials().await?;
                let mut cfg = state.pairing_bridge.get_config();
                cfg.sunshine_username = Some(u);
                cfg.sunshine_password = Some(p);
                save_host_pairing_config(&cfg)?;
                state.pairing_bridge.update_config(cfg);
                logs.push("全新引擎已静默初始化完成（零注册、零重启，已启用 Windows DPAPI 加密保护）".into());
            }
            SunshineAuthState::Configured => {
                logs.push("检测到本机已存在原有底层服务账号，可勾选「一键接管」或手动验证关联".into());
            }
            SunshineAuthState::Unreachable => {
                logs.push("被控引擎端口尚未完全响应，稍后重启 FineDesk 将自动完成初始化".into());
            }
        }
    }

    // 6. Dynamically start pairing bridge on available interfaces
    crate::ensure_tailscale_bridge_started(app.clone());
    crate::spawn_sync_daemon_config(&app);

    // Never prompt users to log into a web page after enabling local host control!
    let needs_tailscale_login = false;

    let pairing_status = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", pairing_status.clone());
    emit_setup_progress(&app, "done", "本机被控服务已全部配置完成（免登录、无托盘）！", 100);

    Ok(OneClickHostResult {
        success: true,
        logs,
        backup_path,
        pairing_status,
        needs_tailscale_login,
    })
}

#[tauri::command]
pub async fn auto_init_sunshine_now(app: AppHandle) -> Result<HostPairingStatusView, String> {
    let (u, p) = auto_initialize_sunshine_credentials().await?;
    let state = app.state::<AppState>();
    let mut cfg = state.pairing_bridge.get_config();
    cfg.sunshine_username = Some(u);
    cfg.sunshine_password = Some(p);
    save_host_pairing_config(&cfg)?;
    state.pairing_bridge.update_config(cfg);
    crate::spawn_sync_daemon_config(&app);

    let view = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", view.clone());
    Ok(view)
}

#[tauri::command]
pub async fn launch_tailscale_login() -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::io::{BufRead, BufReader};
        use std::os::windows::process::CommandExt;
        use std::path::Path;
        use std::process::{Command, Stdio};
        use std::sync::mpsc;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let cli = Path::new(r"C:\Program Files\Tailscale\tailscale.exe");
        if !cli.is_file() {
            return Err("未找到跨网安全私网组件，请先一键离线安装。".into());
        }

        // Run `tailscale up --unattended` silently without spawning `tailscale-ipn.exe`,
        // capture its printed `https://login.tailscale.com/...` auth URL, and open the browser directly.
        let mut child = Command::new(cli)
            .args(["up", "--unattended"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("启动跨网登录流程失败: {e}"))?;

        let (tx, rx) = mpsc::channel::<String>();
        let extract_auth_url = |line: &str| -> Option<String> {
            for prefix in ["https://login.tailscale.com/", "https://controlplane.tailscale.com/"] {
                if let Some(pos) = line.find(prefix) {
                    let url: String = line[pos..]
                        .chars()
                        .take_while(|c| {
                            !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>' | '&' | '|' | ';')
                        })
                        .collect();
                    if url.len() > prefix.len() {
                        return Some(url);
                    }
                }
            }
            None
        };

        if let Some(stdout) = child.stdout.take() {
            let tx1 = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(url) = extract_auth_url(&line) {
                        let _ = tx1.send(url);
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let tx2 = tx;
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if let Some(url) = extract_auth_url(&line) {
                        let _ = tx2.send(url);
                    }
                }
            });
        }

        // Wait up to 10s for the auth URL (or early clean exit if already authenticated)
        let opened_url = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut opened = false;
            while std::time::Instant::now() < deadline {
                if let Ok(url) = rx.recv_timeout(Duration::from_millis(200)) {
                    let _ = Command::new("cmd")
                        .args(["/C", "start", "", &url])
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn();
                    opened = true;
                    break;
                }
                if child.try_wait().ok().flatten().is_some() {
                    break;
                }
            }
            // Keep child waiting cleanly in background if auth is still in progress
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            opened
        })
        .await
        .unwrap_or(false);

        // Fallback: if `tailscale status --json` already exposes AuthURL (e.g. NeedsLogin), open it
        if !opened_url {
            if let Ok(out) = Command::new(cli)
                .args(["status", "--json"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    if let Some(url) = v.get("AuthURL").and_then(|u| u.as_str()) {
                        if url.starts_with("https://login.tailscale.com/") {
                            let _ = Command::new("cmd")
                                .args(["/C", "start", "", url])
                                .creation_flags(CREATE_NO_WINDOW)
                                .spawn();
                        }
                    }
                }
            }
        }

        Ok(())
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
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
    crate::spawn_sync_daemon_config(&app);

    let view = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", view.clone());
    Ok(view)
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
    crate::spawn_sync_daemon_config(&app);

    let view = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", view.clone());
    Ok(view)
}

#[tauri::command]
pub async fn set_allow_lan_pairing(
    app: AppHandle,
    allow_lan: bool,
) -> Result<HostPairingStatusView, String> {
    let state = app.state::<AppState>();
    let mut cfg = state.pairing_bridge.get_config();
    cfg.allow_lan_pairing = allow_lan;
    save_host_pairing_config(&cfg)?;
    state.pairing_bridge.update_config(cfg);
    crate::spawn_sync_daemon_config(&app);

    let view = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", view.clone());
    Ok(view)
}

#[tauri::command]
pub async fn get_received_files(app: AppHandle) -> Result<Vec<IncomingFileReceived>, String> {
    let state = app.state::<AppState>();
    let list = state
        .recent_received_files
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    Ok(list)
}

#[tauri::command]
pub async fn open_received_files_dir(app: AppHandle) -> Result<String, String> {
    let state = app.state::<AppState>();
    let dir = state.pairing_bridge.receive_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建接收文件夹失败: {e}"))?;
    let dir_str = dir.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(&dir_str)
            .spawn()
            .map_err(|e| format!("打开接收文件夹失败: {e}"))?;
    }
    Ok(dir_str)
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

#[derive(Debug, Clone, Serialize)]
pub struct RestoreHostResult {
    pub success: bool,
    pub logs: Vec<String>,
    pub restored_from_bak: Option<String>,
    pub pairing_status: HostPairingStatusView,
}

#[tauri::command]
pub async fn export_diagnostics_zip() -> Result<DiagnosticExportResult, String> {
    let report = run_host_preflight().await;
    let out_dir = default_diagnostics_output_dir();
    let ml_dir = default_moonlight_runtime_dir();
    let pairing_path = host_pairing_config_path();
    let (fw_47995, encrypted) = tokio::task::spawn_blocking(|| {
        (
            finedesk_core::platform::probe_pairing_bridge_firewall_rule(),
            is_host_credentials_encrypted_on_disk(),
        )
    })
    .await
    .map_err(|e| format!("读取安全状态失败: {e}"))?;

    tokio::task::spawn_blocking(move || {
        export_sanitized_diagnostics_zip(&out_dir, &report, &ml_dir, &pairing_path, fw_47995, encrypted)
    })
    .await
    .map_err(|e| format!("打包诊断日志任务异常: {e}"))?
}

#[tauri::command]
pub async fn reveal_file_in_explorer(path: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        let trimmed = path.trim();
        if trimmed.is_empty() || !std::path::Path::new(trimmed).exists() {
            return Err("目标文件不存在".to_string());
        }
        std::process::Command::new("explorer.exe")
            .arg(format!("/select,{trimmed}"))
            .spawn()
            .map_err(|e| format!("打开资源管理器失败: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

/// Zero-residue host rollback & disable:
/// - Optionally clears DPAPI-stored managed credentials from `host-pairing.json`
/// - Optionally deletes all FineDesk Windows Firewall rules (`47995` & `3389`)
/// - Optionally restores `sunshine.conf` from the latest `sunshine.conf.bak.*`
/// - Optionally stops `SunshineService`
#[tauri::command]
pub async fn one_click_restore_host(
    app: AppHandle,
    restore_sunshine_conf: bool,
    remove_firewall_rules: bool,
    clear_local_credentials: bool,
    stop_sunshine_service: bool,
) -> Result<RestoreHostResult, String> {
    let mut logs = Vec::new();
    let mut restored_from_bak = None;

    if clear_local_credentials {
        let state = app.state::<AppState>();
        let mut cfg = state.pairing_bridge.get_config();
        cfg.sunshine_username = None;
        cfg.sunshine_password = None;
        save_host_pairing_config(&cfg)?;
        state.pairing_bridge.update_config(cfg);
        logs.push("已清空本机保存的 DPAPI 托管服务凭据".into());
    }

    let need_uac = restore_sunshine_conf || remove_firewall_rules || stop_sunshine_service;

    #[cfg(windows)]
    if need_uac {
        use finedesk_core::platform::windows::uac::{
            ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
        };

        let ss_probe = finedesk_core::platform::probe_sunshine_service().await;
        let tmp = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = tmp.join(format!("finedesk_restore_plan_{stamp}.json"));
        let out_path = tmp.join(format!("finedesk_restore_out_{stamp}.json"));

        let plan = ElevatedApplyPlan {
            install_sunshine_msi_path: None,
            install_tailscale_msi_path: None,
            tailscale_auth_key: None,
            repair_tailscale_service: false,
            sunshine_config_path: if restore_sunshine_conf {
                ss_probe.real_config_path
            } else {
                None
            },
            apply_optimal_sunshine_config: false,
            sync_refresh_rate: true,
            use_nvenc: true,
            reset_sunshine_creds: None,
            restart_sunshine_service: false,
            enable_scoped_rdp_100_64: false,
            enable_pairing_bridge_fw_100_64: false,
            allow_lan_in_pairing_bridge_fw: false,
            allow_moonlight_firewall_exe_path: None,
            restore_sunshine_conf_from_latest_bak: restore_sunshine_conf,
            remove_finedesk_firewall_rules: remove_firewall_rules,
            stop_sunshine_service,
            hide_engine_trays: false,
            set_virtual_sink: None,
            finedesk_service_action: None,
            disable_fast_startup_hiberboot: false,
            elevated_update_install: None,
            status_output_path: out_path.to_string_lossy().into_owned(),
        };

        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化无残留还原计划失败: {e}"))?;
        std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时还原计划失败: {e}"))?;
        if let Err(err) = launch_self_elevated(&plan_path) {
            let _ = std::fs::remove_file(&plan_path);
            return Err(err);
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let elevated_res: ElevatedApplyResult = loop {
            if out_path.is_file() {
                if let Ok(text) = std::fs::read_to_string(&out_path) {
                    if let Ok(parsed) = serde_json::from_str::<ElevatedApplyResult>(&text) {
                        let _ = std::fs::remove_file(&out_path);
                        break parsed;
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = std::fs::remove_file(&plan_path);
                return Err("等待系统还原执行超时（60 秒）".into());
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        };

        logs.extend(elevated_res.logs);
        restored_from_bak = elevated_res.backup_path;
        if !elevated_res.success {
            return Err(format!("还原操作未全部完成：\n{}", logs.join("\n")));
        }
    }

    crate::spawn_sync_daemon_config(&app);

    let pairing_status = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", pairing_status.clone());

    Ok(RestoreHostResult {
        success: true,
        logs,
        restored_from_bak,
        pairing_status,
    })
}

#[tauri::command]
pub async fn allow_pairing_bridge_firewall(
    app: AppHandle,
    allow_lan: Option<bool>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let include_lan = allow_lan.unwrap_or_else(|| state.pairing_bridge.get_config().allow_lan_pairing);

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
            install_sunshine_msi_path: None,
            install_tailscale_msi_path: None,
            tailscale_auth_key: None,
            repair_tailscale_service: false,
            sunshine_config_path: None,
            apply_optimal_sunshine_config: false,
            sync_refresh_rate: true,
            use_nvenc: true,
            reset_sunshine_creds: None,
            restart_sunshine_service: false,
            enable_scoped_rdp_100_64: false,
            enable_pairing_bridge_fw_100_64: true,
            allow_lan_in_pairing_bridge_fw: include_lan,
            allow_moonlight_firewall_exe_path: current_moonlight_exe_for_firewall(),
            restore_sunshine_conf_from_latest_bak: false,
            remove_finedesk_firewall_rules: false,
            stop_sunshine_service: false,
            hide_engine_trays: false,
            set_virtual_sink: None,
            finedesk_service_action: None,
            disable_fast_startup_hiberboot: false,
            elevated_update_install: None,
            status_output_path: out_path.to_string_lossy().into_owned(),
        };
        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化防火墙计划失败: {e}"))?;
        std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时计划失败: {e}"))?;
        launch_self_elevated(&plan_path)?;

        // Wait briefly for UAC child to finish writing result so caller UI refreshes immediately
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while tokio::time::Instant::now() < deadline {
            if out_path.is_file() {
                let _ = std::fs::remove_file(&out_path);
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if let Ok(view) = get_host_pairing_status(app.clone()).await {
            let _ = app.emit("host://pairing-updated", view);
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (app, include_lan);
        Ok(())
    }
}

#[tauri::command]
pub async fn get_host_incoming_session_status(
    app: AppHandle,
) -> Result<HostIncomingSessionStatus, String> {
    let can_disconnect = {
        let state = app.state::<AppState>();
        state.pairing_bridge.get_config().sunshine_bound()
    };

    let (udp_active, (busy, current_app_id)) = tokio::join!(
        tokio::task::spawn_blocking(finedesk_core::platform::is_sunshine_udp_stream_active),
        probe_sunshine_serverinfo_busy(),
    );

    let active_streaming = udp_active.unwrap_or(false);
    Ok(HostIncomingSessionStatus {
        active_streaming,
        app_running_or_paused: busy || active_streaming,
        current_app_id,
        can_disconnect,
    })
}

#[tauri::command]
pub async fn disconnect_incoming_host_session(
    app: AppHandle,
) -> Result<HostIncomingSessionStatus, String> {
    let (username, password) = {
        let state = app.state::<AppState>();
        let cfg = state.pairing_bridge.get_config();
        match (cfg.sunshine_username, cfg.sunshine_password) {
            (Some(u), Some(p)) if !u.trim().is_empty() && !p.is_empty() => (u, p),
            _ => {
                return Err(
                    "本机尚未绑定托管凭据，请先点击底栏「开启允许被控」完成托管后再执行一键断开。"
                        .to_string(),
                );
            }
        }
    };

    close_active_sunshine_app(&username, &password).await?;
    // Allow Sunshine's 150ms stream control loop to send graceful termination packet 0x80030023
    // and tear down UDP 47998/47999 cleanly before returning fresh status.
    tokio::time::sleep(Duration::from_millis(350)).await;
    get_host_incoming_session_status(app).await
}

/// Generate a ToDesk-style temporary assistance invite (isolated ephemeral 6-digit password +
/// compact `FD-INVITE:...` single-line code containing LAN & Tailscale candidate IPs).
#[tauri::command]
pub async fn create_temp_invite(
    app: AppHandle,
    ttl_minutes: u64,
    auto_revoke_on_disconnect: bool,
    tailscale_auth_key: Option<String>,
) -> Result<TempInviteView, String> {
    let state = app.state::<AppState>();
    let cfg = state.pairing_bridge.get_config();
    if !cfg.sunshine_bound() {
        return Err("请先点击底栏「开启允许被控」完成本机授权，再生成临时协助邀请码。".to_string());
    }

    let clean_auth_key = tailscale_auth_key
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(crate::state::load_host_wan_auth_key);
    if let Some(ref k) = clean_auth_key {
        if !k.starts_with("tskey-") {
            return Err("附带的跨网组网密钥格式不正确（应以 tskey-auth- 开头）".to_string());
        }
        let _ = crate::state::save_host_wan_auth_key(k);
    }

    let (ts, lan_ips, max_hz) = tokio::task::spawn_blocking(|| {
        let ts = query_local_tailscale();
        let lan = finedesk_core::platform::detect_local_lan_ipv4s();
        let displays = finedesk_core::platform::probe_displays();
        let hz = displays
            .iter()
            .find(|d| d.is_primary)
            .or_else(|| displays.first())
            .map(|d| d.max_refresh_hz.max(60))
            .unwrap_or(120);
        (ts, lan, hz)
    })
    .await
    .map_err(|e| format!("获取本机网络地址失败: {e}"))?;

    let mut candidate_ips: Vec<String> = Vec::new();
    for ip in lan_ips {
        if !candidate_ips.contains(&ip) {
            candidate_ips.push(ip);
        }
    }
    if let Some(ts_ip) = ts.self_ipv4.filter(|s| !s.trim().is_empty()) {
        if !candidate_ips.contains(&ts_ip) {
            candidate_ips.push(ts_ip);
        }
    }
    if candidate_ips.is_empty() {
        return Err("未检测到本机可用的局域网或跨网 IP，请检查网络连接后重试。".to_string());
    }

    let host_name = ts
        .self_hostname
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.pairing_bridge.host_name.clone());

    let session = state
        .pairing_bridge
        .create_temp_invite(ttl_minutes, auto_revoke_on_disconnect);

    let code_payload = TempInviteCodePayload {
        v: 1,
        invite_id: session.invite_id.clone(),
        host_name: host_name.clone(),
        candidate_ips: candidate_ips.clone(),
        temp_password: session.temp_password.clone(),
        expires_at_unix: session.expires_at_unix,
        host_max_refresh_hz: max_hz,
        tailscale_auth_key: clean_auth_key.clone(),
    };
    let invite_code = encode_temp_invite_code(&code_payload)?;
    let ttl_clamped = ttl_minutes.clamp(5, 240);
    let share_text = format!(
        "邀请你临时远程协助「{}」（{} 分钟内有效，{}）：\n打开 FineDesk 点击「协助他人」并粘贴下方整段内容即可一键连接：\n{}",
        host_name,
        ttl_clamped,
        if auto_revoke_on_disconnect {
            "断开后自动失效"
        } else {
            "有效期内可手动撤销"
        },
        invite_code
    );

    let meta = TempInviteShareMeta {
        invite_id: session.invite_id.clone(),
        invite_code,
        share_text,
        candidate_ips,
        includes_tailscale_auth_key: clean_auth_key.is_some(),
    };
    if let Ok(mut g) = state.active_temp_invite_meta.lock() {
        *g = Some(meta);
    }

    let view = build_temp_invite_view(&state, Some(session))
        .ok_or_else(|| "生成临时邀请状态失败".to_string())?;
    let _ = app.emit("host://invite-updated", Some(view.clone()));
    Ok(view)
}

#[tauri::command]
pub async fn get_temp_invite_status(app: AppHandle) -> Result<Option<TempInviteView>, String> {
    let state = app.state::<AppState>();
    let current = state.pairing_bridge.get_temp_invite();
    Ok(build_temp_invite_view(&state, current))
}

#[tauri::command]
pub async fn revoke_temp_invite(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    state.pairing_bridge.revoke_temp_invite_async(true).await?;
    if let Ok(mut g) = state.active_temp_invite_meta.lock() {
        *g = None;
    }
    let _ = app.emit("host://invite-updated", Option::<TempInviteView>::None);
    Ok(())
}

/// Foolproof cross-internet onboarding: silently installs Tailscale (using offline MSI if present)
/// and joins the user's tailnet unattended via `tailscale up --auth-key=file:... --unattended`
/// with ZERO browser login required!
#[tauri::command]
pub async fn join_tailscale_with_auth_key(
    app: AppHandle,
    auth_key: String,
) -> Result<TailscaleStatus, String> {
    let clean = auth_key.trim().to_string();
    if !clean.starts_with("tskey-") {
        return Err("无效的组网密钥，请粘贴以 tskey-auth- 开头的 Tailscale AuthKey。".to_string());
    }

    emit_setup_progress(&app, "checking", "正在检测本机跨网组网组件...", 10);
    let current_ts = tokio::task::spawn_blocking(query_local_tailscale)
        .await
        .map_err(|e| format!("检测组网状态失败: {e}"))?;

    let mut ts_msi_path: Option<String> = None;
    if !current_ts.installed {
        let app_prog = app.clone();
        emit_setup_progress(
            &app,
            "preparing",
            "正在准备安全组网组件官方安装包（优先复用本地离线包）...",
            20,
        );
        let path =
            ensure_verified_component_file("tailscale_windows_amd64", move |dl, total, st| {
                let pct = match st {
                    "verifying" => 48,
                    "ready" => 52,
                    _ => {
                        if let Some(t) = total.filter(|&v| v > 0) {
                            20 + ((dl.min(t) * 26) / t) as u8
                        } else {
                            32
                        }
                    }
                };
                emit_setup_progress(
                    &app_prog,
                    "preparing",
                    if st == "verifying" {
                        "正在校验安全组网安装包 SHA256..."
                    } else {
                        "正在下载安全组网组件官方安装包..."
                    },
                    pct,
                );
            })
            .await?;
        ts_msi_path = Some(path.to_string_lossy().into_owned());
    }

    #[cfg(windows)]
    {
        use finedesk_core::platform::windows::uac::{
            ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
        };

        let tmp = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = tmp.join(format!("finedesk_tsjoin_plan_{stamp}.json"));
        let out_path = tmp.join(format!("finedesk_tsjoin_out_{stamp}.json"));

        let plan = ElevatedApplyPlan {
            install_sunshine_msi_path: None,
            install_tailscale_msi_path: ts_msi_path,
            tailscale_auth_key: Some(clean),
            repair_tailscale_service: false,
            sunshine_config_path: None,
            apply_optimal_sunshine_config: false,
            sync_refresh_rate: true,
            use_nvenc: true,
            reset_sunshine_creds: None,
            restart_sunshine_service: false,
            enable_scoped_rdp_100_64: false,
            enable_pairing_bridge_fw_100_64: false,
            allow_lan_in_pairing_bridge_fw: true,
            allow_moonlight_firewall_exe_path: current_moonlight_exe_for_firewall(),
            restore_sunshine_conf_from_latest_bak: false,
            remove_finedesk_firewall_rules: false,
            stop_sunshine_service: false,
            hide_engine_trays: true,
            set_virtual_sink: None,
            finedesk_service_action: None,
            disable_fast_startup_hiberboot: false,
            elevated_update_install: None,
            status_output_path: out_path.to_string_lossy().into_owned(),
        };

        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化跨网入网计划失败: {e}"))?;
        std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时入网计划失败: {e}"))?;

        emit_setup_progress(
            &app,
            "uac",
            "请在系统管理员弹窗点击「是」，随后将自动静默安装并加入安全跨网私网...",
            60,
        );
        if let Err(err) = launch_self_elevated(&plan_path) {
            let _ = std::fs::remove_file(&plan_path);
            return Err(err);
        }

        emit_setup_progress(
            &app,
            "installing",
            "正在静默部署并自动登录安全跨网私网（约 5–20 秒）...",
            74,
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        let elevated_res: ElevatedApplyResult = loop {
            if out_path.is_file() {
                if let Ok(text) = std::fs::read_to_string(&out_path) {
                    if let Ok(parsed) = serde_json::from_str::<ElevatedApplyResult>(&text) {
                        let _ = std::fs::remove_file(&out_path);
                        break parsed;
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = std::fs::remove_file(&plan_path);
                return Err("等待跨网一键入网执行超时（120 秒），请检查网络连接。".into());
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        };

        if !elevated_res.success {
            return Err(format!("自动跨网入网未成功：\n{}", elevated_res.logs.join("\n")));
        }
    }

    emit_setup_progress(&app, "starting", "正在获取跨网加密 IP 与在线设备列表...", 92);
    let mut final_ts = query_local_tailscale();
    for _ in 0..8 {
        if final_ts.installed && final_ts.backend_state == "Running" && final_ts.self_ipv4.is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        final_ts = tokio::task::spawn_blocking(query_local_tailscale)
            .await
            .unwrap_or(final_ts);
    }

    crate::ensure_tailscale_bridge_started(app.clone());
    emit_setup_progress(&app, "done", "跨外网安全私网已就绪！", 100);
    Ok(final_ts)
}

/// Extract optional `tailscale_auth_key` from a pasted `FD-INVITE:...` code and join automatically.
#[tauri::command]
pub async fn join_tailscale_from_invite(
    app: AppHandle,
    raw_text: String,
) -> Result<TailscaleStatus, String> {
    let payload = decode_temp_invite_code(&raw_text)?;
    let key = payload
        .tailscale_auth_key
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| "该临时邀请码未附带跨网组网密钥，请直接打开「跨外网组网」登录同一账号。".to_string())?;
    join_tailscale_with_auth_key(app, key).await
}

/// Standalone 1-click Tailscale installer (for users who prefer standard browser login without enabling Host mode).
#[tauri::command]
pub async fn install_tailscale_only(app: AppHandle) -> Result<TailscaleStatus, String> {
    let current_ts = tokio::task::spawn_blocking(query_local_tailscale)
        .await
        .map_err(|e| format!("检测组网状态失败: {e}"))?;

    if !current_ts.installed {
        let app_prog = app.clone();
        emit_setup_progress(
            &app,
            "preparing",
            "正在准备安全组网组件官方安装包（优先复用本地离线包）...",
            20,
        );
        let path =
            ensure_verified_component_file("tailscale_windows_amd64", move |dl, total, st| {
                let pct = match st {
                    "verifying" => 52,
                    "ready" => 56,
                    _ => {
                        if let Some(t) = total.filter(|&v| v > 0) {
                            20 + ((dl.min(t) * 30) / t) as u8
                        } else {
                            35
                        }
                    }
                };
                emit_setup_progress(
                    &app_prog,
                    "preparing",
                    if st == "verifying" {
                        "正在校验安全组网安装包 SHA256..."
                    } else {
                        "正在下载安全组网官方安装包..."
                    },
                    pct,
                );
            })
            .await?;

        #[cfg(windows)]
        {
            use finedesk_core::platform::windows::uac::{
                ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
            };

            let tmp = std::env::temp_dir();
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let plan_path = tmp.join(format!("finedesk_tsonly_plan_{stamp}.json"));
            let out_path = tmp.join(format!("finedesk_tsonly_out_{stamp}.json"));

            let plan = ElevatedApplyPlan {
                install_sunshine_msi_path: None,
                install_tailscale_msi_path: Some(path.to_string_lossy().into_owned()),
                tailscale_auth_key: None,
            repair_tailscale_service: false,
                sunshine_config_path: None,
                apply_optimal_sunshine_config: false,
                sync_refresh_rate: true,
                use_nvenc: true,
                reset_sunshine_creds: None,
                restart_sunshine_service: false,
                enable_scoped_rdp_100_64: false,
                enable_pairing_bridge_fw_100_64: false,
                allow_lan_in_pairing_bridge_fw: true,
                allow_moonlight_firewall_exe_path: current_moonlight_exe_for_firewall(),
                restore_sunshine_conf_from_latest_bak: false,
                remove_finedesk_firewall_rules: false,
                stop_sunshine_service: false,
                hide_engine_trays: true,
                set_virtual_sink: None,
                finedesk_service_action: None,
                disable_fast_startup_hiberboot: false,
                elevated_update_install: None,
                status_output_path: out_path.to_string_lossy().into_owned(),
            };
            let raw = serde_json::to_string_pretty(&plan)
                .map_err(|e| format!("序列化安装计划失败: {e}"))?;
            std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时计划失败: {e}"))?;

            emit_setup_progress(&app, "uac", "请在系统管理员弹窗点击「是」完成静默安装...", 65);
            if let Err(err) = launch_self_elevated(&plan_path) {
                let _ = std::fs::remove_file(&plan_path);
                return Err(err);
            }

            let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
            let elevated_res: ElevatedApplyResult = loop {
                if out_path.is_file() {
                    if let Ok(text) = std::fs::read_to_string(&out_path) {
                        if let Ok(parsed) = serde_json::from_str::<ElevatedApplyResult>(&text) {
                            let _ = std::fs::remove_file(&out_path);
                            break parsed;
                        }
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    let _ = std::fs::remove_file(&plan_path);
                    return Err("等待安装安全组网组件超时（120 秒）".into());
                }
                tokio::time::sleep(Duration::from_millis(400)).await;
            };
            if !elevated_res.success {
                return Err(format!("安装安全组网组件失败：\n{}", elevated_res.logs.join("\n")));
            }
        }
    }

    let _ = launch_tailscale_login().await;
    emit_setup_progress(&app, "done", "已安装并拉起安全组网登录页，登录完成后返回即可自动发现设备。", 100);
    tokio::task::spawn_blocking(query_local_tailscale)
        .await
        .map_err(|e| format!("查询组网状态失败: {e}"))
}

/// Safely open an allowlisted official URL (e.g., Tailscale Auth Keys console) in the default browser.
#[tauri::command]
pub async fn open_external_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let allowed = trimmed.starts_with("https://login.tailscale.com/")
        || trimmed.starts_with("https://tailscale.com/")
        || trimmed.starts_with("https://github.com/FineDesk/")
        || trimmed == "https://finedesk.cc"
        || trimmed.starts_with("https://finedesk.cc/");
    if !allowed {
        return Err("仅允许打开受信任的官方链接".to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("打开浏览器失败: {e}"))?;
    }
    Ok(())
}

/// Encode a `PortableClientBundle` into a compact single-line `FD-SHARE:<base64url>` string
/// that won't break formatting when pasted in WeChat/QQ.
#[tauri::command]
pub async fn encode_portable_share_code(bundle: PortableClientBundle) -> Result<String, String> {
    let json = serde_json::to_vec(&bundle).map_err(|e| format!("编码分享配置失败: {e}"))?;
    Ok(format!("FD-SHARE:{}", encode_base64url(&json)))
}

/// Decode either a compact `FD-SHARE:<base64url>` string (even embedded in chat text) or raw JSON
/// into a `PortableClientBundle`.
#[tauri::command]
pub async fn decode_portable_share_code(raw_text: String) -> Result<PortableClientBundle, String> {
    let trimmed = raw_text.trim();
    if let Some(pos) = trimmed.find("FD-SHARE:") {
        let rest = &trimmed[pos + "FD-SHARE:".len()..];
        let token: String = rest
            .chars()
            .take_while(|c| {
                c.is_ascii_alphanumeric()
                    || *c == '-'
                    || *c == '_'
                    || *c == '='
                    || *c == '+'
                    || *c == '/'
            })
            .collect();
        let bytes = decode_base64url(&token)?;
        return serde_json::from_slice::<PortableClientBundle>(&bytes)
            .map_err(|e| format!("解析分享码失败: {e}"));
    }
    serde_json::from_str::<PortableClientBundle>(trimmed)
        .map_err(|e| format!("格式无法识别，请粘贴完整的 FineDesk 分享码或 JSON 配置: {e}"))
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineTrayStatusView {
    pub sunshine_installed: bool,
    pub sunshine_tray_hidden: bool,
    pub tailscale_installed: bool,
    pub tailscale_tray_hidden: bool,
    pub all_hidden: bool,
}

#[tauri::command]
pub async fn get_engine_tray_status() -> Result<EngineTrayStatusView, String> {
    #[cfg(windows)]
    {
        let st = tokio::task::spawn_blocking(
            finedesk_core::platform::windows::uac::probe_engine_tray_status,
        )
        .await
        .map_err(|e| format!("检测后台引擎托盘状态失败: {e}"))?;
        Ok(EngineTrayStatusView {
            sunshine_installed: st.sunshine_installed,
            sunshine_tray_hidden: st.sunshine_tray_hidden,
            tailscale_installed: st.tailscale_installed,
            tailscale_tray_hidden: st.tailscale_tray_hidden,
            all_hidden: st.all_hidden,
        })
    }
    #[cfg(not(windows))]
    {
        Ok(EngineTrayStatusView {
            sunshine_installed: false,
            sunshine_tray_hidden: true,
            tailscale_installed: false,
            tailscale_tray_hidden: true,
            all_hidden: true,
        })
    }
}

/// One-click silent background mode: writes `system_tray = disabled` into Sunshine config,
/// removes Tailscale Startup tray shortcut, stops `tailscale-ipn.exe`, and keeps both services running.
#[tauri::command]
pub async fn apply_silent_engine_mode(app: AppHandle) -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        use finedesk_core::platform::windows::uac::{
            ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
        };

        let tmp = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = tmp.join(format!("finedesk_silent_plan_{stamp}.json"));
        let out_path = tmp.join(format!("finedesk_silent_out_{stamp}.json"));

        let plan = ElevatedApplyPlan {
            install_sunshine_msi_path: None,
            install_tailscale_msi_path: None,
            tailscale_auth_key: None,
            repair_tailscale_service: false,
            sunshine_config_path: None,
            apply_optimal_sunshine_config: false,
            sync_refresh_rate: true,
            use_nvenc: true,
            reset_sunshine_creds: None,
            restart_sunshine_service: false,
            enable_scoped_rdp_100_64: false,
            enable_pairing_bridge_fw_100_64: false,
            allow_lan_in_pairing_bridge_fw: true,
            allow_moonlight_firewall_exe_path: current_moonlight_exe_for_firewall(),
            restore_sunshine_conf_from_latest_bak: false,
            remove_finedesk_firewall_rules: false,
            stop_sunshine_service: false,
            hide_engine_trays: true,
            set_virtual_sink: None,
            finedesk_service_action: None,
            disable_fast_startup_hiberboot: false,
            elevated_update_install: None,
            status_output_path: out_path.to_string_lossy().into_owned(),
        };
        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化静默模式计划失败: {e}"))?;
        std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时计划失败: {e}"))?;

        if let Err(err) = launch_self_elevated(&plan_path) {
            let _ = std::fs::remove_file(&plan_path);
            return Err(err);
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let elevated_res: ElevatedApplyResult = loop {
            if out_path.is_file() {
                if let Ok(text) = std::fs::read_to_string(&out_path) {
                    if let Ok(parsed) = serde_json::from_str::<ElevatedApplyResult>(&text) {
                        let _ = std::fs::remove_file(&out_path);
                        break parsed;
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = std::fs::remove_file(&plan_path);
                return Err("等待开启后台静默模式超时（60 秒）".into());
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        };
        if !elevated_res.success {
            return Err(format!(
                "开启后台静默模式失败：\n{}",
                elevated_res.logs.join("\n")
            ));
        }

        // Wait briefly if SunshineService restarted so UI status reflects ready state
        let _ = wait_for_sunshine_ready(20).await;
        if let Ok(view) = get_host_pairing_status(app.clone()).await {
            let _ = app.emit("host://pairing-updated", view);
        }
        Ok(elevated_res.logs)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Ok(vec!["当前系统无需隐藏引擎托盘".into()])
    }
}

// ---------------------------------------------------------------------------
// P0: Zero-Knowledge 8-Digit Blind Mailbox Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_relay_settings() -> Result<RelaySettings, String> {
    Ok(crate::state::load_relay_settings())
}

#[tauri::command]
pub async fn save_relay_settings(
    app: AppHandle,
    relay_url: String,
    ttl_secs: Option<u64>,
) -> Result<RelaySettings, String> {
    let trimmed = relay_url.trim();
    let normalized_url = if trimmed.is_empty() {
        String::new()
    } else {
        normalize_relay_url(trimmed)?
    };
    let current = crate::state::load_relay_settings();
    let next = RelaySettings {
        relay_url: normalized_url,
        ttl_secs: ttl_secs
            .unwrap_or(current.ttl_secs)
            .clamp(MIN_RELAY_TTL_SECS, MAX_RELAY_TTL_SECS),
    };
    crate::state::save_relay_settings(&next)?;
    crate::spawn_sync_daemon_config(&app);
    Ok(next)
}

#[tauri::command]
pub async fn test_relay_connection(
    relay_url: Option<String>,
) -> Result<RelayHealthResult, String> {
    let effective = relay_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::state::load_relay_settings().relay_url);
    probe_relay_health(&effective).await
}

#[tauri::command]
pub async fn publish_share_short_code(
    bundle: PortableClientBundle,
    relay_url_override: Option<String>,
) -> Result<ShortCodeDepositResult, String> {
    let settings = crate::state::load_relay_settings();
    let effective_url = relay_url_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| settings.relay_url.clone());
    let share_code = encode_portable_share_code(bundle).await?;
    let ttl = if settings.ttl_secs >= MIN_RELAY_TTL_SECS {
        settings.ttl_secs
    } else {
        DEFAULT_RELAY_TTL_SECS
    };
    deposit_short_code(&effective_url, RelayPayloadKind::Share, &share_code, ttl).await
}

#[tauri::command]
pub async fn publish_invite_short_code(
    invite_code: String,
    relay_url_override: Option<String>,
) -> Result<ShortCodeDepositResult, String> {
    let settings = crate::state::load_relay_settings();
    let effective_url = relay_url_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| settings.relay_url.clone());
    let ttl = if settings.ttl_secs >= MIN_RELAY_TTL_SECS {
        settings.ttl_secs
    } else {
        DEFAULT_RELAY_TTL_SECS
    };
    deposit_short_code(&effective_url, RelayPayloadKind::Invite, &invite_code, ttl).await
}

#[tauri::command]
pub async fn revoke_relay_short_code(
    slot_id: String,
    relay_url_override: Option<String>,
) -> Result<(), String> {
    let effective_url = relay_url_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::state::load_relay_settings().relay_url);
    if effective_url.trim().is_empty() {
        return Ok(());
    }
    delete_short_code(&effective_url, &slot_id).await
}

// ---------------------------------------------------------------------------
// P1: Lock-Free Clipboard Auto-Capture for Host `tskey-auth-...`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct CapturedAuthKeyEvent {
    pub auth_key: String,
    pub key_preview: String,
    pub host_tailscale_online: bool,
    pub host_tailscale_ipv4: Option<String>,
}

fn mask_auth_key_preview(key: &str) -> String {
    if key.len() <= 20 {
        return "tskey-auth-••••".to_string();
    }
    let head: String = key.chars().take(15).collect();
    let tail: String = key.chars().rev().take(4).collect::<String>().chars().rev().collect();
    format!("{head}••••{tail}")
}

/// Start a strictly scoped, lock-free clipboard watcher for `tskey-auth-...`:
/// - Waits ONLY via lock-free `GetClipboardSequenceNumber()` (zero `OpenClipboard` contention).
/// - Yields `150ms` after any clipboard change so UU Remote / ToDesk / Snipaste / Ditto read first.
/// - Executes at most one `<0.1ms` read-only snapshot (silent retry if busy) and NEVER calls `EmptyClipboard()`.
/// - Stops immediately upon capturing a valid `tskey-auth-...` key or when modal closes (max 10 min ceiling).
#[tauri::command]
pub async fn start_auth_key_clipboard_watch(app: AppHandle) -> Result<(), String> {
    let stop_flag = Arc::new(AtomicBool::new(false));
    {
        let state = app.state::<AppState>();
        if let Ok(mut g) = state.clipboard_watch_stop.lock() {
            if let Some(prev) = g.take() {
                prev.store(true, Ordering::Relaxed);
            }
            *g = Some(stop_flag.clone());
        }
    }

    let mut last_seq = tokio::task::spawn_blocking(finedesk_core::platform::clipboard_sequence_number)
        .await
        .unwrap_or(0);

    let app_bg = app.clone();
    tauri::async_runtime::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        ticker.tick().await; // consume initial immediate tick

        while !stop_flag.load(Ordering::Relaxed) && tokio::time::Instant::now() < deadline {
            ticker.tick().await;
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }

            let cur_seq = tokio::task::spawn_blocking(
                finedesk_core::platform::clipboard_sequence_number,
            )
            .await
            .unwrap_or(last_seq);

            if cur_seq == last_seq {
                continue;
            }
            last_seq = cur_seq;

            // Mandatory polite yield (150ms) so remote-control / screenshot tools finish first
            tokio::time::sleep(Duration::from_millis(150)).await;
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }

            // Up to 3 brief read-only attempts if clipboard is momentarily busy; never throws or writes
            let mut captured_text: Option<String> = None;
            for attempt in 0..3 {
                let res = tokio::task::spawn_blocking(
                    finedesk_core::platform::read_clipboard_text_readonly,
                )
                .await
                .unwrap_or(Ok(None));
                match res {
                    Ok(opt) => {
                        captured_text = opt;
                        break;
                    }
                    Err(()) => {
                        if attempt < 2 && !stop_flag.load(Ordering::Relaxed) {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                        }
                    }
                }
            }

            if let Some(ref raw) = captured_text {
                if let Some(valid_key) = finedesk_core::platform::extract_tailscale_auth_key(raw) {
                    stop_flag.store(true, Ordering::Relaxed);
                    let _ = crate::state::save_host_wan_auth_key(&valid_key);
                    let ts = tokio::task::spawn_blocking(query_local_tailscale)
                        .await
                        .ok();
                    let host_online = ts
                        .as_ref()
                        .is_some_and(|s| s.installed && s.backend_state == "Running");
                    let host_ipv4 = ts.and_then(|s| s.self_ipv4);

                    let ev = CapturedAuthKeyEvent {
                        key_preview: mask_auth_key_preview(&valid_key),
                        auth_key: valid_key,
                        host_tailscale_online: host_online,
                        host_tailscale_ipv4: host_ipv4,
                    };
                    let _ = app_bg.emit("host://auth-key-captured", ev);
                    break;
                }
            }
        }

        // Clear handle if it still points to this watcher
        let st = app_bg.state::<AppState>();
        if let Ok(mut g) = st.clipboard_watch_stop.lock() {
            if g.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &stop_flag)) {
                *g = None;
            }
        }
    });

    Ok(())
}

#[tauri::command]
pub async fn stop_auth_key_clipboard_watch(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    if let Ok(mut g) = state.clipboard_watch_stop.lock() {
        if let Some(flag) = g.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn get_local_audio_status() -> Result<finedesk_core::platform::AudioEnvironmentStatus, String> {
    tokio::task::spawn_blocking(finedesk_core::platform::probe_audio_environment)
        .await
        .map_err(|e| format!("检测本机音频设备失败: {e}"))
}

#[tauri::command]
pub async fn fix_local_audio_routing() -> Result<String, String> {
    tokio::task::spawn_blocking(finedesk_core::platform::auto_fix_audio_routing_for_remote)
        .await
        .map_err(|e| format!("自动修正音频设备任务异常: {e}"))?
}

#[tauri::command]
pub async fn get_client_preferences() -> Result<crate::state::ClientPreferences, String> {
    Ok(crate::state::load_client_preferences())
}

#[tauri::command]
pub async fn set_auto_enable_mic_on_connect(
    enabled: bool,
) -> Result<crate::state::ClientPreferences, String> {
    let mut prefs = crate::state::load_client_preferences();
    prefs.auto_enable_mic_on_connect = enabled;
    crate::state::save_client_preferences(&prefs)?;
    Ok(prefs)
}

#[tauri::command]
pub async fn set_minimize_to_tray_on_close(
    app: AppHandle,
    enabled: bool,
) -> Result<crate::state::ClientPreferences, String> {
    let mut prefs = crate::state::load_client_preferences();
    prefs.minimize_to_tray_on_close = enabled;
    crate::state::save_client_preferences(&prefs)?;
    let st = app.state::<AppState>();
    st.minimize_to_tray_on_close
        .store(enabled, Ordering::SeqCst);
    Ok(prefs)
}

#[tauri::command]
pub async fn get_windows_autostart_status() -> Result<finedesk_core::platform::AutoStartStatus, String>
{
    tokio::task::spawn_blocking(finedesk_core::platform::probe_windows_autostart)
        .await
        .map_err(|e| format!("检测开机自启状态失败: {e}"))
}

#[tauri::command]
pub async fn set_windows_autostart(
    enabled: bool,
    start_minimized: Option<bool>,
) -> Result<finedesk_core::platform::AutoStartStatus, String> {
    let min = start_minimized.unwrap_or(true);
    let st = tokio::task::spawn_blocking(move || finedesk_core::platform::set_windows_autostart(enabled, min))
        .await
        .map_err(|e| format!("设置开机自启任务异常: {e}"))??;
    let mut prefs = crate::state::load_client_preferences();
    prefs.windows_autostart_opt_out = !enabled;
    let _ = crate::state::save_client_preferences(&prefs);
    Ok(st)
}

#[tauri::command]
pub async fn resume_tailscale_unattended(
) -> Result<finedesk_core::engines::tailscale::TailscaleResumeOutcome, String> {
    let first = tokio::task::spawn_blocking(
        finedesk_core::engines::tailscale::ensure_tailscale_unattended_and_resume,
    )
    .await
    .map_err(|e| format!("唤醒跨外网私网任务异常: {e}"))?;

    if first.resumed || first.needs_login || first.status.backend_state == "Running" {
        return Ok(first);
    }

    // On Windows, starting a stopped `Tailscale` service or enabling `--unattended` for the first
    // time requires Administrator UAC elevation. Automatically run our 1-click elevated repair!
    #[cfg(windows)]
    {
        use finedesk_core::platform::windows::uac::{
            ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = std::env::temp_dir().join(format!(
            "finedesk_ts_repair_plan_{}_{}.json",
            std::process::id(),
            stamp
        ));
        let out_path = std::env::temp_dir().join(format!(
            "finedesk_ts_repair_out_{}_{}.json",
            std::process::id(),
            stamp
        ));
        let plan = ElevatedApplyPlan {
            repair_tailscale_service: true,
            status_output_path: out_path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let plan_json = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化跨网服务修复计划失败: {e}"))?;
        std::fs::write(&plan_path, plan_json)
            .map_err(|e| format!("写入跨网服务修复计划失败: {e}"))?;
        if let Err(uac_err) = launch_self_elevated(&plan_path) {
            let _ = std::fs::remove_file(&plan_path);
            return Ok(finedesk_core::engines::tailscale::TailscaleResumeOutcome {
                attempted: true,
                resumed: false,
                unattended_applied: first.unattended_applied,
                needs_login: false,
                detail: format!("需要管理员权限启动 Tailscale 服务：{uac_err}"),
                status: first.status,
            });
        }

        let mut elevated_logs = Vec::new();
        for _ in 0..70 {
            if let Ok(raw) = std::fs::read_to_string(&out_path) {
                if let Ok(res) = serde_json::from_str::<ElevatedApplyResult>(&raw) {
                    elevated_logs = res.logs;
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        let _ = std::fs::remove_file(&out_path);

        let after = tokio::task::spawn_blocking(
            finedesk_core::engines::tailscale::query_local_tailscale,
        )
        .await
        .map_err(|e| format!("复检跨外网状态异常: {e}"))?;
        let resumed = after.installed && after.backend_state == "Running";
        let needs_login = matches!(
            after.backend_state.as_str(),
            "NeedsLogin" | "NeedsMachineAuth"
        );
        let detail = if resumed {
            "已管理员拉起 Tailscale 服务并锁定开机自动重连！".into()
        } else if needs_login {
            "Tailscale 服务已拉起，但当前未登录，请通过「添加电脑」输入办公室主机的 8 位码一键入网。".into()
        } else if !elevated_logs.is_empty() {
            format!(
                "提权修复后状态：{}（{}）",
                after.backend_state,
                elevated_logs.join("；")
            )
        } else {
            format!(
                "提权修复超时或未就绪（当前状态：{}）",
                after.backend_state
            )
        };

        return Ok(finedesk_core::engines::tailscale::TailscaleResumeOutcome {
            attempted: true,
            resumed,
            unattended_applied: resumed,
            needs_login,
            detail,
            status: after,
        });
    }

    #[cfg(not(windows))]
    Ok(first)
}

#[tauri::command]
pub async fn quit_finedesk_app(app: AppHandle) -> Result<(), String> {
    crate::trigger_clean_app_exit(&app);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct HostMuteStatusView {
    pub sunshine_installed: bool,
    pub sunshine_running: bool,
    pub sunshine_bound: bool,
    pub enabled: bool,
    /// `"virtual_sink"` | `"steam_auto"` | `"disabled"` | `"invalid_sink"`
    pub active_mode: String,
    pub steam_speakers_present: bool,
    pub configured_virtual_sink: Option<String>,
    pub configured_sink_name: Option<String>,
    pub configured_sink_unsafe: bool,
    pub recommended_sink_id: Option<String>,
    pub recommended_sink_name: Option<String>,
    pub candidates: Vec<finedesk_core::platform::PlaybackSinkCandidate>,
}

#[tauri::command]
pub async fn get_host_mute_status(app: AppHandle) -> Result<HostMuteStatusView, String> {
    let ss = finedesk_core::platform::probe_sunshine_service().await;
    let candidates = tokio::task::spawn_blocking(finedesk_core::platform::list_playback_sink_candidates)
        .await
        .map_err(|e| format!("枚举本机音频播放设备失败: {e}"))?;

    let sunshine_bound = {
        let st = app.state::<AppState>();
        st.pairing_bridge.get_config().sunshine_bound()
    };

    let conf_path = ss
        .real_config_path
        .clone()
        .unwrap_or_else(|| r"C:\Program Files\Sunshine\config\sunshine.conf".into());
    let conf_content = std::fs::read_to_string(&conf_path).unwrap_or_default();
    let configured_virtual_sink = read_sunshine_conf_value(&conf_content, "virtual_sink");

    let steam_speakers_present = candidates
        .iter()
        .any(|c| c.friendly_name.to_ascii_lowercase().contains("steam streaming speakers"));

    let matched = configured_virtual_sink
        .as_deref()
        .and_then(|v| finedesk_core::platform::match_configured_sink(v, &candidates));

    let configured_sink_name = matched.map(|c| c.friendly_name.clone());
    let configured_sink_unsafe = matched.is_some_and(|c| !c.safe_for_mute_sink);

    let (enabled, active_mode) = match (&configured_virtual_sink, matched) {
        (Some(_), Some(c)) if c.safe_for_mute_sink => (true, "virtual_sink".to_string()),
        (Some(_), _) => (false, "invalid_sink".to_string()),
        (None, _) if steam_speakers_present => (true, "steam_auto".to_string()),
        (None, _) => (false, "disabled".to_string()),
    };

    let best = finedesk_core::platform::pick_best_silent_virtual_sink(&candidates);

    Ok(HostMuteStatusView {
        sunshine_installed: ss.installed,
        sunshine_running: ss.service_running,
        sunshine_bound,
        enabled,
        active_mode,
        steam_speakers_present,
        configured_virtual_sink,
        configured_sink_name,
        configured_sink_unsafe,
        recommended_sink_id: best.as_ref().map(|b| b.device_id.clone()),
        recommended_sink_name: best.as_ref().map(|b| b.friendly_name.clone()),
        candidates,
    })
}

/// Enable or disable Host Auto-Mute During Remote Session by writing/clearing `virtual_sink`
/// in local Sunshine config and restarting Sunshine gracefully.
/// Uses bound Sunshine local HTTPS API (`POST /api/config` + `POST /api/restart`) for zero UAC;
/// falls back to UAC elevated plan if local Sunshine credentials are not bound yet.
#[tauri::command]
pub async fn set_host_auto_mute(
    app: AppHandle,
    enabled: bool,
    sink_device_id: Option<String>,
) -> Result<HostMuteStatusView, String> {
    let ss = finedesk_core::platform::probe_sunshine_service().await;
    if !ss.installed {
        return Err("本机尚未安装超清画面被控引擎，请先启用本机被控后再开启远控静音。".into());
    }

    let candidates = tokio::task::spawn_blocking(finedesk_core::platform::list_playback_sink_candidates)
        .await
        .map_err(|e| format!("枚举本机音频播放设备失败: {e}"))?;

    let desired_sink_id: Option<String> = if enabled {
        let chosen = if let Some(req_id) = sink_device_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            finedesk_core::platform::match_configured_sink(req_id, &candidates)
                .cloned()
                .ok_or_else(|| "所选静音音频通道当前未在线，请刷新音频列表后重试。".to_string())?
        } else {
            finedesk_core::platform::pick_best_silent_virtual_sink(&candidates).ok_or_else(|| {
                "当前电脑未检测到空闲的静音数字口或显示器音频口，请在下拉列表中手动确认并选择未接音箱的音频通道。".to_string()
            })?
        };

        if !chosen.safe_for_mute_sink {
            return Err(format!(
                "已安全拦截：不能将「{}」设为远控静音通道（{}）。",
                chosen.friendly_name, chosen.reason
            ));
        }
        Some(chosen.device_id)
    } else {
        None
    };

    let bound_creds = {
        let st = app.state::<AppState>();
        let cfg = st.pairing_bridge.get_config();
        match (cfg.sunshine_username, cfg.sunshine_password) {
            (Some(u), Some(p)) if !u.trim().is_empty() && !p.is_empty() => Some((u, p)),
            _ => None,
        }
    };

    let mut applied_via_api = false;
    if let Some((u, p)) = bound_creds {
        if ss.service_running {
            if update_sunshine_config_key_and_restart(
                &u,
                &p,
                "virtual_sink",
                desired_sink_id.as_deref(),
            )
            .await
            .is_ok()
            {
                applied_via_api = true;
                // Wait briefly for Sunshine to drop its previous listener before polling readiness
                tokio::time::sleep(Duration::from_millis(1800)).await;
                let _ = wait_for_sunshine_ready(28).await;
            }
        }
    }

    if !applied_via_api {
        #[cfg(windows)]
        {
            use finedesk_core::platform::windows::uac::{
                ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
            };

            let tmp = std::env::temp_dir();
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let plan_path = tmp.join(format!("finedesk_mute_plan_{stamp}.json"));
            let out_path = tmp.join(format!("finedesk_mute_out_{stamp}.json"));

            let plan = ElevatedApplyPlan {
                install_sunshine_msi_path: None,
                install_tailscale_msi_path: None,
                tailscale_auth_key: None,
            repair_tailscale_service: false,
                sunshine_config_path: None,
                apply_optimal_sunshine_config: false,
                sync_refresh_rate: true,
                use_nvenc: true,
                reset_sunshine_creds: None,
                restart_sunshine_service: true,
                enable_scoped_rdp_100_64: false,
                enable_pairing_bridge_fw_100_64: false,
                allow_lan_in_pairing_bridge_fw: true,
                allow_moonlight_firewall_exe_path: current_moonlight_exe_for_firewall(),
                restore_sunshine_conf_from_latest_bak: false,
                remove_finedesk_firewall_rules: false,
                stop_sunshine_service: false,
                hide_engine_trays: false,
                set_virtual_sink: Some(desired_sink_id.unwrap_or_default()),
                finedesk_service_action: None,
                disable_fast_startup_hiberboot: false,
                elevated_update_install: None,
                status_output_path: out_path.to_string_lossy().into_owned(),
            };
            let raw = serde_json::to_string_pretty(&plan)
                .map_err(|e| format!("序列化宿主机静音计划失败: {e}"))?;
            std::fs::write(&plan_path, raw).map_err(|e| format!("写入临时计划失败: {e}"))?;

            if let Err(err) = launch_self_elevated(&plan_path) {
                let _ = std::fs::remove_file(&plan_path);
                return Err(err);
            }

            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            let elevated_res: ElevatedApplyResult = loop {
                if out_path.is_file() {
                    if let Ok(text) = std::fs::read_to_string(&out_path) {
                        if let Ok(parsed) = serde_json::from_str::<ElevatedApplyResult>(&text) {
                            let _ = std::fs::remove_file(&out_path);
                            break parsed;
                        }
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    let _ = std::fs::remove_file(&plan_path);
                    return Err("等待应用宿主机静音配置超时（60 秒）".into());
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            };
            if !elevated_res.success {
                return Err(format!(
                    "应用宿主机静音配置失败：\n{}",
                    elevated_res.logs.join("\n")
                ));
            }
            let _ = wait_for_sunshine_ready(28).await;
        }
        #[cfg(not(windows))]
        {
            return Err("宿主机远控自动静音目前仅支持 Windows。".into());
        }
    }

    get_host_mute_status(app).await
}

#[tauri::command]
pub async fn open_windows_sound_settings() -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", "ms-settings:sound"])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| format!("打开 Windows 声音设置失败: {e}"))?;
    }
    Ok(())
}

/// Download official VB-CABLE free signed Windows virtual audio driver pack to a guaranteed-writable
/// runtime drivers folder, extract it, and launch `VBCABLE_Setup_x64.exe` with standard Windows UAC prompt.
#[tauri::command]
pub async fn install_vbcable_virtual_mic() -> Result<String, String> {
    let driver_dir = finedesk_core::engines::installer::resolve_writable_runtime_root()
        .join("drivers")
        .join("vbcable");
    let setup_exe = finedesk_core::platform::download_and_extract_vbcable(&driver_dir).await?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let exe_s = setup_exe.to_string_lossy().replace('\'', "''");
        let dir_s = driver_dir.to_string_lossy().replace('\'', "''");
        let ps_cmd = format!(
            "Start-Process -FilePath '{}' -WorkingDirectory '{}' -Verb RunAs",
            exe_s, dir_s
        );
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_cmd])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| format!("拉起 VB-CABLE 安装向导失败: {e}"))?;
    }

    Ok("已拉起 VB-CABLE 官方虚拟麦克风安装程序！请在弹出的窗口中点击「Install Driver」，安装后点「刷新音频状态」即可（若系统默认扬声器或麦克风被驱动抢占，点击「一键恢复物理扬声器 / 麦克风」切回实体设备；远控时 FineDesk 会自动临时切换虚拟麦并在断开后复原）。".to_string())
}

#[tauri::command]
pub async fn check_app_update(
) -> Result<finedesk_core::engines::updater::AppUpdateCheckResult, String> {
    Ok(finedesk_core::engines::updater::check_github_latest_release().await)
}
