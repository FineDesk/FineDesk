use std::collections::{HashMap, VecDeque};
use std::fs;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};

pub const DAEMON_IPC_HOST: &str = "127.0.0.1";
pub const DAEMON_IPC_PORT: u16 = 47996;
pub const DAEMON_IPC_TOKEN_HEADER: &str = "x-finedesk-daemon-token";
pub const DEFAULT_HEARTBEAT_INTERVAL_SECS: u64 = 5;
pub const DEFAULT_HEARTBEAT_TIMEOUT_SECS: u64 = 15;
pub const DEFAULT_GUARD_INTERVAL_SECS: u64 = 15;
const MAX_IPC_HEADER_BYTES: usize = 16 * 1024;
const MAX_IPC_BODY_BYTES: usize = 512 * 1024;
const MAX_PRELOGIN_EVENTS: usize = 50;

pub fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonWolChannelConfig {
    pub channel_id: String,
    pub label: String,
    pub wol_channel_secret: String,
    #[serde(default)]
    pub relay_url: Option<String>,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub lan_subnet_cidr: Option<String>,
    #[serde(default)]
    pub helper_target_macs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonConfigSnapshot {
    pub host_name: String,
    pub access_password: String,
    #[serde(default)]
    pub sunshine_username: Option<String>,
    #[serde(default)]
    pub sunshine_password: Option<String>,
    pub allow_password_pairing: bool,
    pub allow_lan_pairing: bool,
    #[serde(default)]
    pub receive_dir: Option<String>,
    pub relay_url: String,
    pub relay_ttl_secs: u64,
    pub wol_helper_enabled: bool,
    pub wol_helper_poll_interval_secs: u64,
    #[serde(default)]
    pub wol_channels: Vec<DaemonWolChannelConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardCheckOutcome {
    pub ok: bool,
    pub detail: String,
    pub remediated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRuntimeStatus {
    pub daemon_running: bool,
    pub session_mode: String,
    pub started_at_unix: u64,
    pub bridge_owner: String,
    pub tray_ui_pid: Option<u32>,
    pub last_heartbeat_unix: Option<u64>,
    pub sunshine_guard_ok: bool,
    pub sunshine_guard_detail: String,
    pub tailscale_guard_ok: bool,
    pub tailscale_guard_detail: String,
    pub wol_helper_active: bool,
    #[serde(default)]
    pub prelogin_events: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonHandoverRequest {
    pub tray_pid: u32,
}

pub trait SystemGuardOps: Send + Sync {
    fn ensure_sunshine_running(&self) -> GuardCheckOutcome;
    fn ensure_tailscale_unattended(&self) -> GuardCheckOutcome;
}

pub struct BridgeHandle {
    shutdown_tx: watch::Sender<bool>,
    join_handle: Option<tokio::task::JoinHandle<()>>,
    bound_addr: Option<SocketAddr>,
}

impl BridgeHandle {
    pub fn new(
        shutdown_tx: watch::Sender<bool>,
        join_handle: tokio::task::JoinHandle<()>,
        bound_addr: Option<SocketAddr>,
    ) -> Self {
        Self {
            shutdown_tx,
            join_handle: Some(join_handle),
            bound_addr,
        }
    }

    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.bound_addr
    }

    pub async fn stop_and_wait(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(handle) = self.join_handle.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
        }
    }
}

pub trait BridgeRunner: Send + Sync {
    fn start_bridge(
        &self,
        config: DaemonConfigSnapshot,
    ) -> Pin<Box<dyn Future<Output = Result<BridgeHandle, String>> + Send + '_>>;
}

pub trait PidVerifier: Send + Sync {
    fn is_live_non_session0_pid(&self, pid: u32) -> bool;
}

#[derive(Debug, Default)]
pub struct WindowsPidVerifier;

impl PidVerifier for WindowsPidVerifier {
    fn is_live_non_session0_pid(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::CloseHandle;
            use windows::Win32::System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            };

            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn ProcessIdToSessionId(dwProcessId: u32, pSessionId: *mut u32) -> i32;
            }

            let mut session_id: u32 = 0;
            let sid_ok = unsafe { ProcessIdToSessionId(pid, &mut session_id) != 0 };
            if !sid_ok || session_id == 0 {
                return false;
            }

            let Ok(handle) =
                (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
            else {
                return false;
            };
            let mut exit_code: u32 = 0;
            let code_ok = unsafe { GetExitCodeProcess(handle, &mut exit_code).is_ok() };
            unsafe {
                let _ = CloseHandle(handle);
            }
            const STILL_ACTIVE: u32 = 259;
            code_ok && exit_code == STILL_ACTIVE
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            true
        }
    }
}

#[derive(Debug, Default)]
pub struct WindowsSystemGuardOps;

impl SystemGuardOps for WindowsSystemGuardOps {
    fn ensure_sunshine_running(&self) -> GuardCheckOutcome {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::ERROR_SERVICE_ALREADY_RUNNING;
            use windows::Win32::System::Services::{
                CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
                SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
                SERVICE_STATUS, StartServiceW,
            };
            use windows::core::{PCWSTR, w};

            let Ok(scm) =
                (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
            else {
                return GuardCheckOutcome {
                    ok: false,
                    detail: "无法连接 Windows 服务管理器检查 SunshineService".into(),
                    remediated: false,
                };
            };

            let svc_res = unsafe {
                OpenServiceW(
                    scm,
                    w!("SunshineService"),
                    SERVICE_QUERY_STATUS | SERVICE_START,
                )
            };
            let svc = match svc_res {
                Ok(h) => h,
                Err(_) => match unsafe {
                    OpenServiceW(scm, w!("SunshineService"), SERVICE_QUERY_STATUS)
                } {
                    Ok(h) => h,
                    Err(_) => {
                        unsafe {
                            let _ = CloseServiceHandle(scm);
                        }
                        return GuardCheckOutcome {
                            ok: false,
                            detail: "本机未安装 SunshineService".into(),
                            remediated: false,
                        };
                    }
                },
            };

            let mut status = SERVICE_STATUS::default();
            let already_running = unsafe { QueryServiceStatus(svc, &mut status).is_ok() }
                && status.dwCurrentState == SERVICE_RUNNING;

            let outcome = if already_running {
                GuardCheckOutcome {
                    ok: true,
                    detail: "SunshineService 运行中".into(),
                    remediated: false,
                }
            } else {
                match unsafe { StartServiceW(svc, None) } {
                    Ok(()) => GuardCheckOutcome {
                        ok: true,
                        detail: "已在 Session 0 自动拉起 SunshineService".into(),
                        remediated: true,
                    },
                    Err(err) if err.code() == ERROR_SERVICE_ALREADY_RUNNING.into() => {
                        GuardCheckOutcome {
                            ok: true,
                            detail: "SunshineService 运行中".into(),
                            remediated: false,
                        }
                    }
                    Err(err) => GuardCheckOutcome {
                        ok: false,
                        detail: format!("拉起 SunshineService 失败: {err}"),
                        remediated: false,
                    },
                }
            };

            unsafe {
                let _ = CloseServiceHandle(svc);
                let _ = CloseServiceHandle(scm);
            }
            outcome
        }
        #[cfg(not(windows))]
        {
            GuardCheckOutcome {
                ok: false,
                detail: "非 Windows 环境跳过 SunshineService 守卫".into(),
                remediated: false,
            }
        }
    }

    fn ensure_tailscale_unattended(&self) -> GuardCheckOutcome {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::ERROR_SERVICE_ALREADY_RUNNING;
            use windows::Win32::System::Services::{
                CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
                SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
                SERVICE_STATUS, StartServiceW,
            };
            use windows::core::{PCWSTR, w};

            // In Session 0 (LocalSystem), start the `Tailscale` Windows service if stopped before probing.
            if let Ok(scm) =
                unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            {
                if let Ok(svc) = unsafe {
                    OpenServiceW(scm, w!("Tailscale"), SERVICE_QUERY_STATUS | SERVICE_START)
                } {
                    let mut st = SERVICE_STATUS::default();
                    let running = unsafe { QueryServiceStatus(svc, &mut st).is_ok() }
                        && st.dwCurrentState == SERVICE_RUNNING;
                    if !running {
                        if let Err(err) = unsafe { StartServiceW(svc, None) } {
                            let _ = err.code() == ERROR_SERVICE_ALREADY_RUNNING.into();
                        }
                    }
                    unsafe {
                        let _ = CloseServiceHandle(svc);
                    }
                }
                unsafe {
                    let _ = CloseServiceHandle(scm);
                }
            }
        }

        let res = crate::engines::tailscale::ensure_tailscale_unattended_and_resume();
        let ok = res.status.installed && res.status.backend_state == "Running";
        GuardCheckOutcome {
            ok,
            detail: if res.detail.trim().is_empty() {
                format!("Tailscale 状态: {}", res.status.backend_state)
            } else {
                res.detail
            },
            remediated: res.resumed,
        }
    }
}

// ---------------------------------------------------------------------------
// `%PROGRAMDATA%\FineDesk\` Storage, Reparse-Point Rejection & DACL Hardening
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DaemonStoragePaths {
    pub base_dir: PathBuf,
    pub state_file: PathBuf,
    pub ipc_dir: PathBuf,
    pub token_file: PathBuf,
    pub enforce_system_acls: bool,
}

impl DaemonStoragePaths {
    pub fn production() -> Self {
        let base_dir = default_daemon_programdata_dir();
        Self::from_base_dir(base_dir, true)
    }

    pub fn from_base_dir(base_dir: PathBuf, enforce_system_acls: bool) -> Self {
        let state_file = base_dir.join("service-state.json");
        let ipc_dir = base_dir.join("ipc");
        let token_file = ipc_dir.join("ipc.token");
        Self {
            base_dir,
            state_file,
            ipc_dir,
            token_file,
            enforce_system_acls,
        }
    }
}

pub fn default_daemon_programdata_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(pd) = std::env::var_os("ProgramData").or_else(|| std::env::var_os("PROGRAMDATA"))
        {
            let p = PathBuf::from(pd);
            if !p.as_os_str().is_empty() {
                return p.join("FineDesk");
            }
        }
        PathBuf::from(r"C:\ProgramData\FineDesk")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/var/lib/finedesk")
    }
}

fn check_single_path_not_reparse(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError,
        };
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
        };
        use windows::core::PCWSTR;

        // On Windows, `GetFileAttributesW` inspects the path entry directly (without following
        // symlinks/junctions) and checks `FILE_ATTRIBUTE_REPARSE_POINT` without requiring
        // `CreateFileW` handle-open rights on SYSTEM-hardened parent directories such as
        // `C:\ProgramData\FineDesk`.
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
                return Ok(());
            }
            return Err(format!(
                "检查路径属性失败（{}）: Win32 error {}",
                path.display(),
                err.0
            ));
        }
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            return Err(format!(
                "安全拦截：检测到 Windows 符号链接/重解析点/目录联接（Junction），拒绝访问 {}",
                path.display()
            ));
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "安全拦截：检测到符号链接/重解析点路径，拒绝访问 {}",
                        path.display()
                    ));
                }
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "检查路径元数据失败（{}）: {e}",
                path.display()
            )),
        }
    }
}

/// Reject any `..` parent traversal, symlink, junction, or reparse point at `target` or any of its existing ancestors.
pub fn reject_reparse_point(target: &Path) -> Result<(), String> {
    if target
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!(
            "安全拦截：路径包含父级目录跳转（..），拒绝访问 {}",
            target.display()
        ));
    }
    let mut chain: Vec<&Path> = target.ancestors().collect();
    chain.reverse();
    for ancestor in chain {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        check_single_path_not_reparse(ancestor)?;
    }
    Ok(())
}

pub fn build_icacls_data_dir_args(path: &Path) -> Vec<String> {
    vec![
        path.to_string_lossy().into_owned(),
        "/inheritance:r".into(),
        "/grant:r".into(),
        "*S-1-5-18:(OI)(CI)F".into(),
        "*S-1-5-32-544:(OI)(CI)F".into(),
        "/remove:g".into(),
        "*S-1-5-32-545".into(),
        "/remove:g".into(),
        "*S-1-5-11".into(),
        "/remove:g".into(),
        "*S-1-1-0".into(),
    ]
}

pub fn build_icacls_state_file_args(path: &Path) -> Vec<String> {
    vec![
        path.to_string_lossy().into_owned(),
        "/inheritance:r".into(),
        "/grant:r".into(),
        "*S-1-5-18:F".into(),
        "*S-1-5-32-544:F".into(),
        "/remove:g".into(),
        "*S-1-5-32-545".into(),
        "/remove:g".into(),
        "*S-1-5-11".into(),
        "/remove:g".into(),
        "*S-1-1-0".into(),
    ]
}

pub fn build_icacls_ipc_dir_args(path: &Path) -> Vec<String> {
    vec![
        path.to_string_lossy().into_owned(),
        "/inheritance:r".into(),
        "/grant:r".into(),
        "*S-1-5-18:(OI)(CI)F".into(),
        "*S-1-5-32-544:(OI)(CI)F".into(),
        // Non-inheriting Traverse (X) + Read Attributes (RA) so non-admin Tray UI can
        // run `symlink_metadata` / `GetFileAttributesW` reparse-point checks on `ipc\`
        // while `C:\ProgramData\FineDesk\` and `service-state.json` stay SYSTEM/Admins only.
        "*S-1-5-11:(X,RA)".into(),
    ]
}

pub fn build_icacls_ipc_token_args(path: &Path) -> Vec<String> {
    vec![
        path.to_string_lossy().into_owned(),
        "/inheritance:r".into(),
        "/grant:r".into(),
        "*S-1-5-18:F".into(),
        "*S-1-5-32-544:F".into(),
        "*S-1-5-11:R".into(),
    ]
}

fn run_icacls(args: Vec<String>) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("icacls.exe")
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("调用 icacls.exe 设置 ACL 失败: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Err(format!(
                "icacls.exe 返回错误（{}）: {}",
                out.status,
                if err.is_empty() { stdout } else { err }
            ));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = args;
    }
    Ok(())
}

fn ensure_safe_dir(dir: &Path) -> Result<(), String> {
    reject_reparse_point(dir)?;
    fs::create_dir_all(dir)
        .map_err(|e| format!("创建守护目录失败（{}）: {e}", dir.display()))?;
    reject_reparse_point(dir)?;
    Ok(())
}

fn protect_machine_secret(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        crate::platform::windows::dpapi::dpapi_encrypt_machine_string(plain)
    }
    #[cfg(not(windows))]
    {
        Ok(plain.to_string())
    }
}

fn unprotect_machine_secret(stored: &str) -> Result<String, String> {
    if stored.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        let (plain, _) = crate::platform::windows::dpapi::dpapi_decrypt_machine_string(stored)?;
        Ok(plain)
    }
    #[cfg(not(windows))]
    {
        Ok(stored.to_string())
    }
}

pub fn save_daemon_config_snapshot(
    paths: &DaemonStoragePaths,
    cfg: &DaemonConfigSnapshot,
) -> Result<(), String> {
    ensure_safe_dir(&paths.base_dir)?;
    if paths.enforce_system_acls {
        run_icacls(build_icacls_data_dir_args(&paths.base_dir))?;
    }
    reject_reparse_point(&paths.state_file)?;

    let mut disk_cfg = cfg.clone();
    disk_cfg.access_password = protect_machine_secret(&cfg.access_password)?;
    disk_cfg.sunshine_password = match cfg.sunshine_password.as_deref() {
        Some(p) if !p.is_empty() => Some(protect_machine_secret(p)?),
        other => other.map(str::to_string),
    };
    for ch in &mut disk_cfg.wol_channels {
        ch.wol_channel_secret = protect_machine_secret(&ch.wol_channel_secret)?;
    }

    let json = serde_json::to_string_pretty(&disk_cfg)
        .map_err(|e| format!("序列化服务守护状态失败: {e}"))?;
    let tmp_path = paths
        .base_dir
        .join(format!("service-state.{}.tmp", std::process::id()));
    if fs::symlink_metadata(&tmp_path).is_ok() {
        reject_reparse_point(&tmp_path)?;
    }
    reject_reparse_point(&tmp_path)?;
    fs::write(&tmp_path, json)
        .map_err(|e| format!("写入临时服务状态文件失败: {e}"))?;
    if paths.enforce_system_acls {
        run_icacls(build_icacls_state_file_args(&tmp_path))?;
    }
    if fs::symlink_metadata(&paths.state_file).is_ok() {
        reject_reparse_point(&paths.state_file)?;
        let _ = fs::remove_file(&paths.state_file);
    }
    fs::rename(&tmp_path, &paths.state_file)
        .map_err(|e| format!("替换服务状态文件失败: {e}"))?;
    if paths.enforce_system_acls {
        run_icacls(build_icacls_state_file_args(&paths.state_file))?;
    }
    Ok(())
}

pub fn load_daemon_config_snapshot(
    paths: &DaemonStoragePaths,
) -> Result<Option<DaemonConfigSnapshot>, String> {
    reject_reparse_point(&paths.base_dir)?;
    reject_reparse_point(&paths.state_file)?;
    if fs::symlink_metadata(&paths.state_file).is_err() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&paths.state_file)
        .map_err(|e| format!("读取服务状态文件失败: {e}"))?;
    let mut cfg: DaemonConfigSnapshot = serde_json::from_str(&raw)
        .map_err(|e| format!("解析服务状态 JSON 失败: {e}"))?;
    cfg.access_password = unprotect_machine_secret(&cfg.access_password)?;
    if let Some(ref enc_pass) = cfg.sunshine_password.clone() {
        if !enc_pass.is_empty() {
            cfg.sunshine_password = Some(unprotect_machine_secret(enc_pass)?);
        }
    }
    for ch in &mut cfg.wol_channels {
        ch.wol_channel_secret = unprotect_machine_secret(&ch.wol_channel_secret)?;
    }
    Ok(Some(cfg))
}

fn is_valid_ipc_token(token: &str) -> bool {
    let t = token.trim();
    t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn ensure_or_load_ipc_token(paths: &DaemonStoragePaths) -> Result<String, String> {
    ensure_safe_dir(&paths.base_dir)?;
    if paths.enforce_system_acls {
        run_icacls(build_icacls_data_dir_args(&paths.base_dir))?;
    }
    ensure_safe_dir(&paths.ipc_dir)?;
    if paths.enforce_system_acls {
        run_icacls(build_icacls_ipc_dir_args(&paths.ipc_dir))?;
    }
    reject_reparse_point(&paths.token_file)?;

    if fs::symlink_metadata(&paths.token_file).is_ok() {
        reject_reparse_point(&paths.token_file)?;
        if paths.token_file.is_file() {
            if let Ok(existing) = fs::read_to_string(&paths.token_file) {
                let trimmed = existing.trim().to_string();
                if is_valid_ipc_token(&trimmed) {
                    if paths.enforce_system_acls {
                        run_icacls(build_icacls_ipc_token_args(&paths.token_file))?;
                    }
                    return Ok(trimmed);
                }
            }
        }
    }

    let mut raw = [0u8; 32];
    crate::platform::fill_random_bytes(&mut raw)?;
    let token = hex::encode(raw);
    fs::write(&paths.token_file, format!("{token}\n"))
        .map_err(|e| format!("写入守护 IPC 令牌失败: {e}"))?;
    if paths.enforce_system_acls {
        run_icacls(build_icacls_ipc_token_args(&paths.token_file))?;
    }
    Ok(token)
}

pub fn read_ipc_token_for_client(paths: &DaemonStoragePaths) -> Result<String, String> {
    reject_reparse_point(&paths.ipc_dir)?;
    reject_reparse_point(&paths.token_file)?;
    let raw = fs::read_to_string(&paths.token_file)
        .map_err(|e| format!("读取本地服务 IPC 令牌失败: {e}"))?;
    let token = raw.trim().to_string();
    if !is_valid_ipc_token(&token) {
        return Err("本地服务 IPC 令牌格式无效".to_string());
    }
    Ok(token)
}

// ---------------------------------------------------------------------------
// Supervisor State & Local HTTP/1.1 Loopback IPC Server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DaemonSupervisorOptions {
    pub ipc_bind_addr: SocketAddr,
    pub session_mode: String,
    pub heartbeat_timeout: Duration,
    pub guard_interval: Duration,
    pub boot_guard_retry_delays: Vec<Duration>,
    pub monitor_poll_interval: Duration,
}

impl Default for DaemonSupervisorOptions {
    fn default() -> Self {
        Self {
            ipc_bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DAEMON_IPC_PORT),
            session_mode: "session_0_service".to_string(),
            heartbeat_timeout: Duration::from_secs(DEFAULT_HEARTBEAT_TIMEOUT_SECS),
            guard_interval: Duration::from_secs(DEFAULT_GUARD_INTERVAL_SECS),
            boot_guard_retry_delays: vec![
                Duration::from_secs(0),
                Duration::from_secs(4),
                Duration::from_secs(8),
                Duration::from_secs(12),
            ],
            monitor_poll_interval: Duration::from_secs(1),
        }
    }
}

struct DaemonInnerState {
    started_at_unix: u64,
    session_mode: String,
    bridge_owner: String,
    tray_ui_pid: Option<u32>,
    last_heartbeat_unix: Option<u64>,
    last_heartbeat_instant: Option<Instant>,
    sunshine_guard_ok: bool,
    sunshine_guard_detail: String,
    tailscale_guard_ok: bool,
    tailscale_guard_detail: String,
    config: DaemonConfigSnapshot,
    prelogin_events: VecDeque<String>,
}

impl DaemonInnerState {
    fn push_event(&mut self, msg: impl Into<String>) {
        let entry = format!("[{}] {}", unix_now_secs(), msg.into());
        if self.prelogin_events.len() >= MAX_PRELOGIN_EVENTS {
            self.prelogin_events.pop_front();
        }
        self.prelogin_events.push_back(entry);
    }

    fn to_runtime_status(&self) -> DaemonRuntimeStatus {
        DaemonRuntimeStatus {
            daemon_running: true,
            session_mode: self.session_mode.clone(),
            started_at_unix: self.started_at_unix,
            bridge_owner: self.bridge_owner.clone(),
            tray_ui_pid: self.tray_ui_pid,
            last_heartbeat_unix: self.last_heartbeat_unix,
            sunshine_guard_ok: self.sunshine_guard_ok,
            sunshine_guard_detail: self.sunshine_guard_detail.clone(),
            tailscale_guard_ok: self.tailscale_guard_ok,
            tailscale_guard_detail: self.tailscale_guard_detail.clone(),
            wol_helper_active: self.config.wol_helper_enabled
                && !self.config.wol_channels.is_empty(),
            prelogin_events: self.prelogin_events.iter().cloned().collect(),
        }
    }
}

struct DaemonSupervisorCtx {
    paths: DaemonStoragePaths,
    ipc_token: String,
    guard_ops: Arc<dyn SystemGuardOps>,
    bridge_runner: Arc<dyn BridgeRunner>,
    pid_verifier: Arc<dyn PidVerifier>,
    heartbeat_timeout: Duration,
    state: Mutex<DaemonInnerState>,
    bridge_lock: AsyncMutex<Option<BridgeHandle>>,
}

impl DaemonSupervisorCtx {
    fn status(&self) -> DaemonRuntimeStatus {
        self.state
            .lock()
            .map(|s| s.to_runtime_status())
            .unwrap_or(DaemonRuntimeStatus {
                daemon_running: true,
                session_mode: "unknown".into(),
                started_at_unix: 0,
                bridge_owner: "stopped".into(),
                tray_ui_pid: None,
                last_heartbeat_unix: None,
                sunshine_guard_ok: false,
                sunshine_guard_detail: "状态锁不可用".into(),
                tailscale_guard_ok: false,
                tailscale_guard_detail: "状态锁不可用".into(),
                wol_helper_active: false,
                prelogin_events: vec![],
            })
    }

    async fn start_daemon_bridge_locked(
        &self,
        handle_guard: &mut Option<BridgeHandle>,
        reason: &str,
    ) -> Result<(), String> {
        if handle_guard.is_some() {
            if let Ok(mut st) = self.state.lock() {
                st.bridge_owner = "daemon".into();
            }
            return Ok(());
        }
        let cfg = self
            .state
            .lock()
            .map(|s| s.config.clone())
            .map_err(|_| "守护状态锁异常".to_string())?;
        let handle = self.bridge_runner.start_bridge(cfg).await?;
        *handle_guard = Some(handle);
        if let Ok(mut st) = self.state.lock() {
            st.bridge_owner = "daemon".into();
            st.tray_ui_pid = None;
            st.last_heartbeat_unix = None;
            st.last_heartbeat_instant = None;
            st.push_event(reason);
        }
        Ok(())
    }

    async fn ensure_daemon_bridge_running(&self, reason: &str) -> Result<(), String> {
        let mut handle_guard = self.bridge_lock.lock().await;
        self.start_daemon_bridge_locked(&mut handle_guard, reason)
            .await
    }

    async fn restart_daemon_bridge_locked(
        &self,
        handle_guard: &mut Option<BridgeHandle>,
    ) -> Result<(), String> {
        if let Some(prev) = handle_guard.take() {
            prev.stop_and_wait().await;
        }
        let cfg = self
            .state
            .lock()
            .map(|s| s.config.clone())
            .map_err(|_| "守护状态锁异常".to_string())?;
        let handle = self.bridge_runner.start_bridge(cfg).await?;
        *handle_guard = Some(handle);
        if let Ok(mut st) = self.state.lock() {
            st.bridge_owner = "daemon".into();
            st.push_event("已应用最新配置并热重启守护通道");
        }
        Ok(())
    }

    async fn stop_daemon_bridge(&self) {
        let mut handle_guard = self.bridge_lock.lock().await;
        if let Some(handle) = handle_guard.take() {
            handle.stop_and_wait().await;
        }
    }

    async fn handle_handover(&self, tray_pid: u32) -> Result<DaemonRuntimeStatus, (u16, String)> {
        if !self.pid_verifier.is_live_non_session0_pid(tray_pid) {
            return Err((
                403,
                format!("拒绝接管：PID {tray_pid} 不是有效的非 Session 0 活跃交互进程"),
            ));
        }

        let mut handle_guard = self.bridge_lock.lock().await;
        if let Some(handle) = handle_guard.take() {
            handle.stop_and_wait().await;
        }

        let now = unix_now_secs();
        let status = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| (500u16, "守护状态锁异常".to_string()))?;
            st.bridge_owner = "tray_ui".into();
            st.tray_ui_pid = Some(tray_pid);
            st.last_heartbeat_unix = Some(now);
            st.last_heartbeat_instant = Some(Instant::now());
            st.push_event(format!("桌面托盘 UI（PID {tray_pid}）已接管核心通道"));
            st.to_runtime_status()
        };
        Ok(status)
    }

    fn handle_heartbeat(&self, tray_pid: u32) -> Result<DaemonRuntimeStatus, (u16, String)> {
        if !self.pid_verifier.is_live_non_session0_pid(tray_pid) {
            return Err((
                403,
                format!("心跳被拒：PID {tray_pid} 不是有效的非 Session 0 活跃交互进程"),
            ));
        }
        let now = unix_now_secs();
        let mut st = self
            .state
            .lock()
            .map_err(|_| (500u16, "守护状态锁异常".to_string()))?;
        if st.bridge_owner != "tray_ui" || st.tray_ui_pid != Some(tray_pid) {
            return Err((
                409,
                "守护进程已收回通道所有权，请托盘重新发起接管".to_string(),
            ));
        }
        st.last_heartbeat_unix = Some(now);
        st.last_heartbeat_instant = Some(Instant::now());
        Ok(st.to_runtime_status())
    }

    async fn handle_release(&self, tray_pid: u32) -> Result<DaemonRuntimeStatus, (u16, String)> {
        let mut handle_guard = self.bridge_lock.lock().await;
        {
            let st = self
                .state
                .lock()
                .map_err(|_| (500u16, "守护状态锁异常".to_string()))?;
            if let Some(active_pid) = st.tray_ui_pid {
                if active_pid != tray_pid && self.pid_verifier.is_live_non_session0_pid(active_pid) {
                    return Err((
                        403,
                        format!("拒绝释放：当前接管 PID 为 {active_pid}，请求 PID 为 {tray_pid}"),
                    ));
                }
            } else if !self.pid_verifier.is_live_non_session0_pid(tray_pid) {
                return Err((
                    403,
                    format!("拒绝释放：PID {tray_pid} 不是有效的非 Session 0 活跃进程"),
                ));
            }
        }

        self.start_daemon_bridge_locked(
            &mut handle_guard,
            &format!("桌面托盘 UI（PID {tray_pid}）已正常释放，Session 0 守护已收回核心通道"),
        )
        .await
        .map_err(|e| (500u16, format!("守护收回通道启动失败: {e}")))?;
        Ok(self.status())
    }

    async fn handle_sync_config(
        &self,
        cfg: DaemonConfigSnapshot,
    ) -> Result<DaemonRuntimeStatus, (u16, String)> {
        let mut handle_guard = self.bridge_lock.lock().await;
        save_daemon_config_snapshot(&self.paths, &cfg)
            .map_err(|e| (500u16, format!("持久化服务守护配置失败: {e}")))?;

        let is_daemon_owner = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| (500u16, "守护状态锁异常".to_string()))?;
            st.config = cfg;
            st.push_event("已同步最新主机与 WoL 配置到服务守护状态");
            st.bridge_owner == "daemon"
        };

        if is_daemon_owner {
            self.restart_daemon_bridge_locked(&mut handle_guard)
                .await
                .map_err(|e| (500u16, format!("应用同步配置并重启守护通道失败: {e}")))?;
        }

        Ok(self.status())
    }

    async fn check_tray_lease_and_reclaim(&self) {
        let mut handle_guard = self.bridge_lock.lock().await;
        let should_reclaim = {
            let Ok(st) = self.state.lock() else {
                return;
            };
            if st.bridge_owner != "tray_ui" {
                None
            } else {
                let expired = st
                    .last_heartbeat_instant
                    .is_some_and(|t| t.elapsed() >= self.heartbeat_timeout);
                let pid_dead = st
                    .tray_ui_pid
                    .is_some_and(|pid| !self.pid_verifier.is_live_non_session0_pid(pid));
                if expired || pid_dead {
                    Some(if pid_dead {
                        format!(
                            "检测到桌面托盘进程（PID {:?}）已退出，Session 0 自动收回核心通道",
                            st.tray_ui_pid
                        )
                    } else {
                        "桌面托盘心跳超时，Session 0 自动收回核心通道".to_string()
                    })
                } else {
                    None
                }
            }
        };

        if let Some(reason) = should_reclaim {
            let _ = self
                .start_daemon_bridge_locked(&mut handle_guard, &reason)
                .await;
        }
    }

    async fn run_guard_cycle(&self) {
        let ops = self.guard_ops.clone();
        let res = tokio::task::spawn_blocking(move || {
            let sun = ops.ensure_sunshine_running();
            let ts = ops.ensure_tailscale_unattended();
            (sun, ts)
        })
        .await;

        if let Ok((sun, ts)) = res {
            if let Ok(mut st) = self.state.lock() {
                if sun.remediated {
                    st.push_event(format!("Sunshine 守卫恢复: {}", sun.detail));
                }
                if ts.remediated {
                    st.push_event(format!("Tailscale 守卫恢复: {}", ts.detail));
                }
                st.sunshine_guard_ok = sun.ok;
                st.sunshine_guard_detail = sun.detail;
                st.tailscale_guard_ok = ts.ok;
                st.tailscale_guard_detail = ts.detail;
            }
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut TcpStream) -> Result<ParsedHttpRequest, String> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let header_end;
    loop {
        if buf.len() >= MAX_IPC_HEADER_BYTES {
            return Err("IPC 请求头过大".into());
        }
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .map_err(|_| "读取 IPC 请求头超时".to_string())?
            .map_err(|e| format!("读取 IPC 请求失败: {e}"))?;
        if n == 0 {
            return Err("IPC 客户端提前断开".into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos;
            break;
        }
    }

    let header_str = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| "IPC 请求头不是有效 UTF-8".to_string())?;
    let mut lines = header_str.split("\r\n");
    let req_line = lines.next().ok_or_else(|| "空 IPC 请求行".to_string())?;
    let mut req_parts = req_line.split_whitespace();
    let method = req_parts
        .next()
        .ok_or_else(|| "缺少 HTTP 方法".to_string())?
        .to_ascii_uppercase();
    let target = req_parts
        .next()
        .ok_or_else(|| "缺少 HTTP 路径".to_string())?;
    let path = target.split('?').next().unwrap_or(target).to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_IPC_BODY_BYTES {
        return Err("IPC 请求体超过 512 KiB 限制".into());
    }

    let mut body = buf[(header_end + 4)..].to_vec();
    while body.len() < content_len {
        let remaining = content_len - body.len();
        let to_read = remaining.min(chunk.len());
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk[..to_read]))
            .await
            .map_err(|_| "读取 IPC 请求体超时".to_string())?
            .map_err(|e| format!("读取 IPC 请求体失败: {e}"))?;
        if n == 0 {
            return Err("IPC 请求体未传输完整".into());
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);

    Ok(ParsedHttpRequest {
        method,
        path,
        headers,
        body,
    })
}

async fn write_json_response(
    stream: &mut TcpStream,
    status_code: u16,
    body_json: &str,
) -> Result<(), std::io::Error> {
    let reason = match status_code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    let resp = format!(
        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_json.len(),
        body_json
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn handle_ipc_connection(mut stream: TcpStream, ctx: Arc<DaemonSupervisorCtx>) {
    let req = match read_http_request(&mut stream).await {
        Ok(r) => r,
        Err(msg) => {
            let err_json = serde_json::json!({ "error": msg }).to_string();
            let _ = write_json_response(&mut stream, 400, &err_json).await;
            return;
        }
    };

    let provided_token = req
        .headers
        .get(DAEMON_IPC_TOKEN_HEADER)
        .map(String::as_str)
        .unwrap_or("");
    if !constant_time_eq(provided_token.as_bytes(), ctx.ipc_token.as_bytes()) {
        let err_json = serde_json::json!({ "error": "unauthorized" }).to_string();
        let _ = write_json_response(&mut stream, 401, &err_json).await;
        return;
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/v1/daemon/status") => {
            let json = serde_json::to_string(&ctx.status()).unwrap_or_default();
            let _ = write_json_response(&mut stream, 200, &json).await;
        }
        ("POST", "/v1/daemon/handover") => {
            let parsed: Result<DaemonHandoverRequest, _> = serde_json::from_slice(&req.body);
            match parsed {
                Ok(payload) => match ctx.handle_handover(payload.tray_pid).await {
                    Ok(st) => {
                        let json = serde_json::to_string(&st).unwrap_or_default();
                        let _ = write_json_response(&mut stream, 200, &json).await;
                    }
                    Err((code, msg)) => {
                        let json = serde_json::json!({ "error": msg }).to_string();
                        let _ = write_json_response(&mut stream, code, &json).await;
                    }
                },
                Err(e) => {
                    let json = serde_json::json!({ "error": format!("无效请求 JSON: {e}") }).to_string();
                    let _ = write_json_response(&mut stream, 400, &json).await;
                }
            }
        }
        ("POST", "/v1/daemon/heartbeat") => {
            let parsed: Result<DaemonHandoverRequest, _> = serde_json::from_slice(&req.body);
            match parsed {
                Ok(payload) => match ctx.handle_heartbeat(payload.tray_pid) {
                    Ok(st) => {
                        let json = serde_json::to_string(&st).unwrap_or_default();
                        let _ = write_json_response(&mut stream, 200, &json).await;
                    }
                    Err((code, msg)) => {
                        let json = serde_json::json!({ "error": msg }).to_string();
                        let _ = write_json_response(&mut stream, code, &json).await;
                    }
                },
                Err(e) => {
                    let json = serde_json::json!({ "error": format!("无效请求 JSON: {e}") }).to_string();
                    let _ = write_json_response(&mut stream, 400, &json).await;
                }
            }
        }
        ("POST", "/v1/daemon/release") => {
            let parsed: Result<DaemonHandoverRequest, _> = serde_json::from_slice(&req.body);
            match parsed {
                Ok(payload) => match ctx.handle_release(payload.tray_pid).await {
                    Ok(st) => {
                        let json = serde_json::to_string(&st).unwrap_or_default();
                        let _ = write_json_response(&mut stream, 200, &json).await;
                    }
                    Err((code, msg)) => {
                        let json = serde_json::json!({ "error": msg }).to_string();
                        let _ = write_json_response(&mut stream, code, &json).await;
                    }
                },
                Err(e) => {
                    let json = serde_json::json!({ "error": format!("无效请求 JSON: {e}") }).to_string();
                    let _ = write_json_response(&mut stream, 400, &json).await;
                }
            }
        }
        ("POST", "/v1/daemon/sync-config") => {
            let parsed: Result<DaemonConfigSnapshot, _> = serde_json::from_slice(&req.body);
            match parsed {
                Ok(cfg) => match ctx.handle_sync_config(cfg).await {
                    Ok(st) => {
                        let json = serde_json::to_string(&st).unwrap_or_default();
                        let _ = write_json_response(&mut stream, 200, &json).await;
                    }
                    Err((code, msg)) => {
                        let json = serde_json::json!({ "error": msg }).to_string();
                        let _ = write_json_response(&mut stream, code, &json).await;
                    }
                },
                Err(e) => {
                    let json = serde_json::json!({ "error": format!("无效配置 JSON: {e}") }).to_string();
                    let _ = write_json_response(&mut stream, 400, &json).await;
                }
            }
        }
        _ => {
            let json = serde_json::json!({ "error": "not_found" }).to_string();
            let _ = write_json_response(&mut stream, 404, &json).await;
        }
    }
}

pub async fn run_daemon_supervisor(
    paths: DaemonStoragePaths,
    options: DaemonSupervisorOptions,
    guard_ops: Arc<dyn SystemGuardOps>,
    bridge_runner: Arc<dyn BridgeRunner>,
    pid_verifier: Arc<dyn PidVerifier>,
    mut shutdown_rx: watch::Receiver<bool>,
    ready_tx: Option<oneshot::Sender<SocketAddr>>,
) -> Result<(), String> {
    if !options.ipc_bind_addr.ip().is_loopback() {
        return Err("安全拦截：守护 IPC 仅允许绑定回环地址 127.0.0.1".into());
    }

    let ipc_token = ensure_or_load_ipc_token(&paths)?;
    let initial_cfg = load_daemon_config_snapshot(&paths)?.unwrap_or_default();
    let listener = TcpListener::bind(options.ipc_bind_addr)
        .await
        .map_err(|e| format!("绑定守护 IPC 端口 {} 失败: {e}", options.ipc_bind_addr))?;
    let actual_addr = listener
        .local_addr()
        .map_err(|e| format!("获取守护 IPC 本地端口失败: {e}"))?;

    let mut initial_events = VecDeque::new();
    initial_events.push_back(format!(
        "[{}] FineDesk Session 0 守护已启动（IPC {}）",
        unix_now_secs(),
        actual_addr
    ));

    let ctx = Arc::new(DaemonSupervisorCtx {
        paths,
        ipc_token,
        guard_ops,
        bridge_runner,
        pid_verifier,
        heartbeat_timeout: options.heartbeat_timeout,
        state: Mutex::new(DaemonInnerState {
            started_at_unix: unix_now_secs(),
            session_mode: options.session_mode.clone(),
            bridge_owner: "stopped".into(),
            tray_ui_pid: None,
            last_heartbeat_unix: None,
            last_heartbeat_instant: None,
            sunshine_guard_ok: false,
            sunshine_guard_detail: "初始化守卫中".into(),
            tailscale_guard_ok: false,
            tailscale_guard_detail: "初始化守卫中".into(),
            config: initial_cfg,
            prelogin_events: initial_events,
        }),
        bridge_lock: AsyncMutex::new(None),
    });

    // Start pre-login core bridge immediately before desktop login
    if let Err(e) = ctx
        .ensure_daemon_bridge_running("已在登录前启动 Session 0 核心通道")
        .await
    {
        if let Ok(mut st) = ctx.state.lock() {
            st.push_event(format!("启动登录前核心通道失败: {e}"));
        }
    }

    // Run initial boot guard cycle (fast first probe)
    ctx.run_guard_cycle().await;

    if let Some(tx) = ready_tx {
        let _ = tx.send(actual_addr);
    }

    // Boot-race retry task + periodic guard loop
    let ctx_guard = ctx.clone();
    let mut guard_stop = shutdown_rx.clone();
    let retry_delays = options.boot_guard_retry_delays.clone();
    let guard_interval = options.guard_interval;
    let guard_task = tokio::spawn(async move {
        for delay in retry_delays {
            if *guard_stop.borrow() {
                return;
            }
            if !delay.is_zero() {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = guard_stop.changed() => { return; }
                }
            }
            ctx_guard.run_guard_cycle().await;
            let st = ctx_guard.status();
            if st.sunshine_guard_ok && st.tailscale_guard_ok {
                break;
            }
        }

        let mut ticker = tokio::time::interval(guard_interval);
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    ctx_guard.run_guard_cycle().await;
                }
                _ = guard_stop.changed() => {
                    break;
                }
            }
        }
    });

    // Heartbeat / Tray PID reclaim monitor task
    let ctx_lease = ctx.clone();
    let mut lease_stop = shutdown_rx.clone();
    let monitor_interval = options.monitor_poll_interval;
    let lease_task = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(monitor_interval);
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    ctx_lease.check_tray_lease_and_reclaim().await;
                }
                _ = lease_stop.changed() => {
                    break;
                }
            }
        }
    });

    // IPC accept loop
    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _peer)) => {
                        let c = ctx.clone();
                        tokio::spawn(async move {
                            handle_ipc_connection(stream, c).await;
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }

    guard_task.abort();
    lease_task.abort();
    ctx.stop_daemon_bridge().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Local IPC Client (used by Tray UI & Tauri commands)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DaemonIpcClient {
    addr: SocketAddr,
    token: String,
}

impl DaemonIpcClient {
    pub fn new(addr: SocketAddr, token: String) -> Self {
        Self { addr, token }
    }

    pub fn from_storage(paths: &DaemonStoragePaths, addr: SocketAddr) -> Result<Self, String> {
        let token = read_ipc_token_for_client(paths)?;
        Ok(Self { addr, token })
    }

    pub fn default_local() -> Result<Self, String> {
        let paths = DaemonStoragePaths::production();
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DAEMON_IPC_PORT);
        Self::from_storage(&paths, addr)
    }

    async fn send_json_request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<(u16, String), String> {
        let mut stream = tokio::time::timeout(
            Duration::from_secs(2),
            TcpStream::connect(self.addr),
        )
        .await
        .map_err(|_| format!("连接守护 IPC（{}）超时", self.addr))?
        .map_err(|e| format!("连接守护 IPC（{}）失败: {e}", self.addr))?;

        let payload = body.unwrap_or("");
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-FineDesk-Daemon-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.token,
            payload.len(),
            payload
        );
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| format!("发送守护 IPC 请求失败: {e}"))?;
        stream
            .flush()
            .await
            .map_err(|e| format!("刷新守护 IPC 请求失败: {e}"))?;

        let mut raw = Vec::new();
        tokio::time::timeout(Duration::from_secs(6), stream.read_to_end(&mut raw))
            .await
            .map_err(|_| "等待守护 IPC 响应超时".to_string())?
            .map_err(|e| format!("读取守护 IPC 响应失败: {e}"))?;

        let text = String::from_utf8(raw)
            .map_err(|_| "守护 IPC 响应不是有效 UTF-8".to_string())?;
        let Some((head, resp_body)) = text.split_once("\r\n\r\n") else {
            return Err("守护 IPC 响应格式无效".into());
        };
        let status_code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(500);
        Ok((status_code, resp_body.to_string()))
    }

    pub async fn status(&self) -> Result<DaemonRuntimeStatus, String> {
        let (code, body) = self
            .send_json_request("GET", "/v1/daemon/status", None)
            .await?;
        if code != 200 {
            return Err(format!("守护 IPC status 返回 HTTP {code}: {body}"));
        }
        serde_json::from_str(&body).map_err(|e| format!("解析守护状态 JSON 失败: {e}"))
    }

    pub async fn handover(&self, tray_pid: u32) -> Result<DaemonRuntimeStatus, String> {
        let req = serde_json::to_string(&DaemonHandoverRequest { tray_pid })
            .map_err(|e| format!("序列化 handover 请求失败: {e}"))?;
        let (code, body) = self
            .send_json_request("POST", "/v1/daemon/handover", Some(&req))
            .await?;
        if code != 200 {
            return Err(format!("守护 IPC handover 返回 HTTP {code}: {body}"));
        }
        serde_json::from_str(&body).map_err(|e| format!("解析 handover 响应失败: {e}"))
    }

    pub async fn heartbeat(&self, tray_pid: u32) -> Result<DaemonRuntimeStatus, String> {
        let req = serde_json::to_string(&DaemonHandoverRequest { tray_pid })
            .map_err(|e| format!("序列化 heartbeat 请求失败: {e}"))?;
        let (code, body) = self
            .send_json_request("POST", "/v1/daemon/heartbeat", Some(&req))
            .await?;
        if code != 200 {
            return Err(format!("守护 IPC heartbeat 返回 HTTP {code}: {body}"));
        }
        serde_json::from_str(&body).map_err(|e| format!("解析 heartbeat 响应失败: {e}"))
    }

    pub async fn release(&self, tray_pid: u32) -> Result<DaemonRuntimeStatus, String> {
        let req = serde_json::to_string(&DaemonHandoverRequest { tray_pid })
            .map_err(|e| format!("序列化 release 请求失败: {e}"))?;
        let (code, body) = self
            .send_json_request("POST", "/v1/daemon/release", Some(&req))
            .await?;
        if code != 200 {
            return Err(format!("守护 IPC release 返回 HTTP {code}: {body}"));
        }
        serde_json::from_str(&body).map_err(|e| format!("解析 release 响应失败: {e}"))
    }

    pub async fn sync_config(
        &self,
        cfg: &DaemonConfigSnapshot,
    ) -> Result<DaemonRuntimeStatus, String> {
        let req = serde_json::to_string(cfg)
            .map_err(|e| format!("序列化 sync-config 请求失败: {e}"))?;
        let (code, body) = self
            .send_json_request("POST", "/v1/daemon/sync-config", Some(&req))
            .await?;
        if code != 200 {
            return Err(format!("守护 IPC sync-config 返回 HTTP {code}: {body}"));
        }
        serde_json::from_str(&body).map_err(|e| format!("解析 sync-config 响应失败: {e}"))
    }
}

pub async fn probe_daemon_status_default() -> Option<DaemonRuntimeStatus> {
    let client = DaemonIpcClient::default_local().ok()?;
    client.status().await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct MockGuardOps {
        sunshine_calls: AtomicUsize,
        tailscale_calls: AtomicUsize,
        healthy: AtomicBool,
    }

    impl MockGuardOps {
        fn new(healthy: bool) -> Self {
            Self {
                sunshine_calls: AtomicUsize::new(0),
                tailscale_calls: AtomicUsize::new(0),
                healthy: AtomicBool::new(healthy),
            }
        }
    }

    impl SystemGuardOps for MockGuardOps {
        fn ensure_sunshine_running(&self) -> GuardCheckOutcome {
            let n = self.sunshine_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let ok = self.healthy.load(Ordering::SeqCst);
            GuardCheckOutcome {
                ok,
                detail: if ok {
                    format!("Mock SunshineService ok (#{n})")
                } else {
                    "Mock Sunshine stopped".into()
                },
                remediated: ok && n == 1,
            }
        }

        fn ensure_tailscale_unattended(&self) -> GuardCheckOutcome {
            let n = self.tailscale_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let ok = self.healthy.load(Ordering::SeqCst);
            GuardCheckOutcome {
                ok,
                detail: if ok {
                    format!("Mock Tailscale unattended running (#{n})")
                } else {
                    "Mock Tailscale stopped".into()
                },
                remediated: ok && n == 1,
            }
        }
    }

    struct MockBridgeRunner {
        starts: AtomicUsize,
        stops: Arc<AtomicUsize>,
        active: Arc<AtomicBool>,
        last_config: Mutex<Option<DaemonConfigSnapshot>>,
    }

    impl MockBridgeRunner {
        fn new() -> Self {
            Self {
                starts: AtomicUsize::new(0),
                stops: Arc::new(AtomicUsize::new(0)),
                active: Arc::new(AtomicBool::new(false)),
                last_config: Mutex::new(None),
            }
        }
    }

    impl BridgeRunner for MockBridgeRunner {
        fn start_bridge(
            &self,
            config: DaemonConfigSnapshot,
        ) -> Pin<Box<dyn Future<Output = Result<BridgeHandle, String>> + Send + '_>> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut g) = self.last_config.lock() {
                *g = Some(config);
            }
            let active_flag = self.active.clone();
            let stops_count = self.stops.clone();
            Box::pin(async move {
                // Bind a real loopback :0 socket so we verify socket release before handover returns!
                let listener = TcpListener::bind("127.0.0.1:0")
                    .await
                    .map_err(|e| format!("mock bridge bind failed: {e}"))?;
                let addr = listener.local_addr().unwrap();
                active_flag.store(true, Ordering::SeqCst);
                let (tx, mut rx) = watch::channel(false);
                let join = tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = listener.accept() => {}
                            _ = rx.changed() => {
                                if *rx.borrow() {
                                    break;
                                }
                            }
                        }
                    }
                    drop(listener);
                    active_flag.store(false, Ordering::SeqCst);
                    stops_count.fetch_add(1, Ordering::SeqCst);
                });
                Ok(BridgeHandle::new(tx, join, Some(addr)))
            })
        }
    }

    struct MockPidVerifier {
        allowed_pid: u32,
        alive: AtomicBool,
    }

    impl PidVerifier for MockPidVerifier {
        fn is_live_non_session0_pid(&self, pid: u32) -> bool {
            pid == self.allowed_pid && self.alive.load(Ordering::SeqCst)
        }
    }

    fn temp_storage(tag: &str) -> DaemonStoragePaths {
        let dir = std::env::temp_dir().join(format!(
            "finedesk_daemon_test_{tag}_{}_{}",
            std::process::id(),
            unix_now_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        DaemonStoragePaths::from_base_dir(dir, false)
    }

    #[test]
    fn builds_strict_sid_icacls_arguments() {
        let base = Path::new(r"C:\ProgramData\FineDesk");
        let dir_args = build_icacls_data_dir_args(base);
        assert!(dir_args.contains(&"/inheritance:r".to_string()));
        assert!(dir_args.contains(&"*S-1-5-18:(OI)(CI)F".to_string()));
        assert!(dir_args.contains(&"*S-1-5-32-544:(OI)(CI)F".to_string()));
        assert!(!dir_args.iter().any(|a| a.contains("S-1-5-11:")));
        assert!(dir_args.windows(2).any(|w| w == ["/remove:g", "*S-1-5-11"]));
        assert!(dir_args.windows(2).any(|w| w == ["/remove:g", "*S-1-5-32-545"]));
        assert!(dir_args.windows(2).any(|w| w == ["/remove:g", "*S-1-1-0"]));

        let token_args = build_icacls_ipc_token_args(&base.join("ipc").join("ipc.token"));
        assert!(token_args.contains(&"*S-1-5-11:R".to_string()));

        let ipc_dir_args = build_icacls_ipc_dir_args(&base.join("ipc"));
        assert!(ipc_dir_args.contains(&"*S-1-5-11:(X,RA)".to_string()));
    }

    #[test]
    fn config_snapshot_encrypts_secrets_with_machine_dpapi_and_roundtrips() {
        let paths = temp_storage("dpapi_cfg");
        let cfg = DaemonConfigSnapshot {
            host_name: "Office-PC".into(),
            access_password: "654321".into(),
            sunshine_username: Some("finedesk_managed".into()),
            sunshine_password: Some("SuperSecretSunshinePass!".into()),
            allow_password_pairing: true,
            allow_lan_pairing: true,
            receive_dir: Some(r"D:\FineDesk-Received".into()),
            relay_url: "https://relay.example.com".into(),
            relay_ttl_secs: 300,
            wol_helper_enabled: true,
            wol_helper_poll_interval_secs: 20,
            wol_channels: vec![DaemonWolChannelConfig {
                channel_id: "0123456789abcdef".into(),
                label: "Office-LAN".into(),
                wol_channel_secret: "wol-secret-9988".into(),
                relay_url: None,
                role: "helper_only".into(),
                lan_subnet_cidr: Some("192.168.10.0/24".into()),
                helper_target_macs: vec!["02:00:00:11:22:33".into()],
            }],
        };

        save_daemon_config_snapshot(&paths, &cfg).expect("save snapshot");
        let disk_raw = fs::read_to_string(&paths.state_file).unwrap();
        assert!(!disk_raw.contains("654321"));
        assert!(!disk_raw.contains("SuperSecretSunshinePass!"));
        assert!(!disk_raw.contains("wol-secret-9988"));
        #[cfg(windows)]
        assert!(disk_raw.contains("dpapi-lm:v1:"));

        let loaded = load_daemon_config_snapshot(&paths)
            .expect("load snapshot")
            .expect("some snapshot");
        assert_eq!(loaded.host_name, "Office-PC");
        assert_eq!(loaded.access_password, "654321");
        assert_eq!(loaded.sunshine_username.as_deref(), Some("finedesk_managed"));
        assert_eq!(
            loaded.sunshine_password.as_deref(),
            Some("SuperSecretSunshinePass!")
        );
        assert_eq!(loaded.receive_dir.as_deref(), Some(r"D:\FineDesk-Received"));
        assert_eq!(loaded.wol_channels[0].wol_channel_secret, "wol-secret-9988");

        let _ = fs::remove_dir_all(&paths.base_dir);
    }

    #[test]
    fn rejects_directory_junction_reparse_point_on_data_dir() {
        let paths = temp_storage("junction");
        fs::create_dir_all(&paths.base_dir).unwrap();
        let target_real = paths.base_dir.join("real_target");
        let junction_path = paths.base_dir.join("evil_junction");
        fs::create_dir_all(&target_real).unwrap();

        // Also reject `..` parent traversal segments
        let parent_err = reject_reparse_point(&paths.base_dir.join("..").join("service-state.json"))
            .expect_err("parent traversal must be rejected");
        assert!(parent_err.contains(".."));

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let out = std::process::Command::new("cmd.exe")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction_path.to_string_lossy(),
                    &target_real.to_string_lossy(),
                ])
                .creation_flags(0x0800_0000)
                .output()
                .expect("run mklink /J");
            assert!(
                out.status.success(),
                "mklink /J failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let nested = junction_path.join("service-state.json");
            let err = reject_reparse_point(&nested).expect_err("junction must be rejected");
            assert!(
                err.contains("重解析点") || err.contains("符号链接"),
                "unexpected error: {err}"
            );
            let _ = fs::remove_dir(&junction_path);
        }

        let _ = fs::remove_dir_all(&paths.base_dir);
    }

    #[tokio::test]
    async fn daemon_supervisor_runs_guards_handover_heartbeat_release_and_timeout_reclaim() {
        let paths = temp_storage("e2e");
        let guard_ops = Arc::new(MockGuardOps::new(true));
        let bridge_runner = Arc::new(MockBridgeRunner::new());
        let pid_verifier = Arc::new(MockPidVerifier {
            allowed_pid: 4242,
            alive: AtomicBool::new(true),
        });

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (ready_tx, ready_rx) = oneshot::channel();
        let opts = DaemonSupervisorOptions {
            ipc_bind_addr: "127.0.0.1:0".parse().unwrap(),
            session_mode: "embedded_test".into(),
            heartbeat_timeout: Duration::from_millis(250),
            guard_interval: Duration::from_secs(30),
            boot_guard_retry_delays: vec![Duration::from_millis(0)],
            monitor_poll_interval: Duration::from_millis(40),
        };

        let paths_bg = paths.clone();
        let g_bg = guard_ops.clone();
        let b_bg = bridge_runner.clone();
        let p_bg = pid_verifier.clone();
        let sup_task = tokio::spawn(async move {
            run_daemon_supervisor(paths_bg, opts, g_bg, b_bg, p_bg, shutdown_rx, Some(ready_tx))
                .await
        });

        let ipc_addr = ready_rx.await.expect("daemon ready");
        let client = DaemonIpcClient::from_storage(&paths, ipc_addr).expect("ipc client");

        // 1. Pre-login guards ran and daemon owns bridge without any Tray UI
        let st0 = client.status().await.expect("status 0");
        assert!(st0.daemon_running);
        assert!(st0.sunshine_guard_ok);
        assert!(st0.tailscale_guard_ok);
        assert_eq!(st0.bridge_owner, "daemon");
        assert!(bridge_runner.active.load(Ordering::SeqCst));
        assert_eq!(bridge_runner.starts.load(Ordering::SeqCst), 1);

        // Unauthorized token must fail
        let bad_client = DaemonIpcClient::new(ipc_addr, "0".repeat(64));
        assert!(bad_client.status().await.is_err());

        // 2. Sync complete DaemonConfigSnapshot (with sunshine_username/sunshine_password)
        let synced_cfg = DaemonConfigSnapshot {
            host_name: "TestHost".into(),
            access_password: "112233".into(),
            sunshine_username: Some("finedesk_managed".into()),
            sunshine_password: Some("SunPass123!".into()),
            allow_password_pairing: true,
            allow_lan_pairing: false,
            receive_dir: Some(r"D:\FineDesk-Received".into()),
            relay_url: "https://relay.example.com".into(),
            relay_ttl_secs: 300,
            wol_helper_enabled: true,
            wol_helper_poll_interval_secs: 20,
            wol_channels: vec![DaemonWolChannelConfig {
                channel_id: "abcdef0123456789".into(),
                label: "Lab".into(),
                wol_channel_secret: "secret-abc".into(),
                relay_url: None,
                role: "helper_only".into(),
                lan_subnet_cidr: None,
                helper_target_macs: vec!["02:00:00:00:00:01".into()],
            }],
        };
        let st_sync = client.sync_config(&synced_cfg).await.expect("sync config");
        assert!(st_sync.wol_helper_active);
        assert_eq!(bridge_runner.starts.load(Ordering::SeqCst), 2);
        {
            let last = bridge_runner.last_config.lock().unwrap().clone().unwrap();
            assert_eq!(last.sunshine_username.as_deref(), Some("finedesk_managed"));
            assert_eq!(last.sunshine_password.as_deref(), Some("SunPass123!"));
        }

        // 3. Invalid Session-0 / foreign PID handover must be rejected
        assert!(client.handover(0).await.is_err());
        assert!(client.handover(9999).await.is_err());

        // 4. Valid Tray UI handover stops daemon bridge cleanly BEFORE returning
        let st_handover = client.handover(4242).await.expect("handover");
        assert_eq!(st_handover.bridge_owner, "tray_ui");
        assert_eq!(st_handover.tray_ui_pid, Some(4242));
        assert!(!bridge_runner.active.load(Ordering::SeqCst));

        // 5. Heartbeat keeps tray_ui ownership alive
        tokio::time::sleep(Duration::from_millis(120)).await;
        let st_hb = client.heartbeat(4242).await.expect("heartbeat");
        assert_eq!(st_hb.bridge_owner, "tray_ui");

        // 6. Clean release immediately reclaims bridge on Session 0 daemon
        let st_rel = client.release(4242).await.expect("release");
        assert_eq!(st_rel.bridge_owner, "daemon");
        assert_eq!(st_rel.tray_ui_pid, None);
        assert!(bridge_runner.active.load(Ordering::SeqCst));

        // 7. Handover again and simulate Tray crash/heartbeat timeout -> automatic reclaim!
        let _ = client.handover(4242).await.expect("handover 2");
        assert!(!bridge_runner.active.load(Ordering::SeqCst));
        tokio::time::sleep(Duration::from_millis(400)).await;
        let st_reclaimed = client.status().await.expect("status after timeout");
        assert_eq!(st_reclaimed.bridge_owner, "daemon");
        assert!(bridge_runner.active.load(Ordering::SeqCst));

        let _ = shutdown_tx.send(true);
        let _ = sup_task.await;
        let _ = fs::remove_dir_all(&paths.base_dir);
    }

    #[tokio::test]
    #[ignore = "live probe against installed Windows FineDeskService"]
    async fn live_production_daemon_ipc_probe() {
        let client = DaemonIpcClient::default_local()
            .expect("non-admin DaemonIpcClient::default_local must succeed");
        let st = client
            .status()
            .await
            .expect("non-admin DaemonIpcClient::status must return HTTP 200");
        assert!(st.daemon_running, "FineDeskService should be running");
        println!("LIVE_DAEMON_STATUS={:?}", st);
    }
}
