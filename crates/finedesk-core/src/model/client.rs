use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    pub fn moonlight_ini_code(self) -> u8 {
        match self {
            Self::H264 => 1,
            Self::Hevc => 2,
            Self::Av1 => 3,
        }
    }

    pub fn moonlight_cli_arg(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    Fullscreen,
    BorderlessFullscreen,
    Windowed,
}

impl WindowMode {
    pub fn moonlight_ini_code(self) -> u8 {
        match self {
            Self::Fullscreen => 0,
            Self::BorderlessFullscreen => 1,
            Self::Windowed => 2,
        }
    }

    pub fn moonlight_cli_arg(self) -> &'static str {
        match self {
            Self::Fullscreen => "fullscreen",
            Self::BorderlessFullscreen => "borderless",
            Self::Windowed => "windowed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCard {
    pub id: String,
    pub name: String,
    pub tailscale_ip: String,
    pub app_name: String,
    pub host_max_refresh_hz: u32,
    pub preferred_width: u32,
    pub preferred_height: u32,
    pub target_fps: u32,
    pub bitrate_kbps: u32,
    pub yuv444: bool,
    pub rdp_fallback_enabled: bool,
    #[serde(default)]
    pub prefer_windowed: bool,
    #[serde(default)]
    pub mac_address: Option<String>,
    #[serde(default)]
    pub lan_ip: Option<String>,
    #[serde(default)]
    pub subnet_mask: Option<String>,
    #[serde(default)]
    pub wol_broadcast_ip: Option<String>,
    #[serde(default)]
    pub wol_port: Option<u16>,
    #[serde(default)]
    pub wol_relay_enabled: bool,
    #[serde(default)]
    pub wol_channel_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamLaunchConfig {
    pub host: String,
    pub app: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub video_codec: VideoCodec,
    pub yuv444: bool,
    pub force_hardware_decode: bool,
    pub window_mode: WindowMode,
    pub game_opts: bool,
    pub absolute_mouse: bool,
    pub capture_sys_keys_fullscreen: bool,
    pub vsync: bool,
    pub frame_pacing: bool,
    /// Optional UDP video payload packet size override passed via `--packet-size <bytes>`.
    /// Tailscale WireGuard tunnels have a 1280-byte MTU, so locking to `1024` avoids 100% IP
    /// fragmentation of Moonlight's default 1392-byte packets and prevents ghosting/flicker on loss.
    #[serde(default)]
    pub packet_size: Option<u32>,
    pub adjustments_notes: Vec<String>,
}
