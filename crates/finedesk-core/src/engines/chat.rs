use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::engines::pairing_bridge::PAIRING_BRIDGE_PORT;

pub const MAX_CHAT_TEXT_CHARS: usize = 8192;

pub fn local_hms_now() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub peer_ip: String,
    pub sender_name: String,
    /// `"outgoing"` or `"incoming"`
    pub direction: String,
    /// `"text"` | `"file"` | `"folder"`
    pub kind: String,
    pub text: String,
    pub file_name: Option<String>,
    pub file_path: Option<String>,
    pub size_bytes: Option<u64>,
    pub item_count: Option<u32>,
    pub timestamp: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingChatMessage {
    pub id: String,
    pub sender_ip: String,
    pub sender_name: String,
    pub text: String,
    pub timestamp: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSendPayload {
    pub message_id: String,
    pub sender_name: String,
    pub access_password: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSendResponse {
    pub status: String, // "ok" | "rejected" | "error"
    pub message_id: Option<String>,
    pub message: String,
}

/// Send an authenticated P2P text chat message directly to a peer's FineDesk bridge (`:47995`).
pub async fn send_chat_message_to_peer(
    host_ip: &str,
    access_password: &str,
    sender_name: &str,
    text: &str,
    message_id: &str,
) -> Result<ChatSendResponse, String> {
    send_chat_message_to_peer_on_port(
        host_ip,
        PAIRING_BRIDGE_PORT,
        access_password,
        sender_name,
        text,
        message_id,
    )
    .await
}

pub async fn send_chat_message_to_peer_on_port(
    host_ip: &str,
    port: u16,
    access_password: &str,
    sender_name: &str,
    text: &str,
    message_id: &str,
) -> Result<ChatSendResponse, String> {
    let clean_text = text.trim();
    if clean_text.is_empty() {
        return Err("消息内容不能为空".into());
    }
    if clean_text.chars().count() > MAX_CHAT_TEXT_CHARS {
        return Err(format!("单条消息长度不能超过 {MAX_CHAT_TEXT_CHARS} 字"));
    }

    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("创建聊天客户端失败: {e}"))?;

    let url = format!("http://{}:{port}/v1/chat-message", host_ip.trim());
    let payload = ChatSendPayload {
        message_id: message_id.to_string(),
        sender_name: sender_name.to_string(),
        access_password: access_password.trim().to_string(),
        text: clean_text.to_string(),
    };
    let body =
        serde_json::to_string(&payload).map_err(|e| format!("序列化聊天消息失败: {e}"))?;

    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| {
            format!("无法发送消息到对方电脑（请确认对方已打开 FineDesk 且处于同一内网）: {e}")
        })?;

    let status = resp.status();
    let resp_text = resp.text().await.unwrap_or_default();
    if let Ok(parsed) = serde_json::from_str::<ChatSendResponse>(&resp_text) {
        if status.is_success() && parsed.status == "ok" {
            return Ok(parsed);
        }
        return Err(parsed.message);
    }

    if status.as_u16() == 404 {
        return Err("对方 FineDesk 版本较旧暂不支持聊天，请先更新对方电脑的 FineDesk.exe".into());
    }
    Err(format!("发送消息失败（HTTP {status}）"))
}
