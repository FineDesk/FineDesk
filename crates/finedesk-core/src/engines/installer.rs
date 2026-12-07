use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

const EMBEDDED_LOCK_JSON: &str = include_str!("../../../../manifests/upstream-lock.json");

#[derive(Debug, Clone, Deserialize)]
pub struct UpstreamComponent {
    pub name: String,
    pub version: String,
    pub license: String,
    pub filename: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct UpstreamLockFile {
    components: std::collections::HashMap<String, UpstreamComponent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoonlightRuntimeStatus {
    pub ready: bool,
    pub runtime_dir: String,
    pub exe_path: Option<String>,
    pub portable_dat_present: bool,
    pub locked_version: String,
    pub locked_size_mb: f64,
    pub detected_local_archive: Option<String>,
}

pub fn load_upstream_component(component_key: &str) -> Result<UpstreamComponent, String> {
    let parsed: UpstreamLockFile =
        serde_json::from_str(EMBEDDED_LOCK_JSON).map_err(|e| format!("解析锁定清单失败: {e}"))?;
    parsed
        .components
        .get(component_key)
        .cloned()
        .ok_or_else(|| format!("锁定清单缺少 {component_key} 项"))
}

pub fn load_moonlight_component() -> Result<UpstreamComponent, String> {
    load_upstream_component("moonlight_portable_windows_x64")
}

pub fn load_sunshine_component() -> Result<UpstreamComponent, String> {
    load_upstream_component("sunshine_windows_amd64")
}

pub fn load_tailscale_component() -> Result<UpstreamComponent, String> {
    load_upstream_component("tailscale_windows_amd64")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostInstallerAvailability {
    pub sunshine_version: String,
    pub sunshine_size_mb: f64,
    pub sunshine_local_msi: Option<String>,
    pub tailscale_version: String,
    pub tailscale_size_mb: f64,
    pub tailscale_local_msi: Option<String>,
}

fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".finedesk-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn choose_runtime_root(
    exe_dir: &Path,
    exe_dir_writable: bool,
    local_app_data: Option<&Path>,
) -> PathBuf {
    let portable_marker = exe_dir.join(".portable");
    if portable_marker.is_file() || exe_dir_writable {
        return exe_dir.join("finedesk-runtime");
    }
    if let Some(local_base) = local_app_data {
        return local_base.join("FineDesk").join("finedesk-runtime");
    }
    exe_dir.join("finedesk-runtime")
}

/// Resolve a guaranteed-writable runtime root:
/// - Prefers `<exe_dir>/finedesk-runtime` when `<exe_dir>` is writable (portable / per-user installs).
/// - Automatically falls back to `%LOCALAPPDATA%/FineDesk/finedesk-runtime` when installed under a
///   read-only directory such as `C:\Program Files\FineDesk`.
pub fn resolve_writable_runtime_root() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from);
    let writable = is_dir_writable(&exe_dir);
    choose_runtime_root(&exe_dir, writable, local_app_data.as_deref())
}

/// Default runtime directory for Moonlight Portable (`<runtime_root>/moonlight`).
pub fn default_moonlight_runtime_dir() -> PathBuf {
    resolve_writable_runtime_root().join("moonlight")
}

pub fn default_downloads_cache_dir() -> PathBuf {
    resolve_writable_runtime_root().join("downloads")
}

/// Search safe, known local locations for a pre-downloaded official archive or MSI
/// so users with slow GitHub access can install offline in 1 second.
pub fn detect_existing_local_installer(filename: &str) -> Option<String> {
    let mut candidates = vec![default_downloads_cache_dir().join(filename)];
    if let Ok(custom_dir) = std::env::var("FINEDESK_INSTALLER_CACHE_DIR") {
        let trimmed = custom_dir.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed).join(filename));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("installers").join(filename));
            candidates.push(dir.join(filename));
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        candidates.push(PathBuf::from(profile).join("Downloads").join(filename));
    }

    candidates
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

pub fn inspect_host_installers() -> HostInstallerAvailability {
    let ss = load_sunshine_component().ok();
    let ts = load_tailscale_component().ok();

    let ss_file = ss
        .as_ref()
        .map(|c| c.filename.as_str())
        .unwrap_or("Sunshine-Windows-AMD64-installer.msi");
    let ts_file = ts
        .as_ref()
        .map(|c| c.filename.as_str())
        .unwrap_or("tailscale-setup-1.104.7-amd64.msi");

    HostInstallerAvailability {
        sunshine_version: ss
            .as_ref()
            .map(|c| c.version.clone())
            .unwrap_or_else(|| "v2026.914.233613".into()),
        sunshine_size_mb: ss
            .as_ref()
            .and_then(|c| c.size_bytes)
            .map(|b| (b as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0)
            .unwrap_or(32.1),
        sunshine_local_msi: detect_existing_local_installer(ss_file),
        tailscale_version: ts
            .as_ref()
            .map(|c| c.version.clone())
            .unwrap_or_else(|| "1.104.7".into()),
        tailscale_size_mb: ts
            .as_ref()
            .and_then(|c| c.size_bytes)
            .map(|b| (b as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0)
            .unwrap_or(37.0),
        tailscale_local_msi: detect_existing_local_installer(ts_file),
    }
}

fn detect_existing_moonlight_archive(filename: &str) -> Option<String> {
    detect_existing_local_installer(filename)
}

pub fn inspect_moonlight_runtime(runtime_dir: &Path) -> MoonlightRuntimeStatus {
    let comp = load_moonlight_component().ok();
    let locked_version = comp
        .as_ref()
        .map(|c| c.version.clone())
        .unwrap_or_else(|| "v6.2.0".into());
    let locked_size_mb = comp
        .as_ref()
        .and_then(|c| c.size_bytes)
        .map(|b| (b as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0)
        .unwrap_or(35.5);
    let filename = comp
        .as_ref()
        .map(|c| c.filename.as_str())
        .unwrap_or("MoonlightPortable-x64-6.2.0.zip");

    let exe = runtime_dir.join("Moonlight.exe");
    let portable = runtime_dir.join("portable.dat");
    let ready = exe.is_file();

    MoonlightRuntimeStatus {
        ready,
        runtime_dir: runtime_dir.to_string_lossy().into_owned(),
        exe_path: ready.then(|| exe.to_string_lossy().into_owned()),
        portable_dat_present: portable.is_file(),
        locked_version,
        locked_size_mb,
        detected_local_archive: detect_existing_moonlight_archive(filename),
    }
}

pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("打开文件校验失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("读取文件校验失败: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<String, String> {
    let actual = compute_file_sha256(path)?;
    if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
        return Err(format!(
            "SHA256 校验失败！文件可能不完整或被篡改。\n期望: {}\n实际: {}",
            expected_hex.trim(),
            actual
        ));
    }
    Ok(actual)
}

/// Safely extract a Moonlight Portable zip into `target_dir` with Zip-Slip path validation,
/// optional strict SHA256 verification, and automatic `portable.dat` creation.
pub fn extract_moonlight_zip(
    zip_path: &Path,
    target_dir: &Path,
    expected_sha256: Option<&str>,
) -> Result<PathBuf, String> {
    if !zip_path.is_file() {
        return Err(format!("未找到压缩包文件: {}", zip_path.display()));
    }

    if let Some(expected) = expected_sha256 {
        verify_file_sha256(zip_path, expected)?;
    }

    let file = File::open(zip_path).map_err(|e| format!("无法打开压缩包: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("压缩包格式无效或已损坏: {e}"))?;

    fs::create_dir_all(target_dir).map_err(|e| format!("创建运行时目录失败: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败: {e}"))?;
        let entry_name = entry
            .name()
            .map_err(|e| format!("读取压缩包条目路径失败: {e}"))?
            .into_owned();
        let rel_path = Path::new(&entry_name);

        // Reject Zip-Slip traversal or absolute paths
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!("拦截不安全的压缩包路径: {entry_name}"));
        }

        let out_path = target_dir.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("创建子目录失败: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {e}"))?;
            }
            let mut out_file =
                File::create(&out_path).map_err(|e| format!("写入解压文件失败: {e}"))?;
            io::copy(&mut entry, &mut out_file).map_err(|e| format!("解压内容写入失败: {e}"))?;
        }
    }

    // Ensure portable.dat exists right next to Moonlight.exe
    let exe_path = find_moonlight_exe(target_dir).ok_or_else(|| {
        "解压完成，但未在压缩包内找到 Moonlight.exe，请确认选择的是官方 MoonlightPortable Windows 压缩包。"
            .to_string()
    })?;

    if let Some(exe_dir) = exe_path.parent() {
        let marker = exe_dir.join("portable.dat");
        if !marker.exists() {
            let mut f = File::create(&marker).map_err(|e| format!("创建 portable.dat 失败: {e}"))?;
            let _ = f.write_all(b"");
        }
        // If zip extracted inside a nested subfolder, flatten or return actual exe dir
        return Ok(exe_dir.to_path_buf());
    }

    Ok(target_dir.to_path_buf())
}

fn find_moonlight_exe(root: &Path) -> Option<PathBuf> {
    let direct = root.join("Moonlight.exe");
    if direct.is_file() {
        return Some(direct);
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let nested = p.join("Moonlight.exe");
                if nested.is_file() {
                    return Some(nested);
                }
            }
        }
    }
    None
}

/// Stream-download official Moonlight Portable zip (automatically honoring Windows system proxy),
/// verify SHA256 against `upstream-lock.json`, and extract into `runtime_dir`.
pub async fn download_and_install_moonlight<F>(
    runtime_dir: &Path,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, Option<u64>, &'static str),
{
    let comp = load_moonlight_component()?;
    let cache_dir = runtime_dir
        .parent()
        .unwrap_or(runtime_dir)
        .join("downloads");
    fs::create_dir_all(&cache_dir).map_err(|e| format!("创建缓存目录失败: {e}"))?;

    let final_zip = cache_dir.join(&comp.filename);
    let part_zip = cache_dir.join(format!("{}.part", comp.filename));

    // Reuse cached zip if already present and passes SHA256
    if final_zip.is_file() {
        if let Some(expected) = comp.sha256.as_deref() {
            if verify_file_sha256(&final_zip, expected).is_ok() {
                on_progress(comp.size_bytes.unwrap_or(0), comp.size_bytes, "extracting");
                return extract_moonlight_zip(&final_zip, runtime_dir, Some(expected));
            }
        }
    }

    on_progress(0, comp.size_bytes, "downloading");

    let client = reqwest::Client::builder()
        .user_agent("FineDesk/0.1 (GPL-3.0)")
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| format!("初始化下载客户端失败: {e}"))?;

    let mut resp = client
        .get(&comp.url)
        .send()
        .await
        .map_err(|e| format!("连接官方下载源失败（可改用本地压缩包离线导入）: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("官方下载源返回异常 HTTP 状态码: {}", resp.status()));
    }

    let total = resp.content_length().or(comp.size_bytes);
    let mut out = tokio::fs::File::create(&part_zip)
        .await
        .map_err(|e| format!("创建临时下载文件失败: {e}"))?;

    let mut downloaded = 0u64;
    let mut last_reported = 0u64;
    while let Some(chunk) = tokio::time::timeout(
        std::time::Duration::from_secs(25),
        resp.chunk(),
    )
    .await
    .map_err(|_| {
        "下载画面引擎超时（25 秒无数据，国内直连 GitHub 可能较慢；建议使用完整离线安装包或离线导入）"
            .to_string()
    })?
    .map_err(|e| format!("下载中途断流: {e}"))?
    {
        out.write_all(&chunk)
            .await
            .map_err(|e| format!("写入下载缓存失败: {e}"))?;
        downloaded += chunk.len() as u64;
        if downloaded - last_reported >= 256 * 1024 || total.is_some_and(|t| downloaded >= t) {
            last_reported = downloaded;
            on_progress(downloaded, total, "downloading");
        }
    }
    out.flush()
        .await
        .map_err(|e| format!("刷新下载缓存失败: {e}"))?;
    drop(out);

    on_progress(downloaded, total, "verifying");
    if let Some(expected) = comp.sha256.as_deref() {
        if let Err(err) = verify_file_sha256(&part_zip, expected) {
            let _ = fs::remove_file(&part_zip);
            return Err(err);
        }
    }

    if final_zip.exists() {
        let _ = fs::remove_file(&final_zip);
    }
    fs::rename(&part_zip, &final_zip).map_err(|e| format!("移动校验后压缩包失败: {e}"))?;

    on_progress(downloaded, total, "extracting");
    extract_moonlight_zip(&final_zip, runtime_dir, comp.sha256.as_deref())
}

/// Ensure a locked upstream component file (e.g. Sunshine MSI or Tailscale MSI) is available locally
/// and passes strict SHA256 verification against `manifests/upstream-lock.json`.
/// Checks local known folders first for 0-second offline reuse before downloading from official URL.
pub async fn ensure_verified_component_file<F>(
    component_key: &str,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, Option<u64>, &'static str),
{
    let comp = load_upstream_component(component_key)?;
    let expected_sha = comp
        .sha256
        .as_deref()
        .ok_or_else(|| format!("组件 {} 缺少锁定 SHA256，已拒绝未经校验的安装", comp.name))?;

    // 1. Offline reuse if local file already exists and passes SHA256
    if let Some(existing_str) = detect_existing_local_installer(&comp.filename) {
        let existing_path = PathBuf::from(existing_str);
        on_progress(comp.size_bytes.unwrap_or(0), comp.size_bytes, "verifying");
        if verify_file_sha256(&existing_path, expected_sha).is_ok() {
            on_progress(comp.size_bytes.unwrap_or(1), comp.size_bytes, "ready");
            return Ok(existing_path);
        }
    }

    // 2. Online official stream download into finedesk-runtime/downloads/
    let cache_dir = default_downloads_cache_dir();
    fs::create_dir_all(&cache_dir).map_err(|e| format!("创建组件缓存目录失败: {e}"))?;
    let final_path = cache_dir.join(&comp.filename);
    let part_path = cache_dir.join(format!("{}.part", comp.filename));

    on_progress(0, comp.size_bytes, "downloading");
    let client = reqwest::Client::builder()
        .user_agent("FineDesk/0.1 (GPL-3.0)")
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| format!("初始化组件下载客户端失败: {e}"))?;

    let mut resp = client
        .get(&comp.url)
        .send()
        .await
        .map_err(|e| format!("连接 {} 官方下载源失败: {e}", comp.name))?;

    if !resp.status().is_success() {
        return Err(format!(
            "下载 {} 返回异常 HTTP 状态码: {}",
            comp.name,
            resp.status()
        ));
    }

    let total = resp.content_length().or(comp.size_bytes);
    let mut out = tokio::fs::File::create(&part_path)
        .await
        .map_err(|e| format!("创建组件临时文件失败: {e}"))?;

    let mut downloaded = 0u64;
    let mut last_reported = 0u64;
    while let Some(chunk) = tokio::time::timeout(
        std::time::Duration::from_secs(25),
        resp.chunk(),
    )
    .await
    .map_err(|_| {
        format!(
            "下载 {} 超时（25 秒无数据，建议使用完整离线安装包）",
            comp.name
        )
    })?
    .map_err(|e| format!("下载 {} 中途断流: {e}", comp.name))?
    {
        out.write_all(&chunk)
            .await
            .map_err(|e| format!("写入 {} 缓存失败: {e}", comp.name))?;
        downloaded += chunk.len() as u64;
        if downloaded - last_reported >= 256 * 1024 || total.is_some_and(|t| downloaded >= t) {
            last_reported = downloaded;
            on_progress(downloaded, total, "downloading");
        }
    }
    out.flush()
        .await
        .map_err(|e| format!("刷新 {} 缓存失败: {e}", comp.name))?;
    drop(out);

    on_progress(downloaded, total, "verifying");
    if let Err(err) = verify_file_sha256(&part_path, expected_sha) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| format!("保存校验后安装包失败: {e}"))?;
    on_progress(downloaded, total, "ready");
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    #[test]
    fn loads_all_three_locked_upstream_components() {
        let ml = load_moonlight_component().unwrap();
        assert_eq!(ml.version, "v6.2.0");
        assert_eq!(
            ml.sha256.as_deref(),
            Some("6f91d268b41ed5ca8066d9d7578dc403b8db190991ff48f00b1700465f8f7ebf")
        );

        let ss = load_sunshine_component().unwrap();
        assert_eq!(ss.version, "v2026.914.233613");
        assert_eq!(
            ss.sha256.as_deref(),
            Some("1d7fed8beecd5889dc7ff14cf9f42d6d38f37c3066c13c6c2a5f4e91847e0ccf")
        );

        let ts = load_tailscale_component().unwrap();
        assert_eq!(ts.version, "1.104.7");
        assert_eq!(
            ts.sha256.as_deref(),
            Some("676b5b32fdd1aeaee90d8e8f38e222635b216fbdfbf877bf01cb1d7cda330ec5")
        );
    }

    #[test]
    fn verifies_sha256_and_extracts_portable_zip() {
        let tmp = std::env::temp_dir().join(format!("finedesk_zip_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let zip_file = tmp.join("mock_moonlight.zip");
        {
            let f = File::create(&zip_file).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            zw.start_file("Moonlight.exe", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"mock-moonlight-binary").unwrap();
            zw.finish().unwrap();
        }

        let sha = compute_file_sha256(&zip_file).unwrap();
        // Tampered sha must fail
        assert!(verify_file_sha256(&zip_file, "00000000").is_err());

        let dest = tmp.join("runtime");
        let extracted_dir = extract_moonlight_zip(&zip_file, &dest, Some(&sha)).unwrap();
        assert!(extracted_dir.join("Moonlight.exe").is_file());
        assert!(extracted_dir.join("portable.dat").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn runtime_root_falls_back_to_localappdata_when_exe_dir_readonly() {
        let exe_dir = Path::new(r"C:\Program Files\FineDesk");
        let local_app = Path::new(r"C:\Users\Demo\AppData\Local");

        assert_eq!(
            choose_runtime_root(exe_dir, false, Some(local_app)),
            PathBuf::from(r"C:\Users\Demo\AppData\Local\FineDesk\finedesk-runtime")
        );
        assert_eq!(
            choose_runtime_root(Path::new(r"D:\FineDesk"), true, Some(local_app)),
            PathBuf::from(r"D:\FineDesk\finedesk-runtime")
        );
    }
}
