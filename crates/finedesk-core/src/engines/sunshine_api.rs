use std::time::Duration;

use serde::{Deserialize, Serialize};

const SUNSHINE_LOCAL_BASE: &str = "https://127.0.0.1:47990";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PendingPairingEntry {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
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

fn build_local_client() -> Result<reqwest::Client, String> {
    // Strictly only used against 127.0.0.1:47990 self-signed Sunshine local WebUI
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("创建本地 Sunshine API 客户端失败: {e}"))
}

/// Verify local Sunshine WebUI Basic Auth credentials by calling `GET https://127.0.0.1:47990/api/pin`.
pub async fn verify_sunshine_credentials(username: &str, password: &str) -> Result<(), String> {
    if username.trim().is_empty() || password.is_empty() {
        return Err("Sunshine 用户名或密码不能为空".to_string());
    }
    let client = build_local_client()?;
    let resp = client
        .get(format!("{SUNSHINE_LOCAL_BASE}/api/pin"))
        .basic_auth(username.trim(), Some(password))
        .send()
        .await
        .map_err(|e| format!("无法连接本机 Sunshine 服务 (127.0.0.1:47990): {e}"))?;

    if resp.status().is_success() {
        Ok(())
    } else if resp.status().as_u16() == 401 {
        Err("Sunshine 账号或密码错误，请核对本机 Sunshine 登录凭据。".to_string())
    } else if resp.status().is_redirection() {
        Err("本机 Sunshine 尚未完成首次账号初始化，请先在 Sunshine 设置管理员账号。".to_string())
    } else {
        Err(format!(
            "验证本机 Sunshine 凭据返回异常状态码: {}",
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

    let client = build_local_client()?;

    // Fetch optional CSRF token as defense-in-depth (matches Sunshine v2026 confighttp.cpp)
    let csrf_token = match client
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

    let mut req = client
        .post(format!("{SUNSHINE_LOCAL_BASE}/api/pin"))
        .basic_auth(username.trim(), Some(password))
        .header("Content-Type", "application/json")
        .body(body);
    if let Some(tok) = csrf_token {
        req = req.header("X-CSRF-Token", tok);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("提交 PIN 给本机 Sunshine 失败: {e}"))?;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
