use serde::{Deserialize, Serialize};

use crate::model::{DeviceCard, StreamLaunchConfig};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableClientBundle {
    pub schema_version: u32,
    pub exported_at: String,
    pub device: DeviceCard,
    pub stream_config: StreamLaunchConfig,
    /// Optional BYON cross-internet AuthKey. Must never be logged or shared publicly.
    pub tailscale_auth_key: Option<String>,
    /// Embedded 6-digit host connection password for 1-click zero-prompt auto-pairing & file transfer.
    #[serde(default)]
    pub access_password: Option<String>,
    /// Host LAN IPv4 fallbacks so the exclusive code works seamlessly on both LAN and cross-internet.
    #[serde(default)]
    pub lan_ips: Vec<String>,
    /// Optional Wake-on-LAN channel identifier for automatic cross-network WoL provisioning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wol_channel_id: Option<String>,
    /// Optional Wake-on-LAN channel secret embedded in private exclusive bundles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wol_channel_secret: Option<String>,
    pub security_warning: String,
}

impl PortableClientBundle {
    pub fn new(
        device: DeviceCard,
        stream_config: StreamLaunchConfig,
        tailscale_auth_key: Option<String>,
        access_password: Option<String>,
        lan_ips: Vec<String>,
    ) -> Self {
        let has_key = tailscale_auth_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty());
        let has_pwd = access_password
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty());
        let security_warning = if has_key && has_pwd {
            "此专属连接码已集成跨网入网密钥与本机连接密码，仅限发给自己名下设备使用，切勿公开分享！".to_string()
        } else if has_pwd {
            "此专属连接码已集成设备信息与本机连接密码，发给自己的电脑粘贴即可自动配对免密直连（切勿公开分享）。".to_string()
        } else if has_key {
            "此专属连接码包含跨网入网密钥，仅限自己使用，切勿发给他人或上传公开仓库。".to_string()
        } else {
            "此配置包不含密钥与密码，可安全传输到主控端设备导入。".to_string()
        };

        Self {
            schema_version: 2,
            exported_at: chrono::Utc::now().to_rfc3339(),
            device,
            stream_config,
            tailscale_auth_key,
            access_password,
            lan_ips,
            wol_channel_id: None,
            wol_channel_secret: None,
            security_warning,
        }
    }

    pub fn with_wol_channel(
        mut self,
        wol_channel_id: Option<String>,
        wol_channel_secret: Option<String>,
    ) -> Self {
        self.wol_channel_id = wol_channel_id;
        self.wol_channel_secret = wol_channel_secret;
        self
    }
}
