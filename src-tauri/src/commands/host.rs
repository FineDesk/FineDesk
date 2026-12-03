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
    IncomingPairApproval, PAIRING_BRIDGE_PORT, generate_six_digit_password,
};
use finedesk_core::engines::preflight::run_host_preflight;
use finedesk_core::engines::sunshine::{
    SunshineConfigOptions, merge_optimal_sunshine_conf, wait_for_sunshine_ready,
};
use finedesk_core::engines::sunshine_api::{
    HostIncomingSessionStatus, MANAGED_SUNSHINE_USERNAME, SunshineAuthState,
    auto_initialize_sunshine_credentials, close_active_sunshine_app, probe_sunshine_auth_state,
    probe_sunshine_serverinfo_busy, verify_sunshine_credentials,
};
use finedesk_core::engines::tailscale::query_local_tailscale;
use finedesk_core::model::{DeviceCard, PortableClientBundle, PreflightReport};

use crate::state::{
    AppState, host_pairing_config_path, is_host_credentials_encrypted_on_disk,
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

        let plan = ElevatedApplyPlan {
            install_sunshine_msi_path: sunshine_msi_path.clone(),
            install_tailscale_msi_path: tailscale_msi_path.clone(),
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
            restore_sunshine_conf_from_latest_bak: false,
            remove_finedesk_firewall_rules: false,
            stop_sunshine_service: false,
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
                return Err("等待后台提权部署结果超时（180 秒），请在高级诊断中查看服务状态。".into());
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

    // 6. Dynamically start Tailscale-scoped pairing bridge if Tailscale IP just came online
    crate::ensure_tailscale_bridge_started(app.clone());

    let ts_after = tokio::task::spawn_blocking(query_local_tailscale)
        .await
        .ok();
    let needs_tailscale_login = ts_after
        .as_ref()
        .is_some_and(|s| s.installed && s.backend_state != "Running");

    let pairing_status = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", pairing_status.clone());
    emit_setup_progress(&app, "done", "本机被控服务已全部配置完成！", 100);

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

    let view = get_host_pairing_status(app.clone()).await?;
    let _ = app.emit("host://pairing-updated", view.clone());
    Ok(view)
}

#[tauri::command]
pub async fn launch_tailscale_login() -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::path::Path;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let gui = Path::new(r"C:\Program Files\Tailscale\tailscale-ipn.exe");
        if gui.is_file() {
            let _ = Command::new(gui).spawn();
        }
        let cli = Path::new(r"C:\Program Files\Tailscale\tailscale.exe");
        if cli.is_file() {
            let _ = Command::new(cli)
                .args(["up"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            return Ok(());
        }
        Err("未找到 Tailscale 客户端程序，请先勾选安装安全组网组件。".into())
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
            restore_sunshine_conf_from_latest_bak: restore_sunshine_conf,
            remove_finedesk_firewall_rules: remove_firewall_rules,
            stop_sunshine_service,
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
            sunshine_config_path: None,
            apply_optimal_sunshine_config: false,
            sync_refresh_rate: true,
            use_nvenc: true,
            reset_sunshine_creds: None,
            restart_sunshine_service: false,
            enable_scoped_rdp_100_64: false,
            enable_pairing_bridge_fw_100_64: true,
            allow_lan_in_pairing_bridge_fw: include_lan,
            restore_sunshine_conf_from_latest_bak: false,
            remove_finedesk_firewall_rules: false,
            stop_sunshine_service: false,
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
