use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::engines::file_browser::{
    is_drive_root, validate_safe_existing_dir, validate_safe_local_path,
};
use crate::engines::pairing_bridge::{
    PAIRING_BRIDGE_PORT, PairingBridgeState, PasswordAuthKind,
};

struct TempFileGuard(Option<PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Unlimited P2P file/folder transfer size (bounded only by available disk space);
/// uses constant O(1) 256 KiB streaming buffers + ZIP64 for folders.
const STREAM_CHUNK_SIZE: usize = 256 * 1024;
const RECEIVER_IDLE_READ_TIMEOUT_SECS: u64 = 120;

/// Compute generous post-upload response/unpack timeout scaled to payload size so multi-GB
/// or multi-hundred-GB folders never falsely time out while the receiver flushes or unpacks.
fn post_upload_response_timeout_secs(total_bytes: u64, is_folder: bool) -> u64 {
    if is_folder {
        // Assume conservative 10 MiB/s worst-case disk unpack speed + 5 min base margin
        let extra = total_bytes / (10 * 1024 * 1024);
        300u64.saturating_add(extra)
    } else {
        // Assume conservative 50 MiB/s flush / antivirus scan speed + 60s base margin
        let extra = total_bytes / (50 * 1024 * 1024);
        60u64.saturating_add(extra)
    }
}

/// Validate the incoming `Content-Length` header for streaming upload (no artificial size cap).
fn parse_upload_content_length(headers: &HashMap<String, String>) -> Option<u64> {
    headers
        .get("content-length")
        .and_then(|v| v.trim().parse::<u64>().ok())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingFileReceived {
    pub file_name: String,
    pub saved_path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub sender_name: String,
    pub sender_ip: String,
    pub received_at: String,
    #[serde(default)]
    pub is_folder: bool,
    #[serde(default)]
    pub item_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileUploadResponse {
    pub status: String, // "ok" | "rejected" | "error"
    pub saved_path: Option<String>,
    pub file_name: Option<String>,
    pub size_bytes: u64,
    pub sha256: Option<String>,
    pub message: String,
    #[serde(default)]
    pub is_folder: bool,
    #[serde(default)]
    pub item_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferProgress {
    pub file_name: String,
    pub sent_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f64,
    pub stage: String, // "packing" | "hashing" | "uploading" | "verifying" | "done"
}

/// Default folder for received P2P files:
/// Prefers `D:\FineDesk-Received` when D: drive exists (avoiding C: drive clutter),
/// otherwise falls back to `%USERPROFILE%\Downloads\FineDesk-Received` or `<exe_dir>\finedesk-received`.
pub fn default_received_files_dir() -> PathBuf {
    let d_root = Path::new(r"D:\");
    if d_root.is_dir() {
        return d_root.join("FineDesk-Received");
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let dl = PathBuf::from(profile).join("Downloads");
        if dl.is_dir() {
            return dl.join("FineDesk-Received");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("finedesk-received")))
        .unwrap_or_else(|| PathBuf::from("finedesk-received"))
}

/// RFC 3986 percent-encoding for UTF-8 strings transported inside ASCII HTTP/1.1 headers.
pub fn percent_encode_utf8(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        let unreserved =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn percent_decode_utf8(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("无效的 URL 编码（不完整的转义序列）".into());
            }
            let hi = hex_nibble(bytes[i + 1])
                .ok_or_else(|| "无效的 URL 编码十六进制字符".to_string())?;
            let lo = hex_nibble(bytes[i + 2])
                .ok_or_else(|| "无效的 URL 编码十六进制字符".to_string())?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "文件名不是有效的 UTF-8 编码".into())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Strictly validate an incoming basename to block directory traversal, drive prefixes,
/// Windows reserved device names, and illegal filesystem characters.
pub fn sanitize_incoming_filename(raw_decoded: &str) -> Result<String, String> {
    let trimmed = raw_decoded.trim();
    if trimmed.is_empty() {
        return Err("文件名为空".into());
    }
    if trimmed.len() > 240 {
        return Err("文件名过长（超过 240 字节）".into());
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.contains(':')
    {
        return Err("非法文件名（禁止路径穿越或包含目录分隔符）".into());
    }
    if trimmed == "." || trimmed.ends_with('.') {
        return Err("非法文件名（不允许以点号结尾）".into());
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err("文件名包含 Windows 非法字符".into());
    }

    let stem_upper = Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem_upper.as_str()) {
        return Err("文件名不能使用 Windows 系统保留设备名".into());
    }

    Ok(trimmed.to_string())
}

/// Allocate a non-colliding destination path inside `dir`, never overwriting an existing file:
/// `report.pdf` -> `report (1).pdf` -> `report (2).pdf`.
pub fn allocate_unique_dest_path(dir: &Path, clean_name: &str) -> PathBuf {
    let direct = dir.join(clean_name);
    if !direct.exists() {
        return direct;
    }
    let path_obj = Path::new(clean_name);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(clean_name);
    let ext = path_obj.extension().and_then(|e| e.to_str());

    for n in 1..=9999u32 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let candidate = dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }

    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    dir.join(format!("{stamp}_{clean_name}"))
}

/// Pack a local folder into a zero-compression (`Stored`, ZIP64) temporary ZIP under `D:\FineDesk-Received\.staging\`
/// (falling back to OS temp dir) so LAN transfer runs at full disk/wire speed without CPU bottleneck.
/// Symlinks/junctions are skipped safely to avoid escaping the selected folder or infinite recursion.
pub fn pack_folder_to_temp_zip(folder_path: &Path) -> Result<(PathBuf, String, u64, u32), String> {
    pack_folder_to_temp_zip_with_progress(folder_path, |_, _| {})
}

/// Pack a local folder into a zero-compression (`Stored`, ZIP64) temporary ZIP with periodic progress callbacks.
pub fn pack_folder_to_temp_zip_with_progress<F>(
    folder_path: &Path,
    mut on_packed: F,
) -> Result<(PathBuf, String, u64, u32), String>
where
    F: FnMut(u64, f64),
{
    if !folder_path.is_dir() {
        return Err("所选路径不是有效文件夹".into());
    }
    let folder_name = folder_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "无法识别待发送文件夹名称（不支持直接发送整个磁盘根目录）".to_string())?
        .to_string();

    let staging_dir = default_received_files_dir().join(".finedesk-staging");
    let staging_dir = if std::fs::create_dir_all(&staging_dir).is_ok() {
        staging_dir
    } else {
        std::env::temp_dir()
    };

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_zip = staging_dir.join(format!("folder_{}_{}.zip", std::process::id(), nonce));

    let out_file = std::fs::File::create(&temp_zip)
        .map_err(|e| format!("创建文件夹临时打包文件失败: {e}"))?;
    let mut zip = zip::ZipWriter::new(out_file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(true);

    let mut stack: Vec<(PathBuf, String)> = vec![(folder_path.to_path_buf(), String::new())];
    let mut total_bytes: u64 = 0;
    let mut file_count: u32 = 0;
    let mut copy_buf = vec![0u8; STREAM_CHUNK_SIZE];
    let start = Instant::now();
    let mut last_emit = Instant::now();

    let res: Result<(), String> = (|| {
        while let Some((cur_dir, rel_prefix)) = stack.pop() {
            let entries = std::fs::read_dir(&cur_dir)
                .map_err(|e| format!("读取文件夹内容失败 ({}): {e}", cur_dir.display()))?;
            let mut has_children = false;

            for entry_res in entries {
                let entry = entry_res.map_err(|e| format!("遍历目录项失败: {e}"))?;
                let ft = entry
                    .file_type()
                    .map_err(|e| format!("读取文件类型失败: {e}"))?;
                if ft.is_symlink() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.is_empty() {
                    continue;
                }
                has_children = true;
                let rel_path = if rel_prefix.is_empty() {
                    name
                } else {
                    format!("{rel_prefix}/{name}")
                };

                if ft.is_dir() {
                    stack.push((entry.path(), rel_path));
                } else if ft.is_file() {
                    file_count = file_count.saturating_add(1);

                    zip.start_file(&rel_path, opts)
                        .map_err(|e| format!("写入打包条目失败 ({rel_path}): {e}"))?;
                    let mut src = std::fs::File::open(entry.path())
                        .map_err(|e| format!("打开子文件失败 ({rel_path}): {e}"))?;
                    loop {
                        let n = std::io::Read::read(&mut src, &mut copy_buf)
                            .map_err(|e| format!("读取子文件数据失败 ({rel_path}): {e}"))?;
                        if n == 0 {
                            break;
                        }
                        std::io::Write::write_all(&mut zip, &copy_buf[..n])
                            .map_err(|e| format!("打包子文件数据失败 ({rel_path}): {e}"))?;
                        total_bytes = total_bytes.saturating_add(n as u64);
                        if last_emit.elapsed() >= Duration::from_millis(120) {
                            let secs = start.elapsed().as_secs_f64().max(0.001);
                            let mbps = (total_bytes as f64 / (1024.0 * 1024.0)) / secs;
                            on_packed(total_bytes, (mbps * 10.0).round() / 10.0);
                            last_emit = Instant::now();
                        }
                    }
                }
            }

            if !has_children && !rel_prefix.is_empty() {
                zip.add_directory(format!("{rel_prefix}/"), opts)
                    .map_err(|e| format!("写入空目录失败 ({rel_prefix}): {e}"))?;
            }
        }
        zip.finish().map_err(|e| format!("封装文件夹数据失败: {e}"))?;
        let secs = start.elapsed().as_secs_f64().max(0.001);
        let mbps = (total_bytes as f64 / (1024.0 * 1024.0)) / secs;
        on_packed(total_bytes, (mbps * 10.0).round() / 10.0);
        Ok(())
    })();

    if let Err(err) = res {
        let _ = std::fs::remove_file(&temp_zip);
        return Err(err);
    }

    Ok((temp_zip, folder_name, total_bytes, file_count))
}

/// Safely extract a received folder ZIP/ZIP64 archive into `dest_dir`, blocking Zip-Slip path traversal,
/// drive prefixes, absolute paths, and Windows reserved filenames.
pub fn extract_folder_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<u32, String> {
    let file =
        std::fs::File::open(zip_path).map_err(|e| format!("打开已接收文件夹包失败: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("文件夹数据包格式校验失败: {e}"))?;

    let pre_existed = dest_dir.exists();
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("创建目标文件夹失败: {e}"))?;

    let mut extracted_files: u32 = 0;

    let res: Result<(), String> = (|| {
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("读取文件夹条目失败: {e}"))?;
            let Some(enclosed) = entry.enclosed_name() else {
                return Err("拦截到非法路径穿越条目".into());
            };
            let mut safe_rel = PathBuf::new();
            for comp in enclosed.components() {
                match comp {
                    std::path::Component::Normal(os) => {
                        let s = os.to_string_lossy();
                        let clean = sanitize_incoming_filename(&s)?;
                        safe_rel.push(clean);
                    }
                    _ => return Err("拦截到非法目录组件".into()),
                }
            }
            if safe_rel.as_os_str().is_empty() {
                continue;
            }
            let out_path = dest_dir.join(&safe_rel);
            if entry.is_dir() {
                std::fs::create_dir_all(&out_path)
                    .map_err(|e| format!("创建子目录失败: {e}"))?;
            } else {
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("创建父级目录失败: {e}"))?;
                }
                let mut out_file = std::fs::File::create(&out_path)
                    .map_err(|e| format!("写入子文件失败: {e}"))?;
                std::io::copy(&mut entry, &mut out_file)
                    .map_err(|e| format!("还原文件数据失败: {e}"))?;
                extracted_files = extracted_files.saturating_add(1);
            }
        }
        Ok(())
    })();

    if let Err(err) = res {
        if !pre_existed {
            let _ = std::fs::remove_dir_all(dest_dir);
        }
        return Err(err);
    }

    Ok(extracted_files)
}

/// Inspect a local file or folder recursively for UI preview before transfer (unlimited).
pub fn summarize_local_transfer_item(path: &Path) -> Result<(String, u64, bool, u32), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取路径信息: {e}"))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();
    if meta.is_file() {
        return Ok((name, meta.len(), false, 1));
    }
    if !meta.is_dir() {
        return Err("仅支持发送常规文件或文件夹".into());
    }
    let mut total_bytes: u64 = 0;
    let mut file_count: u32 = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file() {
                file_count = file_count.saturating_add(1);
                if let Ok(m) = entry.metadata() {
                    total_bytes = total_bytes.saturating_add(m.len());
                }
            }
        }
    }
    Ok((name, total_bytes, true, file_count))
}

async fn write_json_response(
    stream: &mut TcpStream,
    status_line: &str,
    resp: &FileUploadResponse,
) {
    let json = serde_json::to_string(resp).unwrap_or_default();
    let http = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    let _ = stream.write_all(http.as_bytes()).await;
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

/// Handle `POST /v1/file-upload` with streaming disk I/O and incremental SHA256 verification.
pub async fn handle_streaming_file_upload<G>(
    mut stream: TcpStream,
    leftover_body: &[u8],
    headers: &HashMap<String, String>,
    peer: SocketAddr,
    state: &PairingBridgeState,
    on_file_received: &G,
) where
    G: Fn(IncomingFileReceived) + Send + Sync,
{
    let err_resp = |status: &str, msg: String| FileUploadResponse {
        status: status.into(),
        saved_path: None,
        file_name: None,
        size_bytes: 0,
        sha256: None,
        message: msg,
        is_folder: false,
        item_count: 0,
    };

    // 1. Rate limit & password check before touching filesystem or draining payload
    if state.is_rate_limited(peer.ip()) {
        write_json_response(
            &mut stream,
            "429 Too Many Requests",
            &err_resp("rejected", "密码错误次数过多，请 1 分钟后再试".into()),
        )
        .await;
        return;
    }

    let provided_pwd = headers
        .get("x-finedesk-password")
        .map(|s| s.trim())
        .unwrap_or("");
    let auth = state.authenticate_password(provided_pwd, peer.ip());
    if matches!(auth, PasswordAuthKind::Invalid) {
        state.record_auth_failure(peer.ip());
        write_json_response(
            &mut stream,
            "403 Forbidden",
            &err_resp(
                "rejected",
                "连接密码不正确，请核对对方 FineDesk 底部的 6 位连接密码".into(),
            ),
        )
        .await;
        return;
    }
    state.clear_auth_failure(peer.ip());

    // Custom target directory uploads are strictly limited to Permanent trusted peers (never TempInvite).
    let custom_target_dir_hdr = headers
        .get("x-finedesk-target-dir")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if custom_target_dir_hdr.is_some() && !matches!(auth, PasswordAuthKind::Permanent) {
        write_json_response(
            &mut stream,
            "403 Forbidden",
            &err_resp(
                "rejected",
                "仅永久信任设备可上传到远端指定目录（临时协助邀请码无此权限）".into(),
            ),
        )
        .await;
        return;
    }
    let overwrite_existing = headers
        .get("x-finedesk-conflict")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("overwrite"))
        && matches!(auth, PasswordAuthKind::Permanent);
    let from_file_manager = headers
        .get("x-finedesk-source")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("file-manager"));

    // 2. Validate Content-Length (unlimited size), filename, and expected SHA256 header
    let content_len: u64 = match parse_upload_content_length(headers) {
        Some(n) => n,
        None => {
            write_json_response(
                &mut stream,
                "411 Length Required",
                &err_resp("error", "缺少有效的 Content-Length 请求头".into()),
            )
            .await;
            return;
        }
    };

    let raw_filename_hdr = headers
        .get("x-finedesk-filename")
        .map(String::as_str)
        .unwrap_or("");
    let decoded_name = match percent_decode_utf8(raw_filename_hdr) {
        Ok(s) => s,
        Err(e) => {
            write_json_response(
                &mut stream,
                "400 Bad Request",
                &err_resp("error", e),
            )
            .await;
            return;
        }
    };
    let clean_name = match sanitize_incoming_filename(&decoded_name) {
        Ok(s) => s,
        Err(e) => {
            write_json_response(
                &mut stream,
                "400 Bad Request",
                &err_resp("error", e),
            )
            .await;
            return;
        }
    };

    let expected_sha = headers
        .get("x-finedesk-sha256")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let Some(expected_sha) = expected_sha else {
        write_json_response(
            &mut stream,
            "400 Bad Request",
            &err_resp("error", "缺少有效的 X-FineDesk-Sha256 校验头".into()),
        )
        .await;
        return;
    };

    let sender_name = headers
        .get("x-finedesk-sender")
        .and_then(|s| percent_decode_utf8(s).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| peer.ip().to_string());

    // 3. Resolve & validate destination directory and temporary `.part` file BEFORE sending 100 Continue
    let receive_dir = if let Some(enc_dir) = custom_target_dir_hdr {
        let decoded_dir = match percent_decode_utf8(enc_dir) {
            Ok(d) => d,
            Err(e) => {
                write_json_response(&mut stream, "400 Bad Request", &err_resp("error", e)).await;
                return;
            }
        };
        match validate_safe_existing_dir(&decoded_dir) {
            Ok(pb) => pb,
            Err(e) => {
                write_json_response(&mut stream, "400 Bad Request", &err_resp("error", e)).await;
                return;
            }
        }
    } else {
        let default_dir = state.receive_dir();
        if let Err(e) = tokio::fs::create_dir_all(&default_dir).await {
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", format!("创建接收目录失败: {e}")),
            )
            .await;
            return;
        }
        default_dir
    };

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let part_path = receive_dir.join(format!(".finedesk.part.{nonce}"));
    let mut part_file = match File::create(&part_path).await {
        Ok(f) => f,
        Err(e) => {
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", format!("创建临时接收文件失败: {e}")),
            )
            .await;
            return;
        }
    };

    // If client requested `Expect: 100-continue`, acknowledge auth & metadata pass so streaming begins
    if headers
        .get("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        if stream
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .is_err()
            || stream.flush().await.is_err()
        {
            drop(part_file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return;
        }
    }

    // 4. Stream leftover bytes + socket bytes into `.part` file while hashing incrementally
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;

    let initial_take = (leftover_body.len() as u64).min(content_len) as usize;
    if initial_take > 0 {
        let slice = &leftover_body[..initial_take];
        hasher.update(slice);
        if let Err(e) = part_file.write_all(slice).await {
            drop(part_file);
            let _ = tokio::fs::remove_file(&part_path).await;
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", format!("写入文件失败: {e}")),
            )
            .await;
            return;
        }
        received += initial_take as u64;
    }

    let mut chunk_buf = vec![0u8; STREAM_CHUNK_SIZE];
    while received < content_len {
        let to_read = (content_len - received).min(chunk_buf.len() as u64) as usize;
        let read_res = tokio::time::timeout(
            Duration::from_secs(RECEIVER_IDLE_READ_TIMEOUT_SECS),
            stream.read(&mut chunk_buf[..to_read]),
        )
        .await;

        let n = match read_res {
            Ok(Ok(0)) => {
                drop(part_file);
                let _ = tokio::fs::remove_file(&part_path).await;
                write_json_response(
                    &mut stream,
                    "400 Bad Request",
                    &err_resp("error", "文件传输意外中断（接收字节数不足）".into()),
                )
                .await;
                return;
            }
            Ok(Ok(n)) => n,
            Ok(Err(e)) => {
                drop(part_file);
                let _ = tokio::fs::remove_file(&part_path).await;
                write_json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    &err_resp("error", format!("网络读取失败: {e}")),
                )
                .await;
                return;
            }
            Err(_) => {
                drop(part_file);
                let _ = tokio::fs::remove_file(&part_path).await;
                write_json_response(
                    &mut stream,
                    "408 Request Timeout",
                    &err_resp("error", format!("接收文件超时（{RECEIVER_IDLE_READ_TIMEOUT_SECS} 秒无数据）")),
                )
                .await;
                return;
            }
        };

        hasher.update(&chunk_buf[..n]);
        if let Err(e) = part_file.write_all(&chunk_buf[..n]).await {
            drop(part_file);
            let _ = tokio::fs::remove_file(&part_path).await;
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", format!("写入磁盘失败: {e}")),
            )
            .await;
            return;
        }
        received += n as u64;
    }

    if let Err(e) = part_file.flush().await {
        drop(part_file);
        let _ = tokio::fs::remove_file(&part_path).await;
        write_json_response(
            &mut stream,
            "500 Internal Server Error",
            &err_resp("error", format!("落盘刷新失败: {e}")),
        )
        .await;
        return;
    }
    drop(part_file);

    // 5. Verify SHA256 strictly; delete `.part` on mismatch
    let actual_sha = hex::encode(hasher.finalize());
    if actual_sha != expected_sha {
        let _ = tokio::fs::remove_file(&part_path).await;
        write_json_response(
            &mut stream,
            "422 Unprocessable Entity",
            &err_resp(
                "error",
                "文件 SHA256 校验不匹配，已自动丢弃损坏临时文件".into(),
            ),
        )
        .await;
        return;
    }

    let is_folder = headers
        .get("x-finedesk-transfer-kind")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("folder"));

    // 6. Finalize: extract folder tree safely OR atomically move single file
    let (dest_path, item_count) = match finalize_received_payload(
        &receive_dir,
        &clean_name,
        &part_path,
        is_folder,
        overwrite_existing,
    )
    .await
    {
        Ok(pair) => pair,
        Err(e) => {
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", e),
            )
            .await;
            return;
        }
    };

    let final_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&clean_name)
        .to_string();
    let saved_path_str = dest_path.to_string_lossy().into_owned();

    if !from_file_manager {
        on_file_received(IncomingFileReceived {
            file_name: final_name.clone(),
            saved_path: saved_path_str.clone(),
            size_bytes: received,
            sha256: actual_sha.clone(),
            sender_name,
            sender_ip: peer.ip().to_string(),
            received_at: chrono::Local::now().format("%H:%M:%S").to_string(),
            is_folder,
            item_count,
        });
    }

    write_json_response(
        &mut stream,
        "200 OK",
        &FileUploadResponse {
            status: "ok".into(),
            saved_path: Some(saved_path_str),
            file_name: Some(final_name),
            size_bytes: received,
            sha256: Some(actual_sha),
            message: if is_folder {
                format!("文件夹已送达并原样还原（共 {item_count} 个文件，SHA256 校验通过）")
            } else {
                "文件传输完成且 SHA256 校验通过".into()
            },
            is_folder,
            item_count,
        },
    )
    .await;
}

/// Stream a local file or folder directly to a peer's FineDesk bridge (`http://<host_ip>:47995/v1/file-upload`)
/// with O(1) memory footprint, SHA256 verification, and real-time MB/s progress callbacks.
pub async fn send_file_to_peer<F>(
    host_ip: &str,
    access_password: &str,
    local_file_path: &Path,
    sender_name: &str,
    on_progress: F,
) -> Result<FileUploadResponse, String>
where
    F: Fn(FileTransferProgress) + Send + Sync + 'static,
{
    send_file_to_peer_on_port_with_options(
        host_ip,
        PAIRING_BRIDGE_PORT,
        access_password,
        local_file_path,
        sender_name,
        None,
        false,
        false,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn send_file_to_peer_with_options<F>(
    host_ip: &str,
    access_password: &str,
    local_file_path: &Path,
    sender_name: &str,
    target_dir: Option<&str>,
    overwrite: bool,
    from_file_manager: bool,
    on_progress: F,
) -> Result<FileUploadResponse, String>
where
    F: Fn(FileTransferProgress) + Send + Sync + 'static,
{
    send_file_to_peer_on_port_with_options(
        host_ip,
        PAIRING_BRIDGE_PORT,
        access_password,
        local_file_path,
        sender_name,
        target_dir,
        overwrite,
        from_file_manager,
        on_progress,
    )
    .await
}

pub async fn send_file_to_peer_on_port<F>(
    host_ip: &str,
    port: u16,
    access_password: &str,
    local_path: &Path,
    sender_name: &str,
    on_progress: F,
) -> Result<FileUploadResponse, String>
where
    F: Fn(FileTransferProgress) + Send + Sync + 'static,
{
    send_file_to_peer_on_port_with_options(
        host_ip,
        port,
        access_password,
        local_path,
        sender_name,
        None,
        false,
        false,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn send_file_to_peer_on_port_with_options<F>(
    host_ip: &str,
    port: u16,
    access_password: &str,
    local_path: &Path,
    sender_name: &str,
    target_dir: Option<&str>,
    overwrite: bool,
    from_file_manager: bool,
    on_progress: F,
) -> Result<FileUploadResponse, String>
where
    F: Fn(FileTransferProgress) + Send + Sync + 'static,
{
    let on_progress = std::sync::Arc::new(on_progress);
    let meta = tokio::fs::metadata(local_path)
        .await
        .map_err(|e| format!("无法读取待发送路径: {e}"))?;

    let mut temp_archive_to_cleanup: Option<PathBuf> = None;
    let (source_file_path, display_name, is_folder) = if meta.is_dir() {
        let dir_label = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("文件夹")
            .to_string();
        on_progress(FileTransferProgress {
            file_name: dir_label.clone(),
            sent_bytes: 0,
            total_bytes: 0,
            speed_mbps: 0.0,
            stage: "packing".into(),
        });
        let path_owned = local_path.to_path_buf();
        let prog_pack = std::sync::Arc::clone(&on_progress);
        let dir_label_pack = dir_label;
        let (zip_path, folder_name, _raw_bytes, _count) = tokio::task::spawn_blocking(move || {
            pack_folder_to_temp_zip_with_progress(&path_owned, |packed_bytes, speed_mbps| {
                prog_pack(FileTransferProgress {
                    file_name: dir_label_pack.clone(),
                    sent_bytes: packed_bytes,
                    total_bytes: 0,
                    speed_mbps,
                    stage: "packing".into(),
                });
            })
        })
        .await
        .map_err(|e| format!("打包文件夹任务异常: {e}"))??;
        temp_archive_to_cleanup = Some(zip_path.clone());
        (zip_path, folder_name, true)
    } else if meta.is_file() {
        let name = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "无法识别待发送文件名".to_string())?
            .to_string();
        (local_path.to_path_buf(), name, false)
    } else {
        return Err("仅支持发送常规文件或文件夹".into());
    };

    let res = send_prepared_payload_on_port(
        host_ip,
        port,
        access_password,
        &source_file_path,
        &display_name,
        is_folder,
        sender_name,
        target_dir,
        overwrite,
        from_file_manager,
        &*on_progress,
    )
    .await;

    if let Some(tmp_zip) = temp_archive_to_cleanup {
        let _ = tokio::fs::remove_file(tmp_zip).await;
    }

    res
}

#[allow(clippy::too_many_arguments)]
async fn send_prepared_payload_on_port<F>(
    host_ip: &str,
    port: u16,
    access_password: &str,
    local_file_path: &Path,
    file_name: &str,
    is_folder: bool,
    sender_name: &str,
    target_dir: Option<&str>,
    overwrite: bool,
    from_file_manager: bool,
    on_progress: &F,
) -> Result<FileUploadResponse, String>
where
    F: Fn(FileTransferProgress) + Send + Sync,
{
    let meta = tokio::fs::metadata(local_file_path)
        .await
        .map_err(|e| format!("无法读取待发送文件: {e}"))?;
    let total_bytes = meta.len();
    let file_name = file_name.to_string();

    // Pass 1: Compute SHA256 incrementally with live progress callbacks for multi-GB files
    on_progress(FileTransferProgress {
        file_name: file_name.clone(),
        sent_bytes: 0,
        total_bytes,
        speed_mbps: 0.0,
        stage: "hashing".into(),
    });

    let mut hash_file = File::open(local_file_path)
        .await
        .map_err(|e| format!("打开文件计算校验码失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
    let hash_start = Instant::now();
    let mut hash_last_emit = Instant::now();
    let mut hashed_bytes: u64 = 0;
    loop {
        let n = hash_file
            .read(&mut buf)
            .await
            .map_err(|e| format!("读取文件失败: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        hashed_bytes += n as u64;
        if hash_last_emit.elapsed() >= Duration::from_millis(120) || hashed_bytes == total_bytes {
            let secs = hash_start.elapsed().as_secs_f64().max(0.001);
            let mbps = (hashed_bytes as f64 / (1024.0 * 1024.0)) / secs;
            on_progress(FileTransferProgress {
                file_name: file_name.clone(),
                sent_bytes: hashed_bytes,
                total_bytes,
                speed_mbps: (mbps * 10.0).round() / 10.0,
                stage: "hashing".into(),
            });
            hash_last_emit = Instant::now();
        }
    }
    drop(hash_file);
    let sha256_hex = hex::encode(hasher.finalize());

    // Pass 2: Connect TCP and stream HTTP/1.1 upload
    let clean_ip = host_ip.trim();
    let addr = format!("{clean_ip}:{port}");
    let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("连接对方传文件服务 {addr} 超时（请确认对方已打开 FineDesk 且放行端口 47995）"))?
        .map_err(|e| format!("无法连接对方传文件服务 {addr}（请确认对方已打开 FineDesk 且放行端口 47995）: {e}"))?;

    let enc_name = percent_encode_utf8(&file_name);
    let enc_sender = percent_encode_utf8(sender_name);
    let kind_hdr = if is_folder { "folder" } else { "file" };
    let mut extra_headers = String::new();
    if let Some(dir) = target_dir.map(str::trim).filter(|s| !s.is_empty()) {
        extra_headers.push_str(&format!(
            "X-FineDesk-Target-Dir: {}\r\n",
            percent_encode_utf8(dir)
        ));
    }
    if overwrite {
        extra_headers.push_str("X-FineDesk-Conflict: overwrite\r\n");
    }
    if from_file_manager {
        extra_headers.push_str("X-FineDesk-Source: file-manager\r\n");
    }
    let req_headers = format!(
        "POST /v1/file-upload HTTP/1.1\r\n\
         Host: {clean_ip}:{port}\r\n\
         Content-Type: application/octet-stream\r\n\
         Content-Length: {total_bytes}\r\n\
         Expect: 100-continue\r\n\
         X-FineDesk-Password: {}\r\n\
         X-FineDesk-Filename: {enc_name}\r\n\
         X-FineDesk-Transfer-Kind: {kind_hdr}\r\n\
         X-FineDesk-Sha256: {sha256_hex}\r\n\
         X-FineDesk-Sender: {enc_sender}\r\n\
         {extra_headers}\
         Connection: close\r\n\r\n",
        access_password.trim()
    );

    stream
        .write_all(req_headers.as_bytes())
        .await
        .map_err(|e| format!("发送请求头失败: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("刷新请求头失败: {e}"))?;

    // Wait for `100 Continue` handshake (or immediate 403/429/400 rejection without wasting bandwidth)
    let mut handshake_buf = Vec::with_capacity(1024);
    let mut hs_tmp = [0u8; 1024];
    let hs_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(6), stream.read(&mut hs_tmp))
            .await
            .map_err(|_| "等待对方鉴权握手超时".to_string())?
            .map_err(|e| format!("读取对方鉴权响应失败: {e}"))?;
        if n == 0 {
            return Err("对方提前关闭了连接（可能未允许当前局域网段访问）".into());
        }
        handshake_buf.extend_from_slice(&hs_tmp[..n]);
        if let Some(pos) = handshake_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if handshake_buf.len() > 16 * 1024 {
            return Err("对方返回的响应头过大".into());
        }
    };

    let hs_head = String::from_utf8_lossy(&handshake_buf[..hs_end]).into_owned();
    let is_100_continue = hs_head
        .lines()
        .next()
        .is_some_and(|l| l.contains(" 100 "));
    if !is_100_continue {
        // Server rejected early (403/429/400/413); read remaining JSON body and surface exact message
        let mut full_err = handshake_buf;
        let mut err_chunk = [0u8; 2048];
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match stream.read(&mut err_chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        full_err.extend_from_slice(&err_chunk[..n]);
                        if full_err.len() > 64 * 1024 {
                            break;
                        }
                    }
                }
            }
        })
        .await;
        let full_str = String::from_utf8_lossy(&full_err);
        let body = full_str.splitn(2, "\r\n\r\n").nth(1).unwrap_or("").trim();
        if let Ok(parsed) = serde_json::from_str::<FileUploadResponse>(body) {
            return Err(parsed.message);
        }
        return Err(format!(
            "对方拒绝接收文件: {}",
            hs_head.lines().next().unwrap_or("未知错误")
        ));
    }

    let mut send_file = File::open(local_file_path)
        .await
        .map_err(|e| format!("重新打开文件失败: {e}"))?;
    let start = Instant::now();
    let mut last_emit = Instant::now();
    let mut sent_bytes: u64 = 0;

    let mut send_error: Option<String> = None;
    loop {
        let n = send_file
            .read(&mut buf)
            .await
            .map_err(|e| format!("读取本地文件失败: {e}"))?;
        if n == 0 {
            break;
        }
        if let Err(e) = stream.write_all(&buf[..n]).await {
            // Peer may have rejected early (e.g. 403 wrong password) and closed the socket;
            // still try reading the HTTP error response below before returning a raw write error!
            send_error = Some(format!("发送文件数据中断: {e}"));
            break;
        }
        sent_bytes += n as u64;

        if last_emit.elapsed() >= Duration::from_millis(80) || sent_bytes == total_bytes {
            let secs = start.elapsed().as_secs_f64().max(0.001);
            let mbps = (sent_bytes as f64 / (1024.0 * 1024.0)) / secs;
            on_progress(FileTransferProgress {
                file_name: file_name.clone(),
                sent_bytes,
                total_bytes,
                speed_mbps: (mbps * 10.0).round() / 10.0,
                stage: "uploading".into(),
            });
            last_emit = Instant::now();
        }
    }

    if send_error.is_none() {
        let _ = stream.flush().await;
        on_progress(FileTransferProgress {
            file_name: file_name.clone(),
            sent_bytes,
            total_bytes,
            speed_mbps: {
                let secs = start.elapsed().as_secs_f64().max(0.001);
                (((sent_bytes as f64 / (1024.0 * 1024.0)) / secs) * 10.0).round() / 10.0
            },
            stage: "verifying".into(),
        });
    }

    // Read HTTP response (max 64 KB; timeout scales dynamically for large files/folders)
    let mut resp_bytes = Vec::new();
    let mut resp_chunk = [0u8; 4096];
    let resp_timeout_secs = post_upload_response_timeout_secs(total_bytes, is_folder);
    let read_all = tokio::time::timeout(Duration::from_secs(resp_timeout_secs), async {
        loop {
            match stream.read(&mut resp_chunk).await {
                Ok(0) => break,
                Ok(n) => {
                    resp_bytes.extend_from_slice(&resp_chunk[..n]);
                    if resp_bytes.len() > 64 * 1024 {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    })
    .await;

    if read_all.is_err() && resp_bytes.is_empty() {
        return Err(send_error.unwrap_or_else(|| "等待对方确认文件接收结果超时".into()));
    }

    let resp_str = String::from_utf8_lossy(&resp_bytes);
    let mut parts = resp_str.splitn(2, "\r\n\r\n");
    let head = parts.next().unwrap_or("");
    let body = parts.next().unwrap_or("").trim();

    if let Ok(parsed) = serde_json::from_str::<FileUploadResponse>(body) {
        let is_200 = head.lines().next().is_some_and(|l| l.contains(" 200 "));
        if is_200 && parsed.status == "ok" {
            on_progress(FileTransferProgress {
                file_name,
                sent_bytes: total_bytes,
                total_bytes,
                speed_mbps: {
                    let secs = start.elapsed().as_secs_f64().max(0.001);
                    (((total_bytes as f64 / (1024.0 * 1024.0)) / secs) * 10.0).round() / 10.0
                },
                stage: "done".into(),
            });
            return Ok(parsed);
        }
        return Err(parsed.message);
    }

    if let Some(err) = send_error {
        return Err(err);
    }
    Err(format!(
        "对方返回了无法识别的响应: {}",
        head.lines().next().unwrap_or("(空响应)")
    ))
}

async fn finalize_received_payload(
    target_dir: &Path,
    clean_name: &str,
    part_path: &Path,
    is_folder: bool,
    overwrite: bool,
) -> Result<(PathBuf, u32), String> {
    let dest_path = if overwrite {
        target_dir.join(clean_name)
    } else {
        allocate_unique_dest_path(target_dir, clean_name)
    };

    if is_folder {
        if overwrite && dest_path.is_file() {
            let _ = tokio::fs::remove_file(part_path).await;
            return Err(format!(
                "目标位置已存在同名文件「{clean_name}」，无法用文件夹覆盖"
            ));
        }
        let part_clone = part_path.to_path_buf();
        let dest_clone = dest_path.clone();
        let extract_res = tokio::task::spawn_blocking(move || {
            extract_folder_zip_safely(&part_clone, &dest_clone)
        })
        .await
        .map_err(|e| format!("解包文件夹任务异常: {e}"))
        .and_then(|r| r);
        let _ = tokio::fs::remove_file(part_path).await;
        let cnt = extract_res?;
        Ok((dest_path, cnt))
    } else {
        if overwrite {
            if dest_path.is_dir() {
                let _ = tokio::fs::remove_file(part_path).await;
                return Err(format!(
                    "目标位置已存在同名文件夹「{clean_name}」，无法用文件覆盖"
                ));
            }
            if dest_path.exists() {
                if let Err(e) = tokio::fs::remove_file(&dest_path).await {
                    let _ = tokio::fs::remove_file(part_path).await;
                    return Err(format!(
                        "覆盖同名文件「{clean_name}」失败（目标文件可能正在被占用）: {e}"
                    ));
                }
            }
        }
        if let Err(e) = tokio::fs::rename(part_path, &dest_path).await {
            let _ = tokio::fs::remove_file(part_path).await;
            return Err(format!("保存最终文件失败: {e}"));
        }
        Ok((dest_path, 1))
    }
}

/// Handle `POST /v1/file-download` (Remote -> Client streaming pull).
/// Strictly requires `PasswordAuthKind::Permanent` (TempInvite guests are ALWAYS rejected).
pub async fn handle_streaming_file_download(
    mut stream: TcpStream,
    headers: &HashMap<String, String>,
    peer: SocketAddr,
    state: &PairingBridgeState,
) {
    let err_resp = |status: &str, msg: String| FileUploadResponse {
        status: status.into(),
        saved_path: None,
        file_name: None,
        size_bytes: 0,
        sha256: None,
        message: msg,
        is_folder: false,
        item_count: 0,
    };

    // 1. Strict rate-limit + PERMANENT password check ONLY
    if state.is_rate_limited(peer.ip()) {
        write_json_response(
            &mut stream,
            "429 Too Many Requests",
            &err_resp("rejected", "密码错误次数过多，请 1 分钟后再试".into()),
        )
        .await;
        return;
    }

    let provided_pwd = headers
        .get("x-finedesk-password")
        .map(|s| s.trim())
        .unwrap_or("");
    match state.authenticate_password(provided_pwd, peer.ip()) {
        PasswordAuthKind::Permanent => {
            state.clear_auth_failure(peer.ip());
        }
        PasswordAuthKind::TempInvite(_) => {
            write_json_response(
                &mut stream,
                "403 Forbidden",
                &err_resp(
                    "rejected",
                    "仅永久信任设备可拉取远端文件（临时协助邀请码无此权限）".into(),
                ),
            )
            .await;
            return;
        }
        PasswordAuthKind::Invalid => {
            state.record_auth_failure(peer.ip());
            write_json_response(
                &mut stream,
                "403 Forbidden",
                &err_resp(
                    "rejected",
                    "连接密码不正确，请核对对方 FineDesk 底部的 6 位连接密码".into(),
                ),
            )
            .await;
            return;
        }
    }

    // 2. Decode & strictly validate remote source path
    let raw_path_hdr = headers
        .get("x-finedesk-remote-path")
        .map(String::as_str)
        .unwrap_or("");
    let decoded_path = match percent_decode_utf8(raw_path_hdr) {
        Ok(s) => s,
        Err(e) => {
            write_json_response(&mut stream, "400 Bad Request", &err_resp("error", e)).await;
            return;
        }
    };
    let remote_pb = match validate_safe_local_path(&decoded_path) {
        Ok(pb) => pb,
        Err(e) => {
            write_json_response(&mut stream, "400 Bad Request", &err_resp("error", e)).await;
            return;
        }
    };
    if is_drive_root(&remote_pb) {
        write_json_response(
            &mut stream,
            "400 Bad Request",
            &err_resp(
                "error",
                "不支持直接下载整个磁盘根目录，请进入目录选择具体文件或文件夹".into(),
            ),
        )
        .await;
        return;
    }

    let meta = match tokio::fs::metadata(&remote_pb).await {
        Ok(m) => m,
        Err(e) => {
            write_json_response(
                &mut stream,
                "404 Not Found",
                &err_resp("error", format!("远端路径不存在或无权限读取: {e}")),
            )
            .await;
            return;
        }
    };

    // 3. Prepare file or zero-compression ZIP64 folder archive (auto-cleaned on Drop)
    let mut _temp_guard = TempFileGuard(None);
    let (payload_path, display_name, is_folder, item_count) = if meta.is_dir() {
        let dir_owned = remote_pb.clone();
        let pack_res = tokio::task::spawn_blocking(move || pack_folder_to_temp_zip(&dir_owned))
            .await
            .map_err(|e| format!("远端打包文件夹任务异常: {e}"))
            .and_then(|r| r);
        match pack_res {
            Ok((zip_path, folder_name, _raw_bytes, count)) => {
                _temp_guard = TempFileGuard(Some(zip_path.clone()));
                (zip_path, folder_name, true, count)
            }
            Err(e) => {
                write_json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    &err_resp("error", e),
                )
                .await;
                return;
            }
        }
    } else if meta.is_file() {
        let Some(name) = remote_pb
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            write_json_response(
                &mut stream,
                "400 Bad Request",
                &err_resp("error", "无法识别远端文件名".into()),
            )
            .await;
            return;
        };
        (remote_pb, name, false, 1)
    } else {
        write_json_response(
            &mut stream,
            "400 Bad Request",
            &err_resp("error", "仅支持下载常规文件或文件夹".into()),
        )
        .await;
        return;
    };

    let payload_len = match tokio::fs::metadata(&payload_path).await {
        Ok(m) => m.len(),
        Err(e) => {
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", format!("读取待发送文件大小失败: {e}")),
            )
            .await;
            return;
        }
    };

    // 4. Compute SHA256 incrementally (O(1) RAM)
    let mut hash_file = match File::open(&payload_path).await {
        Ok(f) => f,
        Err(e) => {
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", format!("打开远端文件失败（可能被占用或无权限）: {e}")),
            )
            .await;
            return;
        }
    };
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
    loop {
        match hash_file.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) => {
                write_json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    &err_resp("error", format!("读取远端文件计算校验码失败: {e}")),
                )
                .await;
                return;
            }
        }
    }
    drop(hash_file);
    let sha256_hex = hex::encode(hasher.finalize());

    let mut send_file = match File::open(&payload_path).await {
        Ok(f) => f,
        Err(e) => {
            write_json_response(
                &mut stream,
                "500 Internal Server Error",
                &err_resp("error", format!("重新打开远端文件失败: {e}")),
            )
            .await;
            return;
        }
    };

    // 5. Send 200 OK headers + stream binary payload directly
    let enc_name = percent_encode_utf8(&display_name);
    let kind_hdr = if is_folder { "folder" } else { "file" };
    let resp_headers = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: application/octet-stream\r\n\
         Content-Length: {payload_len}\r\n\
         X-FineDesk-Filename: {enc_name}\r\n\
         X-FineDesk-Transfer-Kind: {kind_hdr}\r\n\
         X-FineDesk-Item-Count: {item_count}\r\n\
         X-FineDesk-Sha256: {sha256_hex}\r\n\
         Connection: close\r\n\r\n"
    );
    if stream.write_all(resp_headers.as_bytes()).await.is_err() {
        return;
    }

    let mut remaining = payload_len;
    while remaining > 0 {
        let to_read = remaining.min(buf.len() as u64) as usize;
        match send_file.read(&mut buf[..to_read]).await {
            Ok(0) => break,
            Ok(n) => {
                if stream.write_all(&buf[..n]).await.is_err() {
                    return;
                }
                remaining = remaining.saturating_sub(n as u64);
            }
            Err(_) => return,
        }
    }
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

/// Pull a remote file or folder directly into `local_target_dir` over `:47995/v1/file-download`
/// with O(1) RAM streaming, incremental SHA256 verification, and real-time MB/s progress.
pub async fn download_file_from_peer<F>(
    host_ip: &str,
    access_password: &str,
    remote_path: &str,
    local_target_dir: &Path,
    overwrite: bool,
    on_progress: F,
) -> Result<FileUploadResponse, String>
where
    F: Fn(FileTransferProgress) + Send + Sync + 'static,
{
    download_file_from_peer_on_port(
        host_ip,
        PAIRING_BRIDGE_PORT,
        access_password,
        remote_path,
        local_target_dir,
        overwrite,
        on_progress,
    )
    .await
}

pub async fn download_file_from_peer_on_port<F>(
    host_ip: &str,
    port: u16,
    access_password: &str,
    remote_path: &str,
    local_target_dir: &Path,
    overwrite: bool,
    on_progress: F,
) -> Result<FileUploadResponse, String>
where
    F: Fn(FileTransferProgress) + Send + Sync + 'static,
{
    let validated_local_dir = validate_safe_existing_dir(&local_target_dir.to_string_lossy())?;
    let remote_trim = remote_path.trim();
    if remote_trim.is_empty() {
        return Err("远端文件路径不能为空".into());
    }
    let fallback_name = Path::new(remote_trim)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("远端文件")
        .to_string();

    on_progress(FileTransferProgress {
        file_name: fallback_name.clone(),
        sent_bytes: 0,
        total_bytes: 0,
        speed_mbps: 0.0,
        stage: "remote_preparing".into(),
    });

    let clean_ip = host_ip.trim();
    let addr = format!("{clean_ip}:{port}");
    let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("连接对方文件服务 {addr} 超时（请确认对方已打开 FineDesk）"))?
        .map_err(|e| format!("无法连接对方文件服务 {addr}: {e}"))?;

    let enc_remote = percent_encode_utf8(remote_trim);
    let req = format!(
        "POST /v1/file-download HTTP/1.1\r\n\
         Host: {clean_ip}:{port}\r\n\
         Content-Length: 0\r\n\
         X-FineDesk-Password: {}\r\n\
         X-FineDesk-Remote-Path: {enc_remote}\r\n\
         Connection: close\r\n\r\n",
        access_password.trim()
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("发送拉取请求失败: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("刷新拉取请求失败: {e}"))?;

    // Wait generously for remote header response (large remote folders pack & hash before sending 200 OK)
    let mut raw_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(600), stream.read(&mut tmp))
            .await
            .map_err(|_| "等待远端准备文件超时".to_string())?
            .map_err(|e| format!("读取远端文件响应失败: {e}"))?;
        if n == 0 {
            return Err("对方提前关闭了文件下载连接".into());
        }
        raw_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = raw_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if raw_buf.len() > 16 * 1024 {
            return Err("远端返回的响应头过大".into());
        }
    };

    let head_str = String::from_utf8_lossy(&raw_buf[..header_end]).into_owned();
    let leftover = &raw_buf[header_end + 4..];
    let status_line = head_str.lines().next().unwrap_or("");
    let is_200 = status_line.contains(" 200 ");

    if !is_200 {
        let mut err_body = leftover.to_vec();
        let mut err_tmp = [0u8; 2048];
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match stream.read(&mut err_tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        err_body.extend_from_slice(&err_tmp[..n]);
                        if err_body.len() > 64 * 1024 {
                            break;
                        }
                    }
                }
            }
        })
        .await;
        let body_str = String::from_utf8_lossy(&err_body);
        if let Ok(parsed) = serde_json::from_str::<FileUploadResponse>(body_str.trim()) {
            return Err(parsed.message);
        }
        if status_line.contains(" 404 ") {
            return Err(
                "LEGACY_HOST_NO_FS_BROWSER: 对方电脑的 FineDesk 版本较旧，暂不支持拉取远端文件，请先更新对方电脑上的 FineDesk"
                    .into(),
            );
        }
        return Err(format!("远端拒绝下载文件: {status_line}"));
    }

    let mut resp_headers: HashMap<String, String> = HashMap::new();
    for line in head_str.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = parse_upload_content_length(&resp_headers)
        .ok_or_else(|| "远端响应缺少 Content-Length".to_string())?;
    let expected_sha = resp_headers
        .get("x-finedesk-sha256")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| "远端响应缺少有效的 SHA256 校验头".to_string())?;
    let decoded_name = resp_headers
        .get("x-finedesk-filename")
        .and_then(|s| percent_decode_utf8(s).ok())
        .unwrap_or_else(|| fallback_name.clone());
    let clean_name = sanitize_incoming_filename(&decoded_name)?;
    let is_folder = resp_headers
        .get("x-finedesk-transfer-kind")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("folder"));

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let part_path = validated_local_dir.join(format!(".finedesk.dl.part.{nonce}"));
    let mut part_file = File::create(&part_path)
        .await
        .map_err(|e| format!("在本机目标目录创建临时文件失败: {e}"))?;

    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let start = Instant::now();
    let mut last_emit = Instant::now();

    let initial_take = (leftover.len() as u64).min(content_len) as usize;
    if initial_take > 0 {
        let slice = &leftover[..initial_take];
        hasher.update(slice);
        if let Err(e) = part_file.write_all(slice).await {
            drop(part_file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(format!("写入本机文件失败: {e}"));
        }
        received += initial_take as u64;
    }

    on_progress(FileTransferProgress {
        file_name: clean_name.clone(),
        sent_bytes: received,
        total_bytes: content_len,
        speed_mbps: 0.0,
        stage: "downloading".into(),
    });

    let mut chunk_buf = vec![0u8; STREAM_CHUNK_SIZE];
    while received < content_len {
        let to_read = (content_len - received).min(chunk_buf.len() as u64) as usize;
        let read_res = tokio::time::timeout(
            Duration::from_secs(RECEIVER_IDLE_READ_TIMEOUT_SECS),
            stream.read(&mut chunk_buf[..to_read]),
        )
        .await;
        let n = match read_res {
            Ok(Ok(0)) => {
                drop(part_file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err("远端下载意外中断（接收字节数不足）".into());
            }
            Ok(Ok(n)) => n,
            Ok(Err(e)) => {
                drop(part_file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(format!("下载网络读取失败: {e}"));
            }
            Err(_) => {
                drop(part_file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(format!(
                    "下载超时（{RECEIVER_IDLE_READ_TIMEOUT_SECS} 秒无数据）"
                ));
            }
        };

        hasher.update(&chunk_buf[..n]);
        if let Err(e) = part_file.write_all(&chunk_buf[..n]).await {
            drop(part_file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(format!("写入本机磁盘失败: {e}"));
        }
        received += n as u64;

        if last_emit.elapsed() >= Duration::from_millis(80) || received == content_len {
            let secs = start.elapsed().as_secs_f64().max(0.001);
            let mbps = (received as f64 / (1024.0 * 1024.0)) / secs;
            on_progress(FileTransferProgress {
                file_name: clean_name.clone(),
                sent_bytes: received,
                total_bytes: content_len,
                speed_mbps: (mbps * 10.0).round() / 10.0,
                stage: "downloading".into(),
            });
            last_emit = Instant::now();
        }
    }

    if let Err(e) = part_file.flush().await {
        drop(part_file);
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(format!("刷新本机文件失败: {e}"));
    }
    drop(part_file);

    on_progress(FileTransferProgress {
        file_name: clean_name.clone(),
        sent_bytes: received,
        total_bytes: content_len,
        speed_mbps: {
            let secs = start.elapsed().as_secs_f64().max(0.001);
            (((received as f64 / (1024.0 * 1024.0)) / secs) * 10.0).round() / 10.0
        },
        stage: "verifying".into(),
    });

    let actual_sha = hex::encode(hasher.finalize());
    if actual_sha != expected_sha {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err("下载文件 SHA256 校验不匹配，已自动丢弃损坏临时文件".into());
    }

    let (dest_path, item_count) = finalize_received_payload(
        &validated_local_dir,
        &clean_name,
        &part_path,
        is_folder,
        overwrite,
    )
    .await?;

    let final_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&clean_name)
        .to_string();
    let saved_path_str = dest_path.to_string_lossy().into_owned();

    on_progress(FileTransferProgress {
        file_name: final_name.clone(),
        sent_bytes: content_len,
        total_bytes: content_len,
        speed_mbps: {
            let secs = start.elapsed().as_secs_f64().max(0.001);
            (((content_len as f64 / (1024.0 * 1024.0)) / secs) * 10.0).round() / 10.0
        },
        stage: "done".into(),
    });

    Ok(FileUploadResponse {
        status: "ok".into(),
        saved_path: Some(saved_path_str),
        file_name: Some(final_name),
        size_bytes: received,
        sha256: Some(actual_sha),
        message: if is_folder {
            format!("远端文件夹已拉取并原样还原（共 {item_count} 个文件，SHA256 校验通过）")
        } else {
            "远端文件已拉取且 SHA256 校验通过".into()
        },
        is_folder,
        item_count,
    })
}

#[derive(Debug, Deserialize)]
struct BridgeJsonError {
    message: Option<String>,
}

async fn post_bridge_json_large(
    host_ip: &str,
    port: u16,
    endpoint: &str,
    body_json: &str,
    max_resp_bytes: usize,
) -> Result<(u16, String), String> {
    let clean_ip = host_ip.trim();
    let addr = format!("{clean_ip}:{port}");
    let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("连接对方电脑 {addr} 超时（请确认对方 FineDesk 正在运行）"))?
        .map_err(|e| format!("无法连接对方电脑 {addr}: {e}"))?;

    let req = format!(
        "POST {endpoint} HTTP/1.1\r\n\
         Host: {clean_ip}:{port}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body_json}",
        body_json.len()
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("发送请求失败: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("刷新请求失败: {e}"))?;

    let mut resp_bytes = Vec::with_capacity(16 * 1024);
    let mut chunk = [0u8; 8192];
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => {
                    resp_bytes.extend_from_slice(&chunk[..n]);
                    if resp_bytes.len() > max_resp_bytes {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    })
    .await
    .map_err(|_| "读取对方目录响应超时".to_string())?;

    let resp_str = String::from_utf8_lossy(&resp_bytes);
    let mut parts = resp_str.splitn(2, "\r\n\r\n");
    let head = parts.next().unwrap_or("");
    let body = parts.next().unwrap_or("").trim().to_string();
    let status_code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    Ok((status_code, body))
}

/// Fetch a remote peer's directory listing via `POST /v1/fs-list` (Permanent password ONLY).
pub async fn fetch_remote_dir_list(
    host_ip: &str,
    access_password: &str,
    path: Option<String>,
    show_hidden: bool,
) -> Result<crate::engines::file_browser::FsListResponse, String> {
    fetch_remote_dir_list_on_port(
        host_ip,
        PAIRING_BRIDGE_PORT,
        access_password,
        path,
        show_hidden,
    )
    .await
}

pub async fn fetch_remote_dir_list_on_port(
    host_ip: &str,
    port: u16,
    access_password: &str,
    path: Option<String>,
    show_hidden: bool,
) -> Result<crate::engines::file_browser::FsListResponse, String> {
    let payload = crate::engines::file_browser::FsListRequest {
        access_password: access_password.trim().to_string(),
        path,
        show_hidden,
    };
    let json = serde_json::to_string(&payload).map_err(|e| format!("序列化目录请求失败: {e}"))?;
    let (status, body) =
        post_bridge_json_large(host_ip, port, "/v1/fs-list", &json, 16 * 1024 * 1024).await?;

    if status == 200 {
        return serde_json::from_str(&body)
            .map_err(|e| format!("解析远端目录列表失败: {e}"));
    }
    if status == 404 {
        return Err(
            "LEGACY_HOST_NO_FS_BROWSER: 对方电脑的 FineDesk 版本较旧，暂不支持浏览远端磁盘，请先更新对方软件后即可开启双向目录互传"
                .into(),
        );
    }
    if let Ok(err) = serde_json::from_str::<BridgeJsonError>(&body) {
        if let Some(msg) = err.message.filter(|m| !m.trim().is_empty()) {
            return Err(msg);
        }
    }
    Err(format!("获取远端目录失败（HTTP {status}）"))
}

/// Create a new folder on a remote peer via `POST /v1/fs-mkdir` (Permanent password ONLY).
pub async fn create_remote_dir(
    host_ip: &str,
    access_password: &str,
    parent_dir: &str,
    folder_name: &str,
) -> Result<crate::engines::file_browser::FsMkdirResponse, String> {
    create_remote_dir_on_port(
        host_ip,
        PAIRING_BRIDGE_PORT,
        access_password,
        parent_dir,
        folder_name,
    )
    .await
}

pub async fn create_remote_dir_on_port(
    host_ip: &str,
    port: u16,
    access_password: &str,
    parent_dir: &str,
    folder_name: &str,
) -> Result<crate::engines::file_browser::FsMkdirResponse, String> {
    let payload = crate::engines::file_browser::FsMkdirRequest {
        access_password: access_password.trim().to_string(),
        parent_dir: parent_dir.to_string(),
        folder_name: folder_name.to_string(),
    };
    let json = serde_json::to_string(&payload).map_err(|e| format!("序列化建目录请求失败: {e}"))?;
    let (status, body) =
        post_bridge_json_large(host_ip, port, "/v1/fs-mkdir", &json, 256 * 1024).await?;

    if status == 200 {
        return serde_json::from_str(&body)
            .map_err(|e| format!("解析远端创建目录结果失败: {e}"));
    }
    if status == 404 {
        return Err(
            "LEGACY_HOST_NO_FS_BROWSER: 对方电脑的 FineDesk 版本较旧，暂不支持远端新建文件夹"
                .into(),
        );
    }
    if let Ok(err) = serde_json::from_str::<BridgeJsonError>(&body) {
        if let Some(msg) = err.message.filter(|m| !m.trim().is_empty()) {
            return Err(msg);
        }
    }
    Err(format!("远端新建文件夹失败（HTTP {status}）"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_roundtrip_handles_chinese_and_spaces() {
        let original = "2026 季度财报 (最终版).pdf";
        let enc = percent_encode_utf8(original);
        assert!(enc.is_ascii());
        let dec = percent_decode_utf8(&enc).unwrap();
        assert_eq!(dec, original);
    }

    #[test]
    fn blocks_path_traversal_and_reserved_windows_names() {
        assert!(sanitize_incoming_filename("../../evil.exe").is_err());
        assert!(sanitize_incoming_filename(r"..\secret.txt").is_err());
        assert!(sanitize_incoming_filename("sub/file.txt").is_err());
        assert!(sanitize_incoming_filename("C:boot.ini").is_err());
        assert!(sanitize_incoming_filename("CON.txt").is_err());
        assert!(sanitize_incoming_filename("nul").is_err());
        assert!(sanitize_incoming_filename("bad?.zip").is_err());
        assert!(sanitize_incoming_filename("trailingdot.").is_err());

        assert_eq!(
            sanitize_incoming_filename("项目交付报告 v2.pdf").unwrap(),
            "项目交付报告 v2.pdf"
        );
    }

    #[test]
    fn deduplicates_existing_destination_without_overwrite() {
        let tmp = std::env::temp_dir().join(format!("finedesk_dedup_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let p0 = allocate_unique_dest_path(&tmp, "report.pdf");
        assert_eq!(p0.file_name().unwrap().to_str().unwrap(), "report.pdf");
        std::fs::write(&p0, b"first").unwrap();

        let p1 = allocate_unique_dest_path(&tmp, "report.pdf");
        assert_eq!(p1.file_name().unwrap().to_str().unwrap(), "report (1).pdf");
        std::fs::write(&p1, b"second").unwrap();

        let p2 = allocate_unique_dest_path(&tmp, "report.pdf");
        assert_eq!(p2.file_name().unwrap().to_str().unwrap(), "report (2).pdf");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn allows_multi_gigabyte_and_terabyte_content_length_without_cap() {
        let mut headers = HashMap::new();
        let ten_gb: u64 = 10 * 1024 * 1024 * 1024;
        headers.insert("content-length".to_string(), ten_gb.to_string());
        assert_eq!(parse_upload_content_length(&headers), Some(ten_gb));

        let two_tb: u64 = 2 * 1024 * 1024 * 1024 * 1024;
        headers.insert("content-length".to_string(), two_tb.to_string());
        assert_eq!(parse_upload_content_length(&headers), Some(two_tb));

        headers.insert("content-length".to_string(), "not-a-number".to_string());
        assert_eq!(parse_upload_content_length(&headers), None);
    }

    #[test]
    fn response_timeout_scales_for_large_files_and_folders() {
        let ten_gb: u64 = 10 * 1024 * 1024 * 1024;
        assert!(post_upload_response_timeout_secs(1024, false) >= 60);
        assert!(post_upload_response_timeout_secs(1024, true) >= 300);
        assert!(post_upload_response_timeout_secs(ten_gb, true) >= 1200);
        assert!(post_upload_response_timeout_secs(ten_gb, false) >= 250);
    }

    #[test]
    fn folder_pack_and_extract_roundtrip_with_zip64_options() {
        let base = std::env::temp_dir().join(format!("finedesk_zip64_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("demo_dir");
        std::fs::create_dir_all(src.join("nested").join("empty_sub")).unwrap();
        std::fs::write(src.join("a.bin"), vec![0x5Au8; 300 * 1024]).unwrap();
        std::fs::write(src.join("nested").join("b.txt"), "无限传输测试").unwrap();

        let mut progress_seen = false;
        let (zip_path, folder_name, total_bytes, count) =
            pack_folder_to_temp_zip_with_progress(&src, |packed, _| {
                if packed > 0 {
                    progress_seen = true;
                }
            })
            .unwrap();
        assert_eq!(folder_name, "demo_dir");
        assert_eq!(count, 2);
        assert!(total_bytes > 300 * 1024);
        assert!(progress_seen);

        let dst = base.join("out_dir");
        let extracted = extract_folder_zip_safely(&zip_path, &dst).unwrap();
        assert_eq!(extracted, 2);
        assert_eq!(
            std::fs::read_to_string(dst.join("nested").join("b.txt")).unwrap(),
            "无限传输测试"
        );
        assert!(dst.join("nested").join("empty_sub").is_dir());

        let _ = std::fs::remove_file(&zip_path);
        let _ = std::fs::remove_dir_all(&base);
    }
}
