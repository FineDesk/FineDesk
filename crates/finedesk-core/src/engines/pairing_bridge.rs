use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::engines::chat::{
    ChatSendPayload, ChatSendResponse, IncomingChatMessage, MAX_CHAT_TEXT_CHARS,
};
use crate::engines::file_transfer::{
    IncomingFileReceived, default_received_files_dir, handle_streaming_file_upload,
};
use crate::engines::sunshine_api::{approve_pending_pairing_by_pin, close_active_sunshine_app};

pub const PAIRING_BRIDGE_PORT: u16 = 47995;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_JSON_BODY_BYTES: usize = 64 * 1024;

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

pub struct PairingBridgeState {
    pub config: Mutex<HostPairingConfig>,
    pub host_name: String,
    pub pending_requests: Mutex<HashMap<String, IncomingPairApproval>>,
    pub fail_tracker: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    pub receive_dir: Mutex<PathBuf>,
}

impl PairingBridgeState {
    pub fn new(host_name: String, config: HostPairingConfig) -> Self {
        Self {
            config: Mutex::new(config),
            host_name,
            pending_requests: Mutex::new(HashMap::new()),
            fail_tracker: Mutex::new(HashMap::new()),
            receive_dir: Mutex::new(default_received_files_dir()),
        }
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
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("绑定内网配对与传文件服务 {bind_addr} 失败: {e}"))?;

    loop {
        let (stream, peer) = match listener.accept().await {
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
    // 1. Read HTTP header block cleanly until `\r\n\r\n` (handles split packets & preserves body bytes)
    let mut raw_buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut tmp))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        if n == 0 {
            return Ok(());
        }
        raw_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_header_end(&raw_buf) {
            break pos;
        }
        if raw_buf.len() > MAX_HTTP_HEADER_BYTES {
            return Ok(());
        }
    };

    let head_str = String::from_utf8_lossy(&raw_buf[..header_end]);
    let leftover_body = &raw_buf[header_end + 4..];

    let mut lines = head_str.lines();
    let first_line = lines.next().unwrap_or("");
    let mut req_tokens = first_line.split_whitespace();
    let method = req_tokens.next().unwrap_or("").to_string();
    let path_and_query = req_tokens.next().unwrap_or("").to_string();

    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    // 2. Streaming binary file upload route (O(1) RAM, direct to disk + SHA256 verify)
    if method == "POST" && path_and_query == "/v1/file-upload" {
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

    // 3. Standard JSON endpoints (finish reading Content-Length if fragmented)
    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(MAX_JSON_BODY_BYTES);
    let mut body_bytes = leftover_body.to_vec();
    while body_bytes.len() < content_len {
        let remaining = content_len - body_bytes.len();
        let to_read = remaining.min(tmp.len());
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut tmp[..to_read]))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&tmp[..n]);
    }
    let body_str = String::from_utf8_lossy(&body_bytes);
    let body = body_str.trim();

    let (status_line, resp_json) = match (method.as_str(), path_and_query.as_str()) {
        ("GET", "/v1/ping") => {
            let cfg = state.get_config();
            let info = BridgePingInfo {
                online: true,
                host_name: state.host_name.clone(),
                sunshine_bound: cfg.sunshine_bound(),
                allow_password_pairing: cfg.allow_password_pairing,
                allow_lan_pairing: cfg.allow_lan_pairing,
                file_transfer_supported: true,
                folder_transfer_supported: true,
                chat_supported: true,
            };
            ("200 OK", serde_json::to_string(&info).unwrap_or_default())
        }
        ("POST", "/v1/session-close") => handle_session_close_request(body, peer.ip(), &state).await,
        ("POST", "/v1/chat-message") => {
            handle_chat_message_request(body, peer.ip(), &state, on_chat_received.as_ref())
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

    let http_resp = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_json}",
        resp_json.len()
    );
    let _ = stream.write_all(http_resp.as_bytes()).await;
    let _ = stream.flush().await;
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

    // Mode 1: Password-authenticated automatic approval (ToDesk style, unattended)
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

        if !cfg.allow_password_pairing || pwd != cfg.access_password.trim() {
            state.record_auth_failure(peer_ip);
            return (
                "403 Forbidden",
                serde_json::to_string(&PairRequestResponse {
                    status: "rejected".into(),
                    request_id: None,
                    message: "连接密码不正确，请核对对方 FineDesk 底部显示的连接密码".into(),
                })
                .unwrap_or_default(),
            );
        }

        state.clear_auth_failure(peer_ip);
        let u = cfg.sunshine_username.unwrap_or_default();
        let p = cfg.sunshine_password.unwrap_or_default();
        return match approve_pending_pairing_by_pin(
            &u,
            &p,
            &payload.pin,
            &payload.client_name,
            Some(&peer_ip.to_string()),
            10,
        )
        .await
        {
            Ok(()) => (
                "200 OK",
                serde_json::to_string(&PairRequestResponse {
                    status: "approved".into(),
                    request_id: None,
                    message: "密码校验通过，已完成自动配对".into(),
                })
                .unwrap_or_default(),
            ),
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

    let cfg = state.get_config();
    if payload.access_password.trim().is_empty()
        || payload.access_password.trim() != cfg.access_password.trim()
    {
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
    state.clear_auth_failure(peer_ip);

    let (Some(u), Some(p)) = (cfg.sunshine_username, cfg.sunshine_password) else {
        return (
            "503 Service Unavailable",
            serde_json::to_string(&SimpleBridgeStatus {
                status: "error".into(),
                message: "本机未绑定 Sunshine 托管凭据".into(),
            })
            .unwrap_or_default(),
        );
    };

    match close_active_sunshine_app(&u, &p).await {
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

    let cfg = state.get_config();
    if payload.access_password.trim().is_empty()
        || payload.access_password.trim() != cfg.access_password.trim()
    {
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
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("创建内网配对客户端失败: {e}"))
}

pub async fn probe_remote_bridge(host_ip: &str) -> Option<BridgePingInfo> {
    let client = build_bridge_client(3).ok()?;
    let url = format!("http://{}:{}/v1/ping", host_ip.trim(), PAIRING_BRIDGE_PORT);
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
    let client = build_bridge_client(16)?;
    let url = format!(
        "http://{}:{}/v1/pair-request",
        host_ip.trim(),
        PAIRING_BRIDGE_PORT
    );
    let body = serde_json::to_string(payload).map_err(|e| format!("序列化配对请求失败: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| {
            format!(
                "无法连接对方 FineDesk 配对服务（请确认对方已打开 FineDesk 或放行内网端口）: {e}"
            )
        })?;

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
        assert!(!is_allowed_tailscale_peer("192.168.1.50".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("10.0.0.5".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("172.16.5.2".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("8.8.8.8".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("100.63.255.255".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("100.128.0.1".parse().unwrap()));

        // Tailscale + Private LAN mode (`allow_lan = true`)
        assert!(is_allowed_peer("100.68.249.16".parse().unwrap(), true));
        assert!(is_allowed_peer("192.168.1.50".parse().unwrap(), true));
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
}
