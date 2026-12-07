use crate::model::{DeviceCard, GpuAdapterInfo, StreamLaunchConfig, VideoCodec, WindowMode};

/// Negotiate stream launch parameters strictly enforcing PROJECT_SEED.md rules:
/// 1. 1:1 pixel alignment: default BorderlessFullscreen (windowmode=1) + gameopts=true.
/// 2. Refresh rate ceiling guard: clamp requested FPS to host display max Hz to avoid Error 1610.
/// 3. Codec matrix safety: never send AV1 to GPUs without hardware AV1 decode (e.g. RTX 2070 Turing);
///    lock to HEVC + YUV 4:4:4 + ForceHardware for razor-sharp office text.
pub fn negotiate_stream_config(
    card: &DeviceCard,
    client_gpus: &[GpuAdapterInfo],
    client_native_resolution: Option<(u32, u32)>,
    client_refresh_hz: Option<u32>,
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

    // 4. Bitrate sanity clamp (10 Mbps ~ 150 Mbps, office 1080p@120Hz sweet spot 50-80 Mbps)
    let bitrate_kbps = card.bitrate_kbps.clamp(10_000, 150_000);

    let window_mode = if card.prefer_windowed {
        notes.push(
            "当前以窗口模式启动，可自由拖拽缩放窗口；串流中按 Ctrl+Alt+Shift+X 或点击顶边条可随时切换全屏。"
                .to_string(),
        );
        WindowMode::Windowed
    } else {
        WindowMode::BorderlessFullscreen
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
        frame_pacing: true,
        adjustments_notes: notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::GpuVendor;

    #[test]
    fn clamps_144hz_client_to_120hz_host_and_blocks_av1_on_rtx_2070() {
        let card = DeviceCard {
            id: "dev-1".into(),
            name: "Office Desktop".into(),
            tailscale_ip: "100.64.1.10".into(),
            app_name: "Desktop".into(),
            host_max_refresh_hz: 120,
            preferred_width: 1920,
            preferred_height: 1080,
            target_fps: 144,
            bitrate_kbps: 60_000,
            yuv444: true,
            rdp_fallback_enabled: true,
            prefer_windowed: false,
            mac_address: None,
            lan_ip: None,
            subnet_mask: None,
            wol_broadcast_ip: None,
            wol_port: None,
            wol_relay_enabled: false,
            wol_channel_id: None,
        };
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
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("防爆钳制") && n.contains("120Hz")));
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("AV1")));
    }

    #[test]
    fn respects_windowed_mode_preference_and_keeps_fullscreen_syskey_guard() {
        let card = DeviceCard {
            id: "dev-win".into(),
            name: "Office Desktop".into(),
            tailscale_ip: "192.168.10.50".into(),
            app_name: "Desktop".into(),
            host_max_refresh_hz: 120,
            preferred_width: 1920,
            preferred_height: 1080,
            target_fps: 120,
            bitrate_kbps: 60_000,
            yuv444: true,
            rdp_fallback_enabled: true,
            prefer_windowed: true,
            mac_address: None,
            lan_ip: None,
            subnet_mask: None,
            wol_broadcast_ip: None,
            wol_port: None,
            wol_relay_enabled: false,
            wol_channel_id: None,
        };
        let cfg = negotiate_stream_config(&card, &[], Some((2560, 1440)), Some(120));
        assert_eq!(cfg.window_mode, WindowMode::Windowed);
        assert_eq!(cfg.window_mode.moonlight_cli_arg(), "windowed");
        assert!(cfg.capture_sys_keys_fullscreen);
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("窗口模式")));
    }

    #[test]
    fn clamps_120hz_host_to_60hz_client_laptop_screen() {
        let card = DeviceCard {
            id: "dev-3".into(),
            name: "Office 120Hz Host".into(),
            tailscale_ip: "100.64.1.12".into(),
            app_name: "Desktop".into(),
            host_max_refresh_hz: 120,
            preferred_width: 2560,
            preferred_height: 1440,
            target_fps: 120,
            bitrate_kbps: 60_000,
            yuv444: true,
            rdp_fallback_enabled: false,
            prefer_windowed: false,
            mac_address: None,
            lan_ip: None,
            subnet_mask: None,
            wol_broadcast_ip: None,
            wol_port: None,
            wol_relay_enabled: false,
            wol_channel_id: None,
        };
        let cfg = negotiate_stream_config(&card, &[], Some((1920, 1080)), Some(60));
        assert_eq!(cfg.fps, 60);
        assert_eq!(cfg.width, 1920);
        assert_eq!(cfg.height, 1080);
        assert!(cfg.adjustments_notes.iter().any(|n| n.contains("60Hz")));
    }
}
