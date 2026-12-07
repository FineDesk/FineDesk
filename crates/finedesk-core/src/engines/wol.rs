use std::collections::{HashSet, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::Path;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::engines::pairing_bridge::{decode_base64url, encode_base64url, unix_now_secs};
use crate::engines::relay::{
    MAX_RELAY_ENVELOPE_BYTES, MAX_RELAY_TTL_SECS, MIN_RELAY_TTL_SECS, RelayCipherEnvelope,
    normalize_relay_url,
};
use crate::platform::{
    WolAdapterSnapshot, WolHostProbeSnapshot, decrypt_local_secret, encrypt_local_secret,
    fill_random_bytes, is_encrypted_local_secret,
};

pub const WOL_PROTOCOL_VERSION: u8 = 1;
pub const DEFAULT_WOL_PORT: u16 = 9;
pub const DEFAULT_HELPER_POLL_INTERVAL_SECS: u64 = 20;
pub const MIN_HELPER_POLL_INTERVAL_SECS: u64 = 5;
pub const MAX_HELPER_POLL_INTERVAL_SECS: u64 = 120;
pub const WOL_RELAY_TTL_SECS: u64 = 120;
pub const WOL_COMMAND_MAX_SKEW_SECS: u64 = 300;
pub const WOL_INVITE_PREFIX: &str = "FD-WOL:";
pub const WOL_REPLAY_CACHE_CAPACITY: usize = 256;

const WOL_MASTER_KEY_DOMAIN: &[u8] = b"finedesk-wol-v1-master:";
const WOL_SLOT_ID_DOMAIN: &[u8] = b"finedesk-wol-v1-slot:";
const WOL_AEAD_KEY_DOMAIN: &[u8] = b"finedesk-wol-v1-aead:";
const WOL_AEAD_AAD_PREFIX: &[u8] = b"finedesk-wol-v1:";

fn default_controller_role() -> WolChannelRole {
    WolChannelRole::ControllerOnly
}

fn default_helper_poll_interval_secs() -> u64 {
    DEFAULT_HELPER_POLL_INTERVAL_SECS
}

fn default_wol_port() -> u16 {
    DEFAULT_WOL_PORT
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WolChannelRole {
    /// Only sends WoL commands; NEVER polls relay (prevents self-burn of own slot).
    ControllerOnly,
    /// Polls relay for configured target MACs on its LAN and emits Magic Packets.
    HelperOnly,
    /// Can both send WoL commands and poll ONLY for `helper_target_macs` (never its own MACs).
    HelperAndController,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolChannelSecretEntry {
    pub channel_id: String,
    pub label: String,
    /// DPAPI-encrypted channel secret (`dpapi:v1:...`) when persisted on Windows.
    pub secret_dpapi: String,
    #[serde(default)]
    pub relay_url: Option<String>,
    #[serde(default = "default_controller_role")]
    pub role: WolChannelRole,
    #[serde(default)]
    pub lan_subnet_cidr: Option<String>,
    #[serde(default)]
    pub helper_target_macs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolLocalConfig {
    #[serde(default)]
    pub helper_enabled: bool,
    #[serde(default = "default_helper_poll_interval_secs")]
    pub helper_poll_interval_secs: u64,
    #[serde(default)]
    pub channels: Vec<WolChannelSecretEntry>,
}

impl Default for WolLocalConfig {
    fn default() -> Self {
        Self {
            helper_enabled: false,
            helper_poll_interval_secs: DEFAULT_HELPER_POLL_INTERVAL_SECS,
            channels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolChannelInvite {
    pub v: u8,
    pub channel_id: String,
    pub label: String,
    pub secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
    #[serde(default)]
    pub target_macs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolRelayCommand {
    pub v: u8,
    pub request_id: String,
    pub target_mac: String,
    #[serde(default)]
    pub target_name: String,
    #[serde(default)]
    pub broadcast_ip: Option<String>,
    #[serde(default = "default_wol_port")]
    pub port: u16,
    pub issued_at_unix: u64,
    #[serde(default)]
    pub sender_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WolSendStatus {
    LanDirectSent,
    RelayQueued,
    AlreadyQueued,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolWakeResult {
    pub status: WolSendStatus,
    pub target_mac: String,
    pub slot_id: Option<String>,
    pub destinations: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolHelperPollOutcome {
    pub woken_targets: Vec<WolWakeResult>,
    pub rate_limited_backoff_secs: Option<u64>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WolStepStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolReadinessStep {
    pub id: String,
    pub title: String,
    pub status: WolStepStatus,
    pub summary: String,
    pub detail: String,
    pub action_hint: Option<String>,
    pub can_autofix_fast_startup: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolReadinessReport {
    pub overall_status: WolStepStatus,
    pub primary_mac: Option<String>,
    pub primary_ipv4: Option<String>,
    pub primary_subnet_mask: Option<String>,
    pub primary_broadcast_ip: Option<String>,
    pub adapter_name: Option<String>,
    pub fast_startup_enabled: Option<bool>,
    pub steps: Vec<WolReadinessStep>,
}

/// Bounded FIFO + HashSet replay guard rejecting duplicate `request_id`s across WoL polls.
#[derive(Debug, Clone)]
pub struct WolReplayCache {
    capacity: usize,
    order: VecDeque<String>,
    seen: HashSet<String>,
}

impl Default for WolReplayCache {
    fn default() -> Self {
        Self::new(WOL_REPLAY_CACHE_CAPACITY)
    }
}

impl WolReplayCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            order: VecDeque::with_capacity(cap),
            seen: HashSet::with_capacity(cap),
        }
    }

    /// Returns `true` if `request_id` is fresh and inserted; `false` if empty or already seen.
    pub fn check_and_insert(&mut self, request_id: &str) -> bool {
        let key = request_id.trim();
        if key.is_empty() || self.seen.contains(key) {
            return false;
        }
        if self.order.len() >= self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.seen.remove(&evicted);
            }
        }
        let owned = key.to_string();
        self.order.push_back(owned.clone());
        self.seen.insert(owned);
        true
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

/// Generate a fresh 16-char lowercase hex `channel_id` and 32-byte base64url CSPRNG channel secret.
pub fn generate_channel_id_and_secret() -> Result<(String, String), String> {
    let mut id_bytes = [0u8; 8];
    let mut secret_bytes = [0u8; 32];
    fill_random_bytes(&mut id_bytes)?;
    fill_random_bytes(&mut secret_bytes)?;
    Ok((hex::encode(id_bytes), encode_base64url(&secret_bytes)))
}

pub fn generate_wol_request_id() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    fill_random_bytes(&mut bytes)?;
    Ok(hex::encode(bytes))
}

pub fn decrypt_channel_secret(entry: &WolChannelSecretEntry) -> Result<String, String> {
    let raw = entry.secret_dpapi.trim();
    if raw.is_empty() {
        return Err("WoL 通道密钥为空，请重新导入通道口令".into());
    }
    let (plain, _) = decrypt_local_secret(raw)?;
    let trimmed = plain.trim().to_string();
    if trimmed.is_empty() {
        return Err("WoL 通道密钥为空".into());
    }
    Ok(trimmed)
}

pub fn encrypt_channel_secret(plaintext: &str) -> Result<String, String> {
    let trimmed = plaintext.trim();
    if trimmed.is_empty() {
        return Err("WoL 通道密钥不能为空".into());
    }
    if is_encrypted_local_secret(trimmed) {
        return Ok(trimmed.to_string());
    }
    encrypt_local_secret(trimmed)
}

/// Load `wol-config.json` from `path`, decrypting `secret_dpapi` entries in-memory and
/// transparently migrating any legacy plaintext secret to Windows DPAPI on disk.
pub fn load_wol_local_config_at(path: &Path) -> WolLocalConfig {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return WolLocalConfig::default();
    };
    let Ok(mut cfg) = serde_json::from_str::<WolLocalConfig>(&raw) else {
        return WolLocalConfig::default();
    };
    cfg.helper_poll_interval_secs = cfg
        .helper_poll_interval_secs
        .clamp(MIN_HELPER_POLL_INTERVAL_SECS, MAX_HELPER_POLL_INTERVAL_SECS);

    let mut needs_resave = false;
    for entry in &mut cfg.channels {
        if !entry.secret_dpapi.trim().is_empty() {
            match decrypt_local_secret(&entry.secret_dpapi) {
                Ok((plain, was_encrypted)) => {
                    entry.secret_dpapi = plain;
                    if !was_encrypted {
                        needs_resave = true;
                    }
                }
                Err(_) => {
                    // Config copied from another Windows account/machine: clear unreadable secret
                    entry.secret_dpapi.clear();
                    needs_resave = true;
                }
            }
        }
        entry.helper_target_macs = normalize_mac_list(&entry.helper_target_macs);
    }

    if needs_resave {
        let _ = save_wol_local_config_at(path, &cfg);
    }
    cfg
}

/// Persist `WolLocalConfig` to `path`, encrypting every channel secret via Windows DPAPI before writing.
pub fn save_wol_local_config_at(path: &Path, cfg: &WolLocalConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 WoL 配置目录失败: {e}"))?;
    }

    let mut disk_cfg = cfg.clone();
    disk_cfg.helper_poll_interval_secs = disk_cfg
        .helper_poll_interval_secs
        .clamp(MIN_HELPER_POLL_INTERVAL_SECS, MAX_HELPER_POLL_INTERVAL_SECS);

    for entry in &mut disk_cfg.channels {
        entry.channel_id = entry.channel_id.trim().to_ascii_lowercase();
        entry.label = entry.label.trim().to_string();
        entry.helper_target_macs = normalize_mac_list(&entry.helper_target_macs);
        let raw_secret = entry.secret_dpapi.trim();
        if !raw_secret.is_empty() && !is_encrypted_local_secret(raw_secret) {
            entry.secret_dpapi = encrypt_local_secret(raw_secret)?;
        }
    }

    let json = serde_json::to_string_pretty(&disk_cfg)
        .map_err(|e| format!("序列化 WoL 配置失败: {e}"))?;
    std::fs::write(path, json).map_err(|e| format!("写入 WoL 配置失败: {e}"))
}

pub fn encode_wol_channel_invite(invite: &WolChannelInvite) -> Result<String, String> {
    if invite.v != WOL_PROTOCOL_VERSION {
        return Err(format!("不支持的 WoL 通道口令版本 v{}", invite.v));
    }
    if invite.channel_id.trim().is_empty() || invite.secret.trim().is_empty() {
        return Err("WoL 通道口令缺少 channel_id 或 secret".into());
    }
    let normalized = WolChannelInvite {
        v: WOL_PROTOCOL_VERSION,
        channel_id: invite.channel_id.trim().to_ascii_lowercase(),
        label: invite.label.trim().to_string(),
        secret: invite.secret.trim().to_string(),
        relay_url: invite
            .relay_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        target_macs: normalize_mac_list(&invite.target_macs),
    };
    let json =
        serde_json::to_vec(&normalized).map_err(|e| format!("编码 WoL 通道口令失败: {e}"))?;
    Ok(format!("{WOL_INVITE_PREFIX}{}", encode_base64url(&json)))
}

pub fn decode_wol_channel_invite(raw: &str) -> Result<WolChannelInvite, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请先粘贴 WoL 通道口令（FD-WOL:...）".into());
    }

    let mut parsed: WolChannelInvite = if let Some(pos) = trimmed.find(WOL_INVITE_PREFIX) {
        let rest = &trimmed[pos + WOL_INVITE_PREFIX.len()..];
        let token: String = rest
            .chars()
            .take_while(|c| {
                c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '=' || *c == '+' || *c == '/'
            })
            .collect();
        let bytes = decode_base64url(&token)?;
        serde_json::from_slice(&bytes).map_err(|e| format!("解析 WoL 通道口令失败: {e}"))?
    } else if trimmed.starts_with('{') {
        serde_json::from_str(trimmed).map_err(|e| format!("解析 WoL 通道 JSON 失败: {e}"))?
    } else {
        return Err("未识别到有效的 WoL 通道口令（应以 FD-WOL: 开头）".into());
    };

    if parsed.v != WOL_PROTOCOL_VERSION {
        return Err(format!("WoL 通道口令版本不兼容（v{}）", parsed.v));
    }
    parsed.channel_id = parsed.channel_id.trim().to_ascii_lowercase();
    parsed.label = parsed.label.trim().to_string();
    parsed.secret = parsed.secret.trim().to_string();
    if parsed.channel_id.is_empty() || parsed.secret.is_empty() {
        return Err("WoL 通道口令缺少必要字段（channel_id / secret）".into());
    }
    if let Some(ref url) = parsed.relay_url {
        let u = url.trim();
        if u.is_empty() {
            parsed.relay_url = None;
        } else {
            parsed.relay_url = Some(normalize_relay_url(u)?);
        }
    }
    let mut normalized_macs = Vec::new();
    for raw_mac in &parsed.target_macs {
        let t = raw_mac.trim();
        if t.is_empty() {
            continue;
        }
        let m = parse_mac_address(t)?;
        let fmt = format_mac_address(&m);
        if !normalized_macs.contains(&fmt) {
            normalized_macs.push(fmt);
        }
    }
    parsed.target_macs = normalized_macs;
    Ok(parsed)
}

fn normalize_mac_list(macs: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for m in macs {
        if let Ok(parsed) = parse_mac_address(m) {
            let formatted = format_mac_address(&parsed);
            if !out.contains(&formatted) {
                out.push(formatted);
            }
        }
    }
    out
}

/// Parse a MAC address (`AA:BB:CC:DD:EE:FF`, `AA-BB-CC-DD-EE-FF`, `AABB.CCDD.EEFF`, or `AABBCCDDEEFF`).
/// Rejects invalid syntax, all-zeros (`00:00:00:00:00:00`), and broadcast (`FF:FF:FF:FF:FF:FF`).
pub fn parse_mac_address(raw: &str) -> Result<[u8; 6], String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("MAC 地址不能为空".into());
    }

    let hex_only: String = if trimmed.contains(':') || trimmed.contains('-') || trimmed.contains('.') {
        let parts: Vec<&str> = trimmed.split([':', '-', '.']).collect();
        let valid_groups = (parts.len() == 6 && parts.iter().all(|p| p.len() == 2))
            || (parts.len() == 3 && parts.iter().all(|p| p.len() == 4));
        if !valid_groups {
            return Err(format!("MAC 地址格式无效: {trimmed}"));
        }
        parts.concat()
    } else {
        trimmed.to_string()
    };

    if hex_only.len() != 12 || !hex_only.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("MAC 地址格式无效（需 12 位十六进制）: {trimmed}"));
    }

    let decoded = hex::decode(&hex_only).map_err(|_| format!("MAC 地址十六进制无效: {trimmed}"))?;
    let mac: [u8; 6] = decoded
        .try_into()
        .map_err(|_| format!("MAC 地址长度无效: {trimmed}"))?;

    if mac == [0, 0, 0, 0, 0, 0] {
        return Err("无效的 MAC 地址（不能为全 0）".into());
    }
    if mac == [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF] {
        return Err("无效的 MAC 地址（不能为全 FF 广播地址）".into());
    }

    Ok(mac)
}

pub fn format_mac_address(mac: &[u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}

pub fn normalize_mac_address(raw: &str) -> Result<String, String> {
    let bytes = parse_mac_address(raw)?;
    Ok(format_mac_address(&bytes))
}

pub fn prefix_len_to_netmask(prefix_len: u8) -> Result<Ipv4Addr, String> {
    if prefix_len > 32 {
        return Err(format!("子网前缀长度无效: /{prefix_len}"));
    }
    let mask_u32 = if prefix_len == 0 {
        0u32
    } else {
        u32::MAX << (32 - prefix_len)
    };
    Ok(Ipv4Addr::from(mask_u32))
}

fn parse_subnet_mask_u32(mask_or_prefix: &str) -> Result<u32, String> {
    let trimmed = mask_or_prefix.trim();
    if trimmed.is_empty() {
        return Err("子网掩码或前缀不能为空".into());
    }
    let prefix_candidate = trimmed.strip_prefix('/').unwrap_or(trimmed);
    if !prefix_candidate.contains('.') && prefix_candidate.bytes().all(|b| b.is_ascii_digit()) {
        let prefix: u8 = prefix_candidate
            .parse()
            .map_err(|_| format!("子网前缀无效: {trimmed}"))?;
        return prefix_len_to_netmask(prefix).map(u32::from);
    }

    let mask_ip: Ipv4Addr = trimmed
        .parse()
        .map_err(|_| format!("子网掩码格式无效: {trimmed}"))?;
    let mask_u32 = u32::from(mask_ip);
    // Valid subnet mask in binary is contiguous 1s followed by contiguous 0s: (!mask) + 1 is power of 2 (or mask == 0)
    let inverted = !mask_u32;
    if (inverted & inverted.wrapping_add(1)) != 0 {
        return Err(format!("子网掩码不是连续网络掩码: {trimmed}"));
    }
    Ok(mask_u32)
}

pub fn compute_directed_broadcast(
    ip: Ipv4Addr,
    subnet_mask_or_prefix: &str,
) -> Result<Ipv4Addr, String> {
    let mask_u32 = parse_subnet_mask_u32(subnet_mask_or_prefix)?;
    Ok(Ipv4Addr::from(u32::from(ip) | !mask_u32))
}

pub fn ip_in_cidr(ip: Ipv4Addr, cidr: &str) -> Result<bool, String> {
    let trimmed = cidr.trim();
    let (net_s, mask_s) = trimmed
        .split_once('/')
        .ok_or_else(|| format!("CIDR 格式无效（应如 192.168.1.0/24）: {trimmed}"))?;
    let net_ip: Ipv4Addr = net_s
        .trim()
        .parse()
        .map_err(|_| format!("CIDR 网络地址无效: {trimmed}"))?;
    let mask_u32 = parse_subnet_mask_u32(mask_s.trim())?;
    Ok((u32::from(ip) & mask_u32) == (u32::from(net_ip) & mask_u32))
}

/// Build an exact standard 102-byte Wake-on-LAN Magic Packet:
/// 6 bytes of `0xFF` followed by 16 repetitions of the 6-byte target MAC address.
pub fn build_magic_packet(mac: &[u8; 6]) -> [u8; 102] {
    let mut pkt = [0u8; 102];
    pkt[..6].fill(0xFF);
    for i in 0..16 {
        let start = 6 + i * 6;
        pkt[start..start + 6].copy_from_slice(mac);
    }
    pkt
}

/// Send a single 102-byte UDP Magic Packet, optionally binding to a specific local IPv4 interface
/// so multi-homed Windows hosts with virtual adapters (Tailscale/Hyper-V/Clash) send out the physical NIC.
pub fn send_lan_magic_packet(
    bind_ip: Option<Ipv4Addr>,
    dest_ip: Ipv4Addr,
    port: u16,
    mac: &[u8; 6],
) -> Result<(), String> {
    let effective_port = if port == 0 { DEFAULT_WOL_PORT } else { port };
    let bind_addr = SocketAddrV4::new(bind_ip.unwrap_or(Ipv4Addr::UNSPECIFIED), 0);
    let sock = UdpSocket::bind(bind_addr)
        .map_err(|e| format!("绑定本地 UDP 端口 {} 失败: {e}", bind_addr.ip()))?;
    sock.set_broadcast(true)
        .map_err(|e| format!("开启 UDP SO_BROADCAST 失败: {e}"))?;

    let pkt = build_magic_packet(mac);
    let dest = SocketAddrV4::new(dest_ip, effective_port);
    let sent = sock
        .send_to(&pkt, dest)
        .map_err(|e| format!("发送 Magic Packet 至 {dest} 失败: {e}"))?;
    if sent != pkt.len() {
        return Err(format!("Magic Packet 发送字节数不完整（{sent}/102）"));
    }
    Ok(())
}

/// Send a 102-byte Magic Packet directly on the LAN.
/// - Sends to `broadcast_ip` (if provided) on `port`.
/// - For `255.255.255.255` fallback (skipped when `broadcast_ip` is loopback for tests),
///   binds to each detected physical LAN IPv4 so multi-homed Windows hosts transmit out the real NIC.
pub fn wake_lan_direct(
    mac: &[u8; 6],
    broadcast_ip: Option<Ipv4Addr>,
    port: u16,
    local_lan_ips: &[Ipv4Addr],
) -> Result<Vec<String>, String> {
    let effective_port = if port == 0 { DEFAULT_WOL_PORT } else { port };
    let mut sent_routes = Vec::new();
    let mut errors = Vec::new();

    if let Some(bcast) = broadcast_ip {
        if bcast.is_loopback() {
            let bind = if local_lan_ips.contains(&Ipv4Addr::LOCALHOST) {
                Some(Ipv4Addr::LOCALHOST)
            } else {
                None
            };
            match send_lan_magic_packet(bind, bcast, effective_port, mac) {
                Ok(()) => {
                    sent_routes.push(format!("{bcast}:{effective_port}"));
                    return Ok(sent_routes);
                }
                Err(e) => return Err(e),
            }
        }

        if local_lan_ips.is_empty() {
            match send_lan_magic_packet(None, bcast, effective_port, mac) {
                Ok(()) => sent_routes.push(format!("0.0.0.0 -> {bcast}:{effective_port}")),
                Err(e) => errors.push(e),
            }
        } else {
            let mut directed_ok = false;
            for &local_ip in local_lan_ips {
                if local_ip.is_loopback() {
                    continue;
                }
                match send_lan_magic_packet(Some(local_ip), bcast, effective_port, mac) {
                    Ok(()) => {
                        directed_ok = true;
                        sent_routes.push(format!("{local_ip} -> {bcast}:{effective_port}"));
                    }
                    Err(e) => errors.push(e),
                }
            }
            if !directed_ok {
                match send_lan_magic_packet(None, bcast, effective_port, mac) {
                    Ok(()) => sent_routes.push(format!("0.0.0.0 -> {bcast}:{effective_port}")),
                    Err(e) => errors.push(e),
                }
            }
        }
    }

    // 255.255.255.255 fallback bound explicitly to each physical LAN IPv4
    let global_bcast = Ipv4Addr::BROADCAST;
    if broadcast_ip != Some(global_bcast) {
        if local_lan_ips.is_empty() {
            match send_lan_magic_packet(None, global_bcast, effective_port, mac) {
                Ok(()) => sent_routes.push(format!("0.0.0.0 -> {global_bcast}:{effective_port}")),
                Err(e) => errors.push(e),
            }
        } else {
            for &local_ip in local_lan_ips {
                if local_ip.is_loopback() {
                    continue;
                }
                match send_lan_magic_packet(Some(local_ip), global_bcast, effective_port, mac) {
                    Ok(()) => {
                        sent_routes.push(format!("{local_ip} -> {global_bcast}:{effective_port}"))
                    }
                    Err(e) => errors.push(e),
                }
            }
        }
    }

    if sent_routes.is_empty() {
        Err(if errors.is_empty() {
            "未能找到可用的本地网卡发送 Magic Packet".into()
        } else {
            errors.join("；")
        })
    } else {
        Ok(sent_routes)
    }
}

pub fn derive_wol_master_key(channel_secret: &str) -> Result<[u8; 32], String> {
    let trimmed = channel_secret.trim();
    if trimmed.is_empty() {
        return Err("WoL 通道密钥不能为空".into());
    }
    let mut hasher = Sha256::new();
    hasher.update(WOL_MASTER_KEY_DOMAIN);
    hasher.update(trimmed.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

/// Per-target 64-char lowercase hex `slot_id = hex(SHA256("finedesk-wol-v1-slot:" || master_key || target_mac_bytes))`.
pub fn derive_wol_slot_id(master_key: &[u8; 32], target_mac: &[u8; 6]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(WOL_SLOT_ID_DOMAIN);
    hasher.update(master_key);
    hasher.update(target_mac);
    hex::encode(hasher.finalize())
}

fn derive_wol_aead_key(master_key: &[u8; 32], salt: &[u8; 16]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(WOL_AEAD_KEY_DOMAIN);
    hasher.update(master_key);
    hasher.update(salt);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn build_wol_aad(slot_id: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(WOL_AEAD_AAD_PREFIX.len() + slot_id.len());
    aad.extend_from_slice(WOL_AEAD_AAD_PREFIX);
    aad.extend_from_slice(slot_id.as_bytes());
    aad
}

pub fn encrypt_wol_command(
    channel_secret: &str,
    cmd: &WolRelayCommand,
    ttl_secs: u64,
) -> Result<(String, RelayCipherEnvelope), String> {
    if cmd.v != WOL_PROTOCOL_VERSION {
        return Err(format!("WoL 中继指令版本无效: v{}", cmd.v));
    }
    if cmd.request_id.trim().is_empty() {
        return Err("WoL 中继指令缺少 request_id".into());
    }
    let target_mac = parse_mac_address(&cmd.target_mac)?;
    let mut normalized_cmd = cmd.clone();
    normalized_cmd.target_mac = format_mac_address(&target_mac);
    if normalized_cmd.port == 0 {
        normalized_cmd.port = DEFAULT_WOL_PORT;
    }

    let master_key = derive_wol_master_key(channel_secret)?;
    let slot_id = derive_wol_slot_id(&master_key, &target_mac);

    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    fill_random_bytes(&mut salt)?;
    fill_random_bytes(&mut nonce_bytes)?;

    let aead_key = derive_wol_aead_key(&master_key, &salt);
    let cipher = Aes256Gcm::new_from_slice(&aead_key)
        .map_err(|e| format!("初始化 WoL AES-256-GCM 加密器失败: {e}"))?;
    let plain_json = serde_json::to_vec(&normalized_cmd)
        .map_err(|e| format!("序列化 WoL 指令失败: {e}"))?;
    let aad = build_wol_aad(&slot_id);

    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &plain_json,
                aad: &aad,
            },
        )
        .map_err(|e| format!("WoL 指令 AES-256-GCM 加密失败: {e}"))?;

    let clamped_ttl = ttl_secs.clamp(MIN_RELAY_TTL_SECS, MAX_RELAY_TTL_SECS);
    let envelope = RelayCipherEnvelope {
        v: WOL_PROTOCOL_VERSION,
        salt: encode_base64url(&salt),
        nonce: encode_base64url(&nonce_bytes),
        ct: encode_base64url(&ciphertext),
        ttl_secs: Some(clamped_ttl),
    };

    let wire_len = serde_json::to_vec(&envelope)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if wire_len > MAX_RELAY_ENVELOPE_BYTES {
        return Err(format!(
            "WoL 加密信封超过大小限制（{wire_len} / {MAX_RELAY_ENVELOPE_BYTES} 字节）"
        ));
    }

    Ok((slot_id, envelope))
}

pub fn decrypt_wol_command(
    channel_secret: &str,
    target_mac: &[u8; 6],
    expected_slot_id: &str,
    envelope: &RelayCipherEnvelope,
) -> Result<WolRelayCommand, String> {
    if envelope.v != WOL_PROTOCOL_VERSION {
        return Err(format!(
            "WoL 密文信封协议版本不兼容（收到 v{}）",
            envelope.v
        ));
    }
    let master_key = derive_wol_master_key(channel_secret)?;
    let derived_slot_id = derive_wol_slot_id(&master_key, target_mac);
    if derived_slot_id != expected_slot_id {
        return Err("WoL 槽位校验失败（slot_id 不匹配）".into());
    }

    let salt_vec = decode_base64url(&envelope.salt).map_err(|_| "WoL 密文 salt 损坏".to_string())?;
    let salt: [u8; 16] = salt_vec
        .try_into()
        .map_err(|_| "WoL 密文 salt 长度无效".to_string())?;

    let nonce_vec =
        decode_base64url(&envelope.nonce).map_err(|_| "WoL 密文 nonce 损坏".to_string())?;
    let nonce_bytes: [u8; 12] = nonce_vec
        .try_into()
        .map_err(|_| "WoL 密文 nonce 长度无效".to_string())?;

    let ct = decode_base64url(&envelope.ct).map_err(|_| "WoL 密文主体损坏".to_string())?;
    let aead_key = derive_wol_aead_key(&master_key, &salt);
    let cipher = Aes256Gcm::new_from_slice(&aead_key)
        .map_err(|e| format!("初始化 WoL AES-256-GCM 解密器失败: {e}"))?;

    let aad = build_wol_aad(&derived_slot_id);
    let plain_bytes = cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &ct,
                aad: &aad,
            },
        )
        .map_err(|_| "WoL 密文解密校验失败（通道密钥不匹配或密文被篡改）".to_string())?;

    let cmd: WolRelayCommand =
        serde_json::from_slice(&plain_bytes).map_err(|e| format!("解析 WoL 指令失败: {e}"))?;
    if cmd.v != WOL_PROTOCOL_VERSION {
        return Err("WoL 指令内部版本不兼容".into());
    }
    if cmd.request_id.trim().is_empty() {
        return Err("WoL 指令缺少 request_id".into());
    }
    let cmd_mac = parse_mac_address(&cmd.target_mac)?;
    if cmd_mac != *target_mac {
        return Err("WoL 指令目标 MAC 与槽位绑定 MAC 不一致".into());
    }
    Ok(cmd)
}

/// Clock-skew-safe freshness check (`|now - issued_at_unix| <= 300s`).
pub fn validate_command_freshness(issued_at_unix: u64, now_unix: u64) -> Result<(), String> {
    let diff = now_unix.abs_diff(issued_at_unix);
    if diff > WOL_COMMAND_MAX_SKEW_SECS {
        return Err(format!(
            "WoL 指令已过期或时钟偏差过大（偏差 {diff} 秒，上限 {WOL_COMMAND_MAX_SKEW_SECS} 秒）"
        ));
    }
    Ok(())
}

/// Verify and decrypt a `RelayCipherEnvelope` received directly by an authorized LAN/Tailscale helper
/// (e.g. `POST /v1/wol-relay` on `:47995`), enforcing role, non-self MAC, freshness, and replay cache.
pub fn verify_and_decrypt_direct_wol_envelope(
    channels: &[WolChannelSecretEntry],
    slot_id: &str,
    envelope: &RelayCipherEnvelope,
    local_macs: &[String],
    replay_cache: &mut WolReplayCache,
    now_unix: u64,
) -> Result<WolRelayCommand, String> {
    let local_mac_set: HashSet<[u8; 6]> = local_macs
        .iter()
        .filter_map(|m| parse_mac_address(m).ok())
        .collect();

    for entry in channels {
        if entry.role == WolChannelRole::ControllerOnly {
            continue;
        }
        let Ok(secret) = decrypt_channel_secret(entry) else {
            continue;
        };
        let Ok(master_key) = derive_wol_master_key(&secret) else {
            continue;
        };
        for raw_mac in &entry.helper_target_macs {
            let Ok(mac_bytes) = parse_mac_address(raw_mac) else {
                continue;
            };
            if local_mac_set.contains(&mac_bytes) {
                continue;
            }
            if derive_wol_slot_id(&master_key, &mac_bytes) == slot_id {
                let cmd = decrypt_wol_command(&secret, &mac_bytes, slot_id, envelope)?;
                validate_command_freshness(cmd.issued_at_unix, now_unix)?;
                if !replay_cache.check_and_insert(&cmd.request_id) {
                    return Err("检测到重复的 WoL request_id（防重放拦截）".into());
                }
                return Ok(cmd);
            }
        }
    }
    Err("未找到匹配的 WoL 代唤醒通道密钥或目标 MAC".into())
}

fn build_wol_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(12))
        .user_agent("FineDesk-WoL/1.0")
        .build()
        .map_err(|e| format!("初始化 WoL HTTP 客户端失败: {e}"))
}

/// Controller-side cross-network wake via the v1 Zero-Knowledge Blind Mailbox.
/// Handles `409 Conflict` (`slot_exists`) cleanly as `WolSendStatus::AlreadyQueued` without
/// deleting the pending slot so an existing wake command is never accidentally discarded.
pub async fn send_wol_via_relay(
    raw_relay_url: &str,
    channel_secret: &str,
    cmd: &WolRelayCommand,
) -> Result<WolWakeResult, String> {
    let base_url = normalize_relay_url(raw_relay_url)?;
    let (slot_id, envelope) = encrypt_wol_command(channel_secret, cmd, WOL_RELAY_TTL_SECS)?;
    let target_mac = format_mac_address(&parse_mac_address(&cmd.target_mac)?);
    let url = format!("{base_url}/v1/mailbox/{slot_id}");
    let body_json =
        serde_json::to_string(&envelope).map_err(|e| format!("编码 WoL 中继载荷失败: {e}"))?;
    let client = build_wol_http_client()?;

    let resp = client
        .put(&url)
        .header("Content-Type", "application/json")
        .body(body_json)
        .send()
        .await
        .map_err(|e| format!("连接 WoL 盲信箱失败（{base_url}）：{e}"))?;

    let status = resp.status().as_u16();
    if status == 409 {
        return Ok(WolWakeResult {
            status: WolSendStatus::AlreadyQueued,
            target_mac,
            slot_id: Some(slot_id),
            destinations: vec![base_url],
            message: "盲信箱中已有该设备的待领取唤醒指令，正等待同局域网在线助手唤醒".into(),
        });
    }
    if status == 429 {
        return Err("盲信箱写入过于频繁（HTTP 429），请稍后再试".into());
    }
    if !(200..=299).contains(&status) {
        let txt = resp.text().await.unwrap_or_default();
        return Err(format!(
            "WoL 盲信箱写入失败（HTTP {status}）：{}",
            txt.chars().take(180).collect::<String>()
        ));
    }

    Ok(WolWakeResult {
        status: WolSendStatus::RelayQueued,
        target_mac,
        slot_id: Some(slot_id),
        destinations: vec![base_url],
        message: "已将加密远程唤醒指令投递至零知识盲信箱，等待局域网助手执行唤醒".into(),
    })
}

/// Helper-side poll for one configured channel.
/// Enforces:
/// - `ControllerOnly` never polls;
/// - optional `lan_subnet_cidr` check against `local_lan_ips`;
/// - `local_macs` self-MAC exclusion (never polls own MAC);
/// - HTTP 429 backoff;
/// - AEAD decryption, clock-skew-safe freshness (`abs_diff <= 300`), and replay guard;
/// - multi-homed LAN UDP Magic Packet emission via `wake_lan_direct`.
pub async fn poll_and_process_wol_channel(
    entry: &WolChannelSecretEntry,
    default_relay_url: &str,
    local_macs: &[String],
    local_lan_ips: &[Ipv4Addr],
    replay_cache: &mut WolReplayCache,
    now_unix: u64,
) -> WolHelperPollOutcome {
    let mut outcome = WolHelperPollOutcome {
        woken_targets: Vec::new(),
        rate_limited_backoff_secs: None,
        errors: Vec::new(),
    };

    if entry.role == WolChannelRole::ControllerOnly {
        return outcome;
    }

    if let Some(cidr) = entry
        .lan_subnet_cidr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let on_expected_lan = local_lan_ips
            .iter()
            .any(|ip| ip_in_cidr(*ip, cidr).unwrap_or(false));
        if !on_expected_lan {
            return outcome;
        }
    }

    let raw_relay = entry
        .relay_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_relay_url);
    let base_url = match normalize_relay_url(raw_relay) {
        Ok(u) => u,
        Err(e) => {
            outcome.errors.push(format!("通道 {} 中继地址无效: {e}", entry.label));
            return outcome;
        }
    };

    let secret = match decrypt_channel_secret(entry) {
        Ok(s) => s,
        Err(e) => {
            outcome.errors.push(format!("通道 {} 解密失败: {e}", entry.label));
            return outcome;
        }
    };
    let master_key = match derive_wol_master_key(&secret) {
        Ok(k) => k,
        Err(e) => {
            outcome.errors.push(format!("通道 {} 密钥派生失败: {e}", entry.label));
            return outcome;
        }
    };

    let local_mac_set: HashSet<[u8; 6]> = local_macs
        .iter()
        .filter_map(|m| parse_mac_address(m).ok())
        .collect();

    let client = match build_wol_http_client() {
        Ok(c) => c,
        Err(e) => {
            outcome.errors.push(e);
            return outcome;
        }
    };

    for raw_target_mac in &entry.helper_target_macs {
        let Ok(mac_bytes) = parse_mac_address(raw_target_mac) else {
            continue;
        };
        if local_mac_set.contains(&mac_bytes) {
            continue;
        }

        let slot_id = derive_wol_slot_id(&master_key, &mac_bytes);
        let url = format!("{base_url}/v1/mailbox/{slot_id}");
        let resp = match client.get(&url).send().await {
            Ok(r) => r,
            Err(e) => {
                outcome
                    .errors
                    .push(format!("轮询盲信箱失败（{base_url}）：{e}"));
                continue;
            }
        };

        let status = resp.status().as_u16();
        if status == 404 {
            continue;
        }
        if status == 429 {
            outcome.rate_limited_backoff_secs = Some(60);
            outcome
                .errors
                .push("盲信箱触发 HTTP 429 限流，助手将自动退避 60 秒".into());
            break;
        }
        if !(200..=299).contains(&status) {
            outcome
                .errors
                .push(format!("轮询盲信箱返回异常 HTTP {status}"));
            continue;
        }

        let body = match resp.text().await {
            Ok(b) => b,
            Err(e) => {
                outcome.errors.push(format!("读取 WoL 密文响应失败: {e}"));
                continue;
            }
        };
        if body.len() > MAX_RELAY_ENVELOPE_BYTES * 2 {
            outcome
                .errors
                .push("WoL 密文体积异常，已拒绝解密".into());
            continue;
        }

        let envelope: RelayCipherEnvelope = match serde_json::from_str(&body) {
            Ok(env) => env,
            Err(e) => {
                outcome.errors.push(format!("解析 WoL 密文信封失败: {e}"));
                continue;
            }
        };

        let cmd = match decrypt_wol_command(&secret, &mac_bytes, &slot_id, &envelope) {
            Ok(c) => c,
            Err(e) => {
                outcome.errors.push(e);
                continue;
            }
        };

        if let Err(e) = validate_command_freshness(cmd.issued_at_unix, now_unix) {
            outcome.errors.push(e);
            continue;
        }

        if !replay_cache.check_and_insert(&cmd.request_id) {
            outcome
                .errors
                .push(format!("拦截重复 WoL 指令 request_id={}", cmd.request_id));
            continue;
        }

        let broadcast_ip = cmd
            .broadcast_ip
            .as_deref()
            .and_then(|s| s.trim().parse::<Ipv4Addr>().ok());
        let port = if cmd.port == 0 {
            DEFAULT_WOL_PORT
        } else {
            cmd.port
        };

        match wake_lan_direct(&mac_bytes, broadcast_ip, port, local_lan_ips) {
            Ok(routes) => {
                outcome.woken_targets.push(WolWakeResult {
                    status: WolSendStatus::LanDirectSent,
                    target_mac: format_mac_address(&mac_bytes),
                    slot_id: Some(slot_id),
                    destinations: routes,
                    message: format!(
                        "已代发送局域网 Magic Packet 唤醒 {}",
                        if cmd.target_name.trim().is_empty() {
                            format_mac_address(&mac_bytes)
                        } else {
                            cmd.target_name.clone()
                        }
                    ),
                });
            }
            Err(e) => outcome.errors.push(e),
        }
    }

    outcome
}

/// Poll all eligible channels in `WolLocalConfig` when `cfg.helper_enabled == true`.
pub async fn poll_wol_config_once(
    cfg: &WolLocalConfig,
    default_relay_url: &str,
    local_macs: &[String],
    local_lan_ips: &[Ipv4Addr],
    replay_cache: &mut WolReplayCache,
) -> WolHelperPollOutcome {
    let mut aggregate = WolHelperPollOutcome {
        woken_targets: Vec::new(),
        rate_limited_backoff_secs: None,
        errors: Vec::new(),
    };
    if !cfg.helper_enabled {
        return aggregate;
    }

    let now = unix_now_secs();
    for entry in &cfg.channels {
        let single = poll_and_process_wol_channel(
            entry,
            default_relay_url,
            local_macs,
            local_lan_ips,
            replay_cache,
            now,
        )
        .await;
        aggregate.woken_targets.extend(single.woken_targets);
        aggregate.errors.extend(single.errors);
        if let Some(backoff) = single.rate_limited_backoff_secs {
            aggregate.rate_limited_backoff_secs = Some(
                aggregate
                    .rate_limited_backoff_secs
                    .map_or(backoff, |cur| cur.max(backoff)),
            );
            break;
        }
    }
    aggregate
}

fn pick_primary_physical_adapter(snapshot: &WolHostProbeSnapshot) -> Option<&WolAdapterSnapshot> {
    let physical: Vec<&WolAdapterSnapshot> =
        snapshot.adapters.iter().filter(|a| !a.is_virtual).collect();
    physical
        .iter()
        .copied()
        .find(|a| !a.is_wireless && a.is_up)
        .or_else(|| physical.iter().copied().find(|a| !a.is_wireless))
        .or_else(|| physical.iter().copied().find(|a| a.is_wireless && a.is_up))
        .or_else(|| physical.into_iter().next())
}

/// Evaluate BIOS/NIC Wake-on-LAN readiness across 4 deterministic wizard steps (`Pass | Warn | Fail`).
pub fn evaluate_wol_readiness(snapshot: &WolHostProbeSnapshot) -> WolReadinessReport {
    let primary = pick_primary_physical_adapter(snapshot);

    let primary_mac = primary.map(|a| a.mac_address.clone());
    let primary_ipv4 = primary.and_then(|a| a.ipv4.clone());
    let primary_subnet_mask = primary
        .and_then(|a| a.prefix_len)
        .and_then(|plen| prefix_len_to_netmask(plen).ok())
        .map(|m| m.to_string());
    let primary_broadcast_ip = primary.and_then(|a| {
        let ip: Ipv4Addr = a.ipv4.as_deref()?.parse().ok()?;
        let plen = a.prefix_len.unwrap_or(24);
        compute_directed_broadcast(ip, &plen.to_string())
            .ok()
            .map(|b| b.to_string())
    });
    let adapter_name = primary.map(|a| {
        if a.description.trim().is_empty() {
            a.name.clone()
        } else {
            format!("{} ({})", a.name, a.description)
        }
    });

    // Step 1: ethernet_adapter
    let step_ethernet = match primary {
        None => WolReadinessStep {
            id: "ethernet_adapter".into(),
            title: "1. 物理有线网卡检测".into(),
            status: WolStepStatus::Fail,
            summary: "未检测到可用的物理网卡".into(),
            detail: "未发现非虚拟物理以太网或无线网卡，无法获取本机 MAC 地址与局域网子网广播信息。".into(),
            action_hint: Some("请检查网卡驱动是否已安装，或插上网线后重新检测。".into()),
            can_autofix_fast_startup: false,
        },
        Some(nic) if nic.is_wireless => WolReadinessStep {
            id: "ethernet_adapter".into(),
            title: "1. 物理有线网卡检测".into(),
            status: WolStepStatus::Warn,
            summary: format!("当前仅检测到无线网卡（{}）", nic.mac_address),
            detail: "绝大多数台式机/笔记本无线网卡在 S4/S5 关机状态下不支持可靠 WoL（WoWLAN 仅限部分现代主板睡眠态），强烈建议连接千兆有线网口。".into(),
            action_hint: Some("如需关机远程开机，请接入网线并优先使用板载有线网卡。".into()),
            can_autofix_fast_startup: false,
        },
        Some(nic) if !nic.is_up => WolReadinessStep {
            id: "ethernet_adapter".into(),
            title: "1. 物理有线网卡检测".into(),
            status: WolStepStatus::Warn,
            summary: format!("检测到有线网卡 {}，但当前链路未连接", nic.mac_address),
            detail: "有线物理网卡已识别，但当前网线未插好或链路未激活，关机前请保持网线直连路由器/交换机。".into(),
            action_hint: Some("确认网线与路由器端口指示灯常亮。".into()),
            can_autofix_fast_startup: false,
        },
        Some(nic) => WolReadinessStep {
            id: "ethernet_adapter".into(),
            title: "1. 物理有线网卡检测".into(),
            status: WolStepStatus::Pass,
            summary: format!("有线网卡已就绪（{}）", nic.mac_address),
            detail: format!(
                "已识别活跃有线网卡 {}，MAC {}，内网 IP {}。",
                if nic.description.is_empty() {
                    &nic.name
                } else {
                    &nic.description
                },
                nic.mac_address,
                nic.ipv4.as_deref().unwrap_or("未分配 IPv4")
            ),
            action_hint: None,
            can_autofix_fast_startup: false,
        },
    };

    // Step 2: nic_driver_wol
    let step_nic_driver = match primary {
        None => WolReadinessStep {
            id: "nic_driver_wol".into(),
            title: "2. 网卡驱动魔术包与唤醒权限".into(),
            status: WolStepStatus::Fail,
            summary: "无物理网卡可检测驱动唤醒权限".into(),
            detail: "请先解决物理网卡识别问题后再检查驱动 WoL 参数。".into(),
            action_hint: None,
            can_autofix_fast_startup: false,
        },
        Some(nic) => {
            if nic.wake_on_magic_packet == Some(false) {
                WolReadinessStep {
                    id: "nic_driver_wol".into(),
                    title: "2. 网卡驱动魔术包与唤醒权限".into(),
                    status: WolStepStatus::Fail,
                    summary: "网卡驱动「魔术封包唤醒」当前已关闭".into(),
                    detail: "注册表 *WakeOnMagicPacket 为关闭状态，网卡在休眠/关机后不会响应 102 字节 WoL Magic Packet。".into(),
                    action_hint: Some("打开「设备管理器 → 网络适配器 → 右键网卡属性 → 高级」，将「魔术封包唤醒 / Wake on Magic Packet」设为「开启」，并在「电源管理」勾选「允许此设备唤醒计算机」与「只允许魔术封包唤醒计算机」。".into()),
                    can_autofix_fast_startup: false,
                }
            } else if !nic.wake_armed {
                WolReadinessStep {
                    id: "nic_driver_wol".into(),
                    title: "2. 网卡驱动魔术包与唤醒权限".into(),
                    status: WolStepStatus::Warn,
                    summary: "powercfg wake_armed 未包含当前网卡".into(),
                    detail: if let Some(ref err) = snapshot.powercfg_error {
                        format!("调用 powercfg 探测异常（{err}），或设备管理器中未勾选「允许此设备唤醒计算机」。")
                    } else {
                        "Windows 电源唤醒列表（powercfg /devicequery wake_armed）未列示该网卡，关机/睡眠后可能无法唤醒。".into()
                    },
                    action_hint: Some("打开「设备管理器 → 网络适配器 → 右键网卡属性 → 电源管理」，勾选「允许此设备唤醒计算机」和「只允许魔术封包唤醒计算机」，同时在「高级」中开启「关机网络唤醒 / Shutdown Wake-On-Lan」。".into()),
                    can_autofix_fast_startup: false,
                }
            } else if nic.shutdown_wake_on_lan == Some(false) {
                WolReadinessStep {
                    id: "nic_driver_wol".into(),
                    title: "2. 网卡驱动魔术包与唤醒权限".into(),
                    status: WolStepStatus::Warn,
                    summary: "已开启睡眠唤醒，但「关机网络唤醒 (ShutdownWakeOnLan)」未开启".into(),
                    detail: "该网卡在睡眠（S3）下可唤醒，但完全关机（S5）后可能关闭网口供电。".into(),
                    action_hint: Some("在网卡「属性 → 高级」中将「关机网络唤醒 / Shutdown Wake-On-Lan」设为「开启」。".into()),
                    can_autofix_fast_startup: false,
                }
            } else {
                WolReadinessStep {
                    id: "nic_driver_wol".into(),
                    title: "2. 网卡驱动魔术包与唤醒权限".into(),
                    status: WolStepStatus::Pass,
                    summary: "网卡魔术包唤醒与电源唤醒队列均已就绪".into(),
                    detail: "powercfg wake_armed 已确认允许该网卡唤醒系统，且未检测到驱动禁用项。".into(),
                    action_hint: None,
                    can_autofix_fast_startup: false,
                }
            }
        }
    };

    // Step 3: windows_fast_startup
    let step_fast_startup = match snapshot.fast_startup_enabled {
        Some(false) => WolReadinessStep {
            id: "windows_fast_startup".into(),
            title: "3. Windows 快速启动（Hiberboot）".into(),
            status: WolStepStatus::Pass,
            summary: "Windows 快速启动已关闭（HiberbootEnabled = 0）".into(),
            detail: "系统执行完整关机而非混合休眠，关机后板载网卡可稳定保持待机监听状态。".into(),
            action_hint: None,
            can_autofix_fast_startup: false,
        },
        Some(true) => WolReadinessStep {
            id: "windows_fast_startup".into(),
            title: "3. Windows 快速启动（Hiberboot）".into(),
            status: WolStepStatus::Warn,
            summary: "检测到已开启 Windows 快速启动（HiberbootEnabled = 1）".into(),
            detail: "Windows「快速启动」会将关机转为混合休眠（S4），常见主板/网卡在此模式下会切断网卡唤醒供电导致无法远程开机。".into(),
            action_hint: Some("点击下方「一键关闭快速启动」按钮（将通过 UAC 管理员提权写入 HiberbootEnabled = 0）。".into()),
            can_autofix_fast_startup: true,
        },
        None => WolReadinessStep {
            id: "windows_fast_startup".into(),
            title: "3. Windows 快速启动（Hiberboot）".into(),
            status: WolStepStatus::Warn,
            summary: "未能读取 Windows 快速启动注册表状态".into(),
            detail: "无法确认 HiberbootEnabled 数值，建议在控制面板电源选项中关闭「启用快速启动」或点击一键关闭。".into(),
            action_hint: Some("可点击「一键关闭快速启动」显式写入 HiberbootEnabled = 0。".into()),
            can_autofix_fast_startup: true,
        },
    };

    // Step 4: bios_uefi_checklist
    let prerequisites_ok = step_ethernet.status == WolStepStatus::Pass
        && step_nic_driver.status == WolStepStatus::Pass
        && step_fast_startup.status == WolStepStatus::Pass;
    let step_bios = WolReadinessStep {
        id: "bios_uefi_checklist".into(),
        title: "4. 主板 BIOS / UEFI 硬件唤醒核对".into(),
        status: if prerequisites_ok {
            WolStepStatus::Pass
        } else if step_ethernet.status == WolStepStatus::Fail {
            WolStepStatus::Fail
        } else {
            WolStepStatus::Warn
        },
        summary: if prerequisites_ok {
            "系统与网卡侧已全部就绪，请核对主板 BIOS 两项关键开关".into()
        } else {
            "请先处理上述系统/网卡提醒，并确认主板 BIOS 唤醒开关".into()
        },
        detail: "操作系统无法直接读取主板 BIOS 内部开关：请开机按 Del/F2 进入 BIOS → 高级电源管理（APM / Wake-up Event），开启「Power On By PCI-E / Wake on LAN」，并务必关闭「ErP Ready / EuP 2013」（否则关机后主板会彻底断电导致网口灯熄灭）。".into(),
        action_hint: Some("关机测试技巧：彻底关机后观察主机网口指示灯，若网口灯保持微亮或闪烁，即说明主板与网卡均处于可唤醒待机供电状态。".into()),
        can_autofix_fast_startup: false,
    };

    let steps = vec![
        step_ethernet,
        step_nic_driver,
        step_fast_startup,
        step_bios,
    ];

    let overall_status = if steps.iter().any(|s| s.status == WolStepStatus::Fail) {
        WolStepStatus::Fail
    } else if steps.iter().any(|s| s.status == WolStepStatus::Warn) {
        WolStepStatus::Warn
    } else {
        WolStepStatus::Pass
    };

    WolReadinessReport {
        overall_status,
        primary_mac,
        primary_ipv4,
        primary_subnet_mask,
        primary_broadcast_ip,
        adapter_name,
        fast_startup_enabled: snapshot.fast_startup_enabled,
        steps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, UdpSocket as TokioUdpSocket};

    #[test]
    fn mac_parsing_formatting_and_validation() {
        let mac = parse_mac_address("aa:bb:cc:dd:ee:ff").unwrap();
        assert_eq!(mac, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
        assert_eq!(format_mac_address(&mac), "AA:BB:CC:DD:EE:FF");

        assert_eq!(parse_mac_address("02-00-00-11-22-33").unwrap(), [2, 0, 0, 0x11, 0x22, 0x33]);
        assert_eq!(parse_mac_address("0200.0011.2233").unwrap(), [2, 0, 0, 0x11, 0x22, 0x33]);
        assert_eq!(parse_mac_address("020000112233").unwrap(), [2, 0, 0, 0x11, 0x22, 0x33]);

        assert!(parse_mac_address("00:00:00:00:00:00").is_err());
        assert!(parse_mac_address("FF:FF:FF:FF:FF:FF").is_err());
        assert!(parse_mac_address("AA:BB:CC:DD:EE").is_err());
        assert!(parse_mac_address("ZZ:BB:CC:DD:EE:FF").is_err());
    }

    #[test]
    fn subnet_directed_broadcast_and_magic_packet_102_bytes() {
        assert_eq!(
            compute_directed_broadcast(Ipv4Addr::new(192, 168, 10, 42), "255.255.255.0").unwrap(),
            Ipv4Addr::new(192, 168, 10, 255)
        );
        assert_eq!(
            compute_directed_broadcast(Ipv4Addr::new(10, 12, 3, 4), "/16").unwrap(),
            Ipv4Addr::new(10, 12, 255, 255)
        );
        assert!(compute_directed_broadcast(Ipv4Addr::new(192, 168, 1, 5), "255.0.255.0").is_err());
        assert!(ip_in_cidr(Ipv4Addr::new(192, 168, 1, 88), "192.168.1.0/24").unwrap());
        assert!(!ip_in_cidr(Ipv4Addr::new(192, 168, 2, 88), "192.168.1.0/24").unwrap());

        let mac = [0x02, 0x00, 0x00, 0xAA, 0xBB, 0xCC];
        let pkt = build_magic_packet(&mac);
        assert_eq!(pkt.len(), 102);
        assert_eq!(&pkt[..6], &[0xFF; 6]);
        for i in 0..16 {
            assert_eq!(&pkt[6 + i * 6..12 + i * 6], &mac);
        }
    }

    #[test]
    fn wol_local_config_dpapi_and_invite_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("finedesk_wol_cfg_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);

        let invite = WolChannelInvite {
            v: 1,
            channel_id: "0123456789abcdef".into(),
            label: "Home-LAN".into(),
            secret: "super-secret-wol-channel-key-2026".into(),
            relay_url: Some("https://relay.example.com".into()),
            target_macs: vec!["02:00:00:11:22:33".into()],
        };
        let token = encode_wol_channel_invite(&invite).unwrap();
        assert!(token.starts_with("FD-WOL:"));

        let decoded = decode_wol_channel_invite(&format!("粘贴口令：{token} 结束")).unwrap();
        assert_eq!(decoded.channel_id, "0123456789abcdef");
        assert_eq!(decoded.secret, invite.secret);
        assert_eq!(decoded.target_macs, vec!["02:00:00:11:22:33"]);

        let cfg = WolLocalConfig {
            helper_enabled: true,
            helper_poll_interval_secs: 20,
            channels: vec![WolChannelSecretEntry {
                channel_id: decoded.channel_id.clone(),
                label: decoded.label.clone(),
                secret_dpapi: decoded.secret.clone(),
                relay_url: decoded.relay_url.clone(),
                role: WolChannelRole::HelperAndController,
                lan_subnet_cidr: Some("192.168.1.0/24".into()),
                helper_target_macs: decoded.target_macs.clone(),
            }],
        };
        save_wol_local_config_at(&tmp, &cfg).unwrap();

        let disk_raw = std::fs::read_to_string(&tmp).unwrap();
        #[cfg(windows)]
        {
            assert!(!disk_raw.contains("super-secret-wol-channel-key-2026"));
            assert!(disk_raw.contains("dpapi:v1:"));
        }

        let reloaded = load_wol_local_config_at(&tmp);
        assert!(reloaded.helper_enabled);
        assert_eq!(reloaded.helper_poll_interval_secs, 20);
        assert_eq!(reloaded.channels.len(), 1);
        assert_eq!(
            decrypt_channel_secret(&reloaded.channels[0]).unwrap(),
            "super-secret-wol-channel-key-2026"
        );

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn replay_cache_and_clock_skew_freshness_work_safely() {
        // Clock skew: issued_at_unix > now_unix by 120s must NOT panic on u64 underflow and must pass
        assert!(validate_command_freshness(1120, 1000).is_ok());
        assert!(validate_command_freshness(800, 1000).is_ok());
        assert!(validate_command_freshness(1301, 1000).is_err());
        assert!(validate_command_freshness(699, 1000).is_err());

        let mut cache = WolReplayCache::new(3);
        assert!(cache.check_and_insert("req1"));
        assert!(!cache.check_and_insert("req1")); // replay blocked
        assert!(cache.check_and_insert("req2"));
        assert!(cache.check_and_insert("req3"));
        assert_eq!(cache.len(), 3);
        // Evicts oldest ("req1")
        assert!(cache.check_and_insert("req4"));
        assert_eq!(cache.len(), 3);
        assert!(cache.check_and_insert("req1"));
    }

    #[tokio::test]
    async fn loopback_udp_receives_exact_102_byte_magic_packet() {
        let rx_sock = TokioUdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = rx_sock.local_addr().unwrap().port();
        let mac = [0x02, 0x00, 0x00, 0x44, 0x55, 0x66];

        let routes = wake_lan_direct(
            &mac,
            Some(Ipv4Addr::LOCALHOST),
            port,
            &[Ipv4Addr::LOCALHOST],
        )
        .unwrap();
        assert!(!routes.is_empty());

        let mut buf = [0u8; 256];
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), rx_sock.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 102);
        assert_eq!(&buf[..n], &build_magic_packet(&mac));
    }

    #[tokio::test]
    async fn cross_network_blind_mailbox_e2e_409_replay_and_helper_magic_packet() {
        // Minimal in-process Mock v1 Blind Mailbox server matching server/finedesk-relay contract
        let store: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_port = listener.local_addr().unwrap().port();
        let store_bg = store.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let st = store_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("").to_string();

                    let (status, resp_body) = if let Some(slot) = path.strip_prefix("/v1/mailbox/") {
                        match method {
                            "PUT" => {
                                let mut g = st.lock().unwrap();
                                if g.contains_key(slot) {
                                    ("409 Conflict", r#"{"error":"slot_exists"}"#.to_string())
                                } else {
                                    g.insert(slot.to_string(), body);
                                    ("201 Created", r#"{"ok":true,"expires_in":120}"#.to_string())
                                }
                            }
                            "GET" => {
                                let mut g = st.lock().unwrap();
                                match g.remove(slot) {
                                    Some(val) => ("200 OK", val),
                                    None => ("404 Not Found", r#"{"error":"not_found"}"#.to_string()),
                                }
                            }
                            "DELETE" => {
                                st.lock().unwrap().remove(slot);
                                ("204 No Content", String::new())
                            }
                            _ => ("405 Method Not Allowed", String::new()),
                        }
                    } else {
                        ("404 Not Found", String::new())
                    };

                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let base_url = format!("http://127.0.0.1:{relay_port}");
        let secret = "e2e-synthetic-wol-channel-secret";
        let target_mac_str = "02:00:00:AA:BB:CC";
        let target_mac = parse_mac_address(target_mac_str).unwrap();

        // Bind loopback UDP listener simulating target LAN NIC receiving the helper's Magic Packet
        let udp_rx = TokioUdpSocket::bind("127.0.0.1:0").await.unwrap();
        let udp_port = udp_rx.local_addr().unwrap().port();

        let now = unix_now_secs();
        let cmd = WolRelayCommand {
            v: 1,
            request_id: "deadbeef12345678".into(),
            target_mac: target_mac_str.into(),
            target_name: "Test-Workstation".into(),
            broadcast_ip: Some("127.0.0.1".into()),
            port: udp_port,
            issued_at_unix: now + 30, // slight forward clock skew to prove no underflow panic
            sender_name: "Laptop-Test".into(),
        };

        // 1. Controller deposits encrypted command
        let queued = send_wol_via_relay(&base_url, secret, &cmd)
            .await
            .expect("relay queue ok");
        assert_eq!(queued.status, WolSendStatus::RelayQueued);
        let slot_id = queued.slot_id.clone().unwrap();
        assert_eq!(slot_id.len(), 64);

        // Zero-knowledge assertion: server memory NEVER contains plaintext MAC, IP, or secret
        {
            let guard = store.lock().unwrap();
            let raw_stored = guard.get(&slot_id).expect("slot stored");
            assert!(!raw_stored.contains("02:00:00"));
            assert!(!raw_stored.contains("Test-Workstation"));
            assert!(!raw_stored.contains(secret));
            assert!(!raw_stored.contains("127.0.0.1"));
        }

        // 2. Duplicate PUT while slot is pending returns AlreadyQueued (409) without deleting slot!
        let second_put = send_wol_via_relay(&base_url, secret, &cmd)
            .await
            .expect("409 handled cleanly");
        assert_eq!(second_put.status, WolSendStatus::AlreadyQueued);
        assert!(store.lock().unwrap().contains_key(&slot_id));

        // 3. ControllerOnly role NEVER polls or burns the slot
        let mut replay_cache = WolReplayCache::new(256);
        let controller_entry = WolChannelSecretEntry {
            channel_id: "ch01".into(),
            label: "Ctrl".into(),
            secret_dpapi: secret.into(),
            relay_url: Some(base_url.clone()),
            role: WolChannelRole::ControllerOnly,
            lan_subnet_cidr: None,
            helper_target_macs: vec![target_mac_str.into()],
        };
        let ctrl_poll = poll_and_process_wol_channel(
            &controller_entry,
            &base_url,
            &[],
            &[Ipv4Addr::LOCALHOST],
            &mut replay_cache,
            now,
        )
        .await;
        assert!(ctrl_poll.woken_targets.is_empty());
        assert!(store.lock().unwrap().contains_key(&slot_id));

        // 4. Helper polls, decrypts, validates freshness & replay, and emits 102-byte Magic Packet
        let helper_entry = WolChannelSecretEntry {
            channel_id: "ch01".into(),
            label: "Helper".into(),
            secret_dpapi: secret.into(),
            relay_url: Some(base_url.clone()),
            role: WolChannelRole::HelperOnly,
            lan_subnet_cidr: Some("127.0.0.0/8".into()),
            helper_target_macs: vec![
                "02:00:00:99:99:99".into(), // helper's own MAC -> must be skipped
                target_mac_str.into(),
            ],
        };
        let helper_poll = poll_and_process_wol_channel(
            &helper_entry,
            &base_url,
            &["02:00:00:99:99:99".into()],
            &[Ipv4Addr::LOCALHOST],
            &mut replay_cache,
            now,
        )
        .await;
        assert!(helper_poll.errors.is_empty(), "{:?}", helper_poll.errors);
        assert_eq!(helper_poll.woken_targets.len(), 1);
        assert_eq!(helper_poll.woken_targets[0].target_mac, target_mac_str);

        let mut udp_buf = [0u8; 256];
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), udp_rx.recv_from(&mut udp_buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 102);
        assert_eq!(&udp_buf[..n], &build_magic_packet(&target_mac));

        // 5. Replaying exact same request_id via a fresh PUT is blocked by replay_cache!
        let replay_put = send_wol_via_relay(&base_url, secret, &cmd).await.unwrap();
        assert_eq!(replay_put.status, WolSendStatus::RelayQueued);
        let replay_poll = poll_and_process_wol_channel(
            &helper_entry,
            &base_url,
            &["02:00:00:99:99:99".into()],
            &[Ipv4Addr::LOCALHOST],
            &mut replay_cache,
            now,
        )
        .await;
        assert!(replay_poll.woken_targets.is_empty());
        assert!(!replay_poll.errors.is_empty());

        srv.abort();
    }

    #[test]
    fn evaluate_wol_readiness_covers_all_branches() {
        // 1. All Pass
        let pass_snap = WolHostProbeSnapshot {
            adapters: vec![WolAdapterSnapshot {
                name: "以太网".into(),
                description: "Realtek PCIe 2.5GbE Family Controller".into(),
                adapter_guid: "{11111111-1111-1111-1111-111111111111}".into(),
                mac_address: "02:00:00:10:20:30".into(),
                ipv4: Some("192.168.10.50".into()),
                prefix_len: Some(24),
                is_up: true,
                is_wireless: false,
                is_virtual: false,
                wake_on_magic_packet: Some(true),
                shutdown_wake_on_lan: Some(true),
                wake_armed: true,
            }],
            fast_startup_enabled: Some(false),
            powercfg_wake_armed_devices: vec!["Realtek PCIe 2.5GbE Family Controller".into()],
            powercfg_error: None,
        };
        let r_pass = evaluate_wol_readiness(&pass_snap);
        assert_eq!(r_pass.overall_status, WolStepStatus::Pass);
        assert_eq!(r_pass.primary_broadcast_ip.as_deref(), Some("192.168.10.255"));

        // 2. Wi-Fi only -> Warn
        let wifi_snap = WolHostProbeSnapshot {
            adapters: vec![WolAdapterSnapshot {
                name: "WLAN".into(),
                description: "Intel(R) Wi-Fi 6E AX211".into(),
                adapter_guid: "{22222222-2222-2222-2222-222222222222}".into(),
                mac_address: "02:00:00:40:50:60".into(),
                ipv4: Some("192.168.1.60".into()),
                prefix_len: Some(24),
                is_up: true,
                is_wireless: true,
                is_virtual: false,
                wake_on_magic_packet: Some(true),
                shutdown_wake_on_lan: Some(true),
                wake_armed: true,
            }],
            fast_startup_enabled: Some(false),
            powercfg_wake_armed_devices: vec!["Intel(R) Wi-Fi 6E AX211".into()],
            powercfg_error: None,
        };
        let r_wifi = evaluate_wol_readiness(&wifi_snap);
        assert_eq!(r_wifi.overall_status, WolStepStatus::Warn);
        assert_eq!(r_wifi.steps[0].status, WolStepStatus::Warn);

        // 3. wake_armed disabled + HiberbootEnabled = true
        let mut warn_snap = pass_snap.clone();
        warn_snap.adapters[0].wake_armed = false;
        warn_snap.fast_startup_enabled = Some(true);
        let r_warn = evaluate_wol_readiness(&warn_snap);
        assert_eq!(r_warn.overall_status, WolStepStatus::Warn);
        assert_eq!(r_warn.steps[1].status, WolStepStatus::Warn);
        assert_eq!(r_warn.steps[2].status, WolStepStatus::Warn);
        assert!(r_warn.steps[2].can_autofix_fast_startup);

        // 4. Driver WakeOnMagicPacket explicitly disabled -> Fail
        let mut driver_fail = pass_snap.clone();
        driver_fail.adapters[0].wake_on_magic_packet = Some(false);
        let r_drv_fail = evaluate_wol_readiness(&driver_fail);
        assert_eq!(r_drv_fail.overall_status, WolStepStatus::Fail);
        assert_eq!(r_drv_fail.steps[1].status, WolStepStatus::Fail);

        // 5. No physical NIC -> Fail
        let no_nic = WolHostProbeSnapshot {
            adapters: vec![WolAdapterSnapshot {
                name: "Tailscale".into(),
                description: "Tailscale Tunnel".into(),
                adapter_guid: "{33333333-3333-3333-3333-333333333333}".into(),
                mac_address: "02:00:00:70:80:90".into(),
                ipv4: Some("100.64.0.10".into()),
                prefix_len: Some(32),
                is_up: true,
                is_wireless: false,
                is_virtual: true,
                wake_on_magic_packet: None,
                shutdown_wake_on_lan: None,
                wake_armed: false,
            }],
            fast_startup_enabled: Some(true),
            powercfg_wake_armed_devices: vec![],
            powercfg_error: None,
        };
        let r_no_nic = evaluate_wol_readiness(&no_nic);
        assert_eq!(r_no_nic.overall_status, WolStepStatus::Fail);
        assert_eq!(r_no_nic.steps[0].status, WolStepStatus::Fail);
    }
}
