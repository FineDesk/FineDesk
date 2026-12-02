use std::path::PathBuf;
use std::process::Child;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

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

pub struct AppState {
    pub active_session: Mutex<Option<ActiveOverlaySession>>,
    pub managed_stream: Mutex<Option<ManagedStreamProcess>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            active_session: Mutex::new(None),
            managed_stream: Mutex::new(None),
        }
    }
}
