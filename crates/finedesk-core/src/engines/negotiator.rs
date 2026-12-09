use crate::model::{DeviceCard, GpuAdapterInfo, StreamLaunchConfig, VideoCodec, WindowMode};

/// User-selected quality tier inferred from a `DeviceCard` (backward-compatible with stored JSON).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityTier {
    /// Low-bandwidth / hotspot mode (`!yuv444 || bitrate <= 25 Mbps`).
    Smooth,
    /// Smart default office mode (`yuv444 && 25 < bitrate < 75 Mbps`).
    Office,
    /// Explicit maximum fidelity mode (`yuv444 && bitrate >= 75 Mbps`).
    Ultra,
}

/// Effective network transport class used to scale bitrate without saturating WAN upload links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkTransportClass {
    /// Same-LAN direct path: RFC1918 private IPv4 / loopback, or Tailscale P2P with RTT <= 3ms.
    LanHighSpeed,
    /// Cross-internet path: WAN P2P (>3ms), DERP relay, or unknown remote address.
    WanCrossNetwork,
}

/// Resolution bucket based on total pixel count so standard 16:9, 16:10, and ultrawide displays match cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionBucket {
    /// <= 2.5M pixels (e.g. 1920x1080, 1920x1200)
    Fhd1080p,
    /// <= 5.0M pixels (e.g. 2560x1440, 2560x1600, 3440x1440)
    Qhd2k,
    /// > 5.0M pixels (e.g. 3840x2160, 3840x1600)
    Uhd4k,
}

pub fn infer_quality_tier(card: &DeviceCard) -> QualityTier {
    if !card.yuv444 || card.bitrate_kbps <= 25_000 {
        QualityTier::Smooth
    } else if card.bitrate_kbps >= 75_000 {
        QualityTier::Ultra
    } else {
        QualityTier::Office
    }
}

pub fn classify_resolution_bucket(width: u32, height: u32) -> ResolutionBucket {
    let pixels = (width as u64).saturating_mul(height as u64);
    if pixels <= 2_500_000 {
        ResolutionBucket::Fhd1080p
    } else if pixels <= 5_000_000 {
        ResolutionBucket::Qhd2k
    } else {
        ResolutionBucket::Uhd4k
    }
}

pub fn resolution_bucket_label(bucket: ResolutionBucket) -> &'static str {
    match bucket {
        ResolutionBucket::Fhd1080p => "1080P",
        ResolutionBucket::Qhd2k => "2K",
        ResolutionBucket::Uhd4k => "4K",
    }
}

pub const TAILSCALE_SAFE_PACKET_SIZE_BYTES: u32 = 1024;

/// Returns true if `host_ip` lies inside Tailscale's CGNAT WireGuard range (`100.64.0.0/10`),
/// where the tunnel interface MTU is 1280 bytes even on same-LAN P2P paths.
pub fn is_tailscale_cgnat_ip(host_ip: &str) -> bool {
    host_ip
        .trim()
        .parse::<std::net::Ipv4Addr>()
        .ok()
        .is_some_and(|ip| {
            let o = ip.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        })
}

/// Classify whether a target IP + optional live ping result represents a high-speed LAN path.
/// - Any RFC1918 private IPv4 (`10/8`, `172.16/12`, `192.168/16`) or loopback -> `LanHighSpeed`
/// - `connection_kind == "lan_direct"` -> `LanHighSpeed`
/// - `connection_kind == "direct_p2p"` with measured RTT <= 3ms -> `LanHighSpeed` (same-LAN Tailscale P2P)
/// - Everything else -> `WanCrossNetwork`
pub fn classify_network_transport(
    host_ip: &str,
    connection_kind: Option<&str>,
    latency_ms: Option<u32>,
) -> NetworkTransportClass {
    let trimmed = host_ip.trim();
    if let Ok(ip) = trimmed.parse::<std::net::Ipv4Addr>() {
        let o = ip.octets();
        if ip.is_loopback()
            || o[0] == 10
            || (o[0] == 172 && (16..=31).contains(&o[1]))
            || (o[0] == 192 && o[1] == 168)
        {
            return NetworkTransportClass::LanHighSpeed;
        }
    }
    match connection_kind.map(str::trim) {
        Some("lan_direct") => NetworkTransportClass::LanHighSpeed,
        Some("direct_p2p") if latency_ms.is_some_and(|ms| ms <= 3) => {
            NetworkTransportClass::LanHighSpeed
        }
        _ => NetworkTransportClass::WanCrossNetwork,
    }
}

/// 2D adaptive bitrate matrix (`NetworkTransportClass x ResolutionBucket x QualityTier`):
/// - LAN high-speed: automatically upgrades default `Office` & `Ultra` to full Ultra bitrate by resolution
///   (`1080p -> 60M`, `2K -> 90M`, `4K -> 120M`), while still respecting explicit `Smooth` (`18M`).
/// - Cross-internet WAN: protects home/office upload bandwidth from saturating on 2K/4K displays
///   (`Smooth: 15-18M`, `Office: 25M/35M/40M`, explicit `Ultra: 45M/60M/80M`).
pub fn compute_adaptive_bitrate_kbps(
    tier: QualityTier,
    network: NetworkTransportClass,
    width: u32,
    height: u32,
) -> u32 {
    let bucket = classify_resolution_bucket(width, height);
    match network {
        NetworkTransportClass::LanHighSpeed => match tier {
            QualityTier::Smooth => 18_000,
            QualityTier::Office | QualityTier::Ultra => match bucket {
                ResolutionBucket::Fhd1080p => 60_000,
                ResolutionBucket::Qhd2k => 90_000,
                ResolutionBucket::Uhd4k => 120_000,
            },
        },
        NetworkTransportClass::WanCrossNetwork => match tier {
            QualityTier::Smooth => match bucket {
                ResolutionBucket::Fhd1080p => 15_000,
                ResolutionBucket::Qhd2k | ResolutionBucket::Uhd4k => 18_000,
            },
            QualityTier::Office => match bucket {
                ResolutionBucket::Fhd1080p => 25_000,
                ResolutionBucket::Qhd2k => 35_000,
                ResolutionBucket::Uhd4k => 40_000,
            },
            QualityTier::Ultra => match bucket {
                ResolutionBucket::Fhd1080p => 45_000,
                ResolutionBucket::Qhd2k => 60_000,
                ResolutionBucket::Uhd4k => 80_000,
            },
        },
    }
}

/// Negotiate stream launch parameters strictly enforcing PROJECT_SEED.md rules:
/// 1. 1:1 pixel alignment: default BorderlessFullscreen (windowmode=1) + gameopts=true.
/// 2. Refresh rate ceiling guard: clamp requested FPS to host display max Hz to avoid Error 1610.
/// 3. Codec matrix safety: never send AV1 to GPUs without hardware AV1 decode (e.g. RTX 2070 Turing);
///    lock to HEVC + YUV 4:4:4 + ForceHardware for razor-sharp office text.
/// 4. 2D dynamic bitrate adaptation (`NetworkTransportClass x ResolutionBucket`).
pub fn negotiate_stream_config(
    card: &DeviceCard,
    client_gpus: &[GpuAdapterInfo],
    client_native_resolution: Option<(u32, u32)>,
    client_refresh_hz: Option<u32>,
) -> StreamLaunchConfig {
    let inferred_network = classify_network_transport(&card.tailscale_ip, None, None);
    negotiate_stream_config_with_network(
        card,
        client_gpus,
        client_native_resolution,
        client_refresh_hz,
        inferred_network,
    )
}

pub fn negotiate_stream_config_with_network(
    card: &DeviceCard,
    client_gpus: &[GpuAdapterInfo],
    client_native_resolution: Option<(u32, u32)>,
    client_refresh_hz: Option<u32>,
    network_class: NetworkTransportClass,
) -> StreamLaunchConfig {
    let mut notes = Vec::new();

    // 1. Resolution: prefer client's native resolution if provided and valid, else card preference
    let (width, height) = match client_native_resolution {
        Some((w, h)) if w >= 1280 && h >= 720 => {
            if w != card.preferred_width || h != card.preferred_height {
                notes.push(format!(
                    "已按主控端原生分辨率 {w}x{h} 对齐 1:1 像素，避免非整数缩放发虚。"
                ));
            }
            (w, h)
        }
        _ => (card.preferred_width.max(1280), card.preferred_height.max(720)),
    };

    // 2. Bidirectional refresh rate guard: clamp to min(host_max_hz, client_screen_hz)
    //    - Never exceed host display max Hz (prevents Sunshine Error 1610)
    //    - Never exceed client screen actual Hz (saves ~50% WAN upload bandwidth on 60Hz laptops)
    let host_cap = if card.host_max_refresh_hz >= 30 {
        card.host_max_refresh_hz
    } else {
        60
    };
    let client_cap = client_refresh_hz.filter(|&hz| hz >= 30);
    let requested_fps = card.target_fps.max(30);
    let mut fps = requested_fps;
    if fps > host_cap {
        notes.push(format!(
            "防爆钳制：请求帧率 {fps}Hz 超出被控端显示器上限 {host_cap}Hz，已自动降档至 {host_cap}Hz（规避切屏失败）。"
        ));
        fps = host_cap;
    }
    if let Some(c_hz) = client_cap {
        if fps > c_hz {
            notes.push(format!(
                "主控屏自适应：本机屏幕当前刷新率为 {c_hz}Hz，已自动对齐至 {c_hz}Hz 以节省跨网带宽。"
            ));
            fps = c_hz;
        }
    }

    // 3. Codec selection: default HEVC + YUV 4:4:4 + ForceHardware; never allow AV1 on non-AV1 GPUs
    let has_hevc_444_hw = client_gpus.iter().any(|g| g.supports_hevc_444_decode);
    let has_av1_hw = client_gpus.iter().any(|g| g.supports_av1_decode);
    let yuv444 = card.yuv444 && (has_hevc_444_hw || client_gpus.is_empty());

    let video_codec = VideoCodec::Hevc;
    if !has_av1_hw && !client_gpus.is_empty() {
        notes.push(
            "主控端显卡不支持 AV1 硬解，已锁定 HEVC + 强制硬解（禁止误开 AV1 退回软解）。"
                .to_string(),
        );
    }
    if card.yuv444 && !yuv444 {
        notes.push(
            "未检测到明确支持 HEVC 4:4:4 硬解的主控端显卡，已回退标准 4:2:0 避免解码卡顿。"
                .to_string(),
        );
    }

    // 4. 2D adaptive bitrate matching (NetworkTransportClass x ResolutionBucket x QualityTier)
    let tier = infer_quality_tier(card);
    let bucket = classify_resolution_bucket(width, height);
    let bucket_label = resolution_bucket_label(bucket);
    let adaptive_kbps = compute_adaptive_bitrate_kbps(tier, network_class, width, height);
    let bitrate_kbps = adaptive_kbps.clamp(10_000, 150_000);
    let bitrate_mbps = bitrate_kbps / 1000;
    match network_class {
        NetworkTransportClass::LanHighSpeed => {
            if tier == QualityTier::Smooth {
                notes.push(format!(
                    "局域网省流模式（{bucket_label}）：按所选流畅档位锁定 {bitrate_mbps} Mbps。"
                ));
            } else {
                notes.push(format!(
                    "局域网极速直连（{bucket_label}）：已自动匹配极致画质码率 {bitrate_mbps} Mbps。"
                ));
            }
        }
        NetworkTransportClass::WanCrossNetwork => {
            let tier_label = match tier {
                QualityTier::Smooth => "跨网流畅",
                QualityTier::Office => "跨网超清",
                QualityTier::Ultra => "跨网极致",
            };
            notes.push(format!(
                "{tier_label}自适应（{bucket_label}）：按跨网上传安全上限动态匹配 {bitrate_mbps} Mbps，避免高分屏撑爆宽带上行。"
            ));
        }
    }

    let window_mode = if card.prefer_windowed {
        notes.push(
            "当前以窗口模式启动，可自由拖拽缩放窗口；串流中按 Ctrl+Alt+Shift+X 或点击顶边条可随时切换全屏。"
                .to_string(),
        );
        WindowMode::Windowed
    } else {
        WindowMode::BorderlessFullscreen
    };

    // Tailscale's Wintun interface uses a 1280B MTU even on same-LAN 100.x.x.x P2P links.
    // Moonlight's default 1392B UDP payload fragments every video packet into 2 IP fragments;
    // pinning to 1024B eliminates fragmentation and drastically cuts loss-induced text ghosting.
    let uses_tailscale_or_wan = network_class == NetworkTransportClass::WanCrossNetwork
        || is_tailscale_cgnat_ip(&card.tailscale_ip);
    let packet_size = if uses_tailscale_or_wan {
        notes.push(format!(
            "已启用跨网抗分片小包（{}B）与低延迟直出，降低波动时的鼠标发粘与文字重影。",
            TAILSCALE_SAFE_PACKET_SIZE_BYTES
        ));
        Some(TAILSCALE_SAFE_PACKET_SIZE_BYTES)
    } else {
        None
    };

    StreamLaunchConfig {
        host: card.tailscale_ip.trim().to_string(),
        app: if card.app_name.trim().is_empty() {
            "Desktop".to_string()
        } else {
            card.app_name.trim().to_string()
        },
        width,
        height,
        fps,
        bitrate_kbps,
        video_codec,
        yuv444,
        force_hardware_decode: true,
        window_mode,
        game_opts: true,
        absolute_mouse: true,
        capture_sys_keys_fullscreen: true,
        vsync: true,
        // Disable Moonlight's frame-pacing queue for desktop office usage so transient 20-40ms
        // WAN jitter never stretches into multi-second syrupy/sticky mouse lag.
        frame_pacing: false,
        packet_size,
        adjustments_notes: notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::GpuVendor;

    fn sample_card(ip: &str, bitrate_kbps: u32, yuv444: bool) -> DeviceCard {
        DeviceCard {
            id: "dev-sample".into(),
            name: "Office Desktop".into(),
            tailscale_ip: ip.into(),
            app_name: "Desktop".into(),
            host_max_refresh_hz: 120,
            preferred_width: 1920,
            preferred_height: 1080,
            target_fps: 120,
            bitrate_kbps,
            yuv444,
            rdp_fallback_enabled: true,
            prefer_windowed: false,
            mac_address: None,
            lan_ip: None,
            subnet_mask: None,
            wol_broadcast_ip: None,
            wol_port: None,
            wol_relay_enabled: false,
            wol_channel_id: None,
        }
    }

    #[test]
    fn clamps_144hz_client_to_120hz_host_and_blocks_av1_on_rtx_2070() {
        let mut card = sample_card("100.64.1.10", 60_000, true);
        card.id = "dev-1".into();
        card.target_fps = 144;
        let rtx2070 = GpuAdapterInfo {
            name: "NVIDIA GeForce RTX 2070".into(),
            vendor: GpuVendor::Nvidia,
            vendor_id: 0x10DE,
            device_id: 0x1F02,
            dedicated_vram_mb: 8192,
            supports_nvenc: true,
            supports_hevc_444_decode: true,
            supports_av1_decode: false,
            capability_note: "Turing: HEVC 4:4:4 HW decode, no AV1 HW decode".into(),
        };

        let cfg = negotiate_stream_config(&card, &[rtx2070], Some((1920, 1080)), Some(144));
        assert_eq!(cfg.fps, 120);
        assert_eq!(cfg.video_codec, VideoCodec::Hevc);
        assert!(cfg.yuv444);
        assert!(cfg.force_hardware_decode);
        assert!(cfg.game_opts);
        assert_eq!(cfg.window_mode, WindowMode::BorderlessFullscreen);
        assert_eq!(cfg.bitrate_kbps, 25_000);
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("防爆钳制") && n.contains("120Hz")));
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("AV1")));
    }

    #[test]
    fn respects_windowed_mode_preference_and_keeps_fullscreen_syskey_guard() {
        let mut card = sample_card("192.168.10.50", 35_000, true);
        card.id = "dev-win".into();
        card.prefer_windowed = true;
        let cfg = negotiate_stream_config(&card, &[], Some((2560, 1440)), Some(120));
        assert_eq!(cfg.window_mode, WindowMode::Windowed);
        assert_eq!(cfg.window_mode.moonlight_cli_arg(), "windowed");
        assert!(cfg.capture_sys_keys_fullscreen);
        assert_eq!(cfg.bitrate_kbps, 90_000);
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("窗口模式")));
    }

    #[test]
    fn clamps_120hz_host_to_60hz_client_laptop_screen() {
        let mut card = sample_card("100.64.1.12", 35_000, true);
        card.id = "dev-3".into();
        card.name = "Office 120Hz Host".into();
        card.preferred_width = 2560;
        card.preferred_height = 1440;
        card.rdp_fallback_enabled = false;
        let cfg = negotiate_stream_config(&card, &[], Some((1920, 1080)), Some(60));
        assert_eq!(cfg.fps, 60);
        assert_eq!(cfg.width, 1920);
        assert_eq!(cfg.height, 1080);
        assert_eq!(cfg.bitrate_kbps, 25_000);
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("60Hz")));
    }

    #[test]
    fn lan_high_speed_auto_upgrades_default_office_tier_to_ultra_by_resolution() {
        let card = sample_card("192.168.10.21", 35_000, true);
        let cfg_1080p = negotiate_stream_config_with_network(
            &card,
            &[],
            Some((1920, 1080)),
            Some(120),
            NetworkTransportClass::LanHighSpeed,
        );
        let cfg_2k = negotiate_stream_config_with_network(
            &card,
            &[],
            Some((2560, 1440)),
            Some(100),
            NetworkTransportClass::LanHighSpeed,
        );
        let cfg_4k = negotiate_stream_config_with_network(
            &card,
            &[],
            Some((3840, 2160)),
            Some(60),
            NetworkTransportClass::LanHighSpeed,
        );
        assert_eq!(cfg_1080p.bitrate_kbps, 60_000);
        assert_eq!(cfg_2k.bitrate_kbps, 90_000);
        assert_eq!(cfg_4k.bitrate_kbps, 120_000);

        // Smooth tier is still respected on LAN when user explicitly picks it
        let smooth_card = sample_card("192.168.10.21", 15_000, false);
        let cfg_smooth = negotiate_stream_config_with_network(
            &smooth_card,
            &[],
            Some((2560, 1440)),
            Some(60),
            NetworkTransportClass::LanHighSpeed,
        );
        assert_eq!(cfg_smooth.bitrate_kbps, 18_000);
    }

    #[test]
    fn wan_cross_network_protects_upload_bandwidth_on_high_res_displays() {
        let office_card = sample_card("100.64.2.20", 35_000, true);
        let wan_1080p = negotiate_stream_config_with_network(
            &office_card,
            &[],
            Some((1920, 1080)),
            Some(120),
            NetworkTransportClass::WanCrossNetwork,
        );
        let wan_2k = negotiate_stream_config_with_network(
            &office_card,
            &[],
            Some((2560, 1440)),
            Some(100),
            NetworkTransportClass::WanCrossNetwork,
        );
        let wan_4k = negotiate_stream_config_with_network(
            &office_card,
            &[],
            Some((3840, 2160)),
            Some(60),
            NetworkTransportClass::WanCrossNetwork,
        );
        assert_eq!(wan_1080p.bitrate_kbps, 25_000);
        assert_eq!(wan_2k.bitrate_kbps, 35_000);
        assert_eq!(wan_4k.bitrate_kbps, 40_000);

        // Explicit Ultra on WAN is still capped safely below LAN rates
        let ultra_card = sample_card("100.64.2.20", 90_000, true);
        let wan_ultra_2k = negotiate_stream_config_with_network(
            &ultra_card,
            &[],
            Some((2560, 1440)),
            Some(100),
            NetworkTransportClass::WanCrossNetwork,
        );
        let wan_ultra_4k = negotiate_stream_config_with_network(
            &ultra_card,
            &[],
            Some((3840, 2160)),
            Some(60),
            NetworkTransportClass::WanCrossNetwork,
        );
        assert_eq!(wan_ultra_2k.bitrate_kbps, 60_000);
        assert_eq!(wan_ultra_4k.bitrate_kbps, 80_000);
    }

    #[test]
    fn classifies_same_lan_tailscale_low_rtt_as_lan_high_speed() {
        assert_eq!(
            classify_network_transport("192.168.10.21", None, None),
            NetworkTransportClass::LanHighSpeed
        );
        assert_eq!(
            classify_network_transport("100.64.10.16", Some("direct_p2p"), Some(1)),
            NetworkTransportClass::LanHighSpeed
        );
        assert_eq!(
            classify_network_transport("100.64.10.16", Some("direct_p2p"), Some(3)),
            NetworkTransportClass::LanHighSpeed
        );
        assert_eq!(
            classify_network_transport("100.64.10.16", Some("direct_p2p"), Some(18)),
            NetworkTransportClass::WanCrossNetwork
        );
        assert_eq!(
            classify_network_transport("100.64.10.16", Some("derp_relay"), Some(2)),
            NetworkTransportClass::WanCrossNetwork
        );
    }

    #[test]
    fn pins_1024_packet_size_for_tailscale_and_wan_and_disables_frame_pacing() {
        // Direct LAN RFC1918 keeps default MTU (None) while disabling sticky frame-pacing
        let lan_card = sample_card("192.168.10.20", 60_000, true);
        let lan_cfg = negotiate_stream_config_with_network(
            &lan_card,
            &[],
            Some((1920, 1080)),
            Some(120),
            NetworkTransportClass::LanHighSpeed,
        );
        assert_eq!(lan_cfg.packet_size, None);
        assert!(!lan_cfg.frame_pacing);

        // Tailscale IP (even on same-LAN low RTT) still crosses 1280B Wintun MTU -> 1024B
        let ts_lan_card = sample_card("100.64.2.10", 60_000, true);
        let ts_lan_cfg = negotiate_stream_config_with_network(
            &ts_lan_card,
            &[],
            Some((1920, 1080)),
            Some(120),
            NetworkTransportClass::LanHighSpeed,
        );
        assert_eq!(ts_lan_cfg.packet_size, Some(TAILSCALE_SAFE_PACKET_SIZE_BYTES));
        assert!(!ts_lan_cfg.frame_pacing);

        // WAN cross-network also pins 1024B
        let wan_cfg = negotiate_stream_config_with_network(
            &ts_lan_card,
            &[],
            Some((1920, 1080)),
            Some(120),
            NetworkTransportClass::WanCrossNetwork,
        );
        assert_eq!(wan_cfg.packet_size, Some(TAILSCALE_SAFE_PACKET_SIZE_BYTES));
        assert!(!wan_cfg.frame_pacing);
    }
}
