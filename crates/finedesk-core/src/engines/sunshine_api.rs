use std::time::Duration;

use serde::{Deserialize, Serialize};

const SUNSHINE_LOCAL_BASE: &str = "https://127.0.0.1:47990";
const SUNSHINE_NVHTTP_BASE: &str = "http://127.0.0.1:47989";
pub const MANAGED_SUNSHINE_USERNAME: &str = "finedesk";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostIncomingSessionStatus {
    /// True ONLY when a remote Moonlight client is actively streaming right now (UDP 47998/47999 bound).
    pub active_streaming: bool,
    /// True when Sunshine reports `SUNSHINE_SERVER_BUSY` / `<currentgame> != 0` (active OR paused session).
    pub app_running_or_paused: bool,
    pub current_app_id: Option<String>,
    /// True when FineDesk holds valid local Sunshine credentials to invoke `POST /api/apps/close`.
    pub can_disconnect: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SunshineAuthState {
    /// Local Sunshine HTTPS WebUI (`127.0.0.1:47990`) is not reachable.
    Unreachable,
    /// Fresh install with no WebUI password configured yet (`GET /api/pin` redirects `302 /welcome`).
    /// Can be silently initialized via `POST /api/password` without restarting SunshineService.
    Uninitialized,
    /// WebUI credentials already exist (`GET /api/pin` returns `401 Unauthorized` without auth).
    Configured,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PendingPairingEntry {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PairedSunshineClient {
    pub uuid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_client_enabled")]
    pub enabled: bool,
}

fn default_client_enabled() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct PairedClientsResponse {
    #[serde(default)]
    named_certs: Vec<PairedSunshineClient>,
}

#[derive(Debug, Serialize)]
struct UnpairClientPayload<'a> {
    uuid: &'a str,
}

#[derive(Debug, Deserialize)]
struct PendingPairingsResponse {
    #[serde(default)]
    pairings: Vec<PendingPairingEntry>,
}

#[derive(Debug, Deserialize)]
struct CsrfTokenResponse {
    csrf_token: String,
}

#[derive(Debug, Serialize)]
struct SavePinPayload<'a> {
    pairing_id: &'a str,
    pin: &'a str,
    name: &'a str,
}

#[derive(Debug, Deserialize)]
struct SavePinResponse {
    #[serde(default)]
    status: bool,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct InitPasswordPayload<'a> {
    #[serde(rename = "newUsername")]
    new_username: &'a str,
    #[serde(rename = "newPassword")]
    new_password: &'a str,
    #[serde(rename = "confirmNewPassword")]
    confirm_new_password: &'a str,
}

fn build_local_client_with_timeout(timeout_secs: u64) -> Result<reqwest::Client, String> {
    // Strictly only used against 127.0.0.1:47990 self-signed Sunshine local WebUI.
    // Disable redirect following so `302 /welcome` on fresh installs is detected cleanly.
    // Disable idle HTTP/1.1 connection pooling (`pool_max_idle_per_host(0)`) so Sunshine's
    // Simple-Web-Server never resets a reused TLS socket mid-request (e.g. GET /api/csrf-token
    // immediately followed by POST /api/pin).
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("创建本地被控引擎 API 客户端失败: {e}"))
}

fn build_local_client() -> Result<reqwest::Client, String> {
    build_local_client_with_timeout(8)
}

fn format_local_reqwest_error(err: &reqwest::Error) -> String {
    let kind = if err.is_timeout() {
        "请求超时（Sunshine 等待 Moonlight 跨网握手耗时过长）"
    } else if err.is_connect() {
        "无法连接本机 Sunshine 47990 端口"
    } else {
        "本地 HTTP/TLS 传输异常"
    };
    if let Some(src) = std::error::Error::source(err) {
        format!("{kind}: {err} ({src})")
    } else {
        format!("{kind}: {err}")
    }
}

/// Extract a simple XML element value such as `<uniqueid>...</uniqueid>` from Sunshine `/serverinfo`.
pub fn extract_serverinfo_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let rest = &xml[start..];
    let end = rest.find(&close)?;
    let val = rest[..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

/// Fetch the remote Sunshine server's `<uniqueid>` via its unauthenticated HTTP `:47989/serverinfo`
/// endpoint so stale `Moonlight.ini` entries for the same physical host (e.g. an older LAN IP
/// vs a newer Tailscale IP) can be scrubbed cleanly by UUID before re-pairing.
pub async fn fetch_remote_sunshine_uuid(host_ip: &str) -> Option<String> {
    let clean = host_ip.trim();
    if clean.is_empty() {
        return None;
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(3))
        .build()
        .ok()?;
    let url = format!("http://{clean}:47989/serverinfo");
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let xml = resp.text().await.ok()?;
    extract_serverinfo_xml_tag(&xml, "uniqueid")
}

/// Probe whether local Sunshine is unreachable, brand-new (`302 /welcome`), or already configured (`401`).
pub async fn probe_sunshine_auth_state() -> SunshineAuthState {
    probe_sunshine_auth_state_at(SUNSHINE_LOCAL_BASE).await
}

pub async fn probe_sunshine_auth_state_at(base_url: &str) -> SunshineAuthState {
    let Ok(client) = build_local_client() else {
        return SunshineAuthState::Unreachable;
    };
    let resp = match client.get(format!("{base_url}/api/pin")).send().await {
        Ok(r) => r,
        Err(_) => return SunshineAuthState::Unreachable,
    };

    if resp.status().is_redirection() {
        let loc = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if loc.is_empty() || loc.contains("/welcome") {
            return SunshineAuthState::Uninitialized;
        }
    }

    if resp.status().as_u16() == 401
        || resp.status().is_success()
        || resp.status().as_u16() == 403
    {
        return SunshineAuthState::Configured;
    }

    SunshineAuthState::Unreachable
}

/// Silently initialize a brand-new local Sunshine instance with a cryptographically strong
/// managed credential via official `POST /api/password` (verified against Sunshine v2026.914.233613
/// `src/confighttp.cpp`: when `config::sunshine.username.empty()`, authentication is skipped,
/// non-browser requests without Origin/Referer pass CSRF check, and `reload_user_creds` hot-reloads
/// immediately without restarting `SunshineService`).
pub async fn auto_initialize_sunshine_credentials() -> Result<(String, String), String> {
    auto_initialize_sunshine_credentials_at(SUNSHINE_LOCAL_BASE).await
}

pub async fn auto_initialize_sunshine_credentials_at(
    base_url: &str,
) -> Result<(String, String), String> {
    let state = probe_sunshine_auth_state_at(base_url).await;
    match state {
        SunshineAuthState::Unreachable => {
            return Err("本机被控服务暂不可达，请确认服务已启动".to_string());
        }
        SunshineAuthState::Configured => {
            return Err("本机底层被控服务已存在原有账号密码，请选择一键接管或手动验证".to_string());
        }
        SunshineAuthState::Uninitialized => {}
    }

    let username = MANAGED_SUNSHINE_USERNAME.to_string();
    let password = crate::platform::random_secret_alphanumeric(24);
    let client = build_local_client()?;

    let payload = InitPasswordPayload {
        new_username: &username,
        new_password: &password,
        confirm_new_password: &password,
    };
    let body = serde_json::to_string(&payload).map_err(|e| format!("序列化初始化请求失败: {e}"))?;

    let resp = client
        .post(format!("{base_url}/api/password"))
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("自动初始化本机被控服务失败: {e}"))?;

    let status = resp.status();
    let resp_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "本机被控服务拒绝自动初始化（HTTP {status}）: {resp_text}"
        ));
    }

    if let Ok(parsed) = serde_json::from_str::<SavePinResponse>(&resp_text) {
        if !parsed.status {
            return Err(format!(
                "自动初始化被控服务未通过: {}",
                parsed.error.unwrap_or_else(|| "未知错误".into())
            ));
        }
    }

    // Confirm hot-reload took effect immediately
    verify_sunshine_credentials_at(base_url, &username, &password).await?;
    Ok((username, password))
}

/// Verify local Sunshine WebUI Basic Auth credentials by calling `GET https://127.0.0.1:47990/api/pin`.
pub async fn verify_sunshine_credentials(username: &str, password: &str) -> Result<(), String> {
    verify_sunshine_credentials_at(SUNSHINE_LOCAL_BASE, username, password).await
}

pub async fn verify_sunshine_credentials_at(
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    if username.trim().is_empty() || password.is_empty() {
        return Err("用户名或密码不能为空".to_string());
    }
    let client = build_local_client()?;
    let resp = client
        .get(format!("{base_url}/api/pin"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
        .map_err(|e| format!("无法连接本机被控服务 (127.0.0.1:47990): {e}"))?;

    if resp.status().is_success() {
        Ok(())
    } else if resp.status().as_u16() == 401 {
        Err("原服务账号或密码不正确，请核对或改用「一键接管本机服务」。".to_string())
    } else if resp.status().is_redirection() {
        Err("本机被控服务尚未初始化，可直接使用自动初始化。".to_string())
    } else {
        Err(format!(
            "验证本机被控凭据返回异常状态码: {}",
            resp.status()
        ))
    }
}

/// Fetch pending pairings currently queued inside local Sunshine.
pub async fn fetch_pending_pairings(
    username: &str,
    password: &str,
) -> Result<Vec<PendingPairingEntry>, String> {
    let client = build_local_client()?;
    let resp = client
        .get(format!("{SUNSHINE_LOCAL_BASE}/api/pin"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
        .map_err(|e| format!("查询本机 Sunshine 待配对列表失败: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("查询待配对列表失败，HTTP {}", resp.status()));
    }

    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取待配对列表响应失败: {e}"))?;
    let parsed: PendingPairingsResponse =
        serde_json::from_str(&text).map_err(|e| format!("解析待配对列表失败: {e}"))?;
    Ok(parsed.pairings)
}

/// Pick the best matching pending pairing entry (prefer exact peer IP match, fallback to latest entry).
pub fn select_pending_pairing<'a>(
    entries: &'a [PendingPairingEntry],
    expected_peer_ip: Option<&str>,
) -> Option<&'a PendingPairingEntry> {
    if let Some(ip) = expected_peer_ip.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(matched) = entries
            .iter()
            .rev()
            .find(|e| e.address.contains(ip))
        {
            return Some(matched);
        }
    }
    entries.last()
}

/// Wait up to `max_wait_secs` for Moonlight's pairing request to appear in local Sunshine,
/// then submit `POST /api/pin` with `pairing_id + pin + client_name`.
pub async fn approve_pending_pairing_by_pin(
    username: &str,
    password: &str,
    pin: &str,
    client_name: &str,
    expected_peer_ip: Option<&str>,
    max_wait_secs: u64,
) -> Result<(), String> {
    let clean_pin = pin.trim();
    if clean_pin.len() != 4 || !clean_pin.chars().all(|c| c.is_ascii_digit()) {
        return Err("PIN 必须是 4 位数字".to_string());
    }

    let safe_name = if client_name.trim().is_empty() {
        "FineDesk Client"
    } else {
        client_name.trim()
    };

    let deadline = tokio::time::Instant::now() + Duration::from_secs(max_wait_secs);
    let pairing_id = loop {
        let pending = fetch_pending_pairings(username, password).await?;
        if let Some(found) = select_pending_pairing(&pending, expected_peer_ip) {
            break found.id.clone();
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("等待对方 Moonlight 配对请求超时，请稍后重试。".to_string());
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    };

    let csrf_client = build_local_client()?;

    // Fetch optional CSRF token as defense-in-depth (matches Sunshine v2026 confighttp.cpp)
    let csrf_token = match csrf_client
        .get(format!("{SUNSHINE_LOCAL_BASE}/api/csrf-token"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<CsrfTokenResponse>(&t).ok())
            .map(|c| c.csrf_token),
        _ => None,
    };

    let payload = SavePinPayload {
        pairing_id: &pairing_id,
        pin: clean_pin,
        name: safe_name,
    };
    let body = serde_json::to_string(&payload).map_err(|e| format!("序列化 PIN 请求失败: {e}"))?;

    // Sunshine's `POST /api/pin` blocks synchronously until Moonlight finishes the multi-round
    // RSA/AES pairing handshake over LAN/WAN. Use a dedicated 25s fresh-connection client
    // (no keep-alive reuse) with one fast retry on transient non-timeout transport resets.
    let pin_client = build_local_client_with_timeout(25)?;
    let mut last_err = String::new();
    let mut resp_opt = None;
    for attempt in 0..2 {
        let mut req = pin_client
            .post(format!("{SUNSHINE_LOCAL_BASE}/api/pin"))
            .basic_auth(username.trim(), Some(password))
            .header("Content-Type", "application/json")
            .body(body.clone());
        if let Some(ref tok) = csrf_token {
            req = req.header("X-CSRF-Token", tok.as_str());
        }
        match req.send().await {
            Ok(r) => {
                resp_opt = Some(r);
                break;
            }
            Err(e) => {
                last_err = format!("提交 PIN 给本机 Sunshine 失败: {}", format_local_reqwest_error(&e));
                if attempt == 0 && !e.is_timeout() {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    continue;
                }
                break;
            }
        }
    }
    let resp = resp_opt.ok_or(last_err)?;

    let status_code = resp.status();
    let resp_text = resp.text().await.unwrap_or_default();
    if !status_code.is_success() {
        return Err(format!(
            "本机 Sunshine 拒绝了配对请求（HTTP {status_code}）: {resp_text}"
        ));
    }

    if let Ok(parsed) = serde_json::from_str::<SavePinResponse>(&resp_text) {
        if !parsed.status {
            return Err(format!(
                "Sunshine 配对校验未通过: {}",
                parsed.error.unwrap_or_else(|| "PIN 不匹配或配对已过期".into())
            ));
        }
    }

    Ok(())
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

/// Parse official Sunshine `GET /serverinfo` XML (`<state>` & `<currentgame>`).
pub fn parse_serverinfo_busy(xml: &str) -> (bool, Option<String>) {
    let state = extract_xml_tag(xml, "state").unwrap_or_default();
    let current_game = extract_xml_tag(xml, "currentgame").filter(|v| !v.is_empty() && v != "0");
    let busy = state.to_ascii_uppercase().contains("BUSY") || current_game.is_some();
    (busy, current_game)
}

/// Query local Sunshine `http://127.0.0.1:47989/serverinfo` (no auth required, zero log spam).
pub async fn probe_sunshine_serverinfo_busy() -> (bool, Option<String>) {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(800))
        .timeout(Duration::from_millis(1500))
        .build()
    else {
        return (false, None);
    };
    let Ok(resp) = client
        .get(format!("{SUNSHINE_NVHTTP_BASE}/serverinfo"))
        .send()
        .await
    else {
        return (false, None);
    };
    if !resp.status().is_success() {
        return (false, None);
    }
    let text = resp.text().await.unwrap_or_default();
    parse_serverinfo_busy(&text)
}

/// Gracefully terminate any active or paused incoming Sunshine remote session via official
/// `POST https://127.0.0.1:47990/api/apps/close` (verified against Sunshine `src/confighttp.cpp`
/// + `src/stream.cpp`: triggers `proc::proc.terminate()`, reverts display configuration, and within
/// <=150ms sends graceful termination packet `0x80030023` to all connected Moonlight clients).
pub async fn close_active_sunshine_app(username: &str, password: &str) -> Result<(), String> {
    close_active_sunshine_app_at(SUNSHINE_LOCAL_BASE, username, password).await
}

pub async fn close_active_sunshine_app_at(
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    if username.trim().is_empty() || password.is_empty() {
        return Err("本机尚未绑定托管凭据，无法执行一键断开被控。".to_string());
    }
    let client = build_local_client()?;

    let csrf_token = match client
        .get(format!("{base_url}/api/csrf-token"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<CsrfTokenResponse>(&t).ok())
            .map(|c| c.csrf_token),
        _ => None,
    };

    let mut req = client
        .post(format!("{base_url}/api/apps/close"))
        .basic_auth(username.trim(), Some(password))
        .header("Content-Type", "application/json")
        .body("{}");
    if let Some(tok) = csrf_token {
        req = req.header("X-CSRF-Token", tok);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("请求本机被控引擎断开连接失败: {e}"))?;

    let status = resp.status();
    let resp_text = resp.text().await.unwrap_or_default();
    if status.as_u16() == 401 {
        return Err("本机被控服务凭据已失效，请重新启用本机被控后重试。".to_string());
    }
    if !status.is_success() {
        return Err(format!(
            "本机被控引擎拒绝断开请求（HTTP {status}）: {resp_text}"
        ));
    }

    if let Ok(parsed) = serde_json::from_str::<SavePinResponse>(&resp_text) {
        if !parsed.status {
            return Err(format!(
                "断开远程连接失败: {}",
                parsed.error.unwrap_or_else(|| "未知错误".into())
            ));
        }
    }

    Ok(())
}

/// Fetch paired Moonlight clients currently stored in local Sunshine via official
/// `GET https://127.0.0.1:47990/api/clients/list`.
pub async fn fetch_paired_clients(
    username: &str,
    password: &str,
) -> Result<Vec<PairedSunshineClient>, String> {
    fetch_paired_clients_at(SUNSHINE_LOCAL_BASE, username, password).await
}

pub async fn fetch_paired_clients_at(
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<Vec<PairedSunshineClient>, String> {
    if username.trim().is_empty() || password.is_empty() {
        return Err("本机尚未绑定托管凭据，无法查询已配对客户端列表。".to_string());
    }
    let client = build_local_client()?;
    let resp = client
        .get(format!("{base_url}/api/clients/list"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
        .map_err(|e| format!("查询本机已配对客户端失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("查询已配对客户端失败（HTTP {}）", resp.status()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取已配对客户端响应失败: {e}"))?;
    let parsed: PairedClientsResponse =
        serde_json::from_str(&text).map_err(|e| format!("解析已配对客户端失败: {e}"))?;
    Ok(parsed.named_certs)
}

/// Revoke a single paired Moonlight client by UUID via official Sunshine
/// `POST https://127.0.0.1:47990/api/clients/unpair` (verified against Sunshine v2026.914.233613).
pub async fn unpair_sunshine_client(
    username: &str,
    password: &str,
    uuid: &str,
) -> Result<(), String> {
    unpair_sunshine_client_at(SUNSHINE_LOCAL_BASE, username, password, uuid).await
}

pub async fn unpair_sunshine_client_at(
    base_url: &str,
    username: &str,
    password: &str,
    uuid: &str,
) -> Result<(), String> {
    let clean_uuid = uuid.trim();
    if username.trim().is_empty() || password.is_empty() || clean_uuid.is_empty() {
        return Err("缺少托管凭据或客户端 UUID，无法解绑。".to_string());
    }
    let client = build_local_client()?;

    let csrf_token = match client
        .get(format!("{base_url}/api/csrf-token"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<CsrfTokenResponse>(&t).ok())
            .map(|c| c.csrf_token),
        _ => None,
    };

    let body = serde_json::to_string(&UnpairClientPayload { uuid: clean_uuid })
        .map_err(|e| format!("序列化解绑请求失败: {e}"))?;
    let mut req = client
        .post(format!("{base_url}/api/clients/unpair"))
        .basic_auth(username.trim(), Some(password))
        .header("Content-Type", "application/json")
        .body(body);
    if let Some(tok) = csrf_token {
        req = req.header("X-CSRF-Token", tok);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("请求解绑临时协助客户端失败: {e}"))?;
    let status = resp.status();
    let resp_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("解绑临时客户端失败（HTTP {status}）: {resp_text}"));
    }
    Ok(())
}

/// Update (or clear when `value` is `None`) a single Sunshine config key via official
/// `GET /api/config` -> `POST /api/config` -> `POST /api/restart` using FineDesk's already-bound
/// local Sunshine credentials (zero UAC popup!).
///
/// Verified against official `LizardByte/Sunshine` `src/confighttp.cpp`:
/// - `GET /api/config` returns `{ status, platform, version, ...sunshine_conf_keys }`.
/// - `POST /api/config` overwrites `sunshine.conf` with all non-empty keys in the JSON body,
///   so metadata keys (`status`, `platform`, `version`) MUST be stripped first.
/// - `POST /api/restart` triggers `platf::restart()` immediately (connection may close mid-response).
pub async fn update_sunshine_config_key_and_restart(
    username: &str,
    password: &str,
    key: &str,
    value: Option<&str>,
) -> Result<(), String> {
    update_sunshine_config_key_and_restart_at(SUNSHINE_LOCAL_BASE, username, password, key, value)
        .await
}

pub async fn update_sunshine_config_key_and_restart_at(
    base_url: &str,
    username: &str,
    password: &str,
    key: &str,
    value: Option<&str>,
) -> Result<(), String> {
    if username.trim().is_empty() || password.is_empty() {
        return Err("本机尚未绑定被控引擎凭据，无法免 UAC 更新配置。".to_string());
    }
    let clean_key = key.trim();
    if clean_key.is_empty() {
        return Err("配置项名称不能为空".to_string());
    }

    let client = build_local_client()?;

    // 1. Read existing Sunshine config JSON
    let get_resp = client
        .get(format!("{base_url}/api/config"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
        .map_err(|e| format!("读取本机被控引擎配置失败: {e}"))?;
    if get_resp.status().as_u16() == 401 {
        return Err("本机被控服务凭据已失效，请重新启用被控或通过管理员权限保存。".to_string());
    }
    if !get_resp.status().is_success() {
        return Err(format!(
            "读取本机被控引擎配置返回异常（HTTP {}）",
            get_resp.status()
        ));
    }
    let cfg_text = get_resp
        .text()
        .await
        .map_err(|e| format!("读取配置响应体失败: {e}"))?;
    let mut cfg_val: serde_json::Value =
        serde_json::from_str(&cfg_text).map_err(|e| format!("解析被控引擎配置 JSON 失败: {e}"))?;
    let Some(obj) = cfg_val.as_object_mut() else {
        return Err("被控引擎配置返回格式不是 JSON 对象".to_string());
    };

    // Strip response-only metadata fields added by Sunshine's `getConfig()`
    obj.remove("status");
    obj.remove("platform");
    obj.remove("version");
    obj.remove("csrf_token");

    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => {
            obj.insert(clean_key.to_string(), serde_json::Value::String(v.to_string()));
        }
        None => {
            obj.remove(clean_key);
        }
    }

    // 2. Fetch CSRF token
    let csrf_token = match client
        .get(format!("{base_url}/api/csrf-token"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<CsrfTokenResponse>(&t).ok())
            .map(|c| c.csrf_token),
        _ => None,
    };

    // 3. Save updated config
    let body = serde_json::to_string(&cfg_val).map_err(|e| format!("序列化配置失败: {e}"))?;
    let mut save_req = client
        .post(format!("{base_url}/api/config"))
        .basic_auth(username.trim(), Some(password))
        .header("Content-Type", "application/json")
        .body(body);
    if let Some(ref tok) = csrf_token {
        save_req = save_req.header("X-CSRF-Token", tok.as_str());
    }
    let save_resp = save_req
        .send()
        .await
        .map_err(|e| format!("保存本机被控引擎配置失败: {e}"))?;
    let save_status = save_resp.status();
    let save_text = save_resp.text().await.unwrap_or_default();
    if !save_status.is_success() {
        return Err(format!(
            "被控引擎拒绝保存配置（HTTP {save_status}）: {save_text}"
        ));
    }
    if let Ok(parsed) = serde_json::from_str::<SavePinResponse>(&save_text) {
        if !parsed.status {
            return Err(format!(
                "保存被控引擎配置未通过: {}",
                parsed.error.unwrap_or_else(|| "未知错误".into())
            ));
        }
    }

    // 4. Trigger graceful Sunshine restart so updated `virtual_sink` takes effect
    let mut restart_req = client
        .post(format!("{base_url}/api/restart"))
        .basic_auth(username.trim(), Some(password))
        .header("Content-Type", "application/json")
        .body("{}");
    if let Some(ref tok) = csrf_token {
        restart_req = restart_req.header("X-CSRF-Token", tok.as_str());
    }
    match restart_req.send().await {
        Ok(resp) => {
            let st = resp.status();
            if st.as_u16() == 401 || st.as_u16() == 403 {
                return Err(format!("重启被控引擎权限校验失败（HTTP {st}）"));
            }
        }
        Err(e) if e.is_connect() => {
            return Err(format!("连接被控引擎重启接口失败: {e}"));
        }
        Err(_) => {
            // Expected when `platf::restart()` tears down the HTTPS listener immediately
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn extracts_uniqueid_from_sunshine_serverinfo_xml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>OfficePC</hostname><uniqueid>F64B020F-65FB-5509-5B0B-5E76C75FF8E8</uniqueid><PairStatus>0</PairStatus></root>"#;
        assert_eq!(
            extract_serverinfo_xml_tag(xml, "uniqueid").as_deref(),
            Some("F64B020F-65FB-5509-5B0B-5E76C75FF8E8")
        );
        assert_eq!(extract_serverinfo_xml_tag(xml, "missing"), None);
    }

    #[test]
    fn matches_pending_pairing_by_tailscale_ip_first() {
        let list = vec![
            PendingPairingEntry {
                id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                name: "other".into(),
                address: "100.70.1.5".into(),
            },
            PendingPairingEntry {
                id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                name: "laptop".into(),
                address: "::ffff:100.70.19.10".into(),
            },
        ];
        let picked = select_pending_pairing(&list, Some("100.70.19.10")).unwrap();
        assert_eq!(picked.id, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    }

    #[tokio::test]
    async fn probes_uninitialized_and_auto_initializes_without_restart() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");

        let server = tokio::spawn(async move {
            let mut initialized_creds: Option<(String, String)> = None;
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let body = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("").trim();

                let resp = if first.starts_with("GET /api/pin") {
                    if initialized_creds.is_none() {
                        "HTTP/1.1 302 Found\r\nLocation: /welcome\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    } else if req.to_ascii_lowercase().contains("authorization: basic ") {
                        let json = r#"{"pairings":[]}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                            json.len()
                        )
                    } else {
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    }
                } else if first.starts_with("POST /api/password") {
                    let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
                    let u = parsed["newUsername"].as_str().unwrap().to_string();
                    let p = parsed["newPassword"].as_str().unwrap().to_string();
                    let c = parsed["confirmNewPassword"].as_str().unwrap().to_string();
                    assert_eq!(u, MANAGED_SUNSHINE_USERNAME);
                    assert_eq!(p, c);
                    assert_eq!(p.len(), 24);
                    // Must not send Origin/Referer so Sunshine's CSRF guard allows non-browser init
                    assert!(!req.to_ascii_lowercase().contains("\norigin:"));
                    assert!(!req.to_ascii_lowercase().contains("\nreferer:"));
                    initialized_creds = Some((u, p));
                    let json = r#"{"status":true}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                };
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        assert_eq!(
            probe_sunshine_auth_state_at(&base).await,
            SunshineAuthState::Uninitialized
        );
        let (u, p) = auto_initialize_sunshine_credentials_at(&base)
            .await
            .expect("auto init should succeed");
        assert_eq!(u, MANAGED_SUNSHINE_USERNAME);
        assert_eq!(p.len(), 24);
        assert_eq!(
            probe_sunshine_auth_state_at(&base).await,
            SunshineAuthState::Configured
        );

        server.abort();
    }

    #[test]
    fn parses_sunshine_serverinfo_busy_and_free_states() {
        let busy_xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><currentgame>881448767</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"#;
        assert_eq!(
            parse_serverinfo_busy(busy_xml),
            (true, Some("881448767".to_string()))
        );

        let free_xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state></root>"#;
        assert_eq!(parse_serverinfo_busy(free_xml), (false, None));
    }

    #[tokio::test]
    async fn closes_active_app_with_basic_auth_and_csrf_token() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let lower = req.to_ascii_lowercase();

                let resp = if first.starts_with("GET /api/csrf-token") {
                    assert!(lower.contains("authorization: basic "));
                    let json = r#"{"csrf_token":"tok-12345"}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    )
                } else if first.starts_with("POST /api/apps/close") {
                    assert!(lower.contains("authorization: basic "));
                    assert!(lower.contains("x-csrf-token: tok-12345"));
                    let json = r#"{"status":true}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        close_active_sunshine_app_at(&base, "finedesk", "secret-pass")
            .await
            .expect("close_active_sunshine_app should succeed");
        server.abort();
    }

    #[tokio::test]
    async fn lists_and_unpairs_single_client_by_uuid() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");

        let server = tokio::spawn(async move {
            let mut clients = vec![
                PairedSunshineClient {
                    uuid: "PERM-UUID-1".into(),
                    name: "Office-PC".into(),
                    enabled: true,
                },
                PairedSunshineClient {
                    uuid: "TEMP-UUID-2".into(),
                    name: "FD-Temp-abc123-HelperPC".into(),
                    enabled: true,
                },
            ];
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let body = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("").trim();

                let resp = if first.starts_with("GET /api/clients/list") {
                    let json = serde_json::json!({
                        "named_certs": clients,
                        "status": true,
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    )
                } else if first.starts_with("GET /api/csrf-token") {
                    let json = r#"{"csrf_token":"tok-unpair"}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    )
                } else if first.starts_with("POST /api/clients/unpair") {
                    assert!(req.to_ascii_lowercase().contains("x-csrf-token: tok-unpair"));
                    let v: serde_json::Value = serde_json::from_str(body).unwrap();
                    let target = v["uuid"].as_str().unwrap_or("");
                    clients.retain(|c| c.uuid != target);
                    let json = r#"{"status":true}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        let before = fetch_paired_clients_at(&base, "finedesk", "secret")
            .await
            .unwrap();
        assert_eq!(before.len(), 2);

        unpair_sunshine_client_at(&base, "finedesk", "secret", "TEMP-UUID-2")
            .await
            .unwrap();

        let after = fetch_paired_clients_at(&base, "finedesk", "secret")
            .await
            .unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].uuid, "PERM-UUID-1");

        server.abort();
    }

    #[tokio::test]
    async fn updates_virtual_sink_via_api_config_stripping_meta_and_restarts() {
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");

        let saved_body: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
        let restarted: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
        let saved_bg = saved_body.clone();
        let restarted_bg = restarted.clone();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let body = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("").trim();

                if first.starts_with("GET /api/config") {
                    let json = serde_json::json!({
                        "status": true,
                        "platform": "windows",
                        "version": "2026.914.233613",
                        "encoder": "nvenc",
                        "system_tray": "disabled",
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if first.starts_with("GET /api/csrf-token") {
                    let json = r#"{"csrf_token":"tok-cfg"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if first.starts_with("POST /api/config") {
                    assert!(req.to_ascii_lowercase().contains("x-csrf-token: tok-cfg"));
                    let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
                    *saved_bg.lock().unwrap() = Some(parsed);
                    let json = r#"{"status":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if first.starts_with("POST /api/restart") {
                    assert!(req.to_ascii_lowercase().contains("x-csrf-token: tok-cfg"));
                    *restarted_bg.lock().unwrap() = true;
                    // Simulate Sunshine dropping socket immediately on restart
                    drop(stream);
                }
            }
        });

        let sink_id = "{0.0.0.00000000}.{cb7cb309-07dc-4cea-89e1-991e4b026524}";
        update_sunshine_config_key_and_restart_at(
            &base,
            "finedesk",
            "secret",
            "virtual_sink",
            Some(sink_id),
        )
        .await
        .expect("should save config and trigger restart cleanly");

        let saved = saved_body.lock().unwrap().clone().expect("POST /api/config hit");
        assert!(saved.get("status").is_none(), "must strip response status meta");
        assert!(saved.get("platform").is_none(), "must strip platform meta");
        assert!(saved.get("version").is_none(), "must strip version meta");
        assert_eq!(saved["encoder"], "nvenc");
        assert_eq!(saved["system_tray"], "disabled");
        assert_eq!(saved["virtual_sink"], sink_id);
        assert!(*restarted.lock().unwrap(), "POST /api/restart must be called");

        server.abort();
    }
}
