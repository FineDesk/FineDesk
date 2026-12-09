use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// Default GitHub repository (`owner/repo`) used for zero-telemetry release checks.
/// Can be overridden at compile time with `FINEDESK_GITHUB_REPO=owner/repo`.
pub const DEFAULT_GITHUB_REPO: &str = match option_env!("FINEDESK_GITHUB_REPO") {
    Some(v) if !v.is_empty() => v,
    _ => "FineDesk/FineDesk",
};

/// Default accelerated manifest URL (`https://finedesk.cc/latest.json`).
/// Can be overridden at compile time with `FINEDESK_UPDATE_MANIFEST_URL=...`
/// or at runtime via `FINEDESK_UPDATE_MANIFEST_URL` env var / `UpdateCheckConfig`.
pub const DEFAULT_UPDATE_MANIFEST_URL: &str = match option_env!("FINEDESK_UPDATE_MANIFEST_URL") {
    Some(v) if !v.is_empty() => v,
    _ => "https://finedesk.cc/latest.json",
};

pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Sentinel filename written into `$INSTDIR` during NSIS `POSTINSTALL` (`--install-service-silent`)
/// so the very first launch within 90 seconds of an upgrade pops open the visible main window
/// even if an older updater (`v0.2.1`) relaunched the new binary with `--minimized`.
pub const FRESH_INSTALL_MARKER_FILE: &str = ".last-install-ts";
/// Per-user consumed timestamp stored in `%APPDATA%\FineDesk\` so each install triggers once.
pub const FRESH_INSTALL_CONSUMED_FILE: &str = ".last-shown-install-ts";
pub const FRESH_INSTALL_AUTO_SHOW_WINDOW_SECS: u64 = 90;
/// Maximum idle duration (seconds) waiting for headers or the next streamed chunk before
/// abandoning a stalled mirror and failing over to the next candidate URL.
pub const DOWNLOAD_CHUNK_STALL_TIMEOUT_SECS: u64 = 15;

pub fn write_fresh_install_marker(install_dir: &Path) -> Result<u64, String> {
    let ts = unix_now_secs();
    let path = install_dir.join(FRESH_INSTALL_MARKER_FILE);
    fs::write(&path, format!("{ts}\n"))
        .map_err(|e| format!("写入安装完成时间戳标记失败: {e}"))?;
    Ok(ts)
}

pub fn remove_fresh_install_marker(install_dir: &Path) {
    let _ = fs::remove_file(install_dir.join(FRESH_INSTALL_MARKER_FILE));
}

pub fn consume_fresh_install_auto_show_at(
    install_dir: &Path,
    user_config_dir: &Path,
    now_unix_secs: u64,
) -> bool {
    let marker_path = install_dir.join(FRESH_INSTALL_MARKER_FILE);
    let Ok(raw_marker) = fs::read_to_string(&marker_path) else {
        return false;
    };
    let Ok(install_ts) = raw_marker.trim().parse::<u64>() else {
        return false;
    };

    let consumed_path = user_config_dir.join(FRESH_INSTALL_CONSUMED_FILE);
    let prev_consumed = fs::read_to_string(&consumed_path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    if prev_consumed == Some(install_ts) {
        return false;
    }

    if let Some(parent) = consumed_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&consumed_path, format!("{install_ts}\n"));

    now_unix_secs >= install_ts
        && now_unix_secs.saturating_sub(install_ts) <= FRESH_INSTALL_AUTO_SHOW_WINDOW_SECS
}

pub fn consume_fresh_install_auto_show(install_dir: &Path, user_config_dir: &Path) -> bool {
    consume_fresh_install_auto_show_at(install_dir, user_config_dir, unix_now_secs())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: Option<String>,
    pub published_at: Option<String>,
    /// One of: `"up_to_date"`, `"update_available"`, `"not_published_yet"`, `"offline"`.
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Deserialize)]
struct GitHubLatestRelease {
    tag_name: String,
    html_url: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStage {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Verifying,
    ReadyToInstall,
    Installing,
    Error,
}

impl Default for UpdateStage {
    fn default() -> Self {
        Self::Idle
    }
}

fn default_installer_kind() -> String {
    "nsis_exe".to_string()
}

fn default_silent_args() -> Vec<String> {
    vec!["/S".to_string()]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePackageSpec {
    pub installer_url: String,
    #[serde(default)]
    pub mirror_urls: Vec<String>,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
    /// `"nsis_exe"` | `"msi"` | `"portable_zip"`
    #[serde(default = "default_installer_kind")]
    pub installer_kind: String,
    #[serde(default = "default_silent_args")]
    pub silent_args: Vec<String>,
    #[serde(default)]
    pub file_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceleratedPlatformEntry {
    pub installer_url: String,
    #[serde(default)]
    pub mirror_urls: Vec<String>,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default = "default_installer_kind")]
    pub installer_kind: String,
    #[serde(default = "default_silent_args")]
    pub silent_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceleratedManifest {
    pub schema_version: u32,
    pub version: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub release_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub mandatory: bool,
    #[serde(default)]
    pub platforms: BTreeMap<String, AcceleratedPlatformEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckConfig {
    pub current_version: String,
    pub github_api_url: String,
    pub fallback_manifest_url: String,
    pub fallback_release_page_url: String,
    pub allow_loopback_http: bool,
    pub is_portable: bool,
    pub service_installed: bool,
    pub download_dir: PathBuf,
    pub staging_dir: Option<PathBuf>,
    pub request_timeout_secs: u64,
    pub download_timeout_secs: u64,
    pub platform_key: String,
}

impl Default for UpdateCheckConfig {
    fn default() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let is_portable = is_portable_install(&exe_dir);
        let fallback_manifest_url = std::env::var("FINEDESK_UPDATE_MANIFEST_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_UPDATE_MANIFEST_URL.to_string());
        let download_dir = crate::engines::installer::default_downloads_cache_dir().join("updates");
        let staging_dir = Some(exe_dir.join("finedesk-update-staging"));

        Self {
            current_version: CURRENT_APP_VERSION.to_string(),
            github_api_url: format!(
                "https://api.github.com/repos/{DEFAULT_GITHUB_REPO}/releases/latest"
            ),
            fallback_manifest_url,
            fallback_release_page_url: default_releases_page_url(),
            allow_loopback_http: false,
            is_portable,
            service_installed: probe_finedesk_service_installed(),
            download_dir,
            staging_dir,
            request_timeout_secs: 10,
            download_timeout_secs: 300,
            platform_key: "windows-x86_64".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStateSnapshot {
    pub stage: UpdateStage,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub mandatory: bool,
    /// `"github_release"` | `"accelerated_manifest"` | `None`
    pub source: Option<String>,
    pub release_url: String,
    pub release_notes: Option<String>,
    pub published_at: Option<String>,
    pub package: Option<UpdatePackageSpec>,
    pub is_portable: bool,
    pub requires_service_stop: bool,
    pub one_click_supported: bool,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub verified_installer_path: Option<String>,
    pub verified_sha256: Option<String>,
    pub detail: String,
    pub error: Option<String>,
    pub badge_visible: bool,
    pub popup_visible: bool,
    pub dismissed_version: Option<String>,
    pub checked_at_unix: Option<u64>,
}

impl UpdateStateSnapshot {
    pub fn idle(config: &UpdateCheckConfig, dismissed_version: Option<String>) -> Self {
        Self {
            stage: UpdateStage::Idle,
            current_version: config.current_version.clone(),
            latest_version: None,
            update_available: false,
            mandatory: false,
            source: None,
            release_url: config.fallback_release_page_url.clone(),
            release_notes: None,
            published_at: None,
            package: None,
            is_portable: config.is_portable,
            requires_service_stop: config.service_installed,
            one_click_supported: false,
            downloaded_bytes: 0,
            total_bytes: None,
            verified_installer_path: None,
            verified_sha256: None,
            detail: format!("当前版本 v{}", config.current_version),
            error: None,
            badge_visible: false,
            popup_visible: false,
            dismissed_version,
            checked_at_unix: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedDownload {
    pub installer_path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallerLaunchRequest {
    pub installer_path: PathBuf,
    pub expected_sha256: String,
    pub installer_kind: String,
    pub silent_args: Vec<String>,
    pub requires_service_stop: bool,
    pub is_portable: bool,
    pub staging_dir: Option<PathBuf>,
    pub release_url: String,
    pub current_pid: u32,
    pub relaunch_exe_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallExecutionMode {
    DirectSilentExit,
    ElevatedServiceUpdateExit,
    PortableStagedManualReplace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallExecutionOutcome {
    pub mode: InstallExecutionMode,
    pub should_exit_app: bool,
    pub staging_path: Option<String>,
    pub message: String,
}

pub trait InstallerLauncher: Send + Sync {
    fn launch_direct_installer(&self, req: &InstallerLaunchRequest) -> Result<(), String>;
    fn launch_elevated_service_installer(&self, req: &InstallerLaunchRequest) -> Result<(), String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemInstallerLauncher;

pub fn build_elevated_update_plan_json(
    req: &InstallerLaunchRequest,
    out_path: &Path,
    manage_service: bool,
) -> serde_json::Value {
    let silent_args = if req.silent_args.is_empty() {
        if req.installer_kind.eq_ignore_ascii_case("msi") {
            vec!["/qn".to_string(), "/norestart".to_string()]
        } else {
            vec!["/S".to_string()]
        }
    } else {
        req.silent_args.clone()
    };

    serde_json::json!({
        "sync_refresh_rate": false,
        "use_nvenc": false,
        "restart_sunshine_service": false,
        "enable_scoped_rdp_100_64": false,
        "enable_pairing_bridge_fw_100_64": false,
        "status_output_path": out_path.to_string_lossy().into_owned(),
        "elevated_update_install": {
            "installer_path": req.installer_path.to_string_lossy().into_owned(),
            "expected_sha256": req.expected_sha256,
            "silent_args": silent_args,
            "wait_for_pid": req.current_pid,
            "stop_service_before_install": manage_service,
            "start_service_after_install": manage_service,
            "relaunch_exe_path": req.relaunch_exe_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        }
    })
}

#[cfg(windows)]
fn launch_detached_update_plan(
    req: &InstallerLaunchRequest,
    manage_service: bool,
) -> Result<(), String> {
    if !req.installer_path.is_file() {
        return Err(format!("安装包不存在: {}", req.installer_path.display()));
    }
    let tmp = std::env::temp_dir();
    let stamp = unix_now_secs();
    let plan_path = tmp.join(format!(
        "finedesk_update_plan_{}_{}.json",
        req.current_pid, stamp
    ));
    let out_path = tmp.join(format!(
        "finedesk_update_out_{}_{}.json",
        req.current_pid, stamp
    ));

    let plan_json = build_elevated_update_plan_json(req, &out_path, manage_service);
    let serialized = serde_json::to_string_pretty(&plan_json)
        .map_err(|e| format!("序列化提权更新计划失败: {e}"))?;
    fs::write(&plan_path, serialized).map_err(|e| format!("写入提权更新计划失败: {e}"))?;

    if let Err(err) = crate::platform::windows::uac::launch_detached_self_elevated(&plan_path) {
        let _ = fs::remove_file(&plan_path);
        return Err(err);
    }
    Ok(())
}

impl InstallerLauncher for SystemInstallerLauncher {
    fn launch_direct_installer(&self, req: &InstallerLaunchRequest) -> Result<(), String> {
        #[cfg(windows)]
        {
            // Run through the detached `%TEMP%` elevated updater helper even when
            // `FineDeskService` is absent so we cleanly wait for the old GUI PID to exit,
            // run the silent installer without file-lock races, and automatically pop open
            // the updated FineDesk main window afterward.
            launch_detached_update_plan(req, false)
        }
        #[cfg(not(windows))]
        {
            let _ = req;
            Err("一键静默安装目前仅支持 Windows。".to_string())
        }
    }

    fn launch_elevated_service_installer(&self, req: &InstallerLaunchRequest) -> Result<(), String> {
        #[cfg(windows)]
        {
            launch_detached_update_plan(req, true)
        }
        #[cfg(not(windows))]
        {
            let _ = req;
            Err("提权服务更新目前仅支持 Windows。".to_string())
        }
    }
}

#[derive(Debug, Default)]
pub struct MockInstallerLauncher {
    pub direct_calls: Mutex<Vec<InstallerLaunchRequest>>,
    pub elevated_calls: Mutex<Vec<InstallerLaunchRequest>>,
    pub force_error: Mutex<Option<String>>,
}

impl MockInstallerLauncher {
    pub fn total_calls(&self) -> usize {
        self.direct_calls.lock().map(|g| g.len()).unwrap_or(0)
            + self.elevated_calls.lock().map(|g| g.len()).unwrap_or(0)
    }
}

impl InstallerLauncher for MockInstallerLauncher {
    fn launch_direct_installer(&self, req: &InstallerLaunchRequest) -> Result<(), String> {
        if let Some(err) = self.force_error.lock().ok().and_then(|g| g.clone()) {
            return Err(err);
        }
        self.direct_calls
            .lock()
            .map_err(|_| "mock lock poisoned".to_string())?
            .push(req.clone());
        Ok(())
    }

    fn launch_elevated_service_installer(&self, req: &InstallerLaunchRequest) -> Result<(), String> {
        if let Some(err) = self.force_error.lock().ok().and_then(|g| g.clone()) {
            return Err(err);
        }
        self.elevated_calls
            .lock()
            .map_err(|_| "mock lock poisoned".to_string())?
            .push(req.clone());
        Ok(())
    }
}

/// Validates that `s` is strictly 64 ASCII hexadecimal characters (SHA-256).
pub fn is_valid_sha256_hex(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Validates that `url` uses `https://`, or loopback `http://127.0.0.1` / `http://localhost` / `http://[::1]`
/// ONLY when `allow_loopback_http == true` (for deterministic loopback integration tests).
pub fn is_allowed_update_url(url: &str, allow_loopback_http: bool) -> bool {
    let trimmed = url.trim();
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let authority = rest.split('/').next().unwrap_or("");
        return !authority.is_empty() && !authority.contains(char::is_whitespace);
    }
    if allow_loopback_http {
        if let Some(rest) = trimmed.strip_prefix("http://") {
            let authority = rest.split('/').next().unwrap_or("");
            if authority.is_empty() || authority.contains('@') {
                return false;
            }
            if authority.eq_ignore_ascii_case("localhost")
                || authority
                    .to_ascii_lowercase()
                    .starts_with("localhost:")
            {
                return true;
            }
            if authority == "127.0.0.1" || authority.starts_with("127.0.0.1:") {
                return true;
            }
            if authority == "[::1]" || authority.starts_with("[::1]:") {
                return true;
            }
        }
    }
    false
}

/// Returns `true` when FineDesk is running in `.portable` marker mode.
pub fn is_portable_install(exe_dir: &Path) -> bool {
    exe_dir.join(".portable").is_file()
}

#[cfg(windows)]
pub fn probe_finedesk_service_installed() -> bool {
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS,
    };
    use windows::core::{PCWSTR, w};

    let scm = match unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) } {
        Ok(h) => h,
        Err(_) => return false,
    };
    let installed = match unsafe { OpenServiceW(scm, w!("FineDeskService"), SERVICE_QUERY_STATUS) } {
        Ok(svc) => {
            unsafe {
                let _ = CloseServiceHandle(svc);
            }
            true
        }
        Err(_) => false,
    };
    unsafe {
        let _ = CloseServiceHandle(scm);
    }
    installed
}

#[cfg(not(windows))]
pub fn probe_finedesk_service_installed() -> bool {
    false
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parse a semver string like `"v0.1.0"` or `"0.2.1-beta.1"` into `(major, minor, patch, is_prerelease)`.
fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let (core, is_pre) = match trimmed.split_once('-') {
        Some((c, _)) => (c, true),
        None => (trimmed, false),
    };
    let core = core.split_once('+').map(|(c, _)| c).unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch, is_pre))
}

fn compare_semver(a: &str, b: &str) -> Option<Ordering> {
    let (a_maj, a_min, a_pat, a_pre) = parse_semver_tuple(a)?;
    let (b_maj, b_min, b_pat, b_pre) = parse_semver_tuple(b)?;
    Some(match (a_maj, a_min, a_pat).cmp(&(b_maj, b_min, b_pat)) {
        Ordering::Equal => match (a_pre, b_pre) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            _ => Ordering::Equal,
        },
        other => other,
    })
}

/// Returns `true` strictly when `latest` represents a newer release than `current`.
pub fn is_newer_semver(current: &str, latest: &str) -> bool {
    let (Some((c_maj, c_min, c_pat, c_pre)), Some((l_maj, l_min, l_pat, l_pre))) =
        (parse_semver_tuple(current), parse_semver_tuple(latest))
    else {
        return false;
    };
    match (l_maj, l_min, l_pat).cmp(&(c_maj, c_min, c_pat)) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => c_pre && !l_pre,
    }
}

pub fn default_releases_page_url() -> String {
    format!("https://github.com/{DEFAULT_GITHUB_REPO}/releases")
}

fn build_http_client(
    current_version: &str,
    timeout_secs: u64,
    allow_loopback_http: bool,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .user_agent(format!("FineDesk/{current_version} (GPL-3.0)"))
        .connect_timeout(Duration::from_secs(timeout_secs.min(10).max(2)))
        .timeout(Duration::from_secs(timeout_secs.max(2)));
    if allow_loopback_http {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| format!("初始化更新检查客户端失败：{e}"))
}

fn truncate_release_notes(notes: Option<String>) -> Option<String> {
    notes.map(|b| {
        let trimmed = b.trim();
        if trimmed.chars().count() > 1200 {
            format!("{}…", trimmed.chars().take(1200).collect::<String>())
        } else {
            trimmed.to_string()
        }
    })
}

fn supports_one_click(is_portable: bool, package: Option<&UpdatePackageSpec>) -> bool {
    let Some(pkg) = package else {
        return false;
    };
    if !is_valid_sha256_hex(&pkg.sha256) {
        return false;
    }
    if is_portable {
        pkg.installer_kind.eq_ignore_ascii_case("portable_zip")
    } else {
        matches!(
            pkg.installer_kind.to_ascii_lowercase().as_str(),
            "nsis_exe" | "msi"
        )
    }
}

fn parse_sha256sums_for_file(body: &str, target_filename: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim();
        if !is_valid_sha256_hex(hash) {
            continue;
        }
        let file_part = rest.trim_start_matches('*').trim();
        let base_name = Path::new(file_part)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(file_part);
        if base_name.eq_ignore_ascii_case(target_filename) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn select_github_installer_asset(
    assets: &[GitHubReleaseAsset],
    is_portable: bool,
) -> Option<(&GitHubReleaseAsset, &'static str, Vec<String>)> {
    if is_portable {
        if let Some(zip_asset) = assets.iter().find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(".zip") && lower.contains("portable")
        }) {
            return Some((zip_asset, "portable_zip", Vec::new()));
        }
    }
    if let Some(nsis) = assets.iter().find(|a| {
        let lower = a.name.to_ascii_lowercase();
        lower.ends_with(".exe") && lower.contains("setup")
    }) {
        return Some((nsis, "nsis_exe", vec!["/S".to_string()]));
    }
    if let Some(msi) = assets.iter().find(|a| {
        let lower = a.name.to_ascii_lowercase();
        lower.ends_with(".msi")
    }) {
        return Some((msi, "msi", vec!["/qn".to_string(), "/norestart".to_string()]));
    }
    None
}

fn select_sha256sums_asset(assets: &[GitHubReleaseAsset]) -> Option<&GitHubReleaseAsset> {
    assets.iter().find(|a| {
        let lower = a.name.to_ascii_lowercase();
        lower == "sha256sums.txt" || lower == "sha256sums"
    })
}

async fn try_fetch_github_release(
    client: &reqwest::Client,
    config: &UpdateCheckConfig,
) -> Result<(String, String, Option<String>, Option<String>, Option<UpdatePackageSpec>), String> {
    let resp = client
        .get(&config.github_api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("GitHub Releases 请求失败：{e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub Releases 返回 HTTP {}", resp.status()));
    }

    let body_text = resp
        .text()
        .await
        .map_err(|e| format!("读取 GitHub Releases 响应失败：{e}"))?;

    let parsed: GitHubLatestRelease = serde_json::from_str(&body_text)
        .map_err(|e| format!("解析 GitHub Releases JSON 失败：{e}"))?;

    let clean_latest = parsed
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if parse_semver_tuple(&clean_latest).is_none() {
        return Err(format!("GitHub Releases tag_name 无效：{}", parsed.tag_name));
    }

    let release_url = parsed
        .html_url
        .filter(|u| is_allowed_update_url(u, config.allow_loopback_http))
        .unwrap_or_else(|| config.fallback_release_page_url.clone());
    let release_notes = truncate_release_notes(parsed.body);

    let mut package = None;
    if let Some((asset, kind, silent_args)) =
        select_github_installer_asset(&parsed.assets, config.is_portable)
    {
        if is_allowed_update_url(&asset.browser_download_url, config.allow_loopback_http) {
            if let Some(sums_asset) = select_sha256sums_asset(&parsed.assets) {
                if is_allowed_update_url(
                    &sums_asset.browser_download_url,
                    config.allow_loopback_http,
                ) {
                    if let Ok(sums_resp) = client.get(&sums_asset.browser_download_url).send().await
                    {
                        if sums_resp.status().is_success() {
                            if let Ok(sums_text) = sums_resp.text().await {
                                if let Some(sha) = parse_sha256sums_for_file(&sums_text, &asset.name)
                                {
                                    package = Some(UpdatePackageSpec {
                                        installer_url: asset.browser_download_url.clone(),
                                        mirror_urls: Vec::new(),
                                        sha256: sha,
                                        size_bytes: asset.size,
                                        installer_kind: kind.to_string(),
                                        silent_args,
                                        file_name: Some(asset.name.clone()),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok((
        clean_latest,
        release_url,
        release_notes,
        parsed.published_at,
        package,
    ))
}

async fn try_fetch_accelerated_manifest(
    client: &reqwest::Client,
    config: &UpdateCheckConfig,
) -> Result<
    (
        String,
        String,
        Option<String>,
        Option<String>,
        bool,
        Option<UpdatePackageSpec>,
    ),
    String,
> {
    if !is_allowed_update_url(&config.fallback_manifest_url, config.allow_loopback_http) {
        return Err("加速更新清单 URL 不受信任（必须为 HTTPS）".to_string());
    }

    let resp = client
        .get(&config.fallback_manifest_url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("拉取加速更新清单失败：{e}"))?;

    if !resp.status().is_success() {
        return Err(format!("加速更新清单返回 HTTP {}", resp.status()));
    }

    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取加速更新清单失败：{e}"))?;

    let manifest: AcceleratedManifest =
        serde_json::from_str(&body).map_err(|e| format!("解析加速更新清单 JSON 失败：{e}"))?;

    if manifest.schema_version != 1 {
        return Err(format!(
            "不支持的加速更新清单版本 schema_version={}",
            manifest.schema_version
        ));
    }

    let clean_version = manifest
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if parse_semver_tuple(&clean_version).is_none() {
        return Err(format!("加速更新清单版本号无效：{}", manifest.version));
    }

    let release_url = manifest
        .release_url
        .filter(|u| is_allowed_update_url(u, config.allow_loopback_http))
        .unwrap_or_else(|| config.fallback_release_page_url.clone());

    let package = manifest
        .platforms
        .get(&config.platform_key)
        .and_then(|entry| {
            if !is_allowed_update_url(&entry.installer_url, config.allow_loopback_http) {
                return None;
            }
            if !is_valid_sha256_hex(&entry.sha256) {
                return None;
            }
            let valid_mirrors = entry
                .mirror_urls
                .iter()
                .filter(|u| is_allowed_update_url(u, config.allow_loopback_http))
                .cloned()
                .collect();
            let file_name = filename_from_url(&entry.installer_url);
            Some(UpdatePackageSpec {
                installer_url: entry.installer_url.clone(),
                mirror_urls: valid_mirrors,
                sha256: entry.sha256.trim().to_ascii_lowercase(),
                size_bytes: entry.size_bytes,
                installer_kind: entry.installer_kind.clone(),
                silent_args: if entry.silent_args.is_empty()
                    && entry.installer_kind.eq_ignore_ascii_case("nsis_exe")
                {
                    default_silent_args()
                } else {
                    entry.silent_args.clone()
                },
                file_name,
            })
        });

    Ok((
        clean_version,
        release_url,
        truncate_release_notes(manifest.notes),
        manifest.published_at,
        manifest.mandatory,
        package,
    ))
}

fn filename_from_url(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let last = without_query.rsplit('/').next().unwrap_or("").trim();
    sanitize_file_name(last)
}

fn sanitize_file_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." || clean.contains("..") {
        None
    } else {
        Some(clean)
    }
}

fn build_available_snapshot(
    config: &UpdateCheckConfig,
    latest_version: String,
    source: &str,
    release_url: String,
    release_notes: Option<String>,
    published_at: Option<String>,
    mandatory: bool,
    package: Option<UpdatePackageSpec>,
    dismissed_version: Option<&str>,
    manual: bool,
) -> UpdateStateSnapshot {
    let one_click_supported = supports_one_click(config.is_portable, package.as_ref());
    let total_bytes = package.as_ref().and_then(|p| (p.size_bytes > 0).then_some(p.size_bytes));
    let is_dismissed_same = dismissed_version
        .map(|d| d.trim().trim_start_matches(['v', 'V']).eq_ignore_ascii_case(&latest_version))
        .unwrap_or(false);
    let popup_visible = manual || mandatory || !is_dismissed_same;
    let detail = if one_click_supported {
        format!(
            "发现新版本 v{latest_version}（当前 v{}），已通过 SHA-256 校验摘要验证，支持一键更新",
            config.current_version
        )
    } else if config.is_portable && package.is_some() {
        format!(
            "发现新版本 v{latest_version}（便携版模式已拦截自动覆写安装，请前往发布页下载便携包）"
        )
    } else {
        format!(
            "发现新版本 v{latest_version}（当前安装包缺少有效 SHA-256 校验摘要，已禁用一键安装，可前往发布页手动下载）"
        )
    };

    UpdateStateSnapshot {
        stage: UpdateStage::Available,
        current_version: config.current_version.clone(),
        latest_version: Some(latest_version),
        update_available: true,
        mandatory,
        source: Some(source.to_string()),
        release_url,
        release_notes,
        published_at,
        package,
        is_portable: config.is_portable,
        requires_service_stop: config.service_installed,
        one_click_supported,
        downloaded_bytes: 0,
        total_bytes,
        verified_installer_path: None,
        verified_sha256: None,
        detail,
        error: None,
        badge_visible: true,
        popup_visible,
        dismissed_version: dismissed_version.map(str::to_string),
        checked_at_unix: Some(unix_now_secs()),
    }
}

fn merge_accelerated_package_urls(
    gh_pkg: &UpdatePackageSpec,
    m_pkg: &UpdatePackageSpec,
    allow_loopback_http: bool,
) -> Option<UpdatePackageSpec> {
    if !gh_pkg.sha256.eq_ignore_ascii_case(&m_pkg.sha256)
        || !gh_pkg
            .installer_kind
            .eq_ignore_ascii_case(&m_pkg.installer_kind)
    {
        return None;
    }

    let mut ordered = Vec::new();
    for cand in std::iter::once(&m_pkg.installer_url)
        .chain(m_pkg.mirror_urls.iter())
        .chain(std::iter::once(&gh_pkg.installer_url))
        .chain(gh_pkg.mirror_urls.iter())
    {
        let trimmed = cand.trim();
        if is_allowed_update_url(trimmed, allow_loopback_http)
            && !ordered.iter().any(|u: &String| u == trimmed)
        {
            ordered.push(trimmed.to_string());
        }
    }
    let primary_url = ordered.first()?.clone();
    let mirror_urls = ordered.into_iter().skip(1).collect();

    Some(UpdatePackageSpec {
        installer_url: primary_url,
        mirror_urls,
        sha256: gh_pkg.sha256.trim().to_ascii_lowercase(),
        size_bytes: if m_pkg.size_bytes > 0 {
            m_pkg.size_bytes
        } else {
            gh_pkg.size_bytes
        },
        installer_kind: gh_pkg.installer_kind.clone(),
        silent_args: if !m_pkg.silent_args.is_empty() {
            m_pkg.silent_args.clone()
        } else {
            gh_pkg.silent_args.clone()
        },
        file_name: gh_pkg.file_name.clone().or_else(|| m_pkg.file_name.clone()),
    })
}

fn build_up_to_date_snapshot(
    config: &UpdateCheckConfig,
    latest_version: String,
    source: &str,
    release_url: String,
    release_notes: Option<String>,
    published_at: Option<String>,
    dismissed_version: Option<&str>,
) -> UpdateStateSnapshot {
    UpdateStateSnapshot {
        stage: UpdateStage::UpToDate,
        current_version: config.current_version.clone(),
        latest_version: Some(latest_version),
        update_available: false,
        mandatory: false,
        source: Some(source.to_string()),
        release_url,
        release_notes,
        published_at,
        package: None,
        is_portable: config.is_portable,
        requires_service_stop: config.service_installed,
        one_click_supported: false,
        downloaded_bytes: 0,
        total_bytes: None,
        verified_installer_path: None,
        verified_sha256: None,
        detail: format!("当前已是最新版本 v{}", config.current_version),
        error: None,
        badge_visible: false,
        popup_visible: false,
        dismissed_version: dismissed_version.map(str::to_string),
        checked_at_unix: Some(unix_now_secs()),
    }
}

/// Check for updates by querying GitHub Releases and `finedesk.cc/latest.json` in parallel,
/// enforcing strict anti-downgrade & SHA-256 integrity guards (`SPEC.md` §4.1), and promoting
/// fast CDN download URLs (`dl.finedesk.cc`) ahead of GitHub direct links whenever both sources
/// agree on the exact same version and SHA-256 digest.
pub async fn check_update_with_fallback(
    config: &UpdateCheckConfig,
    dismissed_version: Option<&str>,
    manual: bool,
) -> UpdateStateSnapshot {
    let manifest_client = match build_http_client(
        &config.current_version,
        config.request_timeout_secs,
        config.allow_loopback_http,
    ) {
        Ok(c) => c,
        Err(e) => {
            return UpdateStateSnapshot {
                stage: UpdateStage::Error,
                error: Some(e.clone()),
                detail: e,
                checked_at_unix: Some(unix_now_secs()),
                ..UpdateStateSnapshot::idle(config, dismissed_version.map(str::to_string))
            };
        }
    };
    let gh_timeout_secs = config.request_timeout_secs.min(4).max(2);
    let gh_client = match build_http_client(
        &config.current_version,
        gh_timeout_secs,
        config.allow_loopback_http,
    ) {
        Ok(c) => c,
        Err(_) => manifest_client.clone(),
    };

    let (primary_res, manifest_res) = tokio::join!(
        try_fetch_github_release(&gh_client, config),
        try_fetch_accelerated_manifest(&manifest_client, config),
    );

    match (primary_res, manifest_res) {
        (
            Ok((v_primary, gh_url, gh_notes, gh_pub_at, gh_pkg)),
            Ok((v_manifest, m_url, m_notes, m_pub_at, m_mandatory, m_pkg)),
        ) => match compare_semver(&v_manifest, &v_primary) {
            Some(Ordering::Greater) => {
                if !is_newer_semver(&config.current_version, &v_manifest) {
                    return build_up_to_date_snapshot(
                        config,
                        v_manifest,
                        "accelerated_manifest",
                        m_url,
                        m_notes,
                        m_pub_at,
                        dismissed_version,
                    );
                }
                build_available_snapshot(
                    config,
                    v_manifest,
                    "accelerated_manifest",
                    m_url,
                    m_notes.or(gh_notes),
                    m_pub_at.or(gh_pub_at),
                    m_mandatory,
                    m_pkg,
                    dismissed_version,
                    manual,
                )
            }
            Some(Ordering::Equal) => {
                if !is_newer_semver(&config.current_version, &v_primary) {
                    return build_up_to_date_snapshot(
                        config,
                        v_primary,
                        "accelerated_manifest",
                        if m_url != config.fallback_release_page_url {
                            m_url
                        } else {
                            gh_url
                        },
                        m_notes.or(gh_notes),
                        m_pub_at.or(gh_pub_at),
                        dismissed_version,
                    );
                }
                let chosen_url = if m_url != config.fallback_release_page_url {
                    m_url
                } else {
                    gh_url
                };
                if let (Some(g_pkg), Some(acc_pkg)) = (&gh_pkg, &m_pkg) {
                    if let Some(merged) =
                        merge_accelerated_package_urls(g_pkg, acc_pkg, config.allow_loopback_http)
                    {
                        return build_available_snapshot(
                            config,
                            v_primary,
                            "accelerated_manifest",
                            chosen_url,
                            m_notes.or(gh_notes),
                            m_pub_at.or(gh_pub_at),
                            m_mandatory,
                            Some(merged),
                            dismissed_version,
                            manual,
                        );
                    }
                }
                if m_pkg.is_some() {
                    return build_available_snapshot(
                        config,
                        v_manifest,
                        "accelerated_manifest",
                        chosen_url,
                        m_notes.or(gh_notes),
                        m_pub_at.or(gh_pub_at),
                        m_mandatory,
                        m_pkg,
                        dismissed_version,
                        manual,
                    );
                }
                build_available_snapshot(
                    config,
                    v_primary,
                    "github_release",
                    chosen_url,
                    gh_notes,
                    gh_pub_at,
                    false,
                    gh_pkg,
                    dismissed_version,
                    manual,
                )
            }
            _ => {
                // Strict anti-downgrade: `v_primary > v_manifest`, never downgrade to manifest.
                if !is_newer_semver(&config.current_version, &v_primary) {
                    return build_up_to_date_snapshot(
                        config,
                        v_primary,
                        "github_release",
                        gh_url,
                        gh_notes,
                        gh_pub_at,
                        dismissed_version,
                    );
                }
                build_available_snapshot(
                    config,
                    v_primary,
                    "github_release",
                    gh_url,
                    gh_notes,
                    gh_pub_at,
                    false,
                    gh_pkg,
                    dismissed_version,
                    manual,
                )
            }
        },
        (Ok((v_primary, gh_url, gh_notes, gh_pub_at, gh_pkg)), Err(_)) => {
            if !is_newer_semver(&config.current_version, &v_primary) {
                return build_up_to_date_snapshot(
                    config,
                    v_primary,
                    "github_release",
                    gh_url,
                    gh_notes,
                    gh_pub_at,
                    dismissed_version,
                );
            }
            build_available_snapshot(
                config,
                v_primary,
                "github_release",
                gh_url,
                gh_notes,
                gh_pub_at,
                false,
                gh_pkg,
                dismissed_version,
                manual,
            )
        }
        (Err(_), Ok((v_manifest, m_url, m_notes, m_pub_at, m_mandatory, m_pkg))) => {
            if !is_newer_semver(&config.current_version, &v_manifest) {
                return build_up_to_date_snapshot(
                    config,
                    v_manifest,
                    "accelerated_manifest",
                    m_url,
                    m_notes,
                    m_pub_at,
                    dismissed_version,
                );
            }
            build_available_snapshot(
                config,
                v_manifest,
                "accelerated_manifest",
                m_url,
                m_notes,
                m_pub_at,
                m_mandatory,
                m_pkg,
                dismissed_version,
                manual,
            )
        }
        (Err(primary_err), Err(fallback_err)) => {
            let msg = format!(
                "检查更新失败（主源：{primary_err}；加速源：{fallback_err}）"
            );
            UpdateStateSnapshot {
                stage: UpdateStage::Error,
                error: Some(msg.clone()),
                detail: msg,
                checked_at_unix: Some(unix_now_secs()),
                ..UpdateStateSnapshot::idle(config, dismissed_version.map(str::to_string))
            }
        }
    }
}

pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("打开更新文件计算校验失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取更新文件计算校验失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<String, String> {
    if !is_valid_sha256_hex(expected_hex) {
        return Err("期望 SHA-256 摘要格式无效（必须为 64 位十六进制字符串）".to_string());
    }
    let actual = compute_file_sha256(path)?;
    if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
        return Err(format!(
            "安装包 SHA-256 校验失败！文件可能已损坏或被篡改。期望: {}，实际: {}",
            expected_hex.trim().to_ascii_lowercase(),
            actual
        ));
    }
    Ok(actual)
}

/// Download `package` into `<download_dir>/<filename>.part`, stream progress, fall back to
/// `mirror_urls` if the primary URL fails, and strictly verify SHA-256 before renaming `.part`
/// to the final path. On hash mismatch or invalid hash, immediately deletes `.part` (and any
/// stale final file) and returns `Err`.
pub async fn download_and_verify_update<F>(
    config: &UpdateCheckConfig,
    package: &UpdatePackageSpec,
    mut on_progress: F,
) -> Result<VerifiedDownload, String>
where
    F: FnMut(UpdateStage, u64, Option<u64>),
{
    if !is_valid_sha256_hex(&package.sha256) {
        return Err("安装包缺少有效的 64 位 SHA-256 校验摘要，已拒绝下载安装".to_string());
    }
    let expected_sha = package.sha256.trim().to_ascii_lowercase();

    let mut candidate_urls = Vec::new();
    if is_allowed_update_url(&package.installer_url, config.allow_loopback_http) {
        candidate_urls.push(package.installer_url.clone());
    }
    for m in &package.mirror_urls {
        if is_allowed_update_url(m, config.allow_loopback_http)
            && !candidate_urls.iter().any(|u| u == m)
        {
            candidate_urls.push(m.clone());
        }
    }
    if candidate_urls.is_empty() {
        return Err("没有受信任的 HTTPS 安装包下载地址".to_string());
    }

    fs::create_dir_all(&config.download_dir)
        .map_err(|e| format!("创建更新下载目录失败：{e}"))?;

    let file_name = package
        .file_name
        .as_deref()
        .and_then(sanitize_file_name)
        .or_else(|| filename_from_url(&candidate_urls[0]))
        .unwrap_or_else(|| {
            if package.installer_kind.eq_ignore_ascii_case("portable_zip") {
                "FineDesk-update-portable.zip".to_string()
            } else if package.installer_kind.eq_ignore_ascii_case("msi") {
                "FineDesk-update.msi".to_string()
            } else {
                "FineDesk-update-setup.exe".to_string()
            }
        });

    let final_path = config.download_dir.join(&file_name);
    let part_path = config.download_dir.join(format!("{file_name}.part"));
    let expected_total = (package.size_bytes > 0).then_some(package.size_bytes);

    // Reuse cached verified file ONLY if it passes SHA-256 check; otherwise delete tampered/stale cache.
    if final_path.is_file() {
        on_progress(
            UpdateStage::Verifying,
            expected_total.unwrap_or(0),
            expected_total,
        );
        if let Ok(actual) = verify_file_sha256(&final_path, &expected_sha) {
            let size_bytes = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
            return Ok(VerifiedDownload {
                installer_path: final_path,
                sha256: actual,
                size_bytes,
            });
        }
        let _ = fs::remove_file(&final_path);
    }

    let client = build_http_client(
        &config.current_version,
        config.download_timeout_secs,
        config.allow_loopback_http,
    )?;

    let mut last_download_err = String::new();
    let mut downloaded_bytes = 0u64;
    let mut total_bytes = expected_total;
    let mut download_succeeded = false;
    let chunk_stall_timeout = Duration::from_secs(
        DOWNLOAD_CHUNK_STALL_TIMEOUT_SECS.min(config.download_timeout_secs.max(2)),
    );

    for url in &candidate_urls {
        let _ = fs::remove_file(&part_path);
        on_progress(UpdateStage::Downloading, 0, total_bytes);

        let mut resp = match tokio::time::timeout(chunk_stall_timeout, client.get(url).send()).await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                last_download_err = format!("下载连接失败（{url}）：{e}");
                continue;
            }
            Err(_) => {
                last_download_err = format!(
                    "下载响应超时（{}s 无响应，已跳过 {url}）",
                    chunk_stall_timeout.as_secs()
                );
                continue;
            }
        };

        if !resp.status().is_success() {
            last_download_err = format!("下载源返回 HTTP {}（{url}）", resp.status());
            continue;
        }

        total_bytes = resp.content_length().or(expected_total);
        let mut out = match tokio::fs::File::create(&part_path).await {
            Ok(f) => f,
            Err(e) => {
                last_download_err = format!("创建临时下载文件失败：{e}");
                continue;
            }
        };

        downloaded_bytes = 0;
        let mut last_reported = 0u64;
        let mut stream_ok = true;

        loop {
            match tokio::time::timeout(chunk_stall_timeout, resp.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    if let Err(e) = out.write_all(&chunk).await {
                        last_download_err = format!("写入更新临时文件失败：{e}");
                        stream_ok = false;
                        break;
                    }
                    downloaded_bytes += chunk.len() as u64;
                    if downloaded_bytes - last_reported >= 128 * 1024
                        || total_bytes.is_some_and(|t| downloaded_bytes >= t)
                    {
                        last_reported = downloaded_bytes;
                        on_progress(UpdateStage::Downloading, downloaded_bytes, total_bytes);
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    last_download_err = format!("下载中途断流（{url}）：{e}");
                    stream_ok = false;
                    break;
                }
                Err(_) => {
                    last_download_err = format!(
                        "下载停滞超时（{}s 无数据，已跳过 {url}）",
                        chunk_stall_timeout.as_secs()
                    );
                    stream_ok = false;
                    break;
                }
            }
        }

        if stream_ok {
            if let Err(e) = out.flush().await {
                last_download_err = format!("刷新下载缓存失败：{e}");
                stream_ok = false;
            }
        }
        drop(out);

        if stream_ok {
            download_succeeded = true;
            break;
        } else {
            let _ = fs::remove_file(&part_path);
        }
    }

    if !download_succeeded {
        let _ = fs::remove_file(&part_path);
        return Err(if last_download_err.is_empty() {
            "下载更新安装包失败".to_string()
        } else {
            last_download_err
        });
    }

    on_progress(
        UpdateStage::Verifying,
        downloaded_bytes,
        total_bytes.or(Some(downloaded_bytes)),
    );

    let verified_sha = match verify_file_sha256(&part_path, &expected_sha) {
        Ok(sha) => sha,
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            let _ = fs::remove_file(&final_path);
            return Err(err);
        }
    };

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        format!("保存已校验安装包失败：{e}")
    })?;

    Ok(VerifiedDownload {
        installer_path: final_path,
        sha256: verified_sha,
        size_bytes: downloaded_bytes,
    })
}

fn extract_portable_zip_safe(zip_path: &Path, target_dir: &Path) -> Result<(), String> {
    if target_dir.exists() {
        let _ = fs::remove_dir_all(target_dir);
    }
    fs::create_dir_all(target_dir).map_err(|e| format!("创建便携版更新暂存目录失败：{e}"))?;

    let file = File::open(zip_path).map_err(|e| format!("打开便携更新包失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("便携更新包格式无效或已损坏：{e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取便携更新包条目失败：{e}"))?;
        let entry_name = entry
            .name()
            .map_err(|e| format!("读取便携更新包条目路径失败：{e}"))?
            .into_owned();
        let rel_path = Path::new(&entry_name);
        if entry_name.starts_with('/')
            || entry_name.starts_with('\\')
            || entry_name.contains('\0')
            || rel_path.is_absolute()
            || rel_path.components().any(|c| {
                matches!(
                    c,
                    Component::RootDir | Component::ParentDir | Component::Prefix(_)
                )
            })
        {
            return Err(format!("拦截不安全的压缩包路径：{entry_name}"));
        }

        let out_path = target_dir.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("创建便携更新子目录失败：{e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建便携更新父目录失败：{e}"))?;
            }
            let mut out_file = File::create(&out_path)
                .map_err(|e| format!("写入便携更新文件失败：{e}"))?;
            io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("解压便携更新文件失败：{e}"))?;
        }
    }
    Ok(())
}

/// Immediately re-verifies SHA-256 on disk before launching or extracting (TOCTOU guard),
/// enforces `.portable` safety (never runs NSIS `/S`), and routes `requires_service_stop`
/// installs through `InstallerLauncher::launch_elevated_service_installer`.
pub fn execute_verified_update_install(
    config: &UpdateCheckConfig,
    snapshot: &UpdateStateSnapshot,
    launcher: &dyn InstallerLauncher,
) -> Result<InstallExecutionOutcome, String> {
    let package = snapshot
        .package
        .as_ref()
        .ok_or_else(|| "当前更新缺少官方 SHA-256 校验包信息，已禁止自动安装".to_string())?;

    if !is_valid_sha256_hex(&package.sha256) {
        return Err("更新包 SHA-256 摘要无效，已禁止安装".to_string());
    }

    let installer_path_str = snapshot
        .verified_installer_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "尚未完成安装包下载与校验，无法启动安装".to_string())?;
    let installer_path = PathBuf::from(installer_path_str);
    if !installer_path.is_file() {
        return Err(format!(
            "已校验安装包不存在（可能已被清理或移动）：{}",
            installer_path.display()
        ));
    }

    // TOCTOU protection: strictly re-verify SHA-256 on disk immediately prior to launch/extract.
    let verified_sha = match verify_file_sha256(&installer_path, &package.sha256) {
        Ok(sha) => sha,
        Err(err) => {
            let _ = fs::remove_file(&installer_path);
            return Err(format!("安装前二次校验失败，已删除可疑文件并中止安装：{err}"));
        }
    };
    if let Some(prev_sha) = snapshot.verified_sha256.as_deref() {
        if !verified_sha.eq_ignore_ascii_case(prev_sha.trim()) {
            let _ = fs::remove_file(&installer_path);
            return Err("安装前 SHA-256 与下载校验记录不一致，已中止安装".to_string());
        }
    }

    let is_portable = config.is_portable || snapshot.is_portable;
    if is_portable {
        if package.installer_kind.eq_ignore_ascii_case("portable_zip") {
            let staging = config
                .staging_dir
                .clone()
                .unwrap_or_else(|| config.download_dir.join("finedesk-update-staging"));
            extract_portable_zip_safe(&installer_path, &staging)?;
            let staging_s = staging.to_string_lossy().into_owned();
            return Ok(InstallExecutionOutcome {
                mode: InstallExecutionMode::PortableStagedManualReplace,
                should_exit_app: false,
                staging_path: Some(staging_s.clone()),
                message: format!(
                    "便携版更新已通过 SHA-256 校验并解压至：{staging_s}。请关闭 FineDesk 后将新文件覆盖当前便携目录。"
                ),
            });
        }
        return Err(
            "检测到便携版标记（.portable），已阻止运行安装器（避免覆写系统目录）；请前往发布页下载便携压缩包替换。"
                .to_string(),
        );
    }

    let requires_service_stop = config.service_installed || snapshot.requires_service_stop;
    let relaunch_exe_path = std::env::current_exe().ok();
    let req = InstallerLaunchRequest {
        installer_path,
        expected_sha256: verified_sha,
        installer_kind: package.installer_kind.clone(),
        silent_args: package.silent_args.clone(),
        requires_service_stop,
        is_portable: false,
        staging_dir: config.staging_dir.clone(),
        release_url: snapshot.release_url.clone(),
        current_pid: std::process::id(),
        relaunch_exe_path,
    };

    if requires_service_stop {
        launcher.launch_elevated_service_installer(&req)?;
        Ok(InstallExecutionOutcome {
            mode: InstallExecutionMode::ElevatedServiceUpdateExit,
            should_exit_app: true,
            staging_path: None,
            message: "已启动管理员提权更新流程：将先停止 FineDeskService 服务、完成静默安装并自动重启服务与新版主窗口。".to_string(),
        })
    } else {
        launcher.launch_direct_installer(&req)?;
        Ok(InstallExecutionOutcome {
            mode: InstallExecutionMode::DirectSilentExit,
            should_exit_app: true,
            staging_path: None,
            message: "已启动已校验静默安装程序，FineDesk 即将退出，升级完成后将自动重新打开新版主窗口。".to_string(),
        })
    }
}

/// Thread-safe updater state container managed by Tauri `AppState`.
pub struct UpdaterManager {
    state: Mutex<UpdateStateSnapshot>,
    config: Mutex<UpdateCheckConfig>,
    op_lock: tokio::sync::Mutex<()>,
}

impl UpdaterManager {
    pub fn new(config: UpdateCheckConfig, dismissed_version: Option<String>) -> Self {
        let initial = UpdateStateSnapshot::idle(&config, dismissed_version);
        Self {
            state: Mutex::new(initial),
            config: Mutex::new(config),
            op_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn with_defaults(dismissed_version: Option<String>) -> Self {
        Self::new(UpdateCheckConfig::default(), dismissed_version)
    }

    pub fn snapshot(&self) -> UpdateStateSnapshot {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    pub fn config(&self) -> UpdateCheckConfig {
        self.config
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    pub fn set_config(&self, config: UpdateCheckConfig) {
        if let Ok(mut g) = self.config.lock() {
            *g = config.clone();
        }
        if let Ok(mut st) = self.state.lock() {
            st.is_portable = config.is_portable;
            st.requires_service_stop = config.service_installed;
            st.one_click_supported = supports_one_click(config.is_portable, st.package.as_ref());
        }
    }

    pub fn set_service_installed(&self, installed: bool) {
        if let Ok(mut g) = self.config.lock() {
            g.service_installed = installed;
        }
        if let Ok(mut st) = self.state.lock() {
            st.requires_service_stop = installed;
        }
    }

    pub fn dismiss_push(&self, version: Option<&str>) -> UpdateStateSnapshot {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dismissed = version
            .map(|v| v.trim().trim_start_matches(['v', 'V']).to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| st.latest_version.clone());
        if dismissed.is_some() {
            st.dismissed_version = dismissed;
        }
        st.popup_visible = false;
        st.badge_visible = st.update_available;
        st.clone()
    }

    pub fn open_popup(&self) -> UpdateStateSnapshot {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if st.update_available {
            st.popup_visible = true;
        }
        st.clone()
    }

    pub async fn check_for_update<F>(
        &self,
        manual: bool,
        mut on_state: F,
    ) -> UpdateStateSnapshot
    where
        F: FnMut(&UpdateStateSnapshot),
    {
        // Do not clobber an active download/verification/install, or an already-verified
        // `ReadyToInstall` update during a silent background (`!manual`) check.
        let current_snap = self.snapshot();
        if matches!(
            current_snap.stage,
            UpdateStage::Downloading | UpdateStage::Verifying | UpdateStage::Installing
        ) || (!manual && current_snap.stage == UpdateStage::ReadyToInstall)
        {
            return current_snap;
        }

        let _op = self.op_lock.lock().await;
        let current_after_lock = self.snapshot();
        if matches!(
            current_after_lock.stage,
            UpdateStage::Downloading | UpdateStage::Verifying | UpdateStage::Installing
        ) || (!manual && current_after_lock.stage == UpdateStage::ReadyToInstall)
        {
            return current_after_lock;
        }

        let cfg = self.config();
        let dismissed = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let dismissed = st.dismissed_version.clone();
            st.stage = UpdateStage::Checking;
            st.error = None;
            st.detail = "正在检查 FineDesk 新版本…".to_string();
            on_state(&st);
            dismissed
        };

        let mut next = check_update_with_fallback(&cfg, dismissed.as_deref(), manual).await;
        // If a manual re-check found the exact same version that was already verified on disk,
        // preserve `ReadyToInstall` and its verified installer path/hash.
        if current_after_lock.stage == UpdateStage::ReadyToInstall
            && next.stage == UpdateStage::Available
            && next.latest_version.is_some()
            && next.latest_version == current_after_lock.latest_version
        {
            if let (Some(path_str), Some(sha)) = (
                current_after_lock.verified_installer_path.as_deref(),
                current_after_lock.verified_sha256.as_deref(),
            ) {
                if verify_file_sha256(Path::new(path_str), sha).is_ok() {
                    next.stage = UpdateStage::ReadyToInstall;
                    next.downloaded_bytes = current_after_lock.downloaded_bytes;
                    next.total_bytes = current_after_lock.total_bytes;
                    next.verified_installer_path = Some(path_str.to_string());
                    next.verified_sha256 = Some(sha.to_string());
                    next.detail = current_after_lock.detail.clone();
                }
            }
        }
        if let Ok(mut st) = self.state.lock() {
            *st = next.clone();
        }
        on_state(&next);
        next
    }

    pub async fn download_update<F>(
        &self,
        mut on_state: F,
    ) -> Result<UpdateStateSnapshot, String>
    where
        F: FnMut(&UpdateStateSnapshot),
    {
        let _op = self.op_lock.lock().await;
        let cfg = self.config();
        let snap = self.snapshot();

        let package = snap
            .package
            .clone()
            .ok_or_else(|| "当前版本不包含可一键下载校验的安装包，请前往发布页下载".to_string())?;

        if !snap.one_click_supported && !cfg.is_portable {
            return Err("当前版本不支持一键自动下载更新，请前往发布页手动更新".to_string());
        }
        if cfg.is_portable && !package.installer_kind.eq_ignore_ascii_case("portable_zip") {
            return Err(
                "当前为便携版（.portable），已阻止下载 NSIS 安装器；请前往发布页下载便携包。"
                    .to_string(),
            );
        }

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.stage = UpdateStage::Downloading;
            st.downloaded_bytes = 0;
            st.total_bytes = (package.size_bytes > 0).then_some(package.size_bytes);
            st.verified_installer_path = None;
            st.verified_sha256 = None;
            st.error = None;
            st.detail = "正在下载已签名的官方安装包…".to_string();
            on_state(&st);
        }

        let state_ref = &self.state;
        let on_state_cell = Arc::new(Mutex::new(&mut on_state));
        let res = download_and_verify_update(&cfg, &package, |stage, downloaded, total| {
            if let Ok(mut st) = state_ref.lock() {
                st.stage = stage;
                st.downloaded_bytes = downloaded;
                st.total_bytes = total;
                st.detail = match stage {
                    UpdateStage::Downloading => "正在下载更新安装包…".to_string(),
                    UpdateStage::Verifying => "正在校验安装包 SHA-256 摘要…".to_string(),
                    _ => st.detail.clone(),
                };
                if let Ok(mut cb) = on_state_cell.lock() {
                    (cb)(&st);
                }
            }
        })
        .await;

        match res {
            Ok(verified) => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.stage = UpdateStage::ReadyToInstall;
                st.downloaded_bytes = verified.size_bytes;
                st.total_bytes = Some(verified.size_bytes);
                st.verified_installer_path =
                    Some(verified.installer_path.to_string_lossy().into_owned());
                st.verified_sha256 = Some(verified.sha256);
                st.error = None;
                st.detail = "安装包 SHA-256 校验通过，已就绪可立即安装升级".to_string();
                let final_snap = st.clone();
                drop(st);
                if let Ok(mut cb) = on_state_cell.lock() {
                    (cb)(&final_snap);
                }
                Ok(final_snap)
            }
            Err(err) => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.stage = UpdateStage::Error;
                st.verified_installer_path = None;
                st.verified_sha256 = None;
                st.error = Some(err.clone());
                st.detail = err.clone();
                let err_snap = st.clone();
                drop(st);
                if let Ok(mut cb) = on_state_cell.lock() {
                    (cb)(&err_snap);
                }
                Err(err)
            }
        }
    }

    pub async fn install_ready_update<F>(
        &self,
        launcher: &dyn InstallerLauncher,
        mut on_state: F,
    ) -> Result<InstallExecutionOutcome, String>
    where
        F: FnMut(&UpdateStateSnapshot),
    {
        let _op = self.op_lock.lock().await;
        let cfg = self.config();
        let snap = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.stage = UpdateStage::Installing;
            st.error = None;
            st.detail = "正在进行安装前 SHA-256 复检并启动安装程序…".to_string();
            on_state(&st);
            st.clone()
        };

        match execute_verified_update_install(&cfg, &snap, launcher) {
            Ok(outcome) => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if outcome.mode == InstallExecutionMode::PortableStagedManualReplace {
                    st.stage = UpdateStage::ReadyToInstall;
                } else {
                    st.stage = UpdateStage::Installing;
                }
                st.detail = outcome.message.clone();
                st.error = None;
                on_state(&st);
                Ok(outcome)
            }
            Err(err) => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.stage = UpdateStage::Error;
                st.verified_installer_path = None;
                st.verified_sha256 = None;
                st.error = Some(err.clone());
                st.detail = err.clone();
                on_state(&st);
                Err(err)
            }
        }
    }
}

/// Zero-telemetry check against GitHub's public `releases/latest` endpoint.
/// Never sends device IDs, IPs, or telemetry headers.
pub async fn check_github_latest_release() -> AppUpdateCheckResult {
    let current = CURRENT_APP_VERSION.to_string();
    let fallback_url = default_releases_page_url();
    let api_url = format!("https://api.github.com/repos/{DEFAULT_GITHUB_REPO}/releases/latest");

    let client = match reqwest::Client::builder()
        .user_agent(format!("FineDesk/{current} (GPL-3.0)"))
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: format!("初始化更新检查客户端失败：{e}"),
            };
        }
    };

    let resp = match client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: "无法连接 GitHub Releases（离线或网络受限），请稍后重试或访问官网 finedesk.cc。".into(),
            };
        }
    };

    if resp.status().as_u16() == 404 {
        return AppUpdateCheckResult {
            current_version: current.clone(),
            latest_version: None,
            update_available: false,
            release_url: fallback_url,
            release_notes: None,
            published_at: None,
            status: "not_published_yet".into(),
            detail: format!("当前运行 v{current}（仓库尚未发布更新的正式版本）"),
        };
    }

    if !resp.status().is_success() {
        return AppUpdateCheckResult {
            current_version: current,
            latest_version: None,
            update_available: false,
            release_url: fallback_url,
            release_notes: None,
            published_at: None,
            status: "offline".into(),
            detail: format!("GitHub 接口返回状态码 {}，请稍后再试。", resp.status()),
        };
    }

    let body_text = match resp.text().await {
        Ok(t) => t,
        Err(_) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: "读取发行版响应失败，请稍后重试。".into(),
            };
        }
    };

    let parsed = match serde_json::from_str::<GitHubLatestRelease>(&body_text) {
        Ok(p) => p,
        Err(_) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: "解析发行版信息失败，请稍后重试。".into(),
            };
        }
    };

    let clean_latest = parsed.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    let update_available = is_newer_semver(&current, &clean_latest);
    let release_url = parsed
        .html_url
        .filter(|u| u.starts_with("https://"))
        .unwrap_or(fallback_url);
    let release_notes = parsed.body.map(|b| {
        let trimmed = b.trim();
        if trimmed.chars().count() > 600 {
            format!("{}…", trimmed.chars().take(600).collect::<String>())
        } else {
            trimmed.to_string()
        }
    });

    AppUpdateCheckResult {
        current_version: current.clone(),
        latest_version: Some(clean_latest.clone()),
        update_available,
        release_url,
        release_notes,
        published_at: parsed.published_at,
        status: if update_available {
            "update_available".into()
        } else {
            "up_to_date".into()
        },
        detail: if update_available {
            format!("发现新版本 v{clean_latest}（当前 v{current}）")
        } else {
            format!("当前已是最新版本 v{current}")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use zip::write::SimpleFileOptions;

    type MockHandler = Arc<dyn Fn(&str) -> (u16, String, Vec<u8>) + Send + Sync>;

    async fn spawn_mock_http_server(handler: MockHandler) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://127.0.0.1:{}", addr.port());

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/");
                    let (status, content_type, body) = handler(path);
                    let reason = match status {
                        200 => "OK",
                        404 => "Not Found",
                        500 => "Internal Server Error",
                        503 => "Service Unavailable",
                        _ => "Status",
                    };
                    let header = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        (base_url, handle)
    }

    fn test_temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "finedesk_updater_{label}_{}_{}",
            std::process::id(),
            stamp
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha256_hex_bytes(data: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(data);
        hex::encode(h.finalize())
    }

    fn test_config(base_url: &str, download_dir: PathBuf) -> UpdateCheckConfig {
        UpdateCheckConfig {
            current_version: "0.1.0".to_string(),
            github_api_url: format!("{base_url}/releases/latest"),
            fallback_manifest_url: format!("{base_url}/latest.json"),
            fallback_release_page_url: "https://github.com/FineDesk/FineDesk/releases".to_string(),
            allow_loopback_http: true,
            is_portable: false,
            service_installed: false,
            download_dir,
            staging_dir: None,
            request_timeout_secs: 5,
            download_timeout_secs: 15,
            platform_key: "windows-x86_64".to_string(),
        }
    }

    #[test]
    fn compares_semver_versions_cleanly() {
        assert!(is_newer_semver("0.1.0", "v0.1.1"));
        assert!(is_newer_semver("0.1.0", "0.2.0"));
        assert!(is_newer_semver("0.2.0", "0.10.0"));
        assert!(is_newer_semver("0.1.0-beta.1", "0.1.0"));
        assert!(!is_newer_semver("0.1.0", "v0.1.0"));
        assert!(!is_newer_semver("0.2.0", "0.1.9"));
        assert!(!is_newer_semver("0.1.0", "0.1.0-rc.1"));
        assert!(!is_newer_semver("0.1.0", "not-a-version"));
    }

    #[test]
    fn validates_sha256_hex_and_allowed_update_urls() {
        assert!(is_valid_sha256_hex(
            "0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789abcdef"
        ));
        assert!(!is_valid_sha256_hex(""));
        assert!(!is_valid_sha256_hex("0123456789abcdef"));
        assert!(!is_valid_sha256_hex(
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"
        ));

        assert!(is_allowed_update_url("https://finedesk.cc/latest.json", false));
        assert!(!is_allowed_update_url("https://", false));
        assert!(!is_allowed_update_url("http://finedesk.cc/latest.json", false));
        assert!(!is_allowed_update_url("http://127.0.0.1:8080/latest.json", false));
        assert!(is_allowed_update_url("http://127.0.0.1:8080/latest.json", true));
        assert!(is_allowed_update_url("http://localhost:8080/latest.json", true));
        assert!(is_allowed_update_url("http://[::1]:8080/latest.json", true));
        assert!(!is_allowed_update_url("http://127.0.0.1.evil.com/latest.json", true));
        assert!(!is_allowed_update_url("http://localhost.evil.com/latest.json", true));
        assert!(!is_allowed_update_url("file:///C:/installer.exe", true));
    }

    #[test]
    fn embedded_website_latest_json_is_valid_schema_and_consistent_integrity_fields() {
        let raw = include_str!("../../../../website/latest.json");
        let manifest: AcceleratedManifest = serde_json::from_str(raw).unwrap();
        assert_eq!(manifest.schema_version, 1);
        assert_eq!(manifest.version, CURRENT_APP_VERSION);
        let win = manifest.platforms.get("windows-x86_64").unwrap();
        let is_empty_placeholder = win.sha256.is_empty() && win.size_bytes == 0;
        let is_populated_release = is_valid_sha256_hex(&win.sha256) && win.size_bytes > 0;
        assert!(
            is_empty_placeholder || is_populated_release,
            "website/latest.json must either be an empty placeholder or carry a valid 64-hex sha256 with size_bytes > 0"
        );
        assert_eq!(win.installer_kind, "nsis_exe");
        assert!(is_allowed_update_url(&win.installer_url, false));
    }

    #[tokio::test]
    async fn primary_unreachable_port_falls_back_to_accelerated_manifest() {
        let tmp = test_temp_dir("fallback_conn_refused");
        let payload = b"fallback-payload-after-refused";
        let expected_sha = sha256_hex_bytes(payload);

        // Bind and immediately drop a TcpListener to obtain a guaranteed closed loopback port.
        let closed_port = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };

        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_for_handler = base_holder.clone();
        let sha_clone = expected_sha.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = base_for_handler.lock().unwrap().clone();
            match path {
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": "0.2.0",
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base}/dl/FineDesk_0.2.0_x64-setup.exe"),
                                "sha256": sha_clone,
                                "size_bytes": payload.len(),
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                _ => (404, "text/plain".into(), b"not found".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let mut cfg = test_config(&base_url, tmp.clone());
        cfg.github_api_url = format!("http://127.0.0.1:{closed_port}/releases/latest");
        let snap = check_update_with_fallback(&cfg, None, false).await;

        assert_eq!(snap.stage, UpdateStage::Available);
        assert_eq!(snap.source.as_deref(), Some("accelerated_manifest"));
        assert!(snap.one_click_supported);
        assert_eq!(snap.package.unwrap().sha256, expected_sha);

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_portable_install_marker() {
        let dir = test_temp_dir("portable_marker");
        assert!(!is_portable_install(&dir));
        fs::write(dir.join(".portable"), "").unwrap();
        assert!(is_portable_install(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn primary_github_release_with_sha256sums_succeeds() {
        let tmp = test_temp_dir("gh_primary");
        let payload = b"mock-nsis-installer-v0.2.0";
        let expected_sha = sha256_hex_bytes(payload);

        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_for_handler = base_holder.clone();
        let sha_clone = expected_sha.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = base_for_handler.lock().unwrap().clone();
            match path {
                "/releases/latest" => {
                    let json = serde_json::json!({
                        "tag_name": "v0.2.0",
                        "html_url": "https://github.com/FineDesk/FineDesk/releases/tag/v0.2.0",
                        "body": "Release 0.2.0",
                        "published_at": "2026-12-07T10:00:00Z",
                        "assets": [
                            {
                                "name": "FineDesk_0.2.0_x64-setup.exe",
                                "browser_download_url": format!("{base}/dl/FineDesk_0.2.0_x64-setup.exe"),
                                "size": payload.len()
                            },
                            {
                                "name": "SHA256SUMS.txt",
                                "browser_download_url": format!("{base}/dl/SHA256SUMS.txt"),
                                "size": 120
                            }
                        ]
                    });
                    (200, "application/json".into(), json.to_string().into_bytes())
                }
                "/dl/SHA256SUMS.txt" => {
                    let body = format!("{sha_clone}  FineDesk_0.2.0_x64-setup.exe\n");
                    (200, "text/plain".into(), body.into_bytes())
                }
                _ => (404, "text/plain".into(), b"not found".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let cfg = test_config(&base_url, tmp.clone());
        let snap = check_update_with_fallback(&cfg, None, false).await;

        assert_eq!(snap.stage, UpdateStage::Available);
        assert_eq!(snap.latest_version.as_deref(), Some("0.2.0"));
        assert_eq!(snap.source.as_deref(), Some("github_release"));
        assert!(snap.one_click_supported);
        assert!(snap.badge_visible);
        assert!(snap.popup_visible);
        let pkg = snap.package.unwrap();
        assert_eq!(pkg.sha256, expected_sha);
        assert_eq!(pkg.installer_kind, "nsis_exe");

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn primary_503_falls_back_to_accelerated_manifest() {
        let tmp = test_temp_dir("fallback_503");
        let payload = b"accelerated-installer-bytes";
        let expected_sha = sha256_hex_bytes(payload);

        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_for_handler = base_holder.clone();
        let sha_clone = expected_sha.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = base_for_handler.lock().unwrap().clone();
            match path {
                "/releases/latest" => (503, "text/plain".into(), b"upstream unavailable".to_vec()),
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": "0.2.0",
                        "tag": "v0.2.0",
                        "published_at": "2026-12-07T10:00:00Z",
                        "release_url": "https://github.com/FineDesk/FineDesk/releases/tag/v0.2.0",
                        "notes": "Accelerated release",
                        "mandatory": false,
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base}/mirror/FineDesk_0.2.0_x64-setup.exe"),
                                "mirror_urls": [],
                                "sha256": sha_clone,
                                "size_bytes": payload.len(),
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                _ => (404, "text/plain".into(), b"not found".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let cfg = test_config(&base_url, tmp.clone());
        let snap = check_update_with_fallback(&cfg, None, false).await;

        assert_eq!(snap.stage, UpdateStage::Available);
        assert_eq!(snap.source.as_deref(), Some("accelerated_manifest"));
        assert_eq!(snap.latest_version.as_deref(), Some("0.2.0"));
        assert!(snap.one_click_supported);
        assert_eq!(snap.package.as_ref().unwrap().sha256, expected_sha);

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn primary_newer_version_without_hash_never_downgrades_to_older_manifest() {
        let tmp = test_temp_dir("anti_downgrade");
        let older_sha = sha256_hex_bytes(b"older-0.2.5");

        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_for_handler = base_holder.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = base_for_handler.lock().unwrap().clone();
            match path {
                "/releases/latest" => {
                    // 0.3.0 has NO SHA256SUMS.txt asset!
                    let json = serde_json::json!({
                        "tag_name": "v0.3.0",
                        "html_url": "https://github.com/FineDesk/FineDesk/releases/tag/v0.3.0",
                        "body": "v0.3.0 without SHA256SUMS",
                        "assets": [
                            {
                                "name": "FineDesk_0.3.0_x64-setup.exe",
                                "browser_download_url": format!("{base}/dl/FineDesk_0.3.0_x64-setup.exe"),
                                "size": 100
                            }
                        ]
                    });
                    (200, "application/json".into(), json.to_string().into_bytes())
                }
                "/latest.json" => {
                    // Manifest still stuck on older 0.2.5!
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": "0.2.5",
                        "release_url": "https://github.com/FineDesk/FineDesk/releases/tag/v0.2.5",
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base}/dl/FineDesk_0.2.5_x64-setup.exe"),
                                "sha256": older_sha,
                                "size_bytes": 100,
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                _ => (404, "text/plain".into(), b"not found".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let cfg = test_config(&base_url, tmp.clone());
        let snap = check_update_with_fallback(&cfg, None, false).await;

        assert_eq!(snap.stage, UpdateStage::Available);
        assert_eq!(snap.latest_version.as_deref(), Some("0.3.0"));
        assert!(snap.package.is_none());
        assert!(!snap.one_click_supported);
        assert_eq!(
            snap.release_url,
            "https://github.com/FineDesk/FineDesk/releases/tag/v0.3.0"
        );

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn primary_missing_hash_adopts_same_version_manifest_package() {
        let tmp = test_temp_dir("adopt_same_ver_manifest");
        let sha = sha256_hex_bytes(b"v0.2.5-installer");

        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_for_handler = base_holder.clone();
        let sha_clone = sha.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = base_for_handler.lock().unwrap().clone();
            match path {
                "/releases/latest" => {
                    let json = serde_json::json!({
                        "tag_name": "v0.2.5",
                        "html_url": "https://github.com/FineDesk/FineDesk/releases/tag/v0.2.5",
                        "assets": []
                    });
                    (200, "application/json".into(), json.to_string().into_bytes())
                }
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": "0.2.5",
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base}/dl/FineDesk_0.2.5_x64-setup.exe"),
                                "sha256": sha_clone,
                                "size_bytes": 16,
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                _ => (404, "text/plain".into(), b"not found".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let cfg = test_config(&base_url, tmp.clone());
        let snap = check_update_with_fallback(&cfg, None, false).await;

        assert_eq!(snap.stage, UpdateStage::Available);
        assert_eq!(snap.latest_version.as_deref(), Some("0.2.5"));
        assert_eq!(snap.source.as_deref(), Some("accelerated_manifest"));
        assert!(snap.one_click_supported);
        assert_eq!(snap.package.unwrap().sha256, sha);

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn rejects_placeholder_sha256_and_non_https_url_in_manifest() {
        let tmp = test_temp_dir("reject_placeholder");
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| match path {
            "/releases/latest" => (503, "text/plain".into(), b"err".to_vec()),
            "/latest.json" => {
                let manifest = serde_json::json!({
                    "schema_version": 1,
                    "version": "0.2.0",
                    "platforms": {
                        "windows-x86_64": {
                            "installer_url": "https://finedesk.cc/FineDesk_0.2.0_x64-setup.exe",
                            "sha256": "",
                            "size_bytes": 0,
                            "installer_kind": "nsis_exe",
                            "silent_args": ["/S"]
                        }
                    }
                });
                (200, "application/json".into(), manifest.to_string().into_bytes())
            }
            _ => (404, "text/plain".into(), b"not found".to_vec()),
        }))
        .await;

        let cfg = test_config(&base_url, tmp.clone());
        let snap = check_update_with_fallback(&cfg, None, false).await;
        assert_eq!(snap.stage, UpdateStage::Available);
        assert!(snap.package.is_none());
        assert!(!snap.one_click_supported);

        // Also test non-HTTPS URL rejection directly during download
        let bad_pkg = UpdatePackageSpec {
            installer_url: "http://evil.example.com/setup.exe".into(),
            mirror_urls: vec![],
            sha256: "a".repeat(64),
            size_bytes: 10,
            installer_kind: "nsis_exe".into(),
            silent_args: vec!["/S".into()],
            file_name: None,
        };
        let dl_err = download_and_verify_update(&cfg, &bad_pkg, |_, _, _| {})
            .await
            .unwrap_err();
        assert!(dl_err.contains("HTTPS"));

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn download_mirror_fallback_sha256_pass_and_one_click_install() {
        let tmp = test_temp_dir("valid_install");
        let payload = b"authentic-finedesk-setup-binary-v0.2.0".to_vec();
        let sha = sha256_hex_bytes(&payload);

        let payload_clone = payload.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| match path {
            "/primary/setup.exe" => (500, "text/plain".into(), b"primary broken".to_vec()),
            "/mirror/FineDesk_0.2.0_x64-setup.exe" => (
                200,
                "application/octet-stream".into(),
                payload_clone.clone(),
            ),
            _ => (404, "text/plain".into(), b"not found".to_vec()),
        }))
        .await;

        let cfg = test_config(&base_url, tmp.clone());
        let manager = UpdaterManager::new(cfg.clone(), None);
        {
            let mut st = manager.state.lock().unwrap();
            st.stage = UpdateStage::Available;
            st.latest_version = Some("0.2.0".into());
            st.update_available = true;
            st.one_click_supported = true;
            st.package = Some(UpdatePackageSpec {
                installer_url: format!("{base_url}/primary/setup.exe"),
                mirror_urls: vec![format!("{base_url}/mirror/FineDesk_0.2.0_x64-setup.exe")],
                sha256: sha.clone(),
                size_bytes: payload.len() as u64,
                installer_kind: "nsis_exe".into(),
                silent_args: vec!["/S".into()],
                file_name: Some("FineDesk_0.2.0_x64-setup.exe".into()),
            });
        }

        let stages = Arc::new(Mutex::new(Vec::new()));
        let stages_dl = stages.clone();
        let ready_snap = manager
            .download_update(move |s| {
                stages_dl.lock().unwrap().push(s.stage);
            })
            .await
            .unwrap();

        assert_eq!(ready_snap.stage, UpdateStage::ReadyToInstall);
        assert_eq!(ready_snap.verified_sha256.as_deref(), Some(sha.as_str()));
        let verified_path = PathBuf::from(ready_snap.verified_installer_path.as_ref().unwrap());
        assert!(verified_path.is_file());
        assert!(!tmp.join("FineDesk_0.2.0_x64-setup.exe.part").exists());

        let launcher = MockInstallerLauncher::default();
        let outcome = manager
            .install_ready_update(&launcher, |_| {})
            .await
            .unwrap();
        assert_eq!(outcome.mode, InstallExecutionMode::DirectSilentExit);
        assert!(outcome.should_exit_app);
        assert_eq!(launcher.direct_calls.lock().unwrap().len(), 1);
        assert_eq!(launcher.elevated_calls.lock().unwrap().len(), 0);
        assert_eq!(
            launcher.direct_calls.lock().unwrap()[0].silent_args,
            vec!["/S".to_string()]
        );
        assert_eq!(manager.snapshot().stage, UpdateStage::Installing);

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn corrupted_download_deletes_part_and_blocks_installer() {
        let tmp = test_temp_dir("corrupted_dl");
        let expected_sha = sha256_hex_bytes(b"clean-binary");
        let tampered_payload = b"tampered-malware-bytes".to_vec();

        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| match path {
            "/setup.exe" => (
                200,
                "application/octet-stream".into(),
                tampered_payload.clone(),
            ),
            _ => (404, "text/plain".into(), b"not found".to_vec()),
        }))
        .await;

        let cfg = test_config(&base_url, tmp.clone());
        let manager = UpdaterManager::new(cfg, None);
        {
            let mut st = manager.state.lock().unwrap();
            st.stage = UpdateStage::Available;
            st.latest_version = Some("0.2.0".into());
            st.update_available = true;
            st.one_click_supported = true;
            st.package = Some(UpdatePackageSpec {
                installer_url: format!("{base_url}/setup.exe"),
                mirror_urls: vec![],
                sha256: expected_sha,
                size_bytes: 12,
                installer_kind: "nsis_exe".into(),
                silent_args: vec!["/S".into()],
                file_name: Some("FineDesk_0.2.0_x64-setup.exe".into()),
            });
        }

        let err = manager.download_update(|_| {}).await.unwrap_err();
        assert!(err.contains("SHA-256"));
        assert_eq!(manager.snapshot().stage, UpdateStage::Error);
        assert!(manager.snapshot().verified_installer_path.is_none());
        assert!(!tmp.join("FineDesk_0.2.0_x64-setup.exe.part").exists());
        assert!(!tmp.join("FineDesk_0.2.0_x64-setup.exe").exists());

        let launcher = MockInstallerLauncher::default();
        assert!(manager.install_ready_update(&launcher, |_| {}).await.is_err());
        assert_eq!(launcher.total_calls(), 0);

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn toctou_post_download_disk_tamper_blocks_installer() {
        let tmp = test_temp_dir("toctou_tamper");
        let original = b"verified-installer-v0.2.0".to_vec();
        let sha = sha256_hex_bytes(&original);

        let orig_clone = original.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| match path {
            "/setup.exe" => (200, "application/octet-stream".into(), orig_clone.clone()),
            _ => (404, "text/plain".into(), b"not found".to_vec()),
        }))
        .await;

        let cfg = test_config(&base_url, tmp.clone());
        let manager = UpdaterManager::new(cfg, None);
        {
            let mut st = manager.state.lock().unwrap();
            st.stage = UpdateStage::Available;
            st.latest_version = Some("0.2.0".into());
            st.update_available = true;
            st.one_click_supported = true;
            st.package = Some(UpdatePackageSpec {
                installer_url: format!("{base_url}/setup.exe"),
                mirror_urls: vec![],
                sha256: sha,
                size_bytes: original.len() as u64,
                installer_kind: "nsis_exe".into(),
                silent_args: vec!["/S".into()],
                file_name: Some("FineDesk_0.2.0_x64-setup.exe".into()),
            });
        }

        let ready = manager.download_update(|_| {}).await.unwrap();
        let path_on_disk = PathBuf::from(ready.verified_installer_path.unwrap());
        assert!(path_on_disk.is_file());

        // Simulate post-download TOCTOU tampering on disk before user clicks install!
        fs::write(&path_on_disk, b"evil-modified-binary").unwrap();

        let launcher = MockInstallerLauncher::default();
        let err = manager
            .install_ready_update(&launcher, |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("二次校验失败"));
        assert_eq!(launcher.total_calls(), 0);
        assert!(!path_on_disk.exists());
        assert_eq!(manager.snapshot().stage, UpdateStage::Error);

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn portable_mode_blocks_nsis_and_stages_portable_zip() {
        let tmp = test_temp_dir("portable_mode");
        let launcher = MockInstallerLauncher::default();

        // 1. Portable + NSIS EXE -> one_click_supported=false and launcher NEVER called
        let nsis_file = tmp.join("FineDesk_0.2.0_x64-setup.exe");
        fs::write(&nsis_file, b"nsis-payload").unwrap();
        let nsis_sha = compute_file_sha256(&nsis_file).unwrap();
        let cfg_nsis = UpdateCheckConfig {
            is_portable: true,
            ..test_config("https://finedesk.cc", tmp.clone())
        };
        let nsis_pkg = UpdatePackageSpec {
            installer_url: "https://finedesk.cc/setup.exe".into(),
            mirror_urls: vec![],
            sha256: nsis_sha.clone(),
            size_bytes: 12,
            installer_kind: "nsis_exe".into(),
            silent_args: vec!["/S".into()],
            file_name: Some("FineDesk_0.2.0_x64-setup.exe".into()),
        };
        assert!(!supports_one_click(true, Some(&nsis_pkg)));
        let mut snap_nsis = UpdateStateSnapshot::idle(&cfg_nsis, None);
        snap_nsis.package = Some(nsis_pkg);
        snap_nsis.verified_installer_path = Some(nsis_file.to_string_lossy().into_owned());
        snap_nsis.verified_sha256 = Some(nsis_sha);
        let err = execute_verified_update_install(&cfg_nsis, &snap_nsis, &launcher).unwrap_err();
        assert!(err.contains(".portable"));
        assert_eq!(launcher.total_calls(), 0);

        // 2. Portable + portable_zip -> extracts to staging without invoking launcher
        let zip_file = tmp.join("FineDesk_0.2.0_portable.zip");
        {
            let f = File::create(&zip_file).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            zw.start_file("FineDesk.exe", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"portable-exe-v0.2.0").unwrap();
            zw.finish().unwrap();
        }
        let zip_sha = compute_file_sha256(&zip_file).unwrap();
        let staging_dir = tmp.join("finedesk-update-staging");
        let cfg_zip = UpdateCheckConfig {
            is_portable: true,
            staging_dir: Some(staging_dir.clone()),
            ..test_config("https://finedesk.cc", tmp.clone())
        };
        let zip_pkg = UpdatePackageSpec {
            installer_url: "https://finedesk.cc/portable.zip".into(),
            mirror_urls: vec![],
            sha256: zip_sha.clone(),
            size_bytes: fs::metadata(&zip_file).unwrap().len(),
            installer_kind: "portable_zip".into(),
            silent_args: vec![],
            file_name: Some("FineDesk_0.2.0_portable.zip".into()),
        };
        assert!(supports_one_click(true, Some(&zip_pkg)));
        let mut snap_zip = UpdateStateSnapshot::idle(&cfg_zip, None);
        snap_zip.package = Some(zip_pkg);
        snap_zip.verified_installer_path = Some(zip_file.to_string_lossy().into_owned());
        snap_zip.verified_sha256 = Some(zip_sha);

        let outcome = execute_verified_update_install(&cfg_zip, &snap_zip, &launcher).unwrap();
        assert_eq!(
            outcome.mode,
            InstallExecutionMode::PortableStagedManualReplace
        );
        assert!(!outcome.should_exit_app);
        assert!(staging_dir.join("FineDesk.exe").is_file());
        assert_eq!(launcher.total_calls(), 0);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn service_installed_routes_through_elevated_service_installer() {
        let tmp = test_temp_dir("service_elevated");
        let setup_file = tmp.join("FineDesk_0.2.0_x64-setup.exe");
        fs::write(&setup_file, b"service-safe-installer").unwrap();
        let sha = compute_file_sha256(&setup_file).unwrap();

        let cfg = UpdateCheckConfig {
            service_installed: true,
            ..test_config("https://finedesk.cc", tmp.clone())
        };
        let mut snap = UpdateStateSnapshot::idle(&cfg, None);
        snap.package = Some(UpdatePackageSpec {
            installer_url: "https://finedesk.cc/setup.exe".into(),
            mirror_urls: vec![],
            sha256: sha.clone(),
            size_bytes: 22,
            installer_kind: "nsis_exe".into(),
            silent_args: vec!["/S".into()],
            file_name: Some("FineDesk_0.2.0_x64-setup.exe".into()),
        });
        snap.verified_installer_path = Some(setup_file.to_string_lossy().into_owned());
        snap.verified_sha256 = Some(sha);

        let launcher = MockInstallerLauncher::default();
        let outcome = execute_verified_update_install(&cfg, &snap, &launcher).unwrap();
        assert_eq!(outcome.mode, InstallExecutionMode::ElevatedServiceUpdateExit);
        assert!(outcome.should_exit_app);
        assert_eq!(launcher.direct_calls.lock().unwrap().len(), 0);
        assert_eq!(launcher.elevated_calls.lock().unwrap().len(), 1);
        assert!(launcher.elevated_calls.lock().unwrap()[0].requires_service_stop);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn push_dismiss_and_badge_transitions_behave_correctly() {
        let tmp = test_temp_dir("push_dismiss");
        let sha = sha256_hex_bytes(b"v0.2.0-bin");
        let version_counter = Arc::new(AtomicUsize::new(0));

        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_for_handler = base_holder.clone();
        let vc = version_counter.clone();
        let sha_clone = sha.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = base_for_handler.lock().unwrap().clone();
            let ver = if vc.load(AtomicOrdering::SeqCst) == 0 {
                "0.2.0"
            } else {
                "0.2.1"
            };
            match path {
                "/releases/latest" => (503, "text/plain".into(), b"err".to_vec()),
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": ver,
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base}/dl/setup.exe"),
                                "sha256": sha_clone,
                                "size_bytes": 10,
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                _ => (404, "text/plain".into(), b"not found".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let manager = UpdaterManager::new(test_config(&base_url, tmp.clone()), None);
        let s1 = manager.check_for_update(false, |_| {}).await;
        assert!(s1.badge_visible);
        assert!(s1.popup_visible);
        assert_eq!(s1.latest_version.as_deref(), Some("0.2.0"));

        // Dismiss push -> hides popup, keeps badge visible, records dismissed_version
        let dismissed = manager.dismiss_push(None);
        assert!(!dismissed.popup_visible);
        assert!(dismissed.badge_visible);
        assert_eq!(dismissed.dismissed_version.as_deref(), Some("0.2.0"));

        // Auto-check again for same 0.2.0 -> popup stays hidden, badge stays visible
        let s2 = manager.check_for_update(false, |_| {}).await;
        assert!(!s2.popup_visible);
        assert!(s2.badge_visible);

        // Manual check for same 0.2.0 -> re-opens popup
        let s3 = manager.check_for_update(true, |_| {}).await;
        assert!(s3.popup_visible);
        assert!(s3.badge_visible);

        // Auto-check when 0.2.1 releases -> popup opens again for the newer version
        let _ = manager.dismiss_push(Some("0.2.0"));
        version_counter.store(1, AtomicOrdering::SeqCst);
        let s4 = manager.check_for_update(false, |_| {}).await;
        assert!(s4.popup_visible);
        assert!(s4.badge_visible);
        assert_eq!(s4.latest_version.as_deref(), Some("0.2.1"));

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn portable_zip_rejects_rootdir_and_traversal_zip_slip() {
        let tmp = test_temp_dir("zip_slip_rootdir");
        let launcher = MockInstallerLauncher::default();

        for bad_entry in [
            "/finedesk_zipslip_nonexistent/evil.txt",
            "\\finedesk_zipslip_nonexistent\\evil.txt",
            "../escaped.txt",
            "C:\\escaped.txt",
        ] {
            let zip_file = tmp.join("bad_portable.zip");
            {
                let f = File::create(&zip_file).unwrap();
                let mut zw = zip::ZipWriter::new(f);
                zw.start_file(bad_entry, SimpleFileOptions::default())
                    .unwrap();
                zw.write_all(b"evil").unwrap();
                zw.finish().unwrap();
            }
            let sha = compute_file_sha256(&zip_file).unwrap();
            let staging = tmp.join("staging");
            let cfg = UpdateCheckConfig {
                is_portable: true,
                staging_dir: Some(staging.clone()),
                ..test_config("https://finedesk.cc", tmp.clone())
            };
            let pkg = UpdatePackageSpec {
                installer_url: "https://finedesk.cc/portable.zip".into(),
                mirror_urls: vec![],
                sha256: sha.clone(),
                size_bytes: fs::metadata(&zip_file).unwrap().len(),
                installer_kind: "portable_zip".into(),
                silent_args: vec![],
                file_name: Some("bad_portable.zip".into()),
            };
            let mut snap = UpdateStateSnapshot::idle(&cfg, None);
            snap.package = Some(pkg);
            snap.verified_installer_path = Some(zip_file.to_string_lossy().into_owned());
            snap.verified_sha256 = Some(sha);

            let err = execute_verified_update_install(&cfg, &snap, &launcher).unwrap_err();
            assert!(
                err.contains("拦截不安全的压缩包路径"),
                "expected Zip-Slip rejection for {bad_entry}, got: {err}"
            );
            assert_eq!(launcher.total_calls(), 0);
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn background_check_preserves_ready_to_install_state() {
        let tmp = test_temp_dir("preserve_ready");
        let payload = b"ready-installer-payload".to_vec();
        let sha = sha256_hex_bytes(&payload);
        let hits = Arc::new(AtomicUsize::new(0));

        let hits_c = hits.clone();
        let base_holder = Arc::new(Mutex::new(String::new()));
        let bh = base_holder.clone();
        let sha_c = sha.clone();
        let payload_c = payload.clone();
        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = bh.lock().unwrap().clone();
            match path {
                "/releases/latest" => {
                    hits_c.fetch_add(1, AtomicOrdering::SeqCst);
                    (503, "text/plain".into(), b"err".to_vec())
                }
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": "0.2.0",
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base}/dl/setup.exe"),
                                "sha256": sha_c,
                                "size_bytes": payload_c.len(),
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                "/dl/setup.exe" => (200, "application/octet-stream".into(), payload_c.clone()),
                _ => (404, "text/plain".into(), b"not found".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let manager = UpdaterManager::new(test_config(&base_url, tmp.clone()), None);
        let s1 = manager.check_for_update(false, |_| {}).await;
        assert_eq!(s1.stage, UpdateStage::Available);
        let hits_after_first_check = hits.load(AtomicOrdering::SeqCst);

        let ready = manager.download_update(|_| {}).await.unwrap();
        assert_eq!(ready.stage, UpdateStage::ReadyToInstall);
        let expected_path = ready.verified_installer_path.clone();
        assert!(expected_path.is_some());

        // Silent background check MUST NOT wipe ReadyToInstall / verified_installer_path or hit network
        let after_bg = manager.check_for_update(false, |_| {}).await;
        assert_eq!(after_bg.stage, UpdateStage::ReadyToInstall);
        assert_eq!(after_bg.verified_installer_path, expected_path);
        assert_eq!(after_bg.verified_sha256.as_deref(), Some(sha.as_str()));
        assert_eq!(hits.load(AtomicOrdering::SeqCst), hits_after_first_check);

        // Even a manual re-check for the same version preserves ReadyToInstall
        let after_manual = manager.check_for_update(true, |_| {}).await;
        assert_eq!(after_manual.stage, UpdateStage::ReadyToInstall);
        assert_eq!(after_manual.verified_installer_path, expected_path);
        assert_eq!(after_manual.verified_sha256.as_deref(), Some(sha.as_str()));

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn build_elevated_update_plan_sets_relaunch_and_wait_pid_for_service_and_direct_modes() {
        let req = InstallerLaunchRequest {
            installer_path: PathBuf::from(r"D:\Updates\FineDesk_0.2.2_x64-setup.exe"),
            expected_sha256: "b".repeat(64),
            installer_kind: "nsis_exe".into(),
            silent_args: Vec::new(),
            requires_service_stop: false,
            is_portable: false,
            staging_dir: None,
            release_url: "https://finedesk.cc".into(),
            current_pid: 4321,
            relaunch_exe_path: Some(PathBuf::from(r"D:\FineDeskApp\finedesk-app.exe")),
        };
        let out_path = Path::new(r"C:\Temp\out.json");

        let direct_plan = build_elevated_update_plan_json(&req, out_path, false);
        let direct_upd = &direct_plan["elevated_update_install"];
        assert_eq!(direct_upd["wait_for_pid"], 4321);
        assert_eq!(direct_upd["stop_service_before_install"], false);
        assert_eq!(direct_upd["start_service_after_install"], false);
        assert_eq!(direct_upd["silent_args"], serde_json::json!(["/S"]));
        assert_eq!(
            direct_upd["relaunch_exe_path"],
            r"D:\FineDeskApp\finedesk-app.exe"
        );

        let svc_plan = build_elevated_update_plan_json(&req, out_path, true);
        let svc_upd = &svc_plan["elevated_update_install"];
        assert_eq!(svc_upd["wait_for_pid"], 4321);
        assert_eq!(svc_upd["stop_service_before_install"], true);
        assert_eq!(svc_upd["start_service_after_install"], true);
        assert_eq!(
            svc_upd["relaunch_exe_path"],
            r"D:\FineDeskApp\finedesk-app.exe"
        );
    }

    #[test]
    fn fresh_install_marker_shows_window_once_within_window_and_respects_boot_minimized() {
        let root = test_temp_dir("fresh_install_marker");
        let install_dir = root.join("install");
        let user_dir = root.join("user");
        fs::create_dir_all(&install_dir).unwrap();
        fs::create_dir_all(&user_dir).unwrap();

        // No marker -> stay minimized
        assert!(!consume_fresh_install_auto_show_at(&install_dir, &user_dir, 1_800_000_000));

        // Fresh install written at t=1_800_000_000
        fs::write(install_dir.join(FRESH_INSTALL_MARKER_FILE), "1800000000\n").unwrap();

        // First launch 5 seconds later -> pops visible main window once
        assert!(consume_fresh_install_auto_show_at(&install_dir, &user_dir, 1_800_000_005));
        // Second launch 10 seconds later -> already consumed, stays minimized
        assert!(!consume_fresh_install_auto_show_at(&install_dir, &user_dir, 1_800_000_010));

        // Next upgrade writes a newer timestamp -> triggers once again if within 90s
        fs::write(install_dir.join(FRESH_INSTALL_MARKER_FILE), "1800001000\n").unwrap();
        assert!(!consume_fresh_install_auto_show_at(&install_dir, &user_dir, 1_800_001_500));

        // Subsequent fresh upgrade within 90s -> triggers
        fs::write(install_dir.join(FRESH_INSTALL_MARKER_FILE), "1800002000\n").unwrap();
        assert!(consume_fresh_install_auto_show_at(&install_dir, &user_dir, 1_800_002_020));

        remove_fresh_install_marker(&install_dir);
        assert!(!install_dir.join(FRESH_INSTALL_MARKER_FILE).exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn parallel_check_promotes_accelerated_cdn_url_ahead_of_github_when_sha_matches() {
        let tmp = test_temp_dir("promote_cdn");
        let payload = b"official-v0.2.3-installer-bytes".to_vec();
        let sha = sha256_hex_bytes(&payload);
        let base_holder = Arc::new(Mutex::new(String::new()));
        let bh = base_holder.clone();
        let sha_c = sha.clone();
        let len = payload.len();

        let (base_url, server_handle) = spawn_mock_http_server(Arc::new(move |path| {
            let base = bh.lock().unwrap().clone();
            match path {
                "/releases/latest" => {
                    let body = serde_json::json!({
                        "tag_name": "v0.2.3",
                        "html_url": "https://github.com/FineDesk/FineDesk/releases/tag/v0.2.3",
                        "assets": [
                            {
                                "name": "FineDesk_0.2.3_x64-setup.exe",
                                "browser_download_url": format!("{base}/github/FineDesk_0.2.3_x64-setup.exe"),
                                "size": len
                            },
                            {
                                "name": "SHA256SUMS.txt",
                                "browser_download_url": format!("{base}/github/SHA256SUMS.txt"),
                                "size": 95
                            }
                        ]
                    });
                    (200, "application/json".into(), body.to_string().into_bytes())
                }
                "/github/SHA256SUMS.txt" => (
                    200,
                    "text/plain".into(),
                    format!("{sha_c}  FineDesk_0.2.3_x64-setup.exe\n").into_bytes(),
                ),
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": "0.2.3",
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base}/cdn/FineDesk_0.2.3_x64-setup.exe"),
                                "mirror_urls": [],
                                "sha256": sha_c,
                                "size_bytes": len,
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                _ => (404, "text/plain".into(), b"404".to_vec()),
            }
        }))
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let cfg = test_config(&base_url, tmp.clone());
        let snap = check_update_with_fallback(&cfg, None, true).await;
        assert_eq!(snap.stage, UpdateStage::Available);
        assert_eq!(snap.source.as_deref(), Some("accelerated_manifest"));
        let pkg = snap.package.expect("merged package expected");
        assert_eq!(
            pkg.installer_url,
            format!("{base_url}/cdn/FineDesk_0.2.3_x64-setup.exe"),
            "accelerated CDN URL must be promoted ahead of GitHub"
        );
        assert_eq!(
            pkg.mirror_urls,
            vec![format!("{base_url}/github/FineDesk_0.2.3_x64-setup.exe")],
            "GitHub URL must remain as automatic fallback mirror"
        );

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn download_stalled_primary_times_out_and_fails_over_to_mirror() {
        let tmp = test_temp_dir("stall_failover");
        let payload = b"fast-mirror-verified-payload-v023".to_vec();
        let sha = sha256_hex_bytes(&payload);
        let payload_c = payload.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let server_handle = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let p = payload_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/");
                    if path == "/stalled.exe" {
                        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.write_all(b"partial-chunk").await;
                        let _ = sock.flush().await;
                        // Stall without closing so only per-chunk timeout can break it
                        tokio::time::sleep(Duration::from_secs(15)).await;
                    } else if path == "/fast.exe" {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            p.len()
                        );
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.write_all(&p).await;
                    }
                });
            }
        });

        let mut cfg = test_config(&base_url, tmp.clone());
        cfg.download_timeout_secs = 2; // chunk_stall_timeout = 2s in test
        let pkg = UpdatePackageSpec {
            installer_url: format!("{base_url}/stalled.exe"),
            mirror_urls: vec![format!("{base_url}/fast.exe")],
            sha256: sha.clone(),
            size_bytes: payload.len() as u64,
            installer_kind: "nsis_exe".into(),
            silent_args: vec!["/S".into()],
            file_name: Some("FineDesk_0.2.3_x64-setup.exe".into()),
        };

        let verified = download_and_verify_update(&cfg, &pkg, |_, _, _| {})
            .await
            .expect("should fail over from stalled primary to fast mirror");
        assert_eq!(verified.sha256, sha);
        assert_eq!(verified.size_bytes, payload.len() as u64);

        server_handle.abort();
        let _ = fs::remove_dir_all(&tmp);
    }
}
