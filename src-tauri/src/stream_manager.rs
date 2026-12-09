use std::path::PathBuf;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::engines::installer::{
    default_moonlight_runtime_dir, download_and_install_moonlight, extract_moonlight_zip,
    inspect_moonlight_runtime, load_moonlight_component,
};
use finedesk_core::engines::moonlight::{
    build_list_launch_spec, build_pair_launch_spec, build_stream_launch_spec,
    ensure_portable_base_config, ensure_portable_config, is_host_paired_in_ini,
    remove_host_from_moonlight_ini, remove_host_or_uuid_from_moonlight_ini,
};
use finedesk_core::engines::sunshine_api::fetch_remote_sunshine_uuid;
use finedesk_core::engines::negotiator::{
    NetworkTransportClass, classify_network_transport, negotiate_stream_config_with_network,
};
use finedesk_core::engines::pairing_bridge::{
    MutualTrustPayload, PairRequestPayload, clipboard_text_sha256, decode_temp_invite_code,
    is_rfc1918_lan_v4, poll_remote_pair_status, probe_remote_audio_status, probe_remote_bridge,
    pull_remote_clipboard, push_remote_clipboard, send_remote_invite_redeem,
    send_remote_mutual_trust, send_remote_pair_request, send_remote_session_close, unix_now_secs,
};
use finedesk_core::engines::relay::{RelayPayloadKind, claim_short_code, normalize_short_code};
use finedesk_core::engines::tailscale::{ping_tailscale_peer, query_local_tailscale};
use finedesk_core::model::{DeviceCard, StreamLaunchConfig};
use finedesk_core::platform::{self, StreamHotkey};

use crate::commands::client::DownloadProgressEvent;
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

#[derive(Debug, Clone, Serialize)]
pub struct ParsedInvitePreview {
    pub invite_id: String,
    pub host_name: String,
    pub candidate_ips: Vec<String>,
    pub best_ip: Option<String>,
    pub best_connection_kind: Option<String>, // "lan_direct" | "tailscale"
    pub expires_at_unix: u64,
    pub is_expired: bool,
    pub host_max_refresh_hz: u32,
    pub has_tailscale_auth_key: bool,
    pub tailscale_installed: bool,
    pub tailscale_running: bool,
    pub needs_tailscale_join: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SmartConnectResult {
    Connected {
        config: StreamLaunchConfig,
    },
    NeedsPairing {
        bridge_online: bool,
        bridge_sunshine_bound: bool,
        allow_password_pairing: bool,
    },
    #[allow(dead_code)]
    ManualPinFallback {
        pin: String,
        reason: String,
    },
}

/// Ensure Moonlight Portable is ready with zero popups whenever a local official zip exists,
/// or auto-download seamlessly with progress events.
pub async fn ensure_moonlight_silently(app: &AppHandle) -> Result<PathBuf, String> {
    let runtime_dir = default_moonlight_runtime_dir();
    let status = inspect_moonlight_runtime(&runtime_dir);
    if status.ready {
        let _ = ensure_portable_base_config(&runtime_dir);
        return Ok(runtime_dir);
    }

    let expected_sha = load_moonlight_component().ok().and_then(|c| c.sha256);

    // 1. Silent 1-second offline extraction if local official zip exists beside exe or in known paths
    if let Some(local_zip) = status.detected_local_archive {
        let zip_path = PathBuf::from(&local_zip);
        let dir_clone = runtime_dir.clone();
        let sha_clone = expected_sha.clone();
        let extracted = tokio::task::spawn_blocking(move || {
            extract_moonlight_zip(&zip_path, &dir_clone, sha_clone.as_deref())
        })
        .await
        .map_err(|e| format!("初始化引擎任务异常: {e}"))?;

        if extracted.is_ok() {
            let _ = ensure_portable_base_config(&runtime_dir);
            return Ok(runtime_dir);
        }
    }

    // 2. Otherwise stream-download directly from official locked release
    let app_clone = app.clone();
    download_and_install_moonlight(&runtime_dir, move |downloaded, total, stage| {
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

    let _ = ensure_portable_base_config(&runtime_dir);
    let _ = app.emit(
        "runtime://moonlight-progress",
        DownloadProgressEvent {
            downloaded_bytes: 1,
            total_bytes: Some(1),
            stage: "done".to_string(),
        },
    );
    Ok(runtime_dir)
}

fn is_tailscale_cgnat_v4(host_ip: &str) -> bool {
    host_ip
        .trim()
        .parse::<std::net::Ipv4Addr>()
        .ok()
        .is_some_and(|v4| {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        })
}

async fn tcp_port_reachable(host_ip: &str, port: u16, timeout_ms: u64) -> bool {
    let target = format!("{}:{port}", host_ip.trim());
    matches!(
        tokio::time::timeout(
            Duration::from_millis(timeout_ms),
            tokio::net::TcpStream::connect(&target),
        )
        .await,
        Ok(Ok(_))
    )
}

/// Pre-flight network & service reachability guard executed BEFORE spawning any headless
/// `Moonlight.exe pair` or `Moonlight.exe stream` process so third-party error popups
/// (e.g. "无法连接到 100.x.x.x") NEVER appear when the target is offline or unjoined.
fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    trimmed.eq_ignore_ascii_case("localhost")
        || trimmed == "::1"
        || trimmed
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

async fn verify_host_reachable_before_launch(
    host_ip: &str,
    require_bridge: bool,
) -> Result<(), String> {
    let clean_ip = host_ip.trim();

    // Self-connection recursion guard: never allow connecting to this PC's own loopback / LAN / Tailscale IP
    if is_loopback_host(clean_ip) {
        return Err(format!(
            "无法连接本机地址（{clean_ip}）：检测到该设备指向本机自身，已拦截防画面无限套娃。"
        ));
    }
    let local_lans = platform::detect_local_lan_ipv4s();
    if local_lans.iter().any(|ip| ip.eq_ignore_ascii_case(clean_ip)) {
        return Err(format!(
            "无法连接本机局域网地址（{clean_ip}）：检测到该设备指向本机自身，已拦截防画面无限套娃。"
        ));
    }
    let self_ts = tokio::task::spawn_blocking(query_local_tailscale)
        .await
        .ok();
    if self_ts
        .as_ref()
        .and_then(|s| s.self_ipv4.as_deref())
        .is_some_and(|ip| ip.eq_ignore_ascii_case(clean_ip))
    {
        return Err(format!(
            "无法连接本机跨网地址（{clean_ip}）：检测到该设备指向本机自身，已拦截防画面无限套娃。"
        ));
    }

    if is_tailscale_cgnat_v4(clean_ip) {
        let ts_online = self_ts
            .as_ref()
            .is_some_and(|s| s.installed && s.backend_state == "Running");
        if !ts_online {
            return Err(format!(
                "无法连接跨外网主机（{clean_ip}）：本机尚未加入跨外网私网（当前仅处局域网模式）。请在办公室主机底栏「生成专属连接码」填入一次跨外网密钥后重新生成 8 位码（或复制离线长码），再点击本机「添加电脑」导入。"
            ));
        }
    }

    if require_bridge {
        if probe_remote_bridge(clean_ip).await.is_none() {
            if tcp_port_reachable(clean_ip, 47989, 2500).await {
                return Err(format!(
                    "已连通对方主机（{clean_ip}），但 FineDesk 快连端口 47995 未放行（常见于对方 Windows 防火墙/杀软拦截或未运行 FineDesk）。请在对方电脑点击「一键放行端口」，或改用下方「获取 4 位配对码」。"
                ));
            }
            let is_lan = classify_ip_kind(clean_ip) == "lan_direct";
            return Err(if is_lan {
                format!(
                    "暂无法连通局域网主机（{clean_ip}）：47995 / 47989 端口均不可达。请确认对方已开机且 FineDesk 运行中，并排查防火墙/杀软拦截、Wi-Fi 隔离（AP 隔离）或本机代理 TUN 劫持内网段。"
                )
            } else {
                format!(
                    "暂无法连通对方主机（{clean_ip}）：47995 / 47989 端口均不可达。请确认对方已开机、保持 FineDesk 运行且双方跨外网畅通。"
                )
            });
        }
        if !tcp_port_reachable(clean_ip, 47989, 3000).await {
            return Err(format!(
                "已连通对方主机（{clean_ip}），但超清画面被控引擎尚未就绪，请在对方电脑确认已「开启允许被控」。"
            ));
        }
    } else if !tcp_port_reachable(clean_ip, 47989, 3500).await {
        let is_lan = classify_ip_kind(clean_ip) == "lan_direct";
        return Err(if is_lan {
            format!(
                "暂无法连通局域网主机（{clean_ip}）：画面引擎 47989 端口不可达。请确认对方已开启被控，并排查防火墙/杀软拦截、Wi-Fi 隔离或本机代理 TUN 劫持内网段。"
            )
        } else {
            format!(
                "暂无法连通主机（{clean_ip}），请确认办公室主机已开机、被控引擎正常运行且双方跨外网在线。"
            )
        });
    }

    Ok(())
}

struct PairWindowSuppressor {
    stop: Arc<AtomicBool>,
}

impl Drop for PairWindowSuppressor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Continuously hides any Qt GUI dialog that `Moonlight.exe pair` might try to flash on Windows
/// (`CREATE_NO_WINDOW` alone only hides console windows, not Qt GUI windows).
fn suppress_pair_child_windows(pid: u32) -> PairWindowSuppressor {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    tauri::async_runtime::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        while !stop_bg.load(Ordering::Relaxed) && tokio::time::Instant::now() < deadline {
            let _ = tokio::task::spawn_blocking(move || platform::hide_windows_by_pid(pid)).await;
            tokio::time::sleep(Duration::from_millis(35)).await;
        }
    });
    PairWindowSuppressor { stop }
}

/// Unified one-click "Connect Desktop" orchestrator:
/// 1) Silently prepares Moonlight Portable (zero modal if local zip present)
/// 2) Automatically checks if this host is already paired
/// 3) If paired -> launches stream directly
fn cleanup_aborted_pair_attempt(
    pair_child: &mut std::process::Child,
    runtime_dir: &std::path::Path,
    host_ip: &str,
) {
    let _ = pair_child.kill();
    let _ = pair_child.wait();
    std::thread::sleep(Duration::from_millis(80));
    let _ = remove_host_from_moonlight_ini(runtime_dir, host_ip);
}

/// Announce this PC's own FineDesk access password & reachable private/Tailscale IPs back to a
/// permanently bound host so BOTH PCs immediately trust each other (chat / file transfer / reverse
/// connect with zero extra password prompts). Never called for temporary assistance invites!
pub(crate) async fn announce_mutual_trust_to_host(
    app: &AppHandle,
    host_ip: &str,
    host_permanent_password: &str,
) -> bool {
    let host_pwd = host_permanent_password.trim().to_string();
    if host_pwd.is_empty() || host_ip.trim().is_empty() {
        return false;
    }
    let my_access_password = app
        .state::<AppState>()
        .pairing_bridge
        .get_config()
        .access_password
        .trim()
        .to_string();
    if my_access_password.is_empty() {
        return false;
    }

    let (peer_name, peer_ips, peer_max_refresh_hz) = tokio::task::spawn_blocking(|| {
        let ts = query_local_tailscale();
        let name = ts
            .self_hostname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| std::env::var("COMPUTERNAME").ok())
            .or_else(|| std::env::var("HOSTNAME").ok())
            .unwrap_or_else(|| "FineDesk-Client".to_string());

        let mut ips: Vec<String> = Vec::new();
        if let Some(ts_ip) = ts.self_ipv4.filter(|s| !s.trim().is_empty()) {
            ips.push(ts_ip);
        }
        for lan in platform::detect_local_lan_ipv4s() {
            if !ips.iter().any(|x| x == &lan) {
                ips.push(lan);
            }
        }
        let max_hz = platform::probe_displays()
            .into_iter()
            .find(|d| d.is_primary)
            .map(|d| d.max_refresh_hz.clamp(60, 240))
            .unwrap_or(120);
        (name, ips, max_hz)
    })
    .await
    .unwrap_or_else(|_| ("FineDesk-Client".into(), vec![], 120));

    let payload = MutualTrustPayload {
        host_access_password: host_pwd,
        peer_access_password: my_access_password,
        peer_name,
        peer_ips,
        peer_max_refresh_hz,
    };
    send_remote_mutual_trust(host_ip, &payload).await.is_ok()
}

/// Accept ANY credential a user might type in the First-Time Connect or Chat/File prompt:
/// - 8-digit short code (both permanent `share` and temporary `invite`, auto-decrypted via blind mailbox)
/// - Offline `FD-SHARE:...` or `FD-INVITE:...` code
/// - Standard 6-digit host access password
pub(crate) async fn resolve_connect_credential(raw_input: &str) -> Result<String, String> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err("请输入对方的 8 位专属连接码或 6 位本机密码".to_string());
    }

    if let Some(short_code) = normalize_short_code(trimmed) {
        let effective_url = crate::state::load_relay_settings().relay_url;
        if effective_url.trim().is_empty() {
            return Err("检测到 8 位数字连接码，但未配置盲信箱地址；请改用 6 位固定密码或先在高级设置配置盲信箱。".into());
        }
        let claimed = claim_short_code(&effective_url, &short_code).await?;
        return match claimed.kind {
            RelayPayloadKind::Share => {
                let bundle =
                    crate::commands::host::decode_portable_share_code(claimed.payload).await?;
                bundle
                    .access_password
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| "该 8 位专属码未包含连接密码，请在主机重新生成。".into())
            }
            RelayPayloadKind::Invite => {
                let inv = decode_temp_invite_code(&claimed.payload)?;
                Ok(inv.temp_password)
            }
            RelayPayloadKind::WolWake => {
                Err("该 8 位码为远程开机 (WoL) 唤醒信标，请在「远程开机」向导中使用。".into())
            }
        };
    }

    if trimmed.contains("FD-SHARE:") || trimmed.starts_with('{') {
        let bundle = crate::commands::host::decode_portable_share_code(trimmed.to_string()).await?;
        return bundle
            .access_password
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| "该专属连接码未包含连接密码，请在主机重新生成。".into());
    }

    if trimmed.contains("FD-INVITE:") {
        let inv = decode_temp_invite_code(trimmed)?;
        return Ok(inv.temp_password);
    }

    Ok(trimmed.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LivePairCheck {
    Paired,
    NotPaired,
    Unreachable,
}

/// Verify REAL mTLS pairing status directly against the remote Sunshine host using headless
/// `Moonlight.exe list <host_ip>` (~200ms, zero GUI window). Prevents stale/corrupt `Moonlight.ini`
/// `srvcert=` entries (or reinstalled Sunshine / dual-IP UUID collisions) from ever launching a
/// stream window that pops up "Computer X is not paired".
async fn verify_host_truly_paired_live(
    runtime_dir: &std::path::Path,
    host_ip: &str,
) -> LivePairCheck {
    let spec = build_list_launch_spec(runtime_dir, host_ip);
    let ip_owned = host_ip.trim().to_string();
    let probe = tokio::time::timeout(
        Duration::from_secs(6),
        tokio::task::spawn_blocking(move || -> Option<bool> {
            let mut cmd = Command::new(&spec.executable);
            cmd.current_dir(&spec.working_dir)
                .args(&spec.args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let out = cmd.output().ok()?;
            Some(out.status.success())
        }),
    )
    .await;

    match probe {
        Ok(Ok(Some(true))) => LivePairCheck::Paired,
        Ok(Ok(Some(false))) => {
            if tcp_port_reachable(&ip_owned, 47989, 1500).await {
                LivePairCheck::NotPaired
            } else {
                LivePairCheck::Unreachable
            }
        }
        _ => {
            if tcp_port_reachable(&ip_owned, 47989, 1500).await {
                LivePairCheck::NotPaired
            } else {
                LivePairCheck::Unreachable
            }
        }
    }
}

/// Remove any cached `[hosts]` entry matching either `host_ip` OR the remote Sunshine server's
/// `<uniqueid>` (so a previous LAN IP entry like `192.168.x.x` never collides with a new
/// Tailscale IP entry like `100.x.x.x` for the exact same physical PC).
async fn scrub_host_and_uuid_from_moonlight_ini(runtime_dir: &std::path::Path, host_ip: &str) {
    let remote_uuid = fetch_remote_sunshine_uuid(host_ip).await;
    let _ = remove_host_or_uuid_from_moonlight_ini(runtime_dir, host_ip, remote_uuid.as_deref());
}

/// Wait for a spawned `Moonlight.exe pair` child to finish saving certificates AND confirm via
/// live `Moonlight.exe list <host_ip>` that remote Sunshine genuinely accepts our client cert.
async fn wait_until_pair_child_verified(
    pair_child: &mut std::process::Child,
    runtime_dir: &std::path::Path,
    host_ip: &str,
    max_wait: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + max_wait;
    let mut ini_seen_at: Option<tokio::time::Instant> = None;

    loop {
        if let Ok(Some(_status)) = pair_child.try_wait() {
            break;
        }
        if is_host_paired_in_ini(runtime_dir, host_ip) {
            let first = *ini_seen_at.get_or_insert_with(tokio::time::Instant::now);
            // Allow Moonlight.exe up to 2.5s after writing srvcert= to finish final pairchallenge
            // & exit cleanly before terminating a lingering Qt event loop.
            if first.elapsed() >= Duration::from_millis(2500) {
                let _ = pair_child.kill();
                let _ = pair_child.wait();
                break;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            cleanup_aborted_pair_attempt(pair_child, runtime_dir, host_ip);
            scrub_host_and_uuid_from_moonlight_ini(runtime_dir, host_ip).await;
            return Err("等待本地完成安全配对超时，请重试。".to_string());
        }
        tokio::time::sleep(Duration::from_millis(220)).await;
    }

    tokio::time::sleep(Duration::from_millis(250)).await;

    // Live end-to-end verification against remote Sunshine (up to 2 attempts for INI flush settle)
    for attempt in 0..2 {
        if verify_host_truly_paired_live(runtime_dir, host_ip).await == LivePairCheck::Paired {
            return Ok(());
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(550)).await;
        }
    }

    scrub_host_and_uuid_from_moonlight_ini(runtime_dir, host_ip).await;
    Err("配对已由对方批准，但远端主机尚未确认加密证书，已自动清理旧缓存，请再点击一次重试。".to_string())
}

/// 4) If unpaired -> uses ToDesk-style password, 8-digit short code, or one-click host approval over Tailscale,
///    waits for pairing completion, then seamlessly enters fullscreen desktop!
pub async fn smart_connect_flow(
    app: &AppHandle,
    card: DeviceCard,
    access_password: Option<String>,
    ask_host_approval: bool,
) -> Result<SmartConnectResult, String> {
    let runtime_dir = ensure_moonlight_silently(app).await?;
    let host_ip = card.tailscale_ip.trim().to_string();

    let explicit_secret = match access_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(resolve_connect_credential(raw).await?),
        None => None,
    };

    if explicit_secret.is_none() && !ask_host_approval && is_host_paired_in_ini(&runtime_dir, &host_ip) {
        match verify_host_truly_paired_live(&runtime_dir, &host_ip).await {
            LivePairCheck::Paired => {
                let cfg = start_managed_stream(app, card).await?;
                return Ok(SmartConnectResult::Connected { config: cfg });
            }
            LivePairCheck::Unreachable => {
                verify_host_reachable_before_launch(&host_ip, false).await?;
            }
            LivePairCheck::NotPaired => {
                // Stale/broken Moonlight.ini cache (e.g. host reinstalled Sunshine or LAN/Tailscale
                // dual-IP UUID collision): scrub cleanly and fall through to silent auto-repair!
                scrub_host_and_uuid_from_moonlight_ini(&runtime_dir, &host_ip).await;
            }
        }
    }
    if explicit_secret.is_some() || ask_host_approval {
        // Explicit re-auth or fresh pairing: scrub any stale/dirty host entry (IP + UUID) first
        scrub_host_and_uuid_from_moonlight_ini(&runtime_dir, &host_ip).await;
    }

    // Auto-use previously saved DPAPI password (e.g. from imported FD-SHARE exclusive code)
    // so users never get asked for a password or 4-digit PIN again!
    let effective_password = explicit_secret
        .or_else(|| crate::state::load_peer_access_password(&host_ip));

    let has_pwd = effective_password.is_some();

    // First click on an unpaired host: probe remote FineDesk bridge and ask user for 8-digit code / 6-digit password / one-click allow
    if !has_pwd && !ask_host_approval {
        if is_tailscale_cgnat_v4(&host_ip) {
            verify_host_reachable_before_launch(&host_ip, false).await?;
        }
        let bridge = probe_remote_bridge(&host_ip).await;
        return Ok(SmartConnectResult::NeedsPairing {
            bridge_online: bridge.is_some(),
            bridge_sunshine_bound: bridge.as_ref().is_some_and(|b| b.sunshine_bound),
            allow_password_pairing: bridge.as_ref().is_some_and(|b| b.allow_password_pairing),
        });
    }

    // Manual 4-digit PIN fallback when the user clicked "获取 4 位配对码" and remote :47995 bridge is unreachable:
    // only verify Sunshine :47989 so fallback actually works instead of deadlocking on :47995!
    let fallback_manual_pin =
        ask_host_approval && !has_pwd && probe_remote_bridge(&host_ip).await.is_none();

    // Never spawn headless `Moonlight.exe pair` if host/mesh is unreachable (prevents native Moonlight error dialog!)
    verify_host_reachable_before_launch(&host_ip, !fallback_manual_pin).await?;

    // If remote Sunshine ALREADY trusts our client cert (e.g. previously paired over LAN IP
    // and now connecting via Tailscale IP of the same physical PC), skip `Moonlight.exe pair`
    // (which would otherwise exit early with "already paired") and enter desktop directly!
    if !ask_host_approval
        && verify_host_truly_paired_live(&runtime_dir, &host_ip).await == LivePairCheck::Paired
    {
        let cfg = start_managed_stream(app, card).await?;
        return Ok(SmartConnectResult::Connected { config: cfg });
    }

    // Start pairing process with a fresh 4-digit PIN (hidden window so no external UI flashes)
    // Pre-write portable.dat + mdns=false AND scrub any stale IP/UUID entry BEFORE spawning Moonlight.exe pair
    let _ = ensure_portable_base_config(&runtime_dir);
    scrub_host_and_uuid_from_moonlight_ini(&runtime_dir, &host_ip).await;
    let pin = generate_four_digit_pin();
    let pair_spec = build_pair_launch_spec(&runtime_dir, &host_ip, Some(&pin));
    let mut pair_cmd = Command::new(&pair_spec.executable);
    pair_cmd
        .current_dir(&pair_spec.working_dir)
        .args(&pair_spec.args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        pair_cmd.creation_flags(0x0800_0000);
    }
    let mut pair_child = pair_cmd
        .spawn()
        .map_err(|e| format!("启动画面引擎配对进程失败: {e}"))?;
    let pair_window_guard = suppress_pair_child_windows(pair_child.id());

    if fallback_manual_pin {
        let app_bg = app.clone();
        let runtime_bg = runtime_dir.clone();
        let host_bg = host_ip.clone();
        let card_bg = card.clone();
        tauri::async_runtime::spawn(async move {
            let _guard = pair_window_guard;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
            loop {
                if is_host_paired_in_ini(&runtime_bg, &host_bg) {
                    let _ = pair_child.kill();
                    let _ = pair_child.wait();
                    let _ = start_managed_stream(&app_bg, card_bg).await;
                    return;
                }
                if let Ok(Some(_)) = pair_child.try_wait() {
                    if is_host_paired_in_ini(&runtime_bg, &host_bg) {
                        let _ = start_managed_stream(&app_bg, card_bg).await;
                    } else {
                        let _ = remove_host_from_moonlight_ini(&runtime_bg, &host_bg);
                    }
                    return;
                }
                if tokio::time::Instant::now() >= deadline {
                    cleanup_aborted_pair_attempt(&mut pair_child, &runtime_bg, &host_bg);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });
        return Ok(SmartConnectResult::ManualPinFallback {
            pin,
            reason: "对方 FineDesk 快连端口（47995）未连通，已自动回退为原生 4 位配对码。请在对方被控端管理页面（https://localhost:47990）输入下方 4 位数字，输完后将自动进入桌面。".into(),
        });
    }
    let _pair_window_guard = pair_window_guard;

    // Give remote handshake slightly more time over cross-internet WAN so Sunshine registers the pending challenge first
    let handshake_wait_ms = if classify_ip_kind(&host_ip) == "lan_direct" { 500 } else { 1100 };
    tokio::time::sleep(Duration::from_millis(handshake_wait_ms)).await;

    let my_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FineDesk-Client".to_string());

    let bridge_res = send_remote_pair_request(
        &host_ip,
        &PairRequestPayload {
            client_name: my_name,
            pin: pin.clone(),
            access_password: effective_password.clone(),
        },
    )
    .await;

    match bridge_res {
        Ok(resp) if resp.status == "approved" => {
            // Persist verified access password encrypted via Windows DPAPI so future file transfers
            // and chat require ZERO repeated password prompts.
            if let Some(pwd) = effective_password
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if crate::state::save_peer_access_password(&host_ip, pwd).is_ok() {
                    let _ = app.emit(
                        "client://peer-passwords-updated",
                        crate::state::list_saved_peer_password_hosts(),
                    );
                }
                let app_trust = app.clone();
                let trust_ip = host_ip.clone();
                let trust_pwd = pwd.to_string();
                tauri::async_runtime::spawn(async move {
                    let _ = announce_mutual_trust_to_host(&app_trust, &trust_ip, &trust_pwd).await;
                });
            }
            // Wait for Moonlight.exe pair process to exit cleanly and save host cert into Moonlight.ini
            wait_for_pair_child_and_connect(app, &mut pair_child, card).await
        }
        Ok(resp) if resp.status == "pending_approval" => {
            let req_id = resp
                .request_id
                .ok_or_else(|| {
                    cleanup_aborted_pair_attempt(&mut pair_child, &runtime_dir, &host_ip);
                    "对方未返回配对审批编号".to_string()
                })?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
            loop {
                if tokio::time::Instant::now() >= deadline {
                    cleanup_aborted_pair_attempt(&mut pair_child, &runtime_dir, &host_ip);
                    return Err("等待对方点击「一键允许」超时，请重试或改用 8 位连接码 / 6 位密码。".to_string());
                }
                tokio::time::sleep(Duration::from_millis(800)).await;
                if let Ok(st) = poll_remote_pair_status(&host_ip, &req_id).await {
                    match st.status.as_str() {
                        "approved" => {
                            return wait_for_pair_child_and_connect(app, &mut pair_child, card)
                                .await;
                        }
                        "rejected" | "failed" | "error" => {
                            cleanup_aborted_pair_attempt(&mut pair_child, &runtime_dir, &host_ip);
                            return Err(st.message);
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(resp) => {
            cleanup_aborted_pair_attempt(&mut pair_child, &runtime_dir, &host_ip);
            Err(resp.message)
        }
        Err(bridge_err) => {
            // Never leave partial srvcert= entries in Moonlight.ini on aborted pairing attempts!
            cleanup_aborted_pair_attempt(&mut pair_child, &runtime_dir, &host_ip);
            Err(format!(
                "自动配对暂未连通对方主机（{host_ip}），请确认办公室主机已保持 FineDesk 运行且双方网络畅通。详情：{bridge_err}"
            ))
        }
    }
}

async fn wait_for_pair_child_and_connect(
    app: &AppHandle,
    pair_child: &mut std::process::Child,
    card: DeviceCard,
) -> Result<SmartConnectResult, String> {
    let runtime_dir = default_moonlight_runtime_dir();
    let host_ip = card.tailscale_ip.trim().to_string();
    wait_until_pair_child_verified(pair_child, &runtime_dir, &host_ip, Duration::from_secs(18))
        .await?;
    let cfg = start_managed_stream(app, card).await?;
    Ok(SmartConnectResult::Connected { config: cfg })
}

fn generate_four_digit_pin() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(4219);
    format!("{:04}", (nanos % 9000) + 1000)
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
    start_managed_stream_with_options(app, card, None, false).await
}

pub async fn start_managed_stream_with_options(
    app: &AppHandle,
    card: DeviceCard,
    ephemeral_close_password: Option<String>,
    cleanup_ini_on_exit: bool,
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

    // Pre-flight network check BEFORE spawning Moonlight stream so unreachable hosts never flash native Moonlight dialogs
    verify_host_reachable_before_launch(&card.tailscale_ip, false).await?;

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

    // Probe transport class BEFORE negotiating bitrate so same-LAN direct links (RFC1918 or
    // <=3ms Tailscale P2P) automatically unlock full Ultra resolution bitrate while WAN links
    // stay safely capped to protect broadband upload bandwidth.
    let (network_class, probed_conn_kind, probed_latency_ms) = if classify_network_transport(
        &card.tailscale_ip,
        None,
        None,
    ) == NetworkTransportClass::LanHighSpeed
    {
        (NetworkTransportClass::LanHighSpeed, "lan_direct".to_string(), None)
    } else {
        let ping_ip = card.tailscale_ip.trim().to_string();
        let ping_res = tokio::time::timeout(
            Duration::from_millis(1200),
            tokio::task::spawn_blocking(move || ping_tailscale_peer(&ping_ip)),
        )
        .await
        .ok()
        .and_then(Result::ok);

        if let Some(p) = ping_res.filter(|r| r.reachable) {
            let class = classify_network_transport(
                &card.tailscale_ip,
                Some(&p.connection_kind),
                p.latency_ms,
            );
            (class, p.connection_kind, p.latency_ms)
        } else {
            (
                NetworkTransportClass::WanCrossNetwork,
                "direct_p2p".to_string(),
                None,
            )
        }
    };

    let cfg = negotiate_stream_config_with_network(
        &card,
        &local_gpus,
        native_res,
        client_hz,
        network_class,
    );
    ensure_portable_config(&runtime_dir, &cfg)
        .map_err(|e| format!("写入超清画面引擎配置失败: {e}"))?;

    let spec = build_stream_launch_spec(&runtime_dir, &cfg);
    let child = Command::new(&spec.executable)
        .current_dir(&spec.working_dir)
        .args(&spec.args)
        .spawn()
        .map_err(|e| format!("启动超清画面引擎失败: {e}"))?;
    let pid = child.id();
    let branded_title = format!("FineDesk 远程桌面 — {}", card.name);

    // Fast Win32 rebrand burst: override window title bar & taskbar icon as soon as the window appears
    // (catches both initial Qt window and SDL2 stream surface title resets).
    {
        let burst_title = branded_title.clone();
        tauri::async_runtime::spawn(async move {
            for _ in 0..60 {
                let t = burst_title.clone();
                let _ = tokio::task::spawn_blocking(move || platform::rebrand_window_by_pid(pid, &t))
                    .await;
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        });
    }

    let codec_label = match (cfg.video_codec, cfg.yuv444) {
        (finedesk_core::model::VideoCodec::Hevc, true) => "HEVC 4:4:4",
        (finedesk_core::model::VideoCodec::Hevc, false) => "HEVC 4:2:0",
        (finedesk_core::model::VideoCodec::Av1, true) => "AV1 4:4:4",
        (finedesk_core::model::VideoCodec::Av1, false) => "AV1 4:2:0",
        (finedesk_core::model::VideoCodec::H264, true) => "H.264 4:4:4",
        (finedesk_core::model::VideoCodec::H264, false) => "H.264",
    };
    let pixel_aligned = matches!(
        cfg.window_mode,
        finedesk_core::model::WindowMode::BorderlessFullscreen
    ) && cfg.game_opts;

    let initial_conn_kind = probed_conn_kind;

    let is_windowed = matches!(cfg.window_mode, finedesk_core::model::WindowMode::Windowed);
    let session = ActiveOverlaySession {
        host_name: card.name.clone(),
        host_ip: cfg.host.clone(),
        connection_kind: initial_conn_kind,
        latency_ms: probed_latency_ms,
        resolution_label: format!("{}x{}", cfg.width, cfg.height),
        fps: cfg.fps,
        bitrate_mbps: cfg.bitrate_kbps / 1000,
        video_codec_label: codec_label.into(),
        pixel_aligned,
        is_windowed,
        is_preview_mode: false,
        remote_display_count: 1,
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
            ephemeral_close_password: ephemeral_close_password.clone(),
            cleanup_ini_on_exit,
        });
    }

    let _ = spawn_overlay_window(app, session);

    // Permanently remember any non-temporary computer the user connects to so `我的设备` never
    // turns empty after a reboot even while cross-internet mesh is still coming online.
    if !cleanup_ini_on_exit && !card.tailscale_ip.trim().is_empty() {
        if let Ok(all) = crate::commands::client::upsert_saved_device(card.clone()) {
            let _ = app.emit("client://devices-updated", all);
        }
    }

    // Auto-detect remote host's exact active monitor count via `/v1/ping` and push to overlay bar
    {
        let app_disp = app.clone();
        let disp_ip = cfg.host.clone();
        tauri::async_runtime::spawn(async move {
            let detected = probe_remote_bridge(&disp_ip)
                .await
                .map(|info| {
                    if info.display_count >= 1 {
                        info.display_count.clamp(1, 6)
                    } else {
                        // Legacy host without `display_count` field: keep classic 2-screen buttons
                        2
                    }
                })
                .unwrap_or(2);
            let updated = {
                let st = app_disp.state::<AppState>();
                st.active_session.lock().ok().and_then(|mut g| {
                    g.as_mut().and_then(|s| {
                        if !s.is_preview_mode && s.host_ip == disp_ip {
                            s.remote_display_count = detected;
                            Some(s.clone())
                        } else {
                            None
                        }
                    })
                })
            };
            if let Some(sess) = updated {
                crate::overlay_manager::resize_overlay_for_displays(
                    &app_disp,
                    sess.remote_display_count,
                );
                let _ = app_disp.emit_to(
                    crate::overlay_manager::OVERLAY_LABEL,
                    "overlay://session-update",
                    sess,
                );
            }
        });
    }
    let _ = app.emit(
        "stream://state-changed",
        StreamStateEvent {
            streaming: true,
            host_name: Some(card.name.clone()),
            host_ip: Some(cfg.host.clone()),
        },
    );

    // Spawn automatic lock-free bidirectional clipboard sync bound strictly to this stream lifetime
    let clipboard_stop = Arc::new(AtomicBool::new(false));
    let clip_pwd = ephemeral_close_password
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| crate::state::load_peer_access_password(&cfg.host));
    if let Some(sync_pwd) = clip_pwd {
        let sync_ip = cfg.host.clone();
        let sync_stop = clipboard_stop.clone();
        tauri::async_runtime::spawn(async move {
            run_bidirectional_clipboard_sync(sync_ip, sync_pwd, sync_stop).await;
        });

        // For permanent connections (never temporary invites!), ensure the host also holds
        // mutual trust so reverse chat / file transfer / connect needs zero password prompts.
        if ephemeral_close_password.is_none() {
            if let Some(perm_pwd) = crate::state::load_peer_access_password(&cfg.host) {
                let app_trust = app.clone();
                let trust_ip = cfg.host.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = announce_mutual_trust_to_host(&app_trust, &trust_ip, &perm_pwd).await;
                });
            }
        }

        // Auto-enable real virtual microphone passthrough on connect when preference is ON
        // and the remote host has VB-CABLE ready (silently skipped if host has no virtual mic).
        if crate::state::load_client_preferences().auto_enable_mic_on_connect {
            let app_mic = app.clone();
            let mic_ip = cfg.host.clone();
            let mic_stop = clipboard_stop.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(550)).await;
                if mic_stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(audio) = probe_remote_audio_status(&mic_ip).await {
                    if audio.virtual_mic_ready && !mic_stop.load(Ordering::Relaxed) {
                        crate::commands::overlay::start_remote_mic_passthrough_auto(app_mic, pid)
                            .await;
                    }
                }
            });
        }
    }

    // Spawn lifecycle monitor: exits overlay when remote viewer exits + keeps FineDesk title/icon + refreshes live P2P RTT
    let app_handle = app.clone();
    let host_ip = cfg.host.clone();
    let exit_ephemeral_pwd = ephemeral_close_password;
    let exit_cleanup_ini = cleanup_ini_on_exit;
    let monitor_title = branded_title;
    let exit_clip_stop = clipboard_stop;
    tauri::async_runtime::spawn(async move {
        let mut tick_count: u32 = 0;
        let mut interval = tokio::time::interval(Duration::from_millis(500));
        loop {
            interval.tick().await;
            tick_count = tick_count.wrapping_add(1);

            if tick_count <= 24 || tick_count % 6 == 0 {
                let t = monitor_title.clone();
                let _ = tokio::task::spawn_blocking(move || platform::rebrand_window_by_pid(pid, &t))
                    .await;
            }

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
                exit_clip_stop.store(true, Ordering::SeqCst);
                crate::commands::overlay::stop_remote_mic_passthrough(&app_handle);
                let ip_to_close = host_ip.clone();
                let pwd_override = exit_ephemeral_pwd.clone();
                let do_clean_ini = exit_cleanup_ini;
                tauri::async_runtime::spawn(async move {
                    notify_host_session_close(&ip_to_close, pwd_override.as_deref()).await;
                    if do_clean_ini {
                        let _ = remove_host_from_moonlight_ini(
                            &default_moonlight_runtime_dir(),
                            &ip_to_close,
                        );
                    }
                });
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
                            let _ = app_handle.emit_to(
                                OVERLAY_LABEL,
                                "overlay://session-update",
                                sess,
                            );
                        }
                    }
                }
            }
        }
    });

    Ok(cfg)
}

/// Lock-free bidirectional text clipboard synchronization active ONLY while a remote stream runs.
/// Uses Win32 `GetClipboardSequenceNumber()` + SHA-256 hash deduplication so neither side enters
/// a feedback loop or contends with clipboard managers like Snipaste / Ditto.
async fn run_bidirectional_clipboard_sync(
    host_ip: String,
    password: String,
    stop_flag: Arc<AtomicBool>,
) {
    // Capture initial baseline on both ends so pre-existing clipboard text isn't clobbered on connect
    let mut last_local_seq = platform::clipboard_sequence_number();
    let mut last_synced_hash = tokio::task::spawn_blocking(platform::read_clipboard_text_sync)
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten()
        .map(|t| clipboard_text_sha256(&t))
        .unwrap_or_default();

    let mut last_host_seq = pull_remote_clipboard(&host_ip, &password, 0)
        .await
        .map(|r| r.seq)
        .unwrap_or(0);

    let mut tick: u32 = 0;
    let mut ticker = tokio::time::interval(Duration::from_millis(350));

    while !stop_flag.load(Ordering::Relaxed) {
        ticker.tick().await;
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        tick = tick.wrapping_add(1);

        // 1. Local -> Remote push (lock-free sequence check first)
        let cur_local_seq = platform::clipboard_sequence_number();
        if cur_local_seq != last_local_seq {
            last_local_seq = cur_local_seq;
            tokio::time::sleep(Duration::from_millis(90)).await;
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            let local_text = tokio::task::spawn_blocking(platform::read_clipboard_text_sync)
                .await
                .ok()
                .and_then(|r| r.ok())
                .flatten();
            if let Some(txt) = local_text {
                if !txt.is_empty() {
                    let h = clipboard_text_sha256(&txt);
                    if h != last_synced_hash {
                        if let Ok(resp) = push_remote_clipboard(&host_ip, &password, &txt).await {
                            last_synced_hash = h;
                            if resp.seq != 0 {
                                last_host_seq = resp.seq;
                            }
                        }
                    }
                }
            }
        }

        // 2. Remote -> Local pull (every ~700ms; remote side is lock-free unless its seq changed)
        if tick % 2 == 0 {
            if let Ok(resp) = pull_remote_clipboard(&host_ip, &password, last_host_seq).await {
                if resp.seq != 0 {
                    last_host_seq = resp.seq;
                }
                if resp.changed {
                    if let (Some(txt), Some(h)) = (resp.text, resp.hash) {
                        if !txt.is_empty() && h != last_synced_hash {
                            let write_txt = txt.clone();
                            if let Ok(Ok(new_seq)) = tokio::task::spawn_blocking(move || {
                                platform::write_clipboard_text(&write_txt)
                            })
                            .await
                            {
                                last_local_seq = new_seq;
                                last_synced_hash = h;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Best-effort headless notification to the remote FineDesk host (`:47995/v1/session-close`)
/// so Sunshine closes its paused `Desktop` app immediately without popping up Moonlight's Qt GUI.
async fn notify_host_session_close(host_ip: &str, ephemeral_password: Option<&str>) {
    if let Some(pwd) = ephemeral_password.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = send_remote_session_close(host_ip, pwd).await;
        return;
    }
    if let Some(pwd) = crate::state::load_peer_access_password(host_ip) {
        let _ = send_remote_session_close(host_ip, &pwd).await;
    }
}

/// Gracefully terminate the active Moonlight stream and immediately notify the remote FineDesk host
/// to close its paused Desktop app so the Host never stays stuck in "后台挂起".
pub async fn stop_managed_stream(app: &AppHandle) -> Result<(), String> {
    crate::commands::overlay::stop_remote_mic_passthrough(app);
    let target_info: Option<(u32, String, Option<String>, bool)> = {
        let state = app.state::<AppState>();
        let guard = state
            .managed_stream
            .lock()
            .map_err(|_| "状态锁异常".to_string())?;
        guard.as_ref().map(|p| {
            (
                p.pid,
                p.host_ip.clone(),
                p.ephemeral_close_password.clone(),
                p.cleanup_ini_on_exit,
            )
        })
    };

    if let Some((pid, host_ip, ephemeral_pwd, cleanup_ini)) = target_info {
        let _ = tokio::task::spawn_blocking(move || {
            platform::send_stream_hotkey_to_pid(Some(pid), StreamHotkey::QuitStream)
        })
        .await;
        tokio::time::sleep(Duration::from_millis(450)).await;

        let mut exited = check_exited(app, pid);

        if !exited {
            let _ = platform::close_window_by_pid(pid);
            tokio::time::sleep(Duration::from_millis(400)).await;
            exited = check_exited(app, pid);
        }

        if !exited {
            let state = app.state::<AppState>();
            if let Ok(mut guard) = state.managed_stream.lock() {
                if let Some(mut proc_info) = guard.take() {
                    let _ = proc_info.child.kill();
                    let _ = proc_info.child.wait();
                }
            }
        }

        // Notify host headlessly over port 47995 to close Sunshine Desktop app (and auto-revoke temp invite)
        notify_host_session_close(&host_ip, ephemeral_pwd.as_deref()).await;
        if cleanup_ini {
            let _ = remove_host_from_moonlight_ini(&default_moonlight_runtime_dir(), &host_ip);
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

fn classify_ip_kind(ip: &str) -> String {
    if let Ok(v4) = ip.trim().parse::<std::net::Ipv4Addr>() {
        if v4.is_loopback() || is_rfc1918_lan_v4(v4) {
            return "lan_direct".to_string();
        }
    }
    "tailscale".to_string()
}

async fn pick_best_reachable_candidate_ip(candidate_ips: &[String]) -> Option<(String, String)> {
    let mut handles = Vec::new();
    for ip in candidate_ips {
        let trimmed = ip.trim().to_string();
        if trimmed.is_empty() {
            continue;
        }
        handles.push(tokio::spawn(async move {
            let reachable = probe_remote_bridge(&trimmed).await.is_some();
            (trimmed, reachable)
        }));
    }

    let mut reachable_ips = Vec::new();
    for h in handles {
        if let Ok((ip, true)) = h.await {
            reachable_ips.push(ip);
        }
    }

    // Prefer LAN direct IP when both LAN and Tailscale are reachable for lowest latency
    if let Some(lan) = reachable_ips
        .iter()
        .find(|ip| classify_ip_kind(ip) == "lan_direct")
    {
        return Some((lan.clone(), "lan_direct".to_string()));
    }
    reachable_ips
        .into_iter()
        .next()
        .map(|ip| {
            let kind = classify_ip_kind(&ip);
            (ip, kind)
        })
}

/// Decode a pasted `FD-INVITE:...` temporary invite token and concurrently probe all candidate IPs.
pub async fn parse_and_probe_invite(raw_text: &str) -> Result<ParsedInvitePreview, String> {
    let payload = decode_temp_invite_code(raw_text)?;
    let now = unix_now_secs();
    let is_expired = payload.expires_at_unix > 0 && now >= payload.expires_at_unix;

    let (best, ts_status) = tokio::join!(
        pick_best_reachable_candidate_ip(&payload.candidate_ips),
        tokio::task::spawn_blocking(query_local_tailscale),
    );
    let ts = ts_status.unwrap_or_else(|_| finedesk_core::model::TailscaleStatus {
        installed: false,
        backend_state: "Unknown".into(),
        self_ipv4: None,
        self_hostname: None,
        key_expiry: None,
        peers: vec![],
    });
    let ts_running = ts.installed && ts.backend_state == "Running";
    let has_tailscale_ip = payload
        .candidate_ips
        .iter()
        .any(|ip| classify_ip_kind(ip) == "tailscale");
    let needs_tailscale_join = best.is_none() && has_tailscale_ip && !ts_running;

    Ok(ParsedInvitePreview {
        invite_id: payload.invite_id,
        host_name: payload.host_name,
        candidate_ips: payload.candidate_ips,
        best_ip: best.as_ref().map(|(ip, _)| ip.clone()),
        best_connection_kind: best.map(|(_, kind)| kind),
        expires_at_unix: payload.expires_at_unix,
        is_expired,
        host_max_refresh_hz: payload.host_max_refresh_hz.clamp(60, 240),
        has_tailscale_auth_key: payload
            .tailscale_auth_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty()),
        tailscale_installed: ts.installed,
        tailscale_running: ts_running,
        needs_tailscale_join,
    })
}

/// One-click ToDesk-style temporary assistance connect flow:
/// - Automatically picks fastest reachable IP from candidate list (LAN or Tailscale)
/// - Never saves the temporary host to `devices.json` and NEVER persists the temp password to DPAPI
/// - If already paired permanently -> verifies invite via `POST /v1/invite-redeem` without wiping permanent pairing
/// - If freshly paired for this invite -> tags Moonlight cleanup so BOTH Host and Helper leave zero residue on disconnect!
pub async fn connect_via_temp_invite_flow(
    app: &AppHandle,
    raw_text: &str,
    prefer_windowed: bool,
) -> Result<StreamLaunchConfig, String> {
    let payload = decode_temp_invite_code(raw_text)?;
    let now = unix_now_secs();
    if payload.expires_at_unix > 0 && now >= payload.expires_at_unix {
        return Err("该临时邀请码已过期，请让对方重新生成新的邀请码。".to_string());
    }

    let mut best_opt = pick_best_reachable_candidate_ip(&payload.candidate_ips).await;

    // If not reachable yet and the temporary invite carries a cross-internet key,
    // silently install/join cross-internet mesh right inside this single click (zero browser, zero tray!)
    if best_opt.is_none() {
        if let Some(auth_key) = payload
            .tailscale_auth_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            emit_import_progress(
                app,
                "wan",
                "检测到临时跨网密钥，正在免浏览器自动入网并打通直连...",
                35,
            );
            crate::commands::host::join_tailscale_with_auth_key(app.clone(), auth_key.to_string())
                .await?;
            emit_import_progress(app, "probe", "入网成功，正在探测对方主机直连线路...", 75);
            for attempt in 0..5 {
                best_opt = pick_best_reachable_candidate_ip(&payload.candidate_ips).await;
                if best_opt.is_some() {
                    break;
                }
                if attempt < 4 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    }

    let Some((best_ip, _kind)) = best_opt else {
        return Err(format!(
            "当前无法连通对方电脑（尝试地址：{}）。请确认对方已保持 FineDesk 运行且双方网络畅通。",
            payload.candidate_ips.join(" / ")
        ));
    };

    emit_import_progress(app, "pair", "线路已连通，正在自动免密配对并进入桌面...", 90);
    let runtime_dir = ensure_moonlight_silently(app).await?;
    let my_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FineDesk-Helper".to_string());

    let card = DeviceCard {
        id: format!("temp-invite-{}", payload.invite_id),
        name: format!("{}（临时远程）", payload.host_name),
        tailscale_ip: best_ip.clone(),
        app_name: "Desktop".into(),
        host_max_refresh_hz: payload.host_max_refresh_hz.clamp(60, 240),
        preferred_width: 1920,
        preferred_height: 1080,
        target_fps: payload.host_max_refresh_hz.clamp(60, 240),
        bitrate_kbps: 60_000,
        yuv444: true,
        rdp_fallback_enabled: false,
        prefer_windowed,
        mac_address: None,
        lan_ip: None,
        subnet_mask: None,
        wol_broadcast_ip: None,
        wol_port: None,
        wol_relay_enabled: false,
        wol_channel_id: None,
    };

    let already_paired = is_host_paired_in_ini(&runtime_dir, &best_ip)
        && verify_host_truly_paired_live(&runtime_dir, &best_ip).await == LivePairCheck::Paired;
    if already_paired {
        // Validate the temporary invite on Host first so expired/revoked codes are rejected immediately
        send_remote_invite_redeem(&best_ip, &my_name, &payload.temp_password).await?;
        return start_managed_stream_with_options(
            app,
            card,
            Some(payload.temp_password),
            false,
        )
        .await;
    }

    // Fresh guest pairing using the ephemeral temp password (never persisted to peer-secrets.json)
    verify_host_reachable_before_launch(&best_ip, true).await?;
    let _ = ensure_portable_base_config(&runtime_dir);
    scrub_host_and_uuid_from_moonlight_ini(&runtime_dir, &best_ip).await;
    let pin = generate_four_digit_pin();
    let pair_spec = build_pair_launch_spec(&runtime_dir, &best_ip, Some(&pin));
    let mut pair_cmd = Command::new(&pair_spec.executable);
    pair_cmd
        .current_dir(&pair_spec.working_dir)
        .args(&pair_spec.args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        pair_cmd.creation_flags(0x0800_0000);
    }
    let mut pair_child = pair_cmd
        .spawn()
        .map_err(|e| format!("启动临时免密配对失败: {e}"))?;
    let _pair_window_guard = suppress_pair_child_windows(pair_child.id());

    let wait_ms = if classify_ip_kind(&best_ip) == "lan_direct" { 550 } else { 1200 };
    tokio::time::sleep(Duration::from_millis(wait_ms)).await;

    let bridge_res = send_remote_pair_request(
        &best_ip,
        &PairRequestPayload {
            client_name: my_name,
            pin,
            access_password: Some(payload.temp_password.clone()),
        },
    )
    .await;

    match bridge_res {
        Ok(resp) if resp.status == "approved" => {
            wait_until_pair_child_verified(
                &mut pair_child,
                &runtime_dir,
                &best_ip,
                Duration::from_secs(18),
            )
            .await?;
            start_managed_stream_with_options(
                app,
                card,
                Some(payload.temp_password),
                true,
            )
            .await
        }
        Ok(resp) => {
            let _ = pair_child.kill();
            Err(resp.message)
        }
        Err(err) => {
            let _ = pair_child.kill();
            Err(err)
        }
    }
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

    let _ = ensure_portable_base_config(&runtime_dir);
    let _ = remove_host_from_moonlight_ini(&runtime_dir, host.trim());
    let pin = generate_four_digit_pin();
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

#[derive(Debug, Clone, Serialize)]
pub struct ImportShareCodeResult {
    pub device: DeviceCard,
    pub joined_wan: bool,
    pub wan_ip: Option<String>,
    pub paired: bool,
    pub password_saved: bool,
    pub local_host_enabled: bool,
    pub local_host_note: Option<String>,
    pub message: String,
}

fn emit_import_progress(app: &AppHandle, stage: &str, message: impl Into<String>, percent: u8) {
    let _ = app.emit(
        "host://setup-progress",
        crate::commands::host::HostSetupProgressEvent {
            stage: stage.to_string(),
            message: message.into(),
            percent,
        },
    );
}

/// Headless one-shot silent pairing using the host's 6-digit password (no stream launch yet).
/// When `force_repair` is true (e.g. fresh 8-digit share-code import), strips any stale/dirty
/// `Moonlight.ini` host entry first so a previously broken pairing is automatically healed.
pub async fn silent_pair_with_password(
    app: &AppHandle,
    host_ip: &str,
    access_password: &str,
    force_repair: bool,
) -> Result<(), String> {
    let runtime_dir = ensure_moonlight_silently(app).await?;
    let clean_ip = host_ip.trim().to_string();
    let clean_pwd = access_password.trim().to_string();

    verify_host_reachable_before_launch(&clean_ip, true).await?;
    let _ = ensure_portable_base_config(&runtime_dir);

    // If remote Sunshine ALREADY trusts our client cert over mTLS (e.g. previously paired via LAN
    // IP and now connecting via Tailscale IP of the same PC), skip redundant PIN handshake so
    // `Moonlight.exe pair` never exits early with "already paired".
    if verify_host_truly_paired_live(&runtime_dir, &clean_ip).await == LivePairCheck::Paired {
        return Ok(());
    }

    if force_repair || is_host_paired_in_ini(&runtime_dir, &clean_ip) {
        scrub_host_and_uuid_from_moonlight_ini(&runtime_dir, &clean_ip).await;
    }

    let pin = generate_four_digit_pin();
    let pair_spec = build_pair_launch_spec(&runtime_dir, &clean_ip, Some(&pin));
    let mut pair_cmd = Command::new(&pair_spec.executable);
    pair_cmd
        .current_dir(&pair_spec.working_dir)
        .args(&pair_spec.args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        pair_cmd.creation_flags(0x0800_0000);
    }
    let mut pair_child = pair_cmd
        .spawn()
        .map_err(|e| format!("启动静默配对进程失败: {e}"))?;
    let _pair_window_guard = suppress_pair_child_windows(pair_child.id());

    let wait_ms = if classify_ip_kind(&clean_ip) == "lan_direct" { 550 } else { 1200 };
    tokio::time::sleep(Duration::from_millis(wait_ms)).await;

    let my_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FineDesk-Client".to_string());

    let resp = send_remote_pair_request(
        &clean_ip,
        &PairRequestPayload {
            client_name: my_name,
            pin,
            access_password: Some(clean_pwd),
        },
    )
    .await;

    match resp {
        Ok(r) if r.status == "approved" => {
            wait_until_pair_child_verified(
                &mut pair_child,
                &runtime_dir,
                &clean_ip,
                Duration::from_secs(18),
            )
            .await
        }
        Ok(r) => {
            cleanup_aborted_pair_attempt(&mut pair_child, &runtime_dir, &clean_ip);
            Err(r.message)
        }
        Err(e) => {
            cleanup_aborted_pair_attempt(&mut pair_child, &runtime_dir, &clean_ip);
            Err(e)
        }
    }
}

/// All-in-one exclusive code import:
/// 1) Decode `FD-SHARE:...` (device + embedded 6-digit password + optional cross-internet key)
/// 2) If cross-internet key is embedded and not yet online -> silently install & join mesh (zero browser, zero tray!)
/// 3) Wait cleanly for host bridge `:47995` reachability (preferring Tailscale IP or reachable LAN IP)
/// 4) Save device card + save embedded password encrypted via Windows DPAPI
/// 5) Silently complete pairing immediately so clicking "连接桌面" connects in 1 click with ZERO prompts!
pub async fn import_and_pair_share_code_flow(
    app: &AppHandle,
    raw_text: String,
    relay_url_override: Option<String>,
) -> Result<ImportShareCodeResult, String> {
    let resolved_raw_text = if let Some(short_code) = normalize_short_code(&raw_text) {
        let effective_url = relay_url_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| crate::state::load_relay_settings().relay_url);
        if effective_url.trim().is_empty() {
            return Err("检测到 8 位短数字码，但尚未配置盲信箱地址。请先在下方填写与主机一致的盲信箱地址，或改贴 300 字离线专属长码。".into());
        }
        emit_import_progress(app, "relay", "正在从零知识盲信箱取件并在本地解密 8 位码...", 8);
        let claimed = claim_short_code(&effective_url, &short_code).await?;
        if claimed.kind == RelayPayloadKind::Invite {
            return Err("该 8 位数字码是「临时远程协助码」（断开即失效），请在「添加电脑」弹窗内直接输入此 8 位码即可自动识别并连接。".into());
        }
        claimed.payload
    } else {
        raw_text
    };

    emit_import_progress(app, "parse", "正在解析主机专属连接码...", 12);
    let bundle = crate::commands::host::decode_portable_share_code(resolved_raw_text).await?;
    let mut card = bundle.device.clone();
    if card.tailscale_ip.trim().is_empty() {
        return Err("专属连接码缺少主机地址，请确认复制完整。".into());
    }

    let mut joined_wan = false;
    let mut wan_ip: Option<String> = None;

    // Inspect local Tailscale state up front so we accurately know whether cross-internet is ready
    let initial_ts = tokio::task::spawn_blocking(query_local_tailscale)
        .await
        .ok();
    let mut local_wan_online = initial_ts
        .as_ref()
        .is_some_and(|s| s.installed && s.backend_state == "Running");
    if local_wan_online {
        wan_ip = initial_ts.and_then(|s| s.self_ipv4);
    }

    let has_embedded_auth_key = bundle
        .tailscale_auth_key
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());

    // Step 1: Silent zero-browser cross-internet join if auth key is bundled & local mesh is not yet running
    if let Some(auth_key) = bundle
        .tailscale_auth_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !local_wan_online {
            emit_import_progress(
                app,
                "wan",
                "检测到跨外网密钥，正在免浏览器自动安装并静默入网...",
                25,
            );
            let st = crate::commands::host::join_tailscale_with_auth_key(
                app.clone(),
                auth_key.to_string(),
            )
            .await?;
            joined_wan = true;
            local_wan_online = st.installed && st.backend_state == "Running";
            wan_ip = st.self_ipv4;
        }
    }

    // Step 2: Determine best reachable IP (probe primary IP + LAN fallbacks; wait briefly after fresh WAN join)
    let mut candidates = vec![card.tailscale_ip.trim().to_string()];
    for lan in &bundle.lan_ips {
        let trimmed = lan.trim();
        if !trimmed.is_empty() && !candidates.iter().any(|c| c == trimmed) {
            candidates.push(trimmed.to_string());
        }
    }

    emit_import_progress(app, "probe", "正在打通到办公室主机的直连通道...", 72);
    let mut reachable_ip: Option<String> = None;
    let max_probes = if joined_wan { 5 } else { 2 };
    for attempt in 0..max_probes {
        for cand in &candidates {
            if probe_remote_bridge(cand).await.is_some() {
                reachable_ip = Some(cand.clone());
                break;
            }
        }
        if reachable_ip.is_some() {
            break;
        }
        if attempt + 1 < max_probes {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    if let Some(ref best) = reachable_ip {
        card.tailscale_ip = best.clone();
    }

    // Step 3: Persist device card & DPAPI-encrypted password for all host candidate IPs
    if card.wol_channel_id.is_none() {
        card.wol_channel_id = bundle.wol_channel_id.clone();
    }
    let has_bundled_wol_channel = bundle
        .wol_channel_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        && bundle
            .wol_channel_secret
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
    if has_bundled_wol_channel {
        card.wol_relay_enabled = true;
    }
    crate::commands::client::upsert_saved_device(card.clone())?;

    // Auto-import bundled WoL channel secret (ControllerOnly) so client can wake this host over WAN/LAN
    if let (Some(ch_id), Some(ch_secret)) = (
        bundle
            .wol_channel_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        bundle
            .wol_channel_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        let wol_path = crate::commands::wol::wol_config_path();
        let mut wol_cfg = finedesk_core::engines::wol::load_wol_local_config_at(&wol_path);
        let relay_url = crate::state::load_relay_settings().relay_url;
        let encrypted_secret = finedesk_core::platform::encrypt_local_secret(ch_secret)
            .unwrap_or_else(|_| ch_secret.to_string());
        if let Some(existing) = wol_cfg.channels.iter_mut().find(|c| c.channel_id == ch_id) {
            existing.secret_dpapi = encrypted_secret;
            if existing.relay_url.as_deref().map(str::trim).unwrap_or("").is_empty()
                && !relay_url.trim().is_empty()
            {
                existing.relay_url = Some(relay_url);
            }
        } else {
            wol_cfg.channels.push(finedesk_core::engines::wol::WolChannelSecretEntry {
                channel_id: ch_id.to_string(),
                label: format!("{} (自动导入)", card.name),
                secret_dpapi: encrypted_secret,
                relay_url: if relay_url.trim().is_empty() {
                    None
                } else {
                    Some(relay_url)
                },
                role: finedesk_core::engines::wol::WolChannelRole::ControllerOnly,
                lan_subnet_cidr: None,
                helper_target_macs: Vec::new(),
            });
        }
        let _ = finedesk_core::engines::wol::save_wol_local_config_at(&wol_path, &wol_cfg);
    }
    let mut password_saved = false;
    let embedded_pwd = bundle
        .access_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(ref pwd) = embedded_pwd {
        for ip in &candidates {
            if crate::state::save_peer_access_password(ip, pwd).is_ok() {
                password_saved = true;
            }
        }
        let _ = app.emit(
            "client://peer-passwords-updated",
            crate::state::list_saved_peer_password_hosts(),
        );
    }

    // Step 4: Silently complete pairing with the remote host first
    let mut paired = false;
    let mut mutual_trusted = false;
    let mut pair_note: Option<String> = None;
    if let Some(ref pwd) = embedded_pwd {
        if let Some(ref best) = reachable_ip {
            emit_import_progress(
                app,
                "pair",
                "已连接主机，正在自动完成加密配对...",
                82,
            );
            match silent_pair_with_password(app, best, pwd, true).await {
                Ok(()) => paired = true,
                Err(e) => {
                    // Retry once in case remote Sunshine was still waking up
                    tokio::time::sleep(Duration::from_millis(900)).await;
                    match silent_pair_with_password(app, best, pwd, true).await {
                        Ok(()) => paired = true,
                        Err(_) => pair_note = Some(e),
                    }
                }
            }
        }
    }

    // Step 4b (PERMANENT SHARE CODES ONLY — NEVER called for temporary invites!):
    // Automatically enable local "allow remote control" + Sunshine binding on this PC so BOTH of the
    // user's own PCs can immediately remote-control each other with zero extra setup.
    let mut local_host_enabled = false;
    let mut local_host_note: Option<String> = None;
    if paired {
        let already_ready = crate::commands::host::get_host_setup_overview(app.clone())
            .await
            .ok()
            .is_some_and(|ov| {
                ov.sunshine_installed
                    && ov.sunshine_running
                    && ov.sunshine_ports_ready
                    && ov.sunshine_bound
                    && ov.pairing_bridge_fw_ready
            });
        if already_ready {
            local_host_enabled = true;
        } else {
            emit_import_progress(
                app,
                "host_enable",
                "正在自动开启本机「允许被远程控制」以建立双向互信...",
                90,
            );
            match crate::commands::host::one_click_enable_host(
                app.clone(),
                false,
                true,
                false,
                true,
                Some(true),
            )
            .await
            {
                Ok(res) => {
                    local_host_enabled = res.pairing_status.sunshine_bound;
                    if !local_host_enabled {
                        local_host_note = Some("本机被控引擎已安装但尚未完成 Sunshine 授权绑定".into());
                    }
                }
                Err(err) => {
                    local_host_note = Some(err);
                }
            }
        }
    }

    // Step 4c: Announce mutual trust to remote host AFTER local host control & :47995 bridge are ready
    // so the remote PC immediately has this PC's password and can connect back with zero prompts.
    if let Some(ref pwd) = embedded_pwd {
        if let Some(ref best) = reachable_ip {
            emit_import_progress(
                app,
                "trust",
                "正在向对方主机同步双向互信凭据...",
                96,
            );
            mutual_trusted = announce_mutual_trust_to_host(app, best, pwd).await;
        }
    }

    emit_import_progress(app, "done", "全部完成！点击「连接桌面」即可一键免密直连。", 100);

    let message = if paired && mutual_trusted && local_host_enabled {
        format!(
            "已成功添加「{}」并自动开启本机被控与双向互信！两台电脑互连、对话与传文件均已永久免密。",
            card.name
        )
    } else if paired && mutual_trusted {
        if let Some(ref note) = local_host_note {
            format!(
                "已成功添加「{}」并完成免密配对；但本机自动开启被控未完成（{note}），如需对方反控本机，请在左下角手动开启。",
                card.name
            )
        } else {
            format!(
                "已成功添加「{}」并建立双向信任！两台电脑互连、对话与传文件均已永久免密。",
                card.name
            )
        }
    } else if paired {
        format!(
            "已成功添加「{}」并自动完成配对！现在直接点「连接桌面」即可一键免密直连。",
            card.name
        )
    } else if reachable_ip.is_none()
        && is_tailscale_cgnat_v4(&card.tailscale_ip)
        && !local_wan_online
        && !has_embedded_auth_key
    {
        format!(
            "已添加「{}」并记住免密凭据，但该专属码未含跨外网密钥且本机尚未加入跨外网私网——同局域网可直接连；若跨外网（如手机热点）连接，请在办公室主机底栏「生成专属连接码」填入一次跨外网密钥后重新生成 8 位码。",
            card.name
        )
    } else if password_saved {
        if let Some(note) = pair_note {
            format!(
                "已添加「{}」并记住免密凭据（后台自动配对暂未连通：{note}），确认主机开着 FineDesk 后点「连接桌面」将自动完成配对。",
                card.name
            )
        } else {
            format!(
                "已添加「{}」并记住免密凭据！主机在线时点「连接桌面」将自动免密配对直连。",
                card.name
            )
        }
    } else {
        format!("已导入设备「{}」", card.name)
    };

    Ok(ImportShareCodeResult {
        device: card,
        joined_wan,
        wan_ip,
        paired,
        password_saved,
        local_host_enabled,
        local_host_note,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_loopback_addresses_for_self_connect_guard() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.1.1"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("::1"));
        assert!(!is_loopback_host("192.168.10.50"));
        assert!(!is_loopback_host("100.64.0.10"));
    }

    #[test]
    fn recognizes_tailscale_cgnat_range_only() {
        assert!(is_tailscale_cgnat_v4("100.64.0.10"));
        assert!(is_tailscale_cgnat_v4("100.64.0.1"));
        assert!(is_tailscale_cgnat_v4("100.127.255.254"));
        assert!(!is_tailscale_cgnat_v4("100.63.255.255"));
        assert!(!is_tailscale_cgnat_v4("100.128.0.1"));
        assert!(!is_tailscale_cgnat_v4("192.168.10.50"));
        assert!(!is_tailscale_cgnat_v4("10.0.0.20"));
    }

    #[tokio::test]
    async fn tcp_port_probe_detects_open_and_closed_ports() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral tcp listener");
        let port = listener.local_addr().expect("local addr").port();
        assert!(tcp_port_reachable("127.0.0.1", port, 500).await);
        drop(listener);
        assert!(!tcp_port_reachable("127.0.0.1", port, 300).await);
    }
}
