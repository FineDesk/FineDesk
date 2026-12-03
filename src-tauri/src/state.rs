use std::fs;
use std::path::PathBuf;
use std::process::Child;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use finedesk_core::engines::pairing_bridge::{HostPairingConfig, PairingBridgeState};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveOverlaySession {
    pub host_name: String,
    pub host_ip: String,
    pub connection_kind: String,
    pub latency_ms: Option<u32>,
    pub resolution_label: String,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub is_preview_mode: bool,
}

impl Default for ActiveOverlaySession {
    fn default() -> Self {
        Self {
            host_name: "预览会话".into(),
            host_ip: "100.64.0.10".into(),
            connection_kind: "direct_p2p".into(),
            latency_ms: Some(11),
            resolution_label: "1920x1080".into(),
            fps: 120,
            bitrate_mbps: 60,
            is_preview_mode: true,
        }
    }
}

pub struct ManagedStreamProcess {
    pub child: Child,
    pub pid: u32,
    pub host_name: String,
    pub host_ip: String,
    pub runtime_dir: PathBuf,
}

pub fn host_pairing_config_path() -> PathBuf {
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("finedesk-data").join("host-pairing.json")
}

pub fn load_or_init_host_pairing_config() -> HostPairingConfig {
    let path = host_pairing_config_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<HostPairingConfig>(&raw) {
            return cfg;
        }
    }
    let fresh = HostPairingConfig::default();
    let _ = save_host_pairing_config(&fresh);
    fresh
}

pub fn save_host_pairing_config(cfg: &HostPairingConfig) -> Result<(), String> {
    let path = host_pairing_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化配对配置失败: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("保存配对配置失败: {e}"))
}

pub struct AppState {
    pub active_session: Mutex<Option<ActiveOverlaySession>>,
    pub managed_stream: Mutex<Option<ManagedStreamProcess>>,
    pub pairing_bridge: Arc<PairingBridgeState>,
    pub bridge_listen_ip: Mutex<Option<String>>,
}

impl AppState {
    pub fn new() -> Self {
        let host_name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "FineDesk-Host".to_string());
        let cfg = load_or_init_host_pairing_config();
        Self {
            active_session: Mutex::new(None),
            managed_stream: Mutex::new(None),
            pairing_bridge: Arc::new(PairingBridgeState::new(host_name, cfg)),
            bridge_listen_ip: Mutex::new(None),
        }
    }
}
