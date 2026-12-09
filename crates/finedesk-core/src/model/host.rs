use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Intel,
    Amd,
    MicrosoftBasic,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_vram_mb: u64,
    pub supports_nvenc: bool,
    pub supports_hevc_444_decode: bool,
    pub supports_av1_decode: bool,
    pub capability_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayModeInfo {
    pub device_name: String,
    pub friendly_name: String,
    pub is_primary: bool,
    pub current_width: u32,
    pub current_height: u32,
    pub current_refresh_hz: u32,
    pub max_refresh_hz: u32,
    pub max_refresh_at_1080p_hz: Option<u32>,
    pub suspected_virtual_display: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SunshineServiceStatus {
    pub installed: bool,
    pub service_running: bool,
    pub service_binary_path: Option<String>,
    pub real_config_path: Option<String>,
    pub config_exists: bool,
    pub ports_open: Vec<u16>,
    pub all_required_ports_open: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyAuditStatus {
    pub proxy_process_detected: Vec<String>,
    pub tailscale_dns_ip: Option<String>,
    pub fake_ip_hijack_detected: bool,
    /// True when a proxy TUN adapter (`198.18.0.0/15`, or `172.18-19.0.0/16` while a proxy runs)
    /// owns an active default IPv4 route (`0.0.0.0/0` or `0.0.0.0/1`), capturing Tailscale's
    /// outer WAN UDP packets and causing sticky mouse / high latency.
    #[serde(default)]
    pub tun_route_hijack_detected: bool,
    #[serde(default)]
    pub tun_interface_ip: Option<String>,
    pub recommended_rules_snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RdpAuditStatus {
    pub enabled_in_registry: bool,
    pub port_3389_listening: bool,
    pub scoped_firewall_rule_present: bool,
    pub reboot_hint_needed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscalePeerSummary {
    pub host_name: String,
    pub dns_name: String,
    pub ipv4: Option<String>,
    pub online: bool,
    pub connection_kind: String, // "direct_p2p" | "derp_relay" | "offline" | "unknown"
    pub relay_code: Option<String>,
    pub key_expiry: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscaleStatus {
    pub installed: bool,
    pub backend_state: String,
    pub self_ipv4: Option<String>,
    pub self_hostname: Option<String>,
    pub key_expiry: Option<String>,
    pub peers: Vec<TailscalePeerSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostHardwareProfile {
    pub os_arch: String,
    pub hostname: String,
    pub gpus: Vec<GpuAdapterInfo>,
    pub displays: Vec<DisplayModeInfo>,
    pub primary_max_refresh_hz: u32,
    pub sunshine: SunshineServiceStatus,
    pub proxy: ProxyAuditStatus,
    pub rdp: RdpAuditStatus,
    pub tailscale: TailscaleStatus,
}
