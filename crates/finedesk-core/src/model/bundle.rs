use serde::{Deserialize, Serialize};

use crate::model::{DeviceCard, StreamLaunchConfig};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableClientBundle {
    pub schema_version: u32,
    pub exported_at: String,
    pub device: DeviceCard,
    pub stream_config: StreamLaunchConfig,
    /// Optional BYON Tailscale AuthKey. Must never be logged or shared publicly.
    pub tailscale_auth_key: Option<String>,
    pub security_warning: String,
}

impl PortableClientBundle {
    pub fn new(
        device: DeviceCard,
        stream_config: StreamLaunchConfig,
        tailscale_auth_key: Option<String>,
    ) -> Self {
        let has_key = tailscale_auth_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty());
        let security_warning = if has_key {
            "此便携配置包包含 Tailscale AuthKey，切勿发给他人或上传公开仓库；主控端入网成功后请立即在 Tailscale 控制台撤销该 AuthKey！".to_string()
        } else {
            "此便携配置包不含密钥，可安全传输到自己的主控端设备导入。".to_string()
        };

        Self {
            schema_version: 1,
            exported_at: chrono::Utc::now().to_rfc3339(),
            device,
            stream_config,
            tailscale_auth_key,
            security_warning,
        }
    }
}
