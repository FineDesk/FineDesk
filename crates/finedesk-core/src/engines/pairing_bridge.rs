use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::engines::sunshine_api::approve_pending_pairing_by_pin;

pub const PAIRING_BRIDGE_PORT: u16 = 47995;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostPairingConfig {
    pub access_password: String,
    pub sunshine_username: Option<String>,
    pub sunshine_password: Option<String>,
    pub allow_password_pairing: bool,
}

impl Default for HostPairingConfig {
    fn default() -> Self {
        Self {
            access_password: generate_six_digit_password(),
            sunshine_username: None,
            sunshine_password: None,
            allow_password_pairing: true,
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
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ (d.as_secs() << 7))
        .unwrap_or(529183);
    format!("{:06}", (nanos % 900_000) + 100_000)
}

/// Strictly restrict incoming pairing bridge connections to Tailscale CGNAT (`100.64.0.0/10`)
/// or loopback (`127.0.0.1`). Public and LAN origins are rejected immediately.
pub fn is_allowed_tailscale_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_tailscale_cgnat_v4(v4) || v4.is_loopback(),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                is_tailscale_cgnat_v4(mapped) || mapped.is_loopback()
            } else {
                v6.is_loopback()
            }
        }
    }
}

fn is_tailscale_cgnat_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (o[1] >= 64 && o[1] <= 127)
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
}

impl PairingBridgeState {
    pub fn new(host_name: String, config: HostPairingConfig) -> Self {
        Self {
            config: Mutex::new(config),
            host_name,
            pending_requests: Mutex::new(HashMap::new()),
            fail_tracker: Mutex::new(HashMap::new()),
        }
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

    fn is_rate_limited(&self, peer_ip: IpAddr) -> bool {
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

    fn record_auth_failure(&self, peer_ip: IpAddr) {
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

    fn clear_auth_failure(&self, peer_ip: IpAddr) {
        if let Ok(mut map) = self.fail_tracker.lock() {
            map.remove(&peer_ip);
        }
    }
}

/// Start lightweight Tailscale-scoped HTTP pairing bridge on `bind_ip:port`.
pub async fn run_pairing_bridge_listener<F>(
    bind_addr: SocketAddr,
    state: Arc<PairingBridgeState>,
    on_incoming_approval: Arc<F>,
) -> Result<(), String>
where
    F: Fn(IncomingPairApproval) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("绑定内网配对服务 {bind_addr} 失败: {e}"))?;

    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(pair) => pair,
            Err(_) => continue,
        };

        if !is_allowed_tailscale_peer(peer.ip()) {
            drop(stream);
            continue;
        }

        let st = state.clone();
        let cb = on_incoming_approval.clone();
        tokio::spawn(async move {
            let _ = handle_http_connection(stream, peer, st, cb).await;
        });
    }
}

async fn handle_http_connection<F>(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: Arc<PairingBridgeState>,
    on_incoming_approval: Arc<F>,
) -> Result<(), ()>
where
    F: Fn(IncomingPairApproval) + Send + Sync + 'static,
{
    let mut buf = vec![0u8; 8192];
    let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if n == 0 {
        return Ok(());
    }

    let raw = String::from_utf8_lossy(&buf[..n]);
    let mut parts = raw.splitn(2, "\r\n\r\n");
    let head = parts.next().unwrap_or("");
    let body = parts.next().unwrap_or("").trim();

    let first_line = head.lines().next().unwrap_or("");
    let mut req_tokens = first_line.split_whitespace();
    let method = req_tokens.next().unwrap_or("");
    let path_and_query = req_tokens.next().unwrap_or("");

    let (status_line, resp_json) = match (method, path_and_query) {
        ("GET", "/v1/ping") => {
            let cfg = state.get_config();
            let info = BridgePingInfo {
                online: true,
                host_name: state.host_name.clone(),
                sunshine_bound: cfg.sunshine_bound(),
                allow_password_pairing: cfg.allow_password_pairing,
            };
            ("200 OK", serde_json::to_string(&info).unwrap_or_default())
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

// --- Client-side helpers calling the remote host's pairing bridge over Tailscale ---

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
        .map_err(|e| format!("无法连接对方 FineDesk 配对服务（请确认对方已打开 FineDesk 或放行内网端口）: {e}"))?;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_tailscale_cgnat_cidr_strictly() {
        assert!(is_allowed_tailscale_peer("100.64.0.1".parse().unwrap()));
        assert!(is_allowed_tailscale_peer("100.127.255.254".parse().unwrap()));
        assert!(is_allowed_tailscale_peer("127.0.0.1".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("192.168.1.50".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("8.8.8.8".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("100.63.255.255".parse().unwrap()));
        assert!(!is_allowed_tailscale_peer("100.128.0.1".parse().unwrap()));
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
            let cb = Arc::new(|_req: IncomingPairApproval| {});
            for _ in 0..7 {
                if let Ok((stream, peer)) = listener.accept().await {
                    let _ = handle_http_connection(stream, peer, st_clone.clone(), cb.clone()).await;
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
}
