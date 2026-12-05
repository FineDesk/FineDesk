use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_BODY_BYTES: usize = 4096;
const MIN_TTL_SECS: u64 = 60;
const MAX_TTL_SECS: u64 = 600;
const DEFAULT_TTL_SECS: u64 = 300;

#[derive(Debug, Clone)]
struct ServerConfig {
    bind: String,
    max_slots: usize,
    get_rpm: u32,
    put_rpm: u32,
    trust_proxy: bool,
}

impl ServerConfig {
    fn from_env() -> Self {
        Self {
            bind: std::env::var("FINEDESK_RELAY_BIND").unwrap_or_else(|_| "0.0.0.0:8787".into()),
            max_slots: std::env::var("FINEDESK_RELAY_MAX_SLOTS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(10_000),
            get_rpm: std::env::var("FINEDESK_RELAY_GET_RPM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(5),
            put_rpm: std::env::var("FINEDESK_RELAY_PUT_RPM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(10),
            trust_proxy: std::env::var("FINEDESK_TRUST_PROXY")
                .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                .unwrap_or(false),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IncomingEnvelope {
    v: u8,
    salt: String,
    nonce: String,
    ct: String,
    #[serde(default)]
    ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
struct StoredEnvelope {
    v: u8,
    salt: String,
    nonce: String,
    ct: String,
}

struct MailboxEntry {
    envelope: StoredEnvelope,
    expires_at: Instant,
}

struct RateWindow {
    count: u32,
    reset_at: Instant,
}

struct RelayState {
    slots: Mutex<HashMap<String, MailboxEntry>>,
    rate_limits: Mutex<HashMap<String, RateWindow>>,
    cfg: ServerConfig,
}

impl RelayState {
    fn new(cfg: ServerConfig) -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            rate_limits: Mutex::new(HashMap::new()),
            cfg,
        }
    }

    fn sweep_expired(&self) {
        let now = Instant::now();
        if let Ok(mut g) = self.slots.lock() {
            g.retain(|_, v| v.expires_at > now);
        }
        if let Ok(mut rl) = self.rate_limits.lock() {
            rl.retain(|_, v| v.reset_at > now);
        }
    }

    fn allow_rate(&self, client_ip: &str, action: &str, limit: u32) -> bool {
        let now = Instant::now();
        let key = format!("{action}:{client_ip}");
        let Ok(mut g) = self.rate_limits.lock() else {
            return false;
        };
        if g.len() > 20_000 {
            g.retain(|_, v| v.reset_at > now);
        }
        let entry = g.entry(key).or_insert(RateWindow {
            count: 0,
            reset_at: now + Duration::from_secs(60),
        });
        if now >= entry.reset_at {
            entry.count = 0;
            entry.reset_at = now + Duration::from_secs(60);
        }
        if entry.count >= limit {
            return false;
        }
        entry.count += 1;
        true
    }
}

fn is_valid_slot_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_envelope(env: &IncomingEnvelope) -> bool {
    env.v == 1
        && (16..=64).contains(&env.salt.len())
        && (12..=64).contains(&env.nonce.len())
        && (20..=3600).contains(&env.ct.len())
}

async fn write_response(stream: &mut TcpStream, status: &str, body: &str) {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Cache-Control: no-store, no-cache, must-revalidate\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, PUT, DELETE, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    if !body.is_empty() {
        let _ = stream.write_all(body.as_bytes()).await;
    }
}

async fn handle_connection(mut stream: TcpStream, peer: SocketAddr, state: Arc<RelayState>) {
    let mut raw = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await {
            Ok(Ok(0)) => return,
            Ok(Ok(n)) => {
                raw.extend_from_slice(&chunk[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if raw.len() > MAX_HEADER_BYTES {
                    write_response(&mut stream, "431 Request Header Fields Too Large", r#"{"error":"headers_too_large"}"#).await;
                    return;
                }
            }
            _ => return,
        }
    };

    let header_text = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = header_text.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("");
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut content_length: usize = 0;
    let mut forwarded_ip: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            } else if state.cfg.trust_proxy
                && (k.eq_ignore_ascii_case("x-real-ip") || k.eq_ignore_ascii_case("x-forwarded-for"))
            {
                if forwarded_ip.is_none() {
                    forwarded_ip = v
                        .split(',')
                        .next()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                }
            }
        }
    }

    if content_length > MAX_BODY_BYTES {
        write_response(&mut stream, "413 Payload Too Large", r#"{"error":"payload_too_large"}"#).await;
        return;
    }

    let mut body = raw[header_end..].to_vec();
    while body.len() < content_length {
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                body.extend_from_slice(&chunk[..n]);
                if body.len() > MAX_BODY_BYTES {
                    write_response(&mut stream, "413 Payload Too Large", r#"{"error":"payload_too_large"}"#).await;
                    return;
                }
            }
            _ => return,
        }
    }
    if body.len() > content_length && content_length > 0 {
        body.truncate(content_length);
    }

    if method == "OPTIONS" {
        write_response(&mut stream, "204 No Content", "").await;
        return;
    }

    if method == "GET" && path == "/v1/health" {
        write_response(
            &mut stream,
            "200 OK",
            r#"{"status":"ok","service":"finedesk-relay","version":1}"#,
        )
        .await;
        return;
    }

    let Some(slot_id) = path.strip_prefix("/v1/mailbox/") else {
        write_response(&mut stream, "404 Not Found", r#"{"error":"not_found"}"#).await;
        return;
    };

    if !is_valid_slot_id(slot_id) {
        write_response(&mut stream, "400 Bad Request", r#"{"error":"invalid_slot_id"}"#).await;
        return;
    }

    let client_ip = forwarded_ip.unwrap_or_else(|| peer.ip().to_string());

    match method {
        "PUT" => {
            if !state.allow_rate(&client_ip, "put", state.cfg.put_rpm) {
                write_response(&mut stream, "429 Too Many Requests", r#"{"error":"rate_limited"}"#).await;
                return;
            }
            let Ok(incoming) = serde_json::from_slice::<IncomingEnvelope>(&body) else {
                write_response(&mut stream, "400 Bad Request", r#"{"error":"invalid_json"}"#).await;
                return;
            };
            if !validate_envelope(&incoming) {
                write_response(&mut stream, "400 Bad Request", r#"{"error":"invalid_envelope"}"#).await;
                return;
            }
            let ttl = incoming
                .ttl_secs
                .unwrap_or(DEFAULT_TTL_SECS)
                .clamp(MIN_TTL_SECS, MAX_TTL_SECS);
            let now = Instant::now();
            let insert_res: Result<(), (&str, &str)> = {
                match state.slots.lock() {
                    Err(_) => Err(("500 Internal Server Error", r#"{"error":"lock_error"}"#)),
                    Ok(mut guard) => {
                        if let Some(existing) = guard.get(slot_id) {
                            if existing.expires_at > now {
                                Err(("409 Conflict", r#"{"error":"slot_exists"}"#))
                            } else {
                                guard.insert(
                                    slot_id.to_string(),
                                    MailboxEntry {
                                        envelope: StoredEnvelope {
                                            v: incoming.v,
                                            salt: incoming.salt,
                                            nonce: incoming.nonce,
                                            ct: incoming.ct,
                                        },
                                        expires_at: now + Duration::from_secs(ttl),
                                    },
                                );
                                Ok(())
                            }
                        } else {
                            if guard.len() >= state.cfg.max_slots {
                                guard.retain(|_, v| v.expires_at > now);
                            }
                            if guard.len() >= state.cfg.max_slots {
                                Err(("503 Service Unavailable", r#"{"error":"mailbox_full"}"#))
                            } else {
                                guard.insert(
                                    slot_id.to_string(),
                                    MailboxEntry {
                                        envelope: StoredEnvelope {
                                            v: incoming.v,
                                            salt: incoming.salt,
                                            nonce: incoming.nonce,
                                            ct: incoming.ct,
                                        },
                                        expires_at: now + Duration::from_secs(ttl),
                                    },
                                );
                                Ok(())
                            }
                        }
                    }
                }
            };
            if let Err((status, body)) = insert_res {
                write_response(&mut stream, status, body).await;
                return;
            }
            let resp = format!(r#"{{"ok":true,"expires_in":{ttl}}}"#);
            write_response(&mut stream, "201 Created", &resp).await;
        }
        "GET" => {
            if !state.allow_rate(&client_ip, "get", state.cfg.get_rpm) {
                write_response(&mut stream, "429 Too Many Requests", r#"{"error":"rate_limited"}"#).await;
                return;
            }
            let now = Instant::now();
            let taken = state
                .slots
                .lock()
                .ok()
                .and_then(|mut g| g.remove(slot_id));
            match taken {
                Some(entry) if entry.expires_at > now => {
                    let json = serde_json::to_string(&entry.envelope).unwrap_or_default();
                    write_response(&mut stream, "200 OK", &json).await;
                }
                _ => {
                    write_response(&mut stream, "404 Not Found", r#"{"error":"not_found_or_expired"}"#).await;
                }
            }
        }
        "DELETE" => {
            if let Ok(mut g) = state.slots.lock() {
                g.remove(slot_id);
            }
            write_response(&mut stream, "204 No Content", "").await;
        }
        _ => {
            write_response(&mut stream, "405 Method Not Allowed", r#"{"error":"method_not_allowed"}"#).await;
        }
    }
}

#[tokio::main]
async fn main() {
    let cfg = ServerConfig::from_env();
    let bind = cfg.bind.clone();
    let state = Arc::new(RelayState::new(cfg));

    // Background garbage collector every 30s (never logs any slot IDs or payloads)
    let gc_state = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            interval.tick().await;
            gc_state.sweep_expired();
        }
    });

    let listener = TcpListener::bind(&bind)
        .await
        .unwrap_or_else(|e| panic!("failed to bind {bind}: {e}"));
    println!("FineDesk Zero-Knowledge Blind Mailbox listening on http://{bind}");

    loop {
        tokio::select! {
            res = listener.accept() => {
                if let Ok((stream, peer)) = res {
                    let st = state.clone();
                    tokio::spawn(async move {
                        handle_connection(stream, peer, st).await;
                    });
                }
            }
            _ = tokio::signal::ctrl_c() => {
                println!("FineDesk Blind Mailbox shutting down cleanly.");
                break;
            }
        }
    }
}
