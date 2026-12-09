use crate::engines::tailscale::query_local_tailscale;
use crate::model::{
    CheckSeverity, GpuVendor, HostHardwareProfile, PreflightItem, PreflightReport,
};
use crate::platform;

/// Run full local preflight inspection mapped to the 8 engineering pitfalls in PROJECT_SEED.md.
pub async fn run_host_preflight() -> PreflightReport {
    let gpus = platform::probe_gpus();
    let displays = platform::probe_displays();
    let sunshine = platform::probe_sunshine_service().await;
    let proxy = platform::probe_proxy_environment();
    let rdp = platform::probe_rdp_status();
    let tailscale = query_local_tailscale();

    let primary_max_refresh_hz = displays
        .iter()
        .find(|d| d.is_primary)
        .or_else(|| displays.first())
        .map(|d| d.max_refresh_hz)
        .unwrap_or(60);

    let hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Unknown-Host".to_string());

    let profile = HostHardwareProfile {
        os_arch: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        hostname,
        gpus: gpus.clone(),
        displays: displays.clone(),
        primary_max_refresh_hz,
        sunshine: sunshine.clone(),
        proxy: proxy.clone(),
        rdp: rdp.clone(),
        tailscale: tailscale.clone(),
    };

    let mut items = Vec::new();

    // 1. GPU & Codec check
    let has_nvenc = gpus.iter().any(|g| g.supports_nvenc);
    let has_discrete_or_igpu = gpus
        .iter()
        .any(|g| g.vendor != GpuVendor::MicrosoftBasic && g.vendor != GpuVendor::Unknown);
    let gpu_names = gpus
        .iter()
        .filter(|g| g.vendor != GpuVendor::MicrosoftBasic)
        .map(|g| format!("{} ({} MB)", g.name, g.dedicated_vram_mb))
        .collect::<Vec<_>>()
        .join(" / ");

    items.push(PreflightItem {
        id: "gpu_codec".into(),
        title: "显卡硬件编解码能力".into(),
        severity: if has_nvenc {
            CheckSeverity::Pass
        } else if has_discrete_or_igpu {
            CheckSeverity::Warn
        } else {
            CheckSeverity::Fail
        },
        summary: if gpu_names.is_empty() {
            "未识别到独立或核显硬件适配器".into()
        } else {
            gpu_names
        },
        detail: if has_nvenc {
            "支持 NVENC 硬件编码，推荐主控/被控统一锁定 HEVC + YUV 4:4:4（防低代卡误开 AV1 变软解）。".into()
        } else {
            "未检测到 NVIDIA NVENC，需回退 QSV / AMF 编码器并在客户端确认 YUV 4:4:4 硬解支持。".into()
        },
        remediation: None,
    });

    // 2. Display refresh ceiling & virtual display driver check
    let virtual_displays: Vec<_> = displays
        .iter()
        .filter(|d| d.suspected_virtual_display)
        .map(|d| d.friendly_name.clone())
        .collect();

    items.push(PreflightItem {
        id: "display_refresh".into(),
        title: "物理屏刷新率上限（防 Error 1610）".into(),
        severity: if displays.is_empty() {
            CheckSeverity::Fail
        } else if !virtual_displays.is_empty() {
            CheckSeverity::Warn
        } else {
            CheckSeverity::Pass
        },
        summary: format!(
            "检测到 {} 块屏幕，主屏刷新率上限 {}Hz",
            displays.len(),
            primary_max_refresh_hz
        ),
        detail: if virtual_displays.is_empty() {
            format!(
                "客户端请求帧率将自动钳制在 <= {}Hz，规避 Sunshine Error 1610 / DisplayModePrepFailed。",
                primary_max_refresh_hz
            )
        } else {
            format!(
                "检测到疑似旧虚拟显卡驱动：{}，可能与 Sunshine 原生 dd_* 切屏冲突。",
                virtual_displays.join(", ")
            )
        },
        remediation: if virtual_displays.is_empty() {
            None
        } else {
            Some("建议在设备管理器中禁用闲置第三方虚拟屏驱动，改用 Sunshine 原生 dd_* 自动切屏。".into())
        },
    });

    // 3. Proxy / Clash TUN & Fake-IP hijack check
    items.push(PreflightItem {
        id: "proxy_tun".into(),
        title: "代理软件 TUN / Fake-IP 避让体检".into(),
        severity: if proxy.fake_ip_hijack_detected {
            CheckSeverity::Fail
        } else if proxy.tun_route_hijack_detected || !proxy.proxy_process_detected.is_empty() {
            CheckSeverity::Warn
        } else {
            CheckSeverity::Pass
        },
        summary: if proxy.fake_ip_hijack_detected {
            format!(
                "检测到 tailscale.com 被 Fake-IP ({}) 劫持！",
                proxy.tailscale_dns_ip.as_deref().unwrap_or("198.18.x.x")
            )
        } else if proxy.tun_route_hijack_detected {
            format!(
                "检测到代理 TUN 虚拟网卡 ({}) 正在接管默认路由，会劫持远程桌面直连流量导致卡顿！",
                proxy.tun_interface_ip.as_deref().unwrap_or("198.18.x.x")
            )
        } else if !proxy.proxy_process_detected.is_empty() {
            format!(
                "运行中的代理进程：{}（当前未接管 TUN 默认路由）",
                proxy.proxy_process_detected.join(", ")
            )
        } else {
            "未检测到 Clash/Mihomo TUN 冲突或 Fake-IP 劫持".into()
        },
        detail: if proxy.tun_route_hijack_detected {
            "代理 TUN 模式会把 Tailscale 加密 UDP 视频流绕进用户态代理转发，极易造成鼠标发粘、延迟飙升和掉帧。建议关闭代理 TUN（仅保留系统代理）或在代理规则中为 tailscaled.exe 放行 DIRECT。".into()
        } else {
            "开启 TUN 模式时必须将 tailscaled.exe / sunshine.exe 设为 DIRECT，排除 100.64.0.0/10 路由，并将 +.tailscale.com 加入 fake-ip-filter。".into()
        },
        remediation: if proxy.fake_ip_hijack_detected || proxy.tun_route_hijack_detected {
            Some("建议在代理软件中关闭 TUN 模式（改用系统代理），或在「高级诊断」页一键复制代理避让规则。".into())
        } else if !proxy.proxy_process_detected.is_empty() {
            Some("如后续开启代理 TUN 模式，请在「高级诊断」页一键复制推荐代理避让规则。".into())
        } else {
            None
        },
    });

    // 4. Sunshine service & config path check
    items.push(PreflightItem {
        id: "sunshine_service".into(),
        title: "Sunshine 服务与真实配置路径".into(),
        severity: if sunshine.installed && sunshine.all_required_ports_open {
            CheckSeverity::Pass
        } else if sunshine.installed {
            CheckSeverity::Warn
        } else {
            CheckSeverity::Fail
        },
        summary: if !sunshine.installed {
            "未安装 SunshineService".into()
        } else if sunshine.all_required_ports_open {
            "运行正常，47984/47989/47990/48010 全端口就绪".into()
        } else {
            format!(
                "已安装（已就绪端口: {:?}），重启后编码器探测需约 15-25 秒",
                sunshine.ports_open
            )
        },
        detail: if !sunshine.installed {
            "尚未安装本机被控引擎（SunshineService），开启后可被其他设备远程控制。".into()
        } else {
            format!(
                "真实配置路径：{}",
                sunshine
                    .real_config_path
                    .as_deref()
                    .unwrap_or(r"C:\Program Files\Sunshine\config\sunshine.conf")
            )
        },
        remediation: if !sunshine.installed {
            Some("点击右侧「一键安装并开启」，将自动离线安装内置 Sunshine 并完成高画质配置与免密授权。".into())
        } else {
            None
        },
    });

    // 5. Tailscale BYON mesh check
    items.push(PreflightItem {
        id: "tailscale_mesh".into(),
        title: "Tailscale BYON 组网状态".into(),
        severity: if tailscale.installed && tailscale.backend_state == "Running" {
            CheckSeverity::Pass
        } else if tailscale.installed {
            CheckSeverity::Warn
        } else {
            CheckSeverity::Fail
        },
        summary: if !tailscale.installed {
            "未安装 Tailscale".into()
        } else if let Some(ip) = &tailscale.self_ipv4 {
            format!("已在线（{}，{} 台对端设备）", ip, tailscale.peers.len())
        } else {
            format!("状态：{}", tailscale.backend_state)
        },
        detail: if let Some(exp) = &tailscale.key_expiry {
            format!("注意：当前设备 Key 过期时间为 {exp}，建议在控制台开启 Disable key expiry。")
        } else {
            "支持免费个人版 100 台设备 P2P 直连，零中继服务器费用。".into()
        },
        remediation: if !tailscale.installed || tailscale.backend_state != "Running" {
            Some("安装 Tailscale 1.104.7 并使用自有账号或 AuthKey 入网。".into())
        } else {
            None
        },
    });

    // 6. Emergency RDP scoped firewall check
    items.push(PreflightItem {
        id: "rdp_fallback".into(),
        title: "应急 RDP 兜底通道（仅限 100.64.0.0/10）".into(),
        severity: if rdp.port_3389_listening && rdp.scoped_firewall_rule_present {
            CheckSeverity::Pass
        } else {
            CheckSeverity::Warn
        },
        summary: if rdp.port_3389_listening {
            "3389 端口监听中".into()
        } else if rdp.enabled_in_registry {
            "注册表已开启 RDP，但 3389 未监听（重启一次生效）".into()
        } else {
            "未开启（可选兜底功能）".into()
        },
        detail: "启用应急 RDP 时，FineDesk 强制将防火墙入站规则锁定为 RemoteAddress=100.64.0.0/10，绝不暴露公网或局域网。".into(),
        remediation: if rdp.reboot_hint_needed {
            Some("Windows TermService 受系统保护，请重启电脑一次让 3389 监听生效。".into())
        } else {
            None
        },
    });

    let ready_for_host_mode = items.iter().all(|i| i.severity != CheckSeverity::Fail);

    PreflightReport {
        generated_at: chrono::Utc::now().to_rfc3339(),
        items,
        profile,
        recommended_client_fps: primary_max_refresh_hz.min(120),
        recommended_codec: "HEVC (YUV 4:4:4)".into(),
        ready_for_host_mode,
    }
}
