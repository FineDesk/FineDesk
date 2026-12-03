use std::fs;
use std::path::PathBuf;
use std::process::Child;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use finedesk_core::engines::file_transfer::IncomingFileReceived;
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
    pub video_codec_label: String,
    pub pixel_aligned: bool,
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
            video_codec_label: "HEVC 4:4:4".into(),
            pixel_aligned: true,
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
        if let Ok(mut cfg) = serde_json::from_str::<HostPairingConfig>(&raw) {
            let mut needs_resave = false;
            if let Some(stored_pwd) = cfg.sunshine_password.clone() {
                if !stored_pwd.is_empty() {
                    match finedesk_core::platform::decrypt_local_secret(&stored_pwd) {
                        Ok((plain, was_encrypted)) => {
                            cfg.sunshine_password = Some(plain);
                            if !was_encrypted {
                                // Transparently upgrade legacy M1 plaintext password to Windows DPAPI
                                needs_resave = true;
                            }
                        }
                        Err(_) => {
                            // E.g. copied from another PC/user account -> clear safely so host re-binds
                            cfg.sunshine_username = None;
                            cfg.sunshine_password = None;
                            needs_resave = true;
                        }
                    }
                }
            }
            if needs_resave {
                let _ = save_host_pairing_config(&cfg);
            }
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
    let mut disk_cfg = cfg.clone();
    if let Some(plain) = disk_cfg.sunshine_password.as_deref() {
        if !plain.is_empty() && !finedesk_core::platform::is_encrypted_local_secret(plain) {
            disk_cfg.sunshine_password =
                Some(finedesk_core::platform::encrypt_local_secret(plain)?);
        }
    }
    let json =
        serde_json::to_string_pretty(&disk_cfg).map_err(|e| format!("序列化配对配置失败: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("保存配对配置失败: {e}"))
}

pub fn is_host_credentials_encrypted_on_disk() -> bool {
    let path = host_pairing_config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return false;
    };
    let Ok(cfg) = serde_json::from_str::<HostPairingConfig>(&raw) else {
        return false;
    };
    cfg.sunshine_password
        .as_deref()
        .is_some_and(finedesk_core::platform::is_encrypted_local_secret)
}

pub struct AppState {
    pub active_session: Mutex<Option<ActiveOverlaySession>>,
    pub managed_stream: Mutex<Option<ManagedStreamProcess>>,
    pub pairing_bridge: Arc<PairingBridgeState>,
    pub bridge_listen_ip: Mutex<Option<String>>,
    pub recent_received_files: Mutex<Vec<IncomingFileReceived>>,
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
            recent_received_files: Mutex::new(Vec::new()),
        }
    }
}
