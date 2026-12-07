use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::engines::pairing_bridge::{decode_base64url, encode_base64url, unix_now_secs};
use crate::platform::{fill_random_bytes, random_eight_digits};

pub const RELAY_PROTOCOL_VERSION: u8 = 1;
pub const DEFAULT_RELAY_TTL_SECS: u64 = 300;
pub const MIN_RELAY_TTL_SECS: u64 = 60;
pub const MAX_RELAY_TTL_SECS: u64 = 600;
pub const MAX_RELAY_ENVELOPE_BYTES: usize = 4096;

/// Default official zero-knowledge blind-mailbox relay URL.
/// Can be overridden at compile time via `FINEDESK_DEFAULT_RELAY_URL`.
pub const BUILTIN_DEFAULT_RELAY_URL: Option<&str> = match option_env!("FINEDESK_DEFAULT_RELAY_URL") {
    Some(v) if !v.is_empty() => Some(v),
    _ => Some("https://relay.finedesk.cc"),
};

/// Fixed domain salt used ONLY for the first-stage slow Argon2id master key derivation so both
/// sender and receiver can deterministically derive the brute-force-hardened `slot_id` solely
/// from the 8-digit code. Each encrypted payload additionally mixes a fresh 16-byte CSPRNG salt
/// and 12-byte CSPRNG nonce.
const MASTER_KDF_DOMAIN_SALT: &[u8] = b"FineDesk-Relay-v1-MasterSalt-2026";
const SLOT_ID_DOMAIN: &[u8] = b"finedesk-v1-slot:";
const AEAD_KEY_DOMAIN: &[u8] = b"finedesk-v1-aead-key:";
const AEAD_AAD_PREFIX: &[u8] = b"finedesk-relay-v1:";

/// Argon2id parameters: 32 MiB RAM, 2 iterations, 1 lane (~60-120ms on modern desktop CPU,
/// massively GPU/ASIC-resistant against malicious-server offline enumeration of 10^8 codes).
const ARGON2_M_COST_KIB: u32 = 32 * 1024;
const ARGON2_T_COST: u32 = 2;
const ARGON2_P_COST: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelaySettings {
    pub relay_url: String,
    #[serde(default = "default_ttl_secs")]
    pub ttl_secs: u64,
}

fn default_ttl_secs() -> u64 {
    DEFAULT_RELAY_TTL_SECS
}

impl Default for RelaySettings {
    fn default() -> Self {
        Self {
            relay_url: BUILTIN_DEFAULT_RELAY_URL
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .unwrap_or_default(),
            ttl_secs: DEFAULT_RELAY_TTL_SECS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayPayloadKind {
    Share,
    Invite,
    WolWake,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayPlainEnvelope {
    pub v: u8,
    pub kind: RelayPayloadKind,
    pub payload: String,
    pub created_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayCipherEnvelope {
    pub v: u8,
    pub salt: String,
    pub nonce: String,
    pub ct: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortCodeDepositResult {
    pub code: String,
    pub formatted_code: String,
    pub slot_id: String,
    pub kind: RelayPayloadKind,
    pub relay_url: String,
    pub expires_at_unix: u64,
    pub ttl_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortCodeClaimResult {
    pub kind: RelayPayloadKind,
    pub payload: String,
    pub created_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayHealthResult {
    pub reachable: bool,
    pub relay_url: String,
    pub latency_ms: u64,
    pub version: Option<u8>,
    pub detail: String,
}

/// Normalize a user-typed 8-digit short code (accepts spaces, hyphens, underscores, fullwidth spaces).
/// Returns `Some("48297316")` ONLY if the input is an exact 8-digit code (never confuses with
/// `FD-SHARE:...`, `FD-INVITE:...`, IP addresses, or arbitrary text).
pub fn normalize_short_code(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    let mut digits = String::with_capacity(8);
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if matches!(ch, '-' | ' ' | '_' | '\u{3000}' | '—' | '–') {
            continue;
        } else {
            return None;
        }
    }
    if digits.len() == 8 {
        Some(digits)
    } else {
        None
    }
}

/// Format an 8-digit canonical code as `XXXX-XXXX` for clean human reading.
pub fn format_short_code(canonical_code: &str) -> String {
    if canonical_code.len() == 8 && canonical_code.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}", &canonical_code[..4], &canonical_code[4..])
    } else {
        canonical_code.to_string()
    }
}

/// Normalize and validate a relay base URL (`http://` or `https://`).
pub fn normalize_relay_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("尚未配置盲信箱地址，请先填写盲信箱 URL（如 Cloudflare Worker / EdgeOne / 自建服务器地址）".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err("盲信箱地址必须以 https:// 或 http:// 开头".into());
    }
    let after_scheme = if lower.starts_with("https://") {
        &trimmed[8..]
    } else {
        &trimmed[7..]
    };
    if after_scheme.is_empty() || after_scheme.starts_with('/') || after_scheme.contains(char::is_whitespace) {
        return Err("盲信箱地址格式无效，请检查域名或 IP:端口 是否完整".into());
    }
    Ok(trimmed.to_string())
}

/// Derive a 32-byte memory-hard master key from the canonical 8-digit code via Argon2id.
pub fn derive_master_key(canonical_code: &str) -> Result<[u8; 32], String> {
    let code = normalize_short_code(canonical_code)
        .ok_or_else(|| "短数字码格式无效，请输入 8 位数字（例如 4829-7316）".to_string())?;
    let params = Params::new(ARGON2_M_COST_KIB, ARGON2_T_COST, ARGON2_P_COST, Some(32))
        .map_err(|e| format!("初始化 Argon2id 参数失败: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0u8; 32];
    argon2
        .hash_password_into(code.as_bytes(), MASTER_KDF_DOMAIN_SALT, &mut out)
        .map_err(|e| format!("派生零知识主密钥失败: {e}"))?;
    Ok(out)
}

/// Compute the 64-char lowercase hex slot ID stored on the relay server.
/// Because it is derived from the Argon2id `master_key`, the server never sees the 8-digit code
/// and cannot cheaply enumerate `10^8` codes via fast SHA256.
pub fn derive_slot_id(master_key: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(SLOT_ID_DOMAIN);
    hasher.update(master_key);
    hex::encode(hasher.finalize())
}

fn derive_aead_key(master_key: &[u8; 32], envelope_salt: &[u8; 16]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(AEAD_KEY_DOMAIN);
    hasher.update(master_key);
    hasher.update(envelope_salt);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn build_aad(slot_id: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(AEAD_AAD_PREFIX.len() + slot_id.len());
    aad.extend_from_slice(AEAD_AAD_PREFIX);
    aad.extend_from_slice(slot_id.as_bytes());
    aad
}

/// Encrypt a `FD-SHARE:...` or `FD-INVITE:...` payload locally using Argon2id + AES-256-GCM
/// with slot-bound AAD and fresh CSPRNG salt + nonce.
pub fn encrypt_mailbox_payload(
    canonical_code: &str,
    kind: RelayPayloadKind,
    payload: &str,
    ttl_secs: u64,
) -> Result<(String, RelayCipherEnvelope), String> {
    let clean_payload = payload.trim();
    if clean_payload.is_empty() {
        return Err("待加密的连接载荷不能为空".into());
    }
    let master_key = derive_master_key(canonical_code)?;
    let slot_id = derive_slot_id(&master_key);

    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    fill_random_bytes(&mut salt)?;
    fill_random_bytes(&mut nonce_bytes)?;

    let aead_key = derive_aead_key(&master_key, &salt);
    let cipher = Aes256Gcm::new_from_slice(&aead_key)
        .map_err(|e| format!("初始化 AES-256-GCM 加密器失败: {e}"))?;

    let plain_env = RelayPlainEnvelope {
        v: RELAY_PROTOCOL_VERSION,
        kind,
        payload: clean_payload.to_string(),
        created_at_unix: unix_now_secs(),
    };
    let plain_json =
        serde_json::to_vec(&plain_env).map_err(|e| format!("序列化盲信箱明文失败: {e}"))?;

    let aad = build_aad(&slot_id);
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &plain_json,
                aad: &aad,
            },
        )
        .map_err(|e| format!("AES-256-GCM 本地加密失败: {e}"))?;

    let clamped_ttl = ttl_secs.clamp(MIN_RELAY_TTL_SECS, MAX_RELAY_TTL_SECS);
    let cipher_env = RelayCipherEnvelope {
        v: RELAY_PROTOCOL_VERSION,
        salt: encode_base64url(&salt),
        nonce: encode_base64url(&nonce_bytes),
        ct: encode_base64url(&ciphertext),
        ttl_secs: Some(clamped_ttl),
    };

    let wire_len = serde_json::to_vec(&cipher_env)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if wire_len > MAX_RELAY_ENVELOPE_BYTES {
        return Err(format!(
            "加密后载荷体积过大（{} 字节，上限 {} 字节），请改用离线长码传输。",
            wire_len, MAX_RELAY_ENVELOPE_BYTES
        ));
    }

    Ok((slot_id, cipher_env))
}

/// Decrypt a ciphertext envelope retrieved from the relay server using the user-entered 8-digit code.
pub fn decrypt_mailbox_payload(
    raw_code: &str,
    expected_slot_id: &str,
    envelope: &RelayCipherEnvelope,
) -> Result<RelayPlainEnvelope, String> {
    if envelope.v != RELAY_PROTOCOL_VERSION {
        return Err(format!(
            "盲信箱密文协议版本不兼容（收到 v{}，当前仅支持 v{}）",
            envelope.v, RELAY_PROTOCOL_VERSION
        ));
    }
    let master_key = derive_master_key(raw_code)?;
    let derived_slot_id = derive_slot_id(&master_key);
    if derived_slot_id != expected_slot_id {
        return Err("盲信箱槽位校验失败，请重新核对 8 位数字码".into());
    }

    let salt_vec = decode_base64url(&envelope.salt).map_err(|_| "密文盐值损坏".to_string())?;
    let salt: [u8; 16] = salt_vec
        .try_into()
        .map_err(|_| "密文盐值长度无效".to_string())?;

    let nonce_vec = decode_base64url(&envelope.nonce).map_err(|_| "密文随机数损坏".to_string())?;
    let nonce_bytes: [u8; 12] = nonce_vec
        .try_into()
        .map_err(|_| "密文随机数长度无效".to_string())?;

    let ct = decode_base64url(&envelope.ct).map_err(|_| "密文主体编码损坏".to_string())?;
    let aead_key = derive_aead_key(&master_key, &salt);
    let cipher = Aes256Gcm::new_from_slice(&aead_key)
        .map_err(|e| format!("初始化 AES-256-GCM 解密器失败: {e}"))?;

    let aad = build_aad(&derived_slot_id);
    let plain_bytes = cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &ct,
                aad: &aad,
            },
        )
        .map_err(|_| "8 位数字码解密校验失败（密文可能被篡改或数字码不匹配）".to_string())?;

    let plain_env: RelayPlainEnvelope = serde_json::from_slice(&plain_bytes)
        .map_err(|e| format!("解析盲信箱解密内容失败: {e}"))?;
    if plain_env.v != RELAY_PROTOCOL_VERSION {
        return Err("盲信箱内容版本不兼容".into());
    }
    if plain_env.payload.trim().is_empty() {
        return Err("盲信箱取回的连接内容为空".into());
    }
    Ok(plain_env)
}

fn build_relay_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(12))
        .user_agent("FineDesk-RelayClient/1.0")
        .build()
        .map_err(|e| format!("初始化盲信箱 HTTP 客户端失败: {e}"))
}

#[derive(Debug, Deserialize)]
struct HealthBody {
    status: Option<String>,
    version: Option<u8>,
}

/// Probe `GET {base_url}/v1/health` and measure real round-trip latency.
pub async fn probe_relay_health(raw_base_url: &str) -> Result<RelayHealthResult, String> {
    let base_url = normalize_relay_url(raw_base_url)?;
    let client = build_relay_http_client()?;
    let url = format!("{base_url}/v1/health");
    let start = Instant::now();
    let resp = client.get(&url).send().await.map_err(|e| {
        format!("无法连通盲信箱（{base_url}），请检查地址、网络或服务器端口放行情况：{e}")
    })?;
    let latency_ms = start.elapsed().as_millis() as u64;
    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Ok(RelayHealthResult {
            reachable: false,
            relay_url: base_url,
            latency_ms,
            version: None,
            detail: format!("服务端返回异常状态码 HTTP {}", status.as_u16()),
        });
    }

    let parsed = serde_json::from_str::<HealthBody>(&body_text).ok();
    let ok_flag = parsed
        .as_ref()
        .and_then(|h| h.status.as_deref())
        .is_some_and(|s| s.eq_ignore_ascii_case("ok"));

    if !ok_flag {
        return Ok(RelayHealthResult {
            reachable: false,
            relay_url: base_url,
            latency_ms,
            version: parsed.and_then(|h| h.version),
            detail: "目标地址响应了 HTTP 200，但不是标准的 FineDesk 盲信箱接口（缺少 status=ok）".into(),
        });
    }

    Ok(RelayHealthResult {
        reachable: true,
        relay_url: base_url,
        latency_ms,
        version: parsed.and_then(|h| h.version),
        detail: format!("盲信箱已连通（延迟 {latency_ms}ms）"),
    })
}

/// Generate a fresh CSPRNG 8-digit code, encrypt the payload locally via Argon2id + AES-256-GCM,
/// and deposit ONLY the ciphertext envelope into `PUT {base_url}/v1/mailbox/{slot_id}`.
pub async fn deposit_short_code(
    raw_base_url: &str,
    kind: RelayPayloadKind,
    payload: &str,
    ttl_secs: u64,
) -> Result<ShortCodeDepositResult, String> {
    let base_url = normalize_relay_url(raw_base_url)?;
    let client = build_relay_http_client()?;
    let clamped_ttl = ttl_secs.clamp(MIN_RELAY_TTL_SECS, MAX_RELAY_TTL_SECS);
    let payload_owned = payload.trim().to_string();

    // Retry up to 3 times if a random 8-digit slot happens to collide (HTTP 409)
    for attempt in 0..3 {
        let code = random_eight_digits()?;
        let code_for_kdf = code.clone();
        let payload_for_kdf = payload_owned.clone();
        let (slot_id, envelope) = tokio::task::spawn_blocking(move || {
            encrypt_mailbox_payload(&code_for_kdf, kind, &payload_for_kdf, clamped_ttl)
        })
        .await
        .map_err(|e| format!("加密任务异常: {e}"))??;

        let url = format!("{base_url}/v1/mailbox/{slot_id}");
        let body_json =
            serde_json::to_string(&envelope).map_err(|e| format!("编码上传报文失败: {e}"))?;

        let mut last_net_err = None;
        let mut response = None;
        for net_try in 0..2 {
            match client
                .put(&url)
                .header("Content-Type", "application/json")
                .body(body_json.clone())
                .send()
                .await
            {
                Ok(r) => {
                    response = Some(r);
                    break;
                }
                Err(e) => {
                    last_net_err = Some(e);
                    if net_try == 0 {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                    }
                }
            }
        }

        let resp = match response {
            Some(r) => r,
            None => {
                let err = last_net_err.map(|e| e.to_string()).unwrap_or_default();
                return Err(format!(
                    "上传加密短码到盲信箱失败（可改用下方离线长码兜底）：{err}"
                ));
            }
        };

        let status = resp.status();
        if status.as_u16() == 409 && attempt < 2 {
            continue;
        }
        if status.as_u16() == 429 {
            return Err("生成短码过于频繁，请等待 1 分钟后再试。".into());
        }
        if !status.is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(format!(
                "盲信箱拒绝写入（HTTP {}）：{}",
                status.as_u16(),
                txt.chars().take(180).collect::<String>()
            ));
        }

        let now = unix_now_secs();
        return Ok(ShortCodeDepositResult {
            formatted_code: format_short_code(&code),
            code,
            slot_id,
            kind,
            relay_url: base_url,
            expires_at_unix: now + clamped_ttl,
            ttl_secs: clamped_ttl,
        });
    }

    Err("盲信箱槽位冲突，请重试生成 8 位短码。".into())
}

/// Claim and locally decrypt a burn-after-read mailbox entry using an 8-digit short code.
pub async fn claim_short_code(
    raw_base_url: &str,
    raw_code: &str,
) -> Result<ShortCodeClaimResult, String> {
    let base_url = normalize_relay_url(raw_base_url)?;
    let canonical = normalize_short_code(raw_code)
        .ok_or_else(|| "请输入正确的 8 位数字码（如 4829-7316）".to_string())?;

    let code_for_kdf = canonical.clone();
    let slot_id = tokio::task::spawn_blocking(move || {
        let mk = derive_master_key(&code_for_kdf)?;
        Ok::<String, String>(derive_slot_id(&mk))
    })
    .await
    .map_err(|e| format!("计算短码槽位失败: {e}"))??;

    let client = build_relay_http_client()?;
    let url = format!("{base_url}/v1/mailbox/{slot_id}");

    let mut last_net_err = None;
    let mut response = None;
    for net_try in 0..2 {
        match client.get(&url).send().await {
            Ok(r) => {
                response = Some(r);
                break;
            }
            Err(e) => {
                last_net_err = Some(e);
                if net_try == 0 {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            }
        }
    }

    let resp = match response {
        Some(r) => r,
        None => {
            let err = last_net_err.map(|e| e.to_string()).unwrap_or_default();
            return Err(format!(
                "无法连接到盲信箱（{base_url}），请检查网络或改用离线长码：{err}"
            ));
        }
    };

    let status = resp.status();
    if status.as_u16() == 404 {
        return Err("该 8 位数字码无效、已过期（超过 5 分钟）或已被使用销毁，请在主机端重新生成。".into());
    }
    if status.as_u16() == 429 {
        return Err("尝试次数过多已触发防猜号限流，请稍等 1 分钟后再试。".into());
    }
    if !status.is_success() {
        let txt = resp.text().await.unwrap_or_default();
        return Err(format!(
            "盲信箱取件失败（HTTP {}）：{}",
            status.as_u16(),
            txt.chars().take(180).collect::<String>()
        ));
    }

    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取盲信箱密文失败: {e}"))?;
    if body.len() > MAX_RELAY_ENVELOPE_BYTES * 2 {
        return Err("盲信箱返回的数据体积异常，已拒绝解密。".into());
    }

    let cipher_env: RelayCipherEnvelope =
        serde_json::from_str(&body).map_err(|e| format!("解析盲信箱密文格式失败: {e}"))?;

    let code_for_dec = canonical;
    let slot_for_dec = slot_id;
    let plain = tokio::task::spawn_blocking(move || {
        decrypt_mailbox_payload(&code_for_dec, &slot_for_dec, &cipher_env)
    })
    .await
    .map_err(|e| format!("本地解密任务异常: {e}"))??;

    Ok(ShortCodeClaimResult {
        kind: plain.kind,
        payload: plain.payload,
        created_at_unix: plain.created_at_unix,
    })
}

/// Best-effort deletion of an unclaimed mailbox slot (e.g. when user revokes or regenerates).
pub async fn delete_short_code(raw_base_url: &str, slot_id: &str) -> Result<(), String> {
    let base_url = normalize_relay_url(raw_base_url)?;
    if slot_id.len() != 64 || !slot_id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Ok(());
    }
    let client = build_relay_http_client()?;
    let url = format!("{base_url}/v1/mailbox/{slot_id}");
    let _ = client.delete(&url).send().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn short_code_normalization_and_formatting_work_strictly() {
        assert_eq!(normalize_short_code("48297316").as_deref(), Some("48297316"));
        assert_eq!(normalize_short_code("4829-7316").as_deref(), Some("48297316"));
        assert_eq!(normalize_short_code(" 4829 7316 ").as_deref(), Some("48297316"));
        assert_eq!(normalize_short_code("4829—7316").as_deref(), Some("48297316"));
        assert_eq!(format_short_code("48297316"), "4829-7316");

        assert_eq!(normalize_short_code("1234567"), None);
        assert_eq!(normalize_short_code("123456789"), None);
        assert_eq!(normalize_short_code("FD-SHARE:12345678"), None);
        assert_eq!(normalize_short_code("192.168.1.1"), None);
        assert_eq!(normalize_short_code("4829abcd"), None);
    }

    #[test]
    fn relay_url_validation_rejects_bad_inputs() {
        assert_eq!(
            normalize_relay_url("https://relay.example.com/").unwrap(),
            "https://relay.example.com"
        );
        assert_eq!(
            normalize_relay_url(" http://47.98.1.2:8787/ ").unwrap(),
            "http://47.98.1.2:8787"
        );
        assert!(normalize_relay_url("").is_err());
        assert!(normalize_relay_url("ftp://example.com").is_err());
        assert!(normalize_relay_url("relay.example.com").is_err());
    }

    #[test]
    fn zero_knowledge_encrypt_decrypt_roundtrip_and_tamper_resistance() {
        let code = "48297316";
        let secret_payload = "FD-SHARE:eyJkZXZpY2UiOnsibmFtZSI6Ik9mZmljZS1QQyIsInRhaWxzY2FsZV9pcCI6IjEwMC42NC4wLjEwIn0sImFjY2Vzc19wYXNzd29yZCI6Ijk5MTU4MCIsInRhaWxzY2FsZV9hdXRoX2tleSI6InRza2V5LWF1dGgta1Rlc3RLZXkxMjM0NTY3ODkifQ";

        let (slot_id, env) =
            encrypt_mailbox_payload(code, RelayPayloadKind::Share, secret_payload, 300)
                .expect("encrypt succeeds");

        assert_eq!(slot_id.len(), 64);
        assert!(slot_id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));

        // Zero-knowledge assertion: wire JSON never leaks plaintext secrets or the 8-digit code
        let wire_json = serde_json::to_string(&env).unwrap();
        assert!(wire_json.len() <= MAX_RELAY_ENVELOPE_BYTES);
        assert!(!wire_json.contains(code));
        assert!(!wire_json.contains("FD-SHARE"));
        assert!(!wire_json.contains("tskey-auth"));
        assert!(!wire_json.contains("100.64.0.10"));
        assert!(!wire_json.contains("991580"));

        // Valid decrypt succeeds
        let decrypted = decrypt_mailbox_payload("4829-7316", &slot_id, &env).expect("decrypt ok");
        assert_eq!(decrypted.kind, RelayPayloadKind::Share);
        assert_eq!(decrypted.payload, secret_payload);

        // Wrong 8-digit code fails cleanly
        assert!(decrypt_mailbox_payload("4829-7317", &slot_id, &env).is_err());

        // Swapped slot_id fails AAD verification
        let fake_slot = "0".repeat(64);
        assert!(decrypt_mailbox_payload(code, &fake_slot, &env).is_err());

        // Tampered ciphertext fails AES-GCM tag verification
        let mut tampered = env.clone();
        let mut ct_bytes = decode_base64url(&tampered.ct).unwrap();
        ct_bytes[0] ^= 0xFF;
        tampered.ct = encode_base64url(&ct_bytes);
        assert!(decrypt_mailbox_payload(code, &slot_id, &tampered).is_err());
    }

    #[tokio::test]
    async fn relay_http_roundtrip_burn_after_read_and_rate_limit() {
        // Minimal in-process loopback blind mailbox matching the exact v1 HTTP contract
        let store: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let get_hits: Arc<Mutex<u32>> = Arc::new(Mutex::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let store_bg = store.clone();
        let hits_bg = get_hits.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let st = store_bg.clone();
                let gh = hits_bg.clone();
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

                    let (status, resp_body) = if method == "GET" && path == "/v1/health" {
                        ("200 OK", r#"{"status":"ok","service":"finedesk-relay","version":1}"#.to_string())
                    } else if let Some(slot) = path.strip_prefix("/v1/mailbox/") {
                        match method {
                            "PUT" => {
                                let mut g = st.lock().unwrap();
                                if g.contains_key(slot) {
                                    ("409 Conflict", r#"{"error":"slot_exists"}"#.to_string())
                                } else {
                                    g.insert(slot.to_string(), body);
                                    ("201 Created", r#"{"ok":true,"expires_in":300}"#.to_string())
                                }
                            }
                            "GET" => {
                                let mut c = gh.lock().unwrap();
                                *c += 1;
                                if *c > 3 {
                                    ("429 Too Many Requests", r#"{"error":"rate_limited"}"#.to_string())
                                } else {
                                    let mut g = st.lock().unwrap();
                                    match g.remove(slot) {
                                        Some(val) => ("200 OK", val),
                                        None => ("404 Not Found", r#"{"error":"not_found"}"#.to_string()),
                                    }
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

        let base_url = format!("http://127.0.0.1:{port}");

        // 1. Health check
        let health = probe_relay_health(&base_url).await.expect("health ok");
        assert!(health.reachable);
        assert_eq!(health.version, Some(1));

        // 2. Deposit encrypted FD-SHARE payload
        let raw_share = "FD-SHARE:test-payload-123456";
        let deposited = deposit_short_code(&base_url, RelayPayloadKind::Share, raw_share, 300)
            .await
            .expect("deposit ok");
        assert_eq!(deposited.code.len(), 8);
        assert_eq!(deposited.formatted_code.len(), 9);

        // 3. First claim succeeds and returns exact plaintext
        let claimed = claim_short_code(&base_url, &deposited.formatted_code)
            .await
            .expect("claim ok");
        assert_eq!(claimed.kind, RelayPayloadKind::Share);
        assert_eq!(claimed.payload, raw_share);

        // 4. Second claim MUST fail (burn-after-read!)
        let second = claim_short_code(&base_url, &deposited.code).await;
        assert!(second.is_err());
        assert!(second.unwrap_err().contains("过期"));

        // 5. Rate-limit triggers cleanly on excess attempts
        let _ = claim_short_code(&base_url, "0000-0001").await;
        let rl = claim_short_code(&base_url, "0000-0002").await;
        assert!(rl.is_err());
        assert!(rl.unwrap_err().contains("限流"));

        srv.abort();
    }

    #[test]
    fn default_relay_settings_uses_official_finedesk_relay_url() {
        let defaults = RelaySettings::default();
        assert!(
            !defaults.relay_url.is_empty(),
            "Default relay_url must never compile empty — 8-digit pairing depends on a built-in HTTPS relay"
        );
        assert!(
            defaults.relay_url.starts_with("https://"),
            "Default relay_url must use https://, got: {}",
            defaults.relay_url
        );
        if option_env!("FINEDESK_DEFAULT_RELAY_URL").is_none() {
            assert_eq!(defaults.relay_url, "https://relay.finedesk.cc");
        }
    }
}
