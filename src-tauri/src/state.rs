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
            host_name: "Office Host (Preview)".into(),
            host_ip: "100.64.0.10".into(),
            connection_kind: "direct_p2p".into(),
            latency_ms: Some(12),
            resolution_label: "1920x1080".into(),
            fps: 120,
            bitrate_mbps: 60,
            is_preview_mode: true,
        }
    }
}

pub struct AppState {
    pub active_session: Mutex<Option<ActiveOverlaySession>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            active_session: Mutex::new(None),
        }
    }
}
