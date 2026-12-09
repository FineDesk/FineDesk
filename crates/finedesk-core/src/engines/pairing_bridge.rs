use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::engines::chat::{
    ChatSendPayload, ChatSendResponse, IncomingChatMessage, MAX_CHAT_TEXT_CHARS,
};
use crate::engines::file_browser::{
    FsListRequest, FsMkdirRequest, FsMkdirResponse, create_local_directory, list_directory,
};
use crate::engines::file_transfer::{
    IncomingFileReceived, default_received_files_dir, handle_streaming_file_download,
    handle_streaming_file_upload,
};
use crate::engines::sunshine_api::{
    approve_pending_pairing_by_pin, close_active_sunshine_app, fetch_paired_clients,
    unpair_sunshine_client,
};

pub const PAIRING_BRIDGE_PORT: u16 = 47995;
pub const TEMP_INVITE_PREFIX: &str = "FD-INVITE:";
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_JSON_BODY_BYTES: usize = 512 * 1024;
const MAX_CLIPBOARD_SYNC_BYTES: usize = 384 * 1024;

static ACTIVE_HOST_MIC_STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static ACTIVE_HOST_MIC_GEN: AtomicU64 = AtomicU64::new(0);
#[cfg(not(test))]
static ACTIVE_HOST_MIC_RESTORE: Mutex<Option<crate::platform::HostVirtualMicSwitchState>> =
    Mutex::new(None);

pub fn clipboard_text_sha256(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Zero-dependency RFC 4648 base64url encoder (no padding) for compact single-line invite codes.
pub fn encode_base64url(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);

        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        }
        if i + 2 < input.len() {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        }
        i += 3;
    }
    out
}

/// Zero-dependency RFC 4648 base64url / standard base64 decoder.
pub fn decode_base64url(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .collect();
    if clean.len() % 4 == 1 {
        return Err("邀请码编码长度无效".to_string());
    }
    let mut out = Vec::with_capacity((clean.len() * 3) / 4);
    let mut i = 0;
    while i < clean.len() {
        let remain = clean.len() - i;
        let v0 = val(clean[i]).ok_or_else(|| "邀请码包含非法字符".to_string())?;
        let v1 = val(clean[i + 1]).ok_or_else(|| "邀请码包含非法字符".to_string())?;
        if remain == 2 {
            out.push(((v0 << 2) | (v1 >> 4)) as u8);
            break;
        }
        let v2 = val(clean[i + 2]).ok_or_else(|| "邀请码包含非法字符".to_string())?;
        if remain == 3 {
            out.push(((v0 << 2) | (v1 >> 4)) as u8);
            out.push((((v1 & 0x0f) << 4) | (v2 >> 2)) as u8);
            break;
        }
        let v3 = val(clean[i + 3]).ok_or_else(|| "邀请码包含非法字符".to_string())?;
        out.push(((v0 << 2) | (v1 >> 4)) as u8);
        out.push((((v1 & 0x0f) << 4) | (v2 >> 2)) as u8);
        out.push((((v2 & 0x03) << 6) | v3) as u8);
        i += 4;
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempInviteSession {
    pub invite_id: String,
    pub temp_password: String,
    pub created_at_unix: u64,
    pub expires_at_unix: u64,
    pub auto_revoke_on_disconnect: bool,
    /// "waiting" | "paired" | "active"
    pub status: String,
    pub guest_name: Option<String>,
    pub guest_ip: Option<String>,
    /// Sunshine client UUID captured right after temporary pairing so revoking or disconnecting
    /// permanently unpairs ONLY this temporary guest without touching permanent devices.
    pub guest_sunshine_uuid: Option<String>,
    pub redeemed_via_pairing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempInviteCodePayload {
    pub v: u8,
    pub invite_id: String,
    pub host_name: String,
    pub candidate_ips: Vec<String>,
    pub temp_password: String,
    pub expires_at_unix: u64,
    pub host_max_refresh_hz: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale_auth_key: Option<String>,
}

pub fn encode_temp_invite_code(payload: &TempInviteCodePayload) -> Result<String, String> {
    let json = serde_json::to_vec(payload).map_err(|e| format!("编码临时邀请码失败: {e}"))?;
    Ok(format!("{TEMP_INVITE_PREFIX}{}", encode_base64url(&json)))
}

/// Decode a `FD-INVITE:<base64url>` token (even if embedded inside a pasted WeChat/QQ message)
/// or a raw JSON `TempInviteCodePayload`.
pub fn decode_temp_invite_code(raw: &str) -> Result<TempInviteCodePayload, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请先粘贴对方发来的临时邀请码".to_string());
    }
    if let Some(pos) = trimmed.find(TEMP_INVITE_PREFIX) {
        let rest = &trimmed[pos + TEMP_INVITE_PREFIX.len()..];
        let token: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '=' || *c == '+' || *c == '/')
            .collect();
        let bytes = decode_base64url(&token)?;
        let payload: TempInviteCodePayload = serde_json::from_slice(&bytes)
            .map_err(|e| format!("解析临时邀请码内容失败: {e}"))?;
        validate_invite_payload(&payload)?;
        return Ok(payload);
    }
    if trimmed.starts_with('{') {
        let payload: TempInviteCodePayload =
            serde_json::from_str(trimmed).map_err(|e| format!("解析邀请 JSON 失败: {e}"))?;
        validate_invite_payload(&payload)?;
        return Ok(payload);
    }
    Err("未识别到有效的 FineDesk 临时邀请码（应包含 FD-INVITE:...）".to_string())
}

fn validate_invite_payload(p: &TempInviteCodePayload) -> Result<(), String> {
    if p.candidate_ips.is_empty() {
        return Err("邀请码缺少可用的主机连接地址".to_string());
    }
    if p.temp_password.trim().is_empty() {
        return Err("邀请码缺少临时密码".to_string());
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub enum PasswordAuthKind {
    Permanent,
    TempInvite(TempInviteSession),
    Invalid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteRedeemPayload {
    pub client_name: String,
    pub temp_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteRedeemResponse {
    pub status: String, // "ok" | "rejected" | "error"
    pub host_name: Option<String>,
    pub message: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostPairingConfig {
    pub access_password: String,
    pub sunshine_username: Option<String>,
    pub sunshine_password: Option<String>,
    pub allow_password_pairing: bool,
    /// Allow same-LAN private RFC1918 devices (`10/8`, `172.16/12`, `192.168/16`)
    /// to pair and transfer files directly without Tailscale. Public internet is ALWAYS blocked.
    #[serde(default = "default_true")]
    pub allow_lan_pairing: bool,
}

impl Default for HostPairingConfig {
    fn default() -> Self {
        Self {
            access_password: generate_six_digit_password(),
            sunshine_username: None,
            sunshine_password: None,
            allow_password_pairing: true,
            allow_lan_pairing: true,
        }
    }
}

impl HostPairingConfig {
    pub fn sunshine_bound(&self) -> bool {
        self.sunshine_username
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
            && self
                .sunshine_password
                .as_deref()
                .is_some_and(|p| !p.is_empty())
    }
}

pub fn generate_six_digit_password() -> String {
    crate::platform::random_six_digits()
}

/// Strictly restrict incoming bridge connections to Tailscale CGNAT (`100.64.0.0/10`),
/// loopback (`127.0.0.1`), and — ONLY when `allow_lan == true` — RFC1918 private LAN ranges
/// (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`). Public internet IPs are ALWAYS rejected.
pub fn is_allowed_peer(ip: IpAddr, allow_lan: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || is_tailscale_cgnat_v4(v4)
                || (allow_lan && is_rfc1918_lan_v4(v4))
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                mapped.is_loopback()
                    || is_tailscale_cgnat_v4(mapped)
                    || (allow_lan && is_rfc1918_lan_v4(mapped))
            } else {
                v6.is_loopback()
            }
        }
    }
}

/// Strictly Tailscale CGNAT (`100.64.0.0/10`) or loopback (`127.0.0.1`) only.
pub fn is_allowed_tailscale_peer(ip: IpAddr) -> bool {
    is_allowed_peer(ip, false)
}

pub fn is_tailscale_cgnat_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (64..=127).contains(&o[1])
}

pub fn is_rfc1918_lan_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingPairApproval {
    pub request_id: String,
    pub client_name: String,
    pub client_ip: String,
    pub pin: String,
    pub status: String, // "pending" | "approved" | "rejected" | "failed"
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgePingInfo {
    pub online: bool,
    pub host_name: String,
    pub sunshine_bound: bool,
    pub allow_password_pairing: bool,
    #[serde(default)]
    pub allow_lan_pairing: bool,
    #[serde(default)]
    pub file_transfer_supported: bool,
    #[serde(default)]
    pub folder_transfer_supported: bool,
    #[serde(default)]
    pub chat_supported: bool,
    #[serde(default)]
    pub temp_invite_supported: bool,
    #[serde(default)]
    pub has_active_temp_invite: bool,
    #[serde(default)]
    pub file_browser_supported: bool,
    #[serde(default)]
    pub display_count: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequestPayload {
    pub client_name: String,
    pub pin: String,
    pub access_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequestResponse {
    pub status: String, // "approved" | "pending_approval" | "rejected" | "error"
    pub request_id: Option<String>,
    pub message: String,
}

fn default_peer_refresh_hz() -> u32 {
    120
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutualTrustPayload {
    /// Proves caller holds THIS host's permanent access password (temp invite is strictly rejected)
    pub host_access_password: String,
    /// Caller's own FineDesk 6-digit password so this host can chat/send files/connect back with zero prompts
    pub peer_access_password: String,
    pub peer_name: String,
    #[serde(default)]
    pub peer_ips: Vec<String>,
    #[serde(default = "default_peer_refresh_hz")]
    pub peer_max_refresh_hz: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutualTrustResponse {
    pub status: String, // "ok" | "rejected" | "error"
    #[serde(default)]
    pub trusted_ips: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingMutualTrust {
    pub peer_name: String,
    pub observed_ip: String,
    pub peer_ips: Vec<String>,
    pub peer_access_password: String,
    pub peer_max_refresh_hz: u32,
}

type InviteListener = Arc<dyn Fn(Option<TempInviteSession>) + Send + Sync>;
type MutualTrustListener = Arc<dyn Fn(IncomingMutualTrust) + Send + Sync>;

pub struct PairingBridgeState {
    pub config: Mutex<HostPairingConfig>,
    pub host_name: String,
    pub pending_requests: Mutex<HashMap<String, IncomingPairApproval>>,
    pub fail_tracker: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    pub receive_dir: Mutex<PathBuf>,
    pub temp_invite: Mutex<Option<TempInviteSession>>,
    pub wol_channels: Mutex<Vec<crate::engines::wol::WolChannelSecretEntry>>,
    pub wol_replay_cache: Mutex<crate::engines::wol::WolReplayCache>,
    invite_listener: Mutex<Option<InviteListener>>,
    mutual_trust_listener: Mutex<Option<MutualTrustListener>>,
}

impl PairingBridgeState {
    pub fn new(host_name: String, config: HostPairingConfig) -> Self {
        Self {
            config: Mutex::new(config),
            host_name,
            pending_requests: Mutex::new(HashMap::new()),
            fail_tracker: Mutex::new(HashMap::new()),
            receive_dir: Mutex::new(default_received_files_dir()),
            temp_invite: Mutex::new(None),
            wol_channels: Mutex::new(Vec::new()),
            wol_replay_cache: Mutex::new(crate::engines::wol::WolReplayCache::default()),
            invite_listener: Mutex::new(None),
            mutual_trust_listener: Mutex::new(None),
        }
    }

    pub fn set_wol_channels(&self, channels: Vec<crate::engines::wol::WolChannelSecretEntry>) {
        if let Ok(mut g) = self.wol_channels.lock() {
            *g = channels;
        }
    }

    pub fn get_wol_channels(&self) -> Vec<crate::engines::wol::WolChannelSecretEntry> {
        self.wol_channels
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_mutual_trust_listener<F>(&self, cb: F)
    where
        F: Fn(IncomingMutualTrust) + Send + Sync + 'static,
    {
        if let Ok(mut g) = self.mutual_trust_listener.lock() {
            *g = Some(Arc::new(cb));
        }
    }

    fn notify_mutual_trust(&self, ev: IncomingMutualTrust) {
        let cb = self.mutual_trust_listener.lock().ok().and_then(|g| g.clone());
        if let Some(f) = cb {
            f(ev);
        }
    }

    pub fn set_invite_change_listener<F>(&self, cb: F)
    where
        F: Fn(Option<TempInviteSession>) + Send + Sync + 'static,
    {
        if let Ok(mut g) = self.invite_listener.lock() {
            *g = Some(Arc::new(cb));
        }
    }

    fn notify_invite_changed(&self, current: Option<TempInviteSession>) {
        let cb = self.invite_listener.lock().ok().and_then(|g| g.clone());
        if let Some(f) = cb {
            f(current);
        }
    }

    /// Create (or replace) a single-use ToDesk-style temporary invite session strictly isolated
    /// from the host's permanent access password.
    pub fn create_temp_invite(
        &self,
        ttl_minutes: u64,
        auto_revoke_on_disconnect: bool,
    ) -> TempInviteSession {
        let ttl = ttl_minutes.clamp(5, 240);
        let perm_pwd = self.get_config().access_password;
        let mut temp_pwd = generate_six_digit_password();
        for _ in 0..8 {
            if temp_pwd != perm_pwd {
                break;
            }
            temp_pwd = generate_six_digit_password();
        }
        let now = unix_now_secs();
        let invite_id = crate::platform::random_secret_alphanumeric(8).to_ascii_lowercase();
        let session = TempInviteSession {
            invite_id,
            temp_password: temp_pwd,
            created_at_unix: now,
            expires_at_unix: now.saturating_add(ttl * 60),
            auto_revoke_on_disconnect,
            status: "waiting".into(),
            guest_name: None,
            guest_ip: None,
            guest_sunshine_uuid: None,
            redeemed_via_pairing: false,
        };
        if let Ok(mut g) = self.temp_invite.lock() {
            *g = Some(session.clone());
        }
        self.notify_invite_changed(Some(session.clone()));
        session
    }

    /// Return current active temporary invite (auto-purging expired waiting invites).
    pub fn get_temp_invite(&self) -> Option<TempInviteSession> {
        let now = unix_now_secs();
        let mut expired = false;
        let current = {
            let Ok(mut g) = self.temp_invite.lock() else {
                return None;
            };
            if let Some(inv) = g.as_ref() {
                if inv.status == "waiting" && now >= inv.expires_at_unix {
                    *g = None;
                    expired = true;
                    None
                } else {
                    Some(inv.clone())
                }
            } else {
                None
            }
        };
        if expired {
            self.notify_invite_changed(None);
        }
        current
    }

    /// Authenticate a caller-supplied password against BOTH permanent host password AND active
    /// non-expired temporary invite (enforcing single-guest IP binding once claimed).
    pub fn authenticate_password(&self, candidate: &str, peer_ip: IpAddr) -> PasswordAuthKind {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return PasswordAuthKind::Invalid;
        }
        let cfg = self.get_config();
        if !cfg.access_password.trim().is_empty() && trimmed == cfg.access_password.trim() {
            return PasswordAuthKind::Permanent;
        }
        if let Some(inv) = self.get_temp_invite() {
            if trimmed == inv.temp_password.trim() {
                let peer_s = peer_ip.to_string();
                let ip_allowed = match inv.guest_ip.as_deref() {
                    None => true,
                    Some(claimed) => claimed == peer_s,
                };
                if ip_allowed {
                    return PasswordAuthKind::TempInvite(inv);
                }
            }
        }
        PasswordAuthKind::Invalid
    }

    pub fn mark_temp_invite_claimed(
        &self,
        guest_name: String,
        guest_ip: String,
        sunshine_uuid: Option<String>,
        via_pairing: bool,
        new_status: &str,
    ) -> Option<TempInviteSession> {
        let updated = {
            let Ok(mut g) = self.temp_invite.lock() else {
                return None;
            };
            let inv = g.as_mut()?;
            inv.status = new_status.to_string();
            if !guest_name.trim().is_empty() {
                inv.guest_name = Some(guest_name);
            }
            inv.guest_ip = Some(guest_ip);
            if sunshine_uuid.is_some() {
                inv.guest_sunshine_uuid = sunshine_uuid;
            }
            if via_pairing {
                inv.redeemed_via_pairing = true;
            }
            Some(inv.clone())
        };
        if updated.is_some() {
            self.notify_invite_changed(updated.clone());
        }
        updated
    }

    pub fn promote_temp_invite_active(&self) -> Option<TempInviteSession> {
        let updated = {
            let Ok(mut g) = self.temp_invite.lock() else {
                return None;
            };
            let inv = g.as_mut()?;
            if inv.status == "paired" {
                inv.status = "active".into();
                Some(inv.clone())
            } else {
                None
            }
        };
        if updated.is_some() {
            self.notify_invite_changed(updated.clone());
        }
        updated
    }

    /// Immediately revoke the active temporary invite, close any active guest remote session,
    /// and permanently unpair the temporary guest's Sunshine client certificate UUID (if paired
    /// via this invite) so zero residual access remains.
    pub async fn revoke_temp_invite_async(
        &self,
        close_session_if_active: bool,
    ) -> Result<Option<TempInviteSession>, String> {
        let taken = {
            let Ok(mut g) = self.temp_invite.lock() else {
                return Ok(None);
            };
            g.take()
        };
        let Some(inv) = taken else {
            return Ok(None);
        };
        self.notify_invite_changed(None);

        let cfg = self.get_config();
        if let (Some(u), Some(p)) = (cfg.sunshine_username, cfg.sunshine_password) {
            if !u.trim().is_empty() && !p.is_empty() {
                if close_session_if_active && inv.status != "waiting" {
                    let _ = close_active_sunshine_app(&u, &p).await;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                if let Some(ref uuid) = inv.guest_sunshine_uuid {
                    if unpair_sunshine_client(&u, &p, uuid).await.is_err() {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let _ = unpair_sunshine_client(&u, &p, uuid).await;
                    }
                }
            }
        }
        Ok(Some(inv))
    }

    pub fn with_receive_dir(mut self, dir: PathBuf) -> Self {
        self.receive_dir = Mutex::new(dir);
        self
    }

    pub fn receive_dir(&self) -> PathBuf {
        self.receive_dir
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| default_received_files_dir())
    }

    pub fn update_config(&self, cfg: HostPairingConfig) {
        if let Ok(mut g) = self.config.lock() {
            *g = cfg;
        }
    }

    pub fn get_config(&self) -> HostPairingConfig {
        self.config
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn list_pending(&self) -> Vec<IncomingPairApproval> {
        self.pending_requests
            .lock()
            .map(|m| {
                m.values()
                    .filter(|r| r.status == "pending")
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn get_request(&self, id: &str) -> Option<IncomingPairApproval> {
        self.pending_requests
            .lock()
            .ok()
            .and_then(|m| m.get(id).cloned())
    }

    pub async fn decide_pending(&self, request_id: &str, approve: bool) -> Result<(), String> {
        let entry = self
            .pending_requests
            .lock()
            .ok()
            .and_then(|m| m.get(request_id).cloned())
            .ok_or_else(|| "配对请求不存在或已过期".to_string())?;

        if !approve {
            if let Ok(mut m) = self.pending_requests.lock() {
                if let Some(item) = m.get_mut(request_id) {
                    item.status = "rejected".into();
                    item.error = Some("对方拒绝了连接请求".into());
                }
            }
            return Ok(());
        }

        let cfg = self.get_config();
        let (Some(u), Some(p)) = (cfg.sunshine_username, cfg.sunshine_password) else {
            return Err("请先在本机完成 Sunshine 本地授权绑定".to_string());
        };

        match approve_pending_pairing_by_pin(
            &u,
            &p,
            &entry.pin,
            &entry.client_name,
            Some(&entry.client_ip),
            8,
        )
        .await
        {
            Ok(()) => {
                if let Ok(mut m) = self.pending_requests.lock() {
                    if let Some(item) = m.get_mut(request_id) {
                        item.status = "approved".into();
                        item.error = None;
                    }
                }
                Ok(())
            }
            Err(err) => {
                if let Ok(mut m) = self.pending_requests.lock() {
                    if let Some(item) = m.get_mut(request_id) {
                        item.status = "failed".into();
                        item.error = Some(err.clone());
                    }
                }
                Err(err)
            }
        }
    }

    pub(crate) fn is_rate_limited(&self, peer_ip: IpAddr) -> bool {
        if let Ok(mut map) = self.fail_tracker.lock() {
            if let Some((count, ts)) = map.get(&peer_ip).copied() {
                if ts.elapsed() > Duration::from_secs(60) {
                    map.remove(&peer_ip);
                    return false;
                }
                return count >= 5;
            }
        }
        false
    }

    pub(crate) fn record_auth_failure(&self, peer_ip: IpAddr) {
        if let Ok(mut map) = self.fail_tracker.lock() {
            let now = Instant::now();
            map.entry(peer_ip)
                .and_modify(|(c, ts)| {
                    if ts.elapsed() > Duration::from_secs(60) {
                        *c = 1;
                        *ts = now;
                    } else {
                        *c += 1;
                    }
                })
                .or_insert((1, now));
        }
    }

    pub(crate) fn clear_auth_failure(&self, peer_ip: IpAddr) {
        if let Ok(mut map) = self.fail_tracker.lock() {
            map.remove(&peer_ip);
        }
    }
}

/// Start lightweight Tailscale + optional-LAN HTTP pairing, file/folder transfer & chat bridge on `bind_addr`.
/// Peer IP CIDR enforcement is checked dynamically on every incoming socket based on `allow_lan_pairing`.
pub async fn run_pairing_bridge_listener<F, G, H>(
    bind_addr: SocketAddr,
    state: Arc<PairingBridgeState>,
    on_incoming_approval: Arc<F>,
    on_file_received: Arc<G>,
    on_chat_received: Arc<H>,
) -> Result<(), String>
where
    F: Fn(IncomingPairApproval) + Send + Sync + 'static,
    G: Fn(IncomingFileReceived) + Send + Sync + 'static,
    H: Fn(IncomingChatMessage) + Send + Sync + 'static,
{
    let (_tx, rx) = tokio::sync::watch::channel(false);
    run_pairing_bridge_listener_with_shutdown(
        bind_addr,
        state,
        on_incoming_approval,
        on_file_received,
        on_chat_received,
        rx,
    )
    .await
}

/// Start pairing bridge listener with an explicit `watch::Receiver<bool>` shutdown signal
/// so Session 0 `FineDeskService` can stop `:47995` and release the socket before Tray UI handover.
pub async fn run_pairing_bridge_listener_with_shutdown<F, G, H>(
    bind_addr: SocketAddr,
    state: Arc<PairingBridgeState>,
    on_incoming_approval: Arc<F>,
    on_file_received: Arc<G>,
    on_chat_received: Arc<H>,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String>
where
    F: Fn(IncomingPairApproval) + Send + Sync + 'static,
    G: Fn(IncomingFileReceived) + Send + Sync + 'static,
    H: Fn(IncomingChatMessage) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("绑定内网配对与传文件服务 {bind_addr} 失败: {e}"))?;

    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                let (stream, peer) = match accept_res {
                    Ok(pair) => pair,
                    Err(_) => continue,
                };

                let allow_lan = state.get_config().allow_lan_pairing;
                if !is_allowed_peer(peer.ip(), allow_lan) {
                    drop(stream);
                    continue;
                }

                let st = state.clone();
                let cb_pair = on_incoming_approval.clone();
                let cb_file = on_file_received.clone();
                let cb_chat = on_chat_received.clone();
                tokio::spawn(async move {
                    let _ = handle_http_connection(stream, peer, st, cb_pair, cb_file, cb_chat).await;
                });
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }

    drop(listener);
    Ok(())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn handle_http_connection<F, G, H>(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: Arc<PairingBridgeState>,
    on_incoming_approval: Arc<F>,
    on_file_received: Arc<G>,
    on_chat_received: Arc<H>,
) -> Result<(), ()>
where
    F: Fn(IncomingPairApproval) + Send + Sync + 'static,
    G: Fn(IncomingFileReceived) + Send + Sync + 'static,
    H: Fn(IncomingChatMessage) + Send + Sync + 'static,
{
    const MAX_KEEPALIVE_REQUESTS: usize = 128;
    let _ = stream.set_nodelay(true);

    let mut raw_buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let mut handled_count: usize = 0;

    loop {
        handled_count += 1;
        let header_timeout = if handled_count == 1 {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(15)
        };

        // 1. Read HTTP header block cleanly until `\r\n\r\n` (handles split packets & keep-alive reuse)
        let header_end = loop {
            if let Some(pos) = find_header_end(&raw_buf) {
                break pos;
            }
            if raw_buf.len() > MAX_HTTP_HEADER_BYTES {
                return Ok(());
            }
            let n = tokio::time::timeout(header_timeout, stream.read(&mut tmp))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())?;
            if n == 0 {
                return Ok(());
            }
            raw_buf.extend_from_slice(&tmp[..n]);
        };

        let head_str = String::from_utf8_lossy(&raw_buf[..header_end]).into_owned();
        let body_start = header_end + 4;

        let mut lines = head_str.lines();
        let first_line = lines.next().unwrap_or("");
        let mut req_tokens = first_line.split_whitespace();
        let method = req_tokens.next().unwrap_or("").to_string();
        let path_and_query = req_tokens.next().unwrap_or("").to_string();
        let http_version = req_tokens.next().unwrap_or("HTTP/1.1");

        let mut headers: HashMap<String, String> = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }

        // 2. Streaming binary file upload route (O(1) RAM, direct to disk + SHA256 verify)
        if method == "POST" && path_and_query == "/v1/file-upload" {
            let leftover_body = &raw_buf[body_start..];
            handle_streaming_file_upload(
                stream,
                leftover_body,
                &headers,
                peer,
                &state,
                on_file_received.as_ref(),
            )
            .await;
            return Ok(());
        }

        // 2a. Streaming binary file/folder download route (Remote -> Client, Permanent auth ONLY)
        if method == "POST" && path_and_query == "/v1/file-download" {
            handle_streaming_file_download(stream, &headers, peer, &state).await;
            return Ok(());
        }

        // 2b. Real-time client->host virtual microphone PCM passthrough stream (Route A)
        if method == "POST" && path_and_query == "/v1/mic-stream" {
            let leftover_body = &raw_buf[body_start..];
            handle_streaming_mic_passthrough(stream, leftover_body, &headers, peer, &state).await;
            return Ok(());
        }

        // 3. Standard JSON endpoints (finish reading exact Content-Length & preserve any trailing bytes)
        let raw_content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let oversized_body = raw_content_len > MAX_JSON_BODY_BYTES;
        let content_len = raw_content_len.min(MAX_JSON_BODY_BYTES);
        while raw_buf.len() < body_start + content_len {
            let remaining = (body_start + content_len) - raw_buf.len();
            let to_read = remaining.min(tmp.len());
            let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut tmp[..to_read]))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())?;
            if n == 0 {
                break;
            }
            raw_buf.extend_from_slice(&tmp[..n]);
        }
        let body_end = (body_start + content_len).min(raw_buf.len());
        let body_bytes = raw_buf[body_start..body_end].to_vec();
        raw_buf = raw_buf[body_end..].to_vec();

        let conn_hdr = headers
            .get("connection")
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let keep_alive = !oversized_body
            && handled_count < MAX_KEEPALIVE_REQUESTS
            && if http_version.eq_ignore_ascii_case("HTTP/1.0") {
                conn_hdr.contains("keep-alive")
            } else {
                !conn_hdr.contains("close")
            };

        let body_str = String::from_utf8_lossy(&body_bytes);
        let body = body_str.trim();

        let (status_line, resp_json) = match (method.as_str(), path_and_query.as_str()) {
        ("GET", "/v1/ping") => {
            let cfg = state.get_config();
            let has_invite = state.get_temp_invite().is_some();
            let display_count = tokio::task::spawn_blocking(crate::platform::count_active_displays)
                .await
                .unwrap_or(1);
            let info = BridgePingInfo {
                online: true,
                host_name: state.host_name.clone(),
                sunshine_bound: cfg.sunshine_bound(),
                allow_password_pairing: cfg.allow_password_pairing,
                allow_lan_pairing: cfg.allow_lan_pairing,
                file_transfer_supported: true,
                folder_transfer_supported: true,
                chat_supported: true,
                temp_invite_supported: true,
                has_active_temp_invite: has_invite,
                file_browser_supported: true,
                display_count,
            };
            ("200 OK", serde_json::to_string(&info).unwrap_or_default())
        }
        ("POST", "/v1/fs-list") => handle_fs_list_request(body, peer.ip(), &state).await,
        ("POST", "/v1/fs-mkdir") => handle_fs_mkdir_request(body, peer.ip(), &state).await,
        ("POST", "/v1/invite-redeem") => handle_invite_redeem_request(body, peer.ip(), &state),
        ("POST", "/v1/session-close") => handle_session_close_request(body, peer.ip(), &state).await,
        ("POST", "/v1/chat-message") => {
            handle_chat_message_request(body, peer.ip(), &state, on_chat_received.as_ref())
        }
        ("POST", "/v1/type-text") => handle_type_text_request(body, peer.ip(), &state).await,
        ("POST", "/v1/clipboard-push") => {
            handle_clipboard_push_request(body, peer.ip(), &state).await
        }
        ("POST", "/v1/clipboard-pull") => {
            handle_clipboard_pull_request(body, peer.ip(), &state).await
        }
        ("POST", "/v1/mutual-trust") => handle_mutual_trust_request(body, peer.ip(), &state),
        ("POST", "/v1/wol-relay") => handle_wol_relay_request(body, peer.ip(), &state).await,
        ("POST", "/v1/display-sync") => {
            handle_display_sync_request(body, peer.ip(), &state).await
        }
        ("GET", "/v1/audio-status") => {
            let st = tokio::task::spawn_blocking(crate::platform::probe_audio_environment)
                .await
                .unwrap_or(crate::platform::AudioEnvironmentStatus {
                    default_playback_name: None,
                    playback_hijacked_by: None,
                    default_capture_name: None,
                    virtual_mic_render_name: None,
                    virtual_mic_capture_name: None,
                    virtual_mic_ready: false,
                    default_mic_is_virtual: false,
                });
            ("200 OK", serde_json::to_string(&st).unwrap_or_default())
        }
        ("GET", p) if p.starts_with("/v1/pair-status?id=") => {
            let req_id = p.trim_start_matches("/v1/pair-status?id=");
            if let Some(entry) = state.get_request(req_id) {
                let r = PairRequestResponse {
                    status: entry.status.clone(),
                    request_id: Some(entry.request_id),
                    message: entry.error.unwrap_or_else(|| match entry.status.as_str() {
                        "approved" => "对方已同意配对".into(),
                        "rejected" => "对方拒绝了连接请求".into(),
                        _ => "等待对方点击允许...".into(),
                    }),
                };
                ("200 OK", serde_json::to_string(&r).unwrap_or_default())
            } else {
                (
                    "404 Not Found",
                    serde_json::to_string(&PairRequestResponse {
                        status: "error".into(),
                        request_id: None,
                        message: "配对会话不存在".into(),
                    })
                    .unwrap_or_default(),
                )
            }
        }
        ("POST", "/v1/pair-request") => {
            handle_pair_request(body, peer.ip(), &state, on_incoming_approval.as_ref()).await
        }
        _ => (
            "404 Not Found",
            r#"{"status":"error","message":"Not found"}"#.to_string(),
        ),
    };

        let conn_resp_header = if keep_alive {
            "Connection: keep-alive\r\nKeep-Alive: timeout=15, max=128"
        } else {
            "Connection: close"
        };
        let http_resp = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{conn_resp_header}\r\n\r\n{resp_json}",
            resp_json.len()
        );
        if stream.write_all(http_resp.as_bytes()).await.is_err()
            || stream.flush().await.is_err()
            || !keep_alive
        {
            break;
        }
    }
    Ok(())
}

async fn handle_pair_request<F>(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
    on_incoming_approval: &F,
) -> (&'static str, String)
where
    F: Fn(IncomingPairApproval) + Send + Sync,
{
    let payload: PairRequestPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&PairRequestResponse {
                    status: "error".into(),
                    request_id: None,
                    message: "无效的配对请求格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    let cfg = state.get_config();
    if !cfg.sunshine_bound() {
        return (
            "503 Service Unavailable",
            serde_json::to_string(&PairRequestResponse {
                status: "error".into(),
                request_id: None,
                message: "对方电脑的 FineDesk 尚未绑定本机 Sunshine 授权".into(),
            })
            .unwrap_or_default(),
        );
    }

    // Mode 1: Password-authenticated automatic approval (permanent password OR ephemeral temp invite)
    if let Some(pwd) = payload
        .access_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if state.is_rate_limited(peer_ip) {
            return (
                "429 Too Many Requests",
                serde_json::to_string(&PairRequestResponse {
                    status: "rejected".into(),
                    request_id: None,
                    message: "密码错误次数过多，请 1 分钟后再试".into(),
                })
                .unwrap_or_default(),
            );
        }

        let auth = state.authenticate_password(pwd, peer_ip);
        let temp_invite_opt = match auth {
            PasswordAuthKind::Permanent if cfg.allow_password_pairing => None,
            PasswordAuthKind::TempInvite(inv) => Some(inv),
            _ => {
                state.record_auth_failure(peer_ip);
                return (
                    "403 Forbidden",
                    serde_json::to_string(&PairRequestResponse {
                        status: "rejected".into(),
                        request_id: None,
                        message: "连接密码或临时邀请码不正确（或邀请已失效）".into(),
                    })
                    .unwrap_or_default(),
                );
            }
        };

        state.clear_auth_failure(peer_ip);
        let u = cfg.sunshine_username.unwrap_or_default();
        let p = cfg.sunshine_password.unwrap_or_default();

        let effective_client_name = if let Some(ref inv) = temp_invite_opt {
            let short_id: String = inv.invite_id.chars().take(6).collect();
            let base = if payload.client_name.trim().is_empty() {
                "Helper"
            } else {
                payload.client_name.trim()
            };
            format!("FD-Temp-{short_id}-{base}")
        } else {
            payload.client_name.clone()
        };

        return match approve_pending_pairing_by_pin(
            &u,
            &p,
            &payload.pin,
            &effective_client_name,
            Some(&peer_ip.to_string()),
            12,
        )
        .await
        {
            Ok(()) => {
                if let Some(inv) = temp_invite_opt {
                    let short_id: String = inv.invite_id.chars().take(6).collect();
                    let tag_prefix = format!("FD-Temp-{short_id}-");
                    let captured_uuid = fetch_paired_clients(&u, &p)
                        .await
                        .ok()
                        .and_then(|list| {
                            list.into_iter()
                                .rev()
                                .find(|c| c.name == effective_client_name || c.name.starts_with(&tag_prefix))
                                .map(|c| c.uuid)
                        });
                    let display_guest = if payload.client_name.trim().is_empty() {
                        peer_ip.to_string()
                    } else {
                        payload.client_name.trim().to_string()
                    };
                    state.mark_temp_invite_claimed(
                        display_guest,
                        peer_ip.to_string(),
                        captured_uuid,
                        true,
                        "paired",
                    );
                    (
                        "200 OK",
                        serde_json::to_string(&PairRequestResponse {
                            status: "approved".into(),
                            request_id: None,
                            message: "临时邀请校验通过，已完成本次临时配对".into(),
                        })
                        .unwrap_or_default(),
                    )
                } else {
                    (
                        "200 OK",
                        serde_json::to_string(&PairRequestResponse {
                            status: "approved".into(),
                            request_id: None,
                            message: "密码校验通过，已完成自动配对".into(),
                        })
                        .unwrap_or_default(),
                    )
                }
            }
            Err(err) => (
                "500 Internal Server Error",
                serde_json::to_string(&PairRequestResponse {
                    status: "error".into(),
                    request_id: None,
                    message: err,
                })
                .unwrap_or_default(),
            ),
        };
    }

    // Mode 2: Interactive one-click approval popup on host PC
    let req_id = format!(
        "pair-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let approval = IncomingPairApproval {
        request_id: req_id.clone(),
        client_name: payload.client_name,
        client_ip: peer_ip.to_string(),
        pin: payload.pin,
        status: "pending".into(),
        error: None,
    };

    if let Ok(mut map) = state.pending_requests.lock() {
        map.insert(req_id.clone(), approval.clone());
    }
    on_incoming_approval(approval);

    (
        "202 Accepted",
        serde_json::to_string(&PairRequestResponse {
            status: "pending_approval".into(),
            request_id: Some(req_id),
            message: "已向对方电脑发送连接请求，请在对方屏幕点击「一键允许」".into(),
        })
        .unwrap_or_default(),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionClosePayload {
    access_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SimpleBridgeStatus {
    status: String,
    message: String,
}

fn handle_invite_redeem_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: InviteRedeemPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&InviteRedeemResponse {
                    status: "error".into(),
                    host_name: None,
                    message: "无效的邀请校验格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&InviteRedeemResponse {
                status: "rejected".into(),
                host_name: None,
                message: "验证错误次数过多，请 1 分钟后再试".into(),
            })
            .unwrap_or_default(),
        );
    }

    match state.authenticate_password(&payload.temp_password, peer_ip) {
        PasswordAuthKind::TempInvite(_) => {
            state.clear_auth_failure(peer_ip);
            let display_guest = if payload.client_name.trim().is_empty() {
                peer_ip.to_string()
            } else {
                payload.client_name.trim().to_string()
            };
            state.mark_temp_invite_claimed(
                display_guest,
                peer_ip.to_string(),
                None,
                false,
                "active",
            );
            (
                "200 OK",
                serde_json::to_string(&InviteRedeemResponse {
                    status: "ok".into(),
                    host_name: Some(state.host_name.clone()),
                    message: "临时协助邀请验证通过".into(),
                })
                .unwrap_or_default(),
            )
        }
        _ => {
            state.record_auth_failure(peer_ip);
            (
                "403 Forbidden",
                serde_json::to_string(&InviteRedeemResponse {
                    status: "rejected".into(),
                    host_name: None,
                    message: "该临时邀请码已失效、已过期或已被他人使用，请让对方重新生成".into(),
                })
                .unwrap_or_default(),
            )
        }
    }
}

async fn handle_session_close_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: SessionClosePayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&SimpleBridgeStatus {
                    status: "error".into(),
                    message: "无效的断开请求格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&SimpleBridgeStatus {
                status: "rejected".into(),
                message: "密码错误次数过多，请 1 分钟后再试".into(),
            })
            .unwrap_or_default(),
        );
    }

    let auth = state.authenticate_password(&payload.access_password, peer_ip);
    let temp_invite_opt = match auth {
        PasswordAuthKind::Permanent => None,
        PasswordAuthKind::TempInvite(inv) => Some(inv),
        PasswordAuthKind::Invalid => {
            state.record_auth_failure(peer_ip);
            return (
                "403 Forbidden",
                serde_json::to_string(&SimpleBridgeStatus {
                    status: "rejected".into(),
                    message: "连接密码不正确".into(),
                })
                .unwrap_or_default(),
            );
        }
    };
    state.clear_auth_failure(peer_ip);

    let cfg = state.get_config();
    let (Some(u), Some(p)) = (cfg.sunshine_username, cfg.sunshine_password) else {
        if let Some(inv) = temp_invite_opt {
            if inv.auto_revoke_on_disconnect {
                let _ = state.revoke_temp_invite_async(false).await;
            }
        }
        return (
            "503 Service Unavailable",
            serde_json::to_string(&SimpleBridgeStatus {
                status: "error".into(),
                message: "本机未绑定 Sunshine 托管凭据".into(),
            })
            .unwrap_or_default(),
        );
    };

    let close_res = close_active_sunshine_app(&u, &p).await;
    // Immediately restore any temporarily resized secondary displays on stream end
    let _ = tokio::task::spawn_blocking(crate::platform::restore_all_synced_displays).await;
    if let Some(inv) = temp_invite_opt {
        if inv.auto_revoke_on_disconnect {
            // Unpair guest certificate and destroy temporary invite immediately on disconnect
            let _ = state.revoke_temp_invite_async(false).await;
        }
    }

    match close_res {
        Ok(()) => (
            "200 OK",
            serde_json::to_string(&SimpleBridgeStatus {
                status: "ok".into(),
                message: "已安全结束本机远控会话".into(),
            })
            .unwrap_or_default(),
        ),
        Err(err) => (
            "500 Internal Server Error",
            serde_json::to_string(&SimpleBridgeStatus {
                status: "error".into(),
                message: err,
            })
            .unwrap_or_default(),
        ),
    }
}

fn handle_chat_message_request<H>(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
    on_chat_received: &H,
) -> (&'static str, String)
where
    H: Fn(IncomingChatMessage) + Send + Sync,
{
    let payload: ChatSendPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&ChatSendResponse {
                    status: "error".into(),
                    message_id: None,
                    message: "无效的聊天消息格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&ChatSendResponse {
                status: "rejected".into(),
                message_id: None,
                message: "密码错误次数过多，请 1 分钟后再试".into(),
            })
            .unwrap_or_default(),
        );
    }

    if matches!(
        state.authenticate_password(&payload.access_password, peer_ip),
        PasswordAuthKind::Invalid
    ) {
        state.record_auth_failure(peer_ip);
        return (
            "403 Forbidden",
            serde_json::to_string(&ChatSendResponse {
                status: "rejected".into(),
                message_id: None,
                message: "连接密码不正确，请核对对方 FineDesk 底部的 6 位连接密码".into(),
            })
            .unwrap_or_default(),
        );
    }
    state.clear_auth_failure(peer_ip);

    let clean_text = payload.text.trim();
    if clean_text.is_empty() {
        return (
            "400 Bad Request",
            serde_json::to_string(&ChatSendResponse {
                status: "error".into(),
                message_id: None,
                message: "消息内容不能为空".into(),
            })
            .unwrap_or_default(),
        );
    }
    if clean_text.chars().count() > MAX_CHAT_TEXT_CHARS {
        return (
            "413 Payload Too Large",
            serde_json::to_string(&ChatSendResponse {
                status: "error".into(),
                message_id: None,
                message: format!("单条消息超过 {MAX_CHAT_TEXT_CHARS} 字上限"),
            })
            .unwrap_or_default(),
        );
    }

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let msg_id = if payload.message_id.trim().is_empty() {
        format!("chat-{now_ms}")
    } else {
        payload.message_id.trim().to_string()
    };
    let sender_name = if payload.sender_name.trim().is_empty() {
        peer_ip.to_string()
    } else {
        payload.sender_name.trim().to_string()
    };

    on_chat_received(IncomingChatMessage {
        id: msg_id.clone(),
        sender_ip: peer_ip.to_string(),
        sender_name,
        text: clean_text.to_string(),
        timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
        created_at_ms: now_ms,
    });

    (
        "200 OK",
        serde_json::to_string(&ChatSendResponse {
            status: "ok".into(),
            message_id: Some(msg_id),
            message: "已送达".into(),
        })
        .unwrap_or_default(),
    )
}

// --- Client-side helpers calling the remote host's bridge over Tailscale or LAN ---

fn build_bridge_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(7))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("创建内网配对客户端失败: {e}"))
}

/// Shared pooled HTTP client for high-frequency clipboard polling (`push`/`pull`),
/// keeping a single warm HTTP/1.1 keep-alive TCP socket per remote host instead of
/// churning dozens of `TIME_WAIT` short sockets every minute.
fn shared_clipboard_bridge_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .pool_max_idle_per_host(2)
                .pool_idle_timeout(Duration::from_secs(12))
                .connect_timeout(Duration::from_secs(4))
                .timeout(Duration::from_secs(4))
                .build()
                .map_err(|e| format!("创建剪贴板长连接客户端失败: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub async fn probe_remote_bridge(host_ip: &str) -> Option<BridgePingInfo> {
    probe_remote_bridge_on_port(host_ip, PAIRING_BRIDGE_PORT).await
}

pub async fn probe_remote_bridge_on_port(host_ip: &str, port: u16) -> Option<BridgePingInfo> {
    let client = build_bridge_client(8).ok()?;
    let url = format!("http://{}:{}/v1/ping", host_ip.trim(), port);
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    serde_json::from_str::<BridgePingInfo>(&text).ok()
}

pub async fn send_remote_pair_request(
    host_ip: &str,
    payload: &PairRequestPayload,
) -> Result<PairRequestResponse, String> {
    let client = build_bridge_client(38)?;
    let url = format!(
        "http://{}:{}/v1/pair-request",
        host_ip.trim(),
        PAIRING_BRIDGE_PORT
    );
    let body = serde_json::to_string(payload).map_err(|e| format!("序列化配对请求失败: {e}"))?;
    let mut last_err = String::new();
    let mut resp_opt = None;
    for attempt in 0..2 {
        match client
            .post(&url)
            .header("Content-Type", "application/json")
            .body(body.clone())
            .send()
            .await
        {
            Ok(r) => {
                resp_opt = Some(r);
                break;
            }
            Err(e) => {
                last_err = format!(
                    "无法连接对方 FineDesk 配对服务（请确认对方已打开 FineDesk 且跨网已连通）: {e}"
                );
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                }
            }
        }
    }
    let resp = resp_opt.ok_or(last_err)?;

    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取配对响应失败: {e}"))?;
    serde_json::from_str::<PairRequestResponse>(&text)
        .map_err(|e| format!("解析配对响应失败: {e} ({text})"))
}

pub async fn poll_remote_pair_status(
    host_ip: &str,
    request_id: &str,
) -> Result<PairRequestResponse, String> {
    let client = build_bridge_client(4)?;
    let url = format!(
        "http://{}:{}/v1/pair-status?id={}",
        host_ip.trim(),
        PAIRING_BRIDGE_PORT,
        request_id
    );
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("查询对方审批状态失败: {e}"))?;
    let text = resp.text().await.unwrap_or_default();
    serde_json::from_str::<PairRequestResponse>(&text)
        .map_err(|e| format!("解析审批状态失败: {e}"))
}

/// Ask a remote FineDesk host to cleanly close its paused/active Sunshine Desktop app via `:47995`
/// (zero GUI window flash, unlike `Moonlight.exe quit`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplaySyncPayload {
    pub access_password: String,
    /// 1-based monitor index (`2..=6` to match resolution; `0` to restore all modified displays).
    pub monitor_index: u8,
    pub width: u32,
    pub height: u32,
    pub target_fps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplaySyncResponse {
    pub status: String,
    pub changed: bool,
    pub message: String,
}

async fn handle_display_sync_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: DisplaySyncPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&DisplaySyncResponse {
                    status: "error".into(),
                    changed: false,
                    message: "无效的副屏分辨率同步请求格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&DisplaySyncResponse {
                status: "rejected".into(),
                changed: false,
                message: "密码错误次数过多，请 1 分钟后再试".into(),
            })
            .unwrap_or_default(),
        );
    }

    if matches!(
        state.authenticate_password(&payload.access_password, peer_ip),
        PasswordAuthKind::Invalid
    ) {
        state.record_auth_failure(peer_ip);
        return (
            "403 Forbidden",
            serde_json::to_string(&DisplaySyncResponse {
                status: "rejected".into(),
                changed: false,
                message: "连接密码校验未通过".into(),
            })
            .unwrap_or_default(),
        );
    }
    state.clear_auth_failure(peer_ip);

    if payload.monitor_index == 0 {
        let restored = tokio::task::spawn_blocking(crate::platform::restore_all_synced_displays)
            .await
            .unwrap_or(0);
        return (
            "200 OK",
            serde_json::to_string(&DisplaySyncResponse {
                status: "ok".into(),
                changed: restored > 0,
                message: format!("已还原 {restored} 块副屏原始分辨率"),
            })
            .unwrap_or_default(),
        );
    }

    let mon_idx = payload.monitor_index;
    let w = payload.width;
    let h = payload.height;
    let fps = payload.target_fps;
    match tokio::task::spawn_blocking(move || {
        crate::platform::sync_secondary_display_mode(mon_idx, w, h, fps)
    })
    .await
    {
        Ok(Ok(outcome)) => (
            "200 OK",
            serde_json::to_string(&DisplaySyncResponse {
                status: "ok".into(),
                changed: outcome.changed,
                message: outcome.message,
            })
            .unwrap_or_default(),
        ),
        Ok(Err(err)) => (
            "200 OK",
            serde_json::to_string(&DisplaySyncResponse {
                status: "skipped".into(),
                changed: false,
                message: err,
            })
            .unwrap_or_default(),
        ),
        Err(err) => (
            "500 Internal Server Error",
            serde_json::to_string(&DisplaySyncResponse {
                status: "error".into(),
                changed: false,
                message: format!("副屏同步任务异常: {err}"),
            })
            .unwrap_or_default(),
        ),
    }
}

/// Request remote FineDesk host (`:47995/v1/display-sync`) to temporarily match secondary monitor
/// `monitor_index` to the active stream resolution (or `monitor_index = 0` to restore all).
pub async fn send_remote_display_sync(
    host_ip: &str,
    access_password: &str,
    monitor_index: u8,
    width: u32,
    height: u32,
    target_fps: u32,
) -> Result<DisplaySyncResponse, String> {
    let client = build_bridge_client(2)?;
    let url = format!(
        "http://{}:{}/v1/display-sync",
        host_ip.trim(),
        PAIRING_BRIDGE_PORT
    );
    let body = serde_json::to_string(&DisplaySyncPayload {
        access_password: access_password.trim().to_string(),
        monitor_index,
        width,
        height,
        target_fps,
    })
    .map_err(|e| format!("序列化副屏同步请求失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("发送副屏分辨率同步请求失败: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取副屏同步响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!("对端拒绝副屏同步: HTTP {status}"));
    }
    serde_json::from_str(&text).map_err(|e| format!("解析副屏同步响应失败: {e}"))
}

pub async fn send_remote_session_close(host_ip: &str, access_password: &str) -> Result<(), String> {
    let client = build_bridge_client(3)?;
    let url = format!(
        "http://{}:{}/v1/session-close",
        host_ip.trim(),
        PAIRING_BRIDGE_PORT
    );
    let body = serde_json::to_string(&SessionClosePayload {
        access_password: access_password.trim().to_string(),
    })
    .map_err(|e| format!("序列化断开通知失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("发送远控结束通知失败: {e}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("对端拒绝结束会话: HTTP {}", resp.status()))
    }
}

pub async fn send_remote_invite_redeem(
    host_ip: &str,
    client_name: &str,
    temp_password: &str,
) -> Result<InviteRedeemResponse, String> {
    send_remote_invite_redeem_on_port(host_ip, PAIRING_BRIDGE_PORT, client_name, temp_password)
        .await
}

pub async fn send_remote_invite_redeem_on_port(
    host_ip: &str,
    port: u16,
    client_name: &str,
    temp_password: &str,
) -> Result<InviteRedeemResponse, String> {
    let client = build_bridge_client(5)?;
    let url = format!("http://{}:{}/v1/invite-redeem", host_ip.trim(), port);
    let body = serde_json::to_string(&InviteRedeemPayload {
        client_name: client_name.trim().to_string(),
        temp_password: temp_password.trim().to_string(),
    })
    .map_err(|e| format!("序列化邀请验证失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("无法连接对方 FineDesk 验证临时邀请码: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let parsed: InviteRedeemResponse = serde_json::from_str(&text).unwrap_or(InviteRedeemResponse {
        status: if status.is_success() { "ok" } else { "rejected" }.into(),
        host_name: None,
        message: if text.trim().is_empty() {
            format!("HTTP {status}")
        } else {
            text
        },
    });
    if status.is_success() && parsed.status == "ok" {
        Ok(parsed)
    } else {
        Err(parsed.message)
    }
}

async fn handle_fs_list_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let err_json = |msg: String| {
        serde_json::to_string(&FsMkdirResponse {
            status: "error".into(),
            created_path: None,
            message: msg,
        })
        .unwrap_or_default()
    };

    let payload: FsListRequest = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => return ("400 Bad Request", err_json("无效的远端目录浏览请求格式".into())),
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            err_json("密码错误次数过多，请 1 分钟后再试".into()),
        );
    }

    match state.authenticate_password(&payload.access_password, peer_ip) {
        PasswordAuthKind::Permanent => state.clear_auth_failure(peer_ip),
        PasswordAuthKind::TempInvite(_) => {
            return (
                "403 Forbidden",
                err_json("仅永久信任设备可浏览远端磁盘与目录（临时协助邀请码无此权限）".into()),
            );
        }
        PasswordAuthKind::Invalid => {
            state.record_auth_failure(peer_ip);
            return (
                "403 Forbidden",
                err_json("连接密码不正确，请核对对方 FineDesk 底部的 6 位连接密码".into()),
            );
        }
    }

    let req_path = payload.path;
    let show_hidden = payload.show_hidden;
    match tokio::task::spawn_blocking(move || list_directory(req_path.as_deref(), show_hidden))
        .await
    {
        Ok(Ok(mut list)) => {
            if !state.host_name.trim().is_empty() {
                list.host_name = state.host_name.clone();
            }
            ("200 OK", serde_json::to_string(&list).unwrap_or_default())
        }
        Ok(Err(e)) => ("400 Bad Request", err_json(e)),
        Err(e) => ("500 Internal Server Error", err_json(format!("读取远端目录异常: {e}"))),
    }
}

async fn handle_fs_mkdir_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let err_json = |msg: String| {
        serde_json::to_string(&FsMkdirResponse {
            status: "error".into(),
            created_path: None,
            message: msg,
        })
        .unwrap_or_default()
    };

    let payload: FsMkdirRequest = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => return ("400 Bad Request", err_json("无效的远端新建文件夹请求格式".into())),
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            err_json("密码错误次数过多，请 1 分钟后再试".into()),
        );
    }

    match state.authenticate_password(&payload.access_password, peer_ip) {
        PasswordAuthKind::Permanent => state.clear_auth_failure(peer_ip),
        PasswordAuthKind::TempInvite(_) => {
            return (
                "403 Forbidden",
                err_json("仅永久信任设备可在远端新建文件夹（临时协助邀请码无此权限）".into()),
            );
        }
        PasswordAuthKind::Invalid => {
            state.record_auth_failure(peer_ip);
            return (
                "403 Forbidden",
                err_json("连接密码不正确，请核对对方 FineDesk 底部的 6 位连接密码".into()),
            );
        }
    }

    let parent = payload.parent_dir;
    let folder = payload.folder_name;
    match tokio::task::spawn_blocking(move || create_local_directory(&parent, &folder)).await {
        Ok(Ok(created_path)) => (
            "200 OK",
            serde_json::to_string(&FsMkdirResponse {
                status: "ok".into(),
                created_path: Some(created_path),
                message: "文件夹创建成功".into(),
            })
            .unwrap_or_default(),
        ),
        Ok(Err(e)) => ("400 Bad Request", err_json(e)),
        Err(e) => ("500 Internal Server Error", err_json(format!("远端建目录异常: {e}"))),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteTypeTextPayload {
    pub access_password: String,
    pub text: String,
    #[serde(default)]
    pub press_enter: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteTypeTextResponse {
    pub status: String,
    pub injected_chars: usize,
    pub message: String,
}

async fn handle_type_text_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: RemoteTypeTextPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&RemoteTypeTextResponse {
                    status: "error".into(),
                    injected_chars: 0,
                    message: "无效的远程文字注入请求格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&RemoteTypeTextResponse {
                status: "rejected".into(),
                injected_chars: 0,
                message: "密码错误次数过多，请 1 分钟后再试".into(),
            })
            .unwrap_or_default(),
        );
    }

    if matches!(
        state.authenticate_password(&payload.access_password, peer_ip),
        PasswordAuthKind::Invalid
    ) {
        state.record_auth_failure(peer_ip);
        return (
            "403 Forbidden",
            serde_json::to_string(&RemoteTypeTextResponse {
                status: "rejected".into(),
                injected_chars: 0,
                message: "连接密码校验未通过，无法向目标主机输入文字".into(),
            })
            .unwrap_or_default(),
        );
    }
    state.clear_auth_failure(peer_ip);

    let text = payload.text.trim_matches('\0').to_string();
    if text.trim().is_empty() && !payload.press_enter {
        return (
            "400 Bad Request",
            serde_json::to_string(&RemoteTypeTextResponse {
                status: "error".into(),
                injected_chars: 0,
                message: "输入文字不能为空".into(),
            })
            .unwrap_or_default(),
        );
    }
    if text.chars().count() > MAX_CHAT_TEXT_CHARS {
        return (
            "413 Payload Too Large",
            serde_json::to_string(&RemoteTypeTextResponse {
                status: "error".into(),
                injected_chars: 0,
                message: format!("单次输入超过 {MAX_CHAT_TEXT_CHARS} 字上限"),
            })
            .unwrap_or_default(),
        );
    }

    let press_enter = payload.press_enter;
    #[cfg(test)]
    let inject_res: Result<usize, String> = Ok(text.chars().filter(|&c| c != '\r').count());
    #[cfg(not(test))]
    let inject_res: Result<usize, String> = tokio::task::spawn_blocking(move || {
        crate::platform::inject_unicode_text(&text, press_enter)
    })
    .await
    .map_err(|e| format!("注入任务异常: {e}"))
    .and_then(|r| r);

    match inject_res {
        Ok(n) => (
            "200 OK",
            serde_json::to_string(&RemoteTypeTextResponse {
                status: "ok".into(),
                injected_chars: n,
                message: if press_enter {
                    format!("已向被控机输入 {n} 字并回车")
                } else {
                    format!("已向被控机光标处输入 {n} 字")
                },
            })
            .unwrap_or_default(),
        ),
        Err(err) => (
            "500 Internal Server Error",
            serde_json::to_string(&RemoteTypeTextResponse {
                status: "error".into(),
                injected_chars: 0,
                message: err,
            })
            .unwrap_or_default(),
        ),
    }
}

pub async fn send_remote_type_text(
    host_ip: &str,
    access_password: &str,
    text: &str,
    press_enter: bool,
) -> Result<RemoteTypeTextResponse, String> {
    send_remote_type_text_on_port(
        host_ip,
        PAIRING_BRIDGE_PORT,
        access_password,
        text,
        press_enter,
    )
    .await
}

pub async fn send_remote_type_text_on_port(
    host_ip: &str,
    port: u16,
    access_password: &str,
    text: &str,
    press_enter: bool,
) -> Result<RemoteTypeTextResponse, String> {
    let client = build_bridge_client(8)?;
    let url = format!("http://{}:{}/v1/type-text", host_ip.trim(), port);
    let body = serde_json::to_string(&RemoteTypeTextPayload {
        access_password: access_password.trim().to_string(),
        text: text.to_string(),
        press_enter,
    })
    .map_err(|e| format!("序列化文字注入请求失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("无法连接被控端 FineDesk 注入文字（请确认对端已更新至最新版）: {e}"))?;
    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: RemoteTypeTextResponse =
        serde_json::from_str(&raw).unwrap_or(RemoteTypeTextResponse {
            status: if status.is_success() { "ok" } else { "error" }.into(),
            injected_chars: 0,
            message: if status.as_u16() == 404 {
                "被控端 FineDesk 版本较旧，暂不支持免驱动语音上屏，请同步更新被控端".into()
            } else if raw.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                raw
            },
        });
    if status.is_success() && parsed.status == "ok" {
        Ok(parsed)
    } else {
        Err(parsed.message)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardPushPayload {
    pub access_password: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardPushResponse {
    pub status: String,
    pub seq: u32,
    pub hash: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardPullPayload {
    pub access_password: String,
    pub since_seq: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardPullResponse {
    pub status: String,
    pub changed: bool,
    pub seq: u32,
    pub text: Option<String>,
    pub hash: Option<String>,
    pub message: String,
}

async fn handle_clipboard_push_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: ClipboardPushPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&ClipboardPushResponse {
                    status: "error".into(),
                    seq: 0,
                    hash: String::new(),
                    message: "无效的剪贴板推送格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };
    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&ClipboardPushResponse {
                status: "rejected".into(),
                seq: 0,
                hash: String::new(),
                message: "密码错误次数过多".into(),
            })
            .unwrap_or_default(),
        );
    }
    if matches!(
        state.authenticate_password(&payload.access_password, peer_ip),
        PasswordAuthKind::Invalid
    ) {
        state.record_auth_failure(peer_ip);
        return (
            "403 Forbidden",
            serde_json::to_string(&ClipboardPushResponse {
                status: "rejected".into(),
                seq: 0,
                hash: String::new(),
                message: "连接密码不正确".into(),
            })
            .unwrap_or_default(),
        );
    }
    state.clear_auth_failure(peer_ip);

    if payload.text.len() > MAX_CLIPBOARD_SYNC_BYTES {
        return (
            "413 Payload Too Large",
            serde_json::to_string(&ClipboardPushResponse {
                status: "error".into(),
                seq: 0,
                hash: String::new(),
                message: "剪贴板文本超出 384KB 同步上限".into(),
            })
            .unwrap_or_default(),
        );
    }
    let hash = clipboard_text_sha256(&payload.text);
    #[cfg(test)]
    let write_res: Result<u32, String> = Ok(crate::platform::clipboard_sequence_number().wrapping_add(1));
    #[cfg(not(test))]
    let write_res: Result<u32, String> = {
        let text = payload.text;
        tokio::task::spawn_blocking(move || crate::platform::write_clipboard_text(&text))
            .await
            .map_err(|e| format!("写入剪贴板任务异常: {e}"))
            .and_then(|r| r)
    };

    match write_res {
        Ok(seq) => (
            "200 OK",
            serde_json::to_string(&ClipboardPushResponse {
                status: "ok".into(),
                seq,
                hash,
                message: "已同步至被控机剪贴板".into(),
            })
            .unwrap_or_default(),
        ),
        Err(err) => (
            "500 Internal Server Error",
            serde_json::to_string(&ClipboardPushResponse {
                status: "error".into(),
                seq: 0,
                hash: String::new(),
                message: err,
            })
            .unwrap_or_default(),
        ),
    }
}

async fn handle_clipboard_pull_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: ClipboardPullPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&ClipboardPullResponse {
                    status: "error".into(),
                    changed: false,
                    seq: 0,
                    text: None,
                    hash: None,
                    message: "无效的剪贴板拉取格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };
    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&ClipboardPullResponse {
                status: "rejected".into(),
                changed: false,
                seq: 0,
                text: None,
                hash: None,
                message: "密码错误次数过多".into(),
            })
            .unwrap_or_default(),
        );
    }
    if matches!(
        state.authenticate_password(&payload.access_password, peer_ip),
        PasswordAuthKind::Invalid
    ) {
        state.record_auth_failure(peer_ip);
        return (
            "403 Forbidden",
            serde_json::to_string(&ClipboardPullResponse {
                status: "rejected".into(),
                changed: false,
                seq: 0,
                text: None,
                hash: None,
                message: "连接密码不正确".into(),
            })
            .unwrap_or_default(),
        );
    }
    state.clear_auth_failure(peer_ip);

    let seq = crate::platform::clipboard_sequence_number();
    if payload.since_seq != 0 && seq == payload.since_seq {
        return (
            "200 OK",
            serde_json::to_string(&ClipboardPullResponse {
                status: "ok".into(),
                changed: false,
                seq,
                text: None,
                hash: None,
                message: "无变化".into(),
            })
            .unwrap_or_default(),
        );
    }

    let read_res = tokio::task::spawn_blocking(crate::platform::read_clipboard_text_sync)
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten();

    match read_res {
        Some(text) if !text.is_empty() && text.len() <= MAX_CLIPBOARD_SYNC_BYTES => {
            let hash = clipboard_text_sha256(&text);
            (
                "200 OK",
                serde_json::to_string(&ClipboardPullResponse {
                    status: "ok".into(),
                    changed: true,
                    seq,
                    text: Some(text),
                    hash: Some(hash),
                    message: "已读取最新剪贴板文本".into(),
                })
                .unwrap_or_default(),
            )
        }
        _ => (
            "200 OK",
            serde_json::to_string(&ClipboardPullResponse {
                status: "ok".into(),
                changed: false,
                seq,
                text: None,
                hash: None,
                message: "无文本内容".into(),
            })
            .unwrap_or_default(),
        ),
    }
}

pub async fn push_remote_clipboard(
    host_ip: &str,
    access_password: &str,
    text: &str,
) -> Result<ClipboardPushResponse, String> {
    push_remote_clipboard_on_port(host_ip, PAIRING_BRIDGE_PORT, access_password, text).await
}

pub async fn push_remote_clipboard_on_port(
    host_ip: &str,
    port: u16,
    access_password: &str,
    text: &str,
) -> Result<ClipboardPushResponse, String> {
    let client = shared_clipboard_bridge_client()?;
    let url = format!("http://{}:{}/v1/clipboard-push", host_ip.trim(), port);
    let body = serde_json::to_string(&ClipboardPushPayload {
        access_password: access_password.trim().to_string(),
        text: text.to_string(),
    })
    .map_err(|e| format!("序列化剪贴板推送失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("推送剪贴板失败: {e}"))?;
    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: ClipboardPushResponse =
        serde_json::from_str(&raw).map_err(|_| format!("HTTP {status}"))?;
    if status.is_success() && parsed.status == "ok" {
        Ok(parsed)
    } else {
        Err(parsed.message)
    }
}

pub async fn pull_remote_clipboard(
    host_ip: &str,
    access_password: &str,
    since_seq: u32,
) -> Result<ClipboardPullResponse, String> {
    pull_remote_clipboard_on_port(host_ip, PAIRING_BRIDGE_PORT, access_password, since_seq).await
}

pub async fn pull_remote_clipboard_on_port(
    host_ip: &str,
    port: u16,
    access_password: &str,
    since_seq: u32,
) -> Result<ClipboardPullResponse, String> {
    let client = shared_clipboard_bridge_client()?;
    let url = format!("http://{}:{}/v1/clipboard-pull", host_ip.trim(), port);
    let body = serde_json::to_string(&ClipboardPullPayload {
        access_password: access_password.trim().to_string(),
        since_seq,
    })
    .map_err(|e| format!("序列化剪贴板拉取失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("拉取剪贴板失败: {e}"))?;
    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: ClipboardPullResponse =
        serde_json::from_str(&raw).map_err(|_| format!("HTTP {status}"))?;
    if status.is_success() && parsed.status == "ok" {
        Ok(parsed)
    } else {
        Err(parsed.message)
    }
}

pub async fn probe_remote_audio_status(
    host_ip: &str,
) -> Option<crate::platform::AudioEnvironmentStatus> {
    let client = build_bridge_client(3).ok()?;
    let url = format!(
        "http://{}:{}/v1/audio-status",
        host_ip.trim(),
        PAIRING_BRIDGE_PORT
    );
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let raw = resp.text().await.ok()?;
    serde_json::from_str::<crate::platform::AudioEnvironmentStatus>(&raw).ok()
}

/// Real-time client->host virtual microphone PCM passthrough handler (`POST /v1/mic-stream`).
async fn handle_streaming_mic_passthrough(
    mut stream: TcpStream,
    leftover_body: &[u8],
    headers: &HashMap<String, String>,
    peer: SocketAddr,
    state: &PairingBridgeState,
) {
    let _ = stream.set_nodelay(true);
    let password = headers
        .get("x-finedesk-password")
        .map(|s| s.trim())
        .unwrap_or("");

    if state.is_rate_limited(peer.ip()) {
        let _ = write_simple_http_json(
            &mut stream,
            "429 Too Many Requests",
            r#"{"status":"rejected","message":"密码错误次数过多，请 1 分钟后再试"}"#,
        )
        .await;
        return;
    }

    if matches!(
        state.authenticate_password(password, peer.ip()),
        PasswordAuthKind::Invalid
    ) {
        state.record_auth_failure(peer.ip());
        let _ = write_simple_http_json(
            &mut stream,
            "403 Forbidden",
            r#"{"status":"rejected","message":"连接密码不正确，无法建立麦克风通道"}"#,
        )
        .await;
        return;
    }
    state.clear_auth_failure(peer.ip());

    #[cfg(not(test))]
    let audio_env = tokio::task::spawn_blocking(crate::platform::probe_audio_environment)
        .await
        .ok();
    #[cfg(not(test))]
    if !audio_env.as_ref().is_some_and(|e| e.virtual_mic_ready) {
        let _ = write_simple_http_json(
            &mut stream,
            "412 Precondition Failed",
            r#"{"status":"missing_driver","message":"VIRTUAL_MIC_MISSING: 被控机尚未安装免费虚拟麦克风驱动（VB-CABLE），请先在被控机 FineDesk 高级诊断点击「一键安装虚拟麦克风」。"}"#,
        )
        .await;
        return;
    }

    // Preempt any previous active mic stream cleanly and advance generation token
    #[allow(unused_variables)]
    let my_gen = ACTIVE_HOST_MIC_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let stop_flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = ACTIVE_HOST_MIC_STOP.lock() {
        if let Some(prev) = g.replace(stop_flag.clone()) {
            prev.store(true, Ordering::SeqCst);
        }
    }

    // Automatically switch host default mic to CABLE Output during active remote mic session
    // (preserving previous physical mic ID so we restore it automatically when remote disconnects).
    #[cfg(not(test))]
    {
        let needs_switch = ACTIVE_HOST_MIC_RESTORE
            .lock()
            .ok()
            .is_some_and(|g| g.is_none());
        if needs_switch {
            if let Ok(sw) =
                tokio::task::spawn_blocking(crate::platform::activate_host_virtual_mic_default)
                    .await
            {
                if sw.switched_to_virtual {
                    if let Ok(mut g) = ACTIVE_HOST_MIC_RESTORE.lock() {
                        if g.is_none() {
                            *g = Some(sw);
                        }
                    }
                }
            }
        }
    }

    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(32);

    #[cfg(not(test))]
    {
        let player_stop = stop_flag.clone();
        std::thread::spawn(move || {
            let _ = crate::platform::run_host_virtual_mic_playback(rx, player_stop);
        });
    }
    #[cfg(test)]
    let _rx_keep = rx;

    let ready_resp = "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nREADY\n";
    if stream.write_all(ready_resp.as_bytes()).await.is_err() {
        stop_flag.store(true, Ordering::SeqCst);
        #[cfg(not(test))]
        if ACTIVE_HOST_MIC_GEN.load(Ordering::SeqCst) == my_gen {
            let prev = ACTIVE_HOST_MIC_RESTORE.lock().ok().and_then(|mut g| g.take());
            if let Some(sw) = prev {
                let _ = tokio::task::spawn_blocking(move || {
                    crate::platform::restore_host_previous_mic_default(&sw);
                })
                .await;
            }
        }
        return;
    }
    let _ = stream.flush().await;

    if !leftover_body.is_empty() {
        let _ = tx.try_send(leftover_body.to_vec());
    }

    let mut buf = [0u8; 3840];
    loop {
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        match tokio::time::timeout(Duration::from_secs(25), stream.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => {
                // Drop oldest/overflow frames rather than stalling TCP read so latency stays < 40ms
                let _ = tx.try_send(buf[..n].to_vec());
            }
        }
    }

    stop_flag.store(true, Ordering::SeqCst);

    // Restore host's previous physical microphone automatically once the last active remote mic ends
    #[cfg(not(test))]
    if ACTIVE_HOST_MIC_GEN.load(Ordering::SeqCst) == my_gen {
        let prev = ACTIVE_HOST_MIC_RESTORE.lock().ok().and_then(|mut g| g.take());
        if let Some(sw) = prev {
            let _ = tokio::task::spawn_blocking(move || {
                crate::platform::restore_host_previous_mic_default(&sw);
            })
            .await;
        }
    }
}

async fn write_simple_http_json(stream: &mut TcpStream, status_line: &str, json_body: &str) {
    let resp = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
        json_body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

/// Connect to remote FineDesk host `:47995/v1/mic-stream`, verify auth & virtual mic driver,
/// and return a raw blocking `std::net::TcpStream` ready to stream 48kHz mono 16-bit PCM frames.
pub fn open_remote_mic_tcp_stream(
    host_ip: &str,
    port: u16,
    access_password: &str,
) -> Result<std::net::TcpStream, String> {
    use std::io::{Read, Write};
    use std::net::ToSocketAddrs;
    let addr = format!("{}:{}", host_ip.trim(), port);
    let sock_addr = addr
        .to_socket_addrs()
        .map_err(|e| format!("解析被控端音频地址失败（{addr}）：{e}"))?
        .next()
        .ok_or_else(|| format!("无法解析被控端音频地址（{addr}）"))?;
    let mut tcp = std::net::TcpStream::connect_timeout(&sock_addr, Duration::from_secs(4))
        .map_err(|e| format!("无法连接被控端 FineDesk 音频通道（{addr}）：{e}"))?;
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(6)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(4)));

    let req = format!(
        "POST /v1/mic-stream HTTP/1.1\r\nHost: {}\r\nX-FineDesk-Password: {}\r\nX-FineDesk-Sample-Rate: 48000\r\nX-FineDesk-Channels: 1\r\nConnection: close\r\n\r\n",
        host_ip.trim(),
        access_password.trim()
    );
    tcp.write_all(req.as_bytes())
        .map_err(|e| format!("发送麦克风握手请求失败: {e}"))?;
    tcp.flush()
        .map_err(|e| format!("刷新麦克风握手失败: {e}"))?;

    // Read HTTP response header + first line cleanly
    let mut resp_buf = Vec::with_capacity(512);
    let mut tmp = [0u8; 256];
    let header_end = loop {
        let n = tcp
            .read(&mut tmp)
            .map_err(|e| format!("等待被控端麦克风通道回应失败: {e}"))?;
        if n == 0 {
            return Err("被控端提前关闭了麦克风通道（请确认被控端已更新至最新版 FineDesk）".into());
        }
        resp_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_header_end(&resp_buf) {
            break pos;
        }
        if resp_buf.len() > 4096 {
            return Err("被控端音频通道返回了异常响应头".into());
        }
    };

    let head = String::from_utf8_lossy(&resp_buf[..header_end]);
    let status_line = head.lines().next().unwrap_or("");
    if status_line.contains(" 200 ") {
        let _ = tcp.set_read_timeout(None);
        return Ok(tcp);
    }

    // Read remaining JSON error body cleanly
    let mut body_bytes = resp_buf[header_end + 4..].to_vec();
    let _ = tcp.set_read_timeout(Some(Duration::from_millis(400)));
    while let Ok(n) = tcp.read(&mut tmp) {
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&tmp[..n]);
        if body_bytes.len() > 4096 {
            break;
        }
    }
    let body_str = String::from_utf8_lossy(&body_bytes);
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body_str) {
        if let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
            return Err(msg.to_string());
        }
    }
    if status_line.contains("404") {
        return Err("被控端 FineDesk 版本较旧，暂不支持实时虚拟麦克风透传，请同步更新被控端".into());
    }
    Err(format!("开启远程麦克风失败：{status_line}"))
}

fn handle_mutual_trust_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: MutualTrustPayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&MutualTrustResponse {
                    status: "error".into(),
                    trusted_ips: vec![],
                    message: "无效的双向信任请求格式".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&MutualTrustResponse {
                status: "rejected".into(),
                trusted_ips: vec![],
                message: "密码错误次数过多，请 1 分钟后再试".into(),
            })
            .unwrap_or_default(),
        );
    }

    // Security invariant: ONLY holders of this host's permanent access password may establish
    // permanent mutual trust. Temporary assistance invites MUST NEVER persist mutual trust!
    match state.authenticate_password(&payload.host_access_password, peer_ip) {
        PasswordAuthKind::Permanent => {
            state.clear_auth_failure(peer_ip);
        }
        PasswordAuthKind::TempInvite(_) => {
            return (
                "403 Forbidden",
                serde_json::to_string(&MutualTrustResponse {
                    status: "rejected".into(),
                    trusted_ips: vec![],
                    message: "临时协助邀请码仅支持当次临时连接，不建立永久双向信任".into(),
                })
                .unwrap_or_default(),
            );
        }
        PasswordAuthKind::Invalid => {
            state.record_auth_failure(peer_ip);
            return (
                "403 Forbidden",
                serde_json::to_string(&MutualTrustResponse {
                    status: "rejected".into(),
                    trusted_ips: vec![],
                    message: "主机连接密码不正确，拒绝建立双向信任".into(),
                })
                .unwrap_or_default(),
            );
        }
    }

    let peer_pwd = payload.peer_access_password.trim().to_string();
    if peer_pwd.is_empty() || peer_pwd.len() > 64 {
        return (
            "400 Bad Request",
            serde_json::to_string(&MutualTrustResponse {
                status: "error".into(),
                trusted_ips: vec![],
                message: "对端连接密码为空或长度无效".into(),
            })
            .unwrap_or_default(),
        );
    }

    let observed_ip = peer_ip.to_string();
    let mut trusted_ips: Vec<String> = vec![observed_ip.clone()];
    for raw_ip in &payload.peer_ips {
        if trusted_ips.len() >= 6 {
            break;
        }
        let cleaned = raw_ip.trim();
        if let Ok(v4) = cleaned.parse::<Ipv4Addr>() {
            if !v4.is_loopback() && (is_tailscale_cgnat_v4(v4) || is_rfc1918_lan_v4(v4)) {
                let s = v4.to_string();
                if !trusted_ips.iter().any(|x| x == &s) {
                    trusted_ips.push(s);
                }
            }
        }
    }

    let peer_name = {
        let trimmed = payload.peer_name.trim();
        if trimmed.is_empty() {
            observed_ip.clone()
        } else {
            trimmed.chars().take(64).collect()
        }
    };

    state.notify_mutual_trust(IncomingMutualTrust {
        peer_name,
        observed_ip,
        peer_ips: trusted_ips.clone(),
        peer_access_password: peer_pwd,
        peer_max_refresh_hz: payload.peer_max_refresh_hz.clamp(60, 240),
    });

    (
        "200 OK",
        serde_json::to_string(&MutualTrustResponse {
            status: "ok".into(),
            trusted_ips,
            message: "已自动建立双向信任（聊天、传文件与互连免密）".into(),
        })
        .unwrap_or_default(),
    )
}

pub async fn send_remote_mutual_trust(
    host_ip: &str,
    payload: &MutualTrustPayload,
) -> Result<MutualTrustResponse, String> {
    send_remote_mutual_trust_on_port(host_ip, PAIRING_BRIDGE_PORT, payload).await
}

pub async fn send_remote_mutual_trust_on_port(
    host_ip: &str,
    port: u16,
    payload: &MutualTrustPayload,
) -> Result<MutualTrustResponse, String> {
    let client = build_bridge_client(5)?;
    let url = format!("http://{}:{}/v1/mutual-trust", host_ip.trim(), port);
    let body = serde_json::to_string(payload).map_err(|e| format!("序列化双向信任请求失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("发送双向信任握手失败: {e}"))?;
    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: MutualTrustResponse =
        serde_json::from_str(&raw).map_err(|_| format!("HTTP {status}"))?;
    if status.is_success() && parsed.status == "ok" {
        Ok(parsed)
    } else {
        Err(parsed.message)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolDirectRelayRequest {
    #[serde(default)]
    pub access_password: Option<String>,
    #[serde(default)]
    pub target_mac: Option<String>,
    #[serde(default)]
    pub broadcast_ip: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub slot_id: Option<String>,
    #[serde(default)]
    pub envelope: Option<crate::engines::relay::RelayCipherEnvelope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolDirectRelayResponse {
    pub status: String, // "ok" | "rejected" | "error"
    pub target_mac: Option<String>,
    #[serde(default)]
    pub destinations: Vec<String>,
    pub message: String,
}

async fn handle_wol_relay_request(
    body: &str,
    peer_ip: IpAddr,
    state: &PairingBridgeState,
) -> (&'static str, String) {
    let payload: WolDirectRelayRequest = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(_) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&WolDirectRelayResponse {
                    status: "error".into(),
                    target_mac: None,
                    destinations: vec![],
                    message: "无效的 WoL 代唤醒请求 JSON".into(),
                })
                .unwrap_or_default(),
            );
        }
    };

    if state.is_rate_limited(peer_ip) {
        return (
            "429 Too Many Requests",
            serde_json::to_string(&WolDirectRelayResponse {
                status: "rejected".into(),
                target_mac: None,
                destinations: vec![],
                message: "鉴权失败次数过多，请 1 分钟后再试".into(),
            })
            .unwrap_or_default(),
        );
    }

    let (mac_str, bcast_str, port) = if let Some(pwd) = payload
        .access_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !matches!(
            state.authenticate_password(pwd, peer_ip),
            PasswordAuthKind::Permanent
        ) {
            state.record_auth_failure(peer_ip);
            return (
                "403 Forbidden",
                serde_json::to_string(&WolDirectRelayResponse {
                    status: "rejected".into(),
                    target_mac: None,
                    destinations: vec![],
                    message: "仅限本机固定连接密码（拒绝临时邀请码或无效密码）发起直连 WoL 代理".into(),
                })
                .unwrap_or_default(),
            );
        }
        state.clear_auth_failure(peer_ip);
        let Some(mac) = payload
            .target_mac
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            return (
                "400 Bad Request",
                serde_json::to_string(&WolDirectRelayResponse {
                    status: "error".into(),
                    target_mac: None,
                    destinations: vec![],
                    message: "缺少 target_mac 参数".into(),
                })
                .unwrap_or_default(),
            );
        };
        (
            mac,
            payload.broadcast_ip.clone(),
            payload.port.unwrap_or(crate::engines::wol::DEFAULT_WOL_PORT),
        )
    } else if let (Some(slot_id), Some(envelope)) = (
        payload
            .slot_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        payload.envelope.as_ref(),
    ) {
        let channels = state.get_wol_channels();
        let local_macs = tokio::task::spawn_blocking(crate::platform::detect_local_physical_macs)
            .await
            .unwrap_or_default();
        let dec_res = {
            let Ok(mut cache) = state.wol_replay_cache.lock() else {
                return (
                    "500 Internal Server Error",
                    serde_json::to_string(&WolDirectRelayResponse {
                        status: "error".into(),
                        target_mac: None,
                        destinations: vec![],
                        message: "防重放缓存锁异常".into(),
                    })
                    .unwrap_or_default(),
                );
            };
            crate::engines::wol::verify_and_decrypt_direct_wol_envelope(
                &channels,
                slot_id,
                envelope,
                &local_macs,
                &mut cache,
                unix_now_secs(),
            )
        };
        match dec_res {
            Ok(cmd) => {
                state.clear_auth_failure(peer_ip);
                (cmd.target_mac, cmd.broadcast_ip, cmd.port)
            }
            Err(err) => {
                state.record_auth_failure(peer_ip);
                return (
                    "403 Forbidden",
                    serde_json::to_string(&WolDirectRelayResponse {
                        status: "rejected".into(),
                        target_mac: None,
                        destinations: vec![],
                        message: err,
                    })
                    .unwrap_or_default(),
                );
            }
        }
    } else {
        state.record_auth_failure(peer_ip);
        return (
            "401 Unauthorized",
            serde_json::to_string(&WolDirectRelayResponse {
                status: "rejected".into(),
                target_mac: None,
                destinations: vec![],
                message: "缺少 access_password 或 WoL 加密通道信封".into(),
            })
            .unwrap_or_default(),
        );
    };

    let mac_bytes = match crate::engines::wol::parse_mac_address(&mac_str) {
        Ok(b) => b,
        Err(e) => {
            return (
                "400 Bad Request",
                serde_json::to_string(&WolDirectRelayResponse {
                    status: "error".into(),
                    target_mac: Some(mac_str),
                    destinations: vec![],
                    message: e,
                })
                .unwrap_or_default(),
            );
        }
    };
    let formatted_mac = crate::engines::wol::format_mac_address(&mac_bytes);
    let broadcast_ip = bcast_str
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<Ipv4Addr>().ok());
    let local_lan_ips: Vec<Ipv4Addr> = tokio::task::spawn_blocking(crate::platform::detect_local_lan_ipv4s)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| s.parse::<Ipv4Addr>().ok())
        .collect();

    match crate::engines::wol::wake_lan_direct(&mac_bytes, broadcast_ip, port, &local_lan_ips) {
        Ok(routes) => (
            "200 OK",
            serde_json::to_string(&WolDirectRelayResponse {
                status: "ok".into(),
                target_mac: Some(formatted_mac),
                destinations: routes,
                message: "已通过直连节点代理发送 102 字节 Magic Packet".into(),
            })
            .unwrap_or_default(),
        ),
        Err(err) => (
            "500 Internal Server Error",
            serde_json::to_string(&WolDirectRelayResponse {
                status: "error".into(),
                target_mac: Some(formatted_mac),
                destinations: vec![],
                message: err,
            })
            .unwrap_or_default(),
        ),
    }
}

pub async fn send_direct_wol_relay_on_port(
    host_ip: &str,
    port: u16,
    req: &WolDirectRelayRequest,
) -> Result<WolDirectRelayResponse, String> {
    let client = build_bridge_client(5)?;
    let url = format!("http://{}:{}/v1/wol-relay", host_ip.trim(), port);
    let body = serde_json::to_string(req).map_err(|e| format!("序列化 WoL 代理请求失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("发送直连 WoL 代理请求失败: {e}"))?;
    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: WolDirectRelayResponse =
        serde_json::from_str(&raw).map_err(|_| format!("HTTP {status}"))?;
    if status.is_success() && parsed.status == "ok" {
        Ok(parsed)
    } else {
        Err(parsed.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::chat::send_chat_message_to_peer_on_port;
    use crate::engines::file_transfer::{percent_encode_utf8, send_file_to_peer_on_port};

    #[test]
    fn enforces_tailscale_and_optional_lan_peers_strictly() {
        // Strict Tailscale-only mode (`allow_lan = false`)
        assert!(is_allowed_tailscale_peer("100.64.0.1".parse().unwrap()));
        assert!(is_allowed_tailscale_peer("100.127.255.254".parse().unwrap()));
        assert!(is_allowed_tailscale_peer("127.0.0.1".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("192.168.10.50".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("10.0.0.5".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("172.16.5.2".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("8.8.8.8".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("100.63.255.255".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("100.128.0.1".parse().unwrap()));

        // Tailscale + Private LAN mode (`allow_lan = true`)
        assert!(is_allowed_peer("100.64.0.10".parse().unwrap(), true));
        assert!(is_allowed_peer("192.168.10.50".parse().unwrap(), true));
        assert!(is_allowed_peer("10.20.30.40".parse().unwrap(), true));
        assert!(is_allowed_peer("172.16.0.1".parse().unwrap(), true));
        assert!(is_allowed_peer("172.31.255.254".parse().unwrap(), true));
        assert!(is_allowed_peer("127.0.0.1".parse().unwrap(), true));

        // Public / non-RFC1918 / Clash Fake-IP MUST ALWAYS be blocked even with `allow_lan = true`
        assert!(!is_allowed_peer("8.8.8.8".parse().unwrap(), true));
        assert!(!is_allowed_peer("1.1.1.1".parse().unwrap(), true));
        assert!(!is_allowed_peer("172.15.255.255".parse().unwrap(), true));
        assert!(!is_allowed_peer("172.32.0.1".parse().unwrap(), true));
        assert!(!is_allowed_peer("192.169.0.1".parse().unwrap(), true));
        assert!(!is_allowed_peer("198.18.0.1".parse().unwrap(), true));
        assert!(!is_allowed_peer("100.63.255.255".parse().unwrap(), true));
        assert!(!is_allowed_peer("100.128.0.1".parse().unwrap(), true));
    }

    #[tokio::test]
    async fn bridge_rejects_wrong_password_and_rate_limits() {
        let mut cfg = HostPairingConfig::default();
        cfg.access_password = "888666".into();
        cfg.sunshine_username = Some("admin".into());
        cfg.sunshine_password = Some("secret".into());

        let state = Arc::new(PairingBridgeState::new("office-pc".into(), cfg));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let st_clone = state.clone();
        let server_task = tokio::spawn(async move {
            let cb_pair = Arc::new(|_req: IncomingPairApproval| {});
            let cb_file = Arc::new(|_f: IncomingFileReceived| {});
            let cb_chat = Arc::new(|_c: IncomingChatMessage| {});
            loop {
                if let Ok((stream, peer)) = listener.accept().await {
                    let st = st_clone.clone();
                    let cp = cb_pair.clone();
                    let cf = cb_file.clone();
                    let cc = cb_chat.clone();
                    tokio::spawn(async move {
                        let _ = handle_http_connection(stream, peer, st, cp, cf, cc).await;
                    });
                }
            }
        });

        let client = build_bridge_client(5).unwrap();
        let ping: BridgePingInfo = serde_json::from_str(
            &client
                .get(format!("http://127.0.0.1:{port}/v1/ping"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(ping.online);
        assert!(ping.sunshine_bound);
        assert!(ping.file_transfer_supported);
        assert!(ping.folder_transfer_supported);
        assert!(ping.chat_supported);

        // 5 wrong attempts -> 6th attempt must be rate-limited (429)
        for attempt in 1..=6 {
            let resp = client
                .post(format!("http://127.0.0.1:{port}/v1/pair-request"))
                .header("Content-Type", "application/json")
                .body(r#"{"client_name":"laptop","pin":"1234","access_password":"000000"}"#)
                .send()
                .await
                .unwrap();
            if attempt <= 5 {
                assert_eq!(resp.status().as_u16(), 403);
            } else {
                assert_eq!(resp.status().as_u16(), 429);
            }
        }

        server_task.abort();
    }

    #[tokio::test]
    async fn streaming_file_transfer_verifies_sha256_dedups_and_blocks_attacks() {
        let base_tmp = std::env::temp_dir().join(format!("finedesk_ft_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base_tmp);
        let recv_dir = base_tmp.join("recv");
        let send_dir = base_tmp.join("send");
        std::fs::create_dir_all(&send_dir).unwrap();

        let src_file = send_dir.join("测试报告 2026.bin");
        // 320 KB payload spanning multiple 64 KB streaming chunks
        let payload: Vec<u8> = (0..(320 * 1024)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src_file, &payload).unwrap();

        let mut cfg = HostPairingConfig::default();
        cfg.access_password = "246810".into();

        let state = Arc::new(
            PairingBridgeState::new("office-host".into(), cfg).with_receive_dir(recv_dir.clone()),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let received_events: Arc<Mutex<Vec<IncomingFileReceived>>> =
            Arc::new(Mutex::new(Vec::new()));
        let recv_ev_clone = received_events.clone();

        let st_clone = state.clone();
        let server_task = tokio::spawn(async move {
            let cb_pair = Arc::new(|_req: IncomingPairApproval| {});
            let cb_file = Arc::new(move |ev: IncomingFileReceived| {
                if let Ok(mut g) = recv_ev_clone.lock() {
                    g.push(ev);
                }
            });
            let cb_chat = Arc::new(|_c: IncomingChatMessage| {});
            loop {
                if let Ok((stream, peer)) = listener.accept().await {
                    let st = st_clone.clone();
                    let cp = cb_pair.clone();
                    let cf = cb_file.clone();
                    let cc = cb_chat.clone();
                    tokio::spawn(async move {
                        let _ = handle_http_connection(stream, peer, st, cp, cf, cc).await;
                    });
                }
            }
        });

        // 1. Valid streaming transfer with Chinese filename
        let res1 = send_file_to_peer_on_port(
            "127.0.0.1",
            port,
            "246810",
            &src_file,
            "office-pc-2",
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(res1.status, "ok");
        assert_eq!(res1.file_name.as_deref(), Some("测试报告 2026.bin"));
        assert_eq!(res1.size_bytes, payload.len() as u64);
        let saved1 = PathBuf::from(res1.saved_path.unwrap());
        assert_eq!(std::fs::read(&saved1).unwrap(), payload);

        // 2. Sending again must NOT overwrite — auto-renames to `测试报告 2026 (1).bin`
        let res2 = send_file_to_peer_on_port(
            "127.0.0.1",
            port,
            "246810",
            &src_file,
            "office-pc-2",
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(res2.file_name.as_deref(), Some("测试报告 2026 (1).bin"));
        assert_eq!(received_events.lock().unwrap().len(), 2);

        // 3. Wrong password rejected with clear error
        let bad_pwd = send_file_to_peer_on_port(
            "127.0.0.1",
            port,
            "999999",
            &src_file,
            "office-pc-2",
            |_| {},
        )
        .await;
        assert!(bad_pwd.is_err());
        assert!(bad_pwd.unwrap_err().contains("密码不正确"));

        // 4. Tampered SHA256 rejected with 422 AND leaves ZERO `.part` files behind
        let client = build_bridge_client(5).unwrap();
        let bad_sha_resp = client
            .post(format!("http://127.0.0.1:{port}/v1/file-upload"))
            .header("X-FineDesk-Password", "246810")
            .header("X-FineDesk-Filename", percent_encode_utf8("tampered.bin"))
            .header("X-FineDesk-Sha256", "0".repeat(64))
            .body(vec![1u8, 2, 3, 4])
            .send()
            .await
            .unwrap();
        assert_eq!(bad_sha_resp.status().as_u16(), 422);
        let leftovers: Vec<_> = std::fs::read_dir(&recv_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".part"))
            .collect();
        assert!(leftovers.is_empty(), "must delete .part file on SHA256 mismatch");

        // 5. Path traversal filename rejected with 400
        let traversal_resp = client
            .post(format!("http://127.0.0.1:{port}/v1/file-upload"))
            .header("X-FineDesk-Password", "246810")
            .header("X-FineDesk-Filename", percent_encode_utf8("../../evil.exe"))
            .header("X-FineDesk-Sha256", "a".repeat(64))
            .body(vec![1u8, 2, 3])
            .send()
            .await
            .unwrap();
        assert_eq!(traversal_resp.status().as_u16(), 400);

        // 6. Unlimited size check: a 10 GiB Content-Length upload passes auth + header checks
        //    with `100 Continue` (NOT 413 Payload Too Large) and cleans up `.part` when aborted.
        {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut raw = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}"))
                .await
                .unwrap();
            let ten_gib: u64 = 10 * 1024 * 1024 * 1024;
            let req = format!(
                "POST /v1/file-upload HTTP/1.1\r\n\
                 Host: 127.0.0.1:{port}\r\n\
                 Content-Length: {ten_gib}\r\n\
                 Expect: 100-continue\r\n\
                 X-FineDesk-Password: 246810\r\n\
                 X-FineDesk-Filename: big_iso_10gb.iso\r\n\
                 X-FineDesk-Sha256: {}\r\n\
                 Connection: close\r\n\r\n",
                "b".repeat(64)
            );
            raw.write_all(req.as_bytes()).await.unwrap();
            let mut hs = [0u8; 256];
            let n = tokio::time::timeout(Duration::from_secs(3), raw.read(&mut hs))
                .await
                .unwrap()
                .unwrap();
            let hs_str = String::from_utf8_lossy(&hs[..n]);
            assert!(
                hs_str.contains("100 Continue"),
                "expected 100 Continue for 10 GiB upload, got: {hs_str}"
            );
            drop(raw);
            tokio::time::sleep(Duration::from_millis(80)).await;
            let part_leftovers: Vec<_> = std::fs::read_dir(&recv_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().contains(".part."))
                .collect();
            assert!(
                part_leftovers.is_empty(),
                "must clean up .part file after aborted large upload"
            );
        }

        server_task.abort();
        let _ = std::fs::remove_dir_all(&base_tmp);
    }

    #[tokio::test]
    async fn folder_transfer_and_p2p_chat_work_end_to_end() {
        let base_tmp =
            std::env::temp_dir().join(format!("finedesk_folder_chat_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base_tmp);
        let recv_dir = base_tmp.join("recv");
        let send_folder = base_tmp.join("项目资料 2026");
        std::fs::create_dir_all(send_folder.join("子目录/空目录")).unwrap();
        std::fs::write(send_folder.join("readme.txt"), "你好 FineDesk!").unwrap();
        std::fs::write(send_folder.join("子目录/数据.bin"), vec![42u8; 90_000]).unwrap();

        let mut cfg = HostPairingConfig::default();
        cfg.access_password = "357911".into();
        let state = Arc::new(
            PairingBridgeState::new("office-host".into(), cfg).with_receive_dir(recv_dir.clone()),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let chat_events: Arc<Mutex<Vec<IncomingChatMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let chat_ev_clone = chat_events.clone();
        let st_clone = state.clone();

        let server_task = tokio::spawn(async move {
            let cb_pair = Arc::new(|_req: IncomingPairApproval| {});
            let cb_file = Arc::new(|_ev: IncomingFileReceived| {});
            let cb_chat = Arc::new(move |msg: IncomingChatMessage| {
                if let Ok(mut g) = chat_ev_clone.lock() {
                    g.push(msg);
                }
            });
            loop {
                if let Ok((stream, peer)) = listener.accept().await {
                    let st = st_clone.clone();
                    let cp = cb_pair.clone();
                    let cf = cb_file.clone();
                    let cc = cb_chat.clone();
                    tokio::spawn(async move {
                        let _ = handle_http_connection(stream, peer, st, cp, cf, cc).await;
                    });
                }
            }
        });

        // 1. Folder transfer preserves nested tree, Chinese names, and empty subdir
        let folder_res = send_file_to_peer_on_port(
            "127.0.0.1",
            port,
            "357911",
            &send_folder,
            "office-pc-2",
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(folder_res.status, "ok");
        assert!(folder_res.is_folder);
        assert_eq!(folder_res.item_count, 2);
        let restored_root = PathBuf::from(folder_res.saved_path.unwrap());
        assert_eq!(
            std::fs::read_to_string(restored_root.join("readme.txt")).unwrap(),
            "你好 FineDesk!"
        );
        assert_eq!(
            std::fs::read(restored_root.join("子目录/数据.bin")).unwrap().len(),
            90_000
        );
        assert!(restored_root.join("子目录/空目录").is_dir());

        // Second send of same folder auto-dedups without overwriting
        let folder_res2 = send_file_to_peer_on_port(
            "127.0.0.1",
            port,
            "357911",
            &send_folder,
            "office-pc-2",
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(folder_res2.file_name.as_deref(), Some("项目资料 2026 (1)"));

        // 2. Authenticated P2P chat message delivery + wrong-password rejection
        let chat_ok = send_chat_message_to_peer_on_port(
            "127.0.0.1",
            port,
            "357911",
            "office-pc-2",
            "报表已经发过去了，请查收！",
            "msg-001",
        )
        .await
        .unwrap();
        assert_eq!(chat_ok.status, "ok");
        assert_eq!(chat_events.lock().unwrap().len(), 1);
        assert_eq!(
            chat_events.lock().unwrap()[0].text,
            "报表已经发过去了，请查收！"
        );

        let chat_bad = send_chat_message_to_peer_on_port(
            "127.0.0.1",
            port,
            "000000",
            "office-pc-2",
            "hi",
            "msg-002",
        )
        .await;
        assert!(chat_bad.is_err());
        assert!(chat_bad.unwrap_err().contains("密码不正确"));

        server_task.abort();
        let _ = std::fs::remove_dir_all(&base_tmp);
    }

    #[tokio::test]
    async fn temp_invite_code_roundtrip_redeem_chat_and_revoke() {
        let mut cfg = HostPairingConfig::default();
        cfg.access_password = "999888".into();
        let state = Arc::new(PairingBridgeState::new("host-alpha".into(), cfg));

        let inv = state.create_temp_invite(30, true);
        assert_ne!(inv.temp_password, "999888");
        assert_eq!(inv.status, "waiting");

        // Encode & decode embedded inside a realistic WeChat message
        let payload = TempInviteCodePayload {
            v: 1,
            invite_id: inv.invite_id.clone(),
            host_name: "host-alpha".into(),
            candidate_ips: vec!["192.168.10.50".into(), "100.64.0.10".into()],
            temp_password: inv.temp_password.clone(),
            expires_at_unix: inv.expires_at_unix,
            host_max_refresh_hz: 120,
            tailscale_auth_key: None,
        };
        let code = encode_temp_invite_code(&payload).unwrap();
        let pasted_wechat = format!("帮我远程看一下电脑，打开 FineDesk 点「协助他人」粘贴：\n{code}\n谢谢！");
        let decoded = decode_temp_invite_code(&pasted_wechat).unwrap();
        assert_eq!(decoded.invite_id, inv.invite_id);
        assert_eq!(decoded.temp_password, inv.temp_password);
        assert_eq!(decoded.candidate_ips.len(), 2);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let st_clone = state.clone();
        let server_task = tokio::spawn(async move {
            let cb_pair = Arc::new(|_req: IncomingPairApproval| {});
            let cb_file = Arc::new(|_ev: IncomingFileReceived| {});
            let cb_chat = Arc::new(|_msg: IncomingChatMessage| {});
            loop {
                if let Ok((stream, peer)) = listener.accept().await {
                    let st = st_clone.clone();
                    let cp = cb_pair.clone();
                    let cf = cb_file.clone();
                    let cc = cb_chat.clone();
                    tokio::spawn(async move {
                        let _ = handle_http_connection(stream, peer, st, cp, cf, cc).await;
                    });
                }
            }
        });

        // 1. Valid temp invite redeem succeeds & marks invite active
        let redeem = send_remote_invite_redeem_on_port("127.0.0.1", port, "helper-pc", &inv.temp_password)
            .await
            .unwrap();
        assert_eq!(redeem.status, "ok");
        assert_eq!(state.get_temp_invite().unwrap().status, "active");

        // 2. Chat using temp password works while invite is active
        let chat_ok = send_chat_message_to_peer_on_port(
            "127.0.0.1",
            port,
            &inv.temp_password,
            "helper-pc",
            "正在协助排查中",
            "tmp-msg-1",
        )
        .await;
        assert!(chat_ok.is_ok());

        // 3. Revoking temp invite immediately blocks temp password on both redeem & chat
        let revoked = state.revoke_temp_invite_async(false).await.unwrap();
        assert!(revoked.is_some());
        assert!(state.get_temp_invite().is_none());

        let redeem_after =
            send_remote_invite_redeem_on_port("127.0.0.1", port, "helper-pc", &inv.temp_password)
                .await;
        assert!(redeem_after.is_err());

        let chat_after = send_chat_message_to_peer_on_port(
            "127.0.0.1",
            port,
            &inv.temp_password,
            "helper-pc",
            "should fail",
            "tmp-msg-2",
        )
        .await;
        assert!(chat_after.is_err());

        // 4. Permanent password remains completely unaffected
        let perm_chat = send_chat_message_to_peer_on_port(
            "127.0.0.1",
            port,
            "999888",
            "owner-pc",
            "permanent works",
            "perm-msg-1",
        )
        .await;
        assert!(perm_chat.is_ok());

        // 5. Driverless voice-to-text endpoint `/v1/type-text` rejects bad password & accepts Unicode
        let bad_type = send_remote_type_text_on_port("127.0.0.1", port, "000000", "你好世界", false).await;
        assert!(bad_type.is_err());

        let ok_type = send_remote_type_text_on_port("127.0.0.1", port, "999888", "你好 FineDesk，语音输入测试！", true)
            .await
            .unwrap();
        assert_eq!(ok_type.status, "ok");
        assert_eq!(ok_type.injected_chars, "你好 FineDesk，语音输入测试！".chars().count());

        // 6. Bidirectional clipboard sync endpoints enforce auth & return hash/seq
        assert!(push_remote_clipboard_on_port("127.0.0.1", port, "000000", "secret").await.is_err());
        let pushed = push_remote_clipboard_on_port("127.0.0.1", port, "999888", "跨机剪贴板同步测试 ABC")
            .await
            .unwrap();
        assert_eq!(pushed.status, "ok");
        assert_eq!(pushed.hash, clipboard_text_sha256("跨机剪贴板同步测试 ABC"));

        let pulled = pull_remote_clipboard_on_port("127.0.0.1", port, "999888", 0)
            .await
            .unwrap();
        assert_eq!(pulled.status, "ok");

        // 6b. Verify HTTP/1.1 Keep-Alive handles multiple sequential clipboard pulls on a single raw TCP socket
        {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut ka = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}"))
                .await
                .unwrap();
            let payload = r#"{"access_password":"999888","since_seq":0}"#;
            let req = format!(
                "POST /v1/clipboard-pull HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                payload.len(),
                payload
            );
            for _ in 0..3 {
                ka.write_all(req.as_bytes()).await.unwrap();
                ka.flush().await.unwrap();
                let mut resp = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    let n = ka.read(&mut buf).await.unwrap();
                    assert!(n > 0, "keep-alive socket closed unexpectedly");
                    resp.extend_from_slice(&buf[..n]);
                    if let Some(hend) = find_header_end(&resp) {
                        let head = String::from_utf8_lossy(&resp[..hend]);
                        assert!(head.contains("200 OK"));
                        assert!(head.to_ascii_lowercase().contains("connection: keep-alive"));
                        let clen: usize = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if resp.len() >= hend + 4 + clen {
                            break;
                        }
                    }
                }
            }
        }

        // 7. Real-time virtual mic stream endpoint rejects wrong password & accepts valid auth handshake
        let bad_mic = tokio::task::spawn_blocking(move || {
            open_remote_mic_tcp_stream("127.0.0.1", port, "000000")
        })
        .await
        .unwrap();
        assert!(bad_mic.is_err());

        let mut mic_sock = tokio::task::spawn_blocking(move || {
            open_remote_mic_tcp_stream("127.0.0.1", port, "999888")
        })
        .await
        .unwrap()
        .unwrap();
        use std::io::Write;
        mic_sock.write_all(&[0u8; 1920]).unwrap();
        drop(mic_sock);

        // 8. Mutual-trust endpoint: rejects temp invite & bad password, accepts permanent password & filters non-private IPs
        let received_trust: Arc<Mutex<Vec<IncomingMutualTrust>>> = Arc::new(Mutex::new(Vec::new()));
        let rt_clone = received_trust.clone();
        state.set_mutual_trust_listener(move |ev| {
            if let Ok(mut g) = rt_clone.lock() {
                g.push(ev);
            }
        });

        let fresh_inv = state.create_temp_invite(600, true);
        let temp_trust_res = send_remote_mutual_trust_on_port(
            "127.0.0.1",
            port,
            &MutualTrustPayload {
                host_access_password: fresh_inv.temp_password.clone(),
                peer_access_password: "112233".into(),
                peer_name: "guest-laptop".into(),
                peer_ips: vec!["100.64.0.20".into()],
                peer_max_refresh_hz: 144,
            },
        )
        .await;
        assert!(
            temp_trust_res.is_err(),
            "temporary assistance invite MUST NEVER establish permanent mutual trust"
        );
        assert!(received_trust.lock().unwrap().is_empty());

        let bad_trust_res = send_remote_mutual_trust_on_port(
            "127.0.0.1",
            port,
            &MutualTrustPayload {
                host_access_password: "000000".into(),
                peer_access_password: "112233".into(),
                peer_name: "attacker".into(),
                peer_ips: vec!["100.64.0.20".into()],
                peer_max_refresh_hz: 120,
            },
        )
        .await;
        assert!(bad_trust_res.is_err());
        assert!(received_trust.lock().unwrap().is_empty());

        let ok_trust = send_remote_mutual_trust_on_port(
            "127.0.0.1",
            port,
            &MutualTrustPayload {
                host_access_password: "999888".into(),
                peer_access_password: "667788".into(),
                peer_name: "Workstation-B".into(),
                peer_ips: vec![
                    "100.64.0.20".into(),
                    "192.168.10.99".into(),
                    "8.8.8.8".into(),
                    "127.0.0.1".into(),
                ],
                peer_max_refresh_hz: 144,
            },
        )
        .await
        .unwrap();
        assert_eq!(ok_trust.status, "ok");
        assert!(ok_trust.trusted_ips.contains(&"100.64.0.20".to_string()));
        assert!(ok_trust.trusted_ips.contains(&"192.168.10.99".to_string()));
        assert!(!ok_trust.trusted_ips.contains(&"8.8.8.8".to_string()));

        let captured = received_trust.lock().unwrap();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].peer_name, "Workstation-B");
        assert_eq!(captured[0].peer_access_password, "667788");
        assert_eq!(captured[0].peer_max_refresh_hz, 144);
        drop(captured);

        // 9. Bidirectional dual-pane file manager endpoints & display_count in /v1/ping
        let ping_v2 = probe_remote_bridge_on_port("127.0.0.1", port).await.unwrap();
        assert!(ping_v2.file_browser_supported);
        assert!(ping_v2.display_count >= 1);

        let fm_root = std::env::temp_dir().join(format!("finedesk_fm_e2e_{}", std::process::id()));
        let fm_remote_dir = fm_root.join("remote_space");
        let fm_local_dir = fm_root.join("local_space");
        let _ = std::fs::remove_dir_all(&fm_root);
        std::fs::create_dir_all(&fm_remote_dir).unwrap();
        std::fs::create_dir_all(&fm_local_dir).unwrap();

        // 9a. TempInvite MUST be rejected for fs-list, fs-mkdir, custom-target upload, and file-download
        assert!(
            crate::engines::file_transfer::fetch_remote_dir_list_on_port(
                "127.0.0.1",
                port,
                &fresh_inv.temp_password,
                Some(fm_remote_dir.to_string_lossy().into_owned()),
                false,
            )
            .await
            .is_err()
        );
        assert!(
            crate::engines::file_transfer::create_remote_dir_on_port(
                "127.0.0.1",
                port,
                &fresh_inv.temp_password,
                &fm_remote_dir.to_string_lossy(),
                "guest_forbidden",
            )
            .await
            .is_err()
        );

        // 9b. Permanent password: create remote subdir + upload to custom target dir (rename & overwrite)
        let mk_res = crate::engines::file_transfer::create_remote_dir_on_port(
            "127.0.0.1",
            port,
            "999888",
            &fm_remote_dir.to_string_lossy(),
            "项目资料",
        )
        .await
        .unwrap();
        let created_sub = mk_res.created_path.unwrap();
        assert!(std::path::Path::new(&created_sub).is_dir());

        let local_src_file = fm_local_dir.join("notes.txt");
        std::fs::write(&local_src_file, "v1-content").unwrap();

        // TempInvite rejected for custom target-dir upload
        assert!(
            crate::engines::file_transfer::send_file_to_peer_on_port_with_options(
                "127.0.0.1",
                port,
                &fresh_inv.temp_password,
                &local_src_file,
                "guest",
                Some(&created_sub),
                false,
                true,
                |_| {},
            )
            .await
            .is_err()
        );

        // Permanent upload into custom remote directory
        let up1 = crate::engines::file_transfer::send_file_to_peer_on_port_with_options(
            "127.0.0.1",
            port,
            "999888",
            &local_src_file,
            "client-pc",
            Some(&created_sub),
            false,
            true,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(up1.file_name.as_deref(), Some("notes.txt"));
        assert_eq!(
            std::fs::read_to_string(std::path::Path::new(&created_sub).join("notes.txt")).unwrap(),
            "v1-content"
        );

        // Overwrite upload replaces existing file cleanly
        std::fs::write(&local_src_file, "v2-overwritten").unwrap();
        let up2 = crate::engines::file_transfer::send_file_to_peer_on_port_with_options(
            "127.0.0.1",
            port,
            "999888",
            &local_src_file,
            "client-pc",
            Some(&created_sub),
            true,
            true,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(up2.file_name.as_deref(), Some("notes.txt"));
        assert_eq!(
            std::fs::read_to_string(std::path::Path::new(&created_sub).join("notes.txt")).unwrap(),
            "v2-overwritten"
        );

        // 9c. Remote fs-list sees the uploaded file
        let listed = crate::engines::file_transfer::fetch_remote_dir_list_on_port(
            "127.0.0.1",
            port,
            "999888",
            Some(created_sub.clone()),
            false,
        )
        .await
        .unwrap();
        assert!(listed.entries.iter().any(|e| e.name == "notes.txt" && !e.is_dir));

        // 9d. Pull single file AND nested folder back from remote -> local target dir
        let remote_file_path = std::path::Path::new(&created_sub).join("notes.txt");
        let dl_local_out = fm_local_dir.join("pulled");
        std::fs::create_dir_all(&dl_local_out).unwrap();

        // TempInvite rejected on download
        assert!(
            crate::engines::file_transfer::download_file_from_peer_on_port(
                "127.0.0.1",
                port,
                &fresh_inv.temp_password,
                &remote_file_path.to_string_lossy(),
                &dl_local_out,
                false,
                |_| {},
            )
            .await
            .is_err()
        );

        // Single file download succeeds & content matches
        let dl_file = crate::engines::file_transfer::download_file_from_peer_on_port(
            "127.0.0.1",
            port,
            "999888",
            &remote_file_path.to_string_lossy(),
            &dl_local_out,
            false,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(dl_file.status, "ok");
        assert!(!dl_file.is_folder);
        assert_eq!(
            std::fs::read_to_string(dl_local_out.join("notes.txt")).unwrap(),
            "v2-overwritten"
        );

        // Whole remote folder download succeeds & directory tree restored
        let dl_folder = crate::engines::file_transfer::download_file_from_peer_on_port(
            "127.0.0.1",
            port,
            "999888",
            &created_sub,
            &dl_local_out,
            false,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(dl_folder.status, "ok");
        assert!(dl_folder.is_folder);
        assert_eq!(dl_folder.item_count, 1);
        assert_eq!(
            std::fs::read_to_string(dl_local_out.join("项目资料").join("notes.txt")).unwrap(),
            "v2-overwritten"
        );

        let _ = std::fs::remove_dir_all(&fm_root);

        server_task.abort();
    }

    #[tokio::test]
    async fn wol_relay_endpoint_enforces_auth_rate_limit_and_shutdown() {
        use crate::engines::wol::{
            WolChannelRole, WolChannelSecretEntry, WolRelayCommand, build_magic_packet,
            encrypt_wol_command,
        };
        use tokio::net::UdpSocket as TokioUdpSocket;

        let mut cfg = HostPairingConfig::default();
        cfg.access_password = "778899".into();
        let state = Arc::new(PairingBridgeState::new("lan-helper".into(), cfg));

        let target_mac = "02:00:00:AA:BB:CC";
        let channel_secret = "direct-wol-channel-secret-2026";
        state.set_wol_channels(vec![WolChannelSecretEntry {
            channel_id: "ch-direct-01".into(),
            label: "LAN".into(),
            secret_dpapi: channel_secret.into(),
            relay_url: None,
            role: WolChannelRole::HelperOnly,
            lan_subnet_cidr: None,
            helper_target_macs: vec![target_mac.into()],
        }]);
        let temp_inv = state.create_temp_invite(30, true);

        let rx_sock = TokioUdpSocket::bind("127.0.0.1:0").await.unwrap();
        let udp_port = rx_sock.local_addr().unwrap().port();

        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let probe_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge_addr = probe_listener.local_addr().unwrap();
        let port = bridge_addr.port();
        drop(probe_listener);

        let st_clone = state.clone();
        let srv = tokio::spawn(async move {
            let cb_pair = Arc::new(|_req: IncomingPairApproval| {});
            let cb_file = Arc::new(|_ev: IncomingFileReceived| {});
            let cb_chat = Arc::new(|_msg: IncomingChatMessage| {});
            let _ = run_pairing_bridge_listener_with_shutdown(
                bridge_addr,
                st_clone,
                cb_pair,
                cb_file,
                cb_chat,
                shutdown_rx,
            )
            .await;
        });

        // Wait briefly for listener bind
        for _ in 0..20 {
            if probe_remote_bridge_on_port("127.0.0.1", port).await.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // 1. Reject temp invite password
        let temp_res = send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: Some(temp_inv.temp_password.clone()),
                target_mac: Some(target_mac.into()),
                broadcast_ip: Some("127.0.0.1".into()),
                port: Some(udp_port),
                slot_id: None,
                envelope: None,
            },
        )
        .await;
        assert!(temp_res.is_err());

        // 2. Permanent password succeeds and emits exact 102-byte Magic Packet
        let perm_res = send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: Some("778899".into()),
                target_mac: Some(target_mac.into()),
                broadcast_ip: Some("127.0.0.1".into()),
                port: Some(udp_port),
                slot_id: None,
                envelope: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(perm_res.status, "ok");

        let mut buf = [0u8; 256];
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), rx_sock.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 102);
        assert_eq!(
            &buf[..n],
            &build_magic_packet(&[0x02, 0x00, 0x00, 0xAA, 0xBB, 0xCC])
        );

        // 3. Valid WolChannel cipher envelope succeeds, and replay is rejected
        let cmd = WolRelayCommand {
            v: 1,
            request_id: "direct-req-001".into(),
            target_mac: target_mac.into(),
            target_name: "Office-PC".into(),
            broadcast_ip: Some("127.0.0.1".into()),
            port: udp_port,
            issued_at_unix: unix_now_secs(),
            sender_name: "Laptop".into(),
        };
        let (slot_id, env) = encrypt_wol_command(channel_secret, &cmd, 120).unwrap();

        let env_res = send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: None,
                target_mac: None,
                broadcast_ip: None,
                port: None,
                slot_id: Some(slot_id.clone()),
                envelope: Some(env.clone()),
            },
        )
        .await
        .unwrap();
        assert_eq!(env_res.status, "ok");

        let (n2, _) = tokio::time::timeout(Duration::from_secs(2), rx_sock.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n2, 102);

        // Replay MUST be rejected
        let replay_res = send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: None,
                target_mac: None,
                broadcast_ip: None,
                port: None,
                slot_id: Some(slot_id),
                envelope: Some(env),
            },
        )
        .await;
        assert!(replay_res.is_err());

        // 4. Repeated bad auth attempts trigger 429 rate limit
        for _ in 0..4 {
            let _ = send_direct_wol_relay_on_port(
                "127.0.0.1",
                port,
                &WolDirectRelayRequest {
                    access_password: Some("000000".into()),
                    target_mac: Some(target_mac.into()),
                    broadcast_ip: Some("127.0.0.1".into()),
                    port: Some(udp_port),
                    slot_id: None,
                    envelope: None,
                },
            )
            .await;
        }
        let rl = send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: Some("000000".into()),
                target_mac: Some(target_mac.into()),
                broadcast_ip: Some("127.0.0.1".into()),
                port: Some(udp_port),
                slot_id: None,
                envelope: None,
            },
        )
        .await
        .unwrap_err();
        assert!(rl.contains("次数过多"));

        // 5. Shutdown signal cleanly releases bound port so another listener can immediately rebind
        let _ = shutdown_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), srv).await;
        let rebound = TcpListener::bind(bridge_addr).await;
        assert!(rebound.is_ok(), "listener port must be released after shutdown");
    }
}
