use serde::{Deserialize, Serialize};

use crate::model::HostHardwareProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckSeverity {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightItem {
    pub id: String,
    pub title: String,
    pub severity: CheckSeverity,
    pub summary: String,
    pub detail: String,
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightReport {
    pub generated_at: String,
    pub items: Vec<PreflightItem>,
    pub profile: HostHardwareProfile,
    pub recommended_client_fps: u32,
    pub recommended_codec: String,
    pub ready_for_host_mode: bool,
}
