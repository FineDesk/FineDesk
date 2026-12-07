use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::net::UdpSocket as TokioUdpSocket;

use finedesk_core::engines::pairing_bridge::unix_now_secs;
use finedesk_core::engines::relay::{
    claim_short_code, normalize_relay_url, normalize_short_code,
};
use finedesk_core::engines::wol::{
    DEFAULT_WOL_PORT, WolChannelInvite, WolChannelRole, WolChannelSecretEntry, WolLocalConfig,
    WolReadinessReport, WolRelayCommand, WolSendStatus, WolWakeResult, build_magic_packet,
    compute_directed_broadcast, decode_wol_channel_invite, decrypt_channel_secret,
    encode_wol_channel_invite, evaluate_wol_readiness, format_mac_address,
    generate_channel_id_and_secret, generate_wol_request_id, ip_in_cidr,
    load_wol_local_config_at, normalize_mac_address, parse_mac_address, save_wol_local_config_at,
    send_wol_via_relay, wake_lan_direct,
};

pub fn wol_config_path() -> PathBuf {
    crate::state::config_file_path("wol-config.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolChannelView {
    pub channel_id: String,
    pub label: String,
    pub has_secret: bool,
    pub relay_url: Option<String>,
    pub role: WolChannelRole,
    pub lan_subnet_cidr: Option<String>,
    pub helper_target_macs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolConfigView {
    pub helper_enabled: bool,
    pub helper_poll_interval_secs: u64,
    pub channels: Vec<WolChannelView>,
    pub local_macs: Vec<String>,
    pub local_lan_ips: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolChannelUpsert {
    pub channel_id: String,
    pub label: String,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub relay_url: Option<String>,
    pub role: WolChannelRole,
    #[serde(default)]
    pub lan_subnet_cidr: Option<String>,
    #[serde(default)]
    pub helper_target_macs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateWolInviteResult {
    pub channel_id: String,
    pub invite_code: String,
    pub relay_url: Option<String>,
    pub target_macs: Vec<String>,
    pub config: WolConfigView,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportWolInviteResult {
    pub channel_id: String,
    pub label: String,
    pub relay_url: Option<String>,
    pub target_macs: Vec<String>,
    pub config: WolConfigView,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolSelfTestResult {
    pub verified_102_bytes: bool,
    pub received_port: u16,
    pub target_mac: String,
    pub detail: String,
}

fn local_physical_macs() -> Vec<String> {
    #[cfg(windows)]
    {
        finedesk_core::platform::windows::wol_probe::detect_local_physical_macs()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

fn probe_host_wol_snapshot() -> finedesk_core::platform::WolHostProbeSnapshot {
    #[cfg(windows)]
    {
        finedesk_core::platform::windows::wol_probe::probe_windows_wol_host()
    }
    #[cfg(not(windows))]
    {
        finedesk_core::platform::WolHostProbeSnapshot {
            adapters: Vec::new(),
            fast_startup_enabled: None,
            powercfg_wake_armed_devices: Vec::new(),
            powercfg_error: Some("非 Windows 系统暂不支持硬件 WoL 探测".into()),
        }
    }
}

fn build_wol_config_view(cfg: &WolLocalConfig) -> WolConfigView {
    let channels = cfg
        .channels
        .iter()
        .map(|c| WolChannelView {
            channel_id: c.channel_id.clone(),
            label: c.label.clone(),
            has_secret: !c.secret_dpapi.trim().is_empty(),
            relay_url: c.relay_url.clone(),
            role: c.role,
            lan_subnet_cidr: c.lan_subnet_cidr.clone(),
            helper_target_macs: c.helper_target_macs.clone(),
        })
        .collect();

    WolConfigView {
        helper_enabled: cfg.helper_enabled,
        helper_poll_interval_secs: cfg.helper_poll_interval_secs,
        channels,
        local_macs: local_physical_macs(),
        local_lan_ips: finedesk_core::platform::detect_local_lan_ipv4s(),
    }
}

fn normalize_optional_url(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(normalize_relay_url(trimmed)?))
}

fn default_host_label() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FineDesk-Host".to_string())
}

fn sync_wol_state_with_bridge_and_daemon(app: &AppHandle, cfg: &WolLocalConfig) {
    let state = app.state::<crate::state::AppState>();
    state.pairing_bridge.set_wol_channels(cfg.channels.clone());
    crate::spawn_sync_daemon_config(app);
}

#[tauri::command]
pub async fn get_wol_config() -> Result<WolConfigView, String> {
    let path = wol_config_path();
    let cfg = load_wol_local_config_at(&path);
    Ok(build_wol_config_view(&cfg))
}

#[tauri::command]
pub async fn save_wol_config(
    app: AppHandle,
    helper_enabled: bool,
    helper_poll_interval_secs: u64,
    channels: Vec<WolChannelUpsert>,
) -> Result<WolConfigView, String> {
    let path = wol_config_path();
    let existing = load_wol_local_config_at(&path);

    let mut next_channels = Vec::with_capacity(channels.len());
    for item in channels {
        let cid = item.channel_id.trim().to_ascii_lowercase();
        if cid.is_empty() {
            return Err("WoL 通道缺少 channel_id".into());
        }
        let secret = match item
            .secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => existing
                .channels
                .iter()
                .find(|c| c.channel_id == cid)
                .map(|c| c.secret_dpapi.clone())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("通道 {cid} 缺少密钥，请重新导入口令"))?,
        };

        let mut normalized_macs = Vec::new();
        for m in &item.helper_target_macs {
            let trimmed = m.trim();
            if trimmed.is_empty() {
                continue;
            }
            let norm = normalize_mac_address(trimmed)?;
            if !normalized_macs.contains(&norm) {
                normalized_macs.push(norm);
            }
        }

        let lan_subnet_cidr = item
            .lan_subnet_cidr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|cidr| {
                // Validate CIDR syntax early
                ip_in_cidr(Ipv4Addr::UNSPECIFIED, cidr)?;
                Ok::<String, String>(cidr.to_string())
            })
            .transpose()?;

        next_channels.push(WolChannelSecretEntry {
            channel_id: cid,
            label: if item.label.trim().is_empty() {
                "FineDesk WoL".to_string()
            } else {
                item.label.trim().to_string()
            },
            secret_dpapi: secret,
            relay_url: normalize_optional_url(item.relay_url.as_deref())?,
            role: item.role,
            lan_subnet_cidr,
            helper_target_macs: normalized_macs,
        });
    }

    let next_cfg = WolLocalConfig {
        helper_enabled,
        helper_poll_interval_secs,
        channels: next_channels,
    };
    save_wol_local_config_at(&path, &next_cfg)?;
    let reloaded = load_wol_local_config_at(&path);
    sync_wol_state_with_bridge_and_daemon(&app, &reloaded);
    Ok(build_wol_config_view(&reloaded))
}

#[tauri::command]
pub async fn create_wol_channel_invite(
    app: AppHandle,
    label: String,
    target_macs: Vec<String>,
    relay_url_override: Option<String>,
    role: Option<WolChannelRole>,
) -> Result<CreateWolInviteResult, String> {
    let mut normalized_macs = Vec::new();
    for raw in target_macs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = normalize_mac_address(trimmed)?;
        if !normalized_macs.contains(&norm) {
            normalized_macs.push(norm);
        }
    }

    let (channel_id, secret) = generate_channel_id_and_secret()?;
    let configured_relay = normalize_optional_url(relay_url_override.as_deref())?.or_else(|| {
        let r = crate::state::load_relay_settings().relay_url;
        normalize_optional_url(Some(&r)).ok().flatten()
    });

    let clean_label = if label.trim().is_empty() {
        default_host_label()
    } else {
        label.trim().to_string()
    };

    let invite = WolChannelInvite {
        v: 1,
        channel_id: channel_id.clone(),
        label: clean_label.clone(),
        secret: secret.clone(),
        relay_url: configured_relay.clone(),
        target_macs: normalized_macs.clone(),
    };
    let invite_code = encode_wol_channel_invite(&invite)?;

    let path = wol_config_path();
    let mut cfg = load_wol_local_config_at(&path);
    let chosen_role = role.unwrap_or(WolChannelRole::HelperAndController);
    if matches!(
        chosen_role,
        WolChannelRole::HelperOnly | WolChannelRole::HelperAndController
    ) {
        cfg.helper_enabled = true;
    }

    cfg.channels.push(WolChannelSecretEntry {
        channel_id: channel_id.clone(),
        label: clean_label,
        secret_dpapi: secret,
        relay_url: configured_relay.clone(),
        role: chosen_role,
        lan_subnet_cidr: None,
        helper_target_macs: normalized_macs.clone(),
    });
    save_wol_local_config_at(&path, &cfg)?;
    let reloaded = load_wol_local_config_at(&path);
    sync_wol_state_with_bridge_and_daemon(&app, &reloaded);

    Ok(CreateWolInviteResult {
        channel_id,
        invite_code,
        relay_url: configured_relay,
        target_macs: normalized_macs,
        config: build_wol_config_view(&reloaded),
    })
}

#[tauri::command]
pub async fn import_wol_channel_invite(
    app: AppHandle,
    raw_invite: String,
    role: Option<WolChannelRole>,
    helper_target_macs: Option<Vec<String>>,
    lan_subnet_cidr: Option<String>,
) -> Result<ImportWolInviteResult, String> {
    let trimmed = raw_invite.trim();
    let decoded_payload = if let Some(short_code) = normalize_short_code(trimmed) {
        let relay = crate::state::load_relay_settings().relay_url;
        let claimed = claim_short_code(&relay, &short_code).await?;
        decode_wol_channel_invite(&claimed.payload)?
    } else {
        decode_wol_channel_invite(trimmed)?
    };

    let validated_cidr = lan_subnet_cidr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|cidr| {
            ip_in_cidr(Ipv4Addr::UNSPECIFIED, cidr)?;
            Ok::<String, String>(cidr.to_string())
        })
        .transpose()?;

    let mut merged_macs = decoded_payload.target_macs.clone();
    if let Some(extra) = helper_target_macs {
        for raw in extra {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            let norm = normalize_mac_address(t)?;
            if !merged_macs.contains(&norm) {
                merged_macs.push(norm);
            }
        }
    }

    let chosen_role = role.unwrap_or(WolChannelRole::ControllerOnly);
    let path = wol_config_path();
    let mut cfg = load_wol_local_config_at(&path);
    if matches!(
        chosen_role,
        WolChannelRole::HelperOnly | WolChannelRole::HelperAndController
    ) {
        cfg.helper_enabled = true;
    }

    let entry = WolChannelSecretEntry {
        channel_id: decoded_payload.channel_id.clone(),
        label: if decoded_payload.label.is_empty() {
            "FineDesk WoL".into()
        } else {
            decoded_payload.label.clone()
        },
        secret_dpapi: decoded_payload.secret,
        relay_url: decoded_payload.relay_url.clone(),
        role: chosen_role,
        lan_subnet_cidr: validated_cidr,
        helper_target_macs: merged_macs.clone(),
    };

    if let Some(existing) = cfg
        .channels
        .iter_mut()
        .find(|c| c.channel_id == entry.channel_id)
    {
        *existing = entry.clone();
    } else {
        cfg.channels.push(entry.clone());
    }

    save_wol_local_config_at(&path, &cfg)?;
    let reloaded = load_wol_local_config_at(&path);
    sync_wol_state_with_bridge_and_daemon(&app, &reloaded);

    Ok(ImportWolInviteResult {
        channel_id: entry.channel_id,
        label: entry.label,
        relay_url: entry.relay_url,
        target_macs: merged_macs,
        config: build_wol_config_view(&reloaded),
    })
}

#[tauri::command]
pub async fn run_wol_readiness_wizard() -> Result<WolReadinessReport, String> {
    tokio::task::spawn_blocking(|| {
        let snapshot = probe_host_wol_snapshot();
        evaluate_wol_readiness(&snapshot)
    })
    .await
    .map_err(|e| format!("执行 BIOS/网卡 WoL 检测向导失败: {e}"))
}

#[tauri::command]
pub async fn disable_windows_fast_startup() -> Result<WolReadinessReport, String> {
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
        let plan_path = tmp.join(format!("finedesk_wol_fastboot_plan_{stamp}.json"));
        let out_path = tmp.join(format!("finedesk_wol_fastboot_out_{stamp}.json"));

        let plan = ElevatedApplyPlan {
            disable_fast_startup_hiberboot: true,
            status_output_path: out_path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化快速启动关闭计划失败: {e}"))?;
        std::fs::write(&plan_path, raw)
            .map_err(|e| format!("写入临时提权计划失败: {e}"))?;

        if let Err(err) = launch_self_elevated(&plan_path) {
            let _ = std::fs::remove_file(&plan_path);
            return Err(err);
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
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
                return Err("等待管理员关闭快速启动结果超时（45 秒）".into());
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        };

        if !elevated_res.success {
            return Err(format!(
                "关闭 Windows 快速启动未成功：{}",
                elevated_res.logs.join("；")
            ));
        }

        run_wol_readiness_wizard().await
    }
    #[cfg(not(windows))]
    {
        Err("关闭 Windows 快速启动仅支持 Windows 系统".into())
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn wake_device_wol(
    mac_address: String,
    target_name: Option<String>,
    lan_ip: Option<String>,
    subnet_mask: Option<String>,
    wol_broadcast_ip: Option<String>,
    wol_port: Option<u16>,
    wol_relay_enabled: Option<bool>,
    wol_channel_id: Option<String>,
    force_relay: Option<bool>,
) -> Result<WolWakeResult, String> {
    let mac_bytes = parse_mac_address(&mac_address)?;
    let formatted_mac = format_mac_address(&mac_bytes);
    let port = wol_port.filter(|&p| p > 0).unwrap_or(DEFAULT_WOL_PORT);

    let parsed_lan_ip = lan_ip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<Ipv4Addr>().ok());

    let explicit_broadcast = wol_broadcast_ip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<Ipv4Addr>().ok());

    let broadcast_ip = match explicit_broadcast {
        Some(ip) => Some(ip),
        None => match parsed_lan_ip {
            Some(ip) => {
                let mask_or_prefix = subnet_mask
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("24");
                compute_directed_broadcast(ip, mask_or_prefix).ok()
            }
            None => None,
        },
    };

    let local_lan_ips: Vec<Ipv4Addr> = finedesk_core::platform::detect_local_lan_ipv4s()
        .into_iter()
        .filter_map(|s| s.parse::<Ipv4Addr>().ok())
        .collect();

    let on_same_lan = match parsed_lan_ip {
        Some(target_ip) => {
            let mask_or_prefix = subnet_mask
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("24");
            let cidr = format!("{target_ip}/{mask_or_prefix}");
            local_lan_ips
                .iter()
                .any(|local_ip| ip_in_cidr(*local_ip, &cidr).unwrap_or(false))
        }
        None => false,
    };

    let relay_requested = force_relay.unwrap_or(false)
        || (wol_relay_enabled.unwrap_or(false) && !on_same_lan);

    if relay_requested {
        let cfg = load_wol_local_config_at(&wol_config_path());
        let wanted_id = wol_channel_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let channel = if let Some(cid) = wanted_id {
            cfg.channels
                .iter()
                .find(|c| c.channel_id.eq_ignore_ascii_case(cid))
        } else {
            cfg.channels.first()
        }
        .ok_or_else(|| {
            "尚未配置跨网 WoL 通道口令，请先在「远程开机向导 → 跨网代唤醒」导入 FD-WOL 通道码".to_string()
        })?;

        let secret = decrypt_channel_secret(channel)?;
        let default_relay = crate::state::load_relay_settings().relay_url;
        let relay_url = channel
            .relay_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&default_relay);

        if relay_url.trim().is_empty() {
            return Err("尚未配置零知识盲信箱 URL，请先在跨网设置中填写盲信箱地址".into());
        }

        // Best-effort local LAN send too if caller didn't explicitly restrict to relay-only
        if !force_relay.unwrap_or(false) {
            let _ = wake_lan_direct(&mac_bytes, broadcast_ip, port, &local_lan_ips);
        }

        let cmd = WolRelayCommand {
            v: 1,
            request_id: generate_wol_request_id()?,
            target_mac: formatted_mac,
            target_name: target_name.unwrap_or_default(),
            broadcast_ip: broadcast_ip.map(|ip| ip.to_string()),
            port,
            issued_at_unix: unix_now_secs(),
            sender_name: default_host_label(),
        };
        return send_wol_via_relay(relay_url, &secret, &cmd).await;
    }

    let routes = wake_lan_direct(&mac_bytes, broadcast_ip, port, &local_lan_ips)?;
    Ok(WolWakeResult {
        status: WolSendStatus::LanDirectSent,
        target_mac: formatted_mac,
        slot_id: None,
        destinations: routes,
        message: "已在当前局域网直发 102 字节 WoL Magic Packet".into(),
    })
}

#[tauri::command]
pub async fn test_wol_local_magic_packet(
    mac_address: String,
    port: Option<u16>,
) -> Result<WolSelfTestResult, String> {
    let mac_bytes = parse_mac_address(&mac_address)?;
    let formatted_mac = format_mac_address(&mac_bytes);
    let expected = build_magic_packet(&mac_bytes);

    let bind_target = format!("127.0.0.1:{}", port.unwrap_or(0));
    let rx_sock = match TokioUdpSocket::bind(&bind_target).await {
        Ok(s) => s,
        Err(_) => TokioUdpSocket::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("绑定本地回环自检 UDP 端口失败: {e}"))?,
    };
    let bound_port = rx_sock
        .local_addr()
        .map_err(|e| format!("获取自检端口失败: {e}"))?
        .port();

    let routes = wake_lan_direct(
        &mac_bytes,
        Some(Ipv4Addr::LOCALHOST),
        bound_port,
        &[Ipv4Addr::LOCALHOST],
    )?;

    let mut buf = [0u8; 256];
    let (n, _) = tokio::time::timeout(Duration::from_secs(2), rx_sock.recv_from(&mut buf))
        .await
        .map_err(|_| "本地回环等待 102 字节 Magic Packet 超时".to_string())?
        .map_err(|e| format!("接收自检 Magic Packet 失败: {e}"))?;

    let verified = n == 102 && buf[..102] == expected[..];
    if !verified {
        return Err(format!(
            "回环自检失败：收到 {n} 字节，与标准 102 字节 Magic Packet 不匹配"
        ));
    }

    Ok(WolSelfTestResult {
        verified_102_bytes: true,
        received_port: bound_port,
        target_mac: formatted_mac,
        detail: format!(
            "已在本地回环 UDP :{} 实测接收并校验通过标准 102 字节 Magic Packet（路由: {}）",
            bound_port,
            routes.join(", ")
        ),
    })
}
